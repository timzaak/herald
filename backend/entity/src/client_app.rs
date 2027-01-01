use sea_orm::entity::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use std::fmt;
use uuid::Uuid;

// Debug is implemented manually: `client_secret` and `turnstile_secret_key`
// must never leak through logs or tracing even though the rest of the row is
// safe to dump (same [REDACTED] convention as the API surfaces).
#[derive(Clone, PartialEq, DeriveEntityModel, Serialize, Deserialize)]
#[sea_orm(table_name = "client_app")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: Uuid,
    pub realm_id: String,
    pub client_id: String,
    pub name: String,
    pub description: Option<String>,
    pub redirect_uris: JsonValue,
    pub allowed_origins: JsonValue,
    pub email_verify_return_url: Option<String>,
    pub password_reset_return_url: Option<String>,
    pub browser_refresh_absolute_ttl_seconds: i32,
    pub is_first_party: bool,
    pub enabled: bool,
    pub icon_url: Option<String>,
    pub client_secret: Option<String>,
    pub device_code_grant_enabled: bool,

    // Turnstile (D-PROTECT-01): site/secret keys ignored when `turnstile_enabled` is false
    pub turnstile_enabled: bool,
    pub turnstile_site_key: Option<String>,
    pub turnstile_secret_key: Option<String>,

    /// MCP disable generation (DEC-mcp-server-006): bumped by the atomic disable UPDATE on the built-in MCP client
    pub mcp_token_generation: i64,

    /// Per-Client-App phone policy narrowing (`inherit`, `disabled`, `bind_only`, `sms_otp_only`, `password_only`).
    pub phone_policy: String,
    /// Independent authorization for OIDC `phone` scope (`phone_number` / `phone_number_verified`).
    pub allow_phone_read: bool,
    pub assignment_required: bool,
    pub require_mfa: bool,
    pub login_url: Option<String>,
    /// Optional BCP 47 default locale fallback for SMS templates sent for this client app.
    pub default_locale: Option<String>,

    pub created_at: DateTimeWithTimeZone,
    pub updated_at: DateTimeWithTimeZone,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}

impl fmt::Debug for Model {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("client_app::Model")
            .field("id", &self.id)
            .field("realm_id", &self.realm_id)
            .field("client_id", &self.client_id)
            .field("name", &self.name)
            .field("is_first_party", &self.is_first_party)
            .field("enabled", &self.enabled)
            .field(
                "client_secret",
                &self.client_secret.as_ref().map(|_| "[REDACTED]"),
            )
            .field(
                "turnstile_secret_key",
                &self.turnstile_secret_key.as_ref().map(|_| "[REDACTED]"),
            )
            .finish_non_exhaustive()
    }
}

impl Model {
    pub fn id_as_string(&self) -> String {
        self.id.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The [REDACTED] convention: secret values must never appear in Debug
    /// output (logs/tracing dump entities routinely).
    #[test]
    fn debug_redacts_client_secret_and_turnstile_secret() {
        let model = Model {
            id: Uuid::now_v7(),
            realm_id: "r".to_string(),
            client_id: "test-client".to_string(),
            name: "Test App".to_string(),
            description: None,
            redirect_uris: JsonValue::Array(vec![]),
            allowed_origins: JsonValue::Array(vec![]),
            email_verify_return_url: None,
            password_reset_return_url: None,
            browser_refresh_absolute_ttl_seconds: 0,
            is_first_party: false,
            enabled: true,
            icon_url: None,
            client_secret: Some("super-secret-value".to_string()),
            device_code_grant_enabled: false,
            turnstile_enabled: true,
            turnstile_site_key: None,
            turnstile_secret_key: Some("turnstile-secret-value".to_string()),
            mcp_token_generation: 0,
            phone_policy: "inherit".to_string(),
            allow_phone_read: false,
            assignment_required: false,
            require_mfa: false,
            login_url: None,
            default_locale: None,
            created_at: "2026-01-01T00:00:00Z".parse().unwrap(),
            updated_at: "2026-01-01T00:00:00Z".parse().unwrap(),
        };

        let rendered = format!("{:?}", model);
        assert!(
            rendered.contains("[REDACTED]"),
            "Debug output must redact secrets: {rendered}"
        );
        assert!(!rendered.contains("super-secret-value"));
        assert!(!rendered.contains("turnstile-secret-value"));
    }
}
