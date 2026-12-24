use std::sync::OnceLock;

/// Business client_id of the realm's built-in API Key Client App: API Key creation must use this
/// app, and API Key role bindings write it as the `user_roles.client_id` value.
pub const ADMIN_API_CLIENT_ID: &str = "admin-api-client";

/// API Key hash format prefix for SHA-256
pub const SHA256_HASH_PREFIX: &str = "sha256:";

/// Dev/test default salt; production startup validates `[api_key].salt` and rejects this value
pub const API_KEY_SALT_V1: &str = "herald-api-key-salt-v1";

static CONFIGURED_API_KEY_SALT: OnceLock<String> = OnceLock::new();

/// Configure the active salt from `[api_key].salt` at startup; empty/blank ignored (dev/test keep the default)
pub fn set_api_key_salt(salt: impl Into<String>) {
    let trimmed = salt.into().trim().to_string();
    if !trimmed.is_empty() {
        let _ = CONFIGURED_API_KEY_SALT.set(trimmed);
    }
}

/// Active salt (configured value, else `API_KEY_SALT_V1` in dev/test)
pub fn get_active_api_key_salt() -> String {
    CONFIGURED_API_KEY_SALT
        .get()
        .cloned()
        .unwrap_or_else(|| API_KEY_SALT_V1.to_string())
}
