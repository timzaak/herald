use herald_core::domain::client::{ClientApp, ClientPhonePolicy};
use serde::{Deserialize, Serialize};
use sqlx::types::Json;
use utoipa::ToSchema;
use uuid::Uuid;
use validator::Validate;

/// Custom validator for client_id (alphanumeric, hyphen, underscore only)
fn validate_client_id(client_id: &str) -> Result<(), validator::ValidationError> {
    if client_id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        Ok(())
    } else {
        Err(validator::ValidationError::new("invalid client_id format"))
    }
}

/// Request to create a new OAuth client application
#[derive(Serialize, Deserialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClientAppCreateRequest {
    /// OAuth client identifier (3-36 characters); unique within the realm.
    #[validate(length(min = 3, max = 36))]
    #[validate(custom(function = "validate_client_id"))]
    #[schema(example = "mywebapp")]
    pub client_id: String,

    /// Human-readable application name (1-100 characters).
    #[validate(length(min = 1, max = 100))]
    #[schema(example = "My Web Application")]
    pub name: String,

    /// Description of the application (max 500 characters).
    #[validate(length(max = 500))]
    #[schema(example = "Internal admin dashboard for organization management")]
    pub description: Option<String>,

    /// Valid OAuth redirect URIs; must be HTTPS (http://localhost allowed for dev).
    #[schema(example = json!(["https://example.com/callback", "http://localhost:3000/auth/callback"]))]
    pub redirect_uris: Option<Vec<String>>,
    pub allowed_origins: Option<Vec<String>>,
    pub email_verify_return_url: Option<String>,
    pub password_reset_return_url: Option<String>,
    pub browser_refresh_absolute_ttl_seconds: Option<i32>,

    /// When false, the client cannot be used for new OAuth flows.
    #[schema(example = "true")]
    pub enabled: Option<bool>,

    /// URL to client application icon (favicon, logo).
    #[schema(example = "https://example.com/logo.png")]
    pub icon_url: Option<String>,

    pub device_code_grant_enabled: Option<bool>,

    /// Cloudflare Turnstile human-verification for this Client App (D-PROTECT-01); defaults false.
    pub turnstile_enabled: Option<bool>,
    /// Turnstile site key (public); only used when Turnstile is enabled.
    pub turnstile_site_key: Option<String>,
    /// Cloudflare Turnstile secret key (server-side, sensitive). Write-only:
    /// never echoed back in responses.
    pub turnstile_secret_key: Option<String>,

    /// Per-Client-App phone policy narrowing (`inherit`, `disabled`, `bind_only`, `sms_otp_only`, `password_only`).
    pub phone_policy: Option<ClientPhonePolicy>,
    /// Independent authorization for OIDC `phone` scope (`phone_number` / `phone_number_verified`).
    pub allow_phone_read: Option<bool>,
    pub assignment_required: Option<bool>,
    pub require_mfa: Option<bool>,
    pub login_url: Option<String>,
    /// Optional BCP 47 default locale fallback for SMS templates sent for this client app.
    pub default_locale: Option<String>,
}

// Client ID regex: alphanumeric only
// Allows letters and numbers (e.g., "testclient123")

