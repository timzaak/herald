use axum::{
    Form, Json,
    extract::{Path, Query, State},
    http::HeaderMap,
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use validator::Validate;

use crate::helper::{
    audit_oauth_login_failure, audit_oauth_login_success, handle_oauth_callback,
    handle_oauth_callback_error, issue_downstream_authorization_code,
};
use herald_api_auth::browser_token::BrowserTokenResponse;
use herald_api_auth::consent_gate::{evaluate_login_consent_gate, record_oauth_callback_consent};
use herald_api_base::application::http::auth::util::{ClientIp, user_agent_from_headers};
use herald_api_base::application::http::server::api_entities::{ApiError, ErrorResponse};
use herald_api_base::application::http::state::AppState;
use herald_core::domain::authentication::{BrowserTokenService, BrowserTokenSet};
use herald_core::domain::client::{entities::ClientApp, ports::ClientService};
use herald_core::domain::legal::LegalAgreementSummary;
use herald_core::domain::user::{User, UserRepository};

/// A denial carries `error` (+ optional description) with `state` per RFC 6749 §4.1.2.1; both
/// shapes land on the same endpoint, so every field except `state` is optional.
#[derive(Debug, Deserialize, Serialize, ToSchema, Validate)]
pub struct OAuthCallbackQuery {
    pub code: Option<String>,
    #[schema(required = false)]
    pub error: Option<String>,
    #[schema(required = false)]
    pub error_description: Option<String>,
    pub state: Option<String>,
}

/// Friendly denial body for the first-party direct-login branch (no downstream app to propagate
/// to); 200 + JSON mirrors the success shape so the landing surface renders it like any result.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct OAuthCallbackErrorResponse {
    pub error: String,
    pub message: String,
}

#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct OAuthCallbackResponse {
    pub message: String,
    pub user_id: String,
    #[serde(flatten)]
    #[schema(required = false)]
    pub tokens: Option<BrowserTokenSet>,
    // Historical consent-gate fields: entrances now record deemed consent server-side, so these are never populated.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(required = false)]
    pub consent_required: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(required = false)]
    pub agreements: Option<Vec<LegalAgreementSummary>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(required = false)]
    pub restricted_session: Option<BrowserTokenResponse>,
}

/// Handle OAuth callback from provider for a realm
#[utoipa::path(
    get,
    path = "/api/oauth/{realmId}/{provider}/callback",
    tag = "oauth",
    params(
        ("realmId" = String, Path, description = "Realm ID"),
        ("provider" = String, Path, description = "OAuth provider type"),
        ("code" = Option<String>, Query, description = "Authorization code from provider (absent when the user denied authorization)"),
        ("state" = Option<String>, Query, description = "State token for CSRF protection"),
        ("error" = Option<String>, Query, description = "Provider error code (e.g. access_denied) when authorization was denied"),
        ("error_description" = Option<String>, Query, description = "Human-readable provider error description")
    ),
    responses(
        (status = 200, description = "OAuth login successful (or, with error=..., a friendly denial body)", body = OAuthCallbackResponse),
        (status = 302, description = "Redirect to application (authorization code on success; error=access_denied when the user denied a downstream authorization)"),
        (status = 400, description = "Bad request", body = ErrorResponse),
        (status = 401, description = "Unauthorized", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    )
)]
#[tracing::instrument(
    // Query carries the provider auth code + CSRF state — both secrets; only http.route is recorded.
    skip(state, query, headers, ip),
    fields(http.route = "/api/oauth/{realmId}/{provider}/callback")
)]
pub async fn oauth_callback(
    State(state): State<AppState>,
    Path((realm_id, provider)): Path<(String, String)>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Query(query): Query<OAuthCallbackQuery>,
) -> Result<Response, ApiError> {
    let user_agent = user_agent_from_headers(&headers);
    oauth_callback_inner(state, realm_id, provider, query, user_agent, ip).await
}

