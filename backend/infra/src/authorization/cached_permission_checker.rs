use herald_domain::authorization::permission_service::{PermissionService, Policy};
use herald_domain::authorization::policy_semantics::{MANAGE_IMPLIES, action_matches_hierarchy};
use herald_domain::authorization::principal_types;
use herald_domain::common::entities::app_errors::CoreError;
use herald_entity::{role_policies, user_roles};
use sea_orm::{ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter};
use std::sync::Arc;
use tokio::sync::RwLock;
use tracing::{debug, error, info, warn};

use super::cache::PermissionCache;

struct CacheKey;

impl CacheKey {
    fn principal_permission(
        realm_id: &str,
        principal_type: &str,
        principal_id: &str,
        resource: &str,
        action: &str,
    ) -> String {
        format!(
            "principal_perm:{}:{}:{}:{}:{}",
            realm_id, principal_type, principal_id, resource, action
        )
    }

    fn principal_role_bindings(realm_id: &str, principal_type: &str, principal_id: &str) -> String {
        format!(
            "principal_role_bindings:{}:{}:{}",
            realm_id, principal_type, principal_id
        )
    }

    fn role_policies(realm_id: &str, role_id: &str) -> String {
        format!("role_policies:{}:{}", realm_id, role_id)
    }

    fn user_roles_pattern(realm_id: &str) -> String {
        format!("user_roles:{}:*", realm_id)
    }

    fn principal_role_bindings_pattern(realm_id: &str) -> String {
        format!("principal_role_bindings:{}:*", realm_id)
    }

    fn permission_pattern(realm_id: &str, user_id: Option<&str>) -> String {
        match user_id {
            Some(uid) => format!("perm:{}:{}:*", realm_id, uid),
            None => format!("perm:{}:*", realm_id),
        }
    }

    fn principal_permission_pattern(
        realm_id: &str,
        principal_type: Option<&str>,
        principal_id: Option<&str>,
    ) -> String {
        match (principal_type, principal_id) {
            (Some(pt), Some(pid)) => {
                format!("principal_perm:{}:{}:{}:*", realm_id, pt, pid)
            }
            _ => format!("principal_perm:{}:*", realm_id),
        }
    }

    fn role_policies_pattern(realm_id: &str) -> String {
        format!("role_policies:{}:*", realm_id)
    }
}

/// Cache TTLs, seconds.
mod cache_ttl {
    pub const DENIAL: u64 = 60;
    pub const USER_ROLES: u64 = 300;
    pub const ROLE_POLICIES: u64 = 600;
}

#[derive(Debug)]
pub struct CachedPermissionChecker {
    db: Arc<DatabaseConnection>,
    cache: Arc<RwLock<PermissionCache>>,
}

impl CachedPermissionChecker {
    /// Create a new CachedPermissionChecker instance
    pub fn new(db: Arc<DatabaseConnection>, cache: Arc<RwLock<PermissionCache>>) -> Self {
        Self { db, cache }
    }
}

impl PermissionService for CachedPermissionChecker {
    /// Delegates to `check_principal_permission` with `principal_type = "user"`.
    async fn check_permission(
        &self,
        realm_id: &str,
        user_id: &str,
        resource: &str,
        action: &str,
    ) -> Result<bool, CoreError> {
        self.check_principal_permission(realm_id, principal_types::USER, user_id, resource, action)
            .await
    }

    /// Delegates to `get_principal_roles` with `principal_type = "user"`.
    async fn get_user_roles(
        &self,
        realm_id: &str,
        user_id: &str,
    ) -> Result<Vec<String>, CoreError> {
        self.get_principal_roles(realm_id, principal_types::USER, user_id)
            .await
    }

