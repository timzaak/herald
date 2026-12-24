use std::sync::Arc;

use crate::authentication::Identity;
use crate::billing::entities::EntitlementMapping;
use crate::billing::policies::BillingPolicy;
use crate::billing::ports::BillingRepository;
use crate::common::entities::app_errors::CoreError;
use crate::common::policies::ensure_policy;
use crate::points::{DistributionRuleOwner, RuleUpsert, validate_rule_for_owner};

/// Accepted by the generic `POST /api/bill/{realmId}/entitlement-mappings` endpoint for any provider
/// (IAP, Stripe, Creem): identity fields non-optional, the rest defaults. The
/// `uq_pem_realm_provider_product_price` unique constraint is enforced by the repository → 409 at
/// the HTTP layer. `point_rules` empty/None is a valid "no points grant" mapping (role-only).
#[derive(Debug, Clone)]
pub struct CreateEntitlementMappingInput {
    pub payment_provider: String,
    pub external_product_id: String,
    /// Stripe Price ID for Stripe; `None` for IAP / Creem (price-less).
    pub external_price_id: Option<String>,
    pub entitlement_key: String,
    pub billing_type: crate::billing::entities::BillingType,
    /// Required when `billing_type == Recurring`
    pub billing_period: Option<String>,
    /// Non-renewing service-period length (days); required >= 1 when `billing_type` is NonRenewing
    pub service_duration_days: Option<i64>,
    /// Initial rules owned by the new mapping (`None`/empty = no points grant); each validated
    /// against the mapping's `billing_type` before persistence.
    pub point_rules: Vec<RuleUpsert>,
    /// Roles auto-granted on payment success
    pub granted_role_ids: Vec<uuid::Uuid>,
    /// Manual price in minor units (e.g. fen for CNY), WeChat only (no hosted catalog); lands in the
    /// same `provider_product_info` keys the Stripe/Creem sync writes. Rejected for other providers.
    pub price: Option<i64>,
    /// ISO 4217 currency code for the manual price, WeChat only
    pub currency: Option<String>,
    pub enabled: bool,
}

pub struct EntitlementMappingService<R, P>
where
    R: BillingRepository,
    P: BillingPolicy,
{
    repository: Arc<R>,
    policy: Arc<P>,
}