/// Handle OAuth callback submitted as an HTML form (Apple `response_mode=form_post`
/// sends the authorization response as a POST body instead of a redirect query).
/// Same semantics as the GET variant.
#[utoipa::path(
    post,
    path = "/api/oauth/{realmId}/{provider}/callback",
    operation_id = "oauth_callback_form",
    tag = "oauth",
    params(
        ("realmId" = String, Path, description = "Realm ID"),
        ("provider" = String, Path, description = "OAuth provider type (form_post is used by Apple)")
    ),
    request_body(content = OAuthCallbackQuery, content_type = "application/x-www-form-urlencoded", description = "Authorization response fields (code/state on success; error/error_description on denial), sent as form fields by response_mode=form_post"),
    responses(
        (status = 200, description = "OAuth login successful (or, with error=..., a friendly denial body)", body = OAuthCallbackResponse),
        (status = 302, description = "Redirect to application (authorization code on success; error=access_denied when the user denied a downstream authorization)"),
        (status = 400, description = "Bad request", body = ErrorResponse),
        (status = 401, description = "Unauthorized", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    )
)]
pub async fn oauth_callback_form(
    State(state): State<AppState>,
    Path((realm_id, provider)): Path<(String, String)>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Form(query): Form<OAuthCallbackQuery>,
) -> Result<Response, ApiError> {
    let user_agent = user_agent_from_headers(&headers);
    oauth_callback_inner(state, realm_id, provider, query, user_agent, ip).await
}

async fn oauth_callback_inner(
    state: AppState,
    realm_id: String,
    provider: String,
    query: OAuthCallbackQuery,
    user_agent: Option<String>,
    client_ip: String,
) -> Result<Response, ApiError> {
    let provider_type = provider.to_lowercase();
    if !matches!(
        provider_type.as_str(),
        "google" | "github" | "facebook" | "apple" | "discord"
    ) {
        return Err(ApiError::bad_request(format!(
            "Unsupported OAuth provider: {}",
            provider
        )));
    }

    query
        .validate()
        .map_err(|e| ApiError::bad_request(format!("Validation error: {}", e)))?;

    // The flow can never complete through an error state: consume the pending
    // transaction(s) and surface a friendly result instead of a bare 400 (oauth.md §4.1).
    if let Some(error) = query.error {
        return provider_error_response(
            &state,
            &realm_id,
            &provider_type,
            query.state.as_deref(),
            &error,
        )
        .await;
    }

    let (code, state_token) = match (query.code, query.state) {
        (Some(code), Some(state_token)) => (code, state_token),
        _ => {
            return Err(ApiError::bad_request("Missing authorization code or state"));
        }
    };

    let method = format!("oauth.{provider_type}");
    let callback =
        handle_oauth_callback(&state, realm_id.clone(), provider_type, code, state_token).await?;

    if let Some(downstream_state) = callback.downstream_state {
        let redirect_uri = issue_downstream_authorization(
            &state,
            &realm_id,
            callback.user_id,
            &downstream_state,
            &callback.client_id,
            &method,
            user_agent,
            Some(client_ip),
        )
        .await?;
        return Ok(downstream_redirect(redirect_uri));
    }

    let user_id = callback.user_id;
    let client_id = callback.client_id;
    issue_callback_token_response(
        &state,
        &realm_id,
        user_id,
        &client_id,
        &method,
        user_agent,
        Some(client_ip),
    )
    .await
}

/// Loads the OAuth client app and rejects anything not enabled; shared by the direct-session
/// branch (which additionally requires first-party) and the downstream consent-gate branch.
async fn load_enabled_client_app(
    state: &AppState,
    realm_id: &str,
    client_id: &str,
) -> Result<ClientApp, ApiError> {
    let client_app = state
        .service
        .client_service()
        .get_client_app_by_client_id(realm_id, client_id)
        .await
        .map_err(|_| ApiError::bad_request("OAuth client app is not enabled"))?;
    if !client_app.enabled {
        return Err(ApiError::bad_request("OAuth client app is not enabled"));
    }
    Ok(client_app)
}

