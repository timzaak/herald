// OAuth value objects

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::oauth::entities::ProviderType;

/// OAuth user information from provider
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
pub struct OAuthUserInfo {
    pub provider_type: ProviderType,
    pub provider_user_id: String,
    pub email: String,
    pub verified: bool,
    pub avatar: Option<String>,
    pub name: Option<String>,
    pub union_id: Option<String>,
    pub open_id: Option<String>,
}

/// Placeholder email suffix minted for Apple identities that returned no
/// address (`{sub}@apple.placeholder`). Shared by every consumer of
/// placeholder addresses (`is_placeholder_email`, provider-owned recovery
/// checks) and by the Apple/Facebook infra producers plus the Apple native
/// entrance; the WeChat infra providers still mint the suffix by literal, so
/// changing these values must be checked against them too.
pub const APPLE_PLACEHOLDER_EMAIL_SUFFIX: &str = "@apple.placeholder";
/// Placeholder email suffix minted for WeChat / mini-program identities
/// (`{union_id|open_id}@wechat.placeholder`). Minted by literal in the WeChat
/// infra providers — see the Apple suffix doc for the shared-table caveat.
pub const WECHAT_PLACEHOLDER_EMAIL_SUFFIX: &str = "@wechat.placeholder";
/// Placeholder email suffix minted for Facebook identities whose Graph
/// `/me` payload carried no `email` (`{id}@facebook.placeholder`).
pub const FACEBOOK_PLACEHOLDER_EMAIL_SUFFIX: &str = "@facebook.placeholder";

/// Placeholder suffix for a provider that synthesizes deterministic
/// placeholder addresses, or `None` for providers that always deliver a real
/// mailbox (and therefore never need a placeholder consumer). Exhaustive on
/// purpose: adding a ProviderType variant must force a decision here.
pub fn placeholder_email_suffix(provider_type: &ProviderType) -> Option<&'static str> {
    match provider_type {
        ProviderType::Apple => Some(APPLE_PLACEHOLDER_EMAIL_SUFFIX),
        ProviderType::WeChat | ProviderType::WeChatMiniProgram => {
            Some(WECHAT_PLACEHOLDER_EMAIL_SUFFIX)
        }
        ProviderType::Facebook => Some(FACEBOOK_PLACEHOLDER_EMAIL_SUFFIX),
        ProviderType::Google
        | ProviderType::GitHub
        | ProviderType::Discord
        | ProviderType::Ldap => None,
    }
}

/// Whether an address is one of the known deterministic placeholder emails a
/// provider-less-email login mints (`*.placeholder`). Exact known-suffix
/// matching (not a generic `.placeholder` ends_with) keeps a real mailbox
/// that merely ends in `.placeholder` from being misclassified, and keeps
/// this predicate in lockstep with the producers via the shared constants.
pub fn is_placeholder_email(email: &str) -> bool {
    let normalized = email.trim().to_ascii_lowercase();
    [
        APPLE_PLACEHOLDER_EMAIL_SUFFIX,
        WECHAT_PLACEHOLDER_EMAIL_SUFFIX,
        FACEBOOK_PLACEHOLDER_EMAIL_SUFFIX,
    ]
    .iter()
    .any(|suffix| normalized.ends_with(suffix))
}

/// OAuth state stored in cookie
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct OAuthState {
    /// Expiration timestamp
    pub exp: i64,
    /// CSRF token
    #[serde(rename = "csrf")]
    pub csrf_secret: String,
    /// PKCE code verifier
    #[serde(rename = "verifier")]
    pub pkce_code_verifier: String,
    /// Redirect URI after OAuth flow
    pub redirect_uri: Option<String>,
    /// Realm ID
    pub realm_id: Option<String>,
}

/// OAuth configuration
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct OAuthConfig {
    pub client_id: String,
    pub client_secret: String,
    pub redirect_uri: String,
    #[serde(default)]
    pub scopes: Vec<String>,
}

/// Provider-specific OAuth configurations
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct OAuthProviderConfigs {
    #[serde(default)]
    pub google: Option<OAuthConfig>,
    #[serde(default)]
    pub github: Option<OAuthConfig>,
    #[serde(default)]
    pub facebook: Option<OAuthConfig>,
    #[serde(default)]
    pub apple: Option<AppleOAuthConfig>,
}

/// Apple OAuth specific configuration (requires JWT signing)
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct AppleOAuthConfig {
    pub client_id: String,
    pub key_id: String,
    pub team_id: String,
    pub private_key: String,
    pub redirect_uri: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    // WHY: the placeholder predicate gates the bind-real-email flow (reauth
    // exemption, notification skipping, frontend interception). A suffix that
    // silently stops matching strands placeholder users behind the gate, and a
    // predicate that matches MORE than the producers mint (e.g. a generic
    // `.placeholder` ends_with) would misclassify real mailboxes. Pin the
    // closed list in both directions.
    #[test]
    fn is_placeholder_email_matches_only_known_suffixes() {
        for email in [
            "sub001@apple.placeholder",
            "wx-union@wechat.placeholder",
            "fb-id@facebook.placeholder",
            "Mixed@Apple.Placeholder",
        ] {
            assert!(
                is_placeholder_email(email),
                "known placeholder suffix must match: {email}"
            );
        }

        for email in [
            "user@example.com",
            "user@apple.placeholder.example.com",
            "user@placeholder",
            "user@xplaceholder",
        ] {
            assert!(
                !is_placeholder_email(email),
                "non-placeholder mailbox must not match: {email}"
            );
        }
    }

    // WHY: every provider that mints placeholders must be listed here — the
    // api-oauth provider-owned recovery check builds its expected address from
    // this table, so an unlisted provider's placeholder could not be reclaimed
    // on a partial first login.
    #[test]
    fn placeholder_email_suffix_covers_exactly_placeholder_minting_providers() {
        for provider in [
            ProviderType::Apple,
            ProviderType::WeChat,
            ProviderType::WeChatMiniProgram,
            ProviderType::Facebook,
        ] {
            assert!(
                placeholder_email_suffix(&provider).is_some(),
                "{provider:?} mints placeholder addresses and must map to a suffix"
            );
        }
        for provider in [
            ProviderType::Google,
            ProviderType::GitHub,
            ProviderType::Discord,
            ProviderType::Ldap,
        ] {
            assert!(
                placeholder_email_suffix(&provider).is_none(),
                "{provider:?} always delivers a real mailbox and must not map to a suffix"
            );
        }
    }
}
