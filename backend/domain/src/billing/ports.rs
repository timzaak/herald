use std::future::Future;

use uuid::Uuid;

use crate::billing::{
    BatchMappingError, BatchUpdateMappingsInput, BatchUpdateResult, EntitlementMapping,
    FeatureFacts, PaymentEvent, Subscription, SubscriptionHistoryEvent, SubscriptionHistoryQuery,
};
use crate::common::entities::app_errors::CoreError;
use crate::points::{PointsDistributionRule, RuleUpsert};

pub trait BillingRepository: Send + Sync {
    fn create_subscription(
        &self,
        sub: Subscription,
    ) -> impl Future<Output = Result<Subscription, CoreError>> + Send;

    fn find_by_realm_id(
        &self,
        realm_id: &str,
    ) -> impl Future<Output = Result<Option<Subscription>, CoreError>> + Send;

    fn find_by_external_subscription_id(
        &self,
        external_sub_id: &str,
        provider: &str,
    ) -> impl Future<Output = Result<Option<Subscription>, CoreError>> + Send;

    fn find_subscription_by_id(
        &self,
        subscription_id: Uuid,
    ) -> impl Future<Output = Result<Option<Subscription>, CoreError>> + Send;

    fn update_subscription(
        &self,
        sub: Subscription,
    ) -> impl Future<Output = Result<Subscription, CoreError>> + Send;

    /// Atomically advances a subscription's renewal period to `Active` only if its
    /// current DB status is not `canceled`, preventing a racing `DID_RENEW` from
    /// resurrecting a concurrently refunded/revoked subscription. Returns `true`
    /// when a row was updated, `false` when the row is missing or already `canceled`.
    fn advance_renewal_period_if_not_canceled(
        &self,
        subscription_id: Uuid,
        period_start: chrono::DateTime<chrono::Utc>,
        period_end: chrono::DateTime<chrono::Utc>,
        now: chrono::DateTime<chrono::Utc>,
    ) -> impl Future<Output = Result<bool, CoreError>> + Send;

    fn create_payment_event(
        &self,
        event: PaymentEvent,
    ) -> impl Future<Output = Result<PaymentEvent, CoreError>> + Send;

    /// Idempotency lookup by realm + external event ID + provider: realms sharing one provider
    /// account receive the same external event id independently, so realm is part of the key.
    fn find_payment_event_by_external_id(
        &self,
        realm_id: &str,
        external_event_id: &str,
        payment_provider: &str,
    ) -> impl Future<Output = Result<Option<PaymentEvent>, CoreError>> + Send;

