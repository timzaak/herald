use super::entities::MappingRow;
use crate::common::entities::app_errors::CoreError;
use std::future::Future;

/// Request-time query surface for host→realm resolution. Implementations must uphold the "one
/// enabled row per realm" invariant on writes ([`Self::upsert_for_realm`]). A hostname is active
/// iff `enabled = true` — `cname_verified`/`tls_ready` are surface-only.
#[cfg_attr(test, mockall::automock)]
pub trait CustomDomainMappingRepository: Send + Sync {
    /// Only rows with `enabled = true` are returned (effectiveness rule)
    fn find_by_hostname(
        &self,
        hostname: &str,
    ) -> impl Future<Output = Result<Option<MappingRow>, CoreError>> + Send;

    /// The new hostname becomes the realm's single enabled mapping: any other enabled
    /// row is **deleted** (not disabled), same hostname is idempotent; returns the fresh row with
    /// `enabled = true`, status fields false (probed later by CNAME/ACME). A hostname owned by
    /// another realm is [`CoreError::Conflict`] (409).
    fn upsert_for_realm(
        &self,
        realm_id: &str,
        hostname: &str,
    ) -> impl Future<Output = Result<MappingRow, CoreError>> + Send;

    /// At least one filter must be `Some` (hostname = that row; realm = all its rows; both = OR).
    /// Returns rows deleted; zero-affected is not an error (idempotent).
    fn delete_by_realm_or_hostname(
        &self,
        realm_id: Option<String>,
        hostname: Option<String>,
    ) -> impl Future<Output = Result<u64, CoreError>> + Send;

    /// Sets the status fields and stamps `status_checked_at = now()`; never touches `enabled`.
    /// [`CoreError::NotFound`] when no row exists.
    fn update_status(
        &self,
        hostname: &str,
        cname_verified: bool,
        tls_ready: bool,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;
}
