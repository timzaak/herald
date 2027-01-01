use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::post,
};
use herald_api_base::application::http::server::api_entities::{ApiError, ApiResult};
use herald_api_base::application::http::state::AppState;
use herald_core::domain::enterprise_identity::{EnterpriseProtocol, error_codes};
use herald_core::domain::ldap::{LdapAuthError, LdapDirectorySettings, LdapLoginConfig};

use herald_core::infrastructure::secret_sealing::unseal_secret;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::enterprise_pending::{
    EnterpriseResolveOutcome, emit_login_audit, issue_enterprise_browser_token,
    resolve_enterprise_identity,
};

pub fn router() -> Router<AppState> {
    Router::new().route("/{realmId}/{orgId}/login", post(org_ldap_login))
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct OrgLdapLoginRequest {
    pub client_id: String,
    pub username: String,
    pub password: String,
    pub turnstile_token: Option<String>,
    #[serde(default)]
    pub oauth_client_id: Option<String>,
    #[serde(default)]
    pub redirect_uri: Option<String>,
    #[serde(default)]
    pub state: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct OrgLdapLoginResponse {
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub access_token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub challenge_token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub redirect_url: Option<String>,
}

#[utoipa::path(
    post,
    path = "/api/auth/org-ldap/{realmId}/{orgId}/login",
    tag = "enterprise-identity",
    params(
        ("realmId" = String, Path, description = "Realm ID"),
        ("orgId" = Uuid, Path, description = "Organization ID")
    ),
    request_body = OrgLdapLoginRequest,
    responses(
        (status = 200, description = "Org LDAP login succeeded or requires verification challenge", body = OrgLdapLoginResponse),
        (status = 401, description = "Invalid credentials"),
        (status = 403, description = "Denied or not provisioned"),
        (status = 503, description = "Organization LDAP directory unavailable (no fallback)")
    )
)]
pub async fn org_ldap_login(
    State(state): State<AppState>,
    Path((realm_id, org_id)): Path<(String, Uuid)>,
    crate::util::ClientIp(ip): crate::util::ClientIp,
    Json(req): Json<OrgLdapLoginRequest>,
) -> Result<ApiResult<OrgLdapLoginResponse>, ApiError> {
    if !state.enterprise_identity_enabled {
        return Err(ApiError::not_found(
            error_codes::ENTERPRISE_IDENTITY_DISABLED,
        ));
    }

    use herald_core::domain::security_constants::{
        LOGIN_IDENTIFIER_RATE_LIMIT, LOGIN_IP_RATE_LIMIT,
    };
    let app =
        crate::mailflow::require_enabled_client(&state, &realm_id, req.client_id.trim()).await?;
    crate::util::verify_turnstile_for_client_app(&state, &app, req.turnstile_token.as_deref(), &ip)
        .await?;
    crate::util::rate_limit_hit(
        &state,
        format!("rl:login:ip:{ip}"),
        LOGIN_IP_RATE_LIMIT.0,
        LOGIN_IP_RATE_LIMIT.1,
    )
    .await?;
    crate::util::rate_limit_hit(
        &state,
        format!("rl:login:identifier:{}", req.username.trim()),
        LOGIN_IDENTIFIER_RATE_LIMIT.0,
        LOGIN_IDENTIFIER_RATE_LIMIT.1,
    )
    .await?;
    let Some((client_app_id, _ext_id, org_display_name, _cid)) = state
        .enterprise_identity_repo
        .find_org_for_login(&realm_id, org_id, Some(req.client_id.trim()))
        .await
        .map_err(|_| ApiError::internal("Internal server error"))?
    else {
        return Err(ApiError::not_found(error_codes::NO_LOGIN_METHOD_AVAILABLE));
    };

    let client_id = req.client_id.trim();
    if req
        .oauth_client_id
        .as_deref()
        .is_some_and(|id| id != client_id)
    {
        return Err(ApiError::bad_request("Organization client mismatch"));
    }
    crate::login::ensure_oauth_redirect_fields(
        req.oauth_client_id.as_deref(),
        req.redirect_uri.as_deref(),
        req.state.as_deref(),
    )?;
    if let (Some(uri), Some(nonce)) = (&req.redirect_uri, &req.state) {
        crate::oauth_oidc::load_and_match_state(
            &state.cache,
            client_id,
            uri,
            nonce,
            &realm_id,
            false,
        )
        .await?;
    }
    let Some(conn) = state
        .enterprise_identity_repo
        .get_connection(&realm_id, org_id, EnterpriseProtocol::Ldap)
        .await
        .map_err(|_| ApiError::internal("Internal server error"))?
    else {
        return Err(ApiError::not_found(error_codes::NO_LOGIN_METHOD_AVAILABLE));
    };

    if !conn.enabled {
        return Err(ApiError::not_found(error_codes::NO_LOGIN_METHOD_AVAILABLE));
    }

    let settings: LdapDirectorySettings = serde_json::from_value(conn.config_json)
        .map_err(|e| ApiError::internal(format!("invalid stored org LDAP config: {e}")))?;

    let bind_password = match conn.secret_ciphertext {
        Some(bytes) => {
            let sealed = String::from_utf8(bytes)
                .map_err(|_| ApiError::internal("corrupted org LDAP secret encoding"))?;
            Some(unseal_secret(&sealed).map_err(|e| {
                ApiError::internal(format!("failed to unseal org LDAP secret: {e}"))
            })?)
        }
        None => None,
    };

    let username = req.username.trim();
    if username.is_empty() || req.password.is_empty() {
        return Err(ApiError::unauthorized("invalid_credentials"));
    }

    let login_cfg = LdapLoginConfig {
        settings,
        bind_password,
    };

    let entry = match state
        .ldap_authenticator
        .authenticate(&login_cfg, username, &req.password)
        .await
    {
        Ok(e) => e,
        Err(LdapAuthError::InvalidCredentials) => {
            emit_login_audit(
                &state,
                &realm_id,
                org_id,
                EnterpriseProtocol::Ldap,
                None,
                false,
                Some("invalid_credentials"),
            )
            .await;
            return Err(ApiError::unauthorized("invalid_credentials"));
        }
        Err(err) => {
            // Never fall back to Realm LDAP or another organization's directory.
            tracing::warn!(%org_id, error = ?err, "org LDAP directory unavailable");
            emit_login_audit(
                &state,
                &realm_id,
                org_id,
                EnterpriseProtocol::Ldap,
                None,
                false,
                Some(error_codes::ORG_LDAP_UNAVAILABLE),
            )
            .await;
            return Err(ApiError::with_error_code(
                StatusCode::SERVICE_UNAVAILABLE,
                error_codes::ORG_LDAP_UNAVAILABLE,
                "Organization LDAP directory unavailable",
            ));
        }
    };

    let external_subject = entry.dn.clone();
    match resolve_enterprise_identity(
        &state,
        &realm_id,
        client_app_id,
        org_id,
        org_display_name,
        EnterpriseProtocol::Ldap,
        &external_subject,
        entry.email.clone(),
        entry.display_name.clone(),
        client_id.to_string(),
        req.redirect_uri.clone(),
        req.state.clone(),
    )
    .await?
    {
        EnterpriseResolveOutcome::Authenticated { user_id } => {
            if let (Some(uri), Some(nonce)) = (&req.redirect_uri, &req.state) {
                if let Some(consent_url) = crate::oauth_oidc::oauth_consent_redirect_if_needed(
                    &state,
                    &realm_id,
                    user_id,
                    &req.client_id,
                    client_id,
                    uri,
                    nonce,
                )
                .await?
                {
                    let tokens = issue_enterprise_browser_token(
                        &state,
                        &realm_id,
                        user_id,
                        req.oauth_client_id
                            .as_deref()
                            .or(Some(req.client_id.as_str())),
                        EnterpriseProtocol::Ldap,
                        false,
                    )
                    .await?;
                    return Ok(ApiResult::ok(OrgLdapLoginResponse {
                        status: "authenticated".into(),
                        access_token: Some(tokens.access_token),
                        refresh_token: Some(tokens.refresh_token),
                        challenge_token: None,
                        redirect_url: Some(consent_url),
                    }));
                }
                let url = crate::enterprise_pending::oauth_redirect(
                    &state,
                    &realm_id,
                    client_id,
                    uri,
                    nonce,
                    user_id,
                    EnterpriseProtocol::Ldap,
                    false,
                )
                .await?;
                return Ok(ApiResult::ok(OrgLdapLoginResponse {
                    status: "authenticated".into(),
                    access_token: None,
                    refresh_token: None,
                    challenge_token: None,
                    redirect_url: Some(url),
                }));
            }
            let tokens = issue_enterprise_browser_token(
                &state,
                &realm_id,
                user_id,
                req.oauth_client_id
                    .as_deref()
                    .or(Some(req.client_id.as_str())),
                EnterpriseProtocol::Ldap,
                false,
            )
            .await?;
            Ok(ApiResult::ok(OrgLdapLoginResponse {
                status: "authenticated".to_string(),
                access_token: Some(tokens.access_token),
                refresh_token: Some(tokens.refresh_token),
                challenge_token: None,
                redirect_url: req.redirect_uri,
            }))
        }
        EnterpriseResolveOutcome::PendingChallenge { token, status } => {
            Ok(ApiResult::ok(OrgLdapLoginResponse {
                status,
                access_token: None,
                refresh_token: None,
                challenge_token: Some(token),
                redirect_url: None,
            }))
        }
        EnterpriseResolveOutcome::Denied { code } => Err(ApiError::forbidden(code)),
    }
}
