use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fmt;

/// API key for client-application authentication: bound to a realm and optionally to a Client App.
/// Lifecycle: generated (UUID v7), stored SHA-256-hashed, validated per request via O(1) hash lookup.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClientApiKey {
    pub id: String,
    pub name: String,
    /// SHA-256 hash, format "sha256:<hex>"
    pub api_key_hash: String,
    pub realm_id: String,
    /// 1:1 with a Client App; NULL for legacy keys (backward compat)
    pub client_app_id: Option<uuid::Uuid>,
    pub enabled: bool,
    /// `None` = never expires
    pub expires_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    /// Last successful authentication (`None` = never used); throttled to at most once per minute
    pub last_used_at: Option<DateTime<Utc>>,
}

impl ClientApiKey {
    /// Valid = enabled and not expired
    pub fn is_valid(&self) -> bool {
        if !self.enabled {
            return false;
        }

        if let Some(expires_at) = self.expires_at
            && Utc::now() > expires_at
        {
            return false;
        }

        true
    }
}

impl fmt::Display for ClientApiKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let app_info = self
            .client_app_id
            .as_ref()
            .map(|id| format!(", client_app_id={}", id))
            .unwrap_or_default();

        write!(
            f,
            "ClientApiKey(id={}, name={}, realm_id={}, enabled={}{})",
            self.id, self.name, self.realm_id, self.enabled, app_info
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_api_key_valid_when_enabled_and_not_expired() {
        let api_key = ClientApiKey {
            id: "test-id".to_string(),
            name: "Test Key".to_string(),
            api_key_hash: "hash".to_string(),
            realm_id: "realm-1".to_string(),
            client_app_id: None,
            enabled: true,
            expires_at: None,
            created_at: Utc::now(),
            last_used_at: None,
        };

        assert!(api_key.is_valid());
    }

    #[test]
    fn test_api_key_invalid_when_disabled() {
        let api_key = ClientApiKey {
            id: "test-id".to_string(),
            name: "Test Key".to_string(),
            api_key_hash: "hash".to_string(),
            realm_id: "realm-1".to_string(),
            client_app_id: None,
            enabled: false,
            expires_at: None,
            created_at: Utc::now(),
            last_used_at: None,
        };

        assert!(!api_key.is_valid());
    }

    #[test]
    fn test_api_key_invalid_when_expired() {
        let api_key = ClientApiKey {
            id: "test-id".to_string(),
            name: "Test Key".to_string(),
            api_key_hash: "hash".to_string(),
            realm_id: "realm-1".to_string(),
            client_app_id: None,
            enabled: true,
            expires_at: Some(Utc::now() - chrono::Duration::days(1)),
            created_at: Utc::now(),
            last_used_at: None,
        };

        assert!(!api_key.is_valid());
    }
}
