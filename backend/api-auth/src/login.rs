// serde_json::Value indexing is panic-free (missing/wrong-type reads yield Null, mapped to
// absence paths); clippy cannot see that contract, so it is silenced file-wide.
// Slice/array/str indexing must still use .get()/.first().
#![allow(clippy::indexing_slicing)]

use axum::{
    Json,
    extract::{Path, State},
    http::HeaderMap,
    response::IntoResponse,
};
use herald_api_base::application::http::valid::Valid;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use herald_api_base::application::http::auth::util::{
    ClientIp, PhoneLoginSettings, load_phone_login_settings, mask_phone, normalize_email,
    normalize_phone, rate_limit_hit, user_agent_from_headers, verify_turnstile_for_client_app,
};
use herald_api_base::application::http::server::api_entities::ApiError;
pub use herald_api_base::application::http::server::api_entities::ErrorResponse;
use herald_api_base::application::http::state::AppState;
use herald_core::domain::audit::{
    ActorType, AuditAction, AuditCategory, AuditEventRepository, AuditResult, AuditTargetType,
    NewAuditEvent,
};
use herald_core::domain::authentication::{AuthMethod, BrowserTokenService};
use herald_core::domain::client::is_cimd_client_id;
use herald_core::domain::security_constants::{
    DEFAULT_OAUTH_CODE_TTL_SECONDS, LOGIN_IDENTIFIER_RATE_LIMIT, LOGIN_IP_RATE_LIMIT,
};
use herald_core::domain::user::ports::{LoginIdentifierKind, UserService};
use herald_core::domain::user::value_objects::LoginRequest as DomainLoginRequest;
use herald_core::domain::user_totp::UserTotpRepository;
use herald_core::infrastructure::user_totp::PostgresUserTotpRepository;

use crate::browser_token::BrowserTokenResponse;
use crate::consent_gate::AuthConsentAgreement;
use crate::mailflow;

#[derive(Serialize, Deserialize, ToSchema, validator::Validate)]
#[serde(rename_all = "camelCase")]
pub struct LoginRequestPayload {
    #[validate(length(min = 1, max = 36))]
    pub client_id: String,
    // Feeds rate-limit keys and audit rows; caps mirror RegisterRequest (a longer identifier can never match).
    #[validate(length(min = 1, max = 36))]
    pub username: Option<String>, // Optional username login
    #[validate(length(min = 3, max = 254))]
    pub email: Option<String>, // Optional email login
    #[validate(length(min = 8, max = 100))]
    pub password: String,
    pub turnstile_token: Option<String>, // Optional: required only if Turnstile is enabled for the realm
    // OAuth fields (optional - for third-party app integration)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub oauth_client_id: Option<String>, // OAuth client_id (different from client_id above)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub redirect_uri: Option<String>, // OAuth redirect URI
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>, // OAuth state token (CSRF protection)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(required = false)]
    #[validate(length(max = 2))]
    pub agreements: Option<Vec<AuthConsentAgreement>>,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct LoginResponse {
    pub message: String,
    pub user_id: Uuid,
    pub realm_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requires_totp: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(required = false)]
    pub second_factors: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temp_token: Option<String>,
    pub expires_in_seconds: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(required = false)]
    pub redirect_to: Option<String>,
    // Consent gate: mirrors `requires_totp` as a 200 flag, no new status code. `Some(true)`
    // carries current agreement summaries in `agreements` and issues NO session; the front-end
    // re-submits login with `agreements`. Absent on every other branch.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(required = false)]
    pub consent_required: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(required = false)]
    pub agreements: Option<Vec<herald_core::domain::legal::LegalAgreementSummary>>,
    /// Present only on a consent gate; the family is limited to ProfileRead/DeleteAccount/Logout.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(required = false)]
    pub restricted_session: Option<BrowserTokenResponse>,
}

/// OAuth hand-off fields must arrive as a complete set; shared by every login entrance accepting them.
pub(crate) fn ensure_oauth_redirect_fields(
    oauth_client_id: Option<&str>,
    redirect_uri: Option<&str>,
    state: Option<&str>,
) -> Result<(), ApiError> {
    let provided = [oauth_client_id, redirect_uri, state]
        .into_iter()
        .flatten()
        .count();
    if provided != 0 && provided != 3 {
        return Err(ApiError::bad_request(
            "oauthClientId, redirectUri, and state must be provided together",
        ));
    }
    Ok(())
}

