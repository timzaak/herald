use axum::{
    Extension, Json,
    extract::{Path, State},
};
use axum_valid::Valid;
use herald_api_base::application::http::common::auth_utils::AdminIdentity;
use herald_core::domain::authentication::Identity;
use uuid::Uuid;

use crate::admin::permission_definitions::types::{
    ErrorResponse, PermissionResponse, PermissionUpdateRequest,
};
use herald_api_base::application::http::server::api_entities::{ApiError, ApiResult};
use herald_api_base::application::http::state::AppState;
use herald_core::domain::audit::{AuditAction, AuditResult};
use herald_core::domain::authorization::PermissionService;

/// Update permission
#[utoipa::path(
    put,
    path = "/api/permission/define/{permissionDefinitionId}",
    tag = "permission-definitions",
    summary = "Update a permission",
    description = "Update permission definition. Built-in permissions cannot be modified. Requires `permissions.manage` permission.",
    params(
        ("permissionDefinitionId" = Uuid, Path, description = "Permission ID")
    ),
    request_body = PermissionUpdateRequest,
    responses(
        (status = 200, description = "Permission updated", body = PermissionResponse),
        (status = 400, description = "Bad request", body = ErrorResponse),
        (status = 403, description = "Forbidden - Insufficient permissions (requires permissions.manage) or attempting to modify built-in permission", body = ErrorResponse),
        (status = 404, description = "Permission not found", body = ErrorResponse),
        (status = 409, description = "Conflict - Cannot change resource/action of a permission assigned to roles", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    ),
    security(("bearer_auth" = []))
)]
pub async fn update_permission(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Extension(identity): Extension<Identity>,
    Valid(Json(payload)): Valid<Json<PermissionUpdateRequest>>,
) -> Result<ApiResult<PermissionResponse>, ApiError> {
    let admin = AdminIdentity::require(identity, "permission definitions")?;
    let realm_id = admin.realm_id().to_string();
    admin
        .require_permission(&state, "permissions", "manage")
        .await?;
    // 从 name 中解析 resource 和 action
    // 格式: "resource.action" (如 "users.manage")
    let parts: Vec<&str> = payload.name.split('.').collect();
    if parts.len() != 2 {
        super::record_permission_failure(
            &state,
            &admin,
            &realm_id,
            AuditAction::PermissionUpdate,
            (id.to_string(), None),
            "invalid_name_format",
        )
        .await;
        return Err(ApiError::bad_request(
            "Permission name must be in format 'resource.action' (e.g., 'users.manage')",
        ));
    }
    // Exactly two dot-separated parts (the len()==2 guard above).
    let (Some(resource), Some(action)) = (parts.first().copied(), parts.get(1).copied()) else {
        unreachable!("len()==2 is enforced above")
    };

    // Security: same wildcard guard as create (renaming an unassigned
    // definition to All/* would otherwise reopen what create refuses).
    if super::super::middleware::is_reserved_wildcard(resource, action) {
        super::record_permission_failure(
            &state,
            &admin,
            &realm_id,
            AuditAction::PermissionUpdate,
            (id.to_string(), None),
            "wildcard_permission",
        )
        .await;
        return Err(ApiError::forbidden("Cannot create privileged permissions"));
    }

    let Some(permission) = super::fetch_permission_definition(&state, id, &realm_id).await? else {
        super::record_permission_failure(
            &state,
            &admin,
            &realm_id,
            AuditAction::PermissionUpdate,
            (id.to_string(), None),
            "not_found",
        )
        .await;
        return Err(ApiError::not_found("Permission not found"));
    };

    if permission.is_builtin {
        super::record_permission_failure(
            &state,
            &admin,
            &realm_id,
            AuditAction::PermissionUpdate,
            (id.to_string(), Some(permission.name.clone())),
            "builtin_permission",
        )
        .await;
        return Err(ApiError::forbidden(
            "Cannot modify built-in permission definition",
        ));
    }

    // Security: same sensitive-name guard as create — renaming a definition
    // to `realm.manage` would otherwise recreate outside the admin realm
    // exactly what create refuses (permissions.md §4.1: sensitive permission
    // definitions are admin-realm-only).
    if payload.name != permission.name
        && let Err(e) = super::super::middleware::validate_sensitive_permission_creation(
            &payload.name,
            &realm_id,
        )
    {
        super::record_permission_failure(
            &state,
            &admin,
            &realm_id,
            AuditAction::PermissionUpdate,
            (id.to_string(), Some(permission.name.clone())),
            "sensitive_permission_outside_admin_realm",
        )
        .await;
        return Err(e);
    }

    // resource/action are mirrored into role_policies (runtime authorization)
    // and role_permissions (admin display), so changing them on an assigned
    // permission would leave runtime grants and the admin UI out of sync.
    // Mirror the delete path: refuse while the permission is referenced.
    if (resource, action) != (permission.resource.as_str(), permission.action.as_str())
        && super::permission_in_use(
            &state,
            id,
            &realm_id,
            &permission.resource,
            &permission.action,
        )
        .await?
    {
        super::record_permission_failure(
            &state,
            &admin,
            &realm_id,
            AuditAction::PermissionUpdate,
            (id.to_string(), Some(permission.name.clone())),
            "resource_action_in_use",
        )
        .await;
        return Err(ApiError::conflict(
            "Cannot change resource/action of a permission that is assigned to roles",
        ));
    }

    let row = sqlx::query_as::<_, PermissionResponse>(
        r#"
        UPDATE permissions
        SET name = $1, resource = $2, action = $3, description = $4, updated_at = CURRENT_TIMESTAMP
        WHERE id = $5 AND realm_id = $6
        RETURNING id, name, resource, action, description, realm_id, is_builtin
        "#,
    )
    .bind(&payload.name)
    .bind(resource)
    .bind(action)
    .bind(&payload.description)
    .bind(id)
    .bind(&realm_id)
    .fetch_optional(&state.pool)
    .await;

    let row = match row {
        Ok(row) => row,
        Err(e) => {
            tracing::error!("Failed to update permission: {e}");
            let is_duplicate = matches!(
                &e,
                sqlx::Error::Database(db_err) if db_err.code().as_deref() == Some("23505")
            );
            if is_duplicate {
                super::record_permission_failure(
                    &state,
                    &admin,
                    &realm_id,
                    AuditAction::PermissionUpdate,
                    (id.to_string(), Some(permission.name.clone())),
                    "duplicate_name",
                )
                .await;
                return Err(ApiError::bad_request(
                    "Permission name already exists in this realm",
                ));
            }
            return Err(ApiError::internal("Failed to update permission"));
        }
    };

    let row = match row {
        Some(row) => row,
        None => {
            super::record_permission_failure(
                &state,
                &admin,
                &realm_id,
                AuditAction::PermissionUpdate,
                (id.to_string(), None),
                "not_found_after_update",
            )
            .await;
            return Err(ApiError::not_found("Permission not found"));
        }
    };

    // Authorization caches are keyed by resource/action, so only a rename
    // (not a description-only edit) requires dropping cached results.
    if (row.resource.as_str(), row.action.as_str())
        != (permission.resource.as_str(), permission.action.as_str())
    {
        let _ = state
            .permission_checker
            .invalidate_realm_cache(&realm_id)
            .await;
    }

    // Record audit event (mirrors role-definitions update; permissions.md
    // [US-AU-005] requires permission-definition changes to be audited).
    super::record_permission_audit(
        &state,
        &admin,
        &realm_id,
        AuditAction::PermissionUpdate,
        (row.id.to_string(), Some(row.name.clone())),
        AuditResult::Success,
        Some(serde_json::json!({"name": row.name})),
    )
    .await;

    Ok(ApiResult::ok(row))
}
