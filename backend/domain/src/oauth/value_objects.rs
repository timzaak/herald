use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::oauth::entities::ProviderType;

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

/// Apple placeholder suffix (`{sub}@apple.placeholder`), shared by all placeholder consumers and
/// producers; WeChat infra providers still mint theirs by literal — check both when changing values.
pub const APPLE_PLACEHOLDER_EMAIL_SUFFIX: &str = "@apple.placeholder";
/// WeChat / mini-program placeholder suffix (`{union_id|open_id}@wechat.placeholder`), minted by literal
pub const WECHAT_PLACEHOLDER_EMAIL_SUFFIX: &str = "@wechat.placeholder";
/// Facebook placeholder suffix (`{id}@facebook.placeholder`) when Graph `/me` carries no email
pub const FACEBOOK_PLACEHOLDER_EMAIL_SUFFIX: &str = "@facebook.placeholder";

/// Placeholder suffix per provider, `None` for providers that always deliver a real mailbox.
/// Exhaustive on purpose: a new ProviderType variant must force a decision here.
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

/// Known deterministic placeholder emails only — exact suffix matching (no generic ends_with) keeps
/// a real mailbox ending in `.placeholder` from being misclassified.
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

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct OAuthState {
    pub exp: i64,
    #[serde(rename = "csrf")]
    pub csrf_secret: String,
    #[serde(rename = "verifier")]
    pub pkce_code_verifier: String,
    pub redirect_uri: Option<String>,
    pub realm_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct OAuthConfig {
    pub client_id: String,
    pub client_secret: String,
    pub redirect_uri: String,
    #[serde(default)]
    pub scopes: Vec<String>,
}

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

    // WHY: the placeholder predicate gates the bind-real-email flow — a suffix that stops matching
    // strands placeholder users behind the gate, and matching MORE than producers mint misclassifies
    // real mailboxes. Pin the closed list in both directions.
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

    // WHY: every placeholder-minting provider must be listed — api-oauth's provider-owned recovery
    // check builds its expected address from this table.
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