impl<R, P> EntitlementMappingService<R, P>
where
    R: BillingRepository + Send + Sync,
    P: BillingPolicy,
{
    pub fn new(repository: Arc<R>, policy: Arc<P>) -> Self {
        Self { repository, policy }
    }

    pub async fn list_mappings(
        &self,
        identity: Identity,
        realm_id: &str,
        payment_provider: Option<&str>,
        enabled: Option<bool>,
        page: Option<u64>,
        page_size: Option<u64>,
    ) -> Result<(Vec<EntitlementMapping>, u64), CoreError> {
        ensure_policy(
            self.policy.can_view_billing(identity.clone()).await,
            "Insufficient permissions to view billing",
        )?;

        if !identity.has_access_to_realm(realm_id) {
            return Err(CoreError::Forbidden(
                "Access denied: cannot access billing from a different realm".to_string(),
            ));
        }

        self.repository
            .list_entitlement_mappings(realm_id, payment_provider, enabled, page, page_size)
            .await
    }

    pub async fn get_mapping(
        &self,
        identity: Identity,
        realm_id: &str,
        mapping_id: uuid::Uuid,
    ) -> Result<EntitlementMapping, CoreError> {
        ensure_policy(
            self.policy.can_view_billing(identity.clone()).await,
            "Insufficient permissions to view billing",
        )?;

        if !identity.has_access_to_realm(realm_id) {
            return Err(CoreError::Forbidden(
                "Access denied: cannot access billing from a different realm".to_string(),
            ));
        }

        let mapping = self
            .repository
            .find_entitlement_mapping_by_id(mapping_id)
            .await?
            .ok_or(CoreError::EntitlementMappingNotFound)?;

        if mapping.realm_id != realm_id {
            return Err(CoreError::EntitlementMappingNotFound);
        }

        Ok(mapping)
    }

    /// Caller is responsible for enforcing `billing.manage` (+`points.manage` when credit fields
    /// are present), validating `granted_role_ids` realm membership, and `billing_period` presence
    /// for Recurring. Unique-constraint violation surfaces as `CoreError::Conflict` → HTTP 409.
    pub async fn create_mapping(
        &self,
        identity: Identity,
        realm_id: &str,
        input: CreateEntitlementMappingInput,
    ) -> Result<EntitlementMapping, CoreError> {
        ensure_policy(
            self.policy.can_manage_billing(identity.clone()).await,
            "Insufficient permissions to manage billing",
        )?;

        if !identity.has_access_to_realm(realm_id) {
            return Err(CoreError::Forbidden(
                "Access denied: cannot access billing from a different realm".to_string(),
            ));
        }

        Self::validate_entitlement_key(&input.entitlement_key)?;
        if !matches!(
            input.payment_provider.as_str(),
            "stripe" | "creem" | "apple" | "google" | "wechat"
        ) {
            return Err(CoreError::BadRequest(format!(
                "Unsupported payment provider: {}",
                input.payment_provider
            )));
        }
        if matches!(
            input.billing_type,
            crate::billing::entities::BillingType::Recurring
        ) && input.billing_period.as_deref().unwrap_or("").is_empty()
        {
            return Err(CoreError::BadRequest(
                "billing_period is required for recurring billing_type".to_string(),
            ));
        }
        // Channel × billing_type whitelist (PRD pay_model §2.2): WeChat has no auto-renewal, and a
        // Stripe/Creem non_renewing row would be clobbered back to recurring by the next product
        // sync while the duration field lingered.
        validate_provider_billing_type(&input.payment_provider, &input.billing_type)?;

        validate_non_renewing(
            &input.billing_type,
            input.service_duration_days,
            input.billing_period.as_deref(),
        )?;

        let provider_product_info = validate_manual_price(
            &input.payment_provider,
            input.price,
            input.currency.as_deref(),
        )?
        .map(|mut info| {
            // `name` backs the purchase-page display_name; WeChat has no catalog name, seed from the key
            info.as_object_mut()
                .expect("validate_manual_price returns a json! object")
                .insert("name".to_string(), serde_json::json!(input.entitlement_key));
            info
        });

        let now = chrono::Utc::now();
        // Only non_renewing carries a service duration; the field is ignored for other types
        let billing_type = input.billing_type;
        let service_duration_days = match billing_type {
            crate::billing::entities::BillingType::NonRenewing => input.service_duration_days,
            _ => None,
        };
        for rule in &input.point_rules {
            let resolved = rule.clone().into_rule_for_owner(
                realm_id,
                DistributionRuleOwner::EntitlementMapping(uuid::Uuid::nil()),
            );
            validate_rule_for_owner(&resolved, Some(billing_type))?;
        }
        let mapping = EntitlementMapping {
            id: uuid::Uuid::now_v7(),
            realm_id: realm_id.to_string(),
            payment_provider: input.payment_provider,
            external_product_id: input.external_product_id,
            external_price_id: input.external_price_id,
            entitlement_key: input.entitlement_key,
            billing_type: Some(billing_type),
            billing_period: input.billing_period,
            service_duration_days,
            enabled: input.enabled,
            provider_product_info,
            granted_role_ids: input.granted_role_ids,
            synced_at: None,
            created_at: now,
            updated_at: now,
        };

        self.repository
            .create_entitlement_mapping_with_rules(mapping, input.point_rules)
            .await
    }

    pub async fn find_mapping_by_provider_product(
        &self,
        realm_id: &str,
        payment_provider: &str,
        external_product_id: &str,
    ) -> Result<Option<EntitlementMapping>, CoreError> {
        self.repository
            .find_entitlement_mapping_by_provider_product_price(
                realm_id,
                payment_provider,
                external_product_id,
                None,
            )
            .await
    }

    pub async fn find_mapping_by_entitlement_key(
        &self,
        realm_id: &str,
        entitlement_key: &str,
    ) -> Result<Option<EntitlementMapping>, CoreError> {
        self.repository
            .find_entitlement_mapping_by_key(realm_id, entitlement_key)
            .await
    }

    fn validate_entitlement_key(key: &str) -> Result<(), CoreError> {
        if key.is_empty() || key.len() > 64 {
            return Err(CoreError::BadRequest(
                "entitlement_key must be 1-64 characters".to_string(),
            ));
        }
        if !key
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        {
            return Err(CoreError::BadRequest(
                "entitlement_key must match [a-z0-9-]".to_string(),
            ));
        }
        Ok(())
    }
}

