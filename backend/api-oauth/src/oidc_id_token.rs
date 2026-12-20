//! OIDC id_token issuance.
//!
//! Signs the minimal fixed claim set (PRD-pinned — nothing added, nothing
//! removed) with the platform's active RS256 key. Issuance happens at
//! authorization-code exchange time, so it inherits every gate the code
//! itself passed through: login consent, second factors, client enablement.

use herald_api_base::application::http::server::api_entities::ApiError;
use herald_api_base::application::http::state::AppState;
use herald_core::domain::audit::{
    ActorType, AuditAction, AuditCategory, AuditEventRepository, AuditResult, AuditTargetType,
    NewAuditEvent,
};
use herald_core::domain::common::entities::app_errors::CoreError;
use herald_core::domain::security_constants::OIDC_ID_TOKEN_TTL_SECONDS;
use herald_core::domain::user::{User, UserRepository, UserStatus};
use herald_core::infrastructure::oidc_signing_key::ActiveSigningKey;
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use serde::Serialize;
use std::collections::BTreeMap;

use crate::oidc_discovery::build_issuer;

#[derive(Debug, Serialize)]
pub struct OidcIdTokenClaims {
    pub iss: String,
    pub sub: String,
    pub aud: String,
    pub exp: i64,
    pub iat: i64,
    pub email: String,
    pub email_verified: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nickname: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nonce: Option<String>,
    /// Flat user-attribute claims (user-attributes): only attributes
    /// declared third-party-visible AND carrying values enter. The map is
    /// empty for realms without visible attribute values — an empty map
    /// is skipped at serialization, so those tokens stay byte-identical
    /// to the pre-attribute issuance. Attribute names are reserved-name
    /// screened at declaration time, so a flattened claim can never
    /// collide with the fixed claims above or standard claim names.
    #[serde(flatten, skip_serializing_if = "BTreeMap::is_empty")]
    pub attributes: BTreeMap<String, serde_json::Value>,
}

/// Only Normal counts as a verified mailbox; WaitVerified users still
/// authenticate (they may be mid-verification) and must be reported honestly.
/// Forbidden/Deleted never reach issuance — the exchange rejects them first.
pub(crate) fn email_verified_from_status(status: &UserStatus) -> bool {
    matches!(status, UserStatus::Normal)
}

/// The user's nickname, shared by id_token issuance and userinfo so the two
/// identity surfaces cannot drift. The nickname lives on the profile row and
/// may be absent; a missing profile omits the claim rather than reporting an
/// empty nickname.
pub(crate) async fn profile_nickname(
    state: &AppState,
    user: &User,
) -> Result<Option<String>, ApiError> {
    match state.user_repository.get_profile(user.id).await {
        Ok(profile) => Ok(profile.nickname),
        Err(CoreError::NotFound) => Ok(None),
        Err(error) => {
            tracing::error!(%error, user_id = %user.id, "OIDC profile lookup failed");
            Err(ApiError::internal("Internal server error"))
        }
    }
}

/// The third-party-visible attribute claim map shared by id_token
/// issuance and userinfo (user-attributes, US-UA-004) — the same read, so
/// the two identity surfaces cannot drift (same pattern as
/// [`profile_nickname`]). Only `thirdPartyVisible` attributes with values
/// are included (DEC-user-attributes-006: passive exposure is opt-in).
pub(crate) async fn third_party_attribute_claims(
    state: &AppState,
    user: &User,
) -> Result<BTreeMap<String, serde_json::Value>, ApiError> {
    state
        .user_attribute_service
        .third_party_claims(&user.realm_id, user.id)
        .await
        .map_err(|error| {
            tracing::error!(%error, user_id = %user.id, "OIDC attribute claim lookup failed");
            ApiError::internal("Internal server error")
        })
}

