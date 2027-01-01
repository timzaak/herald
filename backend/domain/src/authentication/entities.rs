use crate::authentication::identity::{CredentialClass, CredentialScope};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use thiserror::Error;
use utoipa::ToSchema;
use uuid::Uuid;

/// Authentication method that established a browser session.
/// Tracked across access/refresh rotation and OAuth/2FA handoffs so target
/// Client Apps with stricter `phone_policy` can require `SsoReauth` (US-SP-008).
#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize, ToSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AuthMethod {
    Password,
    PasswordPhone,
    SmsOtp,
    EmailOtp,
    Passkey,
    Oauth,
    Ldap,
    DeviceCode,
    /// Upgraded via `/api/user/reauth` (Password / TOTP / Passkey) for cross-app SSO.
    Reauth,
    #[default]
    Unknown,
}

impl AuthMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Password => "password",
            Self::PasswordPhone => "password_phone",
            Self::SmsOtp => "sms_otp",
            Self::EmailOtp => "email_otp",
            Self::Passkey => "passkey",
            Self::Oauth => "oauth",
            Self::Ldap => "ldap",
            Self::DeviceCode => "device_code",
            Self::Reauth => "reauth",
            Self::Unknown => "unknown",
        }
    }

    pub fn from_str_or_unknown(raw: &str) -> Self {
        match raw {
            "password" => Self::Password,
            "password_phone" => Self::PasswordPhone,
            "sms_otp" => Self::SmsOtp,
            "email_otp" => Self::EmailOtp,
            "passkey" => Self::Passkey,
            "oauth" => Self::Oauth,
            "ldap" => Self::Ldap,
            "device_code" => Self::DeviceCode,
            "reauth" => Self::Reauth,
            _ => Self::Unknown,
        }
    }

    /// True when the session was established via a phone-based authentication factor.
    pub fn is_phone_auth(self) -> bool {
        matches!(self, Self::SmsOtp | Self::PasswordPhone)
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct BrowserAccessTokenData {
    pub realm_id: String,
    pub client_app_id: Uuid,
    pub user_id: String,
    pub family_id: Uuid,
    pub credential_class: CredentialClass,
    /// Carries `Openid` when the minting exchange requested `openid` (id_token issued); gates the OIDC userinfo endpoint
    pub allowed_scopes: HashSet<CredentialScope>,
    /// Authentication method that established this session family.
    /// `#[serde(default)]` so pre-upgrade sessions deserialize as `AuthMethod::Unknown`.
    #[serde(default)]
    pub auth_method: AuthMethod,
    /// RFC 8707 audience (canonical MCP resource URI); `Some` only for `CredentialClass::Mcp`.
    /// `#[serde(default)]` so pre-MCP families keep parsing.
    #[serde(default)]
    pub audience: Option<String>,
    /// Generation the credential was issued under; stale vs the client_app row = credential dead (disable bumped the column)
    #[serde(default)]
    pub mcp_token_generation: Option<i64>,
    /// CIMD https client identity: `Some` only for CIMD own-canonical MCP credentials (no `client_app`
    /// row; middleware resolves identity from here). `#[serde(default)]` so pre-CIMD tokens keep parsing.
    #[serde(default)]
    pub cimd_client_id: Option<String>,
    /// Per-user revocation epoch at family creation; stale vs current epoch = revoked.
    #[serde(default)]
    pub user_epoch: u64,
    #[serde(default)]
    pub user_client_epoch: u64,
    #[serde(default)]
    pub mfa_verified: bool,
    /// Per-client revocation epoch at family creation; stale vs current epoch = revoked.
    #[serde(default)]
    pub client_epoch: u64,
    pub expires_at: DateTime<Utc>,
}

/// Ownership + lifecycle of one browser-token family (admin "revoke one session" guard): distinguishes
/// cross-realm absence (404, no existence leak) from already-revoked/expired (204 idempotent no-op).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FamilyLifecycle {
    pub user_id: String,
    pub realm_id: String,
    pub revoked: bool,
    pub expired: bool,
}

