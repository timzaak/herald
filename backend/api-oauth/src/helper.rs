use herald_api_base::application::http::auth::error::AuthError;
use herald_api_base::application::http::auth::util::{is_registration_enabled, normalize_email};
use herald_api_base::application::http::server::api_entities::ApiError;
use herald_api_base::application::http::state::AppState;
use herald_core::domain::audit::{
    ActorType, AuditAction, AuditCategory, AuditEventRepository, AuditResult, AuditTargetType,
    NewAuditEvent,
};
use herald_core::domain::oauth::{
    entities::ProviderType,
    ports::{OAuthProviderHandler, OAuthRepository},
    value_objects::{OAuthConfig, OAuthUserInfo, placeholder_email_suffix},
};
use herald_core::domain::security_constants::{
    DEFAULT_JWT_EXPIRATION_SECONDS, DEFAULT_OAUTH_CODE_TTL_SECONDS, OAUTH_STATE_TTL_SECONDS,
    OAUTH_STATE_VALIDATION_TIMEOUT_SECONDS,
};
use herald_core::domain::user::{User, UserRepository, UserService};
use herald_core::infrastructure::cache::CacheBackend;
use herald_core::infrastructure::oauth::providers::{
    apple::AppleOAuthProvider, discord::DiscordOAuthProvider, facebook::FacebookOAuthProvider,
    github::GitHubOAuthProvider, google::GoogleOAuthProvider, wechat::WeChatOAuthProvider,
    wechat_miniprogram::WeChatMiniProgramProvider,
};
use jsonwebtoken::{EncodingKey, Header, encode};
use serde::{Deserialize, Serialize};
use url::Url;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct OAuthStateData {
    realm_id: String,
    client_id: String,
    provider_type: String,
    redirect_uri: Option<String>,
    #[serde(default)]
    downstream_state: Option<String>,
    created_at: i64,
}

#[derive(Debug, Deserialize)]
pub(crate) struct DownstreamAuthorizationState {
    pub(crate) client_id: String,
    pub(crate) realm_id: String,
    pub(crate) redirect_uri: String,
    pub(crate) code_challenge: String,
    // serde(default): pre-OIDC (or non-OIDC authorize) states carry no scope/nonce/resource keys.
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    nonce: Option<String>,
    #[serde(default)]
    resource: Option<String>,
    // RFC 9207 issuer seeded by authorize; pre-field states deserialize as None and omit the parameter.
    #[serde(default)]
    iss: Option<String>,
    // CIMD display name seeded by authorize (same ride-along as `iss`): the social entrances reach
    // this track without loading a client_app row, so the code record's `client_name` can only come from the state.
    #[serde(default)]
    client_name: Option<String>,
}

pub struct OAuthCallbackResult {
    pub user_id: Uuid,
    pub client_id: String,
    /// Unconsumed pending downstream transaction; the callback handlers run the login
    /// gate BEFORE it is consumed and a code is issued.
    pub downstream_state: Option<String>,
}

/// Records `auth.login` for an OAuth-family login: audit.md §2.1 covers login events with no
/// entrance qualifier, so social/device logins minting the same browser family are audited too
/// (best-effort). `method` identifies the entrance, e.g. `oauth.google`.
pub(crate) async fn audit_oauth_login_success(
    state: &AppState,
    realm_id: &str,
    user: &User,
    method: &str,
    client_id: Option<&str>,
    ip_address: Option<String>,
    user_agent: Option<String>,
) {
    if let Err(error) = state
        .audit_event_repository
        .create(NewAuditEvent {
            realm_id: realm_id.to_string(),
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
                "method": method,
                "client_id": client_id,
            })),
            ip_address,
            user_agent,
            trace_id: None,
        })
        .await
    {
        tracing::warn!(%error, "Failed to record OAuth login audit event");
    }
}

/// Records `auth.login_failed`; `actor_id` carries the resolved user id when known, else "unknown".
pub(crate) async fn audit_oauth_login_failure(
    state: &AppState,
    realm_id: &str,
    actor_id: &str,
    method: &str,
    reason: &str,
    ip_address: Option<String>,
    user_agent: Option<String>,
) {
    if let Err(error) = state
        .audit_event_repository
        .create(NewAuditEvent {
            realm_id: realm_id.to_string(),
            category: AuditCategory::Auth,
            action: AuditAction::AuthLoginFailed,
            actor_id: actor_id.to_string(),
            actor_type: None,
            actor_name: None,
            target_type: AuditTargetType::User,
            target_id: actor_id.to_string(),
            target_name: None,
            result: AuditResult::Failure,
            details: Some(serde_json::json!({
                "method": method,
                "reason": reason,
            })),
            ip_address,
            user_agent,
            trace_id: None,
        })
        .await
    {
        tracing::warn!(%error, "Failed to record OAuth login-failed audit event");
    }
}

/// Maps an id_token verification failure (Apple native / Google One Tap) to its HTTP error.
/// BadRequest (signature/issuer/audience/expiry) is a real failed login and audited; upstream/JWKS
/// errors are infrastructure failures and are not. `label` names the entrance in diagnostics.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn reject_failed_id_token(
    state: &AppState,
    realm_id: &str,
    provider: &str,
    method: &str,
    label: &str,
    err: herald_core::domain::common::entities::app_errors::CoreError,
    ip: Option<&str>,
    user_agent: Option<&str>,
) -> ApiError {
    use herald_core::domain::common::entities::app_errors::CoreError;
    match err {
        CoreError::BadRequest(msg) => {
            tracing::warn!(
                realm_id = %realm_id,
                provider = %provider,
                failure = "id_token_validation",
                "{} rejected",
                label
            );
            audit_oauth_login_failure(
                state,
                realm_id,
                "unknown",
                method,
                "id_token_validation",
                ip.map(str::to_string),
                user_agent.map(str::to_string),
            )
            .await;
            ApiError::unauthorized(msg)
        }
        CoreError::InternalServerError(msg) => {
            tracing::error!(
                realm_id = %realm_id,
                provider = %provider,
                failure = "jwks_unreachable",
                error = %msg,
                "{}: JWKS unreachable",
                label
            );
            ApiError::with_error_code(
                axum::http::StatusCode::SERVICE_UNAVAILABLE,
                "upstream_error",
                "Upstream service unavailable",
            )
        }
        other => {
            tracing::error!(
                realm_id = %realm_id,
                provider = %provider,
                error = %other,
                "Unexpected error verifying {}",
                label
            );
            ApiError::internal("Internal server error".to_string())
        }
    }
}

