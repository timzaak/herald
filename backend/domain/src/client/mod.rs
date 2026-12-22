pub mod entities;
pub mod ports;
pub mod services;
pub mod validation;
pub mod value_objects;

pub mod cimd;

use crate::client_api_keys::constants::ADMIN_API_CLIENT_ID;

pub use entities::ClientApp;
pub use validation::{
    normalize_origins, validate_icon_url, validate_origin, validate_redirect_uri,
    validate_redirect_uris,
};

pub const ADMIN_WEB_CONSOLE_CLIENT_ID: &str = "admin-web-console";
pub const USER_ACCOUNT_CENTER_CLIENT_ID: &str = "user-account-center";
/// Reserved client_id of the per-realm built-in public MCP client
/// (DEC-mcp-server-007). PKCE-only, `is_first_party = false`, no secret;
/// only `enabled` is administrable and it can never be deleted.
pub const MCP_CLIENT_ID: &str = "herald-mcp";

/// Whether a client_id names the built-in MCP client — the request-side
/// discriminator for the MCP-specific OAuth behaviors (resource binding,
/// RFC 6749 error bodies). Stored-code and request-code sides both resolve
/// through here so the two can never disagree about the client class.
pub fn is_mcp_client(client_id: &str) -> bool {
    client_id == MCP_CLIENT_ID
}

/// Whether a client_id is a CIMD self-asserted https identity: a
/// well-formed https URL with a host and no userinfo, query or fragment,
/// within the size bound. Registered client ids are `[A-Za-z0-9-_.]{3,36}`
/// — the character sets cannot collide with an `https://` URL, so the two
/// client classes stay unambiguous. Shape only: the metadata document
/// itself is validated at authorize time.
pub fn is_cimd_client_id(client_id: &str) -> bool {
    if client_id.len() > crate::security_constants::CIMD_CLIENT_ID_MAX_BYTES {
        return false;
    }
    url::Url::parse(client_id).is_ok_and(|url| https_url_shape_violation(&url).is_none())
}

/// The https-URL hygiene CIMD identities and external MCP resource URIs
/// both enforce: https scheme, non-empty host, no userinfo, no query, no
/// fragment. The byte cap and the error face stay with each caller — this
/// is the shared sub-checks so the rule cannot drift between the CIMD
/// client_id gate and the admin whitelist validator.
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

/// The canonical per-realm MCP resource URI (RFC 8707 audience): the exact
/// string authorize binds into codes, token families carry, and the /mcp
/// middleware compares against. Single source — a per-side retelling would
/// let issuance and verification drift apart silently.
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

/// System-built-in client ids: the two UI clients, the realm's built-in API
/// Key client, and the built-in MCP client. A resource-protection flag —
/// read-only surface for admins, never a user permission.
pub fn is_system_builtin_client(client_id: &str) -> bool {
    is_builtin_first_party_client(client_id)
        || client_id == ADMIN_API_CLIENT_ID
        || client_id == MCP_CLIENT_ID
}
