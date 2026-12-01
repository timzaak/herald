pub use herald_api_base::application::http::common::public_helper;

use axum::{
    Json,
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
};
use herald_core::domain::audit::{
    AuditAction, AuditCategory, AuditEventRepository, AuditResult, AuditTargetType, NewAuditEvent,
};
use herald_core::domain::authentication::Identity;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;
use validator::Validate;

use crate::application::http::server::api_entities::{ApiError, ErrorResponse};
use crate::application::http::state::AppState;
use herald_api_base::application::http::auth::util::is_email_configured;
use herald_api_base::application::http::auth::util::{
    ClientIp, is_phone_login_enabled, is_sms_configured, load_phone_login_settings,
    map_sms_send_error, mask_phone, normalize_phone, user_agent_from_headers,
};
use herald_api_base::application::http::common::auth_utils::AdminIdentity;
use herald_api_base::application::http::rate_limit::{rate_limit_hit, rate_limit_hit_forced};
use herald_core::domain::authorization::PermissionService;
use herald_core::domain::billing::ACCESS_GRANTING_SUBSCRIPTION_STATUSES_SQL;
use herald_core::domain::realm::ADMIN_REALM_ID;
use herald_core::domain::realm_config::{
    BatchUpsertRealmConfigRequest, ConfigType, RealmConfig, RealmConfigService,
    UpsertRealmConfigRequest,
};
use herald_core::domain::security_constants::{
    SMS_OTP_SEND_PHONE_RATE_LIMIT, SMS_TEST_SEND_USER_RATE_LIMIT, unified_sms_budget_key,
};
use herald_core::third::email::EmailService;
use herald_core::third::sms::SmsService;

fn parse_config_type(value: String) -> Result<ConfigType, ApiError> {
    ConfigType::try_from_str(&value).map_err(ApiError::bad_request)
}

/// Custom-domain `settings` rows couple to the `custom_domain_mapping`
/// host→realm table: the dedicated `PUT /api/realms/{realmId}/config/
/// custom-domain` normalizes the hostname (IDNA), enforces global uniqueness
/// under a claim lock, and writes both stores atomically. A write through the
/// generic configs API would desync them (a squatted or non-normalized
/// hostname in the admin-view row) and a generic DELETE would leave the
/// request-time host→realm resolution live — so `custom_domain` rows are
/// rejected at this boundary for every write.
fn reject_custom_domain_config(config_type: &ConfigType) -> Result<(), ApiError> {
    if matches!(config_type, ConfigType::CustomDomain) {
        return Err(ApiError::bad_request(
            "custom_domain configuration must be managed through the custom-domain endpoint",
        ));
    }
    Ok(())
}

/// White-label rows carry values that `/api/public-config` echoes verbatim to
/// third-party login UIs. The dedicated white-label surface validates them
/// (CSS-declaration breakout, `url(` loading, markup smuggling) before a draft
/// is stored or published; the generic configs API has no such validation, so
/// accepting a `white_label` row here would bypass it and publish unvalidated
/// CSS to every white-label consumer.
fn reject_white_label_config(config_type: &ConfigType) -> Result<(), ApiError> {
    if matches!(config_type, ConfigType::WhiteLabel) {
        return Err(ApiError::bad_request(
            "white_label configuration must be managed through the white-label endpoints",
        ));
    }
    Ok(())
}

/// A `phone_login` row written here would bypass the dedicated phone-login
/// endpoint's write-time gates (fail-closed enable, country-code validation).
fn reject_phone_login_config(config_type: &ConfigType) -> Result<(), ApiError> {
    if matches!(config_type, ConfigType::PhoneLogin) {
        return Err(ApiError::bad_request(
            "phone_login configuration must be managed through the phone-login endpoint",
        ));
    }
    Ok(())
}

/// The platform-owned config switches (self-service signup, welcome email)
/// are admin-realm-only rows; their flows read them exclusively from the
/// admin realm. Other realms must not write rows of these types — they would
/// be inert dirty data, so reject them at the API boundary.
fn reject_non_admin_platform_config(
    realm_id: &str,
    config_type: &ConfigType,
) -> Result<(), ApiError> {
    if matches!(
        config_type,
        ConfigType::PlatformSignup | ConfigType::WelcomeEmail
    ) && realm_id != ADMIN_REALM_ID
    {
        return Err(ApiError::bad_request(
            "platform_signup / welcome_email configuration is only valid on the admin realm",
        ));
    }
    Ok(())
}

/// Detect "leave-empty-to-preserve" requests for any payment provider's
/// sensitive config key.
///
/// When an admin edits a provider form without re-entering a secret, the
/// frontend submits the secret field as an empty string. To avoid clobbering
/// the stored secret with empty, the upsert path must short-circuit and
/// return the existing stored row unchanged.
///
/// Returns the provider's config_type string name (e.g. `"stripe"`) when the
/// incoming write should be preserved, or `None` otherwise. The caller uses
/// the returned name to reload the matching existing config row.
///
/// Covers all four payment providers (stripe / creem / apple / google).
fn is_empty_secret_to_preserve(
    config_type: &ConfigType,
    config_key: &str,
    config_value: &str,
) -> Option<&'static str> {
    if !config_value.trim().is_empty() {
        return None;
    }
    // Only the per-provider sensitive key sets qualify as "preserve on empty";
    // the provider name itself comes from `provider_string_for_config_type`
    // (single source of truth for the ConfigType → provider-string mapping).
    let is_preservable_secret = match config_type {
        ConfigType::Stripe => matches!(config_key, "api_key" | "webhook_secret"),
        ConfigType::Creem => config_key == "api_key",
        ConfigType::Apple => config_key == "private_key_p8",
        ConfigType::Google => config_key == "service_account_json",
        ConfigType::Wechat => matches!(config_key, "private_key" | "v3_key"),
        // LDAP service-account password: an empty submit preserves the
        // stored secret, same admin-edit UX as the payment providers.
        ConfigType::Ldap => config_key == "bind_password",
        ConfigType::Sms => matches!(config_key, "aliyun_access_key_secret" | "twilio_auth_token"),
        _ => false,
    };
    if !is_preservable_secret {
        return None;
    }
    match config_type {
        // LDAP/SMS are not payment providers; their own config_type string is the reload key.
        ConfigType::Ldap | ConfigType::Sms => Some(config_type.as_static_str()),
        _ => provider_string_for_config_type(config_type),
    }
}