/// Authenticate user with email/username and password
///
/// Supports both email and username login. Returns a session token or requires TOTP verification
/// if two-factor authentication is enabled for the user.
#[utoipa::path(
  post,
  path = "/api/auth/{realmId}/login",
  tag = "auth",
  params(
    ("realmId" = String, Path, description = "Realm ID")
  ),
  request_body = LoginRequestPayload,
  responses(
    (status = 200, description = "Successful login.", body = BrowserTokenResponse),
    (status = 400, description = "Bad request", body = ErrorResponse),
    (status = 401, description = "Unauthorized", body = ErrorResponse),
    (status = 403, description = "Forbidden", body = ErrorResponse),
    (status = 429, description = "Too many requests", body = ErrorResponse),
    (status = 500, description = "Internal server error", body = ErrorResponse)
  )
)]
#[tracing::instrument(
    // Payload carries credentials/PII; only low-cardinality fields are recorded.
    skip(state, headers, payload, realm_id, ip),
    fields(db.system = "postgres", db.operation = "login")
)]
pub async fn login(
    Path(realm_id): Path<String>,
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Valid(Json(payload)): Valid<Json<LoginRequestPayload>>,
) -> Result<impl IntoResponse, ApiError> {
    let user_agent = user_agent_from_headers(&headers);

    if payload.email.is_none() && payload.username.is_none() {
        return Err(ApiError::bad_request(
            "Either username or email must be provided".to_string(),
        ));
    }

    ensure_oauth_redirect_fields(
        payload.oauth_client_id.as_deref(),
        payload.redirect_uri.as_deref(),
        payload.state.as_deref(),
    )?;

    let normalized_email = payload.email.as_ref().map(|e| normalize_email(e));
    let normalized_username = payload.username.clone();

    tracing::debug!(
        realm_id = %realm_id,
        client_id = %payload.client_id,
        "Login attempt"
    );

    // Client App resolved before Turnstile so Turnstile config is readable (D-PROTECT-01).
    let client_app =
        mailflow::require_enabled_client(&state, &realm_id, &payload.client_id).await?;

    // Gate Turnstile and IP rate limit BEFORE looking up `oauth_client_id` so unauthenticated
    // callers cannot enumerate `oauth_client_id` existence/status without passing bot/rate checks.
    verify_turnstile_for_client_app(&state, &client_app, payload.turnstile_token.as_deref(), &ip)
        .await?;

    rate_limit_hit(
        &state,
        format!("rl:login:ip:{ip}"),
        LOGIN_IP_RATE_LIMIT.0,
        LOGIN_IP_RATE_LIMIT.1,
    )
    .await?;

    // Non-destructive policy lookup for `oauth_client_id`: does not reject disabled clients
    // with 400 here so `ensure_mcp_client_still_enabled` retains its 403/500 contract later.
    let target_phone_policy = match payload.oauth_client_id.as_deref() {
        Some(oid) if oid != payload.client_id && !is_cimd_client_id(oid) => {
            use herald_core::domain::client::ports::ClientService;
            match state
                .service
                .client_service()
                .get_client_app_by_client_id(&realm_id, oid)
                .await
            {
                Ok(oauth_client) => oauth_client.phone_policy,
                Err(herald_core::domain::common::entities::app_errors::CoreError::NotFound) => {
                    client_app.phone_policy
                }
                Err(error) => {
                    tracing::error!(
                        %error,
                        realm_id = %realm_id,
                        client_id = %oid,
                        "OAuth client lookup failed during login phone_policy resolution"
                    );
                    return Err(ApiError::internal("Internal server error".to_string()));
                }
            }
        }
        _ => client_app.phone_policy,
    };

    // With the realm switch on, target Client App allowing phone+password, and no email,
    // the username is also tried as a phone (E.164); the raw username stays the fallback.
    // A settings READ failure degrades to "switch off".
    let phone_identifier = if normalized_email.is_none() && normalized_username.is_some() {
        let settings = match load_phone_login_settings(&state, &realm_id).await {
            Ok(settings) => settings,
            Err(e) => {
                tracing::warn!(
                    realm_id = %realm_id,
                    error = ?e,
                    "Phone login settings unavailable; username login proceeds without the phone-identifier branch"
                );
                PhoneLoginSettings::disabled_default()
            }
        };
        if target_phone_policy.allows_phone_password(settings.enabled) {
            normalized_username
                .as_deref()
                .and_then(|raw| normalize_phone(raw, &settings.default_country_code))
        } else {
            None
        }
    } else {
        None
    };

    // Rate limit every identifier (normalized): the lookup below ORs them, so limiting only the
    // first would let a throwaway email shield a victim-username brute force.
    for identifier in [&normalized_email, &phone_identifier, &normalized_username]
        .into_iter()
        .flatten()
    {
        rate_limit_hit(
            &state,
            format!("rl:login:identifier:{identifier}"),
            LOGIN_IDENTIFIER_RATE_LIMIT.0,
            LOGIN_IDENTIFIER_RATE_LIMIT.1,
        )
        .await?;
    }

    let login_request = DomainLoginRequest {
        realm_id: realm_id.clone(),
        email: normalized_email.clone(),
        username: normalized_username.clone(),
        phone: phone_identifier.clone(),
        password: payload.password,
    };

    let (user, matched_by) = match state
        .service
        .user_service()
        .login_with_identifier_kind(login_request)
        .await
    {
        Ok(found) => found,
        Err(e) => {
            tracing::debug!(
                realm_id = %realm_id,
                error = %e,
                "Login failed"
            );

            // Phone identifiers are PII: only the masked form goes into the audit trail.
            let actor_id = if let Some(e164) = phone_identifier.as_deref() {
                mask_phone(e164).unwrap_or_else(|| "****".to_string())
            } else {
                normalized_email
                    .as_deref()
                    .or(normalized_username.as_deref())
                    .unwrap_or("unknown")
                    .to_string()
            };
            if let Err(audit_err) = state
                .audit_event_repository
                .create(NewAuditEvent {
                    realm_id: realm_id.clone(),
                    category: AuditCategory::Auth,
                    action: AuditAction::AuthLoginFailed,
                    actor_id: actor_id.clone(),
                    actor_type: None,
                    actor_name: None,
                    target_type: AuditTargetType::User,
                    target_id: actor_id,
                    target_name: None,
                    result: AuditResult::Failure,
                    details: Some(serde_json::json!({
                        "method": "password",
                        "reason": "invalid_credentials",
                        "client_id": payload.client_id,
                    })),
                    ip_address: Some(ip.clone()),
                    user_agent: user_agent.clone(),
                    trace_id: None,
                })
                .await
            {
                tracing::warn!(error = %audit_err, "Failed to record audit event");
            }

            return Err(match e {
                herald_core::domain::common::entities::app_errors::CoreError::NotFound => {
                    ApiError::unauthorized("invalid credentials".to_string())
                }
                herald_core::domain::common::entities::app_errors::CoreError::Unauthorized => {
                    ApiError::unauthorized("invalid credentials".to_string())
                }
                herald_core::domain::common::entities::app_errors::CoreError::Forbidden(_) => {
                    ApiError::forbidden("email not verified or account not active".to_string())
                }
                _ => ApiError::internal("Authentication failed".to_string()),
            });
        }
    };

    let auth_method = if matched_by == LoginIdentifierKind::Phone {
        AuthMethod::PasswordPhone
    } else {
        AuthMethod::Password
    };

    tracing::info!(
        user_id = %user.id,
        realm_id = %realm_id,
        client_id = %payload.client_id,
        ip = %ip,
        "Password authentication successful"
    );

    let totp_repo = PostgresUserTotpRepository::new(state.db.clone());
    let totp_config = totp_repo.get_config_by_user_id(user.id).await?;
    let has_totp = totp_config
        .as_ref()
        .map(|config| config.enabled)
        .unwrap_or(false);

    // Best-effort probe whether passkey is one of several optional second factors. Config failures
    // are tolerated (password-only login never depends on global passkey RP config); caller-input
    // failures (crafted Origin) fail CLOSED via the realm-wide credential check.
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
        tracing::debug!(
            user_id = %user.id,
            second_factors = ?second_factors,
            "User has second factor enabled, requiring verification"
        );

        let temp_token = format!("totp_login_{}", Uuid::now_v7());
        let temp_key = format!("totp:temp:{}", temp_token);

        let mut temp_session_data = serde_json::json!({
            "user_id": user.id,
            "realm_id": realm_id,
            "client_id": payload.client_id,
            "client_app_id": client_app.id,
            "client_ip": ip,
            "flow": "custom_user_ui",
            "auth_method": auth_method.as_str(),
        });
        if let Some(ref oauth_client_id) = payload.oauth_client_id {
            temp_session_data["oauth_client_id"] = serde_json::json!(oauth_client_id);
        }
        if let Some(ref redirect_uri) = payload.redirect_uri {
            temp_session_data["redirect_uri"] = serde_json::json!(redirect_uri);
        }
        if let Some(ref oauth_state) = payload.state {
            temp_session_data["state"] = serde_json::json!(oauth_state);
        }

        state
            .cache
            .set_ex(&temp_key, temp_session_data.to_string().into_bytes(), 300) // 5 minutes
            .await
            .map_err(|_| ApiError::internal("Internal server error".to_string()))?;

        // No session yet; consent is checked after the second factor succeeds.
        return Ok(Json(LoginResponse {
            message: "ok".to_string(),
            user_id: user.id,
            realm_id: realm_id.clone(),
            requires_totp: Some(has_totp),
            second_factors: Some(
                second_factors
                    .iter()
                    .map(|factor| factor.to_string())
                    .collect(),
            ),
            temp_token: Some(temp_token),
            expires_in_seconds: 300,
            redirect_to: None,
            consent_required: None,
            agreements: None,
            restricted_session: None,
        })
        .into_response());
    }

    tracing::info!(
        user_id = %user.id,
        realm_id = %realm_id,
        client_id = %payload.client_id,
        ip = %ip,
        "Login successful (no TOTP)"
    );

    // Order: credentials → TOTP → consent → session; stale consent answers 200 consent_required
    // with current summaries and NO session (mirrors `requires_totp`).
    {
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
                auth_method,
            )
            .await?;
            return Ok(Json(LoginResponse {
                message: "consent required".to_string(),
                user_id: user.id,
                realm_id: realm_id.clone(),
                requires_totp: Some(false),
                second_factors: None,
                temp_token: None,
                expires_in_seconds: 0,
                redirect_to: None,
                consent_required: Some(true),
                agreements: Some(summaries),
                restricted_session: Some(restricted_session.into()),
            })
            .into_response());
        }
    }
    let is_oauth_flow = payload.oauth_client_id.is_some()
        && payload.redirect_uri.is_some()
        && payload.state.is_some();

    if is_oauth_flow {
        let oauth_client_id = payload.oauth_client_id.as_deref().ok_or_else(|| {
            ApiError::bad_request("oauth_client_id is required for OAuth flow".to_string())
        })?;
        let redirect_uri = payload.redirect_uri.as_deref().ok_or_else(|| {
            ApiError::bad_request("redirect_uri is required for OAuth flow".to_string())
        })?;
        let state_param = payload
            .state
            .as_deref()
            .ok_or_else(|| ApiError::bad_request("state is required for OAuth flow".to_string()))?;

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
                    auth_method,
                )
                .await?;
            // Credential verification succeeded; audit now rather than after the consent
            // decision — a denied or abandoned consent must not leave this successful
            // login invisible to the audit trail.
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
                        "method": "password",
                        "client_id": payload.client_id,
                        "oauth": true,
                    })),
                    ip_address: Some(ip.clone()),
                    user_agent: user_agent.clone(),
                    trace_id: None,
                })
                .await
            {
                tracing::warn!(error = %audit_err, "Failed to record audit event");
            }
            return Ok(crate::oauth_oidc::deferred_consent_token_response(
                tokens,
                &consent_url,
            ));
        }

        // Atomic GET+DEL: one-time use.
        let state_key = format!("oauth:state:{}", state_param);
        let state_json: Option<String> = state
            .cache
            .get_del(&state_key)
            .await
            .map_err(|e| {
                tracing::error!(error = %e, "GETDEL failed for OAuth state");
                ApiError::internal("Internal server error".to_string())
            })?
            .and_then(|bytes| String::from_utf8(bytes).ok());

        let state_json = state_json.ok_or_else(|| {
            ApiError::bad_request(
                "OAuth state not found or already used. Please restart the authorization flow."
                    .to_string(),
            )
        })?;

        let state_data: serde_json::Value = serde_json::from_str(&state_json).map_err(|e| {
            tracing::error!(error = %e, "Failed to parse OAuth state JSON");
            ApiError::internal("Internal server error".to_string())
        })?;

        let stored_client_id = state_data["client_id"].as_str().unwrap_or("");
        let stored_realm_id = state_data["realm_id"].as_str().unwrap_or("");
        let stored_redirect_uri = state_data["redirect_uri"].as_str().unwrap_or("");

        if stored_client_id != oauth_client_id {
            return Err(ApiError::bad_request(
                "OAuth state client_id mismatch".to_string(),
            ));
        }
        if stored_realm_id != realm_id {
            return Err(ApiError::bad_request(
                "OAuth state realm_id mismatch".to_string(),
            ));
        }
        if stored_redirect_uri != redirect_uri {
            return Err(ApiError::bad_request(
                "OAuth state redirect_uri mismatch".to_string(),
            ));
        }

        // Pending state can outlive a client disable; re-check before minting any code.
        crate::oauth_oidc::ensure_mcp_client_still_enabled(&state, &realm_id, oauth_client_id)
            .await?;

        let auth_code = format!("ac_{}", Uuid::now_v7());
        let code_challenge = state_data["code_challenge"]
            .as_str()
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
            Some(auth_method.as_str()),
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
                    "method": "password",
                    "client_id": payload.client_id,
                    "oauth": true,
                })),
                ip_address: Some(ip.clone()),
                user_agent: user_agent.clone(),
                trace_id: None,
            })
            .await
        {
            tracing::warn!(error = %audit_err, "Failed to record audit event");
        }

        tracing::debug!("OAuth authorization code generated");

        let redirect_to = crate::oauth_oidc::append_code_and_state(
            redirect_uri,
            &auth_code,
            state_param,
            crate::oauth_oidc::state_iss(&state_data),
        );

        return Ok(Json(LoginResponse {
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
            auth_method,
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
                "method": "password",
                "client_id": payload.client_id,
            })),
            ip_address: Some(ip.clone()),
            user_agent: user_agent.clone(),
            trace_id: None,
        })
        .await
    {
        tracing::warn!(error = %audit_err, "Failed to record audit event");
    }

    Ok(Json(BrowserTokenResponse::from(tokens)).into_response())
}

