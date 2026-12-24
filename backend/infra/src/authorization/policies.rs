#![allow(clippy::manual_async_fn)]

use std::sync::Arc;

use crate::authorization::cached_permission_checker::CachedPermissionChecker;
use herald_domain::authentication::Identity;
use herald_domain::authorization::permission_service::PermissionService;
use herald_domain::billing::policies::BillingPolicy;
use herald_domain::common::policies::{
    ClientPolicy, OAuthConfigPolicy, RealmConfigPolicy, RealmPolicy,
};
use herald_domain::points::policies::PointsPolicy;

use uuid::Uuid;

/// NOTE: Uses concrete CachedPermissionChecker type instead of trait object
/// because PermissionService trait has `impl Future` return types which are
/// not dyn-compatible (cannot be used as `dyn PermissionService`).
#[derive(Debug, Clone)]
pub struct PermissionBasedRealmPolicy {
    permission_checker: Arc<CachedPermissionChecker>,
}

impl PermissionBasedRealmPolicy {
    pub fn new(permission_checker: Arc<CachedPermissionChecker>) -> Self {
        Self { permission_checker }
    }
}

impl RealmPolicy for PermissionBasedRealmPolicy {
    fn can_create_realm(&self, identity: Identity) -> impl Future<Output = bool> + Send {
        let checker = self.permission_checker.clone();
        let principal = identity.principal_ref();
        async move {
            match checker
                .check_principal_permission(
                    "admin",
                    principal.principal_type,
                    &principal.principal_id,
                    "realm",
                    "manage",
                )
                .await
            {
                Ok(has_permission) => {
                    tracing::debug!(
                        principal_type = %principal.principal_type,
                        principal_id = %principal.principal_id,
                        has_permission,
                        "Checked realm.manage permission"
                    );
                    has_permission
                }
                Err(e) => {
                    tracing::error!(
                        error = %e,
                        principal_type = %principal.principal_type,
                        principal_id = %principal.principal_id,
                        "Failed to check realm.manage permission"
                    );
                    false
                }
            }
        }
    }

    fn can_update_own_realm_settings(
        &self,
        identity: Identity,
    ) -> impl Future<Output = bool> + Send {
        let checker = self.permission_checker.clone();
        let principal = identity.principal_ref();
        async move {
            checker
                .check_principal_permission(
                    &principal.realm_id,
                    principal.principal_type,
                    &principal.principal_id,
                    "settings",
                    "manage",
                )
                .await
                .unwrap_or_default()
        }
    }

    fn can_list_realms(&self, identity: Identity) -> impl Future<Output = bool> + Send {
        let checker = self.permission_checker.clone();
        let principal = identity.principal_ref();
        async move {
            checker
                .check_principal_permission(
                    &principal.realm_id,
                    principal.principal_type,
                    &principal.principal_id,
                    "realm",
                    "view",
                )
                .await
                .unwrap_or_default()
        }
    }
}

/// NOTE: Uses concrete CachedPermissionChecker type instead of trait object
/// because PermissionService trait has `impl Future` return types which are
/// not dyn-compatible (cannot be used as `dyn PermissionService`).
#[derive(Debug, Clone)]
pub struct PermissionBasedClientPolicy {
    permission_checker: Arc<CachedPermissionChecker>,
}

impl PermissionBasedClientPolicy {
    pub fn new(permission_checker: Arc<CachedPermissionChecker>) -> Self {
        Self { permission_checker }
    }
}

impl ClientPolicy for PermissionBasedClientPolicy {
    fn can_create_client(&self, identity: Identity) -> impl Future<Output = bool> + Send {
        let checker = self.permission_checker.clone();
        let principal = identity.principal_ref();
        async move {
            checker
                .check_principal_permission(
                    &principal.realm_id,
                    principal.principal_type,
                    &principal.principal_id,
                    "clients",
                    "manage",
                )
                .await
                .unwrap_or_default()
        }
    }

    fn can_read_client(&self, identity: Identity) -> impl Future<Output = bool> + Send {
        let checker = self.permission_checker.clone();
        let principal = identity.principal_ref();
        async move {
            checker
                .check_principal_permission(
                    &principal.realm_id,
                    principal.principal_type,
                    &principal.principal_id,
                    "clients",
                    "view",
                )
                .await
                .unwrap_or_default()
        }
    }

