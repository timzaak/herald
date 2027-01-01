use crate::{
    authentication::entities::AuthMethod,
    authorization::{PrincipalRef, principal::principal_types},
    client::entities::ClientApp,
    client_api_keys::entities::ClientApiKey,
    user::entities::User,
};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fmt;
use utoipa::ToSchema;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, Deserialize, Serialize, ToSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CredentialClass {
    FirstParty,
    CustomUserUi,
    /// OAuth user credential bound to a per-realm MCP resource (RFC 8707 audience). Valid only on
    /// `/mcp/{realmId}`; every browser-facing Bearer surface rejects it, browser credentials never carry it.
    Mcp,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, ToSchema, Hash, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CredentialScope {
    FeatureRead,
    ProfileRead,
    ProfileWriteNickname,
    /// Self-service user-attribute writes. Dedicated scope: reusing ProfileWriteNickname would weld
    /// the capabilities and smuggle writes into CustomUserUi consents that never approved them.
    ProfileWriteAttributes,
    /// Self-service preferred-locale writes (email language). Dedicated scope for the same
    /// reason as ProfileWriteAttributes: consents must choose this capability on its own.
    ProfileWriteLocale,
    ChangePassword,
    ChangeEmail,
    DeleteAccount,
    TotpManage,
    PasskeyManage,
    /// First-party-browser-session-only — deliberately not granted to CustomUserUi credentials
    PhoneManage,
    Logout,
    PointsRead,
    PointsTransactionsRead,
    PurchaseRead,
    PurchaseInitiate,
    PurchaseStatusRead,
    InvoiceRead,
    InvoiceApply,
    SubscriptionRead,
    SubscriptionCancel,
    Openid,
    /// OIDC `phone` scope granted only when `client_app.allow_phone_read == true` and requested in OAuth scope.
    PhoneRead,
    /// MCP self-face read scopes, requested as the wire tokens `mcp:*` (explicit match in OAuth
    /// handlers — the serde names are storage-only).
    McpProfileRead,
    McpPointsRead,
    McpTransactionsRead,
    McpSubscriptionsRead,
    McpAdminRead,
}

/// The credential face a Bearer surface accepts. `BrowserOnly` is the default for every existing
/// `/api/*` route; `McpResource` is the only face that accepts `CredentialClass::Mcp`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExpectedTokenAudience {
    BrowserOnly,
    McpResource(String),
}

/// The five MCP scope wire tokens, in authorize/discovery advertisement order.
pub const MCP_SCOPES_WIRE: [&str; 5] = [
    "mcp:profile:read",
    "mcp:points:read",
    "mcp:transactions:read",
    "mcp:subscriptions:read",
    "mcp:admin:read",
];

/// Scope granted when an MCP authorize request omits `scope`; shared by authorize defaulting,
/// token fallback, and connection-challenge hint so the three never advertise different defaults.
pub const MCP_DEFAULT_SCOPE: &str = "mcp:profile:read";

