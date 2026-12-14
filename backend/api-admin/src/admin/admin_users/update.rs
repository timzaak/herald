use crate::admin::admin_users::types::{ErrorResponse, UserResponse, UserUpdateRequest};
use axum::{
    Extension, Json,
    extract::{Path, State},
    http::HeaderMap,
};
use axum_valid::Valid;
use herald_api_base::application::http::auth::util::{
    ClientIp, mask_phone, user_agent_from_headers,
};
use herald_api_base::application::http::common::auth_utils::AdminIdentity;
use herald_api_base::application::http::server::api_entities::{ApiError, ApiResult};
use herald_api_base::application::http::state::AppState;
use herald_core::domain::audit::AuditContext;
use herald_core::domain::authentication::Identity;
use herald_core::domain::user::UserStatus;
use herald_core::domain::user::{
    AdminUserService, admin_dtos::UpdateUserAdminRequest, admin_errors::UserAdminError,
};
use herald_core::domain::webhook_outbound::{
    OutboundEventInput, OutboundEventPublisher, OutboundEventType,
};
use uuid::Uuid;

/// Update user account
///
/// Updates user status or nickname. Email is read-only after creation. Requires "users.manage" permission.
#[utoipa::path(
    put,
    path = "/api/users/{userId}",
    tag = "users",
    summary = "Update a user",
    description = "Update user status or nickname. Email is read-only after creation. Requires `users.manage` permission.",
    params(
        ("userId" = Uuid, Path, description = "User ID")
    ),
    request_body = UserUpdateRequest,
    responses(
        (status = 200, description = "User updated", body = UserResponse),
        (status = 400, description = "Bad request", body = ErrorResponse),
        (status = 403, description = "Forbidden - Insufficient permissions (requires users.manage) or realm boundary violation", body = ErrorResponse),
        (status = 404, description = "User not found", body = ErrorResponse),
        (status = 409, description = "Conflict - User is deleted (anonymized terminal state) or email already exists", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    ),
    security(("bearer_auth" = []))
)]
pub async fn update_user(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path(target_user_id): Path<Uuid>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Valid(Json(payload)): Valid<Json<UserUpdateRequest>>,
) -> Result<ApiResult<UserResponse>, ApiError> {
    let admin = AdminIdentity::require(identity, "user management")?;
    let realm_id = admin.realm_id().to_string();
    admin.require_permission(&state, "users", "manage").await?;

    tracing::info!(
        realm_id = %realm_id,
        user_id = %target_user_id,
        "Updating user"
    );

    // PRD users.md §2.1: admin writes cover 启用/禁用 only — reject the
    // self-service and terminal states.
    if let Some(status) = &payload.status
        && !matches!(status, UserStatus::Normal | UserStatus::Forbidden)
    {
        return Err(ApiError::bad_request("status must be normal or forbidden"));
    }

    let disabling = payload.status == Some(UserStatus::Forbidden);
    let request = UpdateUserAdminRequest {
        nickname: payload.nickname,
        status: payload.status.map(i16::from).map(i32::from),
    };

    // Snapshot the pre-update status only when the request may flip a
    // disable — the outbound user.disabled event fires on the transition,
    // not on re-asserting an existing Forbidden state.
    let previous_status: Option<i16> = if disabling {
        sqlx::query_scalar("SELECT status FROM account WHERE id = $1 AND realm_id = $2")
            .bind(target_user_id)
            .bind(&realm_id)
            .fetch_optional(&state.pool)
            .await
            .map_err(|e| {
                tracing::error!("Failed to load user status for disable event: {e}");
                ApiError::internal("Failed to update user")
            })?
            .flatten()
    } else {
        None
    };

    // Get admin_user_service
    let admin_user_service = &state.admin_user_service;

    // Call service layer
    let admin_user = admin_user_service
        .update_user_admin(
            admin.identity().clone(),
            AuditContext::admin(admin.identity(), ip, user_agent_from_headers(&headers)),
            &realm_id,
            target_user_id,
            request,
        )
        .await
        .map_err(|e| match e {
            UserAdminError::DuplicateEmail(email) => {
                tracing::debug!(
                    realm_id = %realm_id,
                    user_id = %target_user_id,
                    "User update failed: email already exists"
                );
                ApiError::conflict(format!("Email already exists: {}", email))
            }
            UserAdminError::UserDeleted(_) => {
                tracing::warn!(
                    realm_id = %realm_id,
                    user_id = %target_user_id,
                    "User update rejected: target is Deleted (anonymized terminal state)"
                );
                ApiError::conflict("User is deleted (anonymized) and cannot be edited")
            }
            UserAdminError::PermissionDenied(msg) => {
                tracing::warn!(
                    "Policy check failed: realm_id={}, user_id={}, error={}",
                    realm_id,
                    target_user_id,
                    msg
                );
                ApiError::forbidden(msg)
            }
            UserAdminError::UserNotFound(id) => {
                tracing::debug!(
                    realm_id = %realm_id,
                    user_id = %target_user_id,
                    "User update failed: user not found"
                );
                ApiError::not_found(format!("User not found: {}", id))
            }
            UserAdminError::DatabaseError(msg) => {
                tracing::error!(
                    realm_id = %realm_id,
                    user_id = %target_user_id,
                    error = %msg,
                    "Failed to update user"
                );
                ApiError::internal(format!("Database error: {}", msg))
            }
            UserAdminError::InternalError(msg) => {
                tracing::error!(
                    realm_id = %realm_id,
                    user_id = %target_user_id,
                    error = %msg,
                    "Failed to update user"
                );
                ApiError::internal(msg)
            }
            _ => {
                tracing::error!(
                    realm_id = %realm_id,
                    user_id = %target_user_id,
                    "Unexpected error during user update"
                );
                ApiError::internal("Unexpected error")
            }
        })?;

    // Update touches no phone column, but the response must still reflect
    // the existing binding.
    let phone: Option<String> =
        sqlx::query_scalar("SELECT phone FROM account WHERE id = $1 AND realm_id = $2")
            .bind(target_user_id)
            .bind(&realm_id)
            .fetch_optional(&state.pool)
            .await
            .map_err(|e| {
                tracing::error!("Failed to fetch user phone for update response: {e}");
                ApiError::internal("Failed to update user")
            })?
            .flatten();

    let response = UserResponse {
        id: admin_user.id,
        realm_id: admin_user.realm_id,
        email: admin_user.email,
        nickname: admin_user.nickname,
        status: UserStatus::from(admin_user.status),
        phone_masked: phone.as_deref().and_then(mask_phone),
        created_at: admin_user.created_at,
        // Update never touches roles; the caller refetches the list for
        // display (roles is a list-endpoint concern).
        roles: Vec::new(),
    };

    tracing::info!(
        user_id = %admin_user.id,
        realm_id = %realm_id,
        "User updated successfully"
    );

    // Emit only on the actual Normal → Forbidden transition (post-commit,
    // best-effort — an event never blocks or rolls back the update).
    if disabling
        && UserStatus::from(admin_user.status) == UserStatus::Forbidden
        && previous_status != Some(i16::from(UserStatus::Forbidden))
    {
        state
            .webhook_outbound
            .emit(vec![OutboundEventInput::user_event(
                realm_id.clone(),
                OutboundEventType::UserDisabled,
                chrono::Utc::now(),
                admin_user.id,
            )])
            .await;
    }

    Ok(ApiResult::ok(response))
}