    fn can_update_client(&self, identity: Identity) -> impl Future<Output = bool> + Send {
        let checker = self.permission_checker.clone();
        let principal = identity.principal_ref();
        async move {
            checker
                .check_principal_permission(
                    &principal.realm_id,
                    principal.principal_type,
                    &principal.principal_id,
                    "clients",
                    "manage",
                )
                .await
                .unwrap_or_default()
        }
    }

    fn can_delete_client(&self, identity: Identity) -> impl Future<Output = bool> + Send {
        let checker = self.permission_checker.clone();
        let principal = identity.principal_ref();
        async move {
            checker
                .check_principal_permission(
                    &principal.realm_id,
                    principal.principal_type,
                    &principal.principal_id,
                    "clients",
                    "manage",
                )
                .await
                .unwrap_or_default()
        }
    }

    fn can_list_clients(&self, identity: Identity) -> impl Future<Output = bool> + Send {
        let checker = self.permission_checker.clone();
        let principal = identity.principal_ref();
        async move {
            checker
                .check_principal_permission(
                    &principal.realm_id,
                    principal.principal_type,
                    &principal.principal_id,
                    "clients",
                    "view",
                )
                .await
                .unwrap_or_default()
        }
    }
}

#[derive(Debug, Clone)]
pub struct PermissionBasedRealmConfigPolicy {
    permission_checker: Arc<CachedPermissionChecker>,
}

impl PermissionBasedRealmConfigPolicy {
    pub fn new(permission_checker: Arc<CachedPermissionChecker>) -> Self {
        Self { permission_checker }
    }
}

impl RealmConfigPolicy for PermissionBasedRealmConfigPolicy {
    fn can_create_config(&self, identity: Identity) -> impl Future<Output = bool> + Send {
        let checker = self.permission_checker.clone();
        let user_id = identity.user_id();
        let realm_id = identity.realm_id();
        async move {
            checker
                .check_permission(&realm_id, &user_id, "settings", "manage")
                .await
                .unwrap_or_default()
        }
    }

    fn can_read_config(&self, identity: Identity) -> impl Future<Output = bool> + Send {
        let checker = self.permission_checker.clone();
        let user_id = identity.user_id();
        let realm_id = identity.realm_id();
        async move {
            checker
                .check_permission(&realm_id, &user_id, "settings", "view")
                .await
                .unwrap_or_default()
        }
    }

    fn can_update_config(&self, identity: Identity) -> impl Future<Output = bool> + Send {
        let checker = self.permission_checker.clone();
        let user_id = identity.user_id();
        let realm_id = identity.realm_id();
        async move {
            checker
                .check_permission(&realm_id, &user_id, "settings", "manage")
                .await
                .unwrap_or_default()
        }
    }

    fn can_delete_config(&self, identity: Identity) -> impl Future<Output = bool> + Send {
        let checker = self.permission_checker.clone();
        let user_id = identity.user_id();
        let realm_id = identity.realm_id();
        async move {
            checker
                .check_permission(&realm_id, &user_id, "settings", "manage")
                .await
                .unwrap_or_default()
        }
    }
}

#[derive(Debug, Clone)]
pub struct PermissionBasedOAuthConfigPolicy {
    permission_checker: Arc<CachedPermissionChecker>,
}

impl PermissionBasedOAuthConfigPolicy {
    pub fn new(permission_checker: Arc<CachedPermissionChecker>) -> Self {
        Self { permission_checker }
    }
}

impl OAuthConfigPolicy for PermissionBasedOAuthConfigPolicy {
    fn can_create_config(&self, identity: Identity) -> impl Future<Output = bool> + Send {
        let checker = self.permission_checker.clone();
        let user_id = identity.user_id();
        let realm_id = identity.realm_id();
        async move {
            checker
                .check_permission(&realm_id, &user_id, "settings", "manage")
                .await
                .unwrap_or_default()
        }
    }

    fn can_read_config(&self, identity: Identity) -> impl Future<Output = bool> + Send {
        let checker = self.permission_checker.clone();
        let user_id = identity.user_id();
        let realm_id = identity.realm_id();
        async move {
            checker
                .check_permission(&realm_id, &user_id, "settings", "view")
                .await
                .unwrap_or_default()
        }
    }

