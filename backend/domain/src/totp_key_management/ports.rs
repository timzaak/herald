use crate::common::entities::app_errors::CoreError;
use std::future::Future;

/// The active realm TOTP data encryption key (DEK).
/// `version` is read from the keystore row's metadata and is written into
/// `user_totp_config.key_version` when a user secret is encrypted with this key.
#[derive(Debug, Clone)]
pub struct RealmTotpKey {
    /// DEK version (currently always 1)
    pub version: i32,
    /// The 32-byte AES-256 DEK
    pub key: [u8; 32],
}

/// Realm TOTP key management Repository Trait
/// This trait defines the interface for storing and retrieving realm-level TOTP encryption keys.
/// Keys are stored in the realm_config table with config_type='totp_key'.
#[cfg_attr(test, mockall::automock)]
pub trait RealmTotpKeyRepository: Send + Sync {
    /// Returns the active DEK (with its version) if one exists and is enabled.
    /// When multiple enabled versions exist, the highest metadata version wins
    /// (deterministic ordering).
    /// * `realm_id` - The realm identifier
    /// * `Some(RealmTotpKey)` - The active DEK and its version
    /// * `None` - No active key found for the realm
    fn get_active_key(
        &self,
        realm_id: &str,
    ) -> impl Future<Output = Result<Option<RealmTotpKey>, CoreError>> + Send;

    /// Creates a new encryption key entry in the realm_config table.
    /// The key is stored with:
    /// - config_type: 'totp_key'
    /// - config_key: 'version_1'
    /// - is_secret: true
    /// - enabled: true
    /// * `realm_id` - The realm identifier
    /// * `key` - The 32-byte AES-256 encryption key
    /// * `Ok(())` - Key created successfully
    /// * `Err(CoreError)` - Failed to create key
    fn create_key(
        &self,
        realm_id: &str,
        key: [u8; 32],
    ) -> impl Future<Output = Result<(), CoreError>> + Send;
}

/// Realm TOTP key management Service Trait
/// This trait defines the interface for initializing and managing realm TOTP keys.
/// The service coordinates key generation and storage.
#[cfg_attr(test, mockall::automock)]
pub trait RealmTotpKeyService: Send + Sync {
    /// Initialize TOTP key for a realm
    /// Generates a new 32-byte random key and stores it in the realm_config table.
    /// Provisioned on demand via `ensure_realm_key` when a realm's DEK is first
    /// needed (realm creation does not pre-provision).
    /// Note: Key rotation is NOT implemented. This method only creates the initial key.
    /// * `realm_id` - The realm identifier
    /// * `Ok(())` - Key initialized successfully
    /// * `Err(CoreError)` - Failed to initialize key
    fn init_realm_key(&self, realm_id: &str) -> impl Future<Output = Result<(), CoreError>> + Send;

    /// Get-or-create the realm's active DEK: on a miss, initialize then re-read —
    /// the concurrent INSERT winner's stored key is authoritative (never the
    /// locally generated one), and a still-empty re-read is an error (fail-closed,
    /// no re-seeding loop).
    /// * `realm_id` - The realm identifier
    /// * `Ok(RealmTotpKey)` - The active DEK and its version
    /// * `Err(CoreError)` - Key provisioning failed
    fn ensure_realm_key(
        &self,
        realm_id: &str,
    ) -> impl Future<Output = Result<RealmTotpKey, CoreError>> + Send;
}
