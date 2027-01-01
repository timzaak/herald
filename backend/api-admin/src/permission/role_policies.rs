use axum::{
    Extension,
    extract::{Path, State},
};
use herald_core::domain::audit::{AuditAction, AuditResult, AuditTargetType};
use herald_core::domain::authentication::Identity;
use sea_orm::{ActiveModelTrait, ActiveValue, ColumnTrait, EntityTrait, QueryFilter};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;
use validator::Validate;

use herald_api_base::application::http::common::auth_utils::AdminIdentity;
use herald_api_base::application::http::common::validation;
use herald_api_base::application::http::server::api_entities::{ApiError, ApiResult};
use herald_api_base::application::http::state::AppState;
use herald_core::domain::authorization::permission_service::PermissionService;
use herald_core::domain::authorization::policy_semantics::is_builtin_platform_resource;
use herald_core::domain::user::RolePolicyRepository;
use herald_core::entity::role_policies;

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PolicyResponse {
    pub id: Uuid,
    pub resource: String,
    pub action: String,
    pub realm_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RolePoliciesResponse {
    pub policies: Vec<PolicyResponse>,
}

pub use herald_api_base::application::http::server::api_entities::ErrorResponse;

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, Validate)]
pub struct AddPolicyRequest {
    #[validate(length(min = 1))]
    pub resource: String,
    #[validate(length(min = 1))]
    pub action: String,
}

/// Role lookup scoped to the admin session's realm (permissions.md §4.2):
/// cross-realm resources 404 rather than 403, so a scoped miss reads as missing.
async fn role_in_realm_or_404(
    db: &sea_orm::DatabaseConnection,
    role_id: Uuid,
    realm_id: &str,
) -> Result<herald_core::entity::roles::Model, ApiError> {
    herald_core::entity::roles::Entity::find()
        .filter(herald_core::entity::roles::Column::Id.eq(role_id))
        .filter(herald_core::entity::roles::Column::RealmId.eq(realm_id))
        .one(db)
        .await
        .map_err(|e| {
            tracing::error!(error = %e, role_id = %role_id, "Failed to query role");
            ApiError::internal("Failed to query role")
        })?
        .ok_or_else(|| ApiError::not_found("Role not found"))
}

/// Get role's policies
///
/// Returns all permission policies for a specific role
#[utoipa::path(
    get,
    path = "/api/permission/roles/{roleId}/policies",
    params(
        ("roleId" = Uuid, Path, description = "Role ID")
    ),
    responses(
        (status = 200, description = "Role policies retrieved successfully", body = RolePoliciesResponse),
        (status = 403, description = "Forbidden - Insufficient permissions", body = ErrorResponse),
        (status = 404, description = "Role not found", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    ),
    tag = "permission"
)]
pub async fn get_role_policies(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path(role_uuid): Path<Uuid>,
) -> Result<ApiResult<RolePoliciesResponse>, ApiError> {
    let admin = AdminIdentity::require(identity, "role policies")?;
    admin.require_permission(&state, "policies", "view").await?;
    let realm_id = admin.realm_id().to_string();

    // Realm is pinned by the admin session (§4.2); scoped lookup instead of
    // load-then-reject, whose 403/404 split leaked cross-realm role existence.
    role_in_realm_or_404(state.db.as_ref(), role_uuid, &realm_id).await?;

    let policies = role_policies::Entity::find()
        .filter(role_policies::Column::RoleId.eq(role_uuid))
        .all(state.db.as_ref())
        .await
        .map_err(|e| {
            tracing::error!(error = %e, role_id = %role_uuid, "Failed to query role policies");
            ApiError::internal("Failed to query role policies")
        })?;

    let policies: Vec<PolicyResponse> = policies
        .into_iter()
        .map(|p| PolicyResponse {
            id: p.id,
            resource: p.resource,
            action: p.action,
            realm_id: p.realm_id,
        })
        .collect();

    Ok(ApiResult::ok(RolePoliciesResponse { policies }))
}