    /// Cached 10 minutes; invalidated on role policy changes.
    async fn get_role_policies(
        &self,
        realm_id: &str,
        role_id: &str,
    ) -> Result<Vec<Policy>, CoreError> {
        let cache_key = CacheKey::role_policies(realm_id, role_id);

        if let Some(cached) = self.get_cached::<Vec<Policy>>(&cache_key).await {
            debug!("Role policies from cache");
            return Ok(cached);
        }

        let role_uuid = uuid::Uuid::parse_str(role_id)
            .map_err(|_| CoreError::BadRequest(format!("Invalid role_id UUID: {}", role_id)))?;

        let db_results = role_policies::Entity::find()
            .filter(role_policies::Column::RealmId.eq(realm_id))
            .filter(role_policies::Column::RoleId.eq(role_uuid))
            .all(&*self.db)
            .await
            .map_err(|e| {
                error!(error = %e, "Failed to query role policies");
                CoreError::DatabaseError(format!("Failed to query role policies: {}", e))
            })?;

        let policies: Vec<Policy> = db_results
            .into_iter()
            .map(|p| Policy {
                resource: p.resource,
                action: p.action,
            })
            .collect();

        self.cache(&cache_key, &policies, cache_ttl::ROLE_POLICIES)
            .await;
        debug!(count = policies.len(), "Role policies from database");

        Ok(policies)
    }

    /// Call when a user's roles change; also invalidates the principal-oriented caches.
    async fn invalidate_user_role_cache(
        &self,
        realm_id: &str,
        user_id: &str,
    ) -> Result<(), CoreError> {
        let patterns = vec![
            CacheKey::user_roles_pattern(realm_id),
            CacheKey::role_policies(realm_id, user_id),
            CacheKey::permission_pattern(realm_id, Some(user_id)),
            CacheKey::principal_role_bindings_pattern(realm_id),
            CacheKey::principal_permission_pattern(
                realm_id,
                Some(principal_types::USER),
                Some(user_id),
            ),
        ];
        self.invalidate_patterns(&patterns).await;

        info!(
            realm_id = %realm_id,
            user_id = %user_id,
            "User role cache invalidated"
        );

        Ok(())
    }

    /// Call when a role's policies are added/removed.
    async fn invalidate_role_policy_cache(
        &self,
        realm_id: &str,
        role_id: &str,
    ) -> Result<(), CoreError> {
        let patterns = vec![
            CacheKey::role_policies(realm_id, role_id),
            CacheKey::permission_pattern(realm_id, None),
            CacheKey::principal_permission_pattern(realm_id, None, None),
        ];
        self.invalidate_patterns(&patterns).await;

        info!(
            realm_id = %realm_id,
            role_id = %role_id,
            "Role policy cache invalidated"
        );

        Ok(())
    }

    /// Invalidates every cache family for the realm (user roles, principal
    /// bindings, role policies, permission results).
    async fn invalidate_realm_cache(&self, realm_id: &str) -> Result<(), CoreError> {
        let patterns = vec![
            CacheKey::user_roles_pattern(realm_id),
            CacheKey::principal_role_bindings_pattern(realm_id),
            CacheKey::role_policies_pattern(realm_id),
            CacheKey::permission_pattern(realm_id, None),
            CacheKey::principal_permission_pattern(realm_id, None, None),
        ];
        self.invalidate_patterns(&patterns).await;

        debug!(
            realm_id = %realm_id,
            "Realm cache invalidated"
        );

        Ok(())
    }

