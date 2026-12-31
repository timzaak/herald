// Single source of truth for the `totp:temp:{token}` login second-factor
// session, written by every first-factor entry point and read by
// verify-totp/verify-passkey. Keys are snake_case, matching the writers'
// json! keys — do not add rename_all; the wire shape is shared by all six
// writers at once.

use herald_core::domain::authentication::AuthMethod;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::ldap_login::PendingLdapLink;

#[derive(Serialize, Deserialize)]
pub(crate) struct TempSessionData {
    pub(crate) user_id: String,
    pub(crate) realm_id: String,
    /// The entry client app's client_id; the client context required to
    /// complete the login. Required — a session without it cannot finish.
    pub(crate) client_id: String,
    pub(crate) client_app_id: Uuid,
    pub(crate) client_ip: String,
    pub(crate) flow: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) oauth_client_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) redirect_uri: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) pending_ldap_link: Option<PendingLdapLink>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) auth_method: Option<AuthMethod>,
}

pub(crate) fn temp_session_key(token: &str) -> String {
    format!("totp:temp:{token}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use herald_core::domain::authentication::AuthMethod;

    // Business intent (US-ESI-002 场景 1 / US-ESI-009 场景 1): the temp session
    // must carry the client context needed to finish the login. These tests pin
    // the struct against all six writer shapes — if it stops consuming any
    // writer's wire form (or a required key becomes optional/null-tolerant),
    // login completion breaks.

    const APP_ID: &str = "01890a94-1111-7111-8111-111111111111";

    #[test]
    fn deserializes_every_existing_writer_shape() {
        // #1 password login (login.rs): auth_method always, oauth triple only when present.
        let password_with_oauth = serde_json::json!({
            "user_id": "u-1", "realm_id": "r-1", "client_id": "console",
            "client_app_id": APP_ID, "client_ip": "1.2.3.4", "flow": "custom_user_ui",
            "auth_method": "password",
            "oauth_client_id": "third-party", "redirect_uri": "https://app/cb", "state": "s1",
        });
        let s: TempSessionData =
            serde_json::from_value(password_with_oauth).expect("password writer shape");
        assert_eq!(s.client_id, "console");
        assert_eq!(s.oauth_client_id.as_deref(), Some("third-party"));
        assert_eq!(s.auth_method, Some(AuthMethod::Password));

        // #2 email OTP login (email_otp.rs): never writes any oauth key.
        let email_otp = serde_json::json!({
            "user_id": "u-2", "realm_id": "r-1", "client_id": "console",
            "client_app_id": APP_ID, "client_ip": "1.2.3.4", "flow": "custom_user_ui",
            "auth_method": "email_otp",
        });
        let s: TempSessionData = serde_json::from_value(email_otp).expect("email_otp writer shape");
        assert_eq!(s.oauth_client_id, None);
        assert_eq!(s.redirect_uri, None);
        assert_eq!(s.state, None);
        assert_eq!(s.auth_method, Some(AuthMethod::EmailOtp));

        // #3 realm LDAP login (ldap_login.rs): pending_ldap_link rides along.
        let ldap = serde_json::json!({
            "user_id": "u-3", "realm_id": "r-1", "client_id": "console",
            "client_app_id": APP_ID, "client_ip": "1.2.3.4", "flow": "custom_user_ui",
            "auth_method": "ldap",
            "pending_ldap_link": {"dn": "cn=alice,dc=example,dc=com", "email": "a@example.com"},
        });
        let s: TempSessionData = serde_json::from_value(ldap).expect("ldap writer shape");
        let link = s.pending_ldap_link.expect("ldap link present");
        assert_eq!(link.dn, "cn=alice,dc=example,dc=com");
        assert_eq!(link.email.as_deref(), Some("a@example.com"));

        // #4 SMS OTP login (sms_otp.rs): same conditional triple as password.
        let sms = serde_json::json!({
            "user_id": "u-4", "realm_id": "r-1", "client_id": "console",
            "client_app_id": APP_ID, "client_ip": "1.2.3.4", "flow": "custom_user_ui",
            "auth_method": "sms_otp", "oauth_client_id": "spa", "redirect_uri": "https://spa/cb",
        });
        let s: TempSessionData = serde_json::from_value(sms).expect("sms_otp writer shape");
        assert_eq!(s.oauth_client_id.as_deref(), Some("spa"));
        assert_eq!(s.state, None);
        assert_eq!(s.auth_method, Some(AuthMethod::SmsOtp));

        // #5 OAuth callback 2FA (api-oauth callback.rs): downstream triple, oauth method.
        let oauth_cb = serde_json::json!({
            "user_id": "u-5", "realm_id": "r-1", "client_id": "console",
            "client_app_id": APP_ID, "client_ip": "", "flow": "custom_user_ui",
            "auth_method": "oauth",
            "oauth_client_id": "downstream", "redirect_uri": "https://down/cb", "state": "st",
        });
        let s: TempSessionData = serde_json::from_value(oauth_cb).expect("callback writer shape");
        assert_eq!(s.auth_method, Some(AuthMethod::Oauth));
        assert_eq!(s.redirect_uri.as_deref(), Some("https://down/cb"));

        // #6 enterprise MFA (start_mfa): exactly the six required keys.
        let enterprise = serde_json::json!({
            "user_id": "u-6", "realm_id": "r-1", "client_id": "org-entry-app",
            "client_app_id": APP_ID, "client_ip": "", "flow": "enterprise",
        });
        let s: TempSessionData =
            serde_json::from_value(enterprise).expect("enterprise writer shape");
        assert_eq!(s.flow, "enterprise");
        assert_eq!(s.client_ip, "");
        assert_eq!(s.auth_method, None);
    }

    #[test]
    fn client_id_is_required_and_never_null() {
        // A null or absent client_id must fail deserialization loudly (500 at
        // the reader) instead of silently completing the login without a client.
        let null_client = serde_json::json!({
            "user_id": "u-1", "realm_id": "r-1", "client_id": null,
            "client_app_id": APP_ID, "client_ip": "", "flow": "enterprise",
        });
        let result: Result<TempSessionData, _> = serde_json::from_value(null_client);
        assert!(result.is_err(), "null client_id must not deserialize");

        let missing_client = serde_json::json!({
            "user_id": "u-1", "realm_id": "r-1",
            "client_app_id": APP_ID, "client_ip": "", "flow": "enterprise",
        });
        let result: Result<TempSessionData, _> = serde_json::from_value(missing_client);
        assert!(
            result.is_err(),
            "missing client_id key must not deserialize"
        );
    }

    #[test]
    fn enterprise_session_serializes_the_six_key_wire_shape() {
        // Mirrors start_mfa's construction: optionals all None → exactly the
        // six-key wire shape.
        let session = TempSessionData {
            user_id: "u-6".to_string(),
            realm_id: "r-1".to_string(),
            client_id: "org-entry-app".to_string(),
            client_app_id: Uuid::parse_str(APP_ID).unwrap(),
            client_ip: String::new(),
            flow: "enterprise".to_string(),
            oauth_client_id: None,
            redirect_uri: None,
            state: None,
            pending_ldap_link: None,
            auth_method: None,
        };

        let payload = serde_json::to_value(&session).expect("enterprise session must serialize");
        let object = payload.as_object().expect("session is a JSON object");
        let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            vec![
                "client_app_id",
                "client_id",
                "client_ip",
                "flow",
                "realm_id",
                "user_id"
            ],
            "enterprise sessions serialize exactly the six legacy keys"
        );
        assert!(
            !object["client_id"].as_str().unwrap_or("").is_empty(),
            "client_id is the entry app's real client_id, never empty"
        );

        let bytes = serde_json::to_vec(&session).unwrap();
        let back: TempSessionData = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(back.user_id, session.user_id);
        assert_eq!(back.client_id, session.client_id);
        assert_eq!(back.flow, "enterprise");
    }
}
