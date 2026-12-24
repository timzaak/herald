use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::common::entities::app_errors::CoreError;
use crate::payment_attempt::PaymentAttempt;

/// `point_grants`: zero to many grants from the distribution rule executor, one per matched rule
/// (rule id, bucket, concrete `result_id`, credit type). Quota grants carry `points = None`; no
/// matched rules = empty array.
#[derive(Clone, Debug, PartialEq)]
pub struct FulfillmentResult {
    pub fulfillment_type: FulfillmentType,
    pub subscription_id: Option<Uuid>,
    pub point_grants: Vec<PointsGrant>,
    pub granted_at: DateTime<Utc>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum FulfillmentType {
    SubscriptionCreated,
    SubscriptionUpdated,
    PointsGranted,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PointsGrant {
    pub rule_id: Uuid,
    pub bucket_id: Uuid,
    pub result_id: Uuid,
    pub points_type: String, // "subscription_credit" / "topup_credit" / ...
    pub points: Option<i64>,
    pub description: String,
}

#[allow(async_fn_in_trait)]
pub trait FulfillmentService: Send + Sync {
    async fn fulfill_subscription_purchase(
        &self,
        attempt: &PaymentAttempt,
        provider_transaction_id: String,
    ) -> Result<FulfillmentResult, CoreError>;

    /// Fulfill a one-time purchase (e.g. topup_credit via entitlement mapping)
    async fn fulfill_one_time_purchase(
        &self,
        attempt: &PaymentAttempt,
        provider_transaction_id: String,
    ) -> Result<FulfillmentResult, CoreError>;

    /// Non-renewing: `current_period_end = now + service_duration_days`. Idempotent on
    /// `external_subscription_id`.
    async fn fulfill_non_renewing_purchase(
        &self,
        attempt: &PaymentAttempt,
        provider_transaction_id: String,
    ) -> Result<FulfillmentResult, CoreError>;
}