// Governance: if #[instrument] ever stops skipping `payload`/`headers`, credentials/PII would be
// exported off-process in span fields. The source-scan is anchored per function to the
// immediately-preceding #[tracing::instrument(...)] so it cannot match elsewhere.
#[cfg(test)]
mod instrument_skip_tests {
    const LOGIN_SRC: &str = include_str!("login.rs");
    const REGISTER_SRC: &str = include_str!("register.rs");

    fn instrument_body_preceding(src: &str, fn_name: &str) -> String {
        let needle = format!("fn {fn_name}");
        let fn_pos = src
            .find(&needle)
            .unwrap_or_else(|| panic!("fn {fn_name} not found in source"));
        let attr_start = src[..fn_pos]
            .rfind("#[tracing::instrument(")
            .unwrap_or_else(|| panic!("no #[tracing::instrument( preceding fn {fn_name}"));
        let body_start = attr_start + "#[tracing::instrument(".len();
        // Close = first line whose trimmed content is exactly `)]`; ignores inline `))]`
        // sequences (e.g. `#[validate(length(...))]` on struct fields).
        let tail = &src[body_start..];
        let mut consumed = 0usize;
        for line in tail.lines() {
            let prev = consumed;
            consumed += line.len() + 1; // +1 for the line separator
            if line.trim() == ")]" {
                return tail[..prev].to_string();
            }
        }
        panic!("unterminated #[tracing::instrument( for fn {fn_name}")
    }

