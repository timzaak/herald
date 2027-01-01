// serde_json::Value indexing is panic-free (missing/wrong-type reads yield Null, mapped to
// absence paths); clippy cannot see that contract, so it is silenced file-wide.
// Slice/array/str indexing must still use .get()/.first().
#![allow(clippy::indexing_slicing)]

use axum::{
    Json,
    extract::{Path, State},
    http::HeaderMap,
    http::StatusCode,
    response::IntoResponse,
};
use herald_api_base::application::http::valid::Valid;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use utoipa::ToSchema;
use uuid::Uuid;

use herald_api_base::application::http::auth::util::{
    ClientIp, legal_consent_enabled_or_default, load_ldap_config, normalize_email, rate_limit_hit,
    user_agent_from_headers, verify_turnstile_for_client_app,
};
use herald_api_base::application::http::server::api_entities::ApiError;
pub use herald_api_base::application::http::server::api_entities::ErrorResponse;
use herald_api_base::application::http::state::AppState;
use herald_core::domain::audit::{
    ActorType, AuditAction, AuditCategory, AuditEventRepository, AuditResult, AuditTargetType,
    NewAuditEvent,
};
use herald_core::domain::authentication::{AuthMethod, BrowserTokenService};
use herald_core::domain::common::entities::app_errors::CoreError;
use herald_core::domain::ldap::LdapAuthError;
use herald_core::domain::legal::{AgreementType, ConsentSource, LegalAgreementSummary};
use herald_core::domain::oauth::entities::{
    CreateOAuthProviderConfig, OAuthProvider, ProviderType,
};
use herald_core::domain::oauth::ports::OAuthRepository;
use herald_core::domain::security_constants::{
    DEFAULT_OAUTH_CODE_TTL_SECONDS, LDAP_STATUS_IP_RATE_LIMIT, LOGIN_IDENTIFIER_RATE_LIMIT,
    LOGIN_IP_RATE_LIMIT,
};
use herald_core::domain::user::entities::User;
use herald_core::domain::user::ports::{UserRepository, UserService};
use herald_core::domain::user::value_objects::CreateUserRequest;
use herald_core::domain::user_totp::UserTotpRepository;
use herald_core::infrastructure::user_totp::PostgresUserTotpRepository;

use crate::browser_token::BrowserTokenResponse;
use crate::consent_gate::AuthConsentAgreement;
use crate::login::{LoginResponse, ensure_oauth_redirect_fields};
use crate::mailflow;

const LDAP_PLACEHOLDER_EMAIL_DOMAIN: &str = "ldap.placeholder";

pub(crate) fn is_ldap_placeholder_email(email: &str) -> bool {
    email
        .rsplit_once('@')
        .is_some_and(|(_, domain)| domain.eq_ignore_ascii_case(LDAP_PLACEHOLDER_EMAIL_DOMAIN))
}

#[derive(Debug, Deserialize, ToSchema, validator::Validate)]
#[serde(rename_all = "camelCase")]
pub struct LdapLoginRequest {
    #[validate(length(min = 1, max = 36))]
    pub client_id: String,
    // Directory namespace (uid/sAMAccountName/UPN); feeds rate-limit keys, so bounded.
    #[validate(length(min = 1, max = 254))]
    pub username: String,
    // Directory owns password policy; this bound only fences DoS.
    #[validate(length(min = 1, max = 512))]
    pub password: String,
    #[serde(default)]
    #[schema(required = false)]
    pub turnstile_token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(required = false)]
    pub oauth_client_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(required = false)]
    pub redirect_uri: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(required = false)]
    pub state: Option<String>,
    #[serde(default)]
    #[schema(required = false)]
    #[validate(length(max = 2))]
    pub agreements: Option<Vec<AuthConsentAgreement>>,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct LdapStatusResponse {
    pub enabled: bool,
}

/// DN → email → JIT matching outcome (DEC-008); the match level lands on the
/// login audit row so directory-email matches into local accounts stay reviewable.
enum LdapUserResolution {
    Resolved(Box<User>, LdapMatchLevel),
    /// JIT branch: consent before account creation (US-LD-002 scenario 5); no account row exists yet.
    ConsentRequired(Vec<LegalAgreementSummary>),
}

