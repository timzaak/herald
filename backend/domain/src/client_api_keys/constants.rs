// Constants for API Key domain module

use std::sync::OnceLock;

/// Business client_id for the realm's built-in API Key Client App.
/// API Key creation must use this Client App.
/// API Key role bindings write this as the `user_roles.client_id` value.
pub const ADMIN_API_CLIENT_ID: &str = "admin-api-client";

/// API Key hash format prefix for SHA-256
pub const SHA256_HASH_PREFIX: &str = "sha256:";

/// Default development/test salt for deterministic SHA-256 hashing.
/// Production startup validates `[api_key].salt` from `config.toml` and rejects
/// this default value.
pub const API_KEY_SALT_V1: &str = "herald-api-key-salt-v1";

static CONFIGURED_API_KEY_SALT: OnceLock<String> = OnceLock::new();

/// Configure the active API key salt from `config.toml` (`[api_key].salt`) at
/// server startup. Empty/blank values are ignored so dev/test runs fall back to
/// `API_KEY_SALT_V1`.
pub fn set_api_key_salt(salt: impl Into<String>) {
    let trimmed = salt.into().trim().to_string();
    if !trimmed.is_empty() {
        let _ = CONFIGURED_API_KEY_SALT.set(trimmed);
    }
}

/// Returns the active API key salt for hashing.
///
/// Uses the salt configured via `set_api_key_salt` (loaded from `[api_key].salt`
/// in `config.toml`), falling back to `API_KEY_SALT_V1` in dev/test when unset.
pub fn get_active_api_key_salt() -> String {
    CONFIGURED_API_KEY_SALT
        .get()
        .cloned()
        .unwrap_or_else(|| API_KEY_SALT_V1.to_string())
}
