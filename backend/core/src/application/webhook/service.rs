//! High-level webhook processing: duplicate detection, processing lease, transaction management.

use serde_json::Value;
use std::sync::Arc;
use uuid::Uuid;

use crate::domain::common::entities::app_errors::CoreError;
use crate::infrastructure::webhook::{IdempotencyResult, WebhookEventRepository};

#[derive(Debug, Clone)]
pub struct WebhookContext {
    pub realm_id: String,
    pub external_event_id: String,
    pub payment_provider: String,
    pub event_type: String,
    pub payload: Value,
}

#[derive(Debug)]
pub enum WebhookProcessResult {
    Processed { event_id: Uuid },
    Skipped { event_id: Uuid },
    InProgress { event_id: Uuid },
}

pub struct WebhookService {
    event_repository: Arc<WebhookEventRepository>,
}

impl WebhookService {
    pub fn new(event_repository: Arc<WebhookEventRepository>) -> Self {
        Self { event_repository }
    }

    /// Creates or claims the event atomically; the handler runs OUTSIDE the transaction after the
    /// claim commits, then the event is marked processed (or the claim released on failure).
    pub async fn process_webhook_with_idempotency<F, Fut>(
        &self,
        context: WebhookContext,
        handler: F,
    ) -> Result<WebhookProcessResult, CoreError>
    where
        F: Fn(&WebhookContext) -> Fut + Send + Sync,
        Fut: std::future::Future<Output = Result<(), CoreError>> + Send,
    {
        let mut tx = self.event_repository.begin_transaction().await?;

        let idempotency_result = self
            .event_repository
            .create_event_with_idempotency_check(
                &mut tx,
                &context.realm_id,
                &context.external_event_id,
                &context.payment_provider,
                &context.event_type,
                &context.payload,
            )
            .await?;

        match idempotency_result {
            IdempotencyResult::Claimed { event_id } => {
                tx.commit()
                    .await
                    .map_err(|e| CoreError::DatabaseError(e.to_string()))?;

                let handler_result = handler(&context).await;

                match handler_result {
                    Ok(()) => {
                        self.event_repository.mark_event_processed(event_id).await?;
                        Ok(WebhookProcessResult::Processed { event_id })
                    }
                    Err(err) => {
                        let _ = self.event_repository.mark_event_failed(event_id).await;
                        Err(err)
                    }
                }
            }
            IdempotencyResult::AlreadyProcessed { event_id } => {
                tx.commit()
                    .await
                    .map_err(|e| CoreError::DatabaseError(e.to_string()))?;

                Ok(WebhookProcessResult::Skipped { event_id })
            }
            IdempotencyResult::InProgress { event_id } => {
                tx.commit()
                    .await
                    .map_err(|e| CoreError::DatabaseError(e.to_string()))?;

                Ok(WebhookProcessResult::InProgress { event_id })
            }
        }
    }

    /// False when the event has not been processed or does not exist.
    pub async fn is_event_processed(
        &self,
        external_event_id: &str,
        payment_provider: &str,
    ) -> Result<bool, CoreError> {
        self.event_repository
            .is_event_processed(external_event_id, payment_provider)
            .await
    }
}
