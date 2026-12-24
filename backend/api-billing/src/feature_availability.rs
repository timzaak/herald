use axum::{
    Json,
    extract::{Extension, State},
};
use herald_api_base::application::http::common::auth_utils::{
    require_authenticated_user_in_realm, require_token_scope,
};
use herald_api_base::application::http::server::api_entities::ApiError;
use herald_api_base::application::http::state::AppState;
use herald_core::domain::authentication::{CredentialScope, Identity, TokenCredentialContext};
use herald_core::domain::authorization::PermissionService;
use herald_core::domain::billing::BillingRepository;
use serde::Serialize;
use uuid::Uuid;

use crate::invoice_eligibility::{InvoiceEligibilitySummary, evaluate_realm_invoice_eligibility};
use herald_core::domain::realm_config::ConfigType;

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct FeatureAvailabilityResponse {
    pub admin: AdminFeatureAvailability,
    pub user: UserFeatureAvailability,
    pub facts: FeatureAvailabilityFacts,
    /// Realm-level invoice eligibility (reuses the seller-config fact loaded above).
    pub invoice_eligibility: InvoiceEligibilitySummary,
}

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UserFeatureAvailabilityResponse {
    pub user: UserFeatureAvailability,
    pub invoice_eligibility: InvoiceEligibilitySummary,
}

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AdminFeatureAvailability {
    pub billing_visible: bool,
    pub billing_config_visible: bool,
    pub entitlement_mappings_visible: bool,
    pub invoices_visible: bool,
    pub subscription_history_visible: bool,
    pub points_visible: bool,
}

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UserFeatureAvailability {
    /// Points area visible iff the user holds a wallet row (created lazily by grants/purchases).
    pub points_visible: bool,
    /// Same signal as `points_visible`, separate so the frontend can render a "no wallet yet" state.
    pub has_wallet: bool,
    /// Can buy points: at least one enabled purchasable mapping. Independent of
    /// wallet existence (first purchase creates the wallet — cold start).
    pub purchase_visible: bool,
    pub subscription_visible: bool,
    pub invoices_visible: bool,
    /// Passkey enabled for this realm (gates the security tab and login entry).
    pub passkey_enabled: bool,
    /// Whether TOTP is enabled for this realm. Consumed by the user security
    /// page to gate the TOTP tab before any TOTP endpoint is called.
    pub totp_enabled: bool,
    /// TOTP force mode (totp.md §5.2): guides, never blocks login.
    pub totp_force_enabled: bool,
}

#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct FeatureAvailabilityFacts {
    pub has_payment_providers: bool,
    pub has_entitlement_mappings: bool,
    pub has_enabled_mappings: bool,
    pub has_one_time_mappings: bool,
    pub has_recurring_mappings: bool,
    pub has_invoice_seller_config: bool,
    pub has_invoices: bool,
    pub has_subscription_history: bool,
}

#[derive(Debug, Clone)]
struct FeatureFacts {
    has_payment_providers: bool,
    has_entitlement_mappings: bool,
    has_enabled_mappings: bool,
    has_one_time_mappings: bool,
    has_recurring_mappings: bool,
    has_invoice_seller_config: bool,
    has_invoices: bool,
    has_subscription_history: bool,
}

