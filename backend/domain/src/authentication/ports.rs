use crate::authentication::entities::{
    AuthMethod, BrowserAccessTokenData, BrowserTokenSet, FamilyLifecycle, RefreshError,
    UserSessionSummary,
};
use crate::client::entities::ClientApp;
use crate::common::entities::app_errors::CoreError;
use crate::user::entities::User;
use chrono::{DateTime, Utc};
use std::future::Future;
use uuid::Uuid;

pub trait BrowserTokenService: Send + Sync {
    fn lookup_access_token(
        &self,
        access_token: &str,
    ) -> impl Future<Output = Result<Option<BrowserAccessTokenData>, CoreError>> + Send;

    fn create_token_family(
        &self,
        user: &User,
        client_app: &ClientApp,
        user_agent: Option<String>,
        client_ip: Option<String>,
    ) -> impl Future<Output = Result<BrowserTokenSet, CoreError>> + Send {
        self.create_token_family_with_auth_method(
            user,
            client_app,
            user_agent,
            client_ip,
            AuthMethod::Unknown,
        )
    }

    fn create_token_family_with_auth_method(
        &self,
        user: &User,
        client_app: &ClientApp,
        user_agent: Option<String>,
        client_ip: Option<String>,
        auth_method: AuthMethod,
    ) -> impl Future<Output = Result<BrowserTokenSet, CoreError>> + Send;

    fn create_first_party_token_family(
        &self,
        user: &User,
        client_app: &ClientApp,
        user_agent: Option<String>,
        client_ip: Option<String>,
    ) -> impl Future<Output = Result<BrowserTokenSet, CoreError>> + Send {
        self.create_first_party_token_family_with_auth_method(
            user,
            client_app,
            user_agent,
            client_ip,
            AuthMethod::Unknown,
        )
    }

    fn create_first_party_token_family_with_auth_method(
        &self,
        user: &User,
        client_app: &ClientApp,
        user_agent: Option<String>,
        client_ip: Option<String>,
        auth_method: AuthMethod,
    ) -> impl Future<Output = Result<BrowserTokenSet, CoreError>> + Send;

    fn refresh(
        &self,
        refresh_token: &str,
    ) -> impl Future<Output = Result<BrowserTokenSet, RefreshError>> + Send;

    fn revoke_family(&self, family_id: Uuid) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn revoke_client_families(
        &self,
        client_app_id: Uuid,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn revoke_user_client_families(
        &self,
        user_id: &str,
        client_app_id: Uuid,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;
    fn revoke_user_families(
        &self,
        user_id: &str,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    /// Bump the user revocation epoch and revoke every session family except
    /// `keep_family_id`, advancing `keep_family_id`'s recorded epoch so the
    /// caller stays signed in while concurrent logins stamped with the old
    /// epoch are invalidated.
    fn revoke_user_families_except(
        &self,
        user_id: &str,
        keep_family_id: Uuid,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    /// Active session summaries for a user, filtering revoked/expired families (opportunistically
    /// pruning stale family ids). Families predating the meta index surface meta fields as `None`.
    fn list_user_sessions(
        &self,
        user_id: &str,
    ) -> impl Future<Output = Result<Vec<UserSessionSummary>, CoreError>> + Send;

    /// Ownership + lifecycle of one family read directly from its record (no active-only filtering).
    /// `Ok(None)` = absent/foreign (caller 404s, no cross-realm leak); revoked/expired = `Some` (204 no-op).
    fn get_family_lifecycle(
        &self,
        family_id: Uuid,
    ) -> impl Future<Output = Result<Option<FamilyLifecycle>, CoreError>> + Send;

    /// Login time from the meta index; `Ok(None)` (predates index / meta write failed) must be treated
    /// as NOT fresh (fail closed). Unlike `expires_at` (reset by rotation), this only moves on fresh login.
    fn family_created_at(
        &self,
        family_id: Uuid,
    ) -> impl Future<Output = Result<Option<DateTime<Utc>>, CoreError>> + Send;
}