/// Shared pre-issuance login policy: user exists, belongs to the realm, and is not disabled/deleted.
/// Defense in depth (the identity middleware also rejects downstream), but tokens/codes should not
/// be issued at all; WaitVerified keeps access for email verification. Every rejection is audited first.
async fn load_gated_oauth_user(
    state: &AppState,
    realm_id: &str,
    user_id: uuid::Uuid,
    method: &str,
    user_agent: Option<&str>,
    client_ip: Option<&str>,
) -> Result<User, ApiError> {
    let user = match state.user_repository.get_user_by_id(user_id).await {
        Ok(user) => user,
        Err(_) => {
            audit_oauth_login_failure(
                state,
                realm_id,
                &user_id.to_string(),
                method,
                "user_not_found",
                client_ip.map(str::to_string),
                user_agent.map(str::to_string),
            )
            .await;
            return Err(ApiError::unauthorized("OAuth user no longer exists"));
        }
    };
    if user.realm_id != realm_id {
        audit_oauth_login_failure(
            state,
            realm_id,
            &user.id.to_string(),
            method,
            "realm_mismatch",
            client_ip.map(str::to_string),
            user_agent.map(str::to_string),
        )
        .await;
        return Err(ApiError::bad_request("OAuth user realm mismatch"));
    }
    if user.status.is_disabled() {
        audit_oauth_login_failure(
            state,
            realm_id,
            &user.id.to_string(),
            method,
            "account_disabled",
            client_ip.map(str::to_string),
            user_agent.map(str::to_string),
        )
        .await;
        return Err(ApiError::unauthorized("Account is disabled"));
    }
    Ok(user)
}

pub async fn issue_callback_token_response(
    state: &AppState,
    realm_id: &str,
    user_id: uuid::Uuid,
    client_id: &str,
    method: &str,
    user_agent: Option<String>,
    client_ip: Option<String>,
) -> Result<Response, ApiError> {
    let client_app = load_enabled_client_app(state, realm_id, client_id).await?;
    if !client_app.is_first_party {
        return Err(ApiError::bad_request(
            "Third-party OAuth clients must use the authorization-code flow with PKCE",
        ));
    }
    let user = load_gated_oauth_user(
        state,
        realm_id,
        user_id,
        method,
        user_agent.as_deref(),
        client_ip.as_deref(),
    )
    .await?;
    // Deemed consent: entrances surface agreements BEFORE the provider redirect, so a returning
    // callback records deemed consent and continues straight to the full session; best-effort.
    if let Some(summaries) = evaluate_login_consent_gate(
        state,
        &user,
        realm_id,
        None,
        client_ip.clone(),
        user_agent.clone(),
    )
    .await
    {
        record_oauth_callback_consent(
            state,
            &user,
            realm_id,
            &summaries,
            client_ip.clone(),
            user_agent.clone(),
        )
        .await;
    }
    let token_service = &state.browser_token_service;
    let tokens = token_service
        .create_first_party_token_family_with_auth_method(
            &user,
            &client_app,
            user_agent.clone(),
            client_ip.clone(),
            herald_core::domain::authentication::AuthMethod::Oauth,
        )
        .await
        .map_err(|error| {
            tracing::error!(%error, "Failed to issue browser token family after OAuth callback");
            ApiError::internal("Internal server error")
        })?;
    audit_oauth_login_success(
        state,
        realm_id,
        &user,
        method,
        Some(client_id),
        client_ip,
        user_agent,
    )
    .await;
    Ok(Json(OAuthCallbackResponse {
        message: "OAuth login successful".to_string(),
        user_id: user_id.to_string(),
        tokens: Some(tokens),
        consent_required: None,
        agreements: None,
        restricted_session: None,
    })
    .into_response())
}

/// 302 (not 307) per oauth.md §4.1: a 307 would preserve the provider callback's method
/// (POST for Apple form_post) into the downstream redirect_uri.
pub(crate) fn downstream_redirect(redirect_uri: String) -> Response {
    (
        axum::http::StatusCode::FOUND,
        [(axum::http::header::LOCATION, redirect_uri)],
    )
        .into_response()
}

/// Shared provider-error branch: pending transaction(s) consumed; with a downstream
/// authorization pending the app gets an `error`+`state` redirect, otherwise a friendly
/// denial body in the success shape (oauth.md §4.1).
pub(crate) async fn provider_error_response(
    state: &AppState,
    realm_id: &str,
    provider_type: &str,
    state_token: Option<&str>,
    error: &str,
) -> Result<Response, ApiError> {
    let redirect =
        handle_oauth_callback_error(state, realm_id, provider_type, state_token, error).await?;
    if let Some(redirect_uri) = redirect {
        return Ok(downstream_redirect(redirect_uri));
    }
    Ok(Json(OAuthCallbackErrorResponse {
        error: error.to_string(),
        message:
            "Authorization was denied or failed. Please try again or use another sign-in method."
                .to_string(),
    })
    .into_response())
}

