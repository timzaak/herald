use axum::{
    Json,
    extract::{Extension, State},
};
use herald_api_base::application::http::valid::Valid;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;
use validator::Validate;

use crate::application::http::common::auth_utils::require_token_scope;
pub use crate::application::http::server::api_entities::ErrorResponse;
use crate::application::http::server::api_entities::{ApiError, ApiResult};
use crate::application::http::state::AppState;
use herald_api_auth::reauth::consume_reauth;
use herald_core::domain::authentication::{
    BrowserTokenService, CredentialScope, Identity, TargetOperation, TokenCredentialContext,
};
use herald_core::domain::security_constants::DEFAULT_BCRYPT_COST;
use herald_core::domain::user::UserStatus;
use herald_core::domain::user::entities::Profile;
use herald_core::domain::user::entities::User;
use herald_core::domain::user::ports::UserRepository;
use herald_core::infrastructure::user::repositories::PostgresUserRepository;

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct UserProfile {
    pub id: Uuid,
    pub email: String,
    pub nickname: Option<String>,
    /// Preferred BCP 47 tag for auth emails (e.g. `en`, `zh-CN`); null = follow
    /// Accept-Language. Written by the self-service locale endpoint.
    pub locale: Option<String>,
    pub status: UserStatus,
}

#[derive(Debug, Serialize, Deserialize, ToSchema, Validate)]
pub struct UpdateProfileRequest {
    #[validate(length(max = 50))]
    pub nickname: Option<String>,
}

pub(crate) fn parse_user_id(identity: &Identity) -> Result<Uuid, ApiError> {
    uuid::Uuid::parse_str(&identity.user_id()).map_err(|e| {
        tracing::error!("Invalid user_id format: {}", e);
        ApiError::internal("Invalid user_id format")
    })
}

pub(crate) fn profile_response(user: User, nickname: Option<String>) -> UserProfile {
    UserProfile {
        id: user.id,
        email: user.email,
        nickname,
        locale: user.locale,
        status: user.status,
    }
}

pub(crate) async fn resolve_nickname(
    repo: &PostgresUserRepository,
    user_id: Uuid,
    user: &User,
) -> Option<String> {
    match repo.get_profile(user_id).await {
        Ok(profile) => profile.nickname,
        Err(_) => user.nickname.clone(),
    }
}

/// Get current user profile
#[utoipa::path(
    get,
    path = "/api/user/profile",
    tag = "user",
    responses(
        (status = 200, description = "User profile", body = UserProfile),
        (status = 401, description = "Unauthorized", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    )
)]
pub async fn get_profile(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Extension(context): Extension<TokenCredentialContext>,
) -> Result<ApiResult<UserProfile>, ApiError> {
    require_token_scope(&identity, &context, CredentialScope::ProfileRead)?;

    let user_repo = PostgresUserRepository::new(state.db.clone());
    let user_id = parse_user_id(&identity)?;

    let user = user_repo.get_user_by_id(user_id).await.map_err(|e| {
        tracing::error!("Failed to get user profile: {}", e);
        ApiError::internal("Failed to get user profile")
    })?;
    let nickname = resolve_nickname(&user_repo, user_id, &user).await;

    Ok(ApiResult::ok(profile_response(user, nickname)))
}

