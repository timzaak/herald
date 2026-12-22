// External MCP resource access-token issuance.
//
// The external credential is a short-lived RS256 JWT bound to the resource
// audience: an external server verifies it locally against Herald's public
// JWKS — no introspection, no shared secret. The TTL aligns with the
// browser-token TTL so every "revocation window" story quotes one number,
// and the JWT is deliberately never written to Redis: audience isolation is
// structural (no `bt:at:` record exists), not a check.

use herald_api_base::application::http::server::api_entities::ApiError;
use herald_core::infrastructure::authentication::BROWSER_ACCESS_TOKEN_TTL_SECONDS;
use herald_core::infrastructure::oidc_signing_key::ActiveSigningKey;
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use serde::Serialize;

use crate::oidc_discovery::build_issuer;

#[derive(Debug, Serialize, PartialEq)]
pub struct ExternalAccessTokenClaims {
    /// Per-realm path-style issuer (`{origin}/api/oauth/{realmId}`,
    /// custom-domain aware) — the value an external server's PRM names as
    /// its trusted authorization server.
    pub iss: String,
    pub sub: String,
    /// RFC 8707 audience: the exact whitelist resource URI the flow bound —
    /// never a Herald-side URI (structural audience isolation).
    pub aud: String,
    pub client_id: String,
    /// Granted scope set, space-joined in stable sorted order.
    pub scope: String,
    pub iat: i64,
    /// `iat + BROWSER_ACCESS_TOKEN_TTL_SECONDS` (900s) — the revocation
    /// window upper bound.
    pub exp: i64,
}

/// Assemble the claims (pure): issuer from the realm origin, audience =
/// the exact resource string, TTL = the shared 900s browser-token window.
/// Assemble the claims (pure).
pub(crate) fn build_external_access_claims(
    realm_id: &str,
    client_id: &str,
    user_id: &str,
    resource_uri: &str,
    scope_wire: &str,
    origin: &str,
    now: i64,
) -> ExternalAccessTokenClaims {
    ExternalAccessTokenClaims {
        iss: build_issuer(origin, realm_id),
        sub: user_id.to_string(),
        aud: resource_uri.to_string(),
        client_id: client_id.to_string(),
        scope: scope_wire.to_string(),
        iat: now,
        exp: now.saturating_add(BROWSER_ACCESS_TOKEN_TTL_SECONDS as i64),
    }
}

/// Sign the external access JWT with the platform's active RS256 key and
/// `kid` header (same shape as `issue_id_token`), free of I/O: the caller
/// fetches key/origin BEFORE the family write so a failure never strands
/// a half-issued family.
pub(crate) fn issue_external_access_token(
    claims: ExternalAccessTokenClaims,
    active_key: &ActiveSigningKey,
) -> Result<String, ApiError> {
    let mut header = Header::new(Algorithm::RS256);
    header.kid = Some(active_key.kid.clone());
    let encoding_key =
        EncodingKey::from_rsa_pem(active_key.private_key_pem.as_bytes()).map_err(|error| {
            tracing::error!(%error, "Stored OIDC signing key is not a valid RSA PEM");
            ApiError::internal("Internal server error")
        })?;
    encode(&header, &claims, &encoding_key).map_err(|error| {
        tracing::error!(%error, "Failed to sign external MCP access token");
        ApiError::internal("Internal server error")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // WHY: the claims set is the public contract an external server
    // verifies. `aud` must be the exact resource string and `exp - iat` the
    // pinned 900s window — a drift silently breaks local verification and
    // stretches the revocation window.
    #[test]
    fn external_claims_bind_audience_and_pinned_ttl() {
        let claims = build_external_access_claims(
            "acme",
            "https://mcp.example.com",
            "01900000-0000-7000-8000-000000000001",
            "https://notes.example.com/mcp",
            "notes:read notes:write",
            "https://herald.example.com",
            1_700_000_000,
        );
        assert_eq!(claims.iss, "https://herald.example.com/api/oauth/acme");
        assert_eq!(claims.sub, "01900000-0000-7000-8000-000000000001");
        assert_eq!(claims.aud, "https://notes.example.com/mcp");
        assert_eq!(claims.client_id, "https://mcp.example.com");
        assert_eq!(claims.scope, "notes:read notes:write");
        assert_eq!(claims.exp - claims.iat, 900);
    }
}
