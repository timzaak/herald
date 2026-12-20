use axum::{Extension, Json, extract::State};
use axum_valid::Valid;
use herald_api_base::application::http::common::auth_utils::AdminIdentity;
use herald_core::domain::authentication::Identity;

use crate::admin::permission_definitions::types::{
    ErrorResponse, PermissionCreateRequest, PermissionResponse,
};
use herald_api_base::application::http::server::api_entities::{ApiError, ApiResult};
use herald_api_base::application::http::state::AppState;
use herald_core::domain::audit::{AuditAction, AuditResult};

/// Create a new permission
#[utoipa::path(
    post,
    path = "/api/permission/define",
    tag = "permission-definitions",
    operation_id = "create_permission_definition",
    summary = "Create a new permission",
    description = "Create a new permission definition. Permission name must be in format 'resource.action' (e.g., 'users.manage'). Requires `permissions.manage` permission.",
        request_body = PermissionCreateRequest,
    responses(
        (status = 201, description = "Permission created", body = PermissionResponse),
        (status = 400, description = "Bad request", body = ErrorResponse),
        (status = 403, description = "Forbidden - Insufficient permissions (requires permissions.manage)", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    ),
    security(("bearer_auth" = []))
)]
pub async fn create_permission(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Valid(Json(payload)): Valid<Json<PermissionCreateRequest>>,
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
        record_permission_create_failure(
            &state,
            &admin,
            &realm_id,
            &payload.name,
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

    // 验证 resource 和 action 都不为空
    if resource.is_empty() || action.is_empty() {
        record_permission_create_failure(
            &state,
            &admin,
            &realm_id,
            &payload.name,
            "empty_resource_or_action",
        )
        .await;
        return Err(ApiError::bad_request(
            "Permission name must be in format 'resource.action' with both resource and action non-empty",
        ));
    }

    // Security: wildcard permissions are reserved for the platform.
    if super::super::middleware::is_reserved_wildcard(resource, action) {
        tracing::warn!(
            user_id = %admin.user_id_string(),
            realm_id = %realm_id,
            permission_name = %payload.name,
            "Attempted to create wildcard permission definition"
        );
        record_permission_create_failure(
            &state,
            &admin,
            &realm_id,
            &payload.name,
            "wildcard_permission",
        )
        .await;
        return Err(ApiError::forbidden("Cannot create privileged permissions"));
    }

    // Validate sensitive permissions can only be created in admin realm
    if let Err(e) =
        super::super::middleware::validate_sensitive_permission_creation(&payload.name, &realm_id)
    {
        record_permission_create_failure(
            &state,
            &admin,
            &realm_id,
            &payload.name,
            "sensitive_permission_outside_admin_realm",
        )
        .await;
        return Err(e);
    }

    let insert = sqlx::query_as::<_, PermissionResponse>(
        r#"
        INSERT INTO permissions (name, resource, action, description, realm_id, is_builtin)
        VALUES ($1, $2, $3, $4, $5, false)
        RETURNING id, name, resource, action, description, realm_id, is_builtin
        "#,
    )
    .bind(&payload.name)
    .bind(resource)
    .bind(action)
    .bind(&payload.description)
    .bind(&realm_id)
    .fetch_one(&state.pool)
    .await;

    let row = match insert {
        Ok(row) => row,
        Err(e) => {
            tracing::error!("Failed to create permission: {e}");
            let is_duplicate = matches!(
                &e,
                sqlx::Error::Database(db_err) if db_err.code().as_deref() == Some("23505")
            );
            if is_duplicate {
                record_permission_create_failure(
                    &state,
                    &admin,
                    &realm_id,
                    &payload.name,
                    "duplicate_name",
                )
                .await;
                return Err(ApiError::bad_request(
                    "Permission name already exists in this realm",
                ));
            }
            return Err(ApiError::internal("Failed to create permission"));
        }
    };

    // Record audit event (mirrors role-definitions create; permissions.md
    // [US-AU-005] requires permission-definition changes to be audited).
    super::record_permission_audit(
        &state,
        &admin,
        &realm_id,
        AuditAction::PermissionCreate,
        (row.id.to_string(), Some(row.name.clone())),
        AuditResult::Success,
        Some(serde_json::json!({"name": row.name})),
    )
    .await;

    Ok(ApiResult::created(row))
}

/// Record a failed permission-create attempt (audit.md requires failed
/// writes to be audited alongside successes). Best-effort, like the success
/// path above.
async fn record_permission_create_failure(
    state: &AppState,
    admin: &AdminIdentity,
    realm_id: &str,
    name: &str,
    reason: &str,
) {
    super::record_permission_failure(
        state,
        admin,
        realm_id,
        AuditAction::PermissionCreate,
        (name.to_string(), None),
        reason,
    )
    .await;
}