    /// Get user's effective permissions
    ///
    /// Effective permissions (roles + direct + manage→view/create hierarchy) in
    /// dot form "resource.action", matching the canonical names stored in the
    /// database and consumed by the frontend.
    async fn get_user_permissions(
        &self,
        realm_id: &str,
        user_id: &str,
    ) -> Result<Vec<String>, CoreError> {
        debug!(
            realm_id = %realm_id,
            user_id = %user_id,
            "Getting user permissions"
        );

        let user_uuid = uuid::Uuid::parse_str(user_id)
            .map_err(|_| CoreError::BadRequest(format!("Invalid user_id UUID: {}", user_id)))?;

        let mut permissions = Vec::new();

        let role_ids: Vec<uuid::Uuid> = user_roles::Entity::find()
            .filter(user_roles::Column::RealmId.eq(realm_id))
            .filter(user_roles::Column::UserId.eq(user_uuid))
            .all(&*self.db)
            .await
            .map_err(|e| {
                error!(error = %e, "Failed to fetch user roles");
                CoreError::DatabaseError(format!("Failed to fetch user roles: {}", e))
            })?
            .into_iter()
            .map(|r| r.role_id)
            .collect();

        if !role_ids.is_empty() {
            let role_permissions = role_policies::Entity::find()
                .filter(role_policies::Column::RealmId.eq(realm_id))
                .filter(role_policies::Column::RoleId.is_in(role_ids))
                .all(&*self.db)
                .await
                .map_err(|e| {
                    error!(error = %e, "Failed to fetch role permissions");
                    CoreError::DatabaseError(format!("Failed to fetch role permissions: {}", e))
                })?;

            for policy in role_permissions {
                permissions.push(format!("{}.{}", policy.resource, policy.action));
            }
        }

        // Direct permissions: role_policies rows keyed by the user's own uuid.
        let direct_permissions = role_policies::Entity::find()
            .filter(role_policies::Column::RealmId.eq(realm_id))
            .filter(role_policies::Column::RoleId.eq(user_uuid))
            .all(&*self.db)
            .await
            .map_err(|e| {
                error!(error = %e, "Failed to fetch direct user permissions");
                CoreError::DatabaseError(format!("Failed to fetch direct user permissions: {}", e))
            })?;

        for policy in direct_permissions {
            permissions.push(format!("{}.{}", policy.resource, policy.action));
        }

        // Expand manage→view/create and deduplicate: callers do exact-string
        // matching, so the returned set must equal what the check path enforces
        // (permissions PRD §4.1).
        let unique_permissions = expand_permission_hierarchy(permissions);

        debug!(
            count = unique_permissions.len(),
            "User permissions retrieved"
        );

        Ok(unique_permissions)
    }

    /// Denials are cached with a short TTL; grants are NOT cached — they derive
    /// from role bindings + role policies invalidated atomically, avoiding the
    /// TOCTOU race where a stale "granted" result is re-cached after invalidation.
    #[tracing::instrument(
        // Governance: tenant/user identifiers are skipped from spans; only
        // db.system + cache.hit (bool) are recorded.
        skip(self, realm_id, principal_type, principal_id, resource, action),
        fields(db.system = "redis")
    )]
    async fn check_principal_permission(
        &self,
        realm_id: &str,
        principal_type: &str,
        principal_id: &str,
        resource: &str,
        action: &str,
    ) -> Result<bool, CoreError> {
        debug!(
            realm_id = %realm_id,
            principal_type = %principal_type,
            principal_id = %principal_id,
            resource = %resource,
            action = %action,
            "Checking principal permission"
        );

        // 1. Check denial cache only (positive results are not cached at this level)
        let cache_key = CacheKey::principal_permission(
            realm_id,
            principal_type,
            principal_id,
            resource,
            action,
        );
        if let Some(cached) = self.get_cached_result(&cache_key).await {
            // Record only the low-cardinality bool hit/miss into the span.
            tracing::Span::current().record("cache.hit", true);
            if !cached {
                debug!("Principal permission denied (cached denial)");
                return Ok(false);
            }
            // Stale cached grant from a previous code version — treat as miss.
            // We do NOT return early for cached=true to avoid the TOCTOU race.
            debug!("Ignoring stale cached grant, re-evaluating from role bindings");
        }

        let mut roles = self
            .get_principal_roles(realm_id, principal_type, principal_id)
            .await?;

        // Direct permissions live as role_policies rows keyed by the user's own
        // uuid (role_id = user_id, same convention get_user_permissions reads);
        // include that key so direct grants actually authorize.
        if principal_type == principal_types::USER && !roles.iter().any(|r| r == principal_id) {
            roles.push(principal_id.to_string());
        }

        if roles.is_empty() {
            debug!("Principal has no roles, permission denied");
            self.cache_result(&cache_key, false, cache_ttl::DENIAL)
                .await;
            return Ok(false);
        }

        debug!(count = roles.len(), "Found roles for principal");

        let has_permission = self
            .check_roles_policies(&roles, realm_id, principal_id, resource, action)
            .await?;

        // Only cache denials (see check_principal_permission doc).
        if !has_permission {
            self.cache_result(&cache_key, false, cache_ttl::DENIAL)
                .await;
        }

        Ok(has_permission)
    }

    /// Invalidate cached roles and permissions for any principal type.
    async fn invalidate_principal_role_cache(
        &self,
        realm_id: &str,
        principal_type: &str,
        principal_id: &str,
    ) -> Result<(), CoreError> {
        let role_bindings_key =
            CacheKey::principal_role_bindings(realm_id, principal_type, principal_id);

        // Direct DEL for the exact role bindings key — avoids SCAN unreliability.
        if let Err(e) = self.cache.write().await.delete(&role_bindings_key).await {
            warn!(error = %e, key = %role_bindings_key, "Failed to delete role bindings key");
        }

        let patterns = vec![
            role_bindings_key,
            CacheKey::principal_permission_pattern(
                realm_id,
                Some(principal_type),
                Some(principal_id),
            ),
        ];
        self.invalidate_patterns(&patterns).await;

        info!(
            realm_id = %realm_id,
            principal_type = %principal_type,
            principal_id = %principal_id,
            "Principal role cache invalidated"
        );

        Ok(())
    }
}

