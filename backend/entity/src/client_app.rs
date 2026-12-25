use sea_orm::entity::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Serialize, Deserialize)]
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
    /// Optional BCP 47 default locale fallback for SMS templates sent for this client app.
    pub default_locale: Option<String>,

    pub created_at: DateTimeWithTimeZone,
    pub updated_at: DateTimeWithTimeZone,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}

impl Model {
    pub fn id_as_string(&self) -> String {
        self.id.to_string()
    }
}