async fn realm_public_origin_for_oauth(
    state: &AppState,
    realm_id: &str,
) -> Result<String, AuthError> {
    let row = sqlx::query_as::<_, (String,)>(
        "SELECT hostname FROM custom_domain_mapping
         WHERE realm_id = $1 AND enabled = true
         ORDER BY updated_at DESC
         LIMIT 1",
    )
    .bind(realm_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|e| {
        tracing::error!(
            realm_id = %realm_id,
            error = %e,
            "Failed to query custom-domain mapping for OAuth URL"
        );
        AuthError::InternalServerError("Failed to build public realm URL".to_string())
    })?;

    if let Some((hostname,)) = row {
        Ok(format!("https://{hostname}"))
    } else {
        Ok(state.public_base_url.trim_end_matches('/').to_string())
    }
}

/// Builds the browser login URL for completing a social-login second-factor challenge.
/// Uses the realm's active custom domain (`/auth/login`) when configured, otherwise the
/// primary origin (`/{realm_id}/auth/login`).
pub(crate) async fn build_oauth_2fa_login_redirect(
    state: &AppState,
    realm_id: &str,
    temp_token: &str,
    second_factors: &[String],
) -> Result<String, ApiError> {
    let base_url = herald_api_base::application::http::common::public_helper::realm_public_url(
        state,
        realm_id,
        "auth/login",
    )
    .await?;

    let mut url = Url::parse(&base_url)
        .map_err(|_| ApiError::internal("Invalid public base URL for 2FA redirect".to_string()))?;
    url.query_pairs_mut()
        .append_pair("tempToken", temp_token)
        .append_pair("secondFactors", &second_factors.join(","));
    Ok(url.into())
}

pub enum ProviderHandler {
    Google(GoogleOAuthProvider),
    GitHub(GitHubOAuthProvider),
    Facebook(FacebookOAuthProvider),
    Apple(AppleOAuthProvider),
    Discord(DiscordOAuthProvider),
    WeChat(WeChatOAuthProvider),
    WeChatMiniProgram(WeChatMiniProgramProvider),
}

impl ProviderHandler {
    fn from_str(s: &str) -> Result<Self, AuthError> {
        match s {
            "google" => Ok(ProviderHandler::Google(GoogleOAuthProvider)),
            "github" => Ok(ProviderHandler::GitHub(GitHubOAuthProvider)),
            "facebook" => Ok(ProviderHandler::Facebook(FacebookOAuthProvider)),
            "apple" => Ok(ProviderHandler::Apple(AppleOAuthProvider)),
            "discord" => Ok(ProviderHandler::Discord(DiscordOAuthProvider)),
            "wechat" => Ok(ProviderHandler::WeChat(WeChatOAuthProvider)),
            "wechat_miniprogram" => Ok(ProviderHandler::WeChatMiniProgram(
                WeChatMiniProgramProvider,
            )),
            _ => Err(AuthError::BadRequest(format!(
                "Unsupported provider: {}",
                s
            ))),
        }
    }