/// Map a payment-provider ConfigType to its `payment_provider` column value
/// for active-subscription protection queries. Returns `None` for non-payment
/// config types so the caller can skip the guard entirely.
fn provider_string_for_config_type(config_type: &ConfigType) -> Option<&'static str> {
    match config_type {
        ConfigType::Stripe
        | ConfigType::Creem
        | ConfigType::Apple
        | ConfigType::Google
        | ConfigType::Wechat => Some(config_type.as_static_str()),
        _ => None,
    }
}

/// Provider endpoint overrides exist for local wiremock-based tests only.
/// Accepting one from a tenant in production would turn payment operations
/// and reconciliation workers into an authenticated SSRF primitive. The SMS
/// channel carries the same SSRF hazard, so it joins the production ban.
fn reject_production_provider_base_url(
    app_env: &str,
    config_type: &ConfigType,
    config_key: &str,
) -> Result<(), ApiError> {
    if herald_core::config::is_production(app_env)
        && config_key == "base_url"
        && matches!(
            config_type,
            ConfigType::Stripe
                | ConfigType::Creem
                | ConfigType::Apple
                | ConfigType::Google
                | ConfigType::Wechat
                | ConfigType::Sms
        )
    {
        return Err(ApiError::bad_request(
            "Provider base_url overrides are disabled in production",
        ));
    }
    Ok(())
}

/// Server-side classification of credential-bearing config keys.
///
/// `is_secret` arrives from the client and is stored verbatim; GET responses
/// mask `config_value` only when it is true. If a caller omits (or clears)
/// the flag on a sensitive key, the stored credential would be echoed back in
/// plaintext, so the server must force the flag regardless of the payload.
/// Key sets mirror the frontend convention (see the `isSecret` field mappings
/// in frontend/src/lib/*-config-utils.ts).
fn is_sensitive_config_key(config_type: &ConfigType, config_key: &str) -> bool {
    match config_type {
        ConfigType::Stripe => matches!(config_key, "api_key" | "webhook_secret"),
        ConfigType::Creem => matches!(config_key, "api_key" | "webhook_secret"),
        ConfigType::Apple => config_key == "private_key_p8",
        ConfigType::Google => config_key == "service_account_json",
        ConfigType::Wechat => matches!(config_key, "private_key" | "v3_key"),
        ConfigType::Turnstile => config_key == "secret_key",
        ConfigType::Email => matches!(config_key, "resend_api_key" | "smtp_password"),
        ConfigType::Sms => matches!(config_key, "aliyun_access_key_secret" | "twilio_auth_token"),
        // LDAP service-account password is always masked on read, even if a
        // caller clears the client-side is_secret flag.
        ConfigType::Ldap => config_key == "bind_password",
        // Realm-wide TOTP encryption key: every key of this type is a
        // credential (internally written as `version_1` with is_secret=true).
        // Force the flag so the generic config API can neither store it with
        // is_secret=false nor echo it back in plaintext on GET.
        ConfigType::TotpKey => true,
        _ => false,
    }
}

/// Validate an LDAP `settings` row before persisting (shape + credential
/// channel). Shared by the single upsert and
/// batch upsert paths so both enforce identical rules. Admin surface, so
/// field-specific 400 messages are intended.
fn validate_ldap_settings_row(
    config_type: &ConfigType,
    config_key: &str,
    config_value: &str,
) -> Result<(), ApiError> {
    if *config_type != ConfigType::Ldap || config_key != "settings" {
        return Ok(());
    }
    herald_core::domain::ldap::validate_ldap_settings_json(config_value)
        .map(|_| ())
        .map_err(|e| match e {
            herald_core::domain::common::entities::app_errors::CoreError::BadRequest(msg) => {
                ApiError::bad_request(msg)
            }
            _ => ApiError::bad_request("Invalid LDAP settings".to_string()),
        })
}

/// Guard: email verification cannot be enabled without email delivery
/// configured. Shared by the single upsert and batch upsert paths so both
/// enforce identical rules. Truthiness must be normalized through the same
/// parse_bool the read side uses — a literal-only "true" check let "1"/"yes"
/// spellings slip past this prerequisite while still enabling verification
/// at read time.
async fn validate_email_verification_prerequisite(
    state: &AppState,
    realm_id: &str,
    rows: &[UpsertRealmConfigRequest],
) -> Result<(), ApiError> {
    let enables_verification = rows.iter().any(|r| {
        r.config_type == ConfigType::Registration
            && r.config_key == "require_email_verification"
            && public_helper::parse_bool(&r.config_value) == Some(true)
    });
    if !enables_verification {
        return Ok(());
    }
    let email_ready = is_email_configured(state, realm_id).await?;
    if !email_ready {
        return Err(ApiError::bad_request(
            "Cannot enable email verification without email configuration".to_string(),
        ));
    }
    Ok(())
}

/// Reject unknown SMS `provider` values: the channel would read as
/// configured while every send fails at dispatch.
fn validate_sms_config_row(
    config_type: &ConfigType,
    config_key: &str,
    config_value: &str,
) -> Result<(), ApiError> {
    if *config_type != ConfigType::Sms || config_key != "provider" {
        return Ok(());
    }
    if matches!(config_value, "aliyun" | "twilio") {
        Ok(())
    } else {
        Err(ApiError::bad_request(
            "SMS provider must be 'aliyun' or 'twilio'",
        ))
    }
}

/// Row-value validation for the welcome-email config: the `reply_to` value
/// must parse as a mailbox under the SMTP send path's own grammar, so a
/// stored address can never fail every later send (the failure this guards
/// would otherwise surface only as a silent per-send warning and quietly
/// kill the reply channel). `enabled` stays unvalidated — the read side is
/// fail-closed, same as the platform signup toggle.
fn validate_welcome_email_config_row(
    config_type: &ConfigType,
    config_key: &str,
    config_value: &str,
) -> Result<(), ApiError> {
    if *config_type != ConfigType::WelcomeEmail || config_key != "reply_to" {
        return Ok(());
    }
    if herald_core::third::email::is_smtp_parsable_address(config_value) {
        Ok(())
    } else {
        Err(ApiError::bad_request(
            "welcome_email reply_to must be a valid email address",
        ))
    }
}

