use crate::admin::admin_users::types::{
    ErrorResponse, UpdateUserRolesRequest, UserRoleDetail, UserRolesResponse,
};
use axum::{
    Extension, Json,
    extract::{Path, State},
    http::HeaderMap,
};
use herald_api_base::application::http::common::auth_utils::AdminIdentity;
use herald_api_base::application::http::server::api_entities::{ApiError, ApiResult};
use herald_api_base::application::http::state::AppState;
use herald_api_base::application::http::valid::Valid;
use herald_core::domain::audit::{AuditAction, AuditResult, AuditTargetType};
use herald_core::domain::authentication::Identity;
use herald_core::domain::user::UserRoleRepository;
use herald_core::domain::user::admin_errors::UserAdminError;
use herald_core::domain::user::admin_ports::RoleAssignmentService;
use herald_core::domain::webhook_outbound::{
    OutboundEventData, OutboundEventInput, OutboundEventPublisher, OutboundEventType,
    RoleEventData, RoleEventSource,
};
use uuid::Uuid;

/// Shared by the write-path handlers below for consistent error shapes.
fn map_user_admin_error(e: UserAdminError) -> ApiError {
    match e {
        UserAdminError::PermissionDenied(msg) => ApiError::forbidden(msg),
        UserAdminError::UserNotFound(id) => ApiError::not_found(format!("User not found: {}", id)),
        UserAdminError::RoleNotFound(id) => {
            ApiError::bad_request(format!("Role not found: {}", id))
        }
        UserAdminError::InvalidRoleAssignment(msg) => {
            ApiError::bad_request(format!("Invalid role assignment: {}", msg))
        }
        UserAdminError::DatabaseError(msg) => {
            ApiError::internal(format!("Database error: {}", msg))
        }
        UserAdminError::InternalError(msg) => ApiError::internal(msg),
        _ => ApiError::internal("Unexpected error"),
    }
}

/// Get user roles
///
/// Returns the list of roles assigned to a specific user.
#[utoipa::path(
    get,
    path = "/api/users/{userId}/roles",
    tag = "users",
    operation_id = "adminGetUserRoles",
    params(
        ("userId" = Uuid, Path, description = "User ID")
    ),
    responses(
        (status = 200, description = "User roles", body = UserRolesResponse),
        (status = 401, description = "Unauthorized", body = ErrorResponse),
        (status = 404, description = "User not found", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    )
)]
pub async fn get_user_roles(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path(user_id): Path<Uuid>,
    _headers: HeaderMap,
) -> Result<ApiResult<UserRolesResponse>, ApiError> {
    let admin = AdminIdentity::require(identity, "user role management")?;
    let realm_id = admin.realm_id().to_string();
    admin.require_permission(&state, "users", "view").await?;

    let role_assignment_service = &state.role_assignment_service;

    let roles = role_assignment_service
        .get_user_roles(admin.identity().clone(), &realm_id, user_id)
        .await
        .map_err(|e| match e {
            UserAdminError::PermissionDenied(msg) => ApiError::forbidden(msg),
            UserAdminError::UserNotFound(id) => {
                ApiError::not_found(format!("User not found: {}", id))
            }
            UserAdminError::DatabaseError(msg) => {
                ApiError::internal(format!("Database error: {}", msg))
            }
            UserAdminError::InternalError(msg) => ApiError::internal(msg),
            _ => ApiError::internal("Unexpected error"),
        })?;

    let role_details: Vec<UserRoleDetail> = roles
        .into_iter()
        .map(|r| UserRoleDetail {
            id: r.id,
            name: r.name,
            description: r.description,
            source: r.source,
            source_id: r.source_id,
            expires_at: r.expires_at,
        })
        .collect();

    Ok(ApiResult::ok(UserRolesResponse {
        roles: role_details,
    }))
}

