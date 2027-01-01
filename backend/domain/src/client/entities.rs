use crate::authentication::entities::AuthMethod;
use crate::common::entities::Entity;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

/// Per-Client-App phone policy (narrowing only — can never enable phone features
/// when the realm-level `phone_login` switch is disabled).
#[derive(Debug, Clone, Copy, Default, Deserialize, Serialize, ToSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ClientPhonePolicy {
    /// Inherit the realm `phone_login` switch (default; preserves existing client behavior).
    #[default]
    Inherit,
    /// Disable login, binding, and `/api/user/phone` status exposure for this app.
    Disabled,
    /// Allow first-party binding/status exposure, but disable SMS OTP and phone+password login.
    BindOnly,
    /// Allow SMS OTP login and binding, but disable phone+password login.
    SmsOtpOnly,
    /// Allow phone+password login and binding, but disable SMS OTP login.
    PasswordOnly,
}

impl ClientPhonePolicy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Inherit => "inherit",
            Self::Disabled => "disabled",
            Self::BindOnly => "bind_only",
            Self::SmsOtpOnly => "sms_otp_only",
            Self::PasswordOnly => "password_only",
        }
    }

    pub fn from_db_str(raw: &str) -> Option<Self> {
        match raw {
            "inherit" => Some(Self::Inherit),
            "disabled" => Some(Self::Disabled),
            "bind_only" => Some(Self::BindOnly),
            "sms_otp_only" => Some(Self::SmsOtpOnly),
            "password_only" => Some(Self::PasswordOnly),
            _ => None,
        }
    }

    pub fn allows_sms_otp(self, realm_enabled: bool) -> bool {
        match self {
            Self::Inherit | Self::SmsOtpOnly => realm_enabled,
            Self::Disabled | Self::BindOnly | Self::PasswordOnly => false,
        }
    }

    pub fn allows_phone_password(self, realm_enabled: bool) -> bool {
        match self {
            Self::Inherit | Self::PasswordOnly => realm_enabled,
            Self::Disabled | Self::BindOnly | Self::SmsOtpOnly => false,
        }
    }

    pub fn allows_bind(self, realm_enabled: bool) -> bool {
        match self {
            Self::Inherit | Self::BindOnly | Self::SmsOtpOnly | Self::PasswordOnly => realm_enabled,
            Self::Disabled => false,
        }
    }

    pub fn exposes_phone_status(self) -> bool {
        !matches!(self, Self::Disabled)
    }

    pub fn allows_session_auth_method(self, realm_enabled: bool, auth_method: AuthMethod) -> bool {
        match auth_method {
            AuthMethod::SmsOtp => self.allows_sms_otp(realm_enabled),
            AuthMethod::PasswordPhone => self.allows_phone_password(realm_enabled),
            AuthMethod::Password
            | AuthMethod::EmailOtp
            | AuthMethod::Passkey
            | AuthMethod::Oauth
            | AuthMethod::Ldap
            | AuthMethod::DeviceCode
            | AuthMethod::Reauth
            | AuthMethod::Unknown => true,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, ToSchema, PartialEq)]
pub struct ClientApp {
    pub id: Uuid,
    pub realm_id: String,
    pub client_id: String,
    pub name: String,
    pub description: Option<String>,

    #[schema(example = json!(["https://example.com/callback"]))]
    pub redirect_uris: Vec<String>,
    pub allowed_origins: Vec<String>,
    pub email_verify_return_url: Option<String>,
    pub password_reset_return_url: Option<String>,
    pub browser_refresh_absolute_ttl_seconds: i32,
    pub is_first_party: bool,
    #[schema(example = true)]
    pub enabled: bool,
    pub icon_url: Option<String>,
    pub client_secret: Option<String>,
    pub device_code_grant_enabled: bool,

    // Turnstile (D-PROTECT-01): site/secret keys ignored when `turnstile_enabled` is false
    pub turnstile_enabled: bool,
    pub turnstile_site_key: Option<String>,
    pub turnstile_secret_key: Option<String>,

