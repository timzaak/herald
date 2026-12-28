use crate::admin::admin_users::types::{ErrorResponse, UserCreateRequest, UserResponse};
use axum::{Extension, Json, extract::State, http::HeaderMap};
use herald_api_base::application::http::auth::util::{
    ClientIp, normalize_email, user_agent_from_headers,
};
use herald_api_base::application::http::common::auth_utils::AdminIdentity;
use herald_api_base::application::http::server::api_entities::{ApiError, ApiResult};
use herald_api_base::application::http::state::AppState;
use herald_api_base::application::http::valid::Valid;
use herald_core::domain::audit::AuditContext;
use herald_core::domain::authentication::Identity;
use herald_core::domain::user::AdminUserService;
use herald_core::domain::user::UserStatus;
use herald_core::domain::user::admin_dtos::CreateUserWithRolesRequest;
use herald_core::domain::user::admin_errors::UserAdminError;
use herald_core::domain::webhook_outbound::{
    OutboundEventData, OutboundEventInput, OutboundEventPublisher, OutboundEventType,
    RoleEventData, RoleEventSource,
};

#[utoipa::path(
    post,
    path = "/api/users",
    tag = "users",
    summary = "Create a new user",
    description = "Create a new user with email, password, and optional roles. Requires `users.manage` permission. Realm-admins can only assign the 'user' role unless they also have `roles.manage` permission.",
        request_body = UserCreateRequest,
    responses(
        (status = 201, description = "User created", body = UserResponse),
        (status = 400, description = "Bad request", body = ErrorResponse),
        (status = 403, description = "Forbidden - Insufficient permissions (requires users.manage) or realm boundary violation", body = ErrorResponse),
        (status = 409, description = "Conflict - Email already exists", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    ),
    security(("bearer_auth" = []))
)]
pub async fn create_user(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Valid(Json(payload)): Valid<Json<UserCreateRequest>>,
) -> Result<ApiResult<UserResponse>, ApiError> {
    let admin = AdminIdentity::require(identity, "user management")?;
    let realm_id = admin.realm_id().to_string();
    admin.require_permission(&state, "users", "manage").await?;

    tracing::info!(
        realm_id = %realm_id,
        current_user_id = %admin.user_id_string(),
        "Creating user"
    );

    // Normalize to lowercase to match login behavior
    let normalized_email = normalize_email(&payload.email);

    // Validator counts chars, not bytes; cap bytes so a multi-byte password
    // can't exceed bcrypt's 72-byte window and be silently truncated.
    if payload.password.len() < 8 || payload.password.len() > 100 {
        return Err(ApiError::bad_request("Password length invalid"));
    }

    // PRD users.md §2.1: admin writes cover enable/disable only.
    if let Some(status) = &payload.status
        && !matches!(status, UserStatus::Normal | UserStatus::Forbidden)
    {
        return Err(ApiError::bad_request("status must be normal or forbidden"));
    }

    let request = CreateUserWithRolesRequest {
        email: normalized_email.clone(),
        password: payload.password.clone(),
        nickname: payload.nickname.clone(),
        status: payload.status.map(i16::from).map(i32::from),
        role_ids: payload.role_ids.clone(),
    };

    let admin_user_service = &state.admin_user_service;
    let admin_user = admin_user_service
        .create_user_with_roles(
            admin.identity().clone(),
            AuditContext::admin(admin.identity(), ip, user_agent_from_headers(&headers)),
            &realm_id,
            request,
        )
        .await
        .map_err(|e| match e {
            UserAdminError::DuplicateEmail(email) => {
                tracing::debug!(
                    realm_id = %realm_id,
                    "User creation failed: email already exists"
                );
                // users.md §4.1: email conflict is a 409.
                ApiError::conflict(format!("Email already exists: {}", email))
            }
            UserAdminError::PermissionDenied(msg) => {
                tracing::warn!(
                    realm_id = %realm_id,
                    error = %msg,
                    "Permission denied for user creation"
                );
                ApiError::forbidden(msg)
            }
            UserAdminError::UserNotFound(id) => {
                tracing::error!(
                    realm_id = %realm_id,
                    user_id = %id,
                    "User not found after creation"
                );
                ApiError::not_found(format!("User not found: {}", id))
            }
            UserAdminError::RoleNotFound(id) => {
                tracing::error!(
                    realm_id = %realm_id,
                    role_id = %id,
                    "Role not found"
                );
                ApiError::bad_request(format!("Role not found: {}", id))
            }
            UserAdminError::InvalidRoleAssignment(msg) => {
                tracing::warn!(
                    realm_id = %realm_id,
                    error = %msg,
                    "Invalid role assignment"
                );
                ApiError::bad_request(format!("Invalid role assignment: {}", msg))
            }
            UserAdminError::DatabaseError(msg) => {
                tracing::error!(
                    realm_id = %realm_id,
                    error = %msg,
                    "Database error during user creation"
                );
                ApiError::internal(format!("Database error: {}", msg))
            }
            UserAdminError::InternalError(msg) => {
                tracing::error!(
                    realm_id = %realm_id,
                    error = %msg,
                    "Internal error during user creation"
                );
                ApiError::internal(msg)
            }
            // Unreachable in practice; listed to keep the match exhaustive.
            UserAdminError::UserDeleted(msg) => ApiError::conflict(msg),
            UserAdminError::InvalidOperation(msg) => ApiError::bad_request(msg),
            UserAdminError::DuplicatePhone(msg) => ApiError::conflict(msg),
        })?;

    let response = UserResponse {
        id: admin_user.id,
        realm_id: admin_user.realm_id,
        email: admin_user.email,
        nickname: admin_user.nickname,
        status: UserStatus::from(admin_user.status),
        phone_masked: None,
        created_at: admin_user.created_at,
        // Initial grants reported via the role events below.
        roles: Vec::new(),
    };

    tracing::info!(
        user_id = %admin_user.id,
        realm_id = %realm_id,
        "User created successfully"
    );

    // Post-commit best-effort outbound events (initial manual grants are role events too).
    let now = chrono::Utc::now();
    let mut outbound_events = vec![OutboundEventInput::user_event(
        realm_id.clone(),
        OutboundEventType::UserCreated,
        now,
        admin_user.id,
    )];
    for role_id in &payload.role_ids {
        outbound_events.push(OutboundEventInput {
            realm_id: realm_id.clone(),
            event_type: OutboundEventType::RoleGranted,
            occurred_at: now,
            data: OutboundEventData::Role(RoleEventData {
                user_id: admin_user.id,
                role_id: *role_id,
                role_name: None,
                source: RoleEventSource::Manual,
                expires_at: None,
            }),
        });
    }
    state.webhook_outbound.emit(outbound_events).await;

    Ok(ApiResult::created(response))
}