impl CredentialScope {
    /// Wire token on the MCP authorize/token surface, mapped via explicit matches (never the serde
    /// storage name). `None` for non-MCP scopes.
    pub fn mcp_wire(self) -> Option<&'static str> {
        match self {
            CredentialScope::McpProfileRead => Some("mcp:profile:read"),
            CredentialScope::McpPointsRead => Some("mcp:points:read"),
            CredentialScope::McpTransactionsRead => Some("mcp:transactions:read"),
            CredentialScope::McpSubscriptionsRead => Some("mcp:subscriptions:read"),
            CredentialScope::McpAdminRead => Some("mcp:admin:read"),
            _ => None,
        }
    }

    /// Inverse of [`CredentialScope::mcp_wire`]; any other string (including `openid`) yields `None`.
    pub fn from_mcp_wire(token: &str) -> Option<CredentialScope> {
        match token {
            "mcp:profile:read" => Some(CredentialScope::McpProfileRead),
            "mcp:points:read" => Some(CredentialScope::McpPointsRead),
            "mcp:transactions:read" => Some(CredentialScope::McpTransactionsRead),
            "mcp:subscriptions:read" => Some(CredentialScope::McpSubscriptionsRead),
            "mcp:admin:read" => Some(CredentialScope::McpAdminRead),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct TokenCredentialContext {
    pub client_app_id: Uuid,
    pub client_id: String,
    pub family_id: Uuid,
    pub credential_class: CredentialClass,
    pub allowed_scopes: HashSet<CredentialScope>,
    /// Authentication method that established this browser session family.
    pub auth_method: AuthMethod,
    pub mfa_verified: bool,
    pub user_client_epoch: u64,
    /// RFC 8707 audience; `Some` only for `CredentialClass::Mcp`, `None` for browser credentials
    pub audience: Option<String>,
}

#[derive(Debug, Clone)]
pub enum Identity {
    User(User),
    Client(ClientApp),
    ThirdParty(ClientApiKey),
}

impl Identity {
    pub fn id(&self) -> String {
        match self {
            Self::User(user) => user.id.to_string(),
            Self::Client(client) => client.id.to_string(),
            Self::ThirdParty(api_key) => api_key.id.clone(),
        }
    }

    pub fn realm_id(&self) -> String {
        match self {
            Self::User(user) => user.realm_id.clone(),
            Self::Client(client) => client.realm_id.clone(),
            Self::ThirdParty(api_key) => api_key.realm_id.clone(),
        }
    }

    pub fn user_id(&self) -> String {
        match self {
            Self::User(user) => user.id.to_string(),
            Self::Client(_) => String::new(),
            Self::ThirdParty(_) => String::new(),
        }
    }

    pub fn client_id(&self) -> String {
        match self {
            Self::User(_) => String::new(),
            Self::Client(client) => client.client_id.clone(),
            Self::ThirdParty(_) => String::new(),
        }
    }

    /// Always empty — roles are managed via RBAC (PermissionChecker), never carried on Identity
    pub fn roles(&self) -> Vec<String> {
        vec![]
    }

    /// Own-realm only — no super-admin cross-realm access
    pub fn has_access_to_realm(&self, target_realm_id: &str) -> bool {
        self.realm_id() == target_realm_id
    }

    pub fn as_user(&self) -> Option<&User> {
        match self {
            Self::User(user) => Some(user),
            _ => None,
        }
    }

    pub fn as_client(&self) -> Option<&ClientApp> {
        match self {
            Self::Client(client) => Some(client),
            _ => None,
        }
    }

    pub fn as_third_party(&self) -> Option<&ClientApiKey> {
        match self {
            Self::ThirdParty(api_key) => Some(api_key),
            _ => None,
        }
    }

    pub fn is_user(&self) -> bool {
        matches!(self, Self::User(_))
    }

    pub fn is_client(&self) -> bool {
        matches!(self, Self::Client(_))
    }

    pub fn is_third_party(&self) -> bool {
        matches!(self, Self::ThirdParty(_))
    }

    pub fn principal_ref(&self) -> PrincipalRef {
        match self {
            Self::User(user) => PrincipalRef {
                principal_type: principal_types::USER,
                principal_id: user.id.to_string(),
                realm_id: user.realm_id.clone(),
            },
            Self::Client(client) => PrincipalRef {
                principal_type: principal_types::CLIENT,
                principal_id: client.id.to_string(),
                realm_id: client.realm_id.clone(),
            },
            Self::ThirdParty(api_key) => PrincipalRef {
                principal_type: principal_types::API_KEY,
                principal_id: api_key.id.clone(),
                realm_id: api_key.realm_id.clone(),
            },
        }
    }
}

impl fmt::Display for Identity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::User(user) => write!(
                f,
                "User(id={}, realm_id={}, email={})",
                user.id, user.realm_id, user.email
            ),
            Self::Client(client) => write!(
                f,
                "Client(id={}, realm_id={}, client_id={})",
                client.id, client.realm_id, client.client_id
            ),
            Self::ThirdParty(api_key) => write!(
                f,
                "ThirdParty(id={}, realm_id={}, name={})",
                api_key.id, api_key.realm_id, api_key.name
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::entities::generate_uuid_v7;
    use chrono::Utc;

    #[test]
    fn test_identity_user_realm_access() {
        let realm_id = "test-realm".to_string();
        let user = User {
            id: generate_uuid_v7(),
            realm_id: realm_id.clone(),
            email: "test@example.com".to_string(),
            nickname: None,
            password_hash: None,
            provider_ids: vec![],
            status: crate::user::entities::UserStatus::Normal,
            created_at: Utc::now(),
            updated_at: Utc::now(),
            phone: None,
            phone_version: 0,
            locale: None,
        };

        let identity = Identity::User(user);

        assert_eq!(identity.realm_id(), realm_id);
        assert!(identity.has_access_to_realm(&realm_id));
        assert!(!identity.has_access_to_realm("other-realm"));
        assert!(identity.is_user());
        assert!(!identity.is_client());
        assert!(identity.as_user().is_some());
        assert!(identity.as_client().is_none());
    }

    #[test]
    fn test_identity_client_realm_access() {
        let realm_id = "test-realm".to_string();
        let client = ClientApp {
            id: generate_uuid_v7(),
            realm_id: realm_id.clone(),
            client_id: "test-client".to_string(),
            name: "Test Client".to_string(),
            description: None,
            redirect_uris: vec![],
            allowed_origins: vec![],
            email_verify_return_url: None,
            password_reset_return_url: None,
            browser_refresh_absolute_ttl_seconds: 2_592_000,
            is_first_party: false,
            enabled: true,
            icon_url: None,
            client_secret: None,
            device_code_grant_enabled: false,
            turnstile_enabled: false,
            turnstile_site_key: None,
            turnstile_secret_key: None,
            mcp_token_generation: 0,
            phone_policy: crate::client::entities::ClientPhonePolicy::Inherit,
            allow_phone_read: false,
            assignment_required: false,
            require_mfa: false,
            login_url: None,
            default_locale: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };

        let identity = Identity::Client(client);

        assert_eq!(identity.realm_id(), realm_id);
        assert!(identity.has_access_to_realm(&realm_id));
        assert!(!identity.has_access_to_realm("other-realm"));
        assert!(!identity.is_user());
        assert!(identity.is_client());
        assert!(identity.as_user().is_none());
        assert!(identity.as_client().is_some());
    }

    #[test]
    fn test_identity_third_party_realm_access() {
        use crate::client_api_keys::entities::ClientApiKey;

        let realm_id = "test-realm".to_string();
        let api_key = ClientApiKey {
            id: generate_uuid_v7().to_string(),
            name: "Test API Key".to_string(),
            api_key_hash: "$argon2id$test".to_string(),
            realm_id: realm_id.clone(),
            client_app_id: None,
            enabled: true,
            expires_at: None,
            created_at: Utc::now(),
            last_used_at: None,
        };

        let identity = Identity::ThirdParty(api_key);

        assert_eq!(identity.realm_id(), realm_id);
        assert!(identity.has_access_to_realm(&realm_id));
        assert!(!identity.has_access_to_realm("other-realm"));
        assert!(!identity.is_user());
        assert!(!identity.is_client());
        assert!(identity.is_third_party());
        assert!(identity.as_third_party().is_some());
    }
}
