use axum::{
    Json,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
};
use herald_api_base::application::http::valid::Valid;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use utoipa::ToSchema;
use uuid::Uuid;
use validator::Validate;

use herald_api_base::application::http::auth::util::{
    ClientIp, ScopedSmsOtp, SmsOtpPurpose, claim_sms_otp_code, is_phone_login_enabled,
    load_phone_login_settings, map_sms_send_error, mask_phone, parse_phone, rate_limit_hit,
    store_otp_debug_echo, store_scoped_sms_otp_code, user_agent_from_headers,
    verify_turnstile_for_client_app,
};
use herald_api_base::application::http::server::api_entities::ApiError;
pub use herald_api_base::application::http::server::api_entities::ErrorResponse;
use herald_api_base::application::http::state::AppState;
use herald_core::domain::audit::{
    ActorType, AuditAction, AuditCategory, AuditEventRepository, AuditResult, AuditTargetType,
    NewAuditEvent,
};
use herald_core::domain::authentication::{AuthMethod, BrowserTokenService};
use herald_core::domain::client::{ClientPhonePolicy, is_cimd_client_id, ports::ClientService};
use herald_core::domain::common::entities::app_errors::CoreError;
use herald_core::domain::security_constants::{
    DEFAULT_OAUTH_CODE_TTL_SECONDS, PHONE_LOGIN_STATUS_IP_RATE_LIMIT, SMS_OTP_CODE_TTL_SECONDS,
    SMS_OTP_SEND_IP_RATE_LIMIT, SMS_OTP_SEND_PHONE_RATE_LIMIT, SMS_OTP_VERIFY_IP_RATE_LIMIT,
    SMS_OTP_VERIFY_PHONE_RATE_LIMIT, unified_sms_budget_key,
};
use herald_core::domain::user::ports::UserRepository;
use herald_core::domain::user_totp::UserTotpRepository;
use herald_core::infrastructure::user_totp::PostgresUserTotpRepository;
use herald_core::third::sms::{SmsLocalePreference, SmsService};

use crate::browser_token::BrowserTokenResponse;
use crate::login::ensure_oauth_redirect_fields;
use crate::mailflow;

const UNIFORM_SMS_VERIFY_ERROR: &str = "Invalid or expired verification code";