/// Update user roles
///
/// Updates the roles assigned to a user. Replaces all existing roles with the new list.
///
/// **Security constraints**:
/// - Realm-admin can only assign "user" role, not "realm-admin"
#[utoipa::path(
    put,
    path = "/api/users/{userId}/roles",
    tag = "users",
    params(
        ("userId" = Uuid, Path, description = "User ID")
    ),
    request_body = UpdateUserRolesRequest,
    responses(
        (status = 200, description = "Roles updated"),
        (status = 400, description = "Bad request", body = ErrorResponse),
        (status = 401, description = "Unauthorized", body = ErrorResponse),
        (status = 403, description = "Forbidden - cannot assign admin roles", body = ErrorResponse),
        (status = 404, description = "User not found", body = ErrorResponse),
        (status = 409, description = "Conflict - User is deleted (anonymized terminal state)", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    )
)]
pub async fn update_user_roles(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path(target_user_id): Path<Uuid>,
    _headers: HeaderMap,
    Valid(Json(payload)): Valid<Json<UpdateUserRolesRequest>>,
) -> Result<ApiResult<()>, ApiError> {
    let admin = AdminIdentity::require(identity, "user role management")?;
    let realm_id = admin.realm_id().to_string();
    admin.require_permission(&state, "roles", "manage").await?;

    // Deleted(3) terminal-state guard (users.md §4.2): role writes must not
    // mutate the anonymized tombstone.
    crate::admin::middleware::ensure_target_writable(
        &state.pool,
        &realm_id,
        target_user_id,
        "role update",
        false,
    )
    .await?;

    let role_assignment_service = &state.role_assignment_service;

    // Pre-read roles (with provenance) for diff-based events; via the repository
    // because the service getter would demand users.view on this roles.manage-only path.
    let before_roles = state
        .user_role_repository
        .get_user_roles(target_user_id)
        .await
        .map_err(map_user_admin_error)?
        .into_iter()
        .filter(|r| r.realm_id == realm_id)
        .collect::<Vec<_>>();

    if let Err(e) = role_assignment_service
        .assign_user_roles(
            admin.identity().clone(),
            &realm_id,
            target_user_id,
            payload.role_ids.clone(),
        )
        .await
    {
        crate::audit::record_rbac_audit(
            &state,
            &realm_id,
            admin.user_id_string(),
            admin.identity().as_user().map(|u| u.email.clone()),
            AuditTargetType::User,
            target_user_id.to_string(),
            AuditAction::RoleAssign,
            AuditResult::Failure,
            serde_json::json!({
                "role_ids": payload.role_ids,
                "operation": "replace",
                "reason": e.to_string(),
            }),
        )
        .await;
        return Err(map_user_admin_error(e));
    }

    // Added ids are manual grants from the replace; removed ids carry their pre-read source.
    let before_ids: std::collections::HashMap<Uuid, &str> = before_roles
        .iter()
        .map(|r| (r.id, r.source.as_str()))
        .collect();
    let after_set: std::collections::HashSet<Uuid> = payload.role_ids.iter().copied().collect();
    // replace only deletes manual rows; payment-held roles survive, so no
    // role.revoked for them — the entitlement survives the reassignment.
    let payment_held: std::collections::HashSet<Uuid> = before_roles
        .iter()
        .filter(|r| r.source == "payment")
        .map(|r| r.id)
        .collect();

    let mut outbound_events = Vec::new();
    let mut added_role_ids = Vec::new();
    let mut removed_role_ids = Vec::new();
    let now = chrono::Utc::now();
    for role_id in &after_set {
        if !before_ids.contains_key(role_id) {
            added_role_ids.push(*role_id);
            outbound_events.push(OutboundEventInput {
                realm_id: realm_id.clone(),
                event_type: OutboundEventType::RoleGranted,
                occurred_at: now,
                data: OutboundEventData::Role(RoleEventData {
                    user_id: target_user_id,
                    role_id: *role_id,
                    // Newly granted ids are absent from the pre-read set; fan-out resolves the name.
                    role_name: None,
                    source: RoleEventSource::Manual,
                    expires_at: None,
                }),
            });
        }
    }
    for (role_id, source) in &before_ids {
        if !after_set.contains(role_id) && !payment_held.contains(role_id) {
            removed_role_ids.push(*role_id);
            outbound_events.push(OutboundEventInput {
                realm_id: realm_id.clone(),
                event_type: OutboundEventType::RoleRevoked,
                occurred_at: now,
                data: OutboundEventData::Role(RoleEventData {
                    user_id: target_user_id,
                    role_id: *role_id,
                    role_name: None,
                    source: RoleEventSource::from_db_str(source),
                    expires_at: None,
                }),
            });
        }
    }
    if !outbound_events.is_empty() {
        state.webhook_outbound.emit(outbound_events).await;
    }

    // Audit output is observable (persisted rows + audit detail API); the ids were
    // collected by iterating HashSet/HashMap whose order is per-process random, so
    // pin a deterministic order before recording.
    added_role_ids.sort_unstable();
    removed_role_ids.sort_unstable();

    let actor_name = admin.identity().as_user().map(|u| u.email.clone());
    for (action, role_ids) in [
        (AuditAction::RoleAssign, &added_role_ids),
        (AuditAction::RoleUnassign, &removed_role_ids),
    ] {
        if role_ids.is_empty() {
            continue;
        }
        crate::audit::record_rbac_audit(
            &state,
            &realm_id,
            admin.user_id_string(),
            actor_name.clone(),
            AuditTargetType::User,
            target_user_id.to_string(),
            action,
            AuditResult::Success,
            serde_json::json!({
                "role_ids": role_ids,
                "operation": "replace",
            }),
        )
        .await;
    }

    Ok(ApiResult::ok(()))
}
