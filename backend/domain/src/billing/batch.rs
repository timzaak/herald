//! Batch price-mapping write types: single-transaction upsert of ALL price rows for a product;
//! any active-subscription lock violation rolls back the whole transaction → structured 409.

use uuid::Uuid;

use crate::billing::entities::EntitlementMapping;
use crate::points::RuleUpsert;

/// One price-mapping row within a batch save (domain mirror of the API `PriceMappingUpdate`);
/// `Option` fields distinguish "leave unchanged" (`None`) from "set" (`Some`).
#[derive(Debug, Clone)]
pub struct PriceMappingUpdateInput {
    pub mapping_id: Uuid,
    pub billing_type: Option<String>,
    pub enabled: Option<bool>,
    /// Points distribution rules owned by this mapping (upsert set): `None` = leave untouched;
    /// `Some` = upsert (`id=None` create, `id=Some` update, absent rows untouched — disabling needs
    /// explicit `enabled=false`). Non-empty triggers the `points.manage` credit-field permission gate.
    pub point_rules: Option<Vec<RuleUpsert>>,
    /// Same 3-state semantics as `point_rules`: `None` unchanged, `Some(vec![])` clear (no role
    /// grant), `Some(non-empty)` set. Non-empty triggers realm-membership validation; configuring a
    /// mapping does NOT require `roles.manage` (≠ assigning permissions).
    pub granted_role_ids: Option<Vec<Uuid>>,
}

/// Request payload for a batch price-mapping save scoped to one product
#[derive(Debug, Clone)]
pub struct BatchUpdateMappingsInput {
    pub realm_id: String,
    pub payment_provider: String,
    pub external_product_id: String,
    pub updates: Vec<PriceMappingUpdateInput>,
}

/// Rows written plus the product's full latest price-row set
#[derive(Debug, Clone)]
pub struct BatchUpdateResult {
    pub saved: u32,
    pub prices: Vec<EntitlementMapping>,
}

/// Handler maps these to HTTP statuses (400/409); infra failures stay `Other(CoreError)`
#[derive(Debug, thiserror::Error)]
pub enum BatchMappingError {
    /// A `mapping_id` outside the `(realm, provider, product)` group — tampering attempt → 400
    #[error(
        "mapping {mapping_id} does not belong to provider '{provider}' product '{product}' in this realm"
    )]
    MappingNotInGroup {
        mapping_id: Uuid,
        provider: String,
        product: String,
    },

    /// Rows disabled while their mapping has active subscriptions — whole transaction rolls back → 409
    #[error(
        "cannot disable mapping(s) with active subscriptions (provider '{provider}', product '{product}')"
    )]
    ActiveSubscriptionLock {
        provider: String,
        product: String,
        active_subscriptions: i64,
    },

    /// Cross-realm role_id in the config → 400 (design §4.2.2 / §5.2)
    #[error("role {role_id} does not belong to realm {realm_id}")]
    RoleNotInRealm { role_id: Uuid, realm_id: String },

    /// Infrastructure / unexpected failure, preserving the wrapped `CoreError` status mapping
    #[error(transparent)]
    Other(#[from] crate::common::entities::app_errors::CoreError),
}

/// Every role ID must belong to `realm_id`: reuses `RolePolicyRepository::get_roles_by_ids`; the
/// first missing or foreign role returns `RoleNotInRealm` (missing counts as foreign). Empty = no-op.
pub async fn validate_granted_role_ids<R>(
    realm_id: &str,
    role_ids: &[Uuid],
    role_repo: &R,
) -> Result<(), BatchMappingError>
where
    R: crate::user::admin_ports::RolePolicyRepository + ?Sized,
{
    use std::collections::HashSet;

    if role_ids.is_empty() {
        return Ok(());
    }
    let roles = role_repo
        .get_roles_by_ids(role_ids)
        .await
        .map_err(|e| BatchMappingError::Other(e.into()))?;

    let realm_ok: HashSet<Uuid> = roles
        .iter()
        .filter(|r| r.realm_id == realm_id)
        .map(|r| r.id)
        .collect();

    // First offender, in request order, for a deterministic message
    for id in role_ids {
        if !realm_ok.contains(id) {
            return Err(BatchMappingError::RoleNotInRealm {
                role_id: *id,
                realm_id: realm_id.to_string(),
            });
        }
    }
    Ok(())
}