/// Block deletion of a payment provider's configuration while that provider
/// has active subscriptions in the realm.
///
/// Generalized from the Stripe-only `ensure_stripe_config_deletable` to cover
/// stripe / creem / apple / google / wechat: the guard filters active
/// subscriptions by the provider string matching the config_type being deleted.
async fn ensure_provider_config_deletable(
    state: &AppState,
    realm_id: &str,
    config_type: &ConfigType,
) -> Result<(), ApiError> {
    // Deleting the SMS channel under a live phone-login switch would
    // dead-end every send; the PUT gate only blocks the reverse order.
    if *config_type == ConfigType::Sms && is_phone_login_enabled(state, realm_id).await? {
        return Err(ApiError::bad_request(
            "Cannot delete SMS configuration while phone login is enabled".to_string(),
        ));
    }

    let Some(provider) = provider_string_for_config_type(config_type) else {
        // Non-payment config type: no active-subscription guard applies.
        return Ok(());
    };

    let active_count: i64 = sqlx::query_scalar(&format!(
        // Same access-granting set the entitlement-mapping disable guards use:
        // a Dispute subscription still grants access, so its provider config
        // must not be deletable either.
        "SELECT COUNT(*)
         FROM subscription
         WHERE realm_id = $1
           AND payment_provider = $2
           AND status IN ({ACCESS_GRANTING_SUBSCRIPTION_STATUSES_SQL})",
    ))
    .bind(realm_id)
    .bind(provider)
    .fetch_one(&state.pool)
    .await
    .map_err(|e| {
        tracing::error!(
            realm_id = %realm_id,
            provider = %provider,
            error = %e,
            "Failed to count active subscriptions for provider"
        );
        ApiError::internal("Failed to validate provider configuration deletion")
    })?;

    if active_count > 0 {
        return Err(ApiError::bad_request(format!(
            "Cannot delete {provider} configuration while {active_count} active {provider} subscription(s) exist"
        )));
    }

    Ok(())
}

/// Best-effort audit write for payment-provider config changes (PRD
/// wechat-support §4.1: "所有 WeChat 配置变更与支付操作必须记录审计日志").
/// Audits every payment provider config type, not only WeChat, since all of
/// them share this single config write path. An audit failure must never fail
/// the already-succeeded config write.
async fn audit_payment_config_change(
    state: &AppState,
    identity: &Identity,
    realm_id: &str,
    provider: &str,
    config_key: &str,
    action: AuditAction,
    ip: String,
    user_agent: Option<String>,
) {
    if let Err(e) = state
        .audit_event_repository
        .create(NewAuditEvent {
            realm_id: realm_id.to_string(),
            category: AuditCategory::Billing,
            action,
            actor_id: identity.user_id(),
            actor_type: None,
            actor_name: identity.as_user().map(|u| u.email.clone()),
            target_type: AuditTargetType::Realm,
            target_id: realm_id.to_string(),
            target_name: Some(format!("{provider}/{config_key}")),
            result: AuditResult::Success,
            details: Some(serde_json::json!({
                "provider": provider,
                "config_key": config_key,
            })),
            ip_address: Some(ip),
            user_agent,
            trace_id: None,
        })
        .await
    {
        tracing::warn!(
            error = %e,
            realm_id = %realm_id,
            provider = %provider,
            "Failed to record payment config audit event"
        );
    }
}

/// Best-effort audit write for non-payment realm config changes. Audit
/// boundary for "关键配置变更" (audit PRD): every realm-config KV write/delete
/// through the generic configs API is audited — payment providers keep their
/// dedicated `payment_config.*` actions, everything else (SMTP, LDAP,
/// Turnstile, registration policy, white-label, ...) lands here with the
/// config type/key in `details`. An audit failure must never fail the
/// already-succeeded config write.
async fn audit_realm_config_change(
    state: &AppState,
    identity: &Identity,
    realm_id: &str,
    config_type: &ConfigType,
    config_key: &str,
    action: AuditAction,
    ip: String,
    user_agent: Option<String>,
) {
    if let Err(e) = state
        .audit_event_repository
        .create(NewAuditEvent {
            realm_id: realm_id.to_string(),
            category: AuditCategory::RealmManagement,
            action,
            actor_id: identity.user_id(),
            actor_type: None,
            actor_name: identity.as_user().map(|u| u.email.clone()),
            target_type: AuditTargetType::Realm,
            target_id: realm_id.to_string(),
            target_name: Some(format!("{}/{}", config_type.as_static_str(), config_key)),
            result: AuditResult::Success,
            details: Some(serde_json::json!({
                "config_type": config_type.as_static_str(),
                "config_key": config_key,
            })),
            ip_address: Some(ip),
            user_agent,
            trace_id: None,
        })
        .await
    {
        tracing::warn!(
            error = %e,
            realm_id = %realm_id,
            config_type = %config_type.as_static_str(),
            "Failed to record realm config audit event"
        );
    }
}

#[derive(Debug, Deserialize, Serialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase")]
pub struct UpsertRealmConfigValidator {
    pub config_type: String,
    #[validate(length(min = 1))]
    pub config_key: String,
    #[validate(length(min = 1))]
    pub config_value: String,
    pub is_secret: Option<bool>,
    pub enabled: Option<bool>,
    pub metadata: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize, Serialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase")]
pub struct BatchUpsertRealmConfigValidator {
    #[validate(length(min = 1))]
    pub configs: Vec<UpsertRealmConfigValidator>,
}

#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RealmConfigResponse {
    pub id: Uuid,
    pub realm_id: String,
    pub config_type: String,
    pub config_key: String,
    pub config_value: Option<String>,
    pub is_secret: bool,
    pub enabled: bool,
    pub metadata: Option<serde_json::Value>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct EmailStatusResponse {
    pub configured: bool,
    pub provider: Option<String>,
    pub from_address: Option<String>,
    pub missing_fields: Vec<String>,
}

#[derive(Debug, Deserialize, Serialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase")]
pub struct EmailTestRequest {
    #[validate(email)]
    pub recipient: String,
}

#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct EmailTestResponse {
    pub success: bool,
    pub message: String,
}

#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SmsStatusResponse {
    pub configured: bool,
    pub provider: Option<String>,
    pub missing_fields: Vec<String>,
}

#[derive(Debug, Deserialize, Serialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase")]
pub struct SmsTestRequest {
    #[validate(length(min = 1, max = 32))]
    pub phone: String,
}

#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SmsTestResponse {
    pub message: String,
    pub masked_phone: String,
}

