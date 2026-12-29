//! OIDC userinfo endpoint: the same claim set (and values) the id_token carries. Accepts GET and
//! POST per OIDC Core §5.3.1; POST ignores the body and reads the token only from the Authorization header.

use axum::{
    Extension, Json,
    extract::{Path, State},
    http::header::CACHE_CONTROL,
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use herald_api_base::application::http::auth::util::{ClientIp, rate_limit_hit};
use herald_api_base::application::http::server::api_entities::{ApiError, ErrorResponse};
use herald_api_base::application::http::state::AppState;
use herald_core::domain::authentication::{CredentialScope, Identity, TokenCredentialContext};
use herald_core::domain::security_constants::OAUTH_USERINFO_IP_RATE_LIMIT;

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct OidcUserInfoResponse {
    pub sub: String,
    pub email: String,
    pub email_verified: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nickname: Option<String>,
    /// OIDC `phone` scope claims (OIDC Core §5.4); emitted only when the token carries
    /// `CredentialScope::PhoneRead`, the client's live `allow_phone_read` is true, and
    /// the user has a bound phone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phone_number: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phone_number_verified: Option<bool>,
    /// Same read, same values as the id_token (single shared lookup — the identity surfaces cannot drift).
    /// Only third-party-visible attributes with values enter; empty maps serialize to nothing.
    #[serde(flatten, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub attributes: std::collections::BTreeMap<String, serde_json::Value>,
}

/// OIDC UserInfo claims for the access token's user
#[utoipa::path(
    get,
    post,
    path = "/api/oauth/{realmId}/userinfo",
    tag = "oauth",
    params(
        ("realmId" = String, Path, description = "Realm ID"),
    ),
    responses(
        (status = 200, description = "Standard identity claims for the token's user", body = OidcUserInfoResponse),
        (status = 401, description = "Missing, invalid, or realm-mismatched bearer token", body = ErrorResponse),
        (status = 403, description = "Token's flow did not request the openid scope", body = ErrorResponse),
        (status = 429, description = "Rate limit exceeded", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    )
)]
pub async fn oidc_userinfo(
    Path(realm_id): Path<String>,
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    Extension(identity): Extension<Identity>,
    Extension(credential): Extension<TokenCredentialContext>,
) -> Result<Response, ApiError> {
    rate_limit_hit(
        &state,
        format!("rl:oauth-userinfo:ip:{ip}"),
        OAUTH_USERINFO_IP_RATE_LIMIT.0,
        OAUTH_USERINFO_IP_RATE_LIMIT.1,
    )
    .await?;

    // OIDC Core §5.3.1: only tokens whose flow requested `openid` may read the identity surface —
    // 403 (not 401) so clients can tell a scope gate from an invalid token. Checked directly
    // against the scope set because FirstParty credentials pass require_token_scope unconditionally.
    if !credential.allowed_scopes.contains(&CredentialScope::Openid) {
        return Err(ApiError::forbidden("openid scope required"));
    }

    let user = identity
        .as_user()
        .ok_or_else(|| ApiError::unauthorized("invalid bearer token"))?;
    // The path realm must match the token's user realm too.
    if user.realm_id != realm_id {
        return Err(ApiError::unauthorized("invalid bearer token"));
    }

    // Profile row and attribute claims are independent reads — fetch concurrently.
    let (nickname, attribute_claims) = tokio::try_join!(
        crate::oidc_id_token::profile_nickname(&state, user),
        crate::oidc_id_token::third_party_attribute_claims(&state, user)
    )?;

    // Dual-authorization phone claim check (DEC-support-phone-006): token must hold
    // `PhoneRead` AND the client's live `allow_phone_read` flag must still be true.
    let (phone_number, phone_number_verified) = if credential
        .allowed_scopes
        .contains(&CredentialScope::PhoneRead)
        && user.phone.is_some()
    {
        let live_allow_phone_read: Option<bool> = sqlx::query_scalar(
            "SELECT allow_phone_read FROM client_app WHERE id = $1 AND realm_id = $2",
        )
        .bind(credential.client_app_id)
        .bind(&realm_id)
        .fetch_optional(&state.pool)
        .await
        .map_err(|error| {
            tracing::error!(%error, "Failed to recheck client_app.allow_phone_read for userinfo");
            ApiError::internal("Internal server error")
        })?;
        if live_allow_phone_read == Some(true) {
            (user.phone.clone(), Some(true))
        } else {
            (None, None)
        }
    } else {
        (None, None)
    };

    let email_verified = crate::oidc_id_token::resolve_email_verified(&state, user).await?;

    tracing::debug!(realm_id = %realm_id, user_id = %user.id, "OIDC userinfo served");

    // OIDC Core §5.3.2: userinfo responses carry PII and must never be stored by shared caches.
    Ok((
        [(CACHE_CONTROL, "no-store")],
        Json(OidcUserInfoResponse {
            sub: user.id.to_string(),
            email: user.email.clone(),
            email_verified,
            nickname,
            phone_number,
            phone_number_verified,
            attributes: attribute_claims,
        }),
    )
        .into_response())
}