    fn mark_payment_event_processed(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    /// Atomically claim a payment_event for a recovery re-run: the in-flight lease
    /// (`processing_started_at`) must be absent or older than `stale_after_secs` (prior run died
    /// mid-flight). `true` = caller won; the lease moves to now so concurrent losers must not double-run.
    fn claim_payment_event_for_processing(
        &self,
        id: Uuid,
        stale_after_secs: i64,
    ) -> impl Future<Output = Result<bool, CoreError>> + Send;

    /// Release the in-flight lease (NULL `processing_started_at`) after a failed run so the next
    /// recovery attempt can claim immediately instead of waiting out the stale window.
    fn release_payment_event_lease(
        &self,
        id: Uuid,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn cancel_subscription(
        &self,
        subscription_id: Uuid,
        cancel_at_period_end: bool,
    ) -> impl Future<Output = Result<Subscription, CoreError>> + Send;

    fn cancel_subscriptions_by_external_id(
        &self,
        realm_id: &str,
        user_id: Uuid,
        external_subscription_id: &str,
    ) -> impl Future<Output = Result<u64, CoreError>> + Send;

    fn cancel_subscriptions_by_entitlement_key(
        &self,
        realm_id: &str,
        user_id: Uuid,
        entitlement_key: &str,
    ) -> impl Future<Output = Result<u64, CoreError>> + Send;

    /// A user's in-effect subscriptions in a realm (access-granting statuses); used by account
    /// self-delete to cancel in-effect subscriptions post-transaction.
    fn list_active_subscriptions_by_user(
        &self,
        realm_id: &str,
        user_id: Uuid,
    ) -> impl Future<Output = Result<Vec<Subscription>, CoreError>> + Send;

    /// ALL of a user's subscriptions in a realm, newest first, 1-based paging. Returns (rows, total,
    /// has_access_anywhere) — the third is an EXISTS over the full row set with `has_access`
    /// semantics, unaffected by the page. User-facing read; `list_active_subscriptions_by_user` is
    /// the protection-guard set (includes past_due).
    fn list_user_subscriptions(
        &self,
        realm_id: &str,
        user_id: Uuid,
        page: u64,
        page_size: u64,
    ) -> impl Future<Output = Result<(Vec<Subscription>, u64, bool), CoreError>> + Send;

    fn save_history_event(
        &self,
        event: SubscriptionHistoryEvent,
    ) -> impl Future<Output = Result<SubscriptionHistoryEvent, CoreError>> + Send;

    fn get_subscription_history(
        &self,
        realm_id: &str,
        subscription_id: &Uuid,
    ) -> impl Future<Output = Result<Vec<SubscriptionHistoryEvent>, CoreError>> + Send;

    /// Returns (events, total_count)
    fn list_subscription_history(
        &self,
        realm_id: &str,
        query: SubscriptionHistoryQuery,
    ) -> impl Future<Output = Result<(Vec<SubscriptionHistoryEvent>, u64), CoreError>> + Send;

    fn create_entitlement_mapping(
        &self,
        mapping: EntitlementMapping,
    ) -> impl Future<Output = Result<EntitlementMapping, CoreError>> + Send;

    fn find_entitlement_mapping_by_id(
        &self,
        mapping_id: Uuid,
    ) -> impl Future<Output = Result<Option<EntitlementMapping>, CoreError>> + Send;

    fn list_entitlement_mappings(
        &self,
        realm_id: &str,
        payment_provider: Option<&str>,
        enabled: Option<bool>,
        page: Option<u64>,
        page_size: Option<u64>,
    ) -> impl Future<Output = Result<(Vec<EntitlementMapping>, u64), CoreError>> + Send;

    fn update_entitlement_mapping(
        &self,
        mapping: EntitlementMapping,
    ) -> impl Future<Output = Result<EntitlementMapping, CoreError>> + Send;

    /// Upsert an entitlement mapping by (realm_id, payment_provider, external_product_id)
    fn upsert_entitlement_mapping(
        &self,
        mapping: EntitlementMapping,
    ) -> impl Future<Output = Result<EntitlementMapping, CoreError>> + Send;

    /// `external_price_id`: Stripe passes `Some(price_id)`; Creem (product-level) passes `None` →
    /// `IS NULL`, relying on the `NULLS NOT DISTINCT` unique constraint (`20260607_product_reduce.sql`) for dedup.
    fn find_entitlement_mapping_by_provider_product_price(
        &self,
        realm_id: &str,
        payment_provider: &str,
        external_product_id: &str,
        external_price_id: Option<&str>,
    ) -> impl Future<Output = Result<Option<EntitlementMapping>, CoreError>> + Send;

    fn find_entitlement_mapping_by_key(
        &self,
        realm_id: &str,
        entitlement_key: &str,
    ) -> impl Future<Output = Result<Option<EntitlementMapping>, CoreError>> + Send;

    /// Webhook resolution chain step 3.b: re-locate the mapping by metadata `herald_entitlement_key`
    /// when the (provider, product, price) lookup missed; disambiguates to the price-level row under
    /// shared-key + multiple prices. `None` price → `IS NULL` (Creem).
    fn find_entitlement_mapping_by_key_price(
        &self,
        realm_id: &str,
        entitlement_key: &str,
        external_price_id: Option<&str>,
    ) -> impl Future<Output = Result<Option<EntitlementMapping>, CoreError>> + Send;

    /// Webhook resolution chain step 3.c: detect the ambiguous multi-price case (>1 row) when metadata is missing
    fn list_entitlement_mappings_by_provider_product(
        &self,
        realm_id: &str,
        payment_provider: &str,
        external_product_id: &str,
    ) -> impl Future<Output = Result<Vec<EntitlementMapping>, CoreError>> + Send;

    fn list_one_time_mappings(
        &self,
        realm_id: &str,
    ) -> impl Future<Output = Result<Vec<EntitlementMapping>, CoreError>> + Send;

    /// Enabled Stripe rows for a key, realm-scoped; backs currency-set aggregation and by-currency
    /// default-price resolution. Creem/IAP rows excluded (pricing is provider/store-side).
    fn find_enabled_stripe_mappings_by_entitlement(
        &self,
        realm_id: &str,
        entitlement_key: &str,
    ) -> impl Future<Output = Result<Vec<EntitlementMapping>, CoreError>> + Send;

    /// Traces stored payment events (e.g. checkout.session.completed) to the associated external subscription ID
    fn find_external_subscription_id_by_payment_intent(
        &self,
        payment_intent: &str,
        provider: &str,
        realm_id: &str,
    ) -> impl Future<Output = Result<Option<String>, CoreError>> + Send;

    /// Returns (subscriptions, total_count)
    fn list_subscriptions(
        &self,
        realm_id: &str,
        entitlement_key: Option<&str>,
        status: Option<&str>,
        payment_provider: Option<&str>,
        page: u64,
        page_size: u64,
    ) -> impl Future<Output = Result<(Vec<Subscription>, u64), CoreError>> + Send;

    fn check_feature_facts(
        &self,
        realm_id: &str,
        pool: &sqlx::PgPool,
    ) -> impl Future<Output = Result<FeatureFacts, CoreError>> + Send;

    /// Atomically batch-upsert ALL price rows for one product in a single transaction: reject the
    /// WHOLE batch with [`BatchMappingError::ActiveSubscriptionLock`] if any row disables while
    /// protected by an active subscription. `entitlement_key` is provider-owned/read-only here;
    /// tampered `mapping_id` surfaces as [`BatchMappingError::MappingNotInGroup`].
    fn batch_update_mappings(
        &self,
        input: BatchUpdateMappingsInput,
    ) -> impl Future<Output = Result<BatchUpdateResult, BatchMappingError>> + Send;

    /// rule upserted under it; any error rolls back both (DEC-005 atomic upsert).
    fn create_entitlement_mapping_with_rules(
        &self,
        mapping: EntitlementMapping,
        rules: Vec<RuleUpsert>,
    ) -> impl Future<Output = Result<EntitlementMapping, CoreError>> + Send;

    /// Atomically upsert a mapping's base fields + rule set (DEC-005): `id = None` rules are created,
    /// `id = Some(existing)` updated (must belong to this mapping, else `distribution_rule_conflict`),
    /// rules absent from the set left untouched (DEC-007: referenced rules never hard-deleted —
    /// disabling needs explicit `enabled = false`). One transaction, all-or-nothing.
    fn upsert_mapping_with_rules(
        &self,
        realm_id: &str,
        mapping: EntitlementMapping,
        rules: Vec<RuleUpsert>,
    ) -> impl Future<Output = Result<EntitlementMapping, CoreError>> + Send;

    /// All rules owned by a mapping (enabled and disabled), ordered by (display_order, id); empty vec when none
    fn find_mapping_rules(
        &self,
        realm_id: &str,
        mapping_id: Uuid,
    ) -> impl Future<Output = Result<Vec<PointsDistributionRule>, CoreError>> + Send;

    /// Atomically upsert the realm's registration rule set (DEC-005); same upsert/disable semantics
    /// as [`Self::upsert_mapping_with_rules`] for the `RealmRegistration` owner. Returns the full
    /// current set ordered by (display_order, id).
    fn upsert_registration_rules(
        &self,
        realm_id: &str,
        rules: Vec<RuleUpsert>,
    ) -> impl Future<Output = Result<Vec<PointsDistributionRule>, CoreError>> + Send;

    /// All registration rules (enabled and disabled), ordered by (display_order, id); empty vec when unconfigured
    fn find_registration_rules(
        &self,
        realm_id: &str,
    ) -> impl Future<Output = Result<Vec<PointsDistributionRule>, CoreError>> + Send;
}