fn to_response(config: RealmConfig) -> RealmConfigResponse {
    // Mask on the server-side classification too, so rows written before the
    // write-path fix (sensitive key stored with is_secret=false) stay masked.
    let sensitive =
        config.is_secret || is_sensitive_config_key(&config.config_type, &config.config_key);
    RealmConfigResponse {
        id: config.id,
        realm_id: config.realm_id,
        config_type: config.config_type.into(),
        config_key: config.config_key,
        config_value: if sensitive {
            None
        } else {
            Some(config.config_value)
        },
        is_secret: config.is_secret,
        enabled: config.enabled,
        metadata: config.metadata,
        created_at: config.created_at.to_rfc3339(),
        updated_at: config.updated_at.to_rfc3339(),
    }
}

/// Get all configs for a given realm
#[utoipa::path(
    get,
    path = "/api/configs",
    tag = "realm_config",
    responses(
        (status = 200, description = "List of all configs", body = Vec<RealmConfigResponse>),
        (status = 401, description = "Unauthorized", body = ErrorResponse),
        (status = 403, description = "Forbidden - Insufficient permissions", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    )
)]
pub async fn list_realm_configs(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Json<Vec<RealmConfigResponse>>, ApiError> {
    let realm_config_service = state.service.realm_config_service();

    // Mirror the write handlers' in-handler gate so reads do not depend solely
    // on the service-layer policy wiring (which tests replace with AllowAll).
    // The realm is pinned by the session token.
    let admin = AdminIdentity::require(identity.clone(), "realm configs")?;
    admin.require_permission(&state, "settings", "view").await?;
    let realm_id = admin.realm_id().to_string();

    tracing::debug!(
        realm_id = %realm_id,
        user_id = admin.user_id_string(),
        "Listing realm configs"
    );

    let configs = realm_config_service
        .get_all_configs(identity, realm_id.clone())
        .await
        .map_err(|e| match e {
            herald_core::domain::common::entities::app_errors::CoreError::Forbidden(msg) => {
                ApiError::forbidden(msg)
            }
            _ => {
                tracing::error!("Failed to list realm configs: {e}");
                ApiError::internal("Failed to list realm configs")
            }
        })?;

    let responses = configs.into_iter().map(to_response).collect();
    Ok(Json(responses))
}

/// Get all configs of a given type
#[utoipa::path(
    get,
    path = "/api/configs/{configType}",
    tag = "realm_config",
    params(
        ("configType" = String, Path, description = "Config type (oauth, turnstile, registration, …)")
    ),
    responses(
        (status = 200, description = "Configs of the given type", body = Vec<RealmConfigResponse>),
        (status = 401, description = "Unauthorized", body = ErrorResponse),
        (status = 403, description = "Forbidden - Insufficient permissions", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    )
)]
pub async fn list_realm_configs_by_type(
    Path(config_type): Path<String>,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Json<Vec<RealmConfigResponse>>, ApiError> {
    let realm_config_service = state.service.realm_config_service();

    let admin = AdminIdentity::require(identity.clone(), "realm configs")?;
    admin.require_permission(&state, "settings", "view").await?;
    let realm_id = admin.realm_id().to_string();

    tracing::debug!(
        realm_id = %realm_id,
        user_id = admin.user_id_string(),
        "Listing realm configs by type"
    );

    let configs = realm_config_service
        .get_configs_by_type(identity, realm_id.clone(), config_type)
        .await
        .map_err(|e| match e {
            herald_core::domain::common::entities::app_errors::CoreError::Forbidden(msg) => {
                ApiError::forbidden(msg)
            }
            _ => {
                tracing::error!("Failed to list realm configs by type: {e}");
                ApiError::internal("Failed to list realm configs by type")
            }
        })?;

    let responses = configs.into_iter().map(to_response).collect();
    Ok(Json(responses))
}

/// Get a single config
#[utoipa::path(
    get,
    path = "/api/configs/{configType}/{configKey}",
    tag = "realm_config",
    params(
        ("configType" = String, Path, description = "Config type"),
        ("configKey" = String, Path, description = "Config key")
    ),
    responses(
        (status = 200, description = "Config details", body = RealmConfigResponse),
        (status = 401, description = "Unauthorized", body = ErrorResponse),
        (status = 403, description = "Forbidden - Insufficient permissions", body = ErrorResponse),
        (status = 404, description = "Not found", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    )
)]
pub async fn get_realm_config(
    Path((config_type, config_key)): Path<(String, String)>,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Json<RealmConfigResponse>, ApiError> {
    let realm_config_service = state.service.realm_config_service();

    let admin = AdminIdentity::require(identity.clone(), "realm configs")?;
    admin.require_permission(&state, "settings", "view").await?;
    let realm_id = admin.realm_id().to_string();

    tracing::debug!(
        realm_id = %realm_id,
        user_id = admin.user_id_string(),
        "Getting realm config"
    );

    let config = realm_config_service
        .get_config(identity, realm_id.clone(), config_type, config_key)
        .await
        .map_err(|e| match e {
            herald_core::domain::common::entities::app_errors::CoreError::Forbidden(msg) => {
                ApiError::forbidden(msg)
            }
            herald_core::domain::common::entities::app_errors::CoreError::NotFound => {
                ApiError::not_found("Config not found")
            }
            _ => {
                tracing::error!("Failed to get realm config: {e}");
                ApiError::internal("Failed to get realm config")
            }
        })?
        .ok_or_else(|| ApiError::not_found("Config not found"))?;

    Ok(Json(to_response(config)))
}

/// Create or update a config (upsert)
#[utoipa::path(
    put,
    path = "/api/configs",
    tag = "realm_config",
    request_body = UpsertRealmConfigValidator,
    responses(
        (status = 200, description = "Config created or updated", body = RealmConfigResponse),
        (status = 400, description = "Bad request", body = ErrorResponse),
        (status = 401, description = "Unauthorized", body = ErrorResponse),
        (status = 403, description = "Forbidden - Insufficient permissions", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    )
)]
pub async fn upsert_realm_config(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(payload): Json<UpsertRealmConfigValidator>,
) -> Result<Json<RealmConfigResponse>, ApiError> {
    payload
        .validate()
        .map_err(|e| ApiError::bad_request(format!("Validation error: {}", e)))?;

    let realm_config_service = state.service.realm_config_service();

    // Authorization must run before the email-configured guard below: the
    // guard's 400 message discloses whether the realm has email configured,
    // which must not reach a caller from another realm (error-shape oracle).
    // The realm itself is pinned by the session token.
    let admin = AdminIdentity::require(identity.clone(), "realm configs")?;
    admin
        .require_permission(&state, "settings", "manage")
        .await?;
    let realm_id = admin.realm_id().to_string();

    tracing::debug!(
        realm_id = %realm_id,
        user_id = admin.user_id_string(),
        "Upserting realm config"
    );

    let config_type = parse_config_type(payload.config_type)?;
    reject_non_admin_platform_config(&realm_id, &config_type)?;
    reject_custom_domain_config(&config_type)?;
    reject_white_label_config(&config_type)?;
    reject_phone_login_config(&config_type)?;
    reject_production_provider_base_url(&state.app_env, &config_type, &payload.config_key)?;
    if let Some(provider_type) =
        is_empty_secret_to_preserve(&config_type, &payload.config_key, &payload.config_value)
    {
        let existing = realm_config_service
            .get_config(
                identity,
                realm_id,
                provider_type.to_string(),
                payload.config_key,
            )
            .await
            .map_err(|e| match e {
                herald_core::domain::common::entities::app_errors::CoreError::Forbidden(msg) => {
                    ApiError::forbidden(msg)
                }
                herald_core::domain::common::entities::app_errors::CoreError::NotFound => {
                    ApiError::bad_request("Secret value is required")
                }
                _ => {
                    tracing::error!("Failed to load existing provider secret: {e}");
                    ApiError::internal("Failed to load existing provider secret")
                }
            })?
            .ok_or_else(|| ApiError::bad_request("Secret value is required"))?;
        return Ok(Json(to_response(existing)));
    }

    let is_secret = payload.is_secret.unwrap_or(false)
        || is_sensitive_config_key(&config_type, &payload.config_key);
    let request = UpsertRealmConfigRequest {
        config_type,
        config_key: payload.config_key,
        config_value: payload.config_value,
        is_secret: Some(is_secret),
        enabled: payload.enabled,
        metadata: payload.metadata,
    };

    // Validate: cannot enable email verification without email config
    // (shared with the batch path).
    validate_email_verification_prerequisite(&state, &realm_id, std::slice::from_ref(&request))
        .await?;

    // LDAP settings row: shape/encryption-channel validation before persisting
    // (admin surface, so field-specific 400 messages are intended).
    validate_ldap_settings_row(
        &request.config_type,
        &request.config_key,
        &request.config_value,
    )?;
    validate_sms_config_row(
        &request.config_type,
        &request.config_key,
        &request.config_value,
    )?;
    validate_welcome_email_config_row(
        &request.config_type,
        &request.config_key,
        &request.config_value,
    )?;

    let config = realm_config_service
        .upsert_config(identity.clone(), realm_id.clone(), request)
        .await
        .map_err(|e| match e {
            herald_core::domain::common::entities::app_errors::CoreError::Forbidden(msg) => {
                ApiError::forbidden(msg)
            }
            _ => {
                tracing::error!("Failed to upsert realm config: {e}");
                ApiError::internal("Failed to upsert realm config")
            }
        })?;

    // Config writes are audit-logged (audit PRD "关键配置变更"): payment
    // providers keep their dedicated `payment_config.*` actions, all other
    // config types land under `realm_config.update`.
    let user_agent = user_agent_from_headers(&headers);
    match provider_string_for_config_type(&config.config_type) {
        Some(provider) => {
            audit_payment_config_change(
                &state,
                &identity,
                &realm_id,
                provider,
                &config.config_key,
                AuditAction::PaymentConfigUpdate,
                ip,
                user_agent,
            )
            .await;
        }
        None => {
            audit_realm_config_change(
                &state,
                &identity,
                &realm_id,
                &config.config_type,
                &config.config_key,
                AuditAction::RealmConfigUpdate,
                ip,
                user_agent,
            )
            .await;
        }
    }

    Ok(Json(to_response(config)))
}

