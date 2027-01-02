use std::sync::Arc;

use sqlx::PgPool;
use tracing::{error, info, warn};
use uuid::Uuid;

use herald_core::domain::billing::compensation::WebhookEventProcessor;

/// Result of a payment-event retry sweep.
#[derive(Debug, Default)]
pub struct RetryStats {
    pub scanned: usize,
    pub reprocessed: usize,
    pub failed: usize,
    pub capped: usize,
}

/// Reliability backstop for the ImmediateCancel role revoke (BE-D05): a webhook the API failed to
/// process is retried and escalated for manual review if automatic retries are exhausted.
/// Safe to run alongside `WebhookCompensationJob` — `reprocess_event` is idempotent.
pub struct PaymentEventRetryJob {
    pg_pool: PgPool,
    processor: Arc<dyn WebhookEventProcessor>,
    batch_size: i64,
    backoff_secs: i64,
    max_retries: i32,
}

impl PaymentEventRetryJob {
    pub fn new(
        pg_pool: PgPool,
        processor: Arc<dyn WebhookEventProcessor>,
        batch_size: i64,
        backoff_secs: i64,
        max_retries: i32,
    ) -> Self {
        Self {
            pg_pool,
            processor,
            batch_size,
            backoff_secs,
            max_retries,
        }
    }

    #[tracing::instrument(
        // Governance: root span (no inbound context); only the low-cardinality job name is recorded.
        skip(self),
        fields(job.name = "payment_event_retry")
    )]
    pub async fn run(&self) -> anyhow::Result<RetryStats> {
        let mut stats = RetryStats::default();

        // NULL next_retry_at = eligible for immediate retry; a future value is still cooling down.
        // `iap_%` rows are client receipt-submission dedup rows with no provider-replayable payload:
        // sweeping them would only produce an eternal BadRequest backoff loop (recovery is
        // user-resubmission-driven via the submit handler's conflict branch).
        let rows: Vec<(Uuid, String, String, String, serde_json::Value)> = sqlx::query_as(
            r#"
            SELECT id, realm_id, payment_provider, event_type, payload
            FROM payment_event
            WHERE processed = false
              AND event_type NOT LIKE 'iap\_%'
              AND (next_retry_at IS NULL OR next_retry_at <= NOW())
              AND retry_count < $2
            ORDER BY created_at
            LIMIT $1
            "#,
        )
        .bind(self.batch_size)
        .bind(self.max_retries)
        .fetch_all(&self.pg_pool)
        .await?;

        stats.scanned = rows.len();

        for (id, realm_id, payment_provider, event_type, payload) in &rows {
            match self
                .processor
                .reprocess_event(realm_id, payment_provider, event_type, payload)
                .await
            {
                Ok(()) => {
                    // Flip processed=true and clear the processing lease so the webhook in-flight path skips it.
                    if let Err(e) = sqlx::query(
                        "UPDATE payment_event \
                         SET processed = true, processing_started_at = NULL \
                         WHERE id = $1",
                    )
                    .bind(id)
                    .execute(&self.pg_pool)
                    .await
                    {
                        error!(
                            payment_event_id = %id,
                            error = %e,
                            "Failed to mark payment_event processed after successful retry"
                        );
                        stats.failed = stats.failed.saturating_add(1);
                        continue;
                    }
                    stats.reprocessed = stats.reprocessed.saturating_add(1);
                }
                Err(e) => {
                    // Only the worker crossing the limit escalates, even if sweeps overlap.
                    match sqlx::query_scalar::<_, i32>(
                        "UPDATE payment_event
                         SET next_retry_at = NOW() + ($1 * INTERVAL '1 second'),
                             retry_count = retry_count + 1
                         WHERE id = $2 AND processed = false AND retry_count < $3
                         RETURNING retry_count",
                    )
                    .bind(self.backoff_secs)
                    .bind(id)
                    .bind(self.max_retries)
                    .fetch_optional(&self.pg_pool)
                    .await
                    {
                        Ok(Some(count)) if count == self.max_retries => {
                            stats.capped = stats.capped.saturating_add(1);
                            error!(
                                needs_manual_review = true,
                                payment_event_id = %id,
                                realm_id = %realm_id,
                                payment_provider = %payment_provider,
                                event_type = %event_type,
                                retry_count = count,
                                error = %e,
                                "Payment event retry limit reached, leaving event unprocessed"
                            );
                        }
                        Ok(Some(_)) => warn!(
                            payment_event_id = %id,
                            realm_id = %realm_id,
                            payment_provider = %payment_provider,
                            event_type = %event_type,
                            error = %e,
                            backoff_secs = self.backoff_secs,
                            "Reprocessing payment_event failed; scheduling retry"
                        ),
                        Ok(None) => {}
                        Err(update_err) => error!(
                            payment_event_id = %id,
                            error = %update_err,
                            "Failed to record payment_event retry failure"
                        ),
                    }
                    stats.failed = stats.failed.saturating_add(1);
                }
            }
        }

        info!(
            scanned = stats.scanned,
            reprocessed = stats.reprocessed,
            failed = stats.failed,
            capped = stats.capped,
            "Payment event retry sweep completed"
        );

        Ok(stats)
    }
}
