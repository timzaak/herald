use chrono::{DateTime, Utc};
use serde_json::Value;
use uuid::Uuid;

use super::entities::PurchaseHistoryRow;
use super::entities::{PaymentAttempt, PaymentAttemptStatus};
use crate::billing::BillingType;
use crate::common::entities::app_errors::CoreError;
use crate::points::CapturedRuleRef;

/// The repository resolves matching distribution rules at creation and atomically writes the
/// attempt row plus its rule/bucket snapshot (`payment_attempt_point_rules`); first fulfillment
/// replays that snapshot via `CapturedPaymentRules`.
#[derive(Debug, Clone)]
pub struct CreatePaymentAttemptInput {
    pub realm_id: String,
    pub user_id: Uuid,
    pub payment_provider: String,
    pub target_type: String, // "entitlement_mapping" (legacy values "subscription_entitlement" and "points_package" are accepted)
    pub target_id: Uuid,
    pub billing_type: BillingType,
    pub amount: i64,
    pub currency: String,
    pub provider_reference: Option<String>,
    pub metadata: Option<Value>,
    pub is_one_time_role: bool,
}

/// Records an already-completed renewal charge (status `Succeeded`, timestamps =
/// `completed_at`, no fulfillment). Precondition `amount > 0` (DB CHECK) — callers MUST skip
/// zero-yuan cycles.
#[derive(Debug, Clone)]
pub struct RecordRenewalAttemptInput {
    pub realm_id: String,
    pub user_id: Uuid,
    pub payment_provider: String, // "stripe" | "creem"
    pub target_id: Uuid,          // entitlement mapping id
    pub amount: i64,              // smallest currency unit; caller guarantees > 0
    pub currency: String,
    pub provider_reference: String, // idempotency key
    pub completed_at: DateTime<Utc>,
}

#[allow(async_fn_in_trait)]
pub trait PaymentAttemptRepository: Send + Sync {
    async fn create_payment_attempt(
        &self,
        input: CreatePaymentAttemptInput,
    ) -> Result<PaymentAttempt, CoreError>;

    /// `create_payment_attempt` hardcodes checkout semantics (Pending, expires now+2h) which cannot
    /// represent an already-completed renewal; this port sets `status=Succeeded`,
    /// `completed_at=expires_at=input.completed_at`, `target_type=entitlement_mapping`. Does NOT
    /// trigger fulfillment (renewal creates no subscription).
    async fn insert_succeeded_renewal_attempt(
        &self,
        input: RecordRenewalAttemptInput,
    ) -> Result<PaymentAttempt, CoreError>;

    async fn find_payment_attempt_by_id(
        &self,
        realm_id: &str,
        attempt_id: Uuid,
    ) -> Result<Option<PaymentAttempt>, CoreError>;

    /// No realm filter: webhook handlers don't know the realm upfront
    async fn find_payment_attempt_by_id_only(
        &self,
        attempt_id: Uuid,
    ) -> Result<Option<PaymentAttempt>, CoreError>;

    async fn find_payment_attempts_by_user(
        &self,
        realm_id: &str,
        user_id: Uuid,
        limit: u64,
    ) -> Result<Vec<PaymentAttempt>, CoreError>;

    async fn find_payment_attempt_by_provider_reference(
        &self,
        provider: &str,
        reference: &str,
    ) -> Result<Option<PaymentAttempt>, CoreError>;

    async fn update_payment_attempt(
        &self,
        attempt: PaymentAttempt,
    ) -> Result<PaymentAttempt, CoreError>;

    async fn update_payment_attempt_with_status_guard(
        &self,
        attempt: PaymentAttempt,
        expected_status: PaymentAttemptStatus,
    ) -> Result<PaymentAttempt, CoreError>;

    async fn list_expired_attempts(
        &self,
        before: DateTime<Utc>,
    ) -> Result<Vec<PaymentAttempt>, CoreError>;

    async fn list_purchase_history(
        &self,
        realm_id: &str,
        user_id: Option<Uuid>,
        payment_provider: Option<&str>,
        start_date: Option<&str>,
        end_date: Option<&str>,
        page: u64,
        page_size: u64,
    ) -> Result<(Vec<PurchaseHistoryRow>, i64), CoreError>;

    /// M3 anti-repeat gate (design §5.4): a user who already succeeded a one_time+role purchase
    /// is blocked from re-buying that target.
    async fn has_succeeded_attempt(
        &self,
        user_id: Uuid,
        target_id: Uuid,
    ) -> Result<bool, CoreError>;

    /// Rule/bucket snapshot frozen at purchase creation — a rule disabled after capture is still
    /// returned, so an already-paid attempt completes its captured grant set regardless of later
    /// rule changes. Empty vec = matched no rules at creation (valid zero-result event).
    async fn find_captured_rule_refs(
        &self,
        realm_id: &str,
        attempt_id: Uuid,
    ) -> Result<Vec<CapturedRuleRef>, CoreError>;
}