    /// MCP disable generation (DEC-mcp-server-006), bumped in the same DB update that disables the
    /// built-in MCP client; credentials issued under a stale generation die. Always 0 for non-MCP clients.
    pub mcp_token_generation: i64,

    /// Per-Client-App phone policy narrowing (`inherit`, `disabled`, `bind_only`, `sms_otp_only`, `password_only`).
    #[serde(default)]
    pub phone_policy: ClientPhonePolicy,
    /// Independent authorization for OIDC `phone` scope (`phone_number` / `phone_number_verified`).
    #[serde(default)]
    pub allow_phone_read: bool,
    pub assignment_required: bool,
    pub require_mfa: bool,
    pub login_url: Option<String>,
    /// Optional BCP 47 default locale fallback for SMS templates sent for this client app.
    #[serde(default)]
    pub default_locale: Option<String>,

    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Entity for ClientApp {
    fn id(&self) -> Uuid {
        self.id
    }

    fn created_at(&self) -> DateTime<Utc> {
        self.created_at
    }

    fn updated_at(&self) -> DateTime<Utc> {
        self.updated_at
    }
}

impl ClientApp {
    pub fn id_as_string(&self) -> String {
        self.id.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WHY: US-SP-007 & US-SP-008 — ClientPhonePolicy can only narrow the realm switch,
    /// never widen it, and non-phone authentication methods are never blocked.
    #[test]
    fn client_phone_policy_truth_table_enforces_narrowing_and_non_phone_pass_through() {
        let non_phone_methods = [
            AuthMethod::Password,
            AuthMethod::EmailOtp,
            AuthMethod::Passkey,
            AuthMethod::Oauth,
            AuthMethod::Ldap,
            AuthMethod::DeviceCode,
            AuthMethod::Reauth,
            AuthMethod::Unknown,
        ];

        let cases = [
            // (policy, realm, sms_otp, phone_pw, bind, exposes)
            (ClientPhonePolicy::Inherit, true, true, true, true, true),
            (ClientPhonePolicy::Inherit, false, false, false, false, true),
            (
                ClientPhonePolicy::Disabled,
                true,
                false,
                false,
                false,
                false,
            ),
            (
                ClientPhonePolicy::Disabled,
                false,
                false,
                false,
                false,
                false,
            ),
            (ClientPhonePolicy::BindOnly, true, false, false, true, true),
            (
                ClientPhonePolicy::BindOnly,
                false,
                false,
                false,
                false,
                true,
            ),
            (ClientPhonePolicy::SmsOtpOnly, true, true, false, true, true),
            (
                ClientPhonePolicy::SmsOtpOnly,
                false,
                false,
                false,
                false,
                true,
            ),
            (
                ClientPhonePolicy::PasswordOnly,
                true,
                false,
                true,
                true,
                true,
            ),
            (
                ClientPhonePolicy::PasswordOnly,
                false,
                false,
                false,
                false,
                true,
            ),
        ];

        for (policy, realm, sms, pw, bind, exposes) in cases {
            assert_eq!(
                policy.allows_sms_otp(realm),
                sms,
                "{policy:?} realm={realm}"
            );
            assert_eq!(
                policy.allows_phone_password(realm),
                pw,
                "{policy:?} realm={realm}"
            );
            assert_eq!(policy.allows_bind(realm), bind, "{policy:?} realm={realm}");
            assert_eq!(policy.exposes_phone_status(), exposes, "{policy:?} exposes");
            assert_eq!(
                policy.allows_session_auth_method(realm, AuthMethod::SmsOtp),
                sms,
                "{policy:?} session SmsOtp realm={realm}"
            );
            assert_eq!(
                policy.allows_session_auth_method(realm, AuthMethod::PasswordPhone),
                pw,
                "{policy:?} session PasswordPhone realm={realm}"
            );
            for method in non_phone_methods {
                assert!(
                    policy.allows_session_auth_method(realm, method),
                    "{policy:?} must allow non-phone method {method:?}"
                );
            }
            assert_eq!(
                ClientPhonePolicy::from_db_str(policy.as_str()),
                Some(policy)
            );
        }

        assert_eq!(ClientPhonePolicy::from_db_str("invalid"), None);
    }
}