    fn get_auth_url(&self, state_token: &str, config: &OAuthConfig) -> Result<String, AuthError> {
        match self {
            ProviderHandler::Google(p) => p.get_auth_url(state_token, config).map_err(|e| {
                AuthError::InternalServerError(format!("Failed to generate auth URL: {}", e))
            }),
            ProviderHandler::GitHub(p) => p.get_auth_url(state_token, config).map_err(|e| {
                AuthError::InternalServerError(format!("Failed to generate auth URL: {}", e))
            }),
            ProviderHandler::Facebook(p) => p.get_auth_url(state_token, config).map_err(|e| {
                AuthError::InternalServerError(format!("Failed to generate auth URL: {}", e))
            }),
            ProviderHandler::Apple(p) => p.get_auth_url(state_token, config).map_err(|e| {
                AuthError::InternalServerError(format!("Failed to generate auth URL: {}", e))
            }),
            ProviderHandler::Discord(p) => p.get_auth_url(state_token, config).map_err(|e| {
                AuthError::InternalServerError(format!("Failed to generate auth URL: {}", e))
            }),
            ProviderHandler::WeChat(p) => p.get_auth_url(state_token, config).map_err(|e| {
                AuthError::InternalServerError(format!("Failed to generate auth URL: {}", e))
            }),
            ProviderHandler::WeChatMiniProgram(_) => Err(AuthError::BadRequest(
                "WeChat Mini Program does not use authorization URL".to_string(),
            )),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct JwtClaims {
    sub: String, // user_id
    realm_id: String,
    exp: i64,
    iat: i64,
}

pub async fn generate_oauth_auth_url(
    state: &AppState,
    realm_id: String,
    provider_type: String,
    client_id: String,
    redirect_uri: Option<String>,
    downstream_state: Option<String>,
) -> Result<(String, String), AuthError> {
    let config = state
        .service
        .oauth_config_service()
        .list_enabled_providers(&realm_id)
        .await
        .map_err(|e| {
            AuthError::InternalServerError(format!("Failed to list OAuth providers: {}", e))
        })?
        .into_iter()
        .find(|c| c.provider_type.as_str() == provider_type)
        .ok_or_else(|| {
            AuthError::NotFound("OAuth Provider not configured or disabled".to_string())
        })?;

    if client_id.is_empty() || client_id.len() > 64 {
        return Err(AuthError::BadRequest(
            "Invalid client_id length".to_string(),
        ));
    }

    if let Some(ref downstream_state) = downstream_state {
        validate_downstream_state_reference(state, &realm_id, downstream_state).await?;
    }

    // Validate the optional redirect_uri override BEFORE writing state to Redis so
    // rejected requests never persist entries in the cache.
    // The optional redirect_uri override must be EXACTLY the canonical callback URL: any other
    // value is a caller-chosen target persisted in the one-time flow state and reused for both
    // the provider authorize URL and the token exchange — an open-redirect / code-interception primitive.
    let public_origin = realm_public_origin_for_oauth(state, &realm_id).await?;
    let canonical_redirect = format!(
        "{}/api/oauth/{}/{}/callback",
        public_origin, realm_id, provider_type
    );
    let redirect_uri_value = match redirect_uri {
        Some(ref uri) if *uri == canonical_redirect => uri.clone(),
        Some(uri) => {
            tracing::warn!(
                realm_id = %realm_id,
                provider = %provider_type,
                redirect_uri = %uri,
                "OAuth login redirect_uri override does not match the canonical callback; rejecting"
            );
            return Err(AuthError::BadRequest(
                "redirect_uri must match the canonical OAuth callback URL".to_string(),
            ));
        }
        None => canonical_redirect,
    };

    let state_token = Uuid::now_v7().to_string();

    let state_data = OAuthStateData {
        realm_id: realm_id.clone(),
        client_id,
        provider_type: provider_type.clone(),
        redirect_uri,
        downstream_state,
        created_at: chrono::Utc::now().timestamp(),
    };

    let state_json = serde_json::to_string(&state_data)
        .map_err(|e| AuthError::InternalServerError(format!("Failed to serialize state: {}", e)))?;

    state
        .cache
        .set_ex(
            &format!("oauth:state:{}", state_token),
            state_json.into_bytes(),
            OAUTH_STATE_TTL_SECONDS,
        )
        .await
        .map_err(|e| AuthError::InternalServerError(format!("Failed to store state: {}", e)))?;

    let oauth_config = OAuthConfig {
        client_id: config.client_id.clone(),
        client_secret: config.client_secret.clone(),
        redirect_uri: redirect_uri_value,
        scopes: config.scopes.clone(),
    };

    let provider = ProviderHandler::from_str(&provider_type)?;
    let auth_url = provider.get_auth_url(&state_token, &oauth_config)?;

    Ok((auth_url, state_token))
}

async fn validate_downstream_state_reference(
    state: &AppState,
    realm_id: &str,
    downstream_state: &str,
) -> Result<(), AuthError> {
    let state_json: Option<String> = state
        .cache
        .get(&format!("oauth:state:{downstream_state}"))
        .await
        .map_err(|e| {
            AuthError::InternalServerError(format!("Failed to read downstream state: {e}"))
        })?;
    let state_json = state_json
        .ok_or_else(|| AuthError::BadRequest("Invalid or expired downstream state".to_string()))?;
    let downstream: DownstreamAuthorizationState = serde_json::from_str(&state_json)
        .map_err(|_| AuthError::BadRequest("Invalid downstream authorization state".to_string()))?;

    if downstream.realm_id != realm_id {
        return Err(AuthError::BadRequest(
            "Downstream state realm mismatch".to_string(),
        ));
    }
    if downstream.client_id.is_empty()
        || downstream.redirect_uri.is_empty()
        || downstream.code_challenge.is_empty()
    {
        return Err(AuthError::BadRequest(
            "Incomplete downstream authorization state".to_string(),
        ));
    }

    Ok(())
}

/// Validate state token from Redis
///
/// # Arguments
/// * `cache` - Cache backend (Redis or in-process memory)
/// * `state_token` - State token to validate
///
/// # Returns
/// * OAuthStateData if valid
async fn validate_state_token(
    cache: &CacheBackend,
    state_token: &str,
) -> Result<OAuthStateData, AuthError> {
    // Get and delete state token (one-time use; atomic on both backends)
    let state_json: Option<String> = cache
        .get_del(&format!("oauth:state:{}", state_token))
        .await
        .map_err(|e| {
            if e.to_string().contains("not found") || e.to_string().contains("nil") {
                AuthError::BadRequest("Invalid or expired state token".to_string())
            } else {
                AuthError::InternalServerError(format!("Failed to validate state: {}", e))
            }
        })?
        .and_then(|bytes| String::from_utf8(bytes).ok());

    let state_json = state_json
        .ok_or_else(|| AuthError::BadRequest("Invalid or expired state token".to_string()))?;

    let state_data: OAuthStateData = serde_json::from_str(&state_json).map_err(|e| {
        AuthError::InternalServerError(format!("Failed to parse state data: {}", e))
    })?;

    let now = chrono::Utc::now().timestamp();
    if now.saturating_sub(state_data.created_at) > OAUTH_STATE_VALIDATION_TIMEOUT_SECONDS {
        return Err(AuthError::BadRequest("State token expired".to_string()));
    }

    Ok(state_data)
}

pub async fn exchange_code_for_user_info(
    provider_type: &str,
    code: String,
    config: OAuthConfig,
) -> Result<OAuthUserInfo, AuthError> {
    let provider = ProviderHandler::from_str(provider_type)?;

    let http_client =
        herald_core::infrastructure::oauth::ReqwestHttpClient::new().map_err(|e| {
            AuthError::InternalServerError(format!("Failed to create HTTP client: {}", e))
        })?;

    let user_info = match provider {
        ProviderHandler::Google(p) => p
            .exchange_code_and_get_user(code, &config, &http_client)
            .await
            .map_err(|e| {
                AuthError::InternalServerError(format!("Failed to get user info: {}", e))
            })?,
        ProviderHandler::GitHub(p) => p
            .exchange_code_and_get_user(code, &config, &http_client)
            .await
            .map_err(|e| {
                AuthError::InternalServerError(format!("Failed to get user info: {}", e))
            })?,
        ProviderHandler::Facebook(p) => p
            .exchange_code_and_get_user(code, &config, &http_client)
            .await
            .map_err(|e| {
                AuthError::InternalServerError(format!("Failed to get user info: {}", e))
            })?,
        ProviderHandler::Apple(p) => p
            .exchange_code_and_get_user(code, &config, &http_client)
            .await
            .map_err(|e| {
                AuthError::InternalServerError(format!("Failed to get user info: {}", e))
            })?,
        // BadRequest keeps its message: the Discord provider emits it only for diagnosable
        // config errors (wrapping as 500 would make them opaque); everything else is
        // 5xx-sanitized like the sibling providers.
        ProviderHandler::Discord(p) => p
            .exchange_code_and_get_user(code, &config, &http_client)
            .await
            .map_err(|e| match e {
                herald_core::domain::common::entities::app_errors::CoreError::BadRequest(msg) => {
                    AuthError::BadRequest(msg)
                }
                _ => AuthError::InternalServerError(format!("Failed to get user info: {}", e)),
            })?,
        ProviderHandler::WeChat(p) => p
            .exchange_code_and_get_user(code, &config, &http_client)
            .await
            .map_err(|e| match e {
                herald_core::domain::common::entities::app_errors::CoreError::BadRequest(msg) => {
                    AuthError::Unauthorized(msg)
                }
                _ => AuthError::InternalServerError(format!("Failed to get user info: {}", e)),
            })?,
        ProviderHandler::WeChatMiniProgram(p) => p
            .exchange_code_and_get_user(code, &config, &http_client)
            .await
            .map_err(|e| match e {
                herald_core::domain::common::entities::app_errors::CoreError::BadRequest(msg) => {
                    AuthError::BadRequest(msg)
                }
                _ => AuthError::InternalServerError(format!("Failed to get user info: {}", e)),
            })?,
    };

    Ok(user_info)
}

/// Finds or creates a user from OAuth user info; `email` is normalized in place before matching.
pub async fn find_or_create_user(
    state: &AppState,
    realm_id: &str,
    mut user_info: OAuthUserInfo,
) -> Result<Uuid, AuthError> {
    // Normalize before ANY matching/creation (mirrors login/register/OTP): the account email
    // unique index is case-sensitive, so a mixed-case provider address would mint a shadow account.
    user_info.email = normalize_email(&user_info.email);

    // Matching strategy: union_id → open_id → email → create (Google sets union_id = None).
    if let Some(union_id) = &user_info.union_id {
        match state
            .service
            .oauth_provider_repository()
            .find_by_union_id(realm_id, union_id)
            .await
        {
            Ok(provider) => {
                tracing::info!("Found user via union_id: {}", union_id);
                if let Some(user_id) = provider.user_id {
                    ensure_oauth_provider_linked(state, realm_id, user_id, &user_info).await?;
                    return Ok(user_id);
                }
            }
            Err(herald_core::domain::common::entities::app_errors::CoreError::NotFound) => {
                tracing::debug!("No user found via union_id, trying open_id matching");
            }
            Err(e) => {
                return Err(AuthError::InternalServerError(format!(
                    "Failed to lookup user by union_id: {}",
                    e
                )));
            }
        }
    }

    let provider_open_id = user_info
        .open_id
        .as_deref()
        .unwrap_or(&user_info.provider_user_id);

    match state
        .service
        .oauth_provider_repository()
        .find_by_provider_and_open_id(realm_id, user_info.provider_type.as_str(), provider_open_id)
        .await
    {
        Ok(provider) => {
            if let Some(user_id) = provider.user_id {
                return Ok(user_id);
            }
        }
        Err(herald_core::domain::common::entities::app_errors::CoreError::NotFound) => {}
        Err(e) => {
            return Err(AuthError::InternalServerError(format!(
                "Failed to lookup oauth provider by open_id: {}",
                e
            )));
        }
    }

    let user_id = find_or_create_user_by_email(state, realm_id, &user_info).await?;
    ensure_oauth_provider_linked(state, realm_id, user_id, &user_info).await?;
    Ok(user_id)
}

async fn ensure_oauth_provider_linked(
    state: &AppState,
    realm_id: &str,
    user_id: Uuid,
    user_info: &OAuthUserInfo,
) -> Result<(), AuthError> {
    use herald_core::domain::oauth::entities::{CreateOAuthProviderConfig, OAuthProvider};

    let provider_open_id = user_info
        .open_id
        .as_deref()
        .unwrap_or(&user_info.provider_user_id);

    match state
        .service
        .oauth_provider_repository()
        .find_by_provider_and_open_id(realm_id, user_info.provider_type.as_str(), provider_open_id)
        .await
    {
        Ok(provider) => {
            if provider.user_id != Some(user_id) {
                state
                    .service
                    .oauth_provider_repository()
                    .link_provider_to_user(user_id, provider.id)
                    .await
                    .map_err(|e| {
                        AuthError::InternalServerError(format!(
                            "Failed to link oauth provider: {}",
                            e
                        ))
                    })?;
            }
            Ok(())
        }
        Err(herald_core::domain::common::entities::app_errors::CoreError::NotFound) => {
            let provider = OAuthProvider::new(CreateOAuthProviderConfig {
                realm_id: realm_id.to_string(),
                provider_type: user_info.provider_type.clone(),
                open_id: provider_open_id.to_string(),
                union_id: user_info.union_id.clone(),
                email: Some(user_info.email.clone()),
                user_id: Some(user_id),
            });

            match state
                .service
                .oauth_provider_repository()
                .create_provider(provider)
                .await
            {
                Ok(_) => Ok(()),
                // The partial unique index allows one provider row per user+type. A WeChat
                // union_id match can arrive with a DIFFERENT open_id; the user is already linked
                // via the union row, so treat the duplicate as success instead of failing the login.
                Err(herald_core::domain::common::entities::app_errors::CoreError::Conflict(_)) => {
                    tracing::debug!(
                        realm_id = realm_id,
                        user_id = %user_id,
                        provider_type = %user_info.provider_type.as_str(),
                        "oauth provider link already exists for this user and type",
                    );
                    Ok(())
                }
                Err(e) => Err(AuthError::InternalServerError(format!(
                    "Failed to create oauth provider link: {}",
                    e
                ))),
            }
        }
        Err(e) => Err(AuthError::InternalServerError(format!(
            "Failed to lookup oauth provider: {}",
            e
        ))),
    }
}

/// Find or create user by email
///
/// Helper function for email-based user matching
async fn find_or_create_user_by_email(
    state: &AppState,
    realm_id: &str,
    user_info: &OAuthUserInfo,
) -> Result<Uuid, AuthError> {
    use herald_core::domain::user::value_objects::CreateUserRequest;

    match state
        .user_repository
        .get_user_by_email(realm_id, &user_info.email)
        .await
    {
        Ok(user) => {
            // Email linking grants access to an EXISTING account, so it requires a provider-verified
            // email (unverified = takeover by registering the victim's email upstream). Exception:
            // an exact placeholder derived from the signed subject, reclaiming only its own address.
            if !user_info.verified && !is_provider_owned_placeholder_email(user_info) {
                tracing::warn!(
                    realm_id = %realm_id,
                    provider = %user_info.provider_type.as_str(),
                    "Blocked OAuth login into existing account: provider email not verified"
                );
                return Err(AuthError::Forbidden(
                    "Provider email is not verified; cannot sign in to an existing account with it"
                        .to_string(),
                ));
            }
            // Existing-account-side proof: refuse automatic email-match linking into an account
            // created via self-service registration whose email was never verified, preventing
            // pre-squat account takeover where an attacker keeps a register-time password.
            if !is_provider_owned_placeholder_email(user_info) {
                let existing_verified = state
                    .user_repository
                    .is_email_verified(user.id)
                    .await
                    .map_err(|e| {
                        tracing::error!(realm_id = %realm_id, error = %e, "Failed to check existing account email verification status");
                        AuthError::InternalServerError(
                            "Failed to verify account email status".to_string(),
                        )
                    })?;
                if !existing_verified {
                    tracing::warn!(
                        realm_id = %realm_id,
                        provider = %user_info.provider_type.as_str(),
                        "Blocked OAuth email-match linking: existing account email is not verified"
                    );
                    return Err(AuthError::Forbidden(
                        "Existing account email is not verified; verify your email or sign in with your existing method first"
                            .to_string(),
                    ));
                }
            }
            Ok(user.id)
        }
        Err(herald_core::domain::common::entities::app_errors::CoreError::NotFound) => {
            // Facebook forces `verified=false` (Graph exposes no per-email
            // verification): signup continues on the subject-derived placeholder
            // instead of the real email. Other providers' unverified flags are
            // authoritative signals — they stay fail-closed (no-email placeholder
            // logins keep creating as before).
            let create_email = if !user_info.verified
                && !is_provider_owned_placeholder_email(user_info)
            {
                if user_info.provider_type == ProviderType::Facebook
                    && let Some(placeholder) = provider_owned_placeholder_email_of(user_info)
                {
                    tracing::info!(
                        realm_id = %realm_id,
                        provider = %user_info.provider_type.as_str(),
                        "OAuth auto-register continues on the subject-derived placeholder: provider email not verified"
                    );
                    // The recovery lookup normalizes; store the account key
                    // in that same form so subject case cannot break it.
                    normalize_email(&placeholder)
                } else {
                    tracing::warn!(
                        realm_id = %realm_id,
                        provider = %user_info.provider_type.as_str(),
                        "Blocked OAuth auto-register: provider email not verified"
                    );
                    return Err(AuthError::Forbidden(
                        "Provider email is not verified; cannot create an account with it"
                            .to_string(),
                    ));
                }
            } else {
                user_info.email.clone()
            };
            // Registration-disabled realms must not auto-provision accounts via OAuth (registration policy wins).
            let registration_enabled =
                is_registration_enabled(state, realm_id)
                    .await
                    .map_err(|_| {
                        AuthError::InternalServerError(
                            "Failed to query registration config".to_string(),
                        )
                    })?;
            if !registration_enabled {
                tracing::debug!(
                    realm_id = %realm_id,
                    "OAuth auto-register blocked: registration not enabled for realm"
                );
                return Err(AuthError::Conflict(
                    "Registration is not enabled for this realm".to_string(),
                ));
            }
            let domain_allowed = herald_api_base::application::http::auth::util::is_registration_email_domain_allowed(
                state,
                realm_id,
                &create_email,
            )
            .await
            .map_err(|_| {
                AuthError::InternalServerError(
                    "Failed to query registration domain allowlist".to_string(),
                )
            })?;
            if !domain_allowed {
                return Err(AuthError::Conflict(
                    "Email domain is not allowed for registration".to_string(),
                ));
            }
            // Disposable-domain blocklist; same response as the allowlist rejection — no new error surface.
            let disposable_blocked =
                herald_api_base::application::http::auth::util::is_registration_disposable_email_blocked(
                    state,
                    realm_id,
                    &create_email,
                )
                .await
                .map_err(|_| {
                    AuthError::InternalServerError(
                        "Failed to query registration disposable-domain config".to_string(),
                    )
                })?;
            if disposable_blocked {
                return Err(AuthError::Conflict(
                    "Email domain is not allowed for registration".to_string(),
                ));
            }

            let create_request = CreateUserRequest {
                realm_id: realm_id.to_string(),
                email: create_email,
                password: None, // OAuth users don't have passwords
                provider_ids: None,
            };

            let user = state
                .service
                .user_service()
                .create_user_without_identity_check(create_request)
                .await
                .map_err(|e| match e {
                    herald_core::domain::common::entities::app_errors::CoreError::Conflict(msg) => {
                        AuthError::Conflict(msg)
                    }
                    _ => AuthError::InternalServerError(format!("Failed to create user: {}", e)),
                })?;

            // First-login creation counts as registration for points (idempotent); grant failure must not fail the login.
            if let Err(e) = state
                .registration_service
                .handle_user_registration(user.id, realm_id)
                .await
            {
                tracing::error!(
                    realm_id = %realm_id,
                    user_id = %user.id,
                    error = %e,
                    "OAuth auto-register: failed to grant registration points"
                );
            }

            Ok(user.id)
        }
        Err(e) => Err(AuthError::InternalServerError(format!(
            "Failed to lookup user: {}",
            e
        ))),
    }
}

/// The deterministic placeholder form of a provider subject — the same shape the
/// no-email social logins mint. `None` when the provider defines no placeholder
/// suffix: unverified-email signup stays fail-closed for those providers.
fn provider_owned_placeholder_email_of(user_info: &OAuthUserInfo) -> Option<String> {
    let suffix = placeholder_email_suffix(&user_info.provider_type)?;
    // WeChat keys on the cross-app union_id (fallback open_id): each app under one open-platform
    // account gets a different open_id.
    let stable_subject = match user_info.provider_type {
        ProviderType::WeChat | ProviderType::WeChatMiniProgram => user_info
            .union_id
            .as_deref()
            .or(user_info.open_id.as_deref())
            .unwrap_or(&user_info.provider_user_id),
        _ => &user_info.provider_user_id,
    };
    Some(format!("{stable_subject}{suffix}"))
}

fn is_provider_owned_placeholder_email(user_info: &OAuthUserInfo) -> bool {
    // Shared suffix table with the Apple native/web and Facebook producers; WeChat infra
    // producers still mint `@wechat.placeholder` by literal — check them when changing values.
    // Both sides normalized: stable ids (e.g. WeChat openids) are case-sensitive mixed-case strings.
    match provider_owned_placeholder_email_of(user_info) {
        Some(expected) => normalize_email(&user_info.email) == normalize_email(&expected),
        None => false,
    }
}

pub fn generate_jwt_token(
    user_id: &str,
    realm_id: &str,
    jwt_secret: &str,
) -> Result<String, AuthError> {
    let now = chrono::Utc::now().timestamp();
    let exp = now.saturating_add(jwt_expiration_seconds()?);

    let claims = JwtClaims {
        sub: user_id.to_string(),
        realm_id: realm_id.to_string(),
        exp,
        iat: now,
    };

    let encoding_key = EncodingKey::from_secret(jwt_secret.as_ref())
        .map_err(|e| AuthError::InternalServerError(format!("Invalid JWT secret: {}", e)))?;

    encode(&Header::default(), &claims, &encoding_key)
        .map_err(|e| AuthError::InternalServerError(format!("Failed to generate JWT: {}", e)))
}

pub fn jwt_secret(state: &AppState) -> Result<&str, AuthError> {
    if state.jwt_secret.is_empty() {
        return Err(AuthError::InternalServerError(
            "JWT secret is not configured".to_string(),
        ));
    }
    Ok(&state.jwt_secret)
}

pub fn jwt_expiration_seconds() -> Result<i64, AuthError> {
    match std::env::var("JWT_EXPIRATION_SECONDS") {
        Ok(value) => value.parse::<i64>().map_err(|_| {
            AuthError::InternalServerError("JWT_EXPIRATION_SECONDS must be an integer".to_string())
        }),
        Err(_) => Ok(DEFAULT_JWT_EXPIRATION_SECONDS),
    }
}

#[tracing::instrument(
    // code (provider auth code) and state_token (CSRF) are both secrets; only the operation type is recorded.
    skip(state, realm_id, code, state_token),
    fields(db.operation = "oauth_callback")
)]
pub async fn handle_oauth_callback(
    state: &AppState,
    realm_id: String,
    provider_type: String,
    code: String,
    state_token: String,
) -> Result<OAuthCallbackResult, AuthError> {
    let state_data = validate_state_token(&state.cache, &state_token).await?;

    if state_data.realm_id != realm_id {
        return Err(AuthError::BadRequest("Realm mismatch".to_string()));
    }

    if state_data.provider_type != provider_type {
        return Err(AuthError::BadRequest("Provider mismatch".to_string()));
    }

    let config = state
        .service
        .oauth_config_service()
        .list_enabled_providers(&realm_id)
        .await
        .map_err(|e| {
            AuthError::InternalServerError(format!("Failed to list OAuth providers: {}", e))
        })?
        .into_iter()
        .find(|c| c.provider_type.as_str() == provider_type)
        .ok_or_else(|| AuthError::NotFound("OAuth provider not configured".to_string()))?;

    let redirect_uri = match state_data.redirect_uri {
        Some(uri) => uri,
        None => {
            let public_origin = realm_public_origin_for_oauth(state, &realm_id).await?;
            format!(
                "{}/api/oauth/{}/{}/callback",
                public_origin, realm_id, provider_type
            )
        }
    };

    let oauth_config = OAuthConfig {
        client_id: config.client_id.clone(),
        client_secret: config.client_secret.clone(),
        redirect_uri,
        scopes: config.scopes.clone(),
    };

    let user_info = exchange_code_for_user_info(&provider_type, code, oauth_config).await?;
    let user_id = find_or_create_user(state, &realm_id, user_info).await?;

    Ok(OAuthCallbackResult {
        user_id,
        client_id: state_data.client_id,
        downstream_state: state_data.downstream_state,
    })
}

/// Reads the pending downstream state WITHOUT consuming it; used when social login must
/// pause for a second-factor challenge so `verify_totp` / `verify_passkey` can atomically
/// consume `oauth:state:{downstream_state}` only after 2FA succeeds.
pub(crate) async fn peek_downstream_state(
    cache: &CacheBackend,
    downstream_state: &str,
) -> Result<Option<DownstreamAuthorizationState>, AuthError> {
    let state_json: Option<String> = cache
        .get(&format!("oauth:state:{downstream_state}"))
        .await
        .map_err(|e| {
            AuthError::InternalServerError(format!("Failed to read downstream state: {e}"))
        })?;
    let Some(state_json) = state_json else {
        return Ok(None);
    };
    let downstream: DownstreamAuthorizationState = serde_json::from_str(&state_json)
        .map_err(|_| AuthError::BadRequest("Invalid downstream authorization state".to_string()))?;
    Ok(Some(downstream))
}

/// Consumes the one-time downstream state (GETDEL); `Ok(None)` = missing/already used. The realm
/// check stays at call sites (success rejects a mismatch; the error path treats it as nothing to do).
async fn consume_downstream_state(
    cache: &CacheBackend,
    downstream_state: &str,
) -> Result<Option<DownstreamAuthorizationState>, AuthError> {
    let state_json: Option<String> = cache
        .get_del(&format!("oauth:state:{downstream_state}"))
        .await
        .map_err(|e| {
            AuthError::InternalServerError(format!("Failed to consume downstream state: {e}"))
        })?
        .and_then(|bytes| String::from_utf8(bytes).ok());
    let Some(state_json) = state_json else {
        return Ok(None);
    };
    let downstream: DownstreamAuthorizationState = serde_json::from_str(&state_json)
        .map_err(|_| AuthError::BadRequest("Invalid downstream authorization state".to_string()))?;
    Ok(Some(downstream))
}

pub async fn issue_downstream_authorization_code(
    state: &AppState,
    realm_id: &str,
    user_id: Uuid,
    downstream_state: &str,
) -> Result<String, AuthError> {
    let Some(downstream) = consume_downstream_state(&state.cache, downstream_state).await? else {
        return Err(AuthError::BadRequest(
            "Downstream state not found or already used; restart authorization".to_string(),
        ));
    };

    if downstream.realm_id != realm_id {
        return Err(AuthError::BadRequest(
            "Downstream state realm mismatch".to_string(),
        ));
    }
    if downstream.client_id.is_empty()
        || downstream.redirect_uri.is_empty()
        || downstream.code_challenge.is_empty()
    {
        return Err(AuthError::BadRequest(
            "Incomplete downstream authorization state".to_string(),
        ));
    }

    // Social entrances reach code-minting without the per-entrance MCP enablement re-check;
    // a disabled MCP client must not mint codes (the token exchange stays the backstop).
    if let Err(error) = herald_api_auth::oauth_oidc::ensure_mcp_client_still_enabled(
        state,
        realm_id,
        &downstream.client_id,
    )
    .await
    {
        // Not-enabled/disabled are 4xx flow outcomes; anything else is 5xx.
        return Err(match error.status() {
            axum::http::StatusCode::FORBIDDEN => AuthError::Forbidden(error.to_string()),
            axum::http::StatusCode::BAD_REQUEST => AuthError::BadRequest(error.to_string()),
            _ => AuthError::InternalServerError(error.to_string()),
        });
    }

    let auth_code = format!("ac_{}", Uuid::now_v7());
    let code_value = herald_api_auth::oauth_oidc::build_oauth_code_record(
        &downstream.code_challenge,
        &downstream.client_id,
        &downstream.redirect_uri,
        &user_id.to_string(),
        &downstream.realm_id,
        herald_api_auth::oauth_oidc::OptionalAuthorizeParams {
            scope: downstream.scope.as_deref(),
            nonce: downstream.nonce.as_deref(),
            resource: downstream.resource.as_deref(),
            client_name: downstream.client_name.as_deref(),
            auth_method: Some(herald_core::domain::authentication::AuthMethod::Oauth.as_str()),
        },
    );
    state
        .cache
        .set_ex(
            &format!("oauth:code:{auth_code}"),
            code_value.into_bytes(),
            // Same TTL as the credential entrances' codes: a shorter state-shaped TTL made
            // downstream-login codes expire twice as fast as every other code of the same kind.
            DEFAULT_OAUTH_CODE_TTL_SECONDS,
        )
        .await
        .map_err(|e| {
            AuthError::InternalServerError(format!("Failed to store authorization code: {e}"))
        })?;

    build_downstream_redirect_uri(
        &downstream.redirect_uri,
        ("code", &auth_code),
        downstream_state,
        downstream.iss.as_deref(),
    )
}

fn build_downstream_redirect_uri(
    redirect_uri: &str,
    result_pair: (&str, &str),
    downstream_state: &str,
    iss: Option<&str>,
) -> Result<String, AuthError> {
    let mut redirect_url = Url::parse(redirect_uri)
        .map_err(|_| AuthError::BadRequest("Invalid downstream redirect URI".to_string()))?;
    redirect_url
        .query_pairs_mut()
        .append_pair(result_pair.0, result_pair.1)
        .append_pair("state", downstream_state);
    // The downstream track consumes the issuer seeded into the state record (RFC 9207).
    herald_api_auth::oauth_oidc::append_iss(&mut redirect_url, iss);
    Ok(redirect_url.into())
}

/// Handles a provider error callback: consumes the one-time provider state and any pending
/// downstream transaction. With a pending downstream, returns the app redirect carrying
/// `error` + `state`; otherwise `None` (surface a friendly error). Missing or mismatched
/// state is not an error here — there is nothing left to protect.
pub async fn handle_oauth_callback_error(
    state: &AppState,
    realm_id: &str,
    provider_type: &str,
    state_token: Option<&str>,
    error: &str,
) -> Result<Option<String>, AuthError> {
    let Some(state_token) = state_token else {
        return Ok(None);
    };
    let Ok(state_data) = validate_state_token(&state.cache, state_token).await else {
        return Ok(None);
    };
    if state_data.realm_id != realm_id || state_data.provider_type != provider_type {
        return Ok(None);
    }
    let Some(downstream_state) = state_data.downstream_state else {
        return Ok(None);
    };

    let Some(downstream) = consume_downstream_state(&state.cache, &downstream_state).await? else {
        return Ok(None);
    };
    if downstream.realm_id != realm_id {
        return Ok(None);
    }

    build_downstream_redirect_uri(
        &downstream.redirect_uri,
        ("error", error),
        &downstream_state,
        downstream.iss.as_deref(),
    )
    .map(Some)
}

pub(crate) fn sha256_hex(input: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    use std::fmt::Write as _;
    let digest = Sha256::digest(input);
    let mut hex = String::with_capacity(digest.len().saturating_mul(2));
    for byte in digest {
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

#[cfg(test)]
mod downstream_redirect_tests {
    use super::*;

    #[test]
    fn preserves_existing_query_and_encodes_state_when_returning_to_client() {
        // Downstream URIs may already carry app query params; state is opaque client data that must survive exactly.
        let redirect = build_downstream_redirect_uri(
            "https://client.example/callback?source=herald",
            ("code", "ac_test"),
            "opaque state&value",
            None,
        )
        .expect("valid redirect URI");
        let parsed = Url::parse(&redirect).expect("generated redirect URI");
        let pairs: std::collections::HashMap<_, _> = parsed.query_pairs().into_owned().collect();

        assert_eq!(pairs.get("source").map(String::as_str), Some("herald"));
        assert_eq!(pairs.get("code").map(String::as_str), Some("ac_test"));
        assert_eq!(
            pairs.get("state").map(String::as_str),
            Some("opaque state&value")
        );
        // No issuer seeded → the parameter must not appear at all.
        assert!(!pairs.contains_key("iss"));
    }

    // RFC 9207 coverage must reach the social-downstream track.
    #[test]
    fn downstream_redirect_attaches_seeded_iss() {
        let redirect = build_downstream_redirect_uri(
            "https://client.example/callback",
            ("code", "ac_test"),
            "st",
            Some("https://herald.example/api/oauth/acme"),
        )
        .expect("valid redirect URI");
        let parsed = Url::parse(&redirect).expect("generated redirect URI");
        let pairs: std::collections::HashMap<_, _> = parsed.query_pairs().into_owned().collect();
        assert_eq!(
            pairs.get("iss").map(String::as_str),
            Some("https://herald.example/api/oauth/acme")
        );
    }

    #[test]
    fn legacy_broker_state_without_downstream_reference_remains_readable() {
        // Broker states created just before deployment must still complete as direct logins.
        let state: OAuthStateData = serde_json::from_str(
            r#"{"realm_id":"realm","client_id":"console","provider_type":"google","redirect_uri":null,"created_at":1}"#,
        )
        .expect("legacy state should deserialize");

        assert_eq!(state.downstream_state, None);
    }

    #[test]
    fn only_exact_provider_derived_placeholders_can_recover_unverified_links() {
        let mut apple = OAuthUserInfo {
            provider_type: ProviderType::Apple,
            provider_user_id: "apple-subject".to_string(),
            email: "apple-subject@apple.placeholder".to_string(),
            verified: false,
            avatar: None,
            name: None,
            union_id: None,
            open_id: Some("apple-subject".to_string()),
        };

        assert!(is_provider_owned_placeholder_email(&apple));
        apple.email = "victim@example.com".to_string();
        assert!(!is_provider_owned_placeholder_email(&apple));

        let wechat = OAuthUserInfo {
            provider_type: ProviderType::WeChat,
            provider_user_id: "openid".to_string(),
            email: "unionid@wechat.placeholder".to_string(),
            verified: false,
            avatar: None,
            name: None,
            union_id: Some("unionid".to_string()),
            open_id: Some("openid".to_string()),
        };
        assert!(is_provider_owned_placeholder_email(&wechat));

        // Facebook (email permission withheld): only its own {id}-derived placeholder may reclaim an unverified link.
        let mut facebook = OAuthUserInfo {
            provider_type: ProviderType::Facebook,
            provider_user_id: "fb-id".to_string(),
            email: "fb-id@facebook.placeholder".to_string(),
            verified: false,
            avatar: None,
            name: None,
            union_id: None,
            open_id: Some("fb-id".to_string()),
        };
        assert!(is_provider_owned_placeholder_email(&facebook));
        facebook.email = "other-id@facebook.placeholder".to_string();
        assert!(
            !is_provider_owned_placeholder_email(&facebook),
            "another subject's placeholder must not reclaim this login"
        );
    }

    #[test]
    fn unverified_signup_continues_on_the_subject_placeholder() {
        // Facebook delivers no per-email verification: the real email must never
        // become an account key, so first-time signup continues on the same
        // subject-derived placeholder the no-email path mints.
        let facebook = OAuthUserInfo {
            provider_type: ProviderType::Facebook,
            provider_user_id: "fb-id".to_string(),
            email: "fan@company.example".to_string(),
            verified: false,
            avatar: None,
            name: None,
            union_id: None,
            open_id: Some("fb-id".to_string()),
        };
        assert_eq!(
            provider_owned_placeholder_email_of(&facebook),
            Some("fb-id@facebook.placeholder".to_string())
        );

        // Providers without a placeholder form have no signup fallback — fail closed.
        let discord = OAuthUserInfo {
            provider_type: ProviderType::Discord,
            provider_user_id: "discord-id".to_string(),
            email: "user@example.com".to_string(),
            verified: false,
            avatar: None,
            name: None,
            union_id: None,
            open_id: Some("discord-id".to_string()),
        };
        assert_eq!(provider_owned_placeholder_email_of(&discord), None);
    }
}