impl CachedPermissionChecker {
    /// One write lock + single `DEL` for all patterns, avoiding repeated lock
    /// acquisition on multi-pattern invalidation.
    async fn invalidate_patterns(&self, patterns: &[String]) {
        let cache = self.cache.write().await;
        let mut all_keys = Vec::new();
        for pattern in patterns {
            match cache.find_keys(pattern).await {
                Ok(keys) => all_keys.extend(keys),
                Err(e) => {
                    warn!(error = %e, pattern = %pattern, "Failed to find keys for pattern");
                }
            }
        }
        if !all_keys.is_empty()
            && let Err(e) = cache.delete_keys(&all_keys).await
        {
            warn!(error = %e, count = all_keys.len(), "Failed to delete batch keys");
        }
    }

    /// Iterates all roles and their policies for a matching permission.
    async fn check_roles_policies(
        &self,
        roles: &[String],
        realm_id: &str,
        user_id: &str,
        resource: &str,
        action: &str,
    ) -> Result<bool, CoreError> {
        for role_id in roles {
            let policies = self.get_role_policies(realm_id, role_id).await?;

            for policy in policies {
                if self.matches_policy(&policy, resource, action) {
                    debug!(
                        realm_id = %realm_id,
                        user_id = %user_id,
                        role_id = %role_id,
                        resource = %resource,
                        action = %action,
                        "Permission granted"
                    );
                    return Ok(true);
                }
            }
        }

        debug!("No matching policy found, permission denied");
        Ok(false)
    }

    /// Queries by (realm_id, principal_type, principal_id), cached.
    async fn get_principal_roles(
        &self,
        realm_id: &str,
        principal_type: &str,
        principal_id: &str,
    ) -> Result<Vec<String>, CoreError> {
        let cache_key = CacheKey::principal_role_bindings(realm_id, principal_type, principal_id);

        if let Some(cached) = self.get_cached::<Vec<String>>(&cache_key).await {
            debug!("Principal roles from cache");
            return Ok(cached);
        }

        let roles = self
            .query_principal_roles_from_db(realm_id, principal_type, principal_id)
            .await?;

        self.cache(&cache_key, &roles, cache_ttl::USER_ROLES).await;
        debug!(count = roles.len(), "Principal roles from database");

        Ok(roles)
    }