/// Add policy to role
///
/// Adds a permission policy to a role
#[utoipa::path(
    post,
    path = "/api/permission/roles/{roleId}/policies",
    params(
        ("roleId" = Uuid, Path, description = "Role ID")
    ),
    request_body = AddPolicyRequest,
    responses(
        (status = 201, description = "Policy added successfully", body = PolicyResponse),
        (status = 400, description = "Bad request", body = ErrorResponse),
        (status = 403, description = "Forbidden - Insufficient permissions", body = ErrorResponse),
        (status = 404, description = "Role not found", body = ErrorResponse),
        (status = 409, description = "Policy already exists", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    ),
    tag = "permission"
)]
pub async fn add_policy_to_role(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path(role_id): Path<Uuid>,
    axum::Json(request): axum::Json<AddPolicyRequest>,
) -> Result<ApiResult<PolicyResponse>, ApiError> {
    if let Err(errors) = request.validate() {
        return Err(ApiError::bad_request(format!(
            "Invalid request: {}",
            errors
        )));
    }

    let admin = AdminIdentity::require(identity, "role policies")?;
    admin
        .require_permission(&state, "policies", "manage")
        .await?;
    let realm_id = admin.realm_id().to_string();

    let role = role_in_realm_or_404(state.db.as_ref(), role_id, &realm_id).await?;

    // Wildcard policies are reserved for the platform (shared guard; inert
    // while matches_policy is exact-match). Kept ahead of the self-hold guard
    // so wildcard attempts fail here with the dedicated warn signal.
    if crate::admin::middleware::is_reserved_wildcard(&request.resource, &request.action) {
        tracing::warn!(
            role_id = %role_id,
            realm_id = %realm_id,
            resource = %request.resource,
            action = %request.action,
            "Attempted to create privileged role policy"
        );
        record_role_policy_audit(
            &state,
            &admin,
            &realm_id,
            role_id,
            AuditAction::PermissionGrant,
            AuditResult::Failure,
            serde_json::json!({
                "resource": request.resource,
                "action": request.action,
                "reason": "reserved_wildcard",
            }),
        )
        .await;
        return Err(ApiError::forbidden("Cannot create privileged policies"));
    }

    // A delegated policies.manage holder must not attach a permission they
    // don't hold (sub-admin escalation). Builtin org-tier vocabulary attach
    // stays exempt (org-authorization.md §业务规则与状态, the authority).
    let is_builtin_org_tier = role.is_builtin
        && herald_core::domain::organization::BUILTIN_ORG_TIERS.contains(&role.name.as_str());
    let vocabulary_exempt = is_builtin_org_tier && !is_builtin_platform_resource(&request.resource);
    if !vocabulary_exempt
        && let Err(err) = crate::admin::middleware::require_grantor_self_hold(
            &state,
            &admin,
            &request.resource,
            &request.action,
        )
        .await
    {
        record_role_policy_audit(
            &state,
            &admin,
            &realm_id,
            role_id,
            AuditAction::PermissionGrant,
            AuditResult::Failure,
            serde_json::json!({
                "resource": request.resource,
                "action": request.action,
                "reason": "grantor_self_hold",
            }),
        )
        .await;
        return Err(err);
    }

    let policy = role_policies::ActiveModel {
        id: ActiveValue::Set(Uuid::now_v7()),
        realm_id: ActiveValue::Set(realm_id.clone()),
        role_id: ActiveValue::Set(role_id),
        resource: ActiveValue::Set(request.resource),
        action: ActiveValue::Set(request.action),
        created_at: ActiveValue::Set(chrono::Utc::now().into()),
    };

    let policy = policy.insert(state.db.as_ref()).await.map_err(|e| {
        tracing::error!(
            error = %e,
            role_id = %role_id,
            "Failed to add policy"
        );

        if validation::is_duplicate_key_error(&e) {
            return ApiError::conflict("Policy already exists for this role");
        }

        ApiError::internal("Failed to add policy")
    })?;

    let _ = state
        .permission_checker
        .invalidate_role_policy_cache(&realm_id, &role_id.to_string())
        .await;

    record_role_policy_audit(
        &state,
        &admin,
        &realm_id,
        role_id,
        AuditAction::PermissionGrant,
        AuditResult::Success,
        serde_json::json!({
            "policy_id": policy.id,
            "resource": policy.resource,
            "action": policy.action,
        }),
    )
    .await;

    tracing::info!(
        role_id = %role_id,
        resource = %policy.resource,
        action = %policy.action,
        "Policy added to role"
    );

    Ok(ApiResult::created(PolicyResponse {
        id: policy.id,
        resource: policy.resource,
        action: policy.action,
        realm_id: policy.realm_id,
    }))
}