/// Batch create or update configs
#[utoipa::path(
    post,
    path = "/api/configs/batch",
    tag = "realm_config",
    request_body = BatchUpsertRealmConfigRequest,
    responses(
        (status = 200, description = "Batch configs created or updated", body = Vec<RealmConfigResponse>),
        (status = 400, description = "Bad request", body = ErrorResponse),
        (status = 401, description = "Unauthorized", body = ErrorResponse),
        (status = 403, description = "Forbidden - Insufficient permissions", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    )
)]
pub async fn batch_upsert_realm_configs(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(payload): Json<BatchUpsertRealmConfigValidator>,
) -> Result<Json<Vec<RealmConfigResponse>>, ApiError> {
    payload
        .validate()
        .map_err(|e| ApiError::bad_request(format!("Validation error: {}", e)))?;

    let realm_config_service = state.service.realm_config_service();

    // Authorization must run before the email-configured guard below: the
    // guard's 400 message discloses whether the realm has email configured,
    // which must not reach a caller from another realm (error-shape oracle).
    // The realm itself is pinned by the session token.
    let admin = AdminIdentity::require(identity.clone(), "realm configs")?;
    admin
        .require_permission(&state, "settings", "manage")
        .await?;
    let realm_id = admin.realm_id().to_string();

    tracing::debug!(
        realm_id = %realm_id,
        user_id = admin.user_id_string(),
        config_count = payload.configs.len(),
        "Batch upserting realm configs"
    );

    let mut skipped_existing = Vec::new();
    let mut requests: Vec<UpsertRealmConfigRequest> = Vec::new();
    for r in payload.configs {
        let config_type = parse_config_type(r.config_type)?;
        reject_non_admin_platform_config(&realm_id, &config_type)?;
        reject_custom_domain_config(&config_type)?;
        reject_white_label_config(&config_type)?;
        reject_phone_login_config(&config_type)?;
        reject_production_provider_base_url(&state.app_env, &config_type, &r.config_key)?;
        if let Some(provider_type) =
            is_empty_secret_to_preserve(&config_type, &r.config_key, &r.config_value)
        {
            let existing = realm_config_service
                .get_config(
                    identity.clone(),
                    realm_id.clone(),
                    provider_type.to_string(),
                    r.config_key,
                )
                .await
                .map_err(|e| match e {
                    herald_core::domain::common::entities::app_errors::CoreError::Forbidden(
                        msg,
                    ) => ApiError::forbidden(msg),
                    herald_core::domain::common::entities::app_errors::CoreError::NotFound => {
                        ApiError::bad_request("Secret value is required")
                    }
                    _ => {
                        tracing::error!("Failed to load existing provider secret: {e}");
                        ApiError::internal("Failed to load existing provider secret")
                    }
                })?
                .ok_or_else(|| ApiError::bad_request("Secret value is required"))?;
            skipped_existing.push(existing);
            continue;
        }

        let is_secret =
            r.is_secret.unwrap_or(false) || is_sensitive_config_key(&config_type, &r.config_key);
        requests.push(UpsertRealmConfigRequest {
            config_type,
            config_key: r.config_key,
            config_value: r.config_value,
            is_secret: Some(is_secret),
            enabled: r.enabled,
            metadata: r.metadata,
        });
    }

    // Validate: cannot enable email verification without email config
    // (shared with the single upsert path).
    validate_email_verification_prerequisite(&state, &realm_id, &requests).await?;

    // LDAP settings row: shape/encryption-channel validation before persisting
    // (same rules as the single upsert path).
    for r in &requests {
        validate_ldap_settings_row(&r.config_type, &r.config_key, &r.config_value)?;
        validate_sms_config_row(&r.config_type, &r.config_key, &r.config_value)?;
        validate_welcome_email_config_row(&r.config_type, &r.config_key, &r.config_value)?;
    }

    for (index, req) in requests.iter().enumerate() {
        tracing::debug!(
            index = index,
            realm_id = %realm_id,
            config_type = format!("{:?}", req.config_type),
            config_key = %req.config_key,
            enabled = req.enabled,
            is_secret = req.is_secret,
            "Batch upsert request item"
        );
    }

    // Collect config rows before `requests` is moved into the domain call, so
    // the post-write audit knows what was persisted: payment rows keep their
    // dedicated action, every other row is audited under `realm_config.update`
    // (audit PRD "关键配置变更").
    let payment_rows: Vec<(&'static str, String)> = requests
        .iter()
        .filter_map(|r| {
            provider_string_for_config_type(&r.config_type)
                .map(|provider| (provider, r.config_key.clone()))
        })
        .collect();
    let other_rows: Vec<(ConfigType, String)> = requests
        .iter()
        .filter(|r| provider_string_for_config_type(&r.config_type).is_none())
        .map(|r| (r.config_type.clone(), r.config_key.clone()))
        .collect();

    let mut configs = if requests.is_empty() {
        Vec::new()
    } else {
        realm_config_service
            .batch_upsert_configs(
                identity.clone(),
                realm_id.clone(),
                herald_core::domain::realm_config::BatchUpsertRealmConfigRequest {
                    configs: requests,
                },
            )
            .await
            .map_err(|e| match e {
                herald_core::domain::common::entities::app_errors::CoreError::Forbidden(msg) => {
                    ApiError::forbidden(msg)
                }
                _ => {
                    tracing::error!(realm_id = %realm_id, error = %e, "Failed to batch upsert realm configs");
                    ApiError::internal("Failed to batch upsert realm configs")
                }
            })?
    };
    configs.extend(skipped_existing);

    // Config writes are audit-logged (audit PRD "关键配置变更"): payment
    // providers keep their dedicated `payment_config.*` actions, all other
    // config types land under `realm_config.update`.
    let user_agent = user_agent_from_headers(&headers);
    for (provider, config_key) in payment_rows {
        audit_payment_config_change(
            &state,
            &identity,
            &realm_id,
            provider,
            &config_key,
            AuditAction::PaymentConfigUpdate,
            ip.clone(),
            user_agent.clone(),
        )
        .await;
    }
    for (config_type, config_key) in other_rows {
        audit_realm_config_change(
            &state,
            &identity,
            &realm_id,
            &config_type,
            &config_key,
            AuditAction::RealmConfigUpdate,
            ip.clone(),
            user_agent.clone(),
        )
        .await;
    }

    tracing::debug!(
        realm_id = %realm_id,
        config_count = configs.len(),
        "Batch upsert completed successfully"
    );

    // Invalidate realm cache after config update (fire-and-forget to avoid blocking response)
    let realm_id_clone = realm_id.clone();
    let permission_checker = state.permission_checker.clone();
    tokio::spawn(async move {
        let start = std::time::Instant::now();
        match permission_checker
            .invalidate_realm_cache(&realm_id_clone)
            .await
        {
            Ok(_) => {
                tracing::debug!(
                    realm_id = %realm_id_clone,
                    duration_ms = start.elapsed().as_millis(),
                    "Realm cache invalidated successfully"
                );
            }
            Err(e) => {
                tracing::warn!(
                    realm_id = %realm_id_clone,
                    error = %e,
                    "Failed to invalidate realm cache (non-critical)"
                );
            }
        }
    });

    let responses = configs.into_iter().map(to_response).collect();
    Ok(Json(responses))
}

/// Delete a config
#[utoipa::path(
    delete,
    path = "/api/configs/{configType}/{configKey}",
    tag = "realm_config",
    params(
        ("configType" = String, Path, description = "Config type"),
        ("configKey" = String, Path, description = "Config key")
    ),
    responses(
        (status = 204, description = "Config deleted"),
        (status = 401, description = "Unauthorized", body = ErrorResponse),
        (status = 403, description = "Forbidden - Insufficient permissions", body = ErrorResponse),
        (status = 404, description = "Not found", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    )
)]
pub async fn delete_realm_config(
    Path((config_type, config_key)): Path<(String, String)>,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let realm_config_service = state.service.realm_config_service();

    // Authorization must run before the provider-deletion guard below: the
    // guard's 400 message discloses per-provider subscription state, which
    // must not reach a caller from another realm (error-shape oracle).
    // The realm itself is pinned by the session token.
    let admin = AdminIdentity::require(identity.clone(), "realm configs")?;
    admin
        .require_permission(&state, "settings", "manage")
        .await?;
    let realm_id = admin.realm_id().to_string();

    tracing::debug!(
        realm_id = %realm_id,
        user_id = admin.user_id_string(),
        "Deleting realm config"
    );

    let parsed_config_type = parse_config_type(config_type.clone())?;
    reject_non_admin_platform_config(&realm_id, &parsed_config_type)?;
    reject_custom_domain_config(&parsed_config_type)?;
    reject_white_label_config(&parsed_config_type)?;
    ensure_provider_config_deletable(&state, &realm_id, &parsed_config_type).await?;

    // Capture the row identity before it is consumed by the delete call, so
    // the post-write audit knows what was removed: payment providers keep
    // their dedicated action, every other config type is audited under
    // `realm_config.delete` (audit PRD "关键配置变更").
    let deleted_config_kind = Some((
        provider_string_for_config_type(&parsed_config_type),
        parsed_config_type,
        config_key.clone(),
    ));

    realm_config_service
        .delete_config(identity.clone(), realm_id.clone(), config_type, config_key)
        .await
        .map_err(|e| match e {
            herald_core::domain::common::entities::app_errors::CoreError::Forbidden(msg) => {
                ApiError::forbidden(msg)
            }
            herald_core::domain::common::entities::app_errors::CoreError::NotFound => {
                ApiError::not_found("Config not found")
            }
            _ => {
                tracing::error!("Failed to delete realm config: {e}");
                ApiError::internal("Failed to delete realm config")
            }
        })?;

    let user_agent = user_agent_from_headers(&headers);
    if let Some((payment_provider, parsed_type, config_key)) = deleted_config_kind {
        match payment_provider {
            Some(provider) => {
                audit_payment_config_change(
                    &state,
                    &identity,
                    &realm_id,
                    provider,
                    &config_key,
                    AuditAction::PaymentConfigDelete,
                    ip.clone(),
                    user_agent.clone(),
                )
                .await;
            }
            None => {
                audit_realm_config_change(
                    &state,
                    &identity,
                    &realm_id,
                    &parsed_type,
                    &config_key,
                    AuditAction::RealmConfigDelete,
                    ip,
                    user_agent,
                )
                .await;
            }
        }
    }

    Ok(StatusCode::NO_CONTENT)
}