/// Get billing/points feature availability for the management console
#[utoipa::path(
    get,
    path = "/api/bill/feature-availability",
        responses(
        (status = 200, description = "Feature availability summary", body = FeatureAvailabilityResponse),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden")
    ),
    tag = "realms",
    operation_id = "get_feature_availability"
)]
pub async fn get_feature_availability(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Json<FeatureAvailabilityResponse>, ApiError> {
    let realm_id = identity.realm_id();
    let user_id =
        require_authenticated_user_in_realm(&identity, &realm_id, "feature availability")?;
    let (can_view_billing, can_view_points) = tokio::try_join!(
        has_permission(&state, &realm_id, &user_id, "billing", "view"),
        has_permission(&state, &realm_id, &user_id, "points", "view"),
    )?;
    if !can_view_billing && !can_view_points {
        return Err(ApiError::forbidden("Management permission required"));
    }
    let admin_billing_visible = can_view_billing;
    let admin_points_visible = can_view_points;
    // Admin proxy for the user-side experience: "any wallet in realm" (per-user
    // truth lives in /api/user/feature-availability). Independent reads are joined.
    let (facts_res, user_points_visible, passkey_enabled, (totp_enabled, totp_force_enabled)) = tokio::join!(
        load_feature_facts(&state, &realm_id),
        points_wallet_exists(&state, &realm_id, None),
        read_realm_passkey_enabled(&state, &realm_id),
        read_realm_totp_flags(&state, &realm_id),
    );
    let facts = facts_res?;
    let user_subscription_visible = facts.has_enabled_mappings;
    let user_purchase_visible = facts.has_one_time_mappings;
    let user_invoices_visible = facts.has_invoice_seller_config;

    // Reuse the already-loaded seller-config fact.
    let invoice_eligibility =
        evaluate_realm_invoice_eligibility(&state, &realm_id, facts.has_invoice_seller_config)
            .await?;

    Ok(Json(FeatureAvailabilityResponse {
        admin: AdminFeatureAvailability {
            billing_visible: admin_billing_visible,
            billing_config_visible: admin_billing_visible,
            entitlement_mappings_visible: admin_billing_visible,
            invoices_visible: admin_billing_visible,
            subscription_history_visible: admin_billing_visible,
            points_visible: admin_points_visible,
        },
        user: UserFeatureAvailability {
            points_visible: user_points_visible,
            has_wallet: user_points_visible,
            purchase_visible: user_purchase_visible,
            subscription_visible: user_subscription_visible,
            invoices_visible: user_invoices_visible,
            passkey_enabled,
            totp_enabled,
            totp_force_enabled,
        },
        facts: FeatureAvailabilityFacts {
            has_payment_providers: facts.has_payment_providers,
            has_entitlement_mappings: facts.has_entitlement_mappings,
            has_enabled_mappings: facts.has_enabled_mappings,
            has_one_time_mappings: facts.has_one_time_mappings,
            has_recurring_mappings: facts.has_recurring_mappings,
            has_invoice_seller_config: facts.has_invoice_seller_config,
            has_invoices: facts.has_invoices,
            has_subscription_history: facts.has_subscription_history,
        },
        invoice_eligibility,
    }))
}

/// Get feature availability for the current user
#[utoipa::path(
    get,
    path = "/api/user/feature-availability",
    responses(
        (status = 200, description = "Current user's feature availability", body = UserFeatureAvailabilityResponse),
        (status = 401, description = "Unauthorized")
    ),
    tag = "user",
    security(("bearer_auth" = []))
)]
pub async fn get_user_feature_availability(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Extension(context): Extension<TokenCredentialContext>,
) -> Result<Json<UserFeatureAvailabilityResponse>, ApiError> {
    require_token_scope(&identity, &context, CredentialScope::FeatureRead)?;
    let realm_id = identity.realm_id();
    let user_id =
        require_authenticated_user_in_realm(&identity, &realm_id, "user feature availability")?;
    // Independent reads joined; invoice eligibility depends on facts, stays after.
    let (facts_res, has_wallet, passkey_enabled, (totp_enabled, totp_force_enabled)) = tokio::join!(
        load_feature_facts(&state, &realm_id),
        // Wallet existence = per-user points visibility rule.
        points_wallet_exists(&state, &realm_id, Some(&user_id)),
        read_realm_passkey_enabled(&state, &realm_id),
        read_realm_totp_flags(&state, &realm_id),
    );
    let facts = facts_res?;
    let invoice_eligibility =
        evaluate_realm_invoice_eligibility(&state, &realm_id, facts.has_invoice_seller_config)
            .await?;
    Ok(Json(UserFeatureAvailabilityResponse {
        user: UserFeatureAvailability {
            points_visible: has_wallet,
            has_wallet,
            purchase_visible: facts.has_one_time_mappings,
            subscription_visible: facts.has_enabled_mappings,
            invoices_visible: facts.has_invoice_seller_config,
            passkey_enabled,
            totp_enabled,
            totp_force_enabled,
        },
        invoice_eligibility,
    }))
}

pub(crate) async fn has_permission(
    state: &AppState,
    realm_id: &str,
    user_id: &Uuid,
    resource: &str,
    action: &str,
) -> Result<bool, ApiError> {
    state
        .permission_checker
        .check_permission(realm_id, &user_id.to_string(), resource, action)
        .await
        .map_err(|e| {
            tracing::error!(
                realm_id = %realm_id,
                user_id = %user_id,
                resource = %resource,
                action = %action,
                error = %e,
                "Failed to check feature availability permission"
            );
            ApiError::internal("Failed to check permission")
        })
}