    #[test]
    fn instrument_skip_auth_login_excludes_password_email_token() {
        let body = instrument_body_preceding(LOGIN_SRC, "login");
        for required in ["payload", "headers", "realm_id", "state", "ip"] {
            assert!(
                body.contains(required),
                "login must skip `{required}`; body was:\n{body}"
            );
        }
        for banned in ["password", "email", "token", "code", "secret"] {
            assert!(
                !body.contains(&format!("{banned} ="))
                    && !body.contains(&format!("fields({banned}")),
                "login span must not record a `{banned}` field; body was:\n{body}"
            );
        }
    }

    #[test]
    fn instrument_skip_auth_register_excludes_password_email() {
        let body = instrument_body_preceding(REGISTER_SRC, "register");
        for required in ["payload", "realm_id", "state", "ip"] {
            assert!(
                body.contains(required),
                "register must skip `{required}`; body was:\n{body}"
            );
        }
        for banned in ["password", "email", "token", "code", "secret"] {
            assert!(
                !body.contains(&format!("{banned} ="))
                    && !body.contains(&format!("fields({banned}")),
                "register span must not record a `{banned}` field; body was:\n{body}"
            );
        }
    }

    #[test]
    fn auth_sources_do_not_log_authorization_codes_or_plaintext_identifiers() {
        // Authorization codes are bearer credentials and identifiers are PII; logging must not export them.
        let auth_code_field = ["auth_code", " = %auth_code"].concat();
        let login_email_field = ["email", " = ?normalized_email"].concat();
        let login_username_field = ["username", " = ?normalized_username"].concat();
        let register_email_field = ["email", " = %email"].concat();
        assert!(!LOGIN_SRC.contains(&auth_code_field));
        assert!(!LOGIN_SRC.contains(&login_email_field));
        assert!(!LOGIN_SRC.contains(&login_username_field));
        assert!(!REGISTER_SRC.contains(&register_email_field));
    }
}