    fn can_update_config(&self, identity: Identity) -> impl Future<Output = bool> + Send {
        let checker = self.permission_checker.clone();
        let user_id = identity.user_id();
        let realm_id = identity.realm_id();
        async move {
            checker
                .check_permission(&realm_id, &user_id, "settings", "manage")
                .await
                .unwrap_or_default()
        }
    }

    fn can_delete_config(&self, identity: Identity) -> impl Future<Output = bool> + Send {
        let checker = self.permission_checker.clone();
        let user_id = identity.user_id();
        let realm_id = identity.realm_id();
        async move {
            checker
                .check_permission(&realm_id, &user_id, "settings", "manage")
                .await
                .unwrap_or_default()
        }
    }

    fn can_list_configs(&self, identity: Identity) -> impl Future<Output = bool> + Send {
        let checker = self.permission_checker.clone();
        let user_id = identity.user_id();
        let realm_id = identity.realm_id();
        async move {
            checker
                .check_permission(&realm_id, &user_id, "settings", "view")
                .await
                .unwrap_or_default()
        }
    }
}

/// NOTE: Uses concrete CachedPermissionChecker type instead of trait object
/// because PermissionService trait has `impl Future` return types which are
/// not dyn-compatible (cannot be used as `dyn PermissionService`).
#[derive(Debug, Clone)]
pub struct PermissionBasedBillingPolicy {
    permission_checker: Arc<CachedPermissionChecker>,
}

impl PermissionBasedBillingPolicy {
    pub fn new(permission_checker: Arc<CachedPermissionChecker>) -> Self {
        Self { permission_checker }
    }
}

#[allow(clippy::manual_async_fn)]
impl BillingPolicy for PermissionBasedBillingPolicy {
    fn can_view_billing(&self, identity: Identity) -> impl Future<Output = bool> + Send {
        let checker = self.permission_checker.clone();
        let user_id = identity.user_id();
        async move {
            let realm_id = identity.realm_id();
            match checker
                .check_permission(&realm_id, &user_id, "billing", "view")
                .await
            {
                Ok(has_permission) => {
                    tracing::debug!(user_id = %user_id, realm_id = %realm_id, has_permission,
                        "Checked billing.view permission");
                    has_permission
                }
                Err(e) => {
                    tracing::error!(error = %e, user_id = %user_id, realm_id = %realm_id,
                        "Failed to check billing.view permission");
                    false
                }
            }
        }
    }

    fn can_manage_billing(&self, identity: Identity) -> impl Future<Output = bool> + Send {
        let checker = self.permission_checker.clone();
        let user_id = identity.user_id();
        async move {
            let realm_id = identity.realm_id();
            match checker
                .check_permission(&realm_id, &user_id, "billing", "manage")
                .await
            {
                Ok(has_permission) => {
                    tracing::debug!(user_id = %user_id, realm_id = %realm_id, has_permission,
                        "Checked billing.manage permission");
                    has_permission
                }
                Err(e) => {
                    tracing::error!(error = %e, user_id = %user_id, realm_id = %realm_id,
                        "Failed to check billing.manage permission");
                    false
                }
            }
        }
    }
}

/// NOTE: Uses concrete CachedPermissionChecker type instead of trait object
/// because PermissionService trait has `impl Future` return types which are
/// not dyn-compatible (cannot be used as `dyn PermissionService`).
#[derive(Debug, Clone)]
pub struct PermissionBasedPointsPolicy {
    permission_checker: Arc<CachedPermissionChecker>,
}

impl PermissionBasedPointsPolicy {
    pub fn new(permission_checker: Arc<CachedPermissionChecker>) -> Self {
        Self { permission_checker }
    }

    pub fn blocks_third_party_points_configs(identity: &Identity, action: &str) -> bool {
        let blocked = matches!(identity, Identity::ThirdParty(_));
        if blocked {
            tracing::debug!(
                identity = %identity,
                action,
                "ThirdParty identity cannot access points config APIs"
            );
        }
        blocked
    }
}