/// Get email configuration status for a realm
#[utoipa::path(
    get,
    path = "/api/configs/email/status",
    tag = "realm_config",
    responses(
        (status = 200, description = "Email configuration status", body = EmailStatusResponse),
        (status = 401, description = "Unauthorized", body = ErrorResponse),
        (status = 403, description = "Forbidden", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
pub async fn email_status(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Json<EmailStatusResponse>, ApiError> {
    let admin = AdminIdentity::require(identity, "email status")?;
    admin.require_permission(&state, "settings", "view").await?;
    let realm_id = admin.realm_id().to_string();

    let status = EmailService::is_email_configured(&state.pool, &realm_id)
        .await
        .map_err(|e| {
            tracing::error!("Failed to check email config: {e}");
            ApiError::internal("Failed to check email config")
        })?;

    Ok(Json(EmailStatusResponse {
        configured: status.configured,
        provider: status.provider,
        from_address: status.from_address,
        missing_fields: status.missing_fields,
    }))
}

/// Send a test email for a realm
#[utoipa::path(
    post,
    path = "/api/configs/email/test",
    tag = "realm_config",
    request_body = EmailTestRequest,
    responses(
        (status = 200, description = "Test email result", body = EmailTestResponse),
        (status = 400, description = "Bad request", body = ErrorResponse),
        (status = 401, description = "Unauthorized", body = ErrorResponse),
        (status = 403, description = "Forbidden", body = ErrorResponse),
        (status = 429, description = "Too many requests", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
pub async fn email_test(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Json(payload): Json<EmailTestRequest>,
) -> Result<Json<EmailTestResponse>, ApiError> {
    let admin = AdminIdentity::require(identity, "email test")?;
    admin
        .require_permission(&state, "settings", "manage")
        .await?;
    let realm_id = admin.realm_id().to_string();

    rate_limit_hit_forced(
        &state,
        format!("rl:email:test:{realm_id}:{}", admin.user_id_string()),
        3,
        60,
    )
    .await?;

    payload
        .validate()
        .map_err(|e| ApiError::bad_request(format!("Invalid recipient: {e}")))?;

    let status = EmailService::is_email_configured(&state.pool, &realm_id)
        .await
        .map_err(|e| {
            tracing::error!("Failed to check email config: {e}");
            ApiError::internal("Failed to check email config")
        })?;

    if !status.configured {
        return Err(ApiError::bad_request(
            "Email is not configured for this realm".to_string(),
        ));
    }

    match EmailService::send_email(
        &state.pool,
        &realm_id,
        &payload.recipient,
        "Test Email from Herald",
        "Test Email\n\nThis is a test email from your Herald instance.",
        "<h1>Test Email</h1><p>This is a test email from your Herald instance.</p>",
    )
    .await
    {
        Ok(()) => Ok(Json(EmailTestResponse {
            success: true,
            message: "Test email sent successfully".to_string(),
        })),
        Err(e) => {
            // Full error (may embed SMTP host/auth details) goes to logs only;
            // the response stays generic like every other internal error path.
            tracing::error!("Failed to send test email: {e}");
            Ok(Json(EmailTestResponse {
                success: false,
                message: "Failed to send test email; check server logs for details".to_string(),
            }))
        }
    }
}

/// Mirrors `email_status`: reports the selected provider and missing required
/// fields; drives the console's fail-closed switch state.
#[utoipa::path(
    get,
    path = "/api/configs/sms/status",
    operation_id = "sms_status",
    tag = "realm_config",
    responses(
        (status = 200, description = "SMS configuration status", body = SmsStatusResponse),
        (status = 401, description = "Unauthorized", body = ErrorResponse),
        (status = 403, description = "Forbidden", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
pub async fn sms_status(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Json<SmsStatusResponse>, ApiError> {
    let admin = AdminIdentity::require(identity, "sms status")?;
    admin.require_permission(&state, "settings", "view").await?;
    let realm_id = admin.realm_id().to_string();

    let status = SmsService::config_status(&state.pool, &realm_id)
        .await
        .map_err(|e| {
            tracing::error!("Failed to check SMS config: {e}");
            ApiError::internal("Failed to check SMS config")
        })?;

    Ok(Json(SmsStatusResponse {
        configured: status.configured,
        provider: status.provider,
        missing_fields: status.missing_fields,
    }))
}

/// Sends a real login-path code (no cheaper empty test template: SMS has
/// direct monetary cost); budget 1/min per admin plus the unified
/// per-(realm, phone) cap.
#[utoipa::path(
    post,
    path = "/api/configs/sms/test",
    operation_id = "sms_test",
    tag = "realm_config",
    request_body = SmsTestRequest,
    responses(
        (status = 200, description = "Test SMS sent", body = SmsTestResponse),
        (status = 400, description = "SMS channel not configured / invalid phone", body = ErrorResponse),
        (status = 401, description = "Unauthorized", body = ErrorResponse),
        (status = 403, description = "Forbidden", body = ErrorResponse),
        (status = 429, description = "Too many requests", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse),
        (status = 502, description = "SMS upstream send failed", body = ErrorResponse)
    )
)]
pub async fn sms_test(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    ClientIp(_ip): ClientIp,
    Json(payload): Json<SmsTestRequest>,
) -> Result<Json<SmsTestResponse>, ApiError> {
    let admin = AdminIdentity::require(identity, "sms test")?;
    admin
        .require_permission(&state, "settings", "manage")
        .await?;
    let realm_id = admin.realm_id().to_string();

    payload
        .validate()
        .map_err(|e| ApiError::bad_request(format!("Invalid phone: {e}")))?;

    let settings = load_phone_login_settings(&state, &realm_id).await?;
    let e164 = normalize_phone(&payload.phone, &settings.default_country_code)
        .ok_or_else(|| ApiError::bad_request("Invalid phone number"))?;

    if !is_sms_configured(&state, &realm_id).await? {
        return Err(ApiError::bad_request(
            "SMS channel is not configured for this realm".to_string(),
        ));
    }

    // Forced limiter sits after validation so a free 400 does not burn the
    // admin's 1/min test budget.
    rate_limit_hit_forced(
        &state,
        format!("rl:sms:test:{realm_id}:{}", admin.user_id_string()),
        SMS_TEST_SEND_USER_RATE_LIMIT.0,
        SMS_TEST_SEND_USER_RATE_LIMIT.1,
    )
    .await?;

    // The test path shares the unified per-(realm, phone) monetary cost bound.
    rate_limit_hit(
        &state,
        unified_sms_budget_key(&realm_id, &e164),
        SMS_OTP_SEND_PHONE_RATE_LIMIT.0,
        SMS_OTP_SEND_PHONE_RATE_LIMIT.1,
    )
    .await?;

    let code = herald_core::third::sms::generate_sms_code();
    SmsService::send_otp(&state.pool, &realm_id, &e164, &code)
        .await
        .map_err(map_sms_send_error)?;

    Ok(Json(SmsTestResponse {
        message: "Test SMS sent".to_string(),
        masked_phone: mask_phone(&e164).unwrap_or_else(|| "****".to_string()),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(config_type: ConfigType, config_key: &str, is_secret: bool) -> RealmConfig {
        RealmConfig {
            id: Uuid::now_v7(),
            realm_id: "realm-1".to_string(),
            config_type: config_type.clone(),
            config_key: config_key.to_string(),
            config_value: "top-secret-value".to_string(),
            is_secret,
            enabled: true,
            metadata: None,
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
        }
    }

    /// WHY: the realm-wide TOTP encryption key is the single most sensitive
    /// config row. Before the fix, a `settings.manage` admin could upsert
    /// `totp_key/version_1` with `isSecret:false` and read the key back in
    /// plaintext — the server-side forced-sensitive list is what guarantees a
    /// mislabeled (or maliciously relabeled) row still masks on read.
    #[test]
    fn totp_key_is_always_masked_even_when_stored_unflagged() {
        assert!(is_sensitive_config_key(&ConfigType::TotpKey, "version_1"));
        assert!(is_sensitive_config_key(
            &ConfigType::TotpKey,
            "anything-else"
        ));

        let response = to_response(config(ConfigType::TotpKey, "version_1", false));
        assert!(
            response.config_value.is_none(),
            "TOTP key stored with is_secret=false must still be masked on read"
        );
        assert_eq!(response.config_key, "version_1");
    }

    #[test]
    fn non_sensitive_config_value_is_returned_verbatim() {
        let response = to_response(config(ConfigType::Registration, "enabled", false));
        assert_eq!(response.config_value.as_deref(), Some("top-secret-value"));
    }

    #[test]
    fn provider_base_url_override_is_test_only() {
        // WHY: this value is consumed by API and worker HTTP clients. A
        // tenant-controlled production value would permit server-side requests
        // to private infrastructure.
        for provider in [
            ConfigType::Stripe,
            ConfigType::Creem,
            ConfigType::Apple,
            ConfigType::Google,
            ConfigType::Wechat,
            ConfigType::Sms,
        ] {
            assert!(
                reject_production_provider_base_url("production", &provider, "base_url").is_err()
            );
            assert!(reject_production_provider_base_url("test", &provider, "base_url").is_ok());
        }
        assert!(
            reject_production_provider_base_url("production", &ConfigType::Stripe, "api_key")
                .is_ok()
        );
    }

    /// WHY: a `custom_domain` settings row written through the generic configs
    /// API would skip hostname normalization (IDNA/Punycode) and the global
    /// claim check, desyncing the admin view from the request-time
    /// `custom_domain_mapping` table; a generic DELETE would leave the mapping
    /// row live. Every generic write path must refuse the type outright.
    #[test]
    fn custom_domain_rows_are_rejected_on_generic_config_writes() {
        assert!(reject_custom_domain_config(&ConfigType::CustomDomain).is_err());
        // Non-custom-domain types keep flowing through the generic path.
        assert!(reject_custom_domain_config(&ConfigType::Registration).is_ok());
        assert!(reject_custom_domain_config(&ConfigType::Stripe).is_ok());
    }

    /// WHY: the dedicated white-label surface validates branding values
    /// (CSS-declaration breakout, `url(` loading, markup smuggling) before
    /// they are stored or published. A `white_label` row written through the
    /// generic configs API skips that validation, and `/api/public-config`
    /// echoes stored values verbatim — opening a custom CSS injection surface
    /// the white-label PRD explicitly excludes. Every generic write path must
    /// refuse the type outright.
    #[test]
    fn white_label_rows_are_rejected_on_generic_config_writes() {
        assert!(reject_white_label_config(&ConfigType::WhiteLabel).is_err());
        // Non-white-label types keep flowing through the generic path.
        assert!(reject_white_label_config(&ConfigType::Registration).is_ok());
        assert!(reject_white_label_config(&ConfigType::Stripe).is_ok());
    }
}
