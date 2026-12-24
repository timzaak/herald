use crate::common::entities::app_errors::CoreError;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq)]
pub struct Policy {
    pub resource: String,
    pub action: String,
}

#[cfg_attr(test, mockall::automock)]
pub trait PermissionService: Send + Sync {
    fn check_permission(
        &self,
        realm_id: &str,
        user_id: &str,
        resource: &str,
        action: &str,
    ) -> impl std::future::Future<Output = Result<bool, CoreError>> + Send;

    fn get_user_roles(
        &self,
        realm_id: &str,
        user_id: &str,
    ) -> impl std::future::Future<Output = Result<Vec<String>, CoreError>> + Send;

    fn get_role_policies(
        &self,
        realm_id: &str,
        role_id: &str,
    ) -> impl std::future::Future<Output = Result<Vec<Policy>, CoreError>> + Send;

    fn invalidate_user_role_cache(
        &self,
        realm_id: &str,
        user_id: &str,
    ) -> impl std::future::Future<Output = Result<(), CoreError>> + Send;

    fn invalidate_role_policy_cache(
        &self,
        realm_id: &str,
        role_id: &str,
    ) -> impl std::future::Future<Output = Result<(), CoreError>> + Send;

    fn invalidate_realm_cache(
        &self,
        realm_id: &str,
    ) -> impl std::future::Future<Output = Result<(), CoreError>> + Send;

    /// Returns permission strings in dot form "resource.action"
    fn get_user_permissions(
        &self,
        realm_id: &str,
        user_id: &str,
    ) -> impl std::future::Future<Output = Result<Vec<String>, CoreError>> + Send;

    /// Generalized check for any principal type (user, api_key, client)
    fn check_principal_permission(
        &self,
        realm_id: &str,
        principal_type: &str,
        principal_id: &str,
        resource: &str,
        action: &str,
    ) -> impl std::future::Future<Output = Result<bool, CoreError>> + Send;

    fn invalidate_principal_role_cache(
        &self,
        realm_id: &str,
        principal_type: &str,
        principal_id: &str,
    ) -> impl std::future::Future<Output = Result<(), CoreError>> + Send;
}
