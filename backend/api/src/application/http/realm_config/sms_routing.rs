//! Multi-channel SMS region routing and per-channel i18n template management
//! (US-SP-005 / US-SP-006).
//!
//! Storage reuses `realm_config` with zero new tables:
//! - Non-secret JSON row: `(realm_id, 'sms', 'routing_v2', is_secret = false)`
//! - Per-channel sealed secret rows: `(realm_id, 'sms', 'channel_secret:{id}', is_secret = true)`
//!
//! Realm is derived strictly from the admin token (`AdminIdentity`).

use std::collections::{BTreeMap, HashMap, HashSet};

use axum::{
    Extension, Json,
    extract::State,
    http::{HeaderMap, StatusCode},
};
use herald_api_base::application::http::auth::util::{ClientIp, user_agent_from_headers};
use herald_api_base::application::http::common::auth_utils::AdminIdentity;
use herald_core::domain::audit::{
    AuditAction, AuditCategory, AuditEventRepository, AuditResult, AuditTargetType, NewAuditEvent,
};
use herald_core::domain::authentication::Identity;
use herald_core::domain::common::locale::{canonical_locale_tag, is_valid_locale_tag};
use herald_core::domain::user::phone::is_supported_country_code;
use herald_core::infrastructure::secret_sealing::seal_secret;
use herald_core::{
    SMS_CHANNEL_SECRET_PREFIX, SMS_ROUTING_CONFIG_KEY, SmsChannelStored, SmsRegionRouteStored,
    SmsRoutingConfigStored, SmsService, sms_channel_secret_key,
};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::application::http::server::api_entities::{ApiError, ErrorResponse};
use crate::application::http::state::AppState;

const MAX_SMS_CHANNELS: usize = 16;
const MAX_CHANNEL_ID_LEN: usize = 64;
const MAX_NAME_LEN: usize = 100;
const MAX_TEMPLATE_ID_LEN: usize = 128;

#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SmsChannelResponse {
    pub id: String,
    pub name: String,
    pub provider: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aliyun_access_key_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aliyun_sign_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub twilio_account_sid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub twilio_from: Option<String>,
    pub default_locale: String,
    pub default_template_id: String,
    pub templates: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    pub has_secret: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SmsChannelInput {
    pub id: String,
    pub name: String,
    pub provider: String,
    #[serde(default)]
    #[schema(required = false)]
    pub secret: Option<String>,
    #[serde(default)]
    #[schema(required = false)]
    pub aliyun_access_key_id: Option<String>,
    #[serde(default)]
    #[schema(required = false)]
    pub aliyun_sign_name: Option<String>,
    #[serde(default)]
    #[schema(required = false)]
    pub twilio_account_sid: Option<String>,
    #[serde(default)]
    #[schema(required = false)]
    pub twilio_from: Option<String>,
    #[serde(default)]
    #[schema(required = false)]
    pub default_locale: Option<String>,
    pub default_template_id: String,
    #[serde(default)]
    #[schema(required = false)]
    pub templates: BTreeMap<String, String>,
    #[serde(default)]
    #[schema(required = false)]
    pub base_url: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SmsRegionRouteDto {
    pub id: String,
    pub name: String,
    pub regions: Vec<String>,
    pub channel_id: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SmsRoutingConfigResponse {
    pub mode: String,
    pub channels: Vec<SmsChannelResponse>,
    pub routes: Vec<SmsRegionRouteDto>,
}

#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpsertSmsRoutingConfigRequest {
    pub channels: Vec<SmsChannelInput>,
    pub routes: Vec<SmsRegionRouteDto>,
}

fn field_bad_request(field: impl Into<String>, message: impl Into<String>) -> ApiError {
    ApiError::with_error_code_details(
        StatusCode::BAD_REQUEST,
        "bad_request",
        message,
        Some(serde_json::json!({ "field": field.into() })),
    )
}

fn is_valid_channel_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_CHANNEL_ID_LEN
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn non_empty_trimmed(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn is_valid_twilio_account_sid(sid: &str) -> bool {
    !sid.is_empty()
        && sid.len() <= 128
        && sid
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

async fn lock_sms_routing_realm(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    realm_id: &str,
) -> Result<(), ApiError> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('sms_routing:' || $1))")
        .bind(realm_id)
        .execute(&mut **tx)
        .await
        .map_err(|e| {
            tracing::error!(realm_id = %realm_id, error = %e, "Failed to lock SMS routing realm");
            ApiError::internal("Failed to save SMS routing configuration")
        })?;
    Ok(())
}

async fn load_existing_channel_secrets(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    realm_id: &str,
) -> Result<HashMap<String, String>, ApiError> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT config_key, config_value
         FROM realm_config
         WHERE realm_id = $1
           AND config_type = 'sms'
           AND enabled = true
           AND STARTS_WITH(config_key, $2)
           AND BTRIM(config_value) <> ''",
    )
    .bind(realm_id)
    .bind(SMS_CHANNEL_SECRET_PREFIX)
    .fetch_all(&mut **tx)
    .await
    .map_err(|e| {
        tracing::error!(realm_id = %realm_id, error = %e, "Failed to load SMS channel secrets");
        ApiError::internal("Failed to load SMS routing configuration")
    })?;

    Ok(rows.into_iter().collect())
}