#[derive(Debug, Deserialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase")]
pub struct SmsOtpSendRequest {
    /// Format authority is the server: every malformed variant maps to one uniform `invalid_phone`.
    #[validate(length(min = 1, max = 32))]
    pub phone: String,
    #[validate(length(min = 1, max = 36))]
    pub client_id: String,
    #[serde(default)]
    #[schema(required = false)]
    pub turnstile_token: Option<String>,
    /// Optional target OAuth client ID when sending from a hosted login page so
    /// target `phone_policy` and `default_locale` are enforced before sending SMS.
    #[serde(default)]
    #[schema(required = false)]
    pub oauth_client_id: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SmsOtpSendResponse {
    pub message: String,
    pub expires_in_seconds: u64,
    /// Backend-masked form; the frontend never receives the raw number.
    pub masked_phone: String,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SmsOtpVerifyRequest {
    pub phone: String,
    pub code: String, // 6 ASCII digits, validated below.
    pub client_id: String,
    #[serde(default)]
    #[schema(required = false)]
    pub turnstile_token: Option<String>,
    #[serde(default)]
    #[schema(required = false)]
    pub agreements: Option<Vec<crate::consent_gate::AuthConsentAgreement>>,
    /// Optional OAuth/PKCE continuation parameters (mirrors `LoginRequestPayload`).
    /// First-party browsers use this with `beginFirstPartyPkceFlow` to obtain a `FirstParty`
    /// session carrying `auth_method = sms_otp`.
    #[serde(default)]
    #[schema(required = false)]
    pub oauth_client_id: Option<String>,
    #[serde(default)]
    #[schema(required = false)]
    pub redirect_uri: Option<String>,
    #[serde(default)]
    #[schema(required = false)]
    pub state: Option<String>,
}

impl Validate for SmsOtpVerifyRequest {
    fn validate(&self) -> Result<(), validator::ValidationErrors> {
        let mut errors = validator::ValidationErrors::new();

        if self.client_id.is_empty() || self.client_id.len() > 36 {
            errors.add("client_id", validator::ValidationError::new("length"));
        }
        // Bound the identifier before it reaches Redis keys.
        if self.phone.trim().is_empty() || self.phone.len() > 32 {
            errors.add("phone", validator::ValidationError::new("length"));
        }
        if self.code.len() != 6 || !self.code.bytes().all(|b| b.is_ascii_digit()) {
            errors.add("code", validator::ValidationError::new("invalid_format"));
        }
        if self.agreements.as_ref().is_some_and(|a| a.len() > 2) {
            errors.add("agreements", validator::ValidationError::new("length"));
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PhoneLoginStatusQuery {
    pub client_id: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PhoneLoginStatusResponse {
    pub enabled: bool,
    pub sms_otp_enabled: bool,
    pub phone_password_enabled: bool,
    pub bind_allowed: bool,
}

/// sha256 of the E.164 phone — the code key and attempts counter must address the same identity.
pub(crate) fn phone_digest(e164: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(e164.as_bytes());
    hex::encode(hasher.finalize())
}

/// `smsotp:login:{realm_id}:{client_id}:{sha256(e164)}` — client-scoped login code (US-SP-001).
fn login_otp_key(realm_id: &str, client_id: &str, e164: &str) -> String {
    format!(
        "smsotp:login:{}:{}:{}",
        realm_id,
        client_id,
        phone_digest(e164)
    )
}

fn login_attempts_key(realm_id: &str, client_id: &str, e164: &str) -> String {
    format!(
        "smsotp:login:attempts:{}:{}:{}",
        realm_id,
        client_id,
        phone_digest(e164)
    )
}

pub fn phone_login_disabled_for_client_error() -> ApiError {
    ApiError::with_error_code(
        StatusCode::FORBIDDEN,
        "phone_login_disabled_for_client",
        "Phone login is disabled for this client application",
    )
}

/// Send an SMS OTP login code to a BOUND phone.
///
/// Anti-enumeration posture (US-SP-003 / DEC-support-phone-001): all static gates
/// (realm switch, Client App policy, Turnstile, IP rate limit, phone parsing,
/// region-route pre-check, and login-send per-phone cooldown) run BEFORE user lookup.
/// Unregistered or inactive numbers receive a byte-identical 200 without sending SMS,
/// creating an account, storing an OTP, or debiting `unified_sms_budget_key`.
#[utoipa::path(
    post,
    path = "/api/auth/{realmId}/login/sms-otp/send",
    operation_id = "sms_otp_send",
    tag = "auth",
    params(
        ("realmId" = String, Path, description = "Realm ID")
    ),
    request_body = SmsOtpSendRequest,
    responses(
        (status = 200, description = "Verification code sent (or uniform anti-enumeration 200).", body = SmsOtpSendResponse),
        (status = 400, description = "Phone login not enabled / invalid phone / region not allowed / SMS channel unusable", body = ErrorResponse),
        (status = 401, description = "Turnstile verification failed / client app invalid", body = ErrorResponse),
        (status = 403, description = "Phone login disabled for this client application", body = ErrorResponse),
        (status = 429, description = "Rate limited", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
        (status = 502, description = "SMS upstream send failed", body = ErrorResponse),
    )
)]
pub async fn sms_otp_send(
    Path(realm_id): Path<String>,
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Valid(Json(payload)): Valid<Json<SmsOtpSendRequest>>,
) -> Result<Json<SmsOtpSendResponse>, ApiError> {
    // IP rate limit before DB lookups and outbound Turnstile calls.
    rate_limit_hit(
        &state,
        format!("rl:sms:login:send:ip:{ip}"),
        SMS_OTP_SEND_IP_RATE_LIMIT.0,
        SMS_OTP_SEND_IP_RATE_LIMIT.1,
    )
    .await?;

    let settings = load_phone_login_settings(&state, &realm_id).await?;
    if !settings.enabled {
        return Err(ApiError::bad_request(
            "Phone login is not enabled for this realm".to_string(),
        ));
    }

    // Validate Client App before Turnstile (D-PROTECT-01).
    let client_app =
        mailflow::require_enabled_client(&state, &realm_id, &payload.client_id).await?;

    // Client App phone policy gate (explicit 403, never fake 200; US-SP-007).
    if !client_app.phone_policy.allows_sms_otp(settings.enabled) {
        return Err(phone_login_disabled_for_client_error());
    }

    verify_turnstile_for_client_app(&state, &client_app, payload.turnstile_token.as_deref(), &ip)
        .await?;

    // 5b. Target OAuth client policy & locale (checked after Turnstile + IP rate limit).
    let mut effective_default_locale = client_app.default_locale.clone();
    if let Some(oid) = payload
        .oauth_client_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != payload.client_id && !is_cimd_client_id(s))
    {
        match state
            .service
            .client_service()
            .get_client_app_by_client_id(&realm_id, oid)
            .await
        {
            Ok(oauth_client) => {
                if !oauth_client.phone_policy.allows_sms_otp(settings.enabled) {
                    return Err(phone_login_disabled_for_client_error());
                }
                if oauth_client.default_locale.is_some() {
                    effective_default_locale = oauth_client.default_locale;
                }
            }
            Err(CoreError::NotFound) => {}
            Err(error) => {
                tracing::error!(
                    %error,
                    realm_id = %realm_id,
                    client_id = %oid,
                    "OAuth client lookup failed during SMS OTP send"
                );
                return Err(ApiError::internal("Internal server error".to_string()));
            }
        }
    }

    // 6. Parse E.164 and exact destination region.
    let parsed = parse_phone(&payload.phone, &settings.default_country_code)
        .ok_or_else(|| ApiError::bad_request("Invalid phone number"))?;
    let masked = mask_phone(&parsed.e164).unwrap_or_else(|| "****".to_string());

    // 7. Static channel & region-routing whitelist pre-check BEFORE user lookup
    //    so unlisted regions or missing channels never become a registration oracle.
    let route = SmsService::resolve_route(&state.pool, &realm_id, &parsed.e164, &parsed.region)
        .await
        .map_err(map_sms_send_error)?;

    // 8. Login-specific per-(realm, phone) cooldown BEFORE user lookup:
    //    both registered and unregistered numbers see [200, 429] on rapid repeats,
    //    while unregistered numbers never consume `unified_sms_budget_key`.
    rate_limit_hit(
        &state,
        format!("rl:sms:login:send:phone:{realm_id}:{}", parsed.e164),
        SMS_OTP_SEND_PHONE_RATE_LIMIT.0,
        SMS_OTP_SEND_PHONE_RATE_LIMIT.1,
    )
    .await?;

    // 9. Lookup bound account; unregistered or non-active gets uniform 200 fake success.
    let user_opt = match state
        .user_repository
        .get_user_by_phone(&realm_id, &parsed.e164)
        .await
    {
        Ok(opt) => opt,
        Err(e) => {
            tracing::error!(realm_id = %realm_id, error = %e, "Failed to look up user for SMS OTP send");
            return Err(ApiError::internal("Internal server error"));
        }
    };

    let Some(user) = user_opt.filter(|u| u.is_active()) else {
        return Ok(Json(SmsOtpSendResponse {
            message: "ok".to_string(),
            expires_in_seconds: SMS_OTP_CODE_TTL_SECONDS,
            masked_phone: masked,
        }));
    };

    // Unified cross-entry budget charged only when an SMS will actually be sent.
    rate_limit_hit(
        &state,
        unified_sms_budget_key(&realm_id, &parsed.e164),
        SMS_OTP_SEND_PHONE_RATE_LIMIT.0,
        SMS_OTP_SEND_PHONE_RATE_LIMIT.1,
    )
    .await?;

    let code = herald_core::third::sms::generate_sms_code();
    let key = login_otp_key(&realm_id, &payload.client_id, &parsed.e164);
    store_scoped_sms_otp_code(
        &state.cache,
        &key,
        &login_attempts_key(&realm_id, &payload.client_id, &parsed.e164),
        &code,
        &realm_id,
        &payload.client_id,
        user.id,
        &parsed.e164,
        SmsOtpPurpose::Login,
        user.phone_version,
    )
    .await?;
    store_otp_debug_echo(
        &state.cache,
        &key,
        &code,
        SMS_OTP_CODE_TTL_SECONDS,
        &state.app_env,
    )
    .await?;

    let accept_language = headers
        .get(axum::http::header::ACCEPT_LANGUAGE)
        .and_then(|v| v.to_str().ok());
    SmsService::send_otp_with_route(
        &route,
        &parsed.e164,
        &code,
        SmsLocalePreference {
            user_locale: user.locale.as_deref(),
            request_accept_language: accept_language,
            client_default_locale: effective_default_locale.as_deref(),
        },
    )
    .await
    .map_err(map_sms_send_error)?;

    tracing::info!(realm_id = %realm_id, "SMS OTP code sent");

    Ok(Json(SmsOtpSendResponse {
        message: "ok".to_string(),
        expires_in_seconds: SMS_OTP_CODE_TTL_SECONDS,
        masked_phone: masked,
    }))
}

/// Verify an SMS OTP login code and issue a session or OAuth authorization code.
///
/// Reuses the password-login completion chain: second-factor gate (TOTP/passkey
/// → temp token), consent gate, optional OAuth/PKCE redirect, or `BrowserTokenResponse`.
/// Unknown/expired/wrong/exhausted/mismatched-context/stale-`phone_version` submissions
/// all collapse to the same 400 error (US-SP-001, US-SP-003).
#[utoipa::path(
    post,
    path = "/api/auth/{realmId}/login/sms-otp/verify",
    operation_id = "sms_otp_verify",
    tag = "auth",
    params(
        ("realmId" = String, Path, description = "Realm ID")
    ),
    request_body = SmsOtpVerifyRequest,
    responses(
        (status = 200, description = "Verification successful", body = BrowserTokenResponse),
        (status = 400, description = "Phone login not enabled / invalid phone / invalid or expired verification code", body = ErrorResponse),
        (status = 401, description = "Client App invalid / Turnstile failed", body = ErrorResponse),
        (status = 403, description = "Phone login disabled for client / account disabled", body = ErrorResponse),
        (status = 429, description = "Rate limited", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
pub async fn sms_otp_verify(
    Path(realm_id): Path<String>,
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Valid(Json(payload)): Valid<Json<SmsOtpVerifyRequest>>,
) -> Result<impl IntoResponse, ApiError> {
    let user_agent = user_agent_from_headers(&headers);

    // IP rate limit before DB lookups.
    rate_limit_hit(
        &state,
        format!("rl:sms:login:verify:ip:{ip}"),
        SMS_OTP_VERIFY_IP_RATE_LIMIT.0,
        SMS_OTP_VERIFY_IP_RATE_LIMIT.1,
    )
    .await?;

    let settings = load_phone_login_settings(&state, &realm_id).await?;
    if !settings.enabled {
        return Err(ApiError::bad_request(
            "Phone login is not enabled for this realm".to_string(),
        ));
    }

    ensure_oauth_redirect_fields(
        payload.oauth_client_id.as_deref(),
        payload.redirect_uri.as_deref(),
        payload.state.as_deref(),
    )?;

    // Validate Client App before Turnstile (D-PROTECT-01).
    let client_app =
        mailflow::require_enabled_client(&state, &realm_id, &payload.client_id).await?;

    let parsed = parse_phone(&payload.phone, &settings.default_country_code)
        .ok_or_else(|| ApiError::bad_request("Invalid phone number"))?;
    let e164 = parsed.e164;

    rate_limit_hit(
        &state,
        format!("rl:sms:login:verify:realm:{realm_id}:phone:{e164}"),
        SMS_OTP_VERIFY_PHONE_RATE_LIMIT.0,
        SMS_OTP_VERIFY_PHONE_RATE_LIMIT.1,
    )
    .await?;

    // 6. Turnstile gate.
    verify_turnstile_for_client_app(&state, &client_app, payload.turnstile_token.as_deref(), &ip)
        .await?;

    // 6b. Policy subject check (`oauthClientId` takes precedence when non-CIMD).
    // Non-destructive lookup after rate limit & Turnstile so `ensure_mcp_client_still_enabled`
    // retains its 403/500 contract and `oauth_client_id` cannot be enumerated without bot/rate checks.
    let target_phone_policy = match payload.oauth_client_id.as_deref() {
        Some(oid) if oid != payload.client_id && !is_cimd_client_id(oid) => {
            match state
                .service
                .client_service()
                .get_client_app_by_client_id(&realm_id, oid)
                .await
            {
                Ok(oauth_client) => oauth_client.phone_policy,
                Err(CoreError::NotFound) => client_app.phone_policy,
                Err(error) => {
                    tracing::error!(
                        %error,
                        realm_id = %realm_id,
                        client_id = %oid,
                        "OAuth client lookup failed during SMS OTP verify"
                    );
                    return Err(ApiError::internal("Internal server error".to_string()));
                }
            }
        }
        _ => client_app.phone_policy,
    };
    if !target_phone_policy.allows_sms_otp(settings.enabled) {
        return Err(phone_login_disabled_for_client_error());
    }

    // 7. Claim ScopedSmsOtp and verify full context + account.phone_version.
    let key = login_otp_key(&realm_id, &payload.client_id, &e164);
    let attempts_key = login_attempts_key(&realm_id, &payload.client_id, &e164);
    let record = match claim_sms_otp_code::<ScopedSmsOtp>(
        &state.cache,
        &key,
        &attempts_key,
        &payload.code,
        &state.app_env,
    )
    .await?
    {
        Ok(record) => record,
        Err(_) => {
            record_login_failure(
                &state,
                &realm_id,
                &e164,
                &ip,
                user_agent.as_deref(),
                "invalid_code",
            )
            .await;
            return Err(ApiError::bad_request(UNIFORM_SMS_VERIFY_ERROR));
        }
    };

    if !record.matches_context(
        &realm_id,
        &payload.client_id,
        None,
        Some(&e164),
        SmsOtpPurpose::Login,
        None,
    ) {
        record_login_failure(
            &state,
            &realm_id,
            &e164,
            &ip,
            user_agent.as_deref(),
            "context_mismatch",
        )
        .await;
        return Err(ApiError::bad_request(UNIFORM_SMS_VERIFY_ERROR));
    }

    let user = match state.user_repository.get_user_by_id(record.user_id).await {
        Ok(user) => user,
        Err(CoreError::NotFound) => {
            record_login_failure(
                &state,
                &realm_id,
                &e164,
                &ip,
                user_agent.as_deref(),
                "user_not_found",
            )
            .await;
            return Err(ApiError::bad_request(UNIFORM_SMS_VERIFY_ERROR));
        }
        Err(e) => {
            tracing::error!(realm_id = %realm_id, error = %e, "Failed to look up user for SMS OTP verify");
            return Err(ApiError::internal("Internal server error"));
        }
    };

    if user.realm_id != realm_id
        || user.phone.as_deref() != Some(e164.as_str())
        || user.phone_version != record.phone_version
    {
        record_login_failure(
            &state,
            &realm_id,
            &e164,
            &ip,
            user_agent.as_deref(),
            "phone_binding_changed",
        )
        .await;
        return Err(ApiError::bad_request(UNIFORM_SMS_VERIFY_ERROR));
    }

    // Disabled accounts cannot log in even with a valid, matching code (US-PL-002).
    if !user.is_active() {
        record_login_failure(
            &state,
            &realm_id,
            &e164,
            &ip,
            user_agent.as_deref(),
            "disabled_account",
        )
        .await;
        return Err(ApiError::forbidden("Account is disabled"));
    }

    // Second-factor gate — SMS OTP must never bypass an existing TOTP/passkey factor.
    let totp_repo = PostgresUserTotpRepository::new(state.db.clone());
    let has_totp = totp_repo
        .get_config_by_user_id(user.id)
        .await?
        .map(|config| config.enabled)
        .unwrap_or(false);
    let has_passkey = crate::passkey_rp::login_second_factor_has_passkey(
        &state,
        &user.realm_id,
        user.id,
        &headers,
        Some(client_app.id),
    )
    .await?;

    let mut second_factors = Vec::new();
    if has_totp {
        second_factors.push("totp");
    }
    if has_passkey {
        second_factors.push("passkey");
    }

    crate::eic_access_gate::require_mfa_or_enrollment(
        &state,
        &user.realm_id,
        user.id,
        &client_app,
        !second_factors.is_empty(),
    )
    .await?;
    if !second_factors.is_empty() {
        let temp_token = format!("totp_login_{}", Uuid::now_v7());
        let temp_key = format!("totp:temp:{}", temp_token);
        let mut temp_session_data = serde_json::json!({
            "user_id": user.id,
            "realm_id": realm_id.clone(),
            "client_id": payload.client_id,
            "client_app_id": client_app.id,
            "client_ip": ip.clone(),
            "flow": "custom_user_ui",
            "auth_method": AuthMethod::SmsOtp.as_str(),
        });
        if let Some(obj) = temp_session_data.as_object_mut() {
            if let Some(ref oauth_client_id) = payload.oauth_client_id {
                obj.insert(
                    "oauth_client_id".to_string(),
                    serde_json::json!(oauth_client_id),
                );
            }
            if let Some(ref redirect_uri) = payload.redirect_uri {
                obj.insert("redirect_uri".to_string(), serde_json::json!(redirect_uri));
            }
            if let Some(ref oauth_state) = payload.state {
                obj.insert("state".to_string(), serde_json::json!(oauth_state));
            }
        }
        state
            .cache
            .set_ex(&temp_key, temp_session_data.to_string().into_bytes(), 300) // 5 minutes
            .await
            .map_err(|_| ApiError::internal("Internal server error"))?;

        if let Err(audit_err) = state
            .audit_event_repository
            .create(NewAuditEvent {
                realm_id: realm_id.clone(),
                category: AuditCategory::Auth,
                action: AuditAction::AuthLogin,
                actor_id: user.id.to_string(),
                actor_type: Some(ActorType::User),
                actor_name: Some(user.email.clone()),
                target_type: AuditTargetType::User,
                target_id: user.id.to_string(),
                target_name: Some(user.email.clone()),
                result: AuditResult::Success,
                details: Some(serde_json::json!({
                    "method": "sms_otp",
                    "totp_required": has_totp,
                    "passkey_required": has_passkey,
                })),
                ip_address: Some(ip.clone()),
                user_agent,
                trace_id: None,
            })
            .await
        {
            tracing::warn!(error = %audit_err, "Failed to record SMS OTP login audit event");
        }

        return Ok(Json(crate::login::LoginResponse {
            message: "second factor required".to_string(),
            user_id: user.id,
            realm_id: realm_id.clone(),
            requires_totp: Some(has_totp),
            second_factors: Some(second_factors.iter().map(|f| f.to_string()).collect()),
            temp_token: Some(temp_token),
            expires_in_seconds: 300,
            redirect_to: None,
            consent_required: None,
            agreements: None,
            restricted_session: None,
        })
        .into_response());
    }

    if let Some(summaries) = crate::consent_gate::evaluate_login_consent_gate(
        &state,
        &user,
        &realm_id,
        payload.agreements.as_deref(),
        Some(ip.clone()),
        user_agent.clone(),
    )
    .await
    {
        let restricted_session = crate::consent_gate::mint_consent_restricted_session(
            &state,
            &user,
            &client_app,
            user_agent.clone(),
            Some(ip.clone()),
            AuthMethod::SmsOtp,
        )
        .await?;
        let body = serde_json::json!({
            "message": "consent required",
            "consentRequired": true,
            "agreements": summaries,
            "restrictedSession": BrowserTokenResponse::from(restricted_session),
        });
        return Ok(Json(body).into_response());
    }

    // Optional OAuth/PKCE continuation (including first-party PKCE -> FirstParty session).
    if let (Some(oauth_client_id), Some(redirect_uri), Some(state_param)) = (
        payload.oauth_client_id.as_deref(),
        payload.redirect_uri.as_deref(),
        payload.state.as_deref(),
    ) {
        if let Some(consent_url) = crate::oauth_oidc::oauth_consent_redirect_if_needed(
            &state,
            &realm_id,
            user.id,
            &client_app.client_id,
            oauth_client_id,
            redirect_uri,
            state_param,
        )
        .await?
        {
            let tokens = state
                .browser_token_service
                .create_token_family_with_auth_method(
                    &user,
                    &client_app,
                    user_agent.clone(),
                    Some(ip.clone()),
                    AuthMethod::SmsOtp,
                )
                .await?;
            if let Err(audit_err) = state
                .audit_event_repository
                .create(NewAuditEvent {
                    realm_id: realm_id.clone(),
                    category: AuditCategory::Auth,
                    action: AuditAction::AuthLogin,
                    actor_id: user.id.to_string(),
                    actor_type: Some(ActorType::User),
                    actor_name: Some(user.email.clone()),
                    target_type: AuditTargetType::User,
                    target_id: user.id.to_string(),
                    target_name: Some(user.email.clone()),
                    result: AuditResult::Success,
                    details: Some(serde_json::json!({
                        "method": "sms_otp",
                        "client_id": payload.client_id,
                        "oauth": true,
                    })),
                    ip_address: Some(ip.clone()),
                    user_agent: user_agent.clone(),
                    trace_id: None,
                })
                .await
            {
                tracing::warn!(error = %audit_err, "Failed to record SMS OTP login audit event");
            }
            return Ok(crate::oauth_oidc::deferred_consent_token_response(
                tokens,
                &consent_url,
            ));
        }

        let state_data = crate::oauth_oidc::load_and_match_state(
            &state.cache,
            oauth_client_id,
            redirect_uri,
            state_param,
            &realm_id,
            true,
        )
        .await?;

        crate::oauth_oidc::ensure_mcp_client_still_enabled(&state, &realm_id, oauth_client_id)
            .await?;

        let auth_code = format!("ac_{}", Uuid::now_v7());
        let code_challenge = state_data
            .get("code_challenge")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .to_string();

        let code_key = format!("oauth:code:{}", auth_code);
        let code_value = crate::oauth_oidc::build_oauth_code_record_from_state(
            &code_challenge,
            oauth_client_id,
            redirect_uri,
            &user.id.to_string(),
            &realm_id,
            &state_data,
            Some(AuthMethod::SmsOtp.as_str()),
        );

        state
            .cache
            .set_ex(
                &code_key,
                code_value.into_bytes(),
                DEFAULT_OAUTH_CODE_TTL_SECONDS,
            )
            .await
            .map_err(|_| ApiError::internal("Internal server error".to_string()))?;

        if let Err(audit_err) = state
            .audit_event_repository
            .create(NewAuditEvent {
                realm_id: realm_id.clone(),
                category: AuditCategory::Auth,
                action: AuditAction::AuthLogin,
                actor_id: user.id.to_string(),
                actor_type: Some(ActorType::User),
                actor_name: Some(user.email.clone()),
                target_type: AuditTargetType::User,
                target_id: user.id.to_string(),
                target_name: Some(user.email.clone()),
                result: AuditResult::Success,
                details: Some(serde_json::json!({
                    "method": "sms_otp",
                    "client_id": payload.client_id,
                    "oauth": true,
                })),
                ip_address: Some(ip.clone()),
                user_agent,
                trace_id: None,
            })
            .await
        {
            tracing::warn!(error = %audit_err, "Failed to record SMS OTP login audit event");
        }

        let redirect_to = crate::oauth_oidc::append_code_and_state(
            redirect_uri,
            &auth_code,
            state_param,
            crate::oauth_oidc::state_iss(&state_data),
        );

        return Ok(Json(crate::login::LoginResponse {
            message: "ok".to_string(),
            user_id: user.id,
            realm_id: realm_id.clone(),
            requires_totp: Some(false),
            second_factors: None,
            temp_token: None,
            expires_in_seconds: DEFAULT_OAUTH_CODE_TTL_SECONDS as i64,
            redirect_to: Some(redirect_to),
            consent_required: None,
            agreements: None,
            restricted_session: None,
        })
        .into_response());
    }

    let tokens = state
        .browser_token_service
        .create_token_family_with_auth_method(
            &user,
            &client_app,
            user_agent.clone(),
            Some(ip.clone()),
            AuthMethod::SmsOtp,
        )
        .await?;

    if let Err(audit_err) = state
        .audit_event_repository
        .create(NewAuditEvent {
            realm_id: realm_id.clone(),
            category: AuditCategory::Auth,
            action: AuditAction::AuthLogin,
            actor_id: user.id.to_string(),
            actor_type: Some(ActorType::User),
            actor_name: Some(user.email.clone()),
            target_type: AuditTargetType::User,
            target_id: user.id.to_string(),
            target_name: Some(user.email.clone()),
            result: AuditResult::Success,
            details: Some(serde_json::json!({"method": "sms_otp"})),
            ip_address: Some(ip.clone()),
            user_agent,
            trace_id: None,
        })
        .await
    {
        tracing::warn!(error = %audit_err, "Failed to record SMS OTP login audit event");
    }

    Ok(Json(BrowserTokenResponse::from(tokens)).into_response())
}

/// Public phone-login enablement flags for a Realm (and optional Client App).
/// Fail-closed: absent, disabled, or CIMD client ⇒ all flags false.
#[utoipa::path(
    get,
    path = "/api/auth/{realmId}/phone-login/status",
    operation_id = "phone_login_status",
    tag = "auth",
    params(
        ("realmId" = String, Path, description = "Realm ID"),
        ("clientId" = Option<String>, Query, description = "Optional Client App ID for policy narrowing")
    ),
    responses(
        (status = 200, description = "Phone login status", body = PhoneLoginStatusResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
pub async fn phone_login_status(
    Path(realm_id): Path<String>,
    Query(query): Query<PhoneLoginStatusQuery>,
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
) -> Result<Json<PhoneLoginStatusResponse>, ApiError> {
    rate_limit_hit(
        &state,
        format!("rl:phone-login-status:ip:{ip}"),
        PHONE_LOGIN_STATUS_IP_RATE_LIMIT.0,
        PHONE_LOGIN_STATUS_IP_RATE_LIMIT.1,
    )
    .await?;

    let trimmed_client_id = query
        .client_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let disabled_response = || {
        Json(PhoneLoginStatusResponse {
            enabled: false,
            sms_otp_enabled: false,
            phone_password_enabled: false,
            bind_allowed: false,
        })
    };
    if trimmed_client_id.is_some_and(is_cimd_client_id) {
        return Ok(disabled_response());
    }

    let realm_enabled = is_phone_login_enabled(&state, &realm_id).await?;
    if !realm_enabled {
        return Ok(disabled_response());
    }

    let policy = match trimmed_client_id {
        None => ClientPhonePolicy::Inherit,
        Some(cid) => {
            match state
                .service
                .client_service()
                .get_client_app_by_client_id(&realm_id, cid)
                .await
            {
                Ok(client) if client.enabled => client.phone_policy,
                _ => return Ok(disabled_response()),
            }
        }
    };

    let sms_otp_enabled = policy.allows_sms_otp(realm_enabled);
    let phone_password_enabled = policy.allows_phone_password(realm_enabled);
    let bind_allowed = policy.allows_bind(realm_enabled);
    Ok(Json(PhoneLoginStatusResponse {
        enabled: sms_otp_enabled || phone_password_enabled,
        sms_otp_enabled,
        phone_password_enabled,
        bind_allowed,
    }))
}

/// Best-effort SMS login-failure audit event (masked identifier only).
async fn record_login_failure(
    state: &AppState,
    realm_id: &str,
    e164: &str,
    ip: &str,
    user_agent: Option<&str>,
    reason: &str,
) {
    if let Err(audit_err) = state
        .audit_event_repository
        .create(NewAuditEvent {
            realm_id: realm_id.to_string(),
            category: AuditCategory::Auth,
            action: AuditAction::AuthLoginFailed,
            actor_id: mask_phone(e164).unwrap_or_else(|| "****".to_string()),
            actor_type: None,
            actor_name: None,
            target_type: AuditTargetType::User,
            target_id: mask_phone(e164).unwrap_or_else(|| "****".to_string()),
            target_name: None,
            result: AuditResult::Failure,
            details: Some(serde_json::json!({
                "method": "sms_otp",
                "reason": reason
            })),
            ip_address: Some(ip.to_string()),
            user_agent: user_agent.map(|s| s.to_string()),
            trace_id: None,
        })
        .await
    {
        tracing::warn!(error = %audit_err, "Failed to record SMS OTP login-failed audit event");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_keys_share_the_realm_and_client_scoped_digest() {
        let code_key = login_otp_key("realm-1", "app-a", "+8613800138000");
        let attempts_key = login_attempts_key("realm-1", "app-a", "+8613800138000");
        assert!(code_key.starts_with("smsotp:login:realm-1:app-a:"));
        assert!(attempts_key.starts_with("smsotp:login:attempts:realm-1:app-a:"));
        let digest = phone_digest("+8613800138000");
        assert!(code_key.ends_with(&digest));
        assert_eq!(digest.len(), 64, "sha256 hex digest");
        assert_ne!(
            code_key,
            login_otp_key("realm-2", "app-a", "+8613800138000")
        );
        assert_ne!(
            code_key,
            login_otp_key("realm-1", "app-b", "+8613800138000")
        );
    }
}
