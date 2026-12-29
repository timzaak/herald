use crate::common::entities::app_errors::CoreError;
use crate::user_totp::entities::{
    BackupCodeStats, RealmTotpConfig, RealmTotpStatistics, UserTotpBackupCode, UserTotpConfig,
};
use std::future::Future;
use uuid::Uuid;

// Repository Ports (Traits)

#[cfg_attr(test, mockall::automock)]
pub trait UserTotpRepository: Send + Sync {
    fn create_config(
        &self,
        config: UserTotpConfig,
    ) -> impl Future<Output = Result<UserTotpConfig, CoreError>> + Send;

    fn get_config_by_user_id(
        &self,
        user_id: Uuid,
    ) -> impl Future<Output = Result<Option<UserTotpConfig>, CoreError>> + Send;

    fn get_config_by_id(
        &self,
        config_id: Uuid,
    ) -> impl Future<Output = Result<UserTotpConfig, CoreError>> + Send;

    fn update_config(
        &self,
        config: UserTotpConfig,
    ) -> impl Future<Output = Result<UserTotpConfig, CoreError>> + Send;

    /// Column-scoped update of `last_used_at` and `updated_at` so concurrent TOTP
    /// secret rotations cannot be reverted by a stale full-row write-back.
    fn update_last_used(
        &self,
        config_id: Uuid,
        last_used_at: chrono::DateTime<chrono::Utc>,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn delete_config(&self, user_id: Uuid) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn create_backup_codes(
        &self,
        codes: Vec<UserTotpBackupCode>,
    ) -> impl Future<Output = Result<Vec<UserTotpBackupCode>, CoreError>> + Send;

    fn get_backup_codes(
        &self,
        config_id: Uuid,
    ) -> impl Future<Output = Result<Vec<UserTotpBackupCode>, CoreError>> + Send;

    fn find_unused_backup_code(
        &self,
        config_id: Uuid,
        code_hash: &str,
    ) -> impl Future<Output = Result<Option<UserTotpBackupCode>, CoreError>> + Send;

    fn mark_backup_code_used(
        &self,
        code_id: i64,
    ) -> impl Future<Output = Result<UserTotpBackupCode, CoreError>> + Send;

    fn delete_backup_codes(
        &self,
        config_id: Uuid,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn get_backup_code_stats(
        &self,
        config_id: Uuid,
    ) -> impl Future<Output = Result<BackupCodeStats, CoreError>> + Send;
}

#[cfg_attr(test, mockall::automock)]
pub trait RealmTotpConfigRepository: Send + Sync {
    fn get_realm_totp_config(
        &self,
        realm_id: &str,
    ) -> impl Future<Output = Result<Option<RealmTotpConfig>, CoreError>> + Send;

    fn upsert_realm_totp_config(
        &self,
        realm_id: &str,
        config: RealmTotpConfig,
    ) -> impl Future<Output = Result<RealmTotpConfig, CoreError>> + Send;

    fn get_realm_totp_statistics(
        &self,
        realm_id: &str,
    ) -> impl Future<Output = Result<RealmTotpStatistics, CoreError>> + Send;
}