/// Update request; all fields optional, only provided fields are updated.
#[derive(Serialize, Deserialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClientAppUpdateRequest {
    /// Client application name (1-100 characters).
    #[validate(length(min = 1, max = 100))]
    #[schema(example = "Updated Web App")]
    pub name: Option<String>,

    /// Description of the application (max 500 characters).
    #[validate(length(max = 500))]
    #[schema(example = "Updated admin dashboard with new features")]
    pub description: Option<String>,

    /// Valid OAuth redirect URIs; must be HTTPS (http://localhost allowed for dev).
    #[schema(example = json!(["https://example.com/callback", "https://app.example.com/auth/callback"]))]
    pub redirect_uris: Option<Vec<String>>,
    pub allowed_origins: Option<Vec<String>>,
    pub email_verify_return_url: Option<String>,
    pub password_reset_return_url: Option<String>,
    pub browser_refresh_absolute_ttl_seconds: Option<i32>,

    /// When false, the client cannot be used for new OAuth flows.
    #[schema(example = "true")]
    pub enabled: Option<bool>,

    /// URL to client application icon (favicon, logo).
    #[schema(example = "https://example.com/new-logo.png")]
    pub icon_url: Option<String>,

    /// Set true to generate a new client_secret; the old one is invalidated
    /// immediately and the new secret is returned only in this response.
    #[schema(example = "false")]
    pub regenerate_secret: Option<bool>,

    pub device_code_grant_enabled: Option<bool>,

    /// Enable/disable Cloudflare Turnstile for this Client App (D-PROTECT-01).
    pub turnstile_enabled: Option<bool>,
    /// Update the Cloudflare Turnstile site key (public).
    pub turnstile_site_key: Option<String>,
    /// Update the Cloudflare Turnstile secret key (server-side, sensitive).
    /// Write-only: never echoed back in responses.
    pub turnstile_secret_key: Option<String>,

    /// Per-Client-App phone policy narrowing (`inherit`, `disabled`, `bind_only`, `sms_otp_only`, `password_only`).
    pub phone_policy: Option<ClientPhonePolicy>,
    /// Independent authorization for OIDC `phone` scope (`phone_number` / `phone_number_verified`).
    pub allow_phone_read: Option<bool>,
    pub assignment_required: Option<bool>,
    pub require_mfa: Option<bool>,
    pub login_url: Option<String>,
    /// Optional BCP 47 default locale fallback for SMS templates; empty string clears to NULL.
    pub default_locale: Option<String>,
}

#[derive(Deserialize, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct ClientAppDbModel {
    pub id: Uuid,
    pub realm_id: String,
    pub client_id: String,
    pub name: String,
    pub description: Option<String>,

    pub redirect_uris: Json<Vec<String>>,
    pub allowed_origins: Json<Vec<String>>,
    pub email_verify_return_url: Option<String>,
    pub password_reset_return_url: Option<String>,
    pub browser_refresh_absolute_ttl_seconds: i32,
    pub is_first_party: bool,
    pub enabled: bool,
    pub icon_url: Option<String>,
    pub client_secret: Option<String>,
    pub device_code_grant_enabled: bool,

    // Turnstile (D-PROTECT-01). DB row carries all three columns.
    pub turnstile_enabled: bool,
    pub turnstile_site_key: Option<String>,
    pub turnstile_secret_key: Option<String>,

    pub mcp_token_generation: i64,

    pub phone_policy: String,
    pub allow_phone_read: bool,
    pub assignment_required: bool,
    pub require_mfa: bool,
    pub login_url: Option<String>,
    pub default_locale: Option<String>,
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ClientAppItem {
    /// Client application UUID.
    #[schema(example = "01234567-89ab-cdef-0123-456789abcdef")]
    pub id: Uuid,

    /// Realm this client belongs to.
    #[schema(example = "my-realm")]
    pub realm_id: String,

    /// OAuth client_id used in authorization flows.
    #[schema(example = "my-web-app")]
    pub client_id: String,

    /// Display name shown in authorization screens and admin panels.
    #[schema(example = "My Web Application")]
    pub name: String,

    /// Description of the application.
    #[schema(example = "Internal admin dashboard for organization management")]
    pub description: Option<String>,

    /// Valid OAuth redirect URIs for authorization flows.
    #[schema(example = json!(["https://example.com/callback", "http://localhost:3000/auth/callback"]))]
    pub redirect_uris: Vec<String>,
    pub allowed_origins: Vec<String>,
    pub email_verify_return_url: Option<String>,
    pub password_reset_return_url: Option<String>,
    pub browser_refresh_absolute_ttl_seconds: i32,
    pub is_first_party: bool,

    /// When false, the client cannot be used for new OAuth flows.
    #[schema(example = "true")]
    pub enabled: bool,

    /// Application icon URL.
    #[schema(example = "https://example.com/logo.png")]
    pub icon_url: Option<String>,

    /// OAuth client secret; shown only in the create/regenerate response.
    /// Null in update and list responses.
    #[schema(example = "xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx")]
    pub client_secret: Option<String>,

    pub device_code_grant_enabled: bool,

    /// Whether Cloudflare Turnstile human-verification is enforced for this
    /// Client App (D-PROTECT-01).
    pub turnstile_enabled: bool,
    /// Cloudflare Turnstile site key (public), shown to the client widget.
    /// `None` when Turnstile is disabled.
    pub turnstile_site_key: Option<String>,

    /// Read-only flag: true for the built-in UI/API-Key/MCP clients. Not a
    /// user permission — callers still need `clients.view`/`manage`.
    pub is_system_builtin: bool,

    /// Per-Client-App phone policy narrowing (`inherit`, `disabled`, `bind_only`, `sms_otp_only`, `password_only`).
    pub phone_policy: ClientPhonePolicy,
    /// Independent authorization for OIDC `phone` scope (`phone_number` / `phone_number_verified`).
    pub allow_phone_read: bool,
    pub assignment_required: bool,
    pub require_mfa: bool,
    pub login_url: Option<String>,
    /// Optional BCP 47 default locale fallback for SMS templates sent for this client app.
    pub default_locale: Option<String>,
}