    /// Queries by (realm_id, principal_type, principal_id).
    async fn query_principal_roles_from_db(
        &self,
        realm_id: &str,
        principal_type: &str,
        principal_id: &str,
    ) -> Result<Vec<String>, CoreError> {
        Ok(user_roles::Entity::find()
            .filter(user_roles::Column::RealmId.eq(realm_id))
            .filter(user_roles::Column::PrincipalType.eq(principal_type))
            .filter(user_roles::Column::PrincipalId.eq(principal_id))
            .all(&*self.db)
            .await
            .map_err(|e| {
                error!(error = %e, "Failed to query principal roles");
                CoreError::DatabaseError(format!("Failed to query principal roles: {}", e))
            })?
            .into_iter()
            .map(|r| r.role_id.to_string())
            .collect::<Vec<_>>())
    }

    /// Check if a policy matches the requested resource and action
    ///
    /// # Matching Rules (with hierarchy)
    /// * Exact resource and action match → Permission granted
    /// * Hierarchical match: higher-level actions grant lower-level access
    ///   - `manage` grants access to: `view`, `manage`, `create`
    ///   - `view` grants access to: `view`
    /// * Resource must always match exactly (no wildcards)
    fn matches_policy(&self, policy: &Policy, resource: &str, action: &str) -> bool {
        // Resource must match exactly
        if policy.resource != resource {
            return false;
        }

        // Check action match (with hierarchy)
        let matches = action_matches_hierarchy(&policy.action, action);

        if matches {
            debug!(
                resource = %policy.resource,
                policy_action = %policy.action,
                requested_action = %action,
                "Matched policy (with hierarchy)"
            );
        }

        matches
    }

    /// Falls back to `None` on cache error.
    async fn get_cached<T>(&self, key: &str) -> Option<T>
    where
        T: for<'de> serde::Deserialize<'de>,
    {
        self.cache
            .read()
            .await
            .get(key)
            .await
            .map_err(|e| {
                warn!(error = %e, key = %key, "Cache read error, falling back to database");
            })
            .ok()
            .flatten()
    }

    async fn get_cached_result(&self, key: &str) -> Option<bool> {
        self.get_cached::<bool>(key).await
    }

    async fn cache<T>(&self, key: &str, value: &T, ttl: u64)
    where
        T: serde::Serialize,
    {
        if let Err(e) = self.cache.write().await.set(key, value, ttl).await {
            warn!(error = %e, key = %key, "Cache write error, proceeding without cache");
        }
    }

    async fn cache_result(&self, key: &str, value: bool, ttl: u64) {
        self.cache(key, &value, ttl).await;
    }
}

/// Expands `resource.action` into the effective set per MANAGE_IMPLIES,
/// deduplicated in first-seen order — identical to what the check path enforces.
fn expand_permission_hierarchy(permissions: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::with_capacity(permissions.len());
    let mut expanded: Vec<String> = Vec::with_capacity(permissions.len());
    for permission in permissions {
        // Derive implied permissions while `permission` is still borrowed.
        // `implied == action` would only reproduce the permission itself,
        // which is inserted right below — skip it.
        let derived = match permission.rsplit_once('.') {
            Some((resource, action)) => MANAGE_IMPLIES
                .iter()
                .filter(|&&implied| implied != action && action_matches_hierarchy(action, implied))
                .map(|implied| format!("{resource}.{implied}"))
                .collect::<Vec<_>>(),
            None => Vec::new(),
        };
        if seen.insert(permission.clone()) {
            expanded.push(permission);
        }
        expanded.extend(derived.into_iter().filter(|p| seen.insert(p.clone())));
    }
    expanded
}

