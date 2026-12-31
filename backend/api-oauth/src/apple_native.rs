// Apple native login (Sign in with Apple), no redirect; produces the same account as the web
// redirect path (match key `open_id: Some(claims.sub)`). Never calls Apple's token endpoint or
// uses `client_secret`: the app submits `identityToken`, validated server-side against Apple JWKS.

use axum::{
    Json,
    extract::{Path, State},
    http::HeaderMap,
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use utoipa::ToSchema;
use validator::Validate;

use crate::callback::{
    DownstreamAuthOutcome, issue_callback_token_response,
    issue_downstream_authorization_with_consent, second_factor_json_response,
};
use crate::helper::{find_or_create_user, reject_failed_id_token};
use herald_api_base::application::http::auth::util::{
    ClientIp, rate_limit_hit, user_agent_from_headers,
};
use herald_api_base::application::http::server::api_entities::{ApiError, ErrorResponse};
use herald_api_base::application::http::state::AppState;
use herald_core::domain::authentication::BrowserTokenSet;
use herald_core::domain::oauth::entities::ProviderType;
use herald_core::domain::oauth::value_objects::{APPLE_PLACEHOLDER_EMAIL_SUFFIX, OAuthUserInfo};
use herald_core::domain::security_constants::OAUTH_UPSTREAM_LOGIN_IP_RATE_LIMIT;
use herald_core::infrastructure::oauth::{ReqwestHttpClient, verify_apple_id_token};

#[derive(Debug, Deserialize, Serialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase")]
pub struct AppleNativeRequest {
    /// Apple-issued identity token (JWT) from `ASAuthorizationAppleIDProvider`.
    #[validate(length(min = 1))]
    pub identity_token: String,
    /// Herald ClientApp `client_id` that the direct-session token family binds to.
    #[validate(length(min = 1))]
    pub client_id: String,
    /// Presence selects the downstream-code branch; absence the direct-session branch.
    pub downstream_state: Option<String>,
    /// Optional nonce bound into the Apple Sign In request (matched against `claims.nonce`,
    /// accepting either the raw nonce or its lowercase hex SHA-256 per Apple Sign In convention).
    #[serde(default)]
    pub nonce: Option<String>,
}

// Mirrors `OAuthCallbackResponse` for the OpenAPI schema only — the direct-session branch reuses
// `issue_callback_token_response` (same shape), so this struct is never constructed (`#[allow(dead_code)]`).
#[allow(dead_code)]
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AppleNativeDirectResponse {
    pub message: String,
    pub user_id: String,
    #[serde(flatten)]
    pub tokens: BrowserTokenSet,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AppleNativeCodeResponse {
    /// Full redirect URI including `?code=...&state=...` for the downstream Code+PKCE flow.
    pub redirect_uri: String,
}

/// Apple native login.
///
/// Verifies an Apple `identityToken` (from `ASAuthorizationAppleIDProvider`)
/// server-side and, depending on `downstreamState`, issues either a direct
/// browser session (Bearer token family bound to `clientId`) or a downstream
/// authorization code for the Code+PKCE flow. Requires the realm to have an
/// enabled Apple provider.
#[utoipa::path(
    post,
    path = "/api/oauth/{realmId}/apple/native-login",
    tag = "oauth",
    params(
        ("realmId" = String, Path, description = "Realm ID")
    ),
    request_body = AppleNativeRequest,
    responses(
        (status = 200, description = "Direct-session mode: token family issued for the given client_id", body = AppleNativeDirectResponse),
        (status = 200, description = "Downstream-authorization-code mode: redirect URI returned for Code+PKCE exchange", body = AppleNativeCodeResponse),
        (status = 400, description = "Bad request (validation error or missing/invalid downstream state)", body = ErrorResponse),
        (status = 401, description = "Unauthorized (identityToken signature/issuer/audience/expiry validation failed)", body = ErrorResponse),
        (status = 403, description = "Forbidden (provider email not verified)", body = ErrorResponse),
        (status = 404, description = "Apple provider not configured or not enabled", body = ErrorResponse),
        (status = 409, description = "Conflict (auto-registration not enabled or email domain not allowed)", body = ErrorResponse),
        (status = 429, description = "Rate limited", body = ErrorResponse),
        (status = 503, description = "Upstream service unavailable (Apple JWKS unreachable)", body = ErrorResponse)
    )
)]
pub async fn apple_native_login(
    Path(realm_id): Path<String>,
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(payload): Json<AppleNativeRequest>,
) -> Result<Response, ApiError> {
    let user_agent = user_agent_from_headers(&headers);

    // `identityToken` is a secret: never recorded in span fields; only low-cardinality context is logged.
    payload
        .validate()
        .map_err(|e| ApiError::bad_request(format!("Validation error: {}", e)))?;

    tracing::info!(
        realm_id = %realm_id,
        provider = "apple",
        "Apple native login request"
    );

    // Per-IP cap before any upstream call: verification fetches Apple JWKS, so unthrottled requests amplify outbound HTTPS.
    rate_limit_hit(
        &state,
        format!("rl:oauth-apple-native:ip:{ip}"),
        OAUTH_UPSTREAM_LOGIN_IP_RATE_LIMIT.0,
        OAUTH_UPSTREAM_LOGIN_IP_RATE_LIMIT.1,
    )
    .await?;

    let config = state
        .service
        .oauth_config_service()
        .list_enabled_providers(&realm_id)
        .await
        .map_err(|e| {
            tracing::error!(realm_id = %realm_id, error = %e, "Failed to list OAuth providers");
            ApiError::internal("Failed to get provider configuration".to_string())
        })?
        .into_iter()
        .find(|c| c.provider_type.as_str() == "apple")
        .ok_or_else(|| {
            ApiError::not_found("Apple provider not configured or not enabled".to_string())
        })?;

    // `BadRequest` = validation failure (401), `InternalServerError` = Apple JWKS unreachable
    // (503) — a 401 there would wrongly blame the caller for an upstream outage.
    let http_client = ReqwestHttpClient::from_client(state.http_client.clone());

    let claims = match verify_apple_id_token(
        &payload.identity_token,
        &config.client_id,
        &http_client,
        &state.apple_jwks_url,
    )
    .await
    {
        Ok(claims) => claims,
        Err(err) => {
            return Err(reject_failed_id_token(
                &state,
                &realm_id,
                "apple",
                "oauth.apple_native",
                "Apple identity token",
                err,
                Some(ip.as_str()),
                user_agent.as_deref(),
            )
            .await);
        }
    };

    if let Some(expected_nonce) = payload
        .nonce
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let hashed_expected = sha256_hex(expected_nonce.as_bytes());
        let nonce_matches = claims
            .nonce
            .as_deref()
            .is_some_and(|claim| claim == expected_nonce || claim == hashed_expected);
        if !nonce_matches {
            return Err(reject_failed_id_token(
                &state,
                &realm_id,
                "apple",
                "oauth.apple_native",
                "Apple identity token",
                herald_core::domain::common::entities::app_errors::CoreError::BadRequest(
                    "Apple identity token nonce mismatch".to_string(),
                ),
                Some(ip.as_str()),
                user_agent.as_deref(),
            )
            .await);
        }
    }

    // One-time replay protection: mark the token digest consumed until `exp` so a captured
    // Apple identityToken cannot be replayed to mint additional sessions.
    {
        let token_digest = sha256_hex(payload.identity_token.as_bytes());
        let now_secs = chrono::Utc::now().timestamp().max(0) as u64;
        let ttl_secs = claims.exp.saturating_sub(now_secs).max(1);
        let replay_key = format!("oauth:apple-native:consumed:{realm_id}:{token_digest}");
        let inserted = state
            .cache
            .set_if_absent(&replay_key, "1", ttl_secs)
            .await
            .map_err(|e| {
                tracing::error!(realm_id = %realm_id, error = %e, "Failed to record Apple ID token consumption");
                ApiError::internal("Failed to verify Apple identity token".to_string())
            })?;
        if !inserted {
            return Err(reject_failed_id_token(
                &state,
                &realm_id,
                "apple",
                "oauth.apple_native",
                "Apple identity token",
                herald_core::domain::common::entities::app_errors::CoreError::BadRequest(
                    "Apple identity token has already been used".to_string(),
                ),
                Some(ip.as_str()),
                user_agent.as_deref(),
            )
            .await);
        }
    }

    // DEC-005: Apple's relay address is deliverable and stored as the real email. With no email
    // in the token and no matching provider record, synthesize `{sub}@apple.placeholder`
    // (NOT NULL account.email; WeChat pattern); returning users match by `open_id` first.
    let email = match claims.email {
        Some(e) if !e.is_empty() => e,
        _ => format!("{}{APPLE_PLACEHOLDER_EMAIL_SUFFIX}", claims.sub),
    };
    let verified = claims.email_verified.as_deref() == Some("true");

    // Same match key as the Apple web redirect path: `open_id: Some(claims.sub)`.
    let user_info = OAuthUserInfo {
        provider_type: ProviderType::Apple,
        provider_user_id: claims.sub.clone(),
        email,
        verified,
        avatar: None,   // Apple doesn't provide an avatar
        name: None,     // name only on first login; native id_token doesn't carry it
        union_id: None, // Apple doesn't provide a union id
        open_id: Some(claims.sub),
    };

    let user_id = find_or_create_user(&state, &realm_id, user_info).await?;

    tracing::info!(
        realm_id = %realm_id,
        provider = "apple",
        user_id = %user_id,
        "Apple native login user authenticated"
    );

    match payload.downstream_state {
        Some(ds) => {
            match issue_downstream_authorization_with_consent(
                &state,
                &realm_id,
                user_id,
                &ds,
                &payload.client_id,
                "oauth.apple_native",
                &headers,
                user_agent,
                Some(ip),
                true,
            )
            .await?
            {
                DownstreamAuthOutcome::Authorized { redirect_uri } => {
                    Ok(Json(AppleNativeCodeResponse { redirect_uri }).into_response())
                }
                DownstreamAuthOutcome::SecondFactorRequired(challenge) => {
                    Ok(second_factor_json_response(challenge))
                }
                DownstreamAuthOutcome::ConsentRequired {
                    tokens,
                    redirect_to,
                    ..
                } => Ok(
                    herald_api_auth::oauth_oidc::deferred_consent_token_response(
                        tokens,
                        &redirect_to,
                    ),
                ),
            }
        }
        None => {
            issue_callback_token_response(
                &state,
                &realm_id,
                user_id,
                &payload.client_id,
                "oauth.apple_native",
                &headers,
                user_agent,
                Some(ip),
            )
            .await
        }
    }
}

fn sha256_hex(input: &[u8]) -> String {
    let digest = Sha256::digest(input);
    let mut hex = String::with_capacity(digest.len().saturating_mul(2));
    for byte in digest {
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}
