use crate::common::entities::app_errors::CoreError;

/// M3 anti-repeat marker (design §5.4) riding on `CoreError::Conflict("<MARKER><key>")` — there is
/// no dedicated PurchaseError enum. The API handler parses the prefix into a structured 409
/// `{ "code": "already_owned", "entitlementKey": <key> }`.
pub const ALREADY_OWNED_MARKER: &str = "already_owned:";

pub trait PurchaseErrorExt {
    fn plan_not_found(plan_id: &str) -> Self;

    fn already_fulfilled(attempt_id: &str) -> Self;

    /// Carries `ALREADY_OWNED_MARKER` + key on `CoreError::Conflict` (structured 409 body)
    fn already_owned(entitlement_key: &str) -> Self;

    fn points_grant_failed(reason: &str) -> Self;

    fn subscription_creation_failed(reason: &str) -> Self;
}

impl PurchaseErrorExt for CoreError {
    fn plan_not_found(plan_id: &str) -> Self {
        tracing::debug!("Subscription plan not found: {}", plan_id);
        CoreError::NotFound
    }

    fn already_fulfilled(attempt_id: &str) -> Self {
        tracing::debug!(
            "Fulfillment already completed for payment attempt: {}",
            attempt_id
        );
        CoreError::Conflict(format!(
            "Payment attempt {} is already fulfilled",
            attempt_id
        ))
    }

    fn already_owned(entitlement_key: &str) -> Self {
        tracing::debug!(
            "One-time role entitlement already owned: {}",
            entitlement_key
        );
        CoreError::Conflict(format!("{ALREADY_OWNED_MARKER}{entitlement_key}"))
    }

    fn points_grant_failed(reason: &str) -> Self {
        tracing::debug!("Failed to grant points: {}", reason);
        CoreError::InternalServerError(format!("Points grant failed: {}", reason))
    }

    fn subscription_creation_failed(reason: &str) -> Self {
        tracing::debug!("Failed to create subscription: {}", reason);
        CoreError::InternalServerError(format!("Subscription creation failed: {}", reason))
    }
}

pub type PurchaseResult<T> = Result<T, CoreError>;