// If the expansion diverges from `action_matches_hierarchy`, a manage-only role
// would pass backend checks while the frontend hides every entry (or vice versa).
#[cfg(test)]
mod hierarchy_expansion_tests {
    use super::expand_permission_hierarchy;

    #[test]
    fn manage_expands_to_view_and_create() {
        let expanded = expand_permission_hierarchy(vec!["users.manage".to_string()]);
        assert_eq!(expanded, vec!["users.manage", "users.view", "users.create"]);
    }

    #[test]
    fn view_and_create_do_not_expand() {
        // Hierarchy is downward only: view/create convey nothing beyond
        // themselves (permissions PRD §4.1 — `create` does not imply `view`).
        let expanded = expand_permission_hierarchy(vec![
            "billing.view".to_string(),
            "roles.create".to_string(),
        ]);
        assert_eq!(
            expanded,
            vec!["billing.view".to_string(), "roles.create".to_string()]
        );
    }

    #[test]
    fn explicit_and_derived_duplicates_collapse_keeping_first_seen_order() {
        // A role granting both users.manage and an explicit users.view must
        // not list users.view twice; order follows first appearance.
        let expanded = expand_permission_hierarchy(vec![
            "users.manage".to_string(),
            "users.view".to_string(),
            "audit.view".to_string(),
        ]);
        assert_eq!(
            expanded,
            vec!["users.manage", "users.view", "users.create", "audit.view"]
        );
    }

    #[test]
    fn malformed_permission_without_action_passes_through() {
        let expanded = expand_permission_hierarchy(vec!["users".to_string()]);
        assert_eq!(expanded, vec!["users"]);
    }
}

// Governance tests.
//
// Covers: `check_principal_permission` instrument skip correctness.
//
// WHY: `realm_id` / `principal_id` are tenant + user identifiers
// (principal_id is commonly a user_id). If the `#[instrument]` macro ever
// stops skipping them, the identifiers leak into a span field. Source-scan
// baseline, anchored to `fn check_principal_permission` and its
// immediately-preceding `#[tracing::instrument(...)]`.
#[cfg(test)]
mod instrument_skip_tests {
    const SRC: &str = include_str!("cached_permission_checker.rs");

    fn instrument_body_preceding(fn_name: &str) -> String {
        let needle = format!("fn {fn_name}");
        let fn_pos = SRC
            .find(&needle)
            .unwrap_or_else(|| panic!("fn {fn_name} not found in source"));
        let attr_start = SRC[..fn_pos]
            .rfind("#[tracing::instrument(")
            .unwrap_or_else(|| panic!("no #[tracing::instrument( preceding fn {fn_name}"));
        let body_start = attr_start + "#[tracing::instrument(".len();
        // Find the attribute close: the first line at/after body_start whose
        // trimmed content is exactly `)]`. This handles indented closes (e.g.
        // inside an `impl` block) and ignores inline `))]` sequences such as
        // `#[validate(length(...))]` that appear on struct fields.
        let tail = &SRC[body_start..];
        let mut consumed = 0usize;
        for line in tail.lines() {
            let prev = consumed;
            consumed += line.len() + 1; // +1 for the line separator
            if line.trim() == ")]" {
                return tail[..prev].to_string();
            }
        }
        panic!("unterminated #[tracing::instrument( for fn {fn_name}")
    }

    #[test]
    fn instrument_skip_check_principal_permission_excludes_realm_and_principal_id() {
        let body = instrument_body_preceding("check_principal_permission");
        for required in [
            "realm_id",
            "principal_id",
            "principal_type",
            "resource",
            "action",
        ] {
            assert!(
                body.contains(required),
                "check_principal_permission must skip `{required}`; body was:\n{body}"
            );
        }
        for banned in ["token", "password", "email", "secret", "user_id"] {
            assert!(
                !body.contains(&format!("{banned} ="))
                    && !body.contains(&format!("fields({banned}")),
                "check_principal_permission span must not record a `{banned}` field; body was:\n{body}"
            );
        }
    }
}
