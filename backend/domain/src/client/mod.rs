pub mod entities;
pub mod ports;
pub mod services;
pub mod validation;
pub mod value_objects;

pub mod cimd;

use crate::client_api_keys::constants::ADMIN_API_CLIENT_ID;

pub use entities::{ClientApp, ClientPhonePolicy};
pub use validation::{
    normalize_origins, validate_icon_url, validate_origin, validate_redirect_uri,
    validate_redirect_uris,
};

pub const ADMIN_WEB_CONSOLE_CLIENT_ID: &str = "admin-web-console";
pub const USER_ACCOUNT_CENTER_CLIENT_ID: &str = "user-account-center";
/// Reserved client_id of the per-realm built-in public MCP client (DEC-mcp-server-007): PKCE-only,
/// not first-party, no secret; only `enabled` is administrable, never deletable.
pub const MCP_CLIENT_ID: &str = "herald-mcp";

/// Request-side discriminator for the MCP-specific OAuth behaviors (resource binding, RFC 6749
/// error bodies); stored-code and request-code sides both resolve here so they cannot disagree.
pub fn is_mcp_client(client_id: &str) -> bool {
    client_id == MCP_CLIENT_ID
}

/// A CIMD self-asserted https identity: a well-formed https URL within the size bound. Registered
/// client ids are `[A-Za-z0-9-_.]{3,36}` — the character sets cannot collide with an `https://` URL.
/// Shape only; the metadata document is validated at authorize time.
pub fn is_cimd_client_id(client_id: &str) -> bool {
    if client_id.len() > crate::security_constants::CIMD_CLIENT_ID_MAX_BYTES {
        return false;
    }
    url::Url::parse(client_id).is_ok_and(|url| https_url_shape_violation(&url).is_none())
}

/// Shared https-URL hygiene for CIMD identities and external MCP resource URIs, so the rule cannot
/// drift between the client_id gate and the whitelist validator. Byte cap/error face stay with each caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HttpsUrlShapeViolation {
    NotHttps,
    NoHost,
    HasUserInfo,
    HasQueryOrFragment,
}

pub fn https_url_shape_violation(url: &url::Url) -> Option<HttpsUrlShapeViolation> {
    if url.scheme() != "https" {
        return Some(HttpsUrlShapeViolation::NotHttps);
    }
    if url.host_str().is_none_or(|host| host.is_empty()) {
        return Some(HttpsUrlShapeViolation::NoHost);
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Some(HttpsUrlShapeViolation::HasUserInfo);
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Some(HttpsUrlShapeViolation::HasQueryOrFragment);
    }
    None
}

/// Canonical per-realm MCP resource URI (RFC 8707 audience) — the exact string authorize binds into
/// codes, token families carry, and the /mcp middleware compares. Single source: no drift.
pub fn mcp_resource_uri(origin: &str, realm_id: &str) -> String {
    format!("{origin}/mcp/{realm_id}")
}

/// The RFC 9728 protected-resource metadata URL advertising the MCP
/// endpoint (the `resource_metadata` challenge parameter).
pub fn mcp_prm_uri(origin: &str, realm_id: &str) -> String {
    format!("{origin}/.well-known/oauth-protected-resource/mcp/{realm_id}")
}

pub fn is_builtin_first_party_client(client_id: &str) -> bool {
    matches!(
        client_id,
        ADMIN_WEB_CONSOLE_CLIENT_ID | USER_ACCOUNT_CENTER_CLIENT_ID
    )
}

/// System-built-in client ids (two UI clients, built-in API-key client, built-in MCP client) — a
/// resource-protection flag for admins, never a user permission.
pub fn is_system_builtin_client(client_id: &str) -> bool {
    is_builtin_first_party_client(client_id)
        || client_id == ADMIN_API_CLIENT_ID
        || client_id == MCP_CLIENT_ID
}