/// One active session assembled from the family record plus the meta index; legacy families without
/// meta surface `client_app_name`/`user_agent`/`client_ip`/`created_at` as `None`.
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UserSessionSummary {
    pub family_id: Uuid,
    pub realm_id: String,
    pub client_app_id: Uuid,
    pub client_app_name: Option<String>,
    pub credential_class: CredentialClass,
    pub user_agent: Option<String>,
    pub client_ip: Option<String>,
    pub created_at: Option<DateTime<Utc>>,
    pub absolute_expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct BrowserRefreshTokenData {
    pub realm_id: String,
    pub client_app_id: Uuid,
    pub user_id: String,
    pub family_id: Uuid,
    pub successor_digest: Option<String>,
    pub expires_at: DateTime<Utc>,
    pub absolute_expires_at: DateTime<Utc>,
    pub revoked: bool,
}

/// Trusted bindings an MCP refresh must present, all re-verified before new keys are written — a
/// stale (pre-disable) refresh token cannot rotate even if the DB recheck raced a concurrent disable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefreshBinding {
    pub realm_id: String,
    pub client_app_id: Uuid,
    pub audience: String,
    pub mcp_token_generation: i64,
}

#[derive(Debug, Clone, Deserialize, Serialize, ToSchema, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BrowserTokenSet {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_in: u64,
    pub refresh_expires_in: u64,
    pub token_type: String,
}

/// Rotating opaque refresh token + TTL. The access JWT is minted by api-oauth after the family write
/// and never enters Redis (`bt:at:`), keeping the external verification face decoupled.
#[derive(Debug, Clone, PartialEq)]
pub struct ExternalFamilyIssuance {
    pub refresh_token: String,
    pub refresh_expires_in: u64,
}

/// Successor refresh token + remaining TTL; same no-`bt:at:` contract as [`ExternalFamilyIssuance`].
#[derive(Debug, Clone, PartialEq)]
pub struct OpaqueRefreshRotation {
    pub refresh_token: String,
    pub refresh_expires_in: u64,
}

#[derive(Debug, Clone, Error, PartialEq, Eq)]
pub enum RefreshError {
    #[error("refresh token invalid or expired")]
    Invalid,
    #[error("refresh token reuse detected; family revoked")]
    ReuseDetected,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, ToSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TargetOperation {
    ChangePassword,
    ChangeEmail,
    BindAuthenticator,
    RemoveAuthenticator,
    DeleteAccount,
    /// Reauth ticket at the send step; SMS code at the confirm step.
    ChangePhone,
    RemovePhone,
    /// Re-authentication to satisfy a stricter target Client App `phone_policy` on cross-app SSO.
    SsoReauth,
}

impl TargetOperation {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ChangePassword => "change_password",
            Self::ChangeEmail => "change_email",
            Self::BindAuthenticator => "bind_authenticator",
            Self::RemoveAuthenticator => "remove_authenticator",
            Self::DeleteAccount => "delete_account",
            Self::ChangePhone => "change_phone",
            Self::RemovePhone => "remove_phone",
            Self::SsoReauth => "sso_reauth",
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, ToSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReauthFactor {
    Password,
    Totp,
    Passkey,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case", tag = "factor", content = "value")]
pub enum ReauthCredential {
    Password(String),
    Totp(String),
    Passkey {
        challenge_token: String,
        assertion: serde_json::Value,
    },
}

impl From<&ReauthCredential> for ReauthFactor {
    fn from(credential: &ReauthCredential) -> Self {
        match credential {
            ReauthCredential::Password(_) => Self::Password,
            ReauthCredential::Totp(_) => Self::Totp,
            ReauthCredential::Passkey { .. } => Self::Passkey,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct ReauthResult {
    pub factor: ReauthFactor,
    pub verified_at: DateTime<Utc>,
    pub realm_id: String,
    pub client_app_id: Uuid,
    pub user_id: String,
    pub target_operation: TargetOperation,
    pub expires_at: DateTime<Utc>,
    pub consumed: bool,
}