async fn load_feature_facts(state: &AppState, realm_id: &str) -> Result<FeatureFacts, ApiError> {
    let facts = state
        .billing_repository
        .check_feature_facts(realm_id, &state.pool)
        .await
        .map_err(|e| {
            tracing::error!(
                realm_id = %realm_id,
                error = %e,
                "Failed to load feature availability facts"
            );
            ApiError::internal("Failed to load feature availability")
        })?;

    Ok(FeatureFacts {
        has_payment_providers: facts.has_payment_providers,
        has_entitlement_mappings: facts.has_entitlement_mappings,
        has_enabled_mappings: facts.has_enabled_mappings,
        has_one_time_mappings: facts.has_one_time_mappings,
        has_recurring_mappings: facts.has_recurring_mappings,
        has_invoice_seller_config: facts.has_invoice_seller_config,
        has_invoices: facts.has_invoices,
        has_subscription_history: facts.has_subscription_history,
    })
}

/// Wallet row exists: for this user (Some) or anyone in the realm (None proxy).
/// Best-effort — a query failure reads as false rather than failing the response.
async fn points_wallet_exists(state: &AppState, realm_id: &str, user_id: Option<&Uuid>) -> bool {
    let row = sqlx::query_as::<_, (bool,)>(
        "SELECT EXISTS(SELECT 1 FROM points_wallets
         WHERE realm_id = $1 AND ($2::uuid IS NULL OR user_id = $2))",
    )
    .bind(realm_id)
    .bind(user_id)
    .fetch_one(&state.pool)
    .await;
    match row {
        Ok((exists,)) => exists,
        Err(e) => {
            tracing::warn!(
                realm_id = %realm_id,
                user_id = ?user_id,
                error = %e,
                "Failed to check points wallet existence"
            );
            false
        }
    }
}

/// Realm passkey `enabled` flag, mirroring the gating SQL in api-auth's
/// `ensure_passkey_enabled`; unconfigured/false reads as disabled.
async fn read_realm_passkey_enabled(state: &AppState, realm_id: &str) -> bool {
    let row = sqlx::query_as::<_, (String,)>(
        "SELECT config_value FROM realm_config
         WHERE realm_id = $1 AND config_type = $2 AND config_key = 'settings' AND enabled = true",
    )
    .bind(realm_id)
    .bind(ConfigType::Passkey.as_ref())
    .fetch_optional(&state.pool)
    .await;
    match row {
        Ok(Some((value,))) => serde_json::from_str::<serde_json::Value>(&value)
            .ok()
            .and_then(|v| v.get("enabled").and_then(|e| e.as_bool()))
            .unwrap_or(false),
        // Absent config or query failure: disabled, never propagated.
        Ok(None) => false,
        Err(e) => {
            tracing::warn!(realm_id = %realm_id, error = %e, "Failed to read passkey realm config");
            false
        }
    }
}

/// Read the realm's TOTP `enabled` and `force_enabled` flags from the single
/// `realm_config` row (`config_type='totp'`, `config_key='settings'`) in one
/// query.
///
/// `enabled` mirrors the gating logic in `handle_enable_totp` (api-auth) and
/// `read_realm_passkey_enabled` above: true only when the config row itself
/// is enabled and its inner `enabled` flag is true — the single user-visible
/// signal the frontend uses to gate the TOTP tab. `force_enabled` follows the
/// repository reader (`get_realm_totp_config`, used by `handle_disable_totp`):
/// the inner JSON flag alone, regardless of the row-level `enabled` column —
/// force mode guides but never blocks, so a disabled row still reports force.
/// Best-effort like the other readers: a query failure never fails feature
/// availability.
async fn read_realm_totp_flags(state: &AppState, realm_id: &str) -> (bool, bool) {
    let row = sqlx::query_as::<_, (bool, String)>(
        "SELECT enabled, config_value FROM realm_config
         WHERE realm_id = $1 AND config_type = $2 AND config_key = 'settings'",
    )
    .bind(realm_id)
    .bind(ConfigType::Totp.as_ref())
    .fetch_optional(&state.pool)
    .await;
    match row {
        Ok(Some((row_enabled, value))) => {
            let parsed = serde_json::from_str::<serde_json::Value>(&value).ok();
            let flag = |key: &str| {
                parsed
                    .as_ref()
                    .and_then(|v| v.get(key))
                    .and_then(|e| e.as_bool())
                    .unwrap_or(false)
            };
            (row_enabled && flag("enabled"), flag("force_enabled"))
        }
        Ok(None) => (false, false),
        Err(e) => {
            tracing::warn!(realm_id = %realm_id, error = %e, "Failed to read totp realm config");
            (false, false)
        }
    }
}