#[derive(Clone, Copy)]
enum LdapMatchLevel {
    /// Level 1: existing (realm, "ldap", DN) link row.
    DnLink,
    /// Level 2: directory mail matched a local account; DN link (re)bound to it.
    DirectoryEmail,
    /// Level 3: JIT-provisioned a new account.
    JitProvisioned,
}

impl LdapMatchLevel {
    fn as_str(self) -> &'static str {
        match self {
            Self::DnLink => "dn_link",
            Self::DirectoryEmail => "directory_email",
            Self::JitProvisioned => "jit_provisioned",
        }
    }
}

/// Enterprise (LDAP) directory login.
///
/// Authenticates the submitted username/password against the Realm's
/// configured directory (search-then-bind), matches or JIT-provisions the
/// Herald account, and then runs the full existing login pipeline
/// (2FA / consent / OAuth code / session issuance), auditing
/// `method="ldap"`.
#[utoipa::path(
  post,
  path = "/api/auth/{realmId}/login/ldap",
  tag = "auth",
  params(
    ("realmId" = String, Path, description = "Realm ID")
  ),
  request_body = LdapLoginRequest,
  responses(
    // 200 is the login-family dual shape: BrowserTokenResponse or login.rs's branch-flag form.
    (status = 200, description = "Login succeeded (token) or an in-flight branch flag.", body = BrowserTokenResponse),
    (status = 400, description = "Bad request / LDAP login not enabled for this realm", body = ErrorResponse),
    (status = 401, description = "Invalid credentials (generalized) / Turnstile failed", body = ErrorResponse),
    (status = 403, description = "Account is disabled", body = ErrorResponse),
    (status = 409, description = "JIT provisioning race (retry succeeds)", body = ErrorResponse),
    (status = 429, description = "Too many requests", body = ErrorResponse),
    (status = 500, description = "Internal server error", body = ErrorResponse),
    (status = 503, description = "Directory unavailable", body = ErrorResponse),
  )
)]
#[tracing::instrument(
    // Payload carries credentials/PII; only low-cardinality fields are recorded.
    skip(state, headers, payload, realm_id, ip),
    fields(db.system = "postgres", db.operation = "ldap_login")
)]
pub async fn ldap_login(
    Path(realm_id): Path<String>,
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Valid(Json(payload)): Valid<Json<LdapLoginRequest>>,
) -> Result<impl IntoResponse, ApiError> {
    ensure_oauth_redirect_fields(
        payload.oauth_client_id.as_deref(),
        payload.redirect_uri.as_deref(),
        payload.state.as_deref(),
    )?;

    let user_agent = user_agent_from_headers(&headers);

    // Checked first so a disabled realm never touches the directory (US-LD-001 scenario 5).
    let Some(ldap_config) = load_ldap_config(&state, &realm_id).await? else {
        return Err(ApiError::bad_request(
            "LDAP login is not enabled for this realm".to_string(),
        ));
    };

    let client_app =
        mailflow::require_enabled_client(&state, &realm_id, &payload.client_id).await?;
    verify_turnstile_for_client_app(&state, &client_app, payload.turnstile_token.as_deref(), &ip)
        .await?;

    // Same rate-limit budget as password login — deliberately not a weaker separate one.
    rate_limit_hit(
        &state,
        format!("rl:login:ip:{ip}"),
        LOGIN_IP_RATE_LIMIT.0,
        LOGIN_IP_RATE_LIMIT.1,
    )
    .await?;
    rate_limit_hit(
        &state,
        format!("rl:login:identifier:{}", payload.username),
        LOGIN_IDENTIFIER_RATE_LIMIT.0,
        LOGIN_IDENTIFIER_RATE_LIMIT.1,
    )
    .await?;

    let ldap_user = match state
        .ldap_authenticator
        .authenticate(&ldap_config, &payload.username, &payload.password)
        .await
    {
        Ok(user) => user,
        Err(LdapAuthError::InvalidCredentials) => {
            record_ldap_login_failure(
                &state,
                &realm_id,
                &payload.username,
                &ip,
                user_agent.as_deref(),
                &payload.client_id,
                "invalid_credentials",
            )
            .await;
            return Err(ApiError::unauthorized("invalid credentials".to_string()));
        }
        Err(LdapAuthError::Unavailable(detail)) => {
            // Adapter detail stays server-side; the response is generic 503.
            tracing::warn!(
                realm_id = %realm_id,
                detail = %detail,
                "LDAP directory unavailable during login"
            );
            record_ldap_login_failure(
                &state,
                &realm_id,
                &payload.username,
                &ip,
                user_agent.as_deref(),
                &payload.client_id,
                "directory_unavailable",
            )
            .await;
            return Err(ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "Login temporarily unavailable, please try again later",
            ));
        }
    };

    // DN → email → JIT matching chain (DEC-008, realm-scoped); returns the loaded DN link row
    // so the link step need not repeat that query.
    let (resolution, known_link) =
        find_or_provision_ldap_user(&state, &realm_id, &ldap_user, payload.agreements.as_deref())
            .await?;

    let (user, match_level) = match resolution {
        LdapUserResolution::ConsentRequired(summaries) => {
            // No account created; front-end re-submits with `agreements` after directory re-auth.
            return Ok(Json(LoginResponse {
                message: "consent required".to_string(),
                user_id: Uuid::nil(),
                realm_id: realm_id.clone(),
                requires_totp: Some(false),
                second_factors: None,
                temp_token: None,
                expires_in_seconds: 0,
                redirect_to: None,
                consent_required: Some(true),
                agreements: Some(summaries),
                restricted_session: None,
            })
            .into_response());
        }
        LdapUserResolution::Resolved(user, match_level) => (*user, match_level),
    };

    // Account state takes precedence over valid directory credentials (PRD §4.1).
    if !user.is_active() {
        record_ldap_login_failure(
            &state,
            &realm_id,
            &payload.username,
            &ip,
            user_agent.as_deref(),
            &payload.client_id,
            "disabled_account",
        )
        .await;
        return Err(ApiError::forbidden("Account is disabled".to_string()));
    }

    // Second-factor probe (a JIT account has no factors yet, so naturally empty on first login).
    // Do NOT persist the DN→user link before 2FA succeeds: a directory login that fails a
    // victim's second factor must not still attach a durable DN link to the local account.
    let totp_repo = PostgresUserTotpRepository::new(state.db.clone());
    let totp_config = totp_repo.get_config_by_user_id(user.id).await?;
    let has_totp = totp_config
        .as_ref()
        .map(|config| config.enabled)
        .unwrap_or(false);

    // Config failures tolerated (LDAP login never depends on global passkey RP config);
    // caller-input failures (crafted Origin) fail CLOSED via the realm-wide credential check.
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
            "realm_id": realm_id,
            "client_id": payload.client_id,
            "client_app_id": client_app.id,
            "client_ip": ip,
            "flow": "custom_user_ui",
            "auth_method": AuthMethod::Ldap.as_str(),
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
        if known_link.as_ref().and_then(|l| l.user_id) != Some(user.id) {
            temp_session_data["pending_ldap_link"] = serde_json::json!(PendingLdapLink {
                dn: ldap_user.dn.clone(),
                email: ldap_user.email.clone(),
            });
        }

        state
            .cache
            .set_ex(&temp_key, temp_session_data.to_string().into_bytes(), 300)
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
                    "method": "ldap",
                    "resolution": match_level.as_str(),
                    "client_id": payload.client_id,
                    "totp_required": has_totp,
                    "passkey_required": has_passkey,
                })),
                ip_address: Some(ip.clone()),
                user_agent: user_agent.clone(),
                trace_id: None,
            })
            .await
        {
            tracing::warn!(error = %audit_err, "Failed to record audit event");
        }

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

    // Link only after account-state enforcement and no pending 2FA
    // (verify_totp / verify_passkey persists `pending_ldap_link` post-2FA).
    ensure_ldap_provider_linked(
        &state,
        &realm_id,
        &ldap_user.dn,
        ldap_user.email.as_deref(),
        user.id,
        known_link,
    )
    .await?;

    // Consent gate (pipeline order: credentials → 2FA → consent → session).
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
            AuthMethod::Ldap,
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

    // Downstream OAuth authorization-code branch.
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
                    AuthMethod::Ldap,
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
                        "method": "ldap",
                        "resolution": match_level.as_str(),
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
            Some(AuthMethod::Ldap.as_str()),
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
                    "method": "ldap",
                    "resolution": match_level.as_str(),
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
            AuthMethod::Ldap,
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
                "method": "ldap",
                "resolution": match_level.as_str(),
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