/// Non-renewing invariants: `service_duration_days` must be `Some(>= 1)` (US-PM-002 scene 2 → 400)
/// and `billing_period` empty (mutually exclusive billing semantics → 400); no-op for other types.
/// Free function for unit-testability; the PATCH handler applies the equivalent check inline
/// against the stored mapping, reconciling `service_duration_days` with the existing value.
fn validate_non_renewing(
    billing_type: &crate::billing::entities::BillingType,
    service_duration_days: Option<i64>,
    billing_period: Option<&str>,
) -> Result<(), CoreError> {
    if !matches!(
        billing_type,
        crate::billing::entities::BillingType::NonRenewing
    ) {
        return Ok(());
    }
    match service_duration_days {
        Some(days) if (1..=crate::common::MAX_VALIDITY_DAYS).contains(&days) => {}
        _ => {
            return Err(CoreError::BadRequest(format!(
                "service_duration_days is required and must be >= 1 and <= {} for non_renewing billing_type",
                crate::common::MAX_VALIDITY_DAYS
            )));
        }
    }
    if !billing_period.unwrap_or("").is_empty() {
        return Err(CoreError::BadRequest(
            "billing_period must be empty for non_renewing billing_type".to_string(),
        ));
    }
    Ok(())
}

/// Channel × billing_type whitelist: WeChat has no auto-renewal (PRD models its subscriptions as
/// non_renewing); non-renewing is an IAP/WeChat form — PRD pay_model §2.2 does not extend the
/// Stripe/Creem forms, and a non_renewing mapping there would be clobbered back to recurring by the
/// next product sync while the duration field lingered. Free function for testability; the batch
/// update handler reuses it for every row writing a `billing_type` (the bulk UPDATE must not bypass
/// the create-path whitelist). Single-PATCH unaffected — billing_type is immutable on update.
pub fn validate_provider_billing_type(
    payment_provider: &str,
    billing_type: &crate::billing::entities::BillingType,
) -> Result<(), CoreError> {
    if payment_provider == "wechat"
        && matches!(
            billing_type,
            crate::billing::entities::BillingType::Recurring
        )
    {
        return Err(CoreError::BadRequest(
            "recurring billing_type is not supported for WeChat; use non_renewing".to_string(),
        ));
    }
    if matches!(payment_provider, "stripe" | "creem")
        && matches!(
            billing_type,
            crate::billing::entities::BillingType::NonRenewing
        )
    {
        return Err(CoreError::BadRequest(
            "non_renewing billing_type is not supported for Stripe/Creem; it is an IAP/WeChat product form"
                .to_string(),
        ));
    }
    Ok(())
}