/// Issues a downstream authorization code; runs the login policy shared with
/// [`issue_callback_token_response`] BEFORE the one-time downstream state is consumed — the
/// downstream code path mints the same full browser family, so skipping the gate would let a
/// disabled user reach a complete session. Same deemed-consent rule as the direct branch.
#[allow(clippy::too_many_arguments)]
pub async fn issue_downstream_authorization(
    state: &AppState,
    realm_id: &str,
    user_id: uuid::Uuid,
    downstream_state: &str,
    client_id: &str,
    method: &str,
    user_agent: Option<String>,
    client_ip: Option<String>,
) -> Result<String, ApiError> {
    // Re-check client enablement: a client disabled mid-flow (state ≤ OAUTH_STATE_TTL_SECONDS)
    // must not receive a code that could only dead-end against the disabled app.
    load_enabled_client_app(state, realm_id, client_id).await?;
    let user = load_gated_oauth_user(
        state,
        realm_id,
        user_id,
        method,
        user_agent.as_deref(),
        client_ip.as_deref(),
    )
    .await?;
    if let Some(summaries) = evaluate_login_consent_gate(
        state,
        &user,
        realm_id,
        None,
        client_ip.clone(),
        user_agent.clone(),
    )
    .await
    {
        record_oauth_callback_consent(
            state,
            &user,
            realm_id,
            &summaries,
            client_ip.clone(),
            user_agent.clone(),
        )
        .await;
    }
    let redirect_uri =
        issue_downstream_authorization_code(state, realm_id, user_id, downstream_state).await?;
    audit_oauth_login_success(
        state,
        realm_id,
        &user,
        method,
        Some(client_id),
        client_ip,
        user_agent,
    )
    .await;
    Ok(redirect_uri)
}

// Governance: the oauth callback/token paths carry the provider auth `code`, CSRF `state`,
// PKCE `code_verifier`, and `client_id` — all secrets; if #[instrument] ever stops skipping
// them they leak into span fields. Source-scan anchored per function to the preceding attribute.
#[cfg(test)]
mod instrument_skip_tests {
    const CALLBACK_SRC: &str = include_str!("callback.rs");
    const TOKEN_SRC: &str = include_str!("token.rs");
    const HELPER_SRC: &str = include_str!("helper.rs");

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
        // sequences (e.g. struct-field attributes).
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
    fn instrument_skip_oauth_callback_excludes_code_state() {
        let body = instrument_body_preceding(CALLBACK_SRC, "oauth_callback");
        for required in ["query", "state"] {
            assert!(
                body.contains(required),
                "oauth_callback must skip `{required}`; body was:\n{body}"
            );
        }
        for banned in ["code", "token", "secret", "email", "password"] {
            assert!(
                !body.contains(&format!("{banned} ="))
                    && !body.contains(&format!("fields({banned}")),
                "oauth_callback span must not record a `{banned}` field; body was:\n{body}"
            );
        }
    }

    #[test]
    fn instrument_skip_oauth_token_excludes_code_and_verifier() {
        let body = instrument_body_preceding(TOKEN_SRC, "oauth_token");
        assert!(
            body.contains("body"),
            "oauth_token must skip `body` (carries auth code / code_verifier / client_id); body was:\n{body}"
        );
        for banned in ["code", "token", "verifier", "secret", "client_id"] {
            assert!(
                !body.contains(&format!("{banned} ="))
                    && !body.contains(&format!("fields({banned}")),
                "oauth_token span must not record a `{banned}` field; body was:\n{body}"
            );
        }
    }

    #[test]
    fn instrument_skip_oauth_helper_excludes_code_and_state_token() {
        let body = instrument_body_preceding(HELPER_SRC, "handle_oauth_callback");
        for required in ["code", "state_token", "realm_id", "state"] {
            assert!(
                body.contains(required),
                "handle_oauth_callback must skip `{required}`; body was:\n{body}"
            );
        }
        for banned in ["token", "secret", "email", "password"] {
            assert!(
                !body.contains(&format!("{banned} ="))
                    && !body.contains(&format!("fields({banned}")),
                "handle_oauth_callback span must not record a `{banned}` field; body was:\n{body}"
            );
        }
    }
}
