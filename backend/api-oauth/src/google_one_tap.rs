// Google One Tap login (GIS ID Token path); produces the same account as the redirect Google
// login path (match key `open_id: Some(claims.sub)`).

use axum::{
    Json,
    extract::{Path, State},
    http::HeaderMap,
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use validator::Validate;

use crate::callback::{
    DownstreamAuthOutcome, issue_callback_token_response,
    issue_downstream_authorization_with_consent, second_factor_json_response,
};
use crate::helper::{audit_oauth_login_failure, find_or_create_user, reject_failed_id_token};
use herald_api_base::application::http::auth::util::{
    ClientIp, rate_limit_hit, user_agent_from_headers,
};
use herald_api_base::application::http::server::api_entities::{ApiError, ErrorResponse};
use herald_api_base::application::http::state::AppState;
use herald_core::domain::authentication::BrowserTokenSet;
use herald_core::domain::common::entities::app_errors::CoreError;
use herald_core::domain::oauth::entities::ProviderType;
use herald_core::domain::oauth::value_objects::OAuthUserInfo;
use herald_core::domain::security_constants::OAUTH_UPSTREAM_LOGIN_IP_RATE_LIMIT;
// `StringOrBool` is only exported from the nested `google` module, not re-exported by providers/mod.rs.
use herald_core::infrastructure::oauth::google::StringOrBool;
use herald_core::infrastructure::oauth::{ReqwestHttpClient, verify_google_id_token};

#[derive(Debug, Deserialize, Serialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase")]
pub struct OneTapRequest {
    /// Google One Tap issued ID Token (JWT), from the GIS `credential` callback.
    #[validate(length(min = 1))]
    pub credential: String,
    #[serde(default)]
    #[schema(required = true)]
    #[validate(length(min = 1))]
    pub nonce: String,
    /// Herald ClientApp `client_id` that the direct-session token family binds to.
    #[validate(length(min = 1))]
    pub client_id: String,
    /// Presence selects the downstream-code branch; absence the direct-session branch.
    pub downstream_state: Option<String>,
}

// OpenAPI schema only — the direct-session branch reuses `issue_callback_token_response`
// (same shape), so this struct is never constructed (`#[allow(dead_code)]`).
#[allow(dead_code)]
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct OneTapDirectResponse {
    pub message: String,
    pub user_id: String,
    #[serde(flatten)]
    pub tokens: BrowserTokenSet,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct OneTapCodeResponse {
    /// Full redirect URI including `?code=...&state=...` for the downstream Code+PKCE flow.
    pub redirect_uri: String,
}

/// Google One Tap login.
///
/// Verifies a Google One Tap (GIS) ID Token server-side and, depending on
/// `downstreamState`, issues either a direct browser session (Bearer token
/// family bound to `clientId`) or a downstream authorization code for the
/// Code+PKCE flow. Requires the realm to have an enabled Google provider.
#[utoipa::path(
    post,
    path = "/api/oauth/{realmId}/google/one-tap",
    tag = "oauth",
    params(
        ("realmId" = String, Path, description = "Realm ID")
    ),
    request_body = OneTapRequest,
    responses(
        (status = 200, description = "Direct-session mode: token family issued for the given client_id. Stale legal consent is recorded as deemed consent (source=oauth_callback) before issuance — the 200 body always carries the token fields and never a consentRequired variant", body = OneTapDirectResponse),
        (status = 200, description = "Downstream-authorization-code mode: redirect URI returned for Code+PKCE exchange", body = OneTapCodeResponse),
        (status = 400, description = "Bad request (validation error or missing/invalid downstream state)", body = ErrorResponse),
        (status = 401, description = "Unauthorized (ID Token signature/issuer/audience/expiry validation failed, nonce mismatch, token replay, or email not verified)", body = ErrorResponse),
        (status = 403, description = "Forbidden (provider email not verified)", body = ErrorResponse),
        (status = 404, description = "Google provider not configured or not enabled", body = ErrorResponse),
        (status = 409, description = "Conflict (auto-registration not enabled or email domain not allowed)", body = ErrorResponse),
        (status = 429, description = "Rate limited", body = ErrorResponse),
        (status = 503, description = "Upstream service unavailable (Google JWKS unreachable)", body = ErrorResponse)
    )
)]
pub async fn google_one_tap(
    Path(realm_id): Path<String>,
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(payload): Json<OneTapRequest>,
) -> Result<Response, ApiError> {
    let user_agent = user_agent_from_headers(&headers);

    // `credential` is a Google ID Token (secret): never recorded in span fields.
    payload
        .validate()
        .map_err(|e| ApiError::bad_request(format!("Validation error: {}", e)))?;

    tracing::info!(
        realm_id = %realm_id,
        provider = "google",
        "Google One Tap login request"
    );

    // Per-IP cap before any upstream call: verification fetches Google JWKS, so unthrottled requests amplify outbound HTTPS.
    rate_limit_hit(
        &state,
        format!("rl:oauth-one-tap:ip:{ip}"),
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
        .find(|c| c.provider_type.as_str() == "google")
        .ok_or_else(|| {
            ApiError::not_found("Google provider not configured or not enabled".to_string())
        })?;

    // `BadRequest` = validation failure (401), `InternalServerError` = Google JWKS unreachable
    // (503) — a 401 there would wrongly blame the caller for an upstream outage.
    let http_client = ReqwestHttpClient::from_client(state.http_client.clone());

    let reject = async |err| {
        reject_failed_id_token(
            &state,
            &realm_id,
            "google",
            "oauth.google_one_tap",
            "Google One Tap ID Token",
            err,
            Some(ip.as_str()),
            user_agent.as_deref(),
        )
        .await
    };
    let claims = match verify_google_id_token(
        &payload.credential,
        &config.client_id,
        &http_client,
        &state.google_jwks_url,
    )
    .await
    {
        Ok(claims) => claims,
        Err(err) => return Err(reject(err).await),
    };
    if claims.nonce.as_deref() != Some(payload.nonce.as_str()) {
        return Err(reject(CoreError::BadRequest(
            "Google One Tap ID token nonce mismatch".into(),
        ))
        .await);
    }
    // JWT clock skew tolerance must not extend acceptance past the replay marker.
    let now = chrono::Utc::now().timestamp().max(0) as u64;
    if claims.exp <= now {
        return Err(reject(CoreError::BadRequest(
            "Google One Tap ID token expired".into(),
        ))
        .await);
    }
    let digest = crate::helper::sha256_hex(payload.credential.as_bytes());
    let replay_key = format!("oauth:google-one-tap:consumed:{realm_id}:{digest}");
    let ttl = claims.exp.saturating_sub(now).max(1);
    let inserted = state
        .cache
        .set_if_absent(&replay_key, "1", ttl)
        .await
        .map_err(|e| {
            tracing::error!(
                realm_id = %realm_id,
                error = %e,
                "Failed to record Google ID token consumption"
            );
            ApiError::internal("Failed to verify Google One Tap ID token")
        })?;
    if !inserted {
        return Err(reject(CoreError::BadRequest(
            "Google One Tap ID token has already been used".into(),
        ))
        .await);
    }

    // Reject unverified email (the policy lives here; the verifier only decodes claims).
    // Google may serialize `email_verified` as bool OR string, matched explicitly.
    let email_verified = match claims.email_verified {
        Some(StringOrBool::Bool(true)) => true,
        Some(StringOrBool::Str(ref s)) => s == "true",
        _ => false,
    };
    if !email_verified {
        tracing::warn!(
            realm_id = %realm_id,
            provider = "google",
            failure = "email_not_verified",
            "Google One Tap rejected: email not verified"
        );
        audit_oauth_login_failure(
            &state,
            &realm_id,
            "unknown",
            "oauth.google_one_tap",
            "email_not_verified",
            Some(ip.clone()),
            user_agent.clone(),
        )
        .await;
        return Err(ApiError::unauthorized(
            "Email not verified by Google".to_string(),
        ));
    }

    let email = claims
        .email
        .as_deref()
        .filter(|email| !email.trim().is_empty())
        .ok_or_else(|| ApiError::unauthorized("Google ID token is missing email"))?
        .to_string();

    // Same match key as the redirect Google login path: `open_id: Some(claims.sub)`.
    let user_info = OAuthUserInfo {
        provider_type: ProviderType::Google,
        provider_user_id: claims.sub.clone(),
        email,
        verified: true,
        avatar: claims.picture,
        name: claims.name,
        union_id: None,
        open_id: Some(claims.sub),
    };

    let user_id = find_or_create_user(&state, &realm_id, user_info).await?;

    tracing::info!(
        realm_id = %realm_id,
        provider = "google",
        user_id = %user_id,
        "Google One Tap user authenticated"
    );

    match payload.downstream_state {
        Some(ds) => {
            match issue_downstream_authorization_with_consent(
                &state,
                &realm_id,
                user_id,
                &ds,
                &payload.client_id,
                "oauth.google_one_tap",
                &headers,
                user_agent,
                Some(ip),
                true,
            )
            .await?
            {
                DownstreamAuthOutcome::Authorized { redirect_uri } => {
                    Ok(Json(OneTapCodeResponse { redirect_uri }).into_response())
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
                "oauth.google_one_tap",
                &headers,
                user_agent,
                Some(ip),
            )
            .await
        }
    }
}