fn to_channel_response(channel: SmsChannelStored, has_secret: bool) -> SmsChannelResponse {
    SmsChannelResponse {
        id: channel.id,
        name: channel.name,
        provider: channel.provider,
        aliyun_access_key_id: channel.aliyun_access_key_id,
        aliyun_sign_name: channel.aliyun_sign_name,
        twilio_account_sid: channel.twilio_account_sid,
        twilio_from: channel.twilio_from,
        default_locale: channel.default_locale,
        default_template_id: channel.default_template_id,
        templates: channel.templates,
        base_url: channel.base_url,
        has_secret,
    }
}

fn to_route_dto(route: SmsRegionRouteStored) -> SmsRegionRouteDto {
    SmsRegionRouteDto {
        id: route.id,
        name: route.name,
        regions: route.regions,
        channel_id: route.channel_id,
    }
}

async fn audit_sms_routing_change(
    state: &AppState,
    identity: &Identity,
    realm_id: &str,
    action: AuditAction,
    details: serde_json::Value,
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
            target_name: Some("sms/routing_v2".to_string()),
            result: AuditResult::Success,
            details: Some(details),
            ip_address: Some(ip),
            user_agent,
            trace_id: None,
        })
        .await
    {
        tracing::warn!(
            error = %e,
            realm_id = %realm_id,
            "Failed to record SMS routing audit event"
        );
    }
}

async fn ensure_routing_removable(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    realm_id: &str,
) -> Result<(), ApiError> {
    let settings =
        herald_api_base::application::http::auth::util::load_phone_login_settings_with_executor(
            &mut **tx, realm_id,
        )
        .await?;

    if settings.enabled {
        let has_legacy = SmsService::has_complete_legacy_config(&mut **tx, realm_id)
            .await
            .map_err(|e| {
                tracing::error!(realm_id = %realm_id, error = %e, "Failed to check legacy SMS config");
                ApiError::internal("Failed to validate SMS routing configuration")
            })?;
        if !has_legacy {
            return Err(ApiError::bad_request(
                "Cannot remove active SMS routing while phone login is enabled",
            ));
        }
    }
    Ok(())
}

async fn delete_sms_routing_rows(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    realm_id: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "DELETE FROM realm_config
         WHERE realm_id = $1
           AND config_type = 'sms'
           AND (config_key = $2 OR STARTS_WITH(config_key, $3))",
    )
    .bind(realm_id)
    .bind(SMS_ROUTING_CONFIG_KEY)
    .bind(SMS_CHANNEL_SECRET_PREFIX)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Get multi-channel SMS region routing configuration for the current realm