/// Remove policy from role
///
/// Removes a specific permission policy from a role
#[utoipa::path(
    delete,
    path = "/api/permission/roles/{roleId}/policies/{policyId}",
    params(
        ("roleId" = Uuid, Path, description = "Role ID"),
        ("policyId" = Uuid, Path, description = "Policy ID")
    ),
    responses(
        (status = 204, description = "Policy removed successfully"),
        (status = 403, description = "Forbidden - Insufficient permissions", body = ErrorResponse),
        (status = 404, description = "Role, policy, or assignment not found", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    ),
    tag = "permission"
)]
pub async fn remove_policy_from_role(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path((role_id, policy_id)): Path<(Uuid, Uuid)>,
) -> Result<ApiResult<()>, ApiError> {
    let admin = AdminIdentity::require(identity, "role policies")?;
    admin
        .require_permission(&state, "policies", "manage")
        .await?;

    // Scoped to the admin session's realm (§4.2: cross-realm resources 404).
    let policy = role_policies::Entity::find()
        .filter(role_policies::Column::Id.eq(policy_id))
        .filter(role_policies::Column::RealmId.eq(admin.realm_id()))
        .one(state.db.as_ref())
        .await
        .map_err(|e| {
            tracing::error!(
                error = %e,
                role_id = %role_id,
                policy_id = %policy_id,
                "Failed to query policy"
            );
            ApiError::internal("Failed to query policy")
        })?
        .ok_or_else(|| ApiError::not_found("Policy not found"))?;
    let realm_id = policy.realm_id.clone();

    // The policy must be attached to the path role, else the cache invalidation
    // below targets an unverified roleId and the affected role keeps serving
    // the removed permission from cache until TTL.
    if policy.role_id != role_id {
        return Err(ApiError::not_found("Policy not found"));
    }
    let deleted = state
        .role_policy_repository
        .delete_role_policy(role_id, &policy.resource, &policy.action)
        .await
        .map_err(|e| {
            if let herald_core::domain::user::UserAdminError::PermissionDenied(message) = &e {
                return ApiError::forbidden(message.clone());
            }
            tracing::error!(
                error = %e,
                role_id = %role_id,
                policy_id = %policy_id,
                "Failed to remove policy"
            );
            ApiError::internal("Failed to remove policy")
        })?;

    if !deleted {
        return Err(ApiError::not_found("Policy not found"));
    }

    invalidate_role_policy_cache(&state, &realm_id, &role_id).await;

    record_role_policy_audit(
        &state,
        &admin,
        &realm_id,
        role_id,
        AuditAction::PermissionRevoke,
        AuditResult::Success,
        serde_json::json!({
            "policy_id": policy_id,
            "resource": policy.resource,
            "action": policy.action,
        }),
    )
    .await;

    tracing::info!(
        role_id = %role_id,
        policy_id = %policy_id,
        "Policy removed from role"
    );

    Ok(ApiResult::no_content())
}

async fn record_role_policy_audit(
    state: &AppState,
    admin: &AdminIdentity,
    realm_id: &str,
    role_id: Uuid,
    action: AuditAction,
    result: AuditResult,
    details: serde_json::Value,
) {
    crate::audit::record_rbac_audit(
        state,
        realm_id,
        admin.user_id_string(),
        admin.identity().as_user().map(|u| u.email.clone()),
        AuditTargetType::Role,
        role_id.to_string(),
        action,
        result,
        details,
    )
    .await;
}

pub fn router() -> axum::Router<AppState> {
    axum::Router::new()
        .route("/{roleId}/policies", axum::routing::get(get_role_policies))
        .route(
            "/{roleId}/policies",
            axum::routing::post(add_policy_to_role),
        )
        .route(
            "/{roleId}/policies/{policyId}",
            axum::routing::delete(remove_policy_from_role),
        )
}

async fn invalidate_role_policy_cache(state: &AppState, realm_id: &str, role_id: &Uuid) {
    let _ = state
        .permission_checker
        .invalidate_role_policy_cache(realm_id, &role_id.to_string())
        .await;
}
