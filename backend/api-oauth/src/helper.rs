// OAuth helper functions for login and callback handlers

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
use herald_core::infrastructure::oauth::providers::{
    apple::AppleOAuthProvider, discord::DiscordOAuthProvider, facebook::FacebookOAuthProvider,
    github::GitHubOAuthProvider, google::GoogleOAuthProvider, wechat::WeChatOAuthProvider,
    wechat_miniprogram::WeChatMiniProgramProvider,
};
use herald_core::infrastructure::redis::RedisConnectionManager;
use jsonwebtoken::{EncodingKey, Header, encode};
use redis::AsyncCommands;
use serde::{Deserialize, Serialize};
use url::Url;
use uuid::Uuid;

/// OAuth state data stored in Redis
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
struct DownstreamAuthorizationState {
    client_id: String,
    realm_id: String,
    redirect_uri: String,
    code_challenge: String,
    // serde(default): states seeded before the OIDC layer existed (or by
    // non-OIDC authorize requests) carry no scope/nonce/resource keys.
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    nonce: Option<String>,
    #[serde(default)]
    resource: Option<String>,
    // RFC 9207 issuer seeded by authorize. In-flight states from before
    // the field existed deserialize as None and omit the parameter.
    #[serde(default)]
    iss: Option<String>,
    // CIMD display name seeded by authorize (same ride-along as `iss`):
    // the social entrances reach this track without ever loading a
    // client_app row, so the code record's `client_name` can only come
    // from the state. In-flight states from before the field existed
    // deserialize as None.
    #[serde(default)]
    client_name: Option<String>,
}

pub struct OAuthCallbackResult {
    pub user_id: Uuid,
    pub client_id: String,
    /// Pending downstream authorization transaction, unconsumed. The callback
    /// handlers run the login consent gate / disabled check (see
    /// `callback::issue_downstream_authorization`) BEFORE the one-time state is
    /// consumed and a downstream code is issued.
    pub downstream_state: Option<String>,
}

/// Record `auth.login` for an OAuth-family login that produced a session or a
/// downstream authorization code. The api-auth credential entrances all record
/// this event; audit.md §2.1 covers "认证事件：用户登录、登出、登录失败" with
/// no entrance qualifier, so a social/device login minting the same browser
/// family must be visible in the audit log too (best-effort — never fails the
/// login). `method` identifies the entrance, e.g. `oauth.google`.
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

/// Record `auth.login_failed` for an OAuth-family login rejection.
/// `actor_id` carries the resolved user id when known, else "unknown".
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

/// Map an id_token verification failure (Apple native / Google One Tap) to
/// its HTTP error. Signature/issuer/audience/expiry validation failure
/// (BadRequest) is a real failed login attempt and is audited as
/// `auth.login_failed`; upstream/JWKS errors are infrastructure failures and
/// are not. `label` names the entrance in diagnostics (e.g. "Apple identity
/// token").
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

/// Provider handler enum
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

    /// Get authorization URL for this provider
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

/// JWT claims for session
#[derive(Debug, Clone, Serialize, Deserialize)]
struct JwtClaims {
    sub: String, // user_id
    realm_id: String,
    exp: i64,
    iat: i64,
}