// `client_secret` defaults to None: write-only, never echoed unless a handler
// explicitly overrides it (create / secret-regenerate paths).
impl From<ClientApp> for ClientAppItem {
    fn from(app: ClientApp) -> Self {
        let client_id = app.client_id.clone();
        Self {
            id: app.id,
            realm_id: app.realm_id,
            client_id: client_id.clone(),
            name: app.name,
            description: app.description,
            redirect_uris: app.redirect_uris,
            allowed_origins: app.allowed_origins,
            email_verify_return_url: app.email_verify_return_url,
            password_reset_return_url: app.password_reset_return_url,
            browser_refresh_absolute_ttl_seconds: app.browser_refresh_absolute_ttl_seconds,
            is_first_party: app.is_first_party,
            enabled: app.enabled,
            icon_url: app.icon_url,
            client_secret: None,
            device_code_grant_enabled: app.device_code_grant_enabled,
            turnstile_enabled: app.turnstile_enabled,
            turnstile_site_key: app.turnstile_site_key,
            is_system_builtin: herald_core::domain::client::is_system_builtin_client(&client_id),
            phone_policy: app.phone_policy,
            allow_phone_read: app.allow_phone_read,
            assignment_required: app.assignment_required,
            require_mfa: app.require_mfa,
            login_url: app.login_url,
            default_locale: app.default_locale,
        }
    }
}

impl From<ClientAppDbModel> for ClientAppItem {
    fn from(db_model: ClientAppDbModel) -> Self {
        let client_id = db_model.client_id.clone();
        Self {
            id: db_model.id,
            realm_id: db_model.realm_id,
            client_id: client_id.clone(),
            name: db_model.name,
            description: db_model.description,
            redirect_uris: db_model.redirect_uris.0,
            allowed_origins: db_model.allowed_origins.0,
            email_verify_return_url: db_model.email_verify_return_url,
            password_reset_return_url: db_model.password_reset_return_url,
            browser_refresh_absolute_ttl_seconds: db_model.browser_refresh_absolute_ttl_seconds,
            is_first_party: db_model.is_first_party,
            enabled: db_model.enabled,
            icon_url: db_model.icon_url,
            // Secrets are show-once: never echoed through a DB-model conversion.
            client_secret: None,
            device_code_grant_enabled: db_model.device_code_grant_enabled,
            // turnstile_secret_key is intentionally NOT echoed in responses.
            turnstile_enabled: db_model.turnstile_enabled,
            turnstile_site_key: db_model.turnstile_site_key,
            is_system_builtin: herald_core::domain::client::is_system_builtin_client(&client_id),
            phone_policy: ClientPhonePolicy::from_db_str(&db_model.phone_policy)
                .unwrap_or(ClientPhonePolicy::Disabled),
            allow_phone_read: db_model.allow_phone_read,
            assignment_required: db_model.assignment_required,
            require_mfa: db_model.require_mfa,
            login_url: db_model.login_url,
            default_locale: db_model.default_locale,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListQuery {
    #[serde(default = "default_page")]
    pub page: i64,
    #[serde(default = "default_page_size")]
    pub page_size: i64,
}

fn default_page() -> i64 {
    0
}

fn default_page_size() -> i64 {
    20
}

#[cfg(test)]
mod tests {
    use super::ClientAppUpdateRequest;

    #[test]
    fn first_party_cannot_be_written_through_admin_request() {
        let request = serde_json::from_value::<ClientAppUpdateRequest>(serde_json::json!({
            "isFirstParty": true
        }));
        assert!(
            request.is_err(),
            "isFirstParty must remain an internal-only field"
        );
    }
}