/// Assemble the claims and sign the RS256 JWT with the key id in the header
/// so clients pick the right JWKS entry. Free of I/O by design: the caller
/// (`token.rs`) fetches the nickname/key/origin/attribute-claim inputs
/// concurrently before the token family is written.
#[allow(clippy::too_many_arguments)]
pub(crate) fn issue_id_token(
    realm_id: &str,
    client_id: &str,
    user: &User,
    nickname: Option<String>,
    nonce: Option<String>,
    attribute_claims: BTreeMap<String, serde_json::Value>,
    active_key: &ActiveSigningKey,
    origin: &str,
) -> Result<String, ApiError> {
    let now = chrono::Utc::now().timestamp();
    let claims = OidcIdTokenClaims {
        iss: build_issuer(origin, realm_id),
        sub: user.id.to_string(),
        aud: client_id.to_string(),
        exp: now.saturating_add(OIDC_ID_TOKEN_TTL_SECONDS),
        iat: now,
        email: user.email.clone(),
        email_verified: email_verified_from_status(&user.status),
        nickname,
        nonce,
        attributes: attribute_claims,
    };

    let mut header = Header::new(Algorithm::RS256);
    header.kid = Some(active_key.kid.clone());
    let encoding_key =
        EncodingKey::from_rsa_pem(active_key.private_key_pem.as_bytes()).map_err(|error| {
            tracing::error!(%error, "Stored OIDC signing key is not a valid RSA PEM");
            ApiError::internal("Internal server error")
        })?;
    encode(&header, &claims, &encoding_key).map_err(|error| {
        tracing::error!(%error, "Failed to sign OIDC id_token");
        ApiError::internal("Internal server error")
    })
}

/// Best-effort `oidc.id_token_issue` audit — never blocks the exchange.
pub(crate) async fn audit_id_token_issued(
    state: &AppState,
    realm_id: &str,
    user: &User,
    client_id: &str,
    ip: &str,
) {
    if let Err(error) = state
        .audit_event_repository
        .create(NewAuditEvent {
            realm_id: realm_id.to_string(),
            category: AuditCategory::OAuth,
            action: AuditAction::OidcIdTokenIssue,
            actor_id: user.id.to_string(),
            actor_type: Some(ActorType::User),
            actor_name: Some(user.email.clone()),
            target_type: AuditTargetType::User,
            target_id: user.id.to_string(),
            target_name: Some(user.email.clone()),
            result: AuditResult::Success,
            details: Some(serde_json::json!({
                "client_id": client_id,
            })),
            ip_address: Some(ip.to_string()),
            user_agent: None,
            trace_id: None,
        })
        .await
    {
        tracing::warn!(%error, "Failed to record OIDC id_token issue audit event");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // WHY: email_verified is an identity assertion other systems trust; the
    // mapping from the account status machine must stay honest — only a
    // Normal (post-verification) account may report true.
    #[test]
    fn email_verified_is_true_only_for_normal_status() {
        assert!(email_verified_from_status(&UserStatus::Normal));
        assert!(!email_verified_from_status(&UserStatus::WaitVerified));
        assert!(!email_verified_from_status(&UserStatus::Forbidden));
        assert!(!email_verified_from_status(&UserStatus::Deleted));
    }

    // WHY: the flattened attribute map serializes alongside the fixed
    // claims — a custom attribute named like a fixed claim would emit
    // duplicate JSON keys in id_token/userinfo, and strict clients reject
    // that. Declaration-time screening relies on
    // RESERVED_ATTRIBUTE_NAMES covering every fixed field; the struct
    // literals below stop compiling when a fixed claim is added, forcing
    // the reserved list in herald_core::domain::user_attributes to be
    // revisited instead of leaving the collision to production.
    #[test]
    fn fixed_oidc_claims_are_all_reserved_attribute_names() {
        use herald_core::domain::user_attributes::is_reserved_attribute_name;

        let _ = OidcIdTokenClaims {
            iss: String::new(),
            sub: String::new(),
            aud: String::new(),
            exp: 0,
            iat: 0,
            email: String::new(),
            email_verified: false,
            nickname: None,
            nonce: None,
            attributes: BTreeMap::new(),
        };
        for name in [
            "iss",
            "sub",
            "aud",
            "exp",
            "iat",
            "email",
            "email_verified",
            "nickname",
            "nonce",
        ] {
            assert!(
                is_reserved_attribute_name(name),
                "fixed id_token claim '{name}' is missing from RESERVED_ATTRIBUTE_NAMES"
            );
        }

        let _ = crate::oidc_userinfo::OidcUserInfoResponse {
            sub: String::new(),
            email: String::new(),
            email_verified: false,
            nickname: None,
            attributes: BTreeMap::new(),
        };
        for name in ["sub", "email", "email_verified", "nickname"] {
            assert!(
                is_reserved_attribute_name(name),
                "fixed userinfo claim '{name}' is missing from RESERVED_ATTRIBUTE_NAMES"
            );
        }
    }
}
