// Credit Bucket domain DTOs (infra bucket-directory CRUD → api-billing). Intentionally NO
// `is_default` field: registration routing is expressed by `realm_registration` rules; a bucket is
// referenced by zero or more rules (surfaced as `rule_references`).

use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::common::entities::app_errors::CoreError;
use crate::points::DistributionRuleReference;

/// Mirrors `credit_buckets` columns minus audit timestamps
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreditBucket {
    pub id: Uuid,
    pub realm_id: String,
    /// Matches `^[a-z0-9-]{1,64}$` (DB CHECK constraint `chk_credit_buckets_key`).
    pub bucket_key: String,
    pub name: String,
    pub description: Option<String>,
    pub display_order: i32,
    pub enabled: bool,
}

/// Coverage set (`client_app_ids`) MUST be non-empty (handler enforces 400 on empty)
#[derive(Debug, Clone)]
pub struct CreateCreditBucketInput {
    pub realm_id: String,
    pub bucket_key: String,
    pub name: String,
    pub description: Option<String>,
    pub display_order: i32,
    pub enabled: bool,
    /// Coverage set — at least one entry required.
    pub client_app_ids: Vec<Uuid>,
}

/// All provided fields replace stored state; the coverage set is fully replaced, not merged.
/// Coverage changes don't retroactively reclaim balances — only future routing is affected.
#[derive(Debug, Clone)]
pub struct UpdateCreditBucketInput {
    pub realm_id: String,
    pub bucket_id: Uuid,
    pub name: String,
    pub description: Option<String>,
    pub display_order: i32,
    pub enabled: bool,
    /// Replacement coverage set — at least one entry required.
    pub client_app_ids: Vec<Uuid>,
}

/// Bucket + client app ids + referencing rules; `rule_references` aggregates `entitlement_mapping`
/// and `realm_registration` owners — empty = no rule targets this bucket.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreditBucketDetail {
    #[serde(flatten)]
    pub bucket: CreditBucket,
    pub client_app_ids: Vec<Uuid>,
    pub rule_references: Vec<DistributionRuleReference>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreditBucketListItem {
    #[serde(flatten)]
    pub bucket: CreditBucket,
    pub covered_client_app_count: i64,
    pub rule_reference_count: i64,
}

/// Per-credit-type balance totals for a bucket; keys follow the `credit_type` DB enum values, missing types default to 0
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BucketByCreditType {
    pub topup: i64,
    pub subscription: i64,
    pub registration: i64,
    pub free_periodic: i64,
    pub granted: i64,
}

impl BucketByCreditType {
    pub fn total(&self) -> i64 {
        self.topup
            .saturating_add(self.subscription)
            .saturating_add(self.registration)
            .saturating_add(self.free_periodic)
            .saturating_add(self.granted)
    }
}

/// One row in the overview matrix (per bucket × credit type).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreditBucketOverviewRow {
    pub bucket_id: Uuid,
    pub name: String,
    pub enabled: bool,
    pub by_credit_type: BucketByCreditType,
    pub bucket_total: i64,
}

/// Rows per bucket (disabled buckets kept) plus a SEPARATE `grand_total` — intentionally a sibling
/// field, not mixed into `rows`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreditBucketOverview {
    pub rows: Vec<CreditBucketOverviewRow>,
    pub grand_total: BucketByCreditType,
}

/// Structured bodies for api-billing error contracts; convertible to `CoreError` for uniform
/// propagation, handlers translate back via `ApiError::conflict_json`.
#[derive(Debug, Clone, Error)]
pub enum CreditBucketError {
    /// Unique index `uq_credit_buckets_realm_key` collision → HTTP 400 `bucket_key_duplicate`
    #[error("bucket_key_duplicate: bucketKey already exists in realm {realm_id}")]
    BucketKeyDuplicate { realm_id: String },

    /// Delete refused: bucket in use (subscriptions / wallets with balance / rules / history) → 409 `bucket_in_use`
    #[error(
        "credit bucket {bucket_id} is in use ({active_subscriptions} active subscriptions, {holders_with_balance} wallets with balance, {rule_references} rule/quota references, {history_references} historical references)"
    )]
    BucketInUse {
        bucket_id: Uuid,
        active_subscriptions: i64,
        holders_with_balance: i64,
        rule_references: i64,
        history_references: i64,
    },

    /// Passthrough for non-structured errors; handlers map back to the wrapped `CoreError`
    #[error(transparent)]
    Other(#[from] CoreError),
}

impl From<CreditBucketError> for CoreError {
    fn from(err: CreditBucketError) -> Self {
        match err {
            CreditBucketError::Other(inner) => inner,
            // BucketKeyDuplicate is 400, not 409 — mirrors api-billing's structured-body mapping
            CreditBucketError::BucketKeyDuplicate { realm_id: _ } => {
                CoreError::BadRequest(err.to_string())
            }
            // Preserve the structured message; handlers needing the body match on CreditBucketError first
            other => CoreError::Conflict(other.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// total() is the value surfaced as `bucketTotal` and aggregated into `grand_total` — a wrong
    /// sum misleads the admin overview and user balances.
    #[test]
    fn bucket_by_credit_type_total_sums_all_types() {
        let by_type = BucketByCreditType {
            topup: 100,
            subscription: 200,
            registration: 50,
            free_periodic: 30,
            granted: 20,
        };
        assert_eq!(by_type.total(), 400);
        assert_eq!(BucketByCreditType::default().total(), 0);
    }

    /// Saturating add guards i64 overflow when summing across many wallets (naive `+` would panic/wrap)
    #[test]
    fn bucket_by_credit_type_total_saturates_on_overflow() {
        let by_type = BucketByCreditType {
            topup: i64::MAX - 10,
            subscription: 100,
            registration: 0,
            free_periodic: 0,
            granted: 0,
        };
        assert_eq!(by_type.total(), i64::MAX);
    }

    /// `Other` preserves the wrapped `CoreError` on round-trip so not-found/DB errors keep their status mapping
    #[test]
    fn credit_bucket_error_other_round_trips_core_error() {
        let original = CoreError::NotFound;
        let bucket_err: CreditBucketError = original.clone().into();
        let back: CoreError = bucket_err.into();
        assert_eq!(back, original);
    }

    /// `BucketInUse` must stay a 409 so handlers can map it to a `bucket_in_use` body
    #[test]
    fn structured_bucket_errors_map_to_conflict_status() {
        let in_use = CreditBucketError::BucketInUse {
            bucket_id: Uuid::nil(),
            active_subscriptions: 1,
            holders_with_balance: 2,
            rule_references: 0,
            history_references: 0,
        };
        let core: CoreError = in_use.into();
        assert!(matches!(core, CoreError::Conflict(_)));
    }

    /// `BucketKeyDuplicate` must map to 400, not 409
    #[test]
    fn bucket_key_duplicate_maps_to_bad_request() {
        let dup = CreditBucketError::BucketKeyDuplicate {
            realm_id: "r1".into(),
        };
        let core: CoreError = dup.into();
        assert!(matches!(core, CoreError::BadRequest(_)));
    }
}