/// Generate OAuth authorization URL
///
/// # Arguments
/// * `state` - AppState containing database and Redis connections
/// * `realm_id` - Realm ID
/// * `provider_type` - OAuth provider type (google, github, facebook, apple)
/// * `redirect_uri` - Optional redirect URI after login
///
/// # Returns
/// * (auth_url, state_token) - Authorization URL and state token
pub async fn generate_oauth_auth_url(
    state: &AppState,
    realm_id: String,
    provider_type: String,
    client_id: String,
    redirect_uri: Option<String>,
    downstream_state: Option<String>,
) -> Result<(String, String), AuthError> {
    // Get provider config from database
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

    if let Some(ref downstream_state) = downstream_state {
        validate_downstream_state_reference(state, &realm_id, downstream_state).await?;
    }

    // Generate state token (UUID v7)
    let state_token = Uuid::now_v7().to_string();

    // Store state data in Redis (5 minutes TTL)
    let state_data = OAuthStateData {
        realm_id: realm_id.clone(),
        client_id,
        provider_type: provider_type.clone(),
        redirect_uri: redirect_uri.clone(),
        downstream_state,
        created_at: chrono::Utc::now().timestamp(),
    };

    let state_json = serde_json::to_string(&state_data)
        .map_err(|e| AuthError::InternalServerError(format!("Failed to serialize state: {}", e)))?;

    let mut redis_conn: redis::aio::ConnectionManager =
        state.redis_manager.get().await.map_err(|e| {
            AuthError::InternalServerError(format!("Redis connection error: {}", e))
        })?;

    redis_conn
        .set_ex::<String, String, ()>(
            format!("oauth:state:{}", state_token),
            state_json,
            OAUTH_STATE_TTL_SECONDS,
        )
        .await
        .map_err(|e| AuthError::InternalServerError(format!("Failed to store state: {}", e)))?;

    // Build OAuth config for provider handler. The optional redirect_uri
    // override must be EXACTLY the canonical callback URL ({origin}/api/
    // oauth/{realmId}/{provider}/callback): the bundled frontend never sends
    // the parameter, so any other value is a caller-chosen redirect target
    // that would be persisted in the one-time flow state and reused for the
    // provider authorize URL and the token exchange — an open-redirect /
    // code-interception primitive against providers that accept
    // unregistered redirect URIs.
    let public_origin = realm_public_origin_for_oauth(state, &realm_id).await?;
    let canonical_redirect = format!(
        "{}/api/oauth/{}/{}/callback",
        public_origin, realm_id, provider_type
    );
    let redirect_uri_value = match redirect_uri {
        Some(uri) if uri == canonical_redirect => uri,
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

    let oauth_config = OAuthConfig {
        client_id: config.client_id.clone(),
        client_secret: config.client_secret.clone(),
        redirect_uri: redirect_uri_value,
        scopes: config.scopes.clone(),
    };

    // Get provider handler
    let provider = ProviderHandler::from_str(&provider_type)?;

    // Generate authorization URL
    let auth_url = provider.get_auth_url(&state_token, &oauth_config)?;

    Ok((auth_url, state_token))
}

async fn validate_downstream_state_reference(
    state: &AppState,
    realm_id: &str,
    downstream_state: &str,
) -> Result<(), AuthError> {
    let mut redis_conn: redis::aio::ConnectionManager = state
        .redis_manager
        .get()
        .await
        .map_err(|e| AuthError::InternalServerError(format!("Redis connection error: {e}")))?;
    let state_json: Option<String> = redis_conn
        .get(format!("oauth:state:{downstream_state}"))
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
/// * `redis_manager` - Redis connection manager
/// * `state_token` - State token to validate
///
/// # Returns
/// * OAuthStateData if valid
async fn validate_state_token(
    redis_manager: &RedisConnectionManager,
    state_token: &str,
) -> Result<OAuthStateData, AuthError> {
    let mut redis_conn: redis::aio::ConnectionManager = redis_manager
        .get()
        .await
        .map_err(|e| AuthError::InternalServerError(format!("Redis connection error: {}", e)))?;

    // Get and delete state token (one-time use)
    let state_json: Option<String> = redis_conn
        .get_del(format!("oauth:state:{}", state_token))
        .await
        .map_err(|e| {
            if e.to_string().contains("not found") || e.to_string().contains("nil") {
                AuthError::BadRequest("Invalid or expired state token".to_string())
            } else {
                AuthError::InternalServerError(format!("Failed to validate state: {}", e))
            }
        })?;

    let state_json = state_json
        .ok_or_else(|| AuthError::BadRequest("Invalid or expired state token".to_string()))?;

    let state_data: OAuthStateData = serde_json::from_str(&state_json).map_err(|e| {
        AuthError::InternalServerError(format!("Failed to parse state data: {}", e))
    })?;

    // Check expiration (5 minutes)
    let now = chrono::Utc::now().timestamp();
    if now.saturating_sub(state_data.created_at) > OAUTH_STATE_VALIDATION_TIMEOUT_SECONDS {
        return Err(AuthError::BadRequest("State token expired".to_string()));
    }

    Ok(state_data)
}

/// Exchange authorization code for user info
///
/// # Arguments
/// * `provider_type` - OAuth provider type
/// * `code` - Authorization code from OAuth provider
/// * `config` - OAuth provider config
///
/// # Returns
/// * OAuthUserInfo
pub async fn exchange_code_for_user_info(
    provider_type: &str,
    code: String,
    config: OAuthConfig,
) -> Result<OAuthUserInfo, AuthError> {
    let provider = ProviderHandler::from_str(provider_type)?;

    // Create HTTP client for OAuth providers
    let http_client =
        herald_core::infrastructure::oauth::ReqwestHttpClient::new().map_err(|e| {
            AuthError::InternalServerError(format!("Failed to create HTTP client: {}", e))
        })?;

    // Exchange code for user info using the provider handler
    // Note: The exchange_code_and_get_user method returns impl Future, so we need to use the provider directly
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
        // BadRequest keeps its message: the Discord provider emits it only
        // for diagnosable, self-healable config errors (e.g. a realm scope
        // list that dropped `email`) — wrapping those as InternalServerError
        // would turn them into an opaque 500. Everything else (token
        // exchange, upstream HTTP) already leaves the provider as
        // InternalServerError and is wrapped here so the 5xx message
        // sanitization applies, matching the sibling providers above.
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

/// Find or create user from OAuth user info
///
/// # Arguments
/// * `state` - AppState
/// * `realm_id` - Realm ID
/// * `user_info` - OAuth user info (email is normalized in place before any
///   matching/creation)
///
/// # Returns
/// * User ID
pub async fn find_or_create_user(
    state: &AppState,
    realm_id: &str,
    mut user_info: OAuthUserInfo,
) -> Result<Uuid, AuthError> {
    // Normalize the provider email (trim + lowercase) before ANY matching or
    // creation, mirroring login/register/OTP: the account email unique index
    // is case-sensitive, so a provider-supplied mixed-case address would
    // otherwise match nothing and mint a shadow account beside the existing
    // lowercase one.
    user_info.email = normalize_email(&user_info.email);

    // Four-level matching strategy: union_id -> open_id -> email -> create.
    // Google providers set union_id = None, so they effectively traverse
    // open_id -> email -> create.

    // Priority 1: Match by union_id if available (cross-app matching)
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

    // Priority 2: Match by open_id (direct provider matching)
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

    // Priority 3: Match by email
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
                // The (user_id, type) partial unique index allows exactly one
                // provider row per user and type. A WeChat union_id match can
                // arrive with a DIFFERENT open_id (each mini program / official
                // app under the same open platform account gets its own); the
                // user is already linked through this provider type via the
                // union row, so the link this call exists to guarantee is
                // already present — treat the duplicate as success instead of
                // failing the login with a 500.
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

    // Try to find user by email
    match state
        .user_repository
        .get_user_by_email(realm_id, &user_info.email)
        .await
    {
        Ok(user) => {
            // Email-based linking grants access to an EXISTING account, so it
            // must require a provider-verified email. Some providers hand out
            // addresses the user never confirmed (e.g. GitHub non-primary
            // emails); linking on those would let an attacker take over a
            // password account by registering the victim's email upstream.
            //
            // The one safe exception is an exact placeholder deterministically
            // derived from the signed provider subject. This repairs a partial
            // first-login where account creation committed but the provider
            // link failed: retrying the same signed identity may reclaim only
            // its own synthetic address, never an arbitrary account email.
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
            Ok(user.id)
        }
        Err(herald_core::domain::common::entities::app_errors::CoreError::NotFound) => {
            // Creating an account keyed by a provider-UNverified email is the
            // same defect class as linking one (email squatting + cross-
            // principal sharing once the real owner shows up) — the address
            // was never confirmed by the provider. Same gate and same
            // placeholder exception as the existing-account arm above, so all
            // entrances (Apple native, Apple web redirect, provider callback)
            // close together.
            if !user_info.verified && !is_provider_owned_placeholder_email(user_info) {
                tracing::warn!(
                    realm_id = %realm_id,
                    provider = %user_info.provider_type.as_str(),
                    "Blocked OAuth auto-register: provider email not verified"
                );
                return Err(AuthError::Forbidden(
                    "Provider email is not verified; cannot create an account with it".to_string(),
                ));
            }
            // Account creation is gated by the realm's registration policy.
            // Registration-disabled realms must not auto-provision accounts via
            // OAuth (mirrors the gate in email-otp/register handlers; PRD:
            // 注册政策优先 — auto-register must not bypass realm policy).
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
                &user_info.email,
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
            // Bundled disposable-domain blocklist (registration/
            // block_disposable_domains toggle), same response as the allowlist
            // rejection — no new error surface for OAuth clients.
            let disposable_blocked =
                herald_api_base::application::http::auth::util::is_registration_disposable_email_blocked(
                    state,
                    realm_id,
                    &user_info.email,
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

            // User not found, create new user
            let create_request = CreateUserRequest {
                realm_id: realm_id.to_string(),
                email: user_info.email.clone(),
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

            // First-login account creation is a registration for points
            // purposes (mirrors register.rs; idempotent on
            // `registration:{user_id}`), so a grant failure must not fail
            // the OAuth login.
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

fn is_provider_owned_placeholder_email(user_info: &OAuthUserInfo) -> bool {
    // Shared suffix table: this predicate and the Apple native/web and
    // Facebook producers resolve the same constants. The WeChat infra
    // producers still mint `@wechat.placeholder` by literal — until they
    // adopt the constant, changing these values must be checked against them.
    let Some(suffix) = placeholder_email_suffix(&user_info.provider_type) else {
        return false;
    };
    // The subject the placeholder was derived from: WeChat keys on the
    // cross-app union_id (falling back to open_id) because each app under one
    // open-platform account gets a different open_id.
    let stable_subject = match user_info.provider_type {
        ProviderType::WeChat | ProviderType::WeChatMiniProgram => user_info
            .union_id
            .as_deref()
            .or(user_info.open_id.as_deref())
            .unwrap_or(&user_info.provider_user_id),
        _ => &user_info.provider_user_id,
    };
    let expected = format!("{stable_subject}{suffix}");

    // Both sides normalized via the shared helper: the incoming email was
    // lowercased by find_or_create_user, and stable ids (e.g. WeChat openids)
    // are themselves case-sensitive mixed-case strings.
    normalize_email(&user_info.email) == normalize_email(&expected)
}

/// Generate JWT session token
///
/// # Arguments
/// * `user_id` - User ID
/// * `realm_id` - Realm ID
/// * `jwt_secret` - JWT secret key
///
/// # Returns
/// * JWT token string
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

    encode(
        &Header::default(),
        &claims,
        &EncodingKey::from_secret(jwt_secret.as_ref()),
    )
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

/// Handle OAuth callback
///
/// # Arguments
/// * `state` - AppState
/// * `realm_id` - Realm ID
/// * `provider_type` - OAuth provider type
/// * `code` - Authorization code
/// * `state_token` - State token from query params
///
/// # Returns
/// * (user_id, jwt_token)
#[tracing::instrument(
    // Governance: code is the provider authorization code,
    // state_token is the CSRF state — both secrets. state holds handles;
    // realm_id conservatively skipped. Only the operation type is recorded.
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
    // Validate state token
    let state_data = validate_state_token(&state.redis_manager, &state_token).await?;

    // Verify realm_id matches
    if state_data.realm_id != realm_id {
        return Err(AuthError::BadRequest("Realm mismatch".to_string()));
    }

    // Verify provider_type matches
    if state_data.provider_type != provider_type {
        return Err(AuthError::BadRequest("Provider mismatch".to_string()));
    }

    // Get provider config from database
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

    // Build OAuth config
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

    // Exchange code for user info
    let user_info = exchange_code_for_user_info(&provider_type, code, oauth_config).await?;

    // Find or create user
    let user_id = find_or_create_user(state, &realm_id, user_info).await?;

    Ok(OAuthCallbackResult {
        user_id,
        client_id: state_data.client_id,
        downstream_state: state_data.downstream_state,
    })
}

/// Consume the one-time downstream authorization state (`GETDEL`) and decode
/// it. `Ok(None)` means the state was missing or already used. The realm
/// binding check stays at the call sites: the success path rejects a
/// mismatch, the error path treats it as "nothing left to do".
async fn consume_downstream_state(
    redis_conn: &mut redis::aio::ConnectionManager,
    downstream_state: &str,
) -> Result<Option<DownstreamAuthorizationState>, AuthError> {
    let state_json: Option<String> = redis_conn
        .get_del(format!("oauth:state:{downstream_state}"))
        .await
        .map_err(|e| {
            AuthError::InternalServerError(format!("Failed to consume downstream state: {e}"))
        })?;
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
    let mut redis_conn: redis::aio::ConnectionManager = state
        .redis_manager
        .get()
        .await
        .map_err(|e| AuthError::InternalServerError(format!("Redis connection error: {e}")))?;
    let Some(downstream) = consume_downstream_state(&mut redis_conn, downstream_state).await?
    else {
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

    // The social entrances reach this shared code-minting point without the
    // per-entrance MCP enablement re-check the four credential entrances
    // run; a disabled MCP client must not mint codes from in-flight flows
    // (the token exchange stays the authoritative backstop).
    if let Err(error) = herald_api_auth::oauth_oidc::ensure_mcp_client_still_enabled(
        state,
        realm_id,
        &downstream.client_id,
    )
    .await
    {
        // Preserve the guard's semantics across the error-type boundary:
        // not-enabled/disabled are 4xx flow outcomes, anything else is 5xx.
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
        },
    );
    redis_conn
        .set_ex::<String, String, ()>(
            format!("oauth:code:{auth_code}"),
            code_value,
            // The same /token endpoint consumes codes written by the
            // password/TOTP/passkey entrances with this TTL; a shorter
            // state-shaped TTL here made downstream-login codes expire twice
            // as fast as every other code of the same kind.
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
    // RFC 9207: the social/One Tap/Apple Native downstream track consumes
    // the issuer the authorize flow seeded into the state record.
    herald_api_auth::oauth_oidc::append_iss(&mut redirect_url, iss);
    Ok(redirect_url.into())
}

/// Handle a provider callback that carries `error` (e.g. `access_denied` after
/// the user denied consent) instead of an authorization `code`.
///
/// The login can never complete through this state again — no code will be
/// exchanged — so the one-time provider-flow state and any pending downstream
/// transaction are both consumed. When a downstream authorization was pending,
/// the caller receives the app redirect URI carrying `error` + `state`
/// (standard OAuth error propagation, mirroring the success redirect's
/// shape); otherwise `None` tells the caller to surface a friendly error to
/// the user directly. A missing/expired/mismatched state is not an error
/// here: there is nothing left to protect, the user still gets the denial
/// message.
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
    let Ok(state_data) = validate_state_token(&state.redis_manager, state_token).await else {
        return Ok(None);
    };
    if state_data.realm_id != realm_id || state_data.provider_type != provider_type {
        return Ok(None);
    }
    let Some(downstream_state) = state_data.downstream_state else {
        return Ok(None);
    };

    let mut redis_conn: redis::aio::ConnectionManager =
        state.redis_manager.get().await.map_err(|e| {
            AuthError::InternalServerError(format!("Redis connection error: {}", e))
        })?;
    let Some(downstream) = consume_downstream_state(&mut redis_conn, &downstream_state).await?
    else {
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

#[cfg(test)]
mod downstream_redirect_tests {
    use super::*;

    #[test]
    fn preserves_existing_query_and_encodes_state_when_returning_to_client() {
        // WHY: downstream redirect URIs may already contain application query
        // parameters, and state is opaque client data that must survive exactly.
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

    // WHY: RFC 9207 coverage must reach the social-downstream track —
    // a seeded `iss` rides every redirect built from the state record.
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
        // WHY: broker states created just before deployment must still complete
        // as direct Herald logins after the optional field is introduced.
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

        // Facebook (email permission withheld): only its own {id}-derived
        // placeholder may reclaim an unverified link.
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
}
