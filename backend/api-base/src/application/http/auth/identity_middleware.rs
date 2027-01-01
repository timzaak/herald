use crate::application::http::common::auth_utils::{
    TokenClientAppLookup, lookup_token_client_app, require_admin_console_credential,
    require_first_party_credential,
};
use crate::application::http::server::api_entities::ApiError;
use crate::application::http::state::AppState;
use axum::{
    extract::{Request, State},
    http::HeaderMap,
    middleware::Next,
    response::IntoResponse,
};
use herald_core::domain::authentication::{
    BrowserTokenService, CredentialClass, ExpectedTokenAudience, Identity, TokenCredentialContext,
};
use herald_core::domain::user::UserRepository;
use uuid::Uuid;

#[tracing::instrument(
    skip(state, req, next),
    fields(http.route = "inject_token_identity")
)]
pub async fn inject_token_identity(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Result<impl IntoResponse, ApiError> {
    let (identity, credential_context) = authenticate_bearer(&state, req.headers()).await?;
    let mut req = req;
    req.extensions_mut().insert(identity);
    req.extensions_mut().insert(credential_context);
    Ok(next.run(req).await)
}

/// Default face (BrowserOnly) for every `/api/*` Bearer surface; MCP credentials are rejected.
pub async fn authenticate_bearer(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<(Identity, TokenCredentialContext), ApiError> {
    authenticate_bearer_for(state, headers, &ExpectedTokenAudience::BrowserOnly).await
}

/// Bearer validation parameterized by the accepted credential face. MCP Resource tokens additionally
/// re-check generation against the live client_app row, so a disabled (generation-bumped) client's
/// credentials die even if the Redis family is still alive.
pub async fn authenticate_bearer_for(
    state: &AppState,
    headers: &HeaderMap,
    expected: &ExpectedTokenAudience,
) -> Result<(Identity, TokenCredentialContext), ApiError> {
    let authorization = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .ok_or_else(|| ApiError::unauthorized("missing bearer token"))?;
    let (scheme, access_token) = authorization
        .split_once(' ')
        .filter(|(scheme, token)| {
            scheme.eq_ignore_ascii_case("Bearer") && !token.is_empty() && !token.contains(' ')
        })
        .ok_or_else(|| ApiError::unauthorized("invalid bearer token"))?;
    debug_assert!(scheme.eq_ignore_ascii_case("Bearer"));

    let token_data = state
        .browser_token_service
        .lookup_access_token(access_token)
        .await
        .map_err(|error| {
            tracing::error!(%error, "Browser access token lookup failed");
            ApiError::internal("Internal server error")
        })?
        .ok_or_else(|| ApiError::unauthorized("invalid bearer token"))?;

    // CIMD own-resource tokens have NO client_app row (their client_app_id is a derived UUID):
    // identity comes from cimd_client_id and the generation re-check is skipped (no administrable kill switch).
    let (client_id, live_generation) =
        match lookup_token_client_app(state, token_data.client_app_id, &token_data.realm_id).await?
        {
            TokenClientAppLookup::Active {
                client_id,
                mcp_token_generation,
            } => (client_id, Some(mcp_token_generation)),
            TokenClientAppLookup::Missing => match token_data.cimd_client_id.clone() {
                Some(cimd_client_id) => (cimd_client_id, None),
                None => return Err(ApiError::unauthorized("invalid bearer token")),
            },
            _ => return Err(ApiError::unauthorized("invalid bearer token")),
        };

    // Bidirectional credential-face isolation: a browser credential never carries an MCP audience; an MCP
    // credential is valid only with the exact canonical resource URI and a live generation (CIMD skips that).
    match expected {
        ExpectedTokenAudience::BrowserOnly => {
            if token_data.credential_class == CredentialClass::Mcp || token_data.audience.is_some()
            {
                return Err(ApiError::unauthorized("invalid bearer token"));
            }
        }
        ExpectedTokenAudience::McpResource(canonical) => {
            if token_data.credential_class != CredentialClass::Mcp
                || token_data.audience.as_deref() != Some(canonical.as_str())
            {
                return Err(ApiError::unauthorized("invalid bearer token"));
            }
            let generation_ok = match live_generation {
                Some(mcp_token_generation) => {
                    token_data.mcp_token_generation == Some(mcp_token_generation)
                }
                None => true,
            };
            if !generation_ok {
                tracing::warn!(
                    client_app_id = %token_data.client_app_id,
                    "MCP token rejected: stale generation (client disabled/re-enabled)"
                );
                return Err(ApiError::unauthorized("invalid bearer token"));
            }
        }
    }

    let user_id = Uuid::parse_str(&token_data.user_id)
        .map_err(|_| ApiError::unauthorized("invalid bearer token"))?;
    let user = state
        .user_repository
        .get_user_by_id(user_id)
        .await
        .map_err(|error| match error {
            herald_core::domain::common::entities::app_errors::CoreError::NotFound => {
                ApiError::unauthorized("invalid bearer token")
            }
            error => {
                tracing::error!(%error, %user_id, "Browser token user lookup failed");
                ApiError::internal("Internal server error")
            }
        })?;
    if user.realm_id != token_data.realm_id {
        return Err(ApiError::unauthorized("invalid bearer token"));
    }
    // Defense in depth: status changes are expected to revoke token families, but a direct-DB edit or future
    // path that skips revocation must not leave a disabled account usable (WaitVerified keeps access).
    if user.status.is_disabled() {
        return Err(ApiError::unauthorized("invalid bearer token"));
    }

    let credential_context = TokenCredentialContext {
        client_app_id: token_data.client_app_id,
        client_id,
        family_id: token_data.family_id,
        credential_class: token_data.credential_class,
        allowed_scopes: token_data.allowed_scopes,
        auth_method: token_data.auth_method,
        mfa_verified: token_data.mfa_verified,
        user_client_epoch: token_data.user_client_epoch,
        audience: token_data.audience,
    };
    Ok((Identity::User(user), credential_context))
}

pub async fn require_admin_console_token(
    req: Request,
    next: Next,
) -> Result<impl IntoResponse, ApiError> {
    let credential_context = req
        .extensions()
        .get::<TokenCredentialContext>()
        .ok_or_else(|| ApiError::unauthorized("missing bearer token context"))?;
    require_admin_console_credential(credential_context)?;
    Ok(next.run(req).await)
}

/// Rejects credentials not issued to Herald's first-party UI. Mount inside `inject_token_identity`
/// so the credential context already exists when this guard runs.
pub async fn require_first_party_token(
    req: Request,
    next: Next,
) -> Result<impl IntoResponse, ApiError> {
    let credential_context = req
        .extensions()
        .get::<TokenCredentialContext>()
        .ok_or_else(|| ApiError::unauthorized("missing bearer token context"))?;
    require_first_party_credential(credential_context)?;
    Ok(next.run(req).await)
}