/// Update current user profile
#[utoipa::path(
    put,
    path = "/api/user/profile",
    tag = "user",
    request_body = UpdateProfileRequest,
    responses(
        (status = 200, description = "Profile updated", body = UserProfile),
        (status = 400, description = "Bad request", body = ErrorResponse),
        (status = 401, description = "Unauthorized", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    )
)]
pub async fn update_profile(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Extension(context): Extension<TokenCredentialContext>,
    Valid(Json(payload)): Valid<Json<UpdateProfileRequest>>,
) -> Result<ApiResult<UserProfile>, ApiError> {
    require_token_scope(&identity, &context, CredentialScope::ProfileWriteNickname)?;

    let user_repo = PostgresUserRepository::new(state.db.clone());
    let user_id = parse_user_id(&identity)?;

    let mut updated_profile: Option<Profile> = None;
    if payload.nickname.is_some() {
        match user_repo
            .update_profile(user_id, payload.nickname.clone().map(Some))
            .await
        {
            Ok(profile) => updated_profile = Some(profile),
            Err(herald_core::domain::common::entities::app_errors::CoreError::NotFound) => {
                let now = chrono::Utc::now();
                let profile = Profile {
                    id: user_id,
                    realm_id: identity.realm_id(),
                    nickname: payload.nickname.clone(),
                    created_at: now,
                    updated_at: now,
                };
                updated_profile = Some(user_repo.create_profile(profile).await.map_err(|e| {
                    tracing::error!("Failed to create profile: {}", e);
                    ApiError::internal("Failed to create profile")
                })?);
            }
            Err(e) => {
                tracing::error!("Failed to update profile: {}", e);
                return Err(ApiError::internal("Failed to update profile".to_string()));
            }
        }
    }

    let user = user_repo.get_user_by_id(user_id).await.map_err(|e| {
        tracing::error!("Failed to fetch updated profile: {}", e);
        ApiError::internal("Failed to fetch updated profile")
    })?;

    let nickname = match updated_profile {
        Some(profile) => profile.nickname,
        None => resolve_nickname(&user_repo, user_id, &user).await,
    };

    Ok(ApiResult::ok(profile_response(user, nickname)))
}

/// Change password for current user
#[utoipa::path(
    post,
    path = "/api/user/change-password",
    tag = "user",
    operation_id = "change_user_password",
    request_body = ChangePasswordRequest,
    responses(
        (status = 200, description = "Password changed successfully", body = serde_json::Value),
        (status = 400, description = "Bad request", body = ErrorResponse),
        (status = 401, description = "Unauthorized", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    )
)]
pub async fn change_password(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Extension(context): Extension<TokenCredentialContext>,
    Valid(Json(payload)): Valid<Json<ChangePasswordRequest>>,
) -> Result<ApiResult<serde_json::Value>, ApiError> {
    require_token_scope(&identity, &context, CredentialScope::ChangePassword)?;

    // Byte-length gate before the single-use reauth ticket is consumed: the char-count
    // validator alone lets multi-byte passwords exceed bcrypt's 72-byte window, and an
    // invalid password must not burn the ticket.
    herald_core::domain::user::services::ensure_password_byte_length(&payload.new_pass)?;

    consume_reauth(
        &state,
        &identity,
        &context,
        &payload.reauth_token,
        TargetOperation::ChangePassword,
    )
    .await?;

    let user_repo = PostgresUserRepository::new(state.db.clone());

    let user_id = uuid::Uuid::parse_str(&identity.user_id()).map_err(|e| {
        tracing::error!("Invalid user_id format: {}", e);
        ApiError::internal("Invalid user_id format")
    })?;

    let new_password_hash = bcrypt::hash(&payload.new_pass, DEFAULT_BCRYPT_COST).map_err(|e| {
        tracing::error!("Failed to hash password: {}", e);
        ApiError::internal("Failed to hash password")
    })?;

    user_repo
        .change_password(&identity.realm_id(), user_id, new_password_hash)
        .await
        .map_err(|e| {
            tracing::error!("Failed to update password: {}", e);
            ApiError::internal("Failed to update password")
        })?;

    // Revoke every other session (the current one is preserved); best-effort —
    // the password is already changed, so a revocation failure must not block the response.
    let token_service = &state.browser_token_service;
    let current_family_id = context.family_id;
    match token_service.list_user_sessions(&identity.user_id()).await {
        Ok(sessions) => {
            for session in sessions {
                if session.family_id == current_family_id {
                    continue;
                }
                if let Err(e) = token_service.revoke_family(session.family_id).await {
                    tracing::warn!(
                        error = %e,
                        family_id = %session.family_id,
                        "change_password: failed to revoke other session"
                    );
                }
            }
        }
        Err(e) => {
            tracing::warn!(
                error = %e,
                "change_password: failed to list sessions for revocation"
            );
        }
    }

    Ok(ApiResult::ok(
        serde_json::json!({"message": "Password changed successfully"}),
    ))
}

#[derive(Debug, Serialize, Deserialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase")]
pub struct ChangePasswordRequest {
    pub reauth_token: String,
    #[validate(length(min = 8, max = 100))]
    pub new_pass: String,
}
