use herald_api_base::application::http::common::auth_utils::AdminIdentity;
use herald_api_base::application::http::server::api_entities::ApiError;
use herald_api_base::application::http::state::AppState;
use herald_core::domain::authorization::permission_service::PermissionService;
use herald_core::domain::authorization::policy_semantics::is_builtin_platform_resource;
use herald_core::domain::user::UserStatus;
use uuid::Uuid;

const SENSITIVE_PERMISSIONS: &[&str] = &["realm.manage"];

/// Sensitive permissions (realm.manage) can only be created in the admin realm.
pub fn validate_sensitive_permission_creation(
    permission_name: &str,
    caller_realm_id: &str,
) -> Result<(), ApiError> {
    if SENSITIVE_PERMISSIONS.contains(&permission_name) && caller_realm_id != "admin" {
        return Err(ApiError::forbidden(format!(
            "Permission '{}' can only be created in admin realm",
            permission_name
        )));
    }
    Ok(())
}

/// Platform-reserved wildcard (`All`, or `*` in either segment): inert today
/// (exact-match RBAC) but a future wildcard matcher would turn such rows into
/// bypasses. Shared by all policy-creation surfaces so the same names are rejected.
pub fn is_reserved_wildcard(resource: &str, action: &str) -> bool {
    resource == "All" || action == "All" || resource.contains('*') || action.contains('*')
}

/// Grantor self-hold guard (permissions.md §4.1): the caller must hold the
/// `resource.action` they grant. Custom resources skip self-hold under
/// `permissions.manage` — nobody can self-hold a custom permission before its
/// first grant. Mirrors the domain's `require_role_grant_hierarchy_for_roles`.
pub async fn require_grantor_self_hold(
    state: &AppState,
    admin: &AdminIdentity,
    resource: &str,
    action: &str,
) -> Result<(), ApiError> {
    if !is_builtin_platform_resource(resource)
        && state
            .permission_checker
            .check_permission(
                admin.realm_id(),
                &admin.user_id_string(),
                "permissions",
                "manage",
            )
            .await
            // A checker failure falls through to self-hold, surfacing the
            // failure instead of silently widening the exemption.
            .unwrap_or(false)
    {
        return Ok(());
    }
    admin.require_permission(state, resource, action).await
}

/// Deleted(3) terminal-state guard for admin write paths whose service call
/// cannot see the target's status (users.md §4.2): the anonymized tombstone
/// must not gain or lose authorization surface. With `require_present`, an
/// unknown or cross-realm id 404s here.
pub async fn ensure_target_writable(
    pool: &sqlx::PgPool,
    realm_id: &str,
    target_user_id: Uuid,
    action: &str,
    require_present: bool,
) -> Result<(), ApiError> {
    let target_status: Option<i16> =
        sqlx::query_scalar("SELECT status FROM account WHERE id = $1 AND realm_id = $2")
            .bind(target_user_id)
            .bind(realm_id)
            .fetch_optional(pool)
            .await
            .map_err(|e| {
                tracing::error!(
                    realm_id = realm_id,
                    target_user_id = %target_user_id,
                    action = action,
                    error = %e,
                    "Failed to load target user status"
                );
                ApiError::internal("Failed to load target user")
            })?;
    if require_present && target_status.is_none() {
        return Err(ApiError::not_found("User not found in this realm"));
    }
    if target_status == Some(UserStatus::Deleted as i16) {
        tracing::warn!(
            realm_id = realm_id,
            target_user_id = %target_user_id,
            action = action,
            "Write rejected: target is Deleted (anonymized terminal state)"
        );
        return Err(ApiError::conflict(
            "User is deleted (anonymized) and cannot be edited",
        ));
    }
    Ok(())
}