/// WeChat is the only provider with a hand-configured price (no hosted catalog): price/currency land
/// in `provider_product_info` with the same keys the Stripe/Creem sync writes; every other provider
/// rejects manual price fields outright (price truth lives in the provider catalog). Returns the
/// JSONB fragment (without `name` — the caller seeds it) or `None`.
fn validate_manual_price(
    payment_provider: &str,
    price: Option<i64>,
    currency: Option<&str>,
) -> Result<Option<serde_json::Value>, CoreError> {
    if payment_provider != "wechat" {
        if price.is_some() || currency.is_some() {
            return Err(CoreError::BadRequest(
                "price/currency can only be configured for WeChat mappings".to_string(),
            ));
        }
        return Ok(None);
    }
    // Without a positive price the WeChat create-order call can never succeed — fail at write time, not checkout
    let price = price.filter(|&p| p >= 1).ok_or_else(|| {
        CoreError::BadRequest(
            "price (minor units) is required and must be >= 1 for WeChat mappings".to_string(),
        )
    })?;
    let currency = currency.ok_or_else(|| {
        CoreError::BadRequest("currency is required for WeChat mappings".to_string())
    })?;
    crate::billing::validate_currency_code(currency)?;
    Ok(Some(serde_json::json!({
        "price": price,
        "currency": currency,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::billing::entities::BillingType;

    #[test]
    fn non_renewing_requires_service_duration_days() {
        // US-PM-002 scene 2 → 400
        let err = validate_non_renewing(&BillingType::NonRenewing, None, None).unwrap_err();
        assert!(matches!(err, CoreError::BadRequest(_)), "got {err:?}");
    }

    #[test]
    fn non_renewing_rejects_zero_or_negative_duration() {
        for bad in [0_i64, -1, -5] {
            let err =
                validate_non_renewing(&BillingType::NonRenewing, Some(bad), None).unwrap_err();
            assert!(
                matches!(err, CoreError::BadRequest(_)),
                "value {bad} accepted"
            );
        }
    }

    #[test]
    fn non_renewing_accepts_positive_duration_without_period() {
        assert!(validate_non_renewing(&BillingType::NonRenewing, Some(30), None,).is_ok());
        assert!(validate_non_renewing(&BillingType::NonRenewing, Some(1), Some(""),).is_ok());
    }

    #[test]
    fn non_renewing_rejects_billing_period_as_mutually_exclusive() {
        let err = validate_non_renewing(&BillingType::NonRenewing, Some(30), Some("monthly"))
            .unwrap_err();
        assert!(matches!(err, CoreError::BadRequest(_)), "got {err:?}");
    }

    #[test]
    fn non_renewing_validation_is_noop_for_other_billing_types() {
        assert!(validate_non_renewing(&BillingType::Recurring, None, Some("monthly"),).is_ok());
        assert!(validate_non_renewing(&BillingType::OneTime, None, None,).is_ok());
    }

    #[test]
    fn billing_type_stays_immutable_on_update_path() {
        // The update path resolves duration against the EXISTING billing_type (never the request),
        // so a non_renewing mapping cannot be silently downgraded; pins the resolved-type branch.
        assert!(validate_non_renewing(&BillingType::Recurring, None, None,).is_ok());
        assert!(validate_non_renewing(&BillingType::NonRenewing, None, None,).is_err());
    }

    #[test]
    fn provider_billing_type_rejects_stripe_creem_non_renewing() {
        // PRD pay_model §2.2: non-renewing is an IAP/WeChat form; a Stripe/Creem non_renewing row
        // would drift (sync rewrites billing_type to recurring while the duration field lingers)
        for provider in ["stripe", "creem"] {
            let err =
                validate_provider_billing_type(provider, &BillingType::NonRenewing).unwrap_err();
            assert!(
                matches!(err, CoreError::BadRequest(_)),
                "{provider} non_renewing accepted"
            );
            assert!(validate_provider_billing_type(provider, &BillingType::OneTime).is_ok());
            assert!(validate_provider_billing_type(provider, &BillingType::Recurring).is_ok());
        }
    }

    #[test]
    fn provider_billing_type_keeps_wechat_recurring_rejection_and_iap_forms() {
        let err = validate_provider_billing_type("wechat", &BillingType::Recurring).unwrap_err();
        assert!(
            matches!(err, CoreError::BadRequest(_)),
            "wechat recurring accepted"
        );
        assert!(
            validate_provider_billing_type("wechat", &BillingType::NonRenewing).is_ok(),
            "wechat non_renewing is the PRD-modeled subscription form"
        );
        for provider in ["apple", "google"] {
            for billing_type in [
                BillingType::OneTime,
                BillingType::NonRenewing,
                BillingType::Recurring,
            ] {
                assert!(
                    validate_provider_billing_type(provider, &billing_type).is_ok(),
                    "{provider} {billing_type:?} rejected"
                );
            }
        }
    }

    #[test]
    fn manual_price_rejects_non_wechat_providers() {
        // A manual price where the catalog is the truth would create a second, unsynced source → 400
        for provider in ["stripe", "creem", "apple", "google"] {
            let err = validate_manual_price(provider, Some(1990), Some("CNY")).unwrap_err();
            assert!(
                matches!(err, CoreError::BadRequest(_)),
                "{provider} accepted"
            );
        }
        assert!(
            validate_manual_price("stripe", None, None)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn manual_price_wechat_requires_positive_price_and_currency() {
        for bad in [None, Some(0), Some(-1)] {
            let err = validate_manual_price("wechat", bad, Some("CNY")).unwrap_err();
            assert!(matches!(err, CoreError::BadRequest(_)), "{bad:?} accepted");
        }
        let err = validate_manual_price("wechat", Some(1990), None).unwrap_err();
        assert!(matches!(err, CoreError::BadRequest(_)));
        let err = validate_manual_price("wechat", Some(1990), Some("cny")).unwrap_err();
        assert!(
            matches!(err, CoreError::BadRequest(_)),
            "lowercase code accepted"
        );
        let err = validate_manual_price("wechat", Some(1990), Some("XTS")).unwrap_err();
        assert!(
            matches!(err, CoreError::BadRequest(_)),
            "reserved code accepted"
        );
    }

    #[test]
    fn manual_price_wechat_emits_sync_compatible_jsonb() {
        // Exact sync keys so every read path (purchase snapshot, purchase options, WeChat order amount) treats it identically
        let info = validate_manual_price("wechat", Some(1990), Some("CNY"))
            .unwrap()
            .unwrap();
        assert_eq!(info["price"], serde_json::json!(1990));
        assert_eq!(info["currency"], serde_json::json!("CNY"));
    }
}