/// Public LDAP enablement flag for a Realm (login-page entry visibility).
/// Fail-closed: absent/malformed/disabled/insecure-channel config → false.
#[utoipa::path(
    get,
    path = "/api/auth/{realmId}/ldap/status",
    tag = "auth",
    params(
      ("realmId" = String, Path, description = "Realm ID")
    ),
    responses(
      (status = 200, description = "LDAP status", body = LdapStatusResponse),
      (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
pub async fn ldap_status(
    Path(realm_id): Path<String>,
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
) -> Result<Json<LdapStatusResponse>, ApiError> {
    rate_limit_hit(
        &state,
        format!("rl:ldap-status:ip:{ip}"),
        LDAP_STATUS_IP_RATE_LIMIT.0,
        LDAP_STATUS_IP_RATE_LIMIT.1,
    )
    .await?;

    let enabled =
        herald_api_base::application::http::auth::util::is_ldap_enabled(&state, &realm_id).await?;
    Ok(Json(LdapStatusResponse { enabled }))
}

/// DN → email → JIT provisioning, realm-scoped; returns the loaded DN link row
/// to spare the caller's link step a repeat query.
async fn find_or_provision_ldap_user(
    state: &AppState,
    realm_id: &str,
    ldap_user: &herald_core::domain::ldap::LdapAuthenticatedUser,
    agreements: Option<&[AuthConsentAgreement]>,
) -> Result<(LdapUserResolution, Option<OAuthProvider>), ApiError> {
    let provider_repo = state.service.oauth_provider_repository();

    // Level 1: existing DN link; repeat logins resolve here without duplicate accounts (US-LD-002).
    let mut known_link: Option<OAuthProvider> = None;
    match provider_repo
        .find_by_provider_and_open_id(realm_id, ProviderType::Ldap.as_str(), &ldap_user.dn)
        .await
    {
        Ok(link) => {
            if let Some(user_id) = link.user_id {
                let user = state
                    .user_repository
                    .get_user_by_id(user_id)
                    .await
                    .map_err(|e| {
                        tracing::error!(
                            user_id = %user_id,
                            error = %e,
                            "LDAP login: linked account row missing"
                        );
                        ApiError::internal("Internal server error".to_string())
                    })?;
                // Tenant isolation must not depend on the link row's integrity (same defense as
                // the OAuth callback's realm guard): a corrupt cross-realm link must never mint a session.
                if user.realm_id != realm_id {
                    tracing::error!(
                        realm_id = %realm_id,
                        user_id = %user_id,
                        user_realm_id = %user.realm_id,
                        "LDAP login: DN link references a user of another realm — rejecting"
                    );
                    return Err(ApiError::internal("Internal server error".to_string()));
                }
                return Ok((
                    (LdapUserResolution::Resolved(Box::new(user), LdapMatchLevel::DnLink)),
                    Some(link),
                ));
            }
            // Dangling link (no user_id): fall through to email/provision;
            // `ensure_ldap_provider_linked` re-binds it afterwards.
            known_link = Some(link);
        }
        Err(CoreError::NotFound) => {}
        Err(e) => {
            tracing::error!(
                realm_id = %realm_id,
                error = %e,
                "LDAP login: provider link lookup failed"
            );
            return Err(ApiError::internal("Internal server error".to_string()));
        }
    }

    let resolution = resolve_by_email_or_provision(state, realm_id, ldap_user, agreements).await?;
    Ok((resolution, known_link))
}

/// Levels 2–3: trusted directory email → JIT; reached when no DN link exists or it is dangling.
async fn resolve_by_email_or_provision(
    state: &AppState,
    realm_id: &str,
    ldap_user: &herald_core::domain::ldap::LdapAuthenticatedUser,
    agreements: Option<&[AuthConsentAgreement]>,
) -> Result<LdapUserResolution, ApiError> {
    // Level 2: directory mail is trusted (DEC-008); no `verified` check, unlike OAuth.
    if let Some(raw_email) = ldap_user.email.as_deref() {
        let email = normalize_email(raw_email);
        match state
            .user_repository
            .get_user_by_email(realm_id, &email)
            .await
        {
            Ok(user) => {
                // Existing-account-side proof: refuse Level-2 directory-email match into an
                // account whose email was never proved (self-service registration pre-squat).
                let existing_verified = state
                    .user_repository
                    .is_email_verified(user.id)
                    .await
                    .map_err(|e| {
                        tracing::error!(
                            realm_id = %realm_id,
                            error = %e,
                            "LDAP login: failed to check existing account email verification status"
                        );
                        ApiError::internal("Internal server error".to_string())
                    })?;
                if !existing_verified {
                    tracing::warn!(
                        realm_id = %realm_id,
                        "Blocked LDAP directory-email match: existing account email is not verified"
                    );
                    return Err(ApiError::forbidden(
                        "Existing account email is not verified; cannot automatically link directory account"
                            .to_string(),
                    ));
                }
                return Ok(LdapUserResolution::Resolved(
                    Box::new(user),
                    LdapMatchLevel::DirectoryEmail,
                ));
            }
            Err(CoreError::NotFound) => {}
            Err(e) => {
                tracing::error!(
                    realm_id = %realm_id,
                    error = %e,
                    "LDAP login: user email lookup failed"
                );
                return Err(ApiError::internal("Internal server error".to_string()));
            }
        }
    }

    // Level 3: consent BEFORE any account row exists (US-LD-002 scenario 5). Realms with no
    // effective agreements have nothing to consent to (PRD §5.1 FR-4): demanding agreements
    // there would deadlock JIT login. Switch disabled → JIT proceeds without expression.
    if agreements.is_none_or(|a| a.is_empty())
        && legal_consent_enabled_or_default(state, realm_id).await
    {
        let summaries = current_effective_summaries(state, realm_id).await;
        if !summaries.is_empty() {
            return Ok(LdapUserResolution::ConsentRequired(summaries));
        }
    }

    // No registration-policy gate: enabling the directory IS the admin's authorization (DEC-007).
    let email = match ldap_user.email.as_deref() {
        Some(raw_email) => normalize_email(raw_email),
        // No directory mail: DN-hash placeholder, not verified (DEC-002, Apple-placeholder pattern).
        None => format!(
            "{}@{LDAP_PLACEHOLDER_EMAIL_DOMAIN}",
            ldap_dn_digest(&ldap_user.dn)
        ),
    };

    let created = match state
        .service
        .user_service()
        .create_user_without_password(CreateUserRequest {
            realm_id: realm_id.to_string(),
            email: email.clone(),
            password: None,
            provider_ids: None,
        })
        .await
    {
        Ok(created) => created,
        // Concurrent first logins race on account(realm,email); the unique index makes the
        // loser Conflict — retryable, the next attempt hits the email/DN match.
        Err(CoreError::Conflict(msg)) => {
            return Err(ApiError::conflict(msg));
        }
        Err(e) => {
            tracing::error!(
                realm_id = %realm_id,
                error = %e,
                "LDAP JIT: create_user_without_password failed"
            );
            return Err(ApiError::internal("Internal server error".to_string()));
        }
    };

    // Token families require an active user.
    if let Err(e) = state.service.user_service().activate_user(created.id).await {
        tracing::error!(
            user_id = %created.id,
            error = %e,
            "LDAP JIT: activate_user failed"
        );
        return Err(ApiError::internal("Internal server error".to_string()));
    }

    // Seed nickname from the directory display name (support-ldap PRD §2.1); best-effort —
    // a profile write failure must not fail the first login.
    if let Some(display_name) = ldap_user.display_name.as_deref() {
        // Guaranteed-fresh account has no profile row yet, so create directly — no update-then-create fallback.
        let result = state
            .user_repository
            .create_profile(herald_core::domain::user::entities::Profile {
                id: created.id,
                realm_id: realm_id.to_string(),
                nickname: Some(display_name.to_string()),
                created_at: chrono::Utc::now(),
                updated_at: chrono::Utc::now(),
            })
            .await
            .map(|_| ());
        if let Err(e) = result {
            tracing::warn!(
                user_id = %created.id,
                error = %e,
                "LDAP JIT: failed to seed nickname from directory display name"
            );
        }
    }

    record_register_consent(state, created.id, realm_id, &email, agreements).await;

    // Registration credits like any self-service signup (idempotent); a grant failure must not fail the login.
    if let Err(e) = state
        .registration_service
        .handle_user_registration(created.id, realm_id)
        .await
    {
        tracing::error!(
            realm_id = %realm_id,
            user_id = %created.id,
            error = %e,
            "LDAP JIT: failed to grant registration points"
        );
    }

    let user = state
        .user_repository
        .get_user_by_id(created.id)
        .await
        .map_err(|e| {
            tracing::error!(
                user_id = %created.id,
                error = %e,
                "LDAP JIT: failed to reload created user"
            );
            ApiError::internal("Internal server error".to_string())
        })?;
    Ok(LdapUserResolution::Resolved(
        Box::new(user),
        LdapMatchLevel::JitProvisioned,
    ))
}

/// Directory identity carried in a 2FA temp session so the durable DN→user
/// link is only persisted after the second factor succeeds.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct PendingLdapLink {
    pub dn: String,
    pub email: Option<String>,
}

/// Idempotently bind the DN identity to the account (create or re-point a dangling link).
/// `known_link` is the level-1 lookup's row; `None` re-fetches (a concurrent login may have created it).
pub(crate) async fn ensure_ldap_provider_linked(
    state: &AppState,
    realm_id: &str,
    dn: &str,
    email: Option<&str>,
    user_id: Uuid,
    known_link: Option<OAuthProvider>,
) -> Result<(), ApiError> {
    let provider_repo = state.service.oauth_provider_repository();

    let existing = match known_link {
        Some(link) => Some(link),
        None => match provider_repo
            .find_by_provider_and_open_id(realm_id, ProviderType::Ldap.as_str(), dn)
            .await
        {
            Ok(link) => Some(link),
            Err(CoreError::NotFound) => None,
            Err(e) => {
                tracing::error!(realm_id = %realm_id, error = %e, "LDAP provider lookup failed");
                return Err(ApiError::internal("Internal server error".to_string()));
            }
        },
    };

    let Some(existing) = existing else {
        let provider = OAuthProvider::new(CreateOAuthProviderConfig {
            realm_id: realm_id.to_string(),
            provider_type: ProviderType::Ldap,
            open_id: dn.to_string(),
            union_id: None,
            email: email.map(str::to_string),
            user_id: Some(user_id),
        });
        return provider_repo
            .create_provider(provider)
            .await
            .map(|_| ())
            .map_err(|e| {
                tracing::error!(user_id = %user_id, error = %e, "LDAP create_provider failed");
                match e {
                    CoreError::Conflict(msg) => ApiError::conflict(msg),
                    _ => ApiError::internal("Internal server error".to_string()),
                }
            });
    };

    if existing.user_id == Some(user_id) {
        Ok(())
    } else {
        provider_repo
            .link_provider_to_user(user_id, existing.id)
            .await
            .map_err(|e| {
                tracing::error!(user_id = %user_id, error = %e, "LDAP link_provider_to_user failed");
                ApiError::internal("Internal server error".to_string())
            })
    }
}

/// Persist the pending DN→user link only after the second factor succeeded.
/// Shared by the TOTP and passkey verify endpoints via their temp session.
pub(crate) async fn persist_pending_ldap_link(
    state: &AppState,
    realm_id: &str,
    pending: &PendingLdapLink,
    user_id: Uuid,
) -> Result<(), ApiError> {
    ensure_ldap_provider_linked(
        state,
        realm_id,
        &pending.dn,
        pending.email.as_deref(),
        user_id,
        None,
    )
    .await
}

fn ldap_dn_digest(dn: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(dn.as_bytes());
    hex::encode(hasher.finalize())
}

/// Current effective ToS + Privacy summaries for the consent branch; missing versions skipped.
async fn current_effective_summaries(
    state: &AppState,
    realm_id: &str,
) -> Vec<LegalAgreementSummary> {
    let mut summaries = Vec::new();
    for agreement_type in [AgreementType::TermsOfService, AgreementType::PrivacyPolicy] {
        match state
            .legal_service
            .current_effective(realm_id, agreement_type.clone())
            .await
        {
            Ok(Some(version)) => {
                summaries.push(LegalAgreementSummary {
                    agreement_type: agreement_type.as_str().to_string(),
                    version_id: version.id,
                    version_no: version.version_no,
                    effective_at: version.published_at,
                    title: None,
                    summary: None,
                    mode: version.mode,
                    external_url: version.external_url,
                });
            }
            Ok(None) => tracing::warn!(
                realm_id = %realm_id,
                agreement_type = %agreement_type.as_ref(),
                "No effective agreement version deployed; skipping from LDAP consent list"
            ),
            Err(e) => tracing::warn!(
                realm_id = %realm_id,
                agreement_type = %agreement_type.as_ref(),
                error = %e,
                "current_effective lookup failed during LDAP consent gate"
            ),
        }
    }
    summaries
}

/// Best-effort register-as-consent; failures log and never block the login.
async fn record_register_consent(
    state: &AppState,
    user_id: Uuid,
    realm_id: &str,
    email: &str,
    agreements: Option<&[AuthConsentAgreement]>,
) {
    // Disabled window records nothing; the login gate covers these users once re-enabled.
    if !legal_consent_enabled_or_default(state, realm_id).await {
        return;
    }

    let mut items: Vec<(AgreementType, Uuid)> = Vec::new();
    if let Some(agreements) = agreements
        && !agreements.is_empty()
    {
        if agreements.len() > 2 {
            tracing::warn!(
                user_id = %user_id,
                realm_id = %realm_id,
                count = agreements.len(),
                "Skipping oversized LDAP register-consent payload"
            );
            return;
        }
        for item in agreements {
            let Ok(agreement_type) = AgreementType::try_from(item.agreement_type.as_str()) else {
                tracing::warn!(
                    user_id = %user_id,
                    realm_id = %realm_id,
                    agreement_type = %item.agreement_type,
                    "Invalid agreement type in LDAP register-consent payload"
                );
                continue;
            };
            items.push((agreement_type, item.version_id));
        }
    } else {
        for agreement_type in [AgreementType::TermsOfService, AgreementType::PrivacyPolicy] {
            match state
                .legal_service
                .current_effective(realm_id, agreement_type.clone())
                .await
            {
                Ok(Some(version)) => items.push((agreement_type, version.id)),
                Ok(None) => tracing::warn!(
                    realm_id = %realm_id,
                    agreement_type = %agreement_type.as_ref(),
                    user_id = %user_id,
                    "No effective agreement version; skipping LDAP register-consent"
                ),
                Err(e) => tracing::warn!(
                    realm_id = %realm_id,
                    agreement_type = %agreement_type.as_ref(),
                    user_id = %user_id,
                    error = %e,
                    "current_effective failed during LDAP register-consent"
                ),
            }
        }
    }

    if items.is_empty() {
        return;
    }

    let actor_meta = herald_core::domain::audit::AuditContext {
        actor_id: user_id.to_string(),
        actor_type: Some(ActorType::User),
        actor_name: Some(email.to_string()),
        ip_address: None,
        user_agent: None,
        trace_id: None,
    };
    if let Err(e) = state
        .legal_service
        .record_consent(
            user_id,
            realm_id,
            items,
            ConsentSource::Register,
            actor_meta,
        )
        .await
    {
        tracing::warn!(
            realm_id = %realm_id,
            user_id = %user_id,
            error = %e,
            "record_consent(Register) failed during LDAP JIT; login proceeds"
        );
    }
}

/// Best-effort login-failure audit; `reason` distinguishes failure classes for
/// administrators while the API response stays generalized (anti-enumeration).
async fn record_ldap_login_failure(
    state: &AppState,
    realm_id: &str,
    username: &str,
    ip: &str,
    user_agent: Option<&str>,
    client_id: &str,
    reason: &str,
) {
    if let Err(audit_err) = state
        .audit_event_repository
        .create(NewAuditEvent {
            realm_id: realm_id.to_string(),
            category: AuditCategory::Auth,
            action: AuditAction::AuthLoginFailed,
            actor_id: username.to_string(),
            actor_type: None,
            actor_name: None,
            target_type: AuditTargetType::User,
            target_id: username.to_string(),
            target_name: None,
            result: AuditResult::Failure,
            details: Some(serde_json::json!({
                "method": "ldap",
                "reason": reason,
                "client_id": client_id,
            })),
            ip_address: Some(ip.to_string()),
            user_agent: user_agent.map(|s| s.to_string()),
            trace_id: None,
        })
        .await
    {
        tracing::warn!(error = %audit_err, "Failed to record LDAP login-failed audit event");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholder_email_is_dn_hash_based() {
        // Two mail-less directory users must never collide on one placeholder account; the DN
        // is unique per identity and hashed because raw DNs can contain invalid email characters.
        let a = ldap_dn_digest("uid=alice,dc=example,dc=com");
        let b = ldap_dn_digest("uid=bob,dc=example,dc=com");
        assert_ne!(a, b);
        assert_eq!(a.len(), 64, "sha256 hex digest");
        let placeholder = format!("{a}@{LDAP_PLACEHOLDER_EMAIL_DOMAIN}");
        assert!(placeholder.starts_with(&a));
        assert!(placeholder.ends_with(LDAP_PLACEHOLDER_EMAIL_DOMAIN));
    }
}
