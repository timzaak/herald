//! OIDC id_token issuance: signs the minimal fixed claim set (PRD-pinned) with the active RS256
//! key at code-exchange time, inheriting every gate the code itself passed through.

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
    /// OIDC `phone` scope claims (OIDC Core §5.4), emitted only when both
    /// `client_app.allow_phone_read` and `scope` containing `phone` hold.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phone_number: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phone_number_verified: Option<bool>,
    /// Flat user-attribute claims: only third-party-visible attributes with values enter. An empty
    /// map is skipped at serialization (pre-attribute tokens stay byte-identical); names are
    /// reserved-screened at declaration so a flattened claim can never collide with a fixed claim.
    #[serde(flatten, skip_serializing_if = "BTreeMap::is_empty")]
    pub attributes: BTreeMap<String, serde_json::Value>,
}

/// Only Normal counts as a verified mailbox; WaitVerified users still authenticate
/// (mid-verification) and must be reported honestly. Forbidden/Deleted never reach issuance.
pub(crate) fn email_verified_from_status(status: &UserStatus) -> bool {
    matches!(status, UserStatus::Normal)
}

/// Resolves the OIDC `email_verified` claim from both account status and persisted
/// `account.email_verified` proof so realms with `email_verification_required = false`
/// do not emit `email_verified: true` for unverified self-registered accounts.
pub(crate) async fn resolve_email_verified(
    state: &AppState,
    user: &User,
) -> Result<bool, ApiError> {
    if !email_verified_from_status(&user.status) {
        return Ok(false);
    }
    match state.user_repository.is_email_verified(user.id).await {
        Ok(verified) => Ok(verified),
        Err(CoreError::NotFound) => Ok(false),
        Err(error) => {
            tracing::error!(%error, user_id = %user.id, "OIDC email_verified lookup failed");
            Err(ApiError::internal("Internal server error"))
        }
    }
}

/// Shared by id_token and userinfo so the two identity surfaces cannot drift; a missing profile
/// omits the claim rather than reporting an empty nickname.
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

/// Shared by id_token issuance and userinfo (US-UA-004) — the same read so the surfaces cannot
/// drift. Only `thirdPartyVisible` attributes with values enter (DEC-user-attributes-006: passive exposure is opt-in).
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

/// Signs the RS256 JWT with the key id in the header so clients pick the right JWKS entry.
/// Free of I/O by design: the caller fetches the nickname/key/origin/attribute inputs
/// concurrently before the token family is written.
#[allow(clippy::too_many_arguments)]
pub(crate) fn issue_id_token(
    realm_id: &str,
    client_id: &str,
    user: &User,
    email_verified: bool,
    nickname: Option<String>,
    nonce: Option<String>,
    phone_scope_granted: bool,
    attribute_claims: BTreeMap<String, serde_json::Value>,
    active_key: &ActiveSigningKey,
    origin: &str,
) -> Result<String, ApiError> {
    let now = chrono::Utc::now().timestamp();
    let (phone_number, phone_number_verified) = if phone_scope_granted {
        match user.phone.as_ref() {
            Some(e164) => (Some(e164.clone()), Some(true)),
            None => (None, None),
        }
    } else {
        (None, None)
    };
    let claims = OidcIdTokenClaims {
        iss: build_issuer(origin, realm_id),
        sub: user.id.to_string(),
        aud: client_id.to_string(),
        exp: now.saturating_add(OIDC_ID_TOKEN_TTL_SECONDS),
        iat: now,
        email: user.email.clone(),
        email_verified,
        nickname,
        nonce,
        phone_number,
        phone_number_verified,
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

    // email_verified is an identity assertion other systems trust; only a Normal (post-verification) account may report true.
    #[test]
    fn email_verified_is_true_only_for_normal_status() {
        assert!(email_verified_from_status(&UserStatus::Normal));
        assert!(!email_verified_from_status(&UserStatus::WaitVerified));
        assert!(!email_verified_from_status(&UserStatus::Forbidden));
        assert!(!email_verified_from_status(&UserStatus::Deleted));
    }

    // A custom attribute named like a fixed claim would emit duplicate JSON keys (strict clients
    // reject that). The struct literals stop compiling when a fixed claim is added, forcing the
    // reserved list to be revisited instead of leaving the collision to production.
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
            phone_number: None,
            phone_number_verified: None,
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
            "phone_number",
            "phone_number_verified",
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
            phone_number: None,
            phone_number_verified: None,
            attributes: BTreeMap::new(),
        };
        for name in [
            "sub",
            "email",
            "email_verified",
            "nickname",
            "phone_number",
            "phone_number_verified",
        ] {
            assert!(
                is_reserved_attribute_name(name),
                "fixed userinfo claim '{name}' is missing from RESERVED_ATTRIBUTE_NAMES"
            );
        }
    }
}
