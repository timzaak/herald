use serde_json::Value;

use crate::common::entities::app_errors::CoreError;

/// Compensates missed webhook events; implemented by api-billing, consumed by Worker via trait object
pub trait WebhookEventProcessor: Send + Sync {
    /// Reprocess a missed webhook event. Must skip Redis idempotency (rely on DB `payment_event`
    /// only) and HTTP-layer concerns; route by payment_provider + event_type.
    fn reprocess_event<'a>(
        &'a self,
        realm_id: &'a str,
        payment_provider: &'a str,
        event_type: &'a str,
        payload: &'a Value,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), CoreError>> + Send + 'a>>;
}