#[utoipa::path(
    get,
    path = "/api/configs/sms/routing",
    operation_id = "get_sms_routing_config",
    tag = "realm_config",
    responses(
        (status = 200, description = "SMS routing configuration", body = SmsRoutingConfigResponse),
        (status = 401, description = "Unauthorized", body = ErrorResponse),
        (status = 403, description = "Forbidden", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
pub async fn get_sms_routing_config(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Json<SmsRoutingConfigResponse>, ApiError> {
    let admin = AdminIdentity::require(identity, "sms routing")?;
    admin.require_permission(&state, "settings", "view").await?;
    let realm_id = admin.realm_id().to_string();

    let stored = SmsService::read_routing_config(&state.pool, &realm_id)
        .await
        .map_err(|e| {
            tracing::error!(realm_id = %realm_id, error = %e, "Failed to read SMS routing config");
            ApiError::internal("Failed to load SMS routing configuration")
        })?;

    let Some((routing, secrets)) = stored.filter(|(r, _)| !r.channels.is_empty()) else {
        return Ok(Json(SmsRoutingConfigResponse {
            mode: "legacy".to_string(),
            channels: Vec::new(),
            routes: Vec::new(),
        }));
    };

    let channels = routing
        .channels
        .into_iter()
        .map(|channel| {
            let has_secret = secrets.contains(&channel.id);
            to_channel_response(channel, has_secret)
        })
        .collect();
    let routes = routing.routes.into_iter().map(to_route_dto).collect();

    Ok(Json(SmsRoutingConfigResponse {
        mode: "routed".to_string(),
        channels,
        routes,
    }))
}

/// Create or update multi-channel SMS region routing configuration for the current realm
#[utoipa::path(
    put,
    path = "/api/configs/sms/routing",
    operation_id = "upsert_sms_routing_config",
    tag = "realm_config",
    request_body = UpsertSmsRoutingConfigRequest,
    responses(
        (status = 200, description = "SMS routing configuration saved", body = SmsRoutingConfigResponse),
        (status = 400, description = "Validation error", body = ErrorResponse),
        (status = 401, description = "Unauthorized", body = ErrorResponse),
        (status = 403, description = "Forbidden", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
pub async fn upsert_sms_routing_config(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(payload): Json<UpsertSmsRoutingConfigRequest>,
) -> Result<Json<SmsRoutingConfigResponse>, ApiError> {
    let admin = AdminIdentity::require(identity.clone(), "sms routing")?;
    admin
        .require_permission(&state, "settings", "manage")
        .await?;
    let realm_id = admin.realm_id().to_string();

    // Step 1: channel count & structural checks
    if payload.channels.len() > MAX_SMS_CHANNELS {
        return Err(field_bad_request(
            "channels",
            format!("At most {MAX_SMS_CHANNELS} SMS channels are allowed"),
        ));
    }

    let mut tx = state.pool.begin().await.map_err(|e| {
        tracing::error!(realm_id = %realm_id, error = %e, "Failed to start SMS routing transaction");
        ApiError::internal("Failed to save SMS routing configuration")
    })?;
    lock_sms_routing_realm(&mut tx, &realm_id).await?;

    let existing_secrets = load_existing_channel_secrets(&mut tx, &realm_id).await?;
    let production = herald_core::config::is_production(&state.app_env);

    let mut seen_channel_ids: HashSet<String> = HashSet::new();
    let mut stored_channels: Vec<SmsChannelStored> = Vec::with_capacity(payload.channels.len());
    let mut sealed_secrets: Vec<(String, String)> = Vec::with_capacity(payload.channels.len());

    for (idx, ch) in payload.channels.into_iter().enumerate() {
        let id = ch.id.trim().to_string();
        if !is_valid_channel_id(&id) {
            return Err(field_bad_request(
                format!("channels.{idx}.id"),
                "Channel id must be 1..=64 ASCII letters, digits, '_' or '-'",
            ));
        }
        if !seen_channel_ids.insert(id.clone()) {
            return Err(field_bad_request(
                format!("channels.{idx}.id"),
                format!("Duplicate SMS channel id '{id}'"),
            ));
        }

        let name = ch.name.trim().to_string();
        if name.is_empty() || name.chars().count() > MAX_NAME_LEN {
            return Err(field_bad_request(
                format!("channels.{idx}.name"),
                format!("Channel name must be 1..={MAX_NAME_LEN} characters"),
            ));
        }

        let provider = ch.provider.trim().to_string();
        if !matches!(provider.as_str(), "aliyun" | "twilio") {
            return Err(field_bad_request(
                format!("channels.{idx}.provider"),
                "SMS provider must be 'aliyun' or 'twilio'",
            ));
        }

        let base_url = non_empty_trimmed(ch.base_url.as_deref());
        if let Some(ref raw_url) = base_url {
            if production {
                return Err(field_bad_request(
                    format!("channels.{idx}.baseUrl"),
                    "Provider base_url overrides are disabled in production",
                ));
            }
            herald_core::domain::common::entities::provider_url::validate_provider_base_url(
                raw_url,
            )
            .map_err(|e| field_bad_request(format!("channels.{idx}.baseUrl"), e.to_string()))?;
        }

        // Step 3: required fields & leave-empty-to-preserve secret
        let secret_key = sms_channel_secret_key(&id);
        let sealed_secret = match non_empty_trimmed(ch.secret.as_deref()) {
            Some(raw_secret) => seal_secret(&raw_secret).map_err(|e| {
                tracing::error!(realm_id = %realm_id, channel_id = %id, error = %e, "Failed to seal SMS channel secret");
                ApiError::internal("Failed to protect SMS channel secret")
            })?,
            None => existing_secrets
                .get(&secret_key)
                .cloned()
                .ok_or_else(|| {
                    field_bad_request(
                        format!("channels.{idx}.secret"),
                        format!("Secret is required for SMS channel '{id}'"),
                    )
                })?,
        };

        let default_template_id = ch.default_template_id.trim().to_string();
        if default_template_id.is_empty()
            || default_template_id.chars().count() > MAX_TEMPLATE_ID_LEN
        {
            return Err(field_bad_request(
                format!("channels.{idx}.defaultTemplateId"),
                format!("Default template ID must be 1..={MAX_TEMPLATE_ID_LEN} characters"),
            ));
        }

        let (aliyun_access_key_id, aliyun_sign_name, twilio_account_sid, twilio_from) = if provider
            == "aliyun"
        {
            let ak = non_empty_trimmed(ch.aliyun_access_key_id.as_deref()).ok_or_else(|| {
                field_bad_request(
                    format!("channels.{idx}.aliyunAccessKeyId"),
                    "aliyunAccessKeyId is required for Aliyun SMS channels",
                )
            })?;
            let sign = non_empty_trimmed(ch.aliyun_sign_name.as_deref()).ok_or_else(|| {
                field_bad_request(
                    format!("channels.{idx}.aliyunSignName"),
                    "aliyunSignName is required for Aliyun SMS channels",
                )
            })?;
            (Some(ak), Some(sign), None, None)
        } else {
            let sid = non_empty_trimmed(ch.twilio_account_sid.as_deref()).ok_or_else(|| {
                field_bad_request(
                    format!("channels.{idx}.twilioAccountSid"),
                    "twilioAccountSid is required for Twilio SMS channels",
                )
            })?;
            if !is_valid_twilio_account_sid(&sid) {
                return Err(field_bad_request(
                    format!("channels.{idx}.twilioAccountSid"),
                    "twilioAccountSid must be 1..=128 ASCII letters, digits, '_' or '-'",
                ));
            }
            let from = non_empty_trimmed(ch.twilio_from.as_deref()).ok_or_else(|| {
                field_bad_request(
                    format!("channels.{idx}.twilioFrom"),
                    "twilioFrom is required for Twilio SMS channels",
                )
            })?;
            (None, None, Some(sid), Some(from))
        };

        // Step 4: locale tags & template map validation
        let default_locale = match non_empty_trimmed(ch.default_locale.as_deref()) {
            Some(raw_locale) => {
                if !is_valid_locale_tag(&raw_locale) {
                    return Err(field_bad_request(
                        format!("channels.{idx}.defaultLocale"),
                        format!("Invalid locale tag '{raw_locale}'"),
                    ));
                }
                canonical_locale_tag(&raw_locale)
            }
            None => "en".to_string(),
        };

        let mut canonical_templates = BTreeMap::new();
        for (raw_locale, raw_template_id) in ch.templates {
            let trimmed_locale = raw_locale.trim();
            if !is_valid_locale_tag(trimmed_locale) {
                return Err(field_bad_request(
                    format!("channels.{idx}.templates"),
                    format!("Invalid template locale tag '{raw_locale}'"),
                ));
            }
            let canon_locale = canonical_locale_tag(trimmed_locale);
            let trimmed_tpl = raw_template_id.trim();
            if trimmed_tpl.is_empty() || trimmed_tpl.chars().count() > MAX_TEMPLATE_ID_LEN {
                return Err(field_bad_request(
                    format!("channels.{idx}.templates.{canon_locale}"),
                    format!(
                        "Template ID for locale '{canon_locale}' must be 1..={MAX_TEMPLATE_ID_LEN} characters"
                    ),
                ));
            }
            if canonical_templates
                .insert(canon_locale.clone(), trimmed_tpl.to_string())
                .is_some()
            {
                return Err(field_bad_request(
                    format!("channels.{idx}.templates"),
                    format!(
                        "Duplicate template locale '{canon_locale}' after canonicalization in channel '{id}'"
                    ),
                ));
            }
        }

        sealed_secrets.push((secret_key, sealed_secret));
        stored_channels.push(SmsChannelStored {
            id,
            name,
            provider,
            aliyun_access_key_id,
            aliyun_sign_name,
            twilio_account_sid,
            twilio_from,
            default_locale,
            default_template_id,
            templates: canonical_templates,
            base_url,
        });
    }

    // Step 5: routes, channel references, and zero-overlap region validation
    let mut seen_route_ids: HashSet<String> = HashSet::new();
    let mut region_owners: HashMap<String, String> = HashMap::new();
    let mut stored_routes: Vec<SmsRegionRouteStored> = Vec::with_capacity(payload.routes.len());
    let mut allowed_regions: Vec<String> = Vec::new();

    for (idx, route) in payload.routes.into_iter().enumerate() {
        let route_id = route.id.trim().to_string();
        if !is_valid_channel_id(&route_id) {
            return Err(field_bad_request(
                format!("routes.{idx}.id"),
                "Route id must be 1..=64 ASCII letters, digits, '_' or '-'",
            ));
        }
        if !seen_route_ids.insert(route_id.clone()) {
            return Err(field_bad_request(
                format!("routes.{idx}.id"),
                format!("Duplicate SMS route id '{route_id}'"),
            ));
        }

        let route_name = route.name.trim().to_string();
        if route_name.is_empty() || route_name.chars().count() > MAX_NAME_LEN {
            return Err(field_bad_request(
                format!("routes.{idx}.name"),
                format!("Route name must be 1..={MAX_NAME_LEN} characters"),
            ));
        }

        let channel_id = route.channel_id.trim().to_string();
        if !seen_channel_ids.contains(&channel_id) {
            return Err(field_bad_request(
                format!("routes.{idx}.channelId"),
                format!("Route '{route_id}' references unknown channel '{channel_id}'"),
            ));
        }

        if route.regions.is_empty() {
            return Err(field_bad_request(
                format!("routes.{idx}.regions"),
                format!("Route '{route_id}' must contain at least one region"),
            ));
        }

        let mut normalized_regions = Vec::with_capacity(route.regions.len());
        let owner_label = format!("{route_name} ({route_id})");
        for raw_region in route.regions {
            let code = raw_region.trim().to_ascii_uppercase();
            if !is_supported_country_code(&code) {
                return Err(field_bad_request(
                    format!("routes.{idx}.regions"),
                    format!("Unsupported region code '{raw_region}' in route '{route_id}'"),
                ));
            }
            if let Some(previous_owner) = region_owners.insert(code.clone(), owner_label.clone()) {
                return Err(field_bad_request(
                    format!("routes.{idx}.regions"),
                    format!(
                        "Overlapping region '{code}' in route '{owner_label}' conflicts with route '{previous_owner}'"
                    ),
                ));
            }
            allowed_regions.push(code.clone());
            normalized_regions.push(code);
        }

        stored_routes.push(SmsRegionRouteStored {
            id: route_id,
            name: route_name,
            regions: normalized_regions,
            channel_id,
        });
    }
    allowed_regions.sort();

    // Step 6: reject half-configured routing (channels without routes) & guard active phone-login removal
    if !stored_channels.is_empty() && stored_routes.is_empty() {
        return Err(field_bad_request(
            "routes",
            "At least one region route is required when SMS channels are configured",
        ));
    }
    if stored_channels.is_empty() {
        ensure_routing_removable(&mut tx, &realm_id).await?;
    }

    // Step 7: atomic single-transaction persistence
    let now = chrono::Utc::now();

    if stored_channels.is_empty() {
        delete_sms_routing_rows(&mut tx, &realm_id)
            .await
            .map_err(|e| {
                tracing::error!(realm_id = %realm_id, error = %e, "Failed to clear SMS routing config");
                ApiError::internal("Failed to save SMS routing configuration")
            })?;
    } else {
        let routing_doc = SmsRoutingConfigStored {
            channels: stored_channels.clone(),
            routes: stored_routes.clone(),
        };
        let routing_json = serde_json::to_string(&routing_doc).map_err(|e| {
            tracing::error!(realm_id = %realm_id, error = %e, "Failed to serialize SMS routing config");
            ApiError::internal("Failed to save SMS routing configuration")
        })?;

        sqlx::query(
            "INSERT INTO realm_config (id, realm_id, config_type, config_key, config_value, is_secret, enabled, metadata, created_at, updated_at)
             VALUES (uuidv7(), $1, 'sms', $2, $3, false, true, '{}'::jsonb, $4, $4)
             ON CONFLICT (realm_id, config_type, config_key)
             DO UPDATE SET
                 config_value = EXCLUDED.config_value,
                 is_secret = false,
                 enabled = true,
                 updated_at = EXCLUDED.updated_at",
        )
        .bind(&realm_id)
        .bind(SMS_ROUTING_CONFIG_KEY)
        .bind(&routing_json)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            tracing::error!(realm_id = %realm_id, error = %e, "Failed to upsert SMS routing_v2");
            ApiError::internal("Failed to save SMS routing configuration")
        })?;

        let (active_secret_keys, sealed_values): (Vec<String>, Vec<String>) =
            sealed_secrets.into_iter().unzip();
        if !active_secret_keys.is_empty() {
            sqlx::query(
                "INSERT INTO realm_config (id, realm_id, config_type, config_key, config_value, is_secret, enabled, metadata, created_at, updated_at)
                 SELECT uuidv7(), $1, 'sms', t.k, t.v, true, true, '{}'::jsonb, $4, $4
                 FROM UNNEST($2::text[], $3::text[]) AS t(k, v)
                 ON CONFLICT (realm_id, config_type, config_key)
                 DO UPDATE SET
                     config_value = EXCLUDED.config_value,
                     is_secret = true,
                     enabled = true,
                     updated_at = EXCLUDED.updated_at",
            )
            .bind(&realm_id)
            .bind(&active_secret_keys)
            .bind(&sealed_values)
            .bind(now)
            .execute(&mut *tx)
            .await
            .map_err(|e| {
                tracing::error!(realm_id = %realm_id, error = %e, "Failed to upsert SMS channel secrets");
                ApiError::internal("Failed to save SMS routing configuration")
            })?;
        }

        // Remove orphaned channel_secret:* rows from channels removed in this save.
        sqlx::query(
            "DELETE FROM realm_config
             WHERE realm_id = $1
               AND config_type = 'sms'
               AND STARTS_WITH(config_key, $2)
               AND NOT (config_key = ANY($3))",
        )
        .bind(&realm_id)
        .bind(SMS_CHANNEL_SECRET_PREFIX)
        .bind(&active_secret_keys)
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            tracing::error!(realm_id = %realm_id, error = %e, "Failed to prune removed SMS channel secrets");
            ApiError::internal("Failed to save SMS routing configuration")
        })?;
    }

    tx.commit().await.map_err(|e| {
        tracing::error!(realm_id = %realm_id, error = %e, "Failed to commit SMS routing transaction");
        ApiError::internal("Failed to save SMS routing configuration")
    })?;

    let mode = if stored_channels.is_empty() {
        "legacy".to_string()
    } else {
        "routed".to_string()
    };
    let channel_ids: Vec<&str> = stored_channels.iter().map(|c| c.id.as_str()).collect();
    let providers: Vec<&str> = stored_channels
        .iter()
        .map(|c| c.provider.as_str())
        .collect();
    audit_sms_routing_change(
        &state,
        &identity,
        &realm_id,
        AuditAction::RealmConfigUpdate,
        serde_json::json!({
            "mode": mode,
            "channelIds": channel_ids,
            "providers": providers,
            "routeCount": stored_routes.len(),
            "allowedRegions": allowed_regions,
        }),
        ip,
        user_agent_from_headers(&headers),
    )
    .await;

    let response_channels = stored_channels
        .into_iter()
        .map(|channel| to_channel_response(channel, true))
        .collect();
    let response_routes = stored_routes.into_iter().map(to_route_dto).collect();

    Ok(Json(SmsRoutingConfigResponse {
        mode,
        channels: response_channels,
        routes: response_routes,
    }))
}

/// Delete multi-channel SMS region routing configuration and fall back to legacy single-channel mode
#[utoipa::path(
    delete,
    path = "/api/configs/sms/routing",
    operation_id = "delete_sms_routing_config",
    tag = "realm_config",
    responses(
        (status = 204, description = "SMS routing configuration deleted"),
        (status = 400, description = "Cannot remove active routing while phone login is enabled", body = ErrorResponse),
        (status = 401, description = "Unauthorized", body = ErrorResponse),
        (status = 403, description = "Forbidden", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
pub async fn delete_sms_routing_config(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let admin = AdminIdentity::require(identity.clone(), "sms routing")?;
    admin
        .require_permission(&state, "settings", "manage")
        .await?;
    let realm_id = admin.realm_id().to_string();

    let mut tx = state.pool.begin().await.map_err(|e| {
        tracing::error!(realm_id = %realm_id, error = %e, "Failed to start SMS routing delete transaction");
        ApiError::internal("Failed to delete SMS routing configuration")
    })?;
    lock_sms_routing_realm(&mut tx, &realm_id).await?;

    ensure_routing_removable(&mut tx, &realm_id).await?;

    delete_sms_routing_rows(&mut tx, &realm_id)
        .await
        .map_err(|e| {
            tracing::error!(realm_id = %realm_id, error = %e, "Failed to delete SMS routing config");
            ApiError::internal("Failed to delete SMS routing configuration")
        })?;

    tx.commit().await.map_err(|e| {
        tracing::error!(realm_id = %realm_id, error = %e, "Failed to commit SMS routing delete transaction");
        ApiError::internal("Failed to delete SMS routing configuration")
    })?;

    audit_sms_routing_change(
        &state,
        &identity,
        &realm_id,
        AuditAction::RealmConfigDelete,
        serde_json::json!({ "mode": "legacy" }),
        ip,
        user_agent_from_headers(&headers),
    )
    .await;

    Ok(StatusCode::NO_CONTENT)
}