#[allow(clippy::manual_async_fn)]
impl PointsPolicy for PermissionBasedPointsPolicy {
    fn can_view_points(
        &self,
        identity: Identity,
        target_user_id: Option<Uuid>,
    ) -> impl Future<Output = bool> + Send {
        let checker = self.permission_checker.clone();
        let user_id = identity.user_id();
        async move {
            // ThirdParty identity (API key) can view points
            if matches!(identity, Identity::ThirdParty(_)) {
                tracing::debug!(
                    identity = %identity,
                    "ThirdParty identity viewing points"
                );
                return true;
            }

            let realm_id = identity.realm_id();

            // Authenticated users can always view their own points data.
            // - Explicit self-view: target_user_id matches the caller.
            // - Implicit self-view: target_user_id is None for list endpoints that
            //   the service layer hard-scopes to the caller.
            let current_user_id = user_id.parse::<Uuid>().ok();
            let is_own_data = match (target_user_id, current_user_id) {
                (Some(target), Some(current)) => target == current,
                (None, Some(_)) => true,
                _ => false,
            };
            if is_own_data {
                tracing::debug!(
                    user_id = %user_id,
                    target_user_id = ?target_user_id,
                    "User viewing own points data"
                );
                return true;
            }

            // For cross-user views, `points.view` is the read authority.
            // `points.manage` is write-only; managers keep read access via the
            // MANAGE_IMPLIES hierarchy in policy_semantics, so no extra check
            // is needed here.
            let has_permission_result = checker
                .check_permission(&realm_id, &user_id, "points", "view")
                .await;

            match has_permission_result {
                Ok(perm) => perm,
                Err(e) => {
                    tracing::error!(
                        error = %e,
                        user_id = %user_id,
                        realm_id = %realm_id,
                        "Failed to check points.view permission"
                    );
                    false
                }
            }
        }
    }

    fn can_manage_points(&self, identity: Identity) -> impl Future<Output = bool> + Send {
        let checker = self.permission_checker.clone();
        let user_id = identity.user_id();
        async move {
            let realm_id = identity.realm_id();
            match checker
                .check_permission(&realm_id, &user_id, "points", "manage")
                .await
            {
                Ok(has_permission) => {
                    tracing::debug!(
                        user_id = %user_id,
                        realm_id = %realm_id,
                        has_permission,
                        "Checked points.manage permission"
                    );
                    has_permission
                }
                Err(e) => {
                    tracing::error!(
                        error = %e,
                        user_id = %user_id,
                        realm_id = %realm_id,
                        "Failed to check points.manage permission"
                    );
                    false
                }
            }
        }
    }

    fn can_consume_points(&self, identity: Identity) -> impl Future<Output = bool> + Send {
        async move {
            let has_access = matches!(identity, Identity::ThirdParty(_));
            tracing::debug!(
                identity = %identity,
                has_access,
                "Checked points.consume permission"
            );
            has_access
        }
    }

    fn can_read_points(&self, identity: Identity) -> impl Future<Output = bool> + Send {
        let checker = self.permission_checker.clone();
        let user_id = identity.user_id();
        async move {
            if Self::blocks_third_party_points_configs(&identity, "view") {
                return false;
            }

            let realm_id = identity.realm_id();
            match checker
                .check_permission(&realm_id, &user_id, "points", "view")
                .await
            {
                Ok(has_permission) => {
                    tracing::debug!(
                        user_id = %user_id,
                        realm_id = %realm_id,
                        has_permission,
                        "Checked points.view read permission"
                    );
                    has_permission
                }
                Err(e) => {
                    tracing::error!(
                        error = %e,
                        user_id = %user_id,
                        realm_id = %realm_id,
                        "Failed to check points.view permission"
                    );
                    false
                }
            }
        }
    }

    fn can_manage_points_configs(&self, identity: Identity) -> impl Future<Output = bool> + Send {
        let checker = self.permission_checker.clone();
        let user_id = identity.user_id();
        async move {
            if Self::blocks_third_party_points_configs(&identity, "manage") {
                return false;
            }

            let realm_id = identity.realm_id();
            match checker
                .check_permission(&realm_id, &user_id, "points", "manage")
                .await
            {
                Ok(has_permission) => {
                    tracing::debug!(
                        user_id = %user_id,
                        realm_id = %realm_id,
                        has_permission,
                        "Checked points.manage permission (for configs)"
                    );
                    has_permission
                }
                Err(e) => {
                    tracing::error!(
                        error = %e,
                        user_id = %user_id,
                        realm_id = %realm_id,
                        "Failed to check points.manage permission"
                    );
                    false
                }
            }
        }
    }
}
