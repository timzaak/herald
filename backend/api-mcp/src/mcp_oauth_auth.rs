// OAuth resource-server authentication + scope preflight for /mcp/{realmId}.
// Bearer MCP-user-token only (browser credentials rejected by the audience gate in
// `authenticate_bearer_for`). Pre-rmcp failures render RFC 9728-aware WWW-Authenticate
// challenges so agent clients can bootstrap the browser authorization flow.

use axum::{
    body::Body,
    extract::{FromRequestParts, Request, State},
    http::{StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use herald_api_base::application::http::auth::identity_middleware::authenticate_bearer_for;
use herald_api_base::application::http::auth::util::ClientIp;
use herald_api_base::application::http::common::public_helper::{
    realm_exists, realm_public_url_parts,
};
use herald_api_base::application::http::rate_limit::{RateLimitConfig, rate_limit};
use herald_api_base::application::http::state::AppState;
use herald_core::domain::authentication::{CredentialScope, ExpectedTokenAudience};
use herald_core::domain::client::{mcp_prm_uri, mcp_resource_uri};
use serde::Deserializer as _;
use serde_json::json;
use std::collections::HashSet;
use tracing::{info, warn};

/// Key is the authenticated user scoped to the realm, so quotas never leak across
/// users/realms; enforced in dev/test so scenario suites exercise the real path.
pub const MCP_RATE_LIMIT: RateLimitConfig = RateLimitConfig {
    max_requests: 60,
    window_secs: 60,
    enforce_in_dev: true,
};

/// Per-IP, pre-auth: the pre-auth path costs two DB reads per request. 120/60s = 2× the per-user
/// quota so a single user behind a shared egress IP is never throttled while credential stuffing
/// is bounded. Not enforced in dev: oneshot test requests share one (empty) IP key.
pub const MCP_TRANSPORT_IP_RATE_LIMIT: RateLimitConfig = RateLimitConfig {
    max_requests: 120,
    window_secs: 60,
    enforce_in_dev: false,
};

/// JSON-RPC POST body buffer ceiling, unified with rmcp's own limit.
const MCP_MAX_BODY_BYTES: usize = 1024 * 1024;

/// Marker for an authenticated `tools/call` whose scope preflight passed; the handler re-checks
/// tool-name equality — a missing/drifted marker is an internal contract error, never a silent downgrade.
#[derive(Debug, Clone)]
pub struct ScopePreflight {
    pub tool: &'static str,
}

#[derive(Debug)]
enum PreflightError {
    /// Unparseable JSON envelope.
    Malformed,
    /// JSON-RPC batch array: rejected whole, nothing dispatched.
    Batch,
    /// Duplicate object keys anywhere (serde Value would silently collapse them).
    DuplicateKeys,
    /// Known self tool called without its required scope.
    InsufficientScope(&'static str),
}

/// Every known tool requires its transport-level MCP scope; unknown names pass through to
/// rmcp's unknown-tool error. Admin tools additionally require tool-layer RBAC.
fn required_scope_for_tool(name: &str) -> Option<(&'static str, CredentialScope)> {
    match name {
        "get_my_profile" => Some(("get_my_profile", CredentialScope::McpProfileRead)),
        "get_my_points_balance" => Some(("get_my_points_balance", CredentialScope::McpPointsRead)),
        "list_my_points_transactions" => Some((
            "list_my_points_transactions",
            CredentialScope::McpTransactionsRead,
        )),
        "list_my_subscriptions" => Some((
            "list_my_subscriptions",
            CredentialScope::McpSubscriptionsRead,
        )),
        "query_users" => Some(("query_users", CredentialScope::McpAdminRead)),
        "get_points_balance" => Some(("get_points_balance", CredentialScope::McpAdminRead)),
        "list_points_transactions" => {
            Some(("list_points_transactions", CredentialScope::McpAdminRead))
        }
        "list_audit_logs" => Some(("list_audit_logs", CredentialScope::McpAdminRead)),
        "get_realm_config_status" => {
            Some(("get_realm_config_status", CredentialScope::McpAdminRead))
        }
        _ => None,
    }
}

/// Anything else is not this endpoint's shape — the router rejects most; the middleware re-checks defensively.
fn realm_from_path(path: &str) -> Option<&str> {
    let rest = path.strip_prefix("/mcp/")?;
    if rest.is_empty() || rest.contains('/') {
        return None;
    }
    Some(rest)
}

/// Per-request DNS-rebinding gate replacing rmcp's static allowed-hosts (which cannot track
/// runtime custom domains): the request Host must equal the realm's canonical origin host —
/// the same origin the audience binding uses — or a loopback literal. The Host never feeds the audience.
fn host_is_acceptable(host_header: &str, canonical_origin: &str) -> bool {
    let Ok(authority) = axum::http::uri::Authority::try_from(host_header.trim()) else {
        return false;
    };
    let request_host = authority.host().to_ascii_lowercase();
    if request_host == "localhost" {
        return true;
    }
    // `Authority::host()` keeps brackets on IPv6 literals while `IpAddr::from_str` rejects them —
    // unbracket only for the parse; the origin comparison stays bracketed on both sides.
    let ip_literal = request_host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(&request_host);
    if let Ok(ip) = ip_literal.parse::<std::net::IpAddr>()
        && ip.is_loopback()
    {
        return true;
    }
    let Ok(origin_url) = url::Url::parse(canonical_origin) else {
        return false;
    };
    origin_url
        .host_str()
        .is_some_and(|host| host.eq_ignore_ascii_case(&request_host))
}

fn bearer_challenge(resource_metadata: &str, error: Option<&str>, scope: Option<&str>) -> String {
    let mut value = format!("Bearer resource_metadata=\"{resource_metadata}\"");
    if let Some(error) = error {
        value.push_str(&format!(", error=\"{error}\""));
    }
    if let Some(scope) = scope {
        value.push_str(&format!(", scope=\"{scope}\""));
    }
    value
}

fn challenge_body(error: &str, description: &str) -> Body {
    Body::from(
        json!({
            "error": error,
            "error_description": description,
        })
        .to_string(),
    )
}

/// The WWW-Authenticate value embeds the configured origin, which an operator could set
/// non-ASCII — answering 500 beats panicking the connection on every unauthenticated request.
fn challenge_response(
    status: StatusCode,
    challenge: String,
    error: &str,
    description: &str,
) -> Response {
    match header::HeaderValue::from_str(&challenge) {
        Ok(value) => Response::builder()
            .status(status)
            .header(header::WWW_AUTHENTICATE, value)
            .header(header::CONTENT_TYPE, "application/json")
            .body(challenge_body(error, description))
            .expect("static challenge response parts"),
        Err(_) => plain_json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "server_error",
            "The request could not be completed. Please retry later.",
        ),
    }
}

/// 401 with the RFC 9728 bootstrap challenge; a missing token also hints the minimal scope
/// so the client can request the smallest useful authorization.
fn unauthorized_challenge(resource_metadata: &str, token_was_present: bool) -> Response {
    let (error, description, scope_hint) = if token_was_present {
        (
            Some("invalid_token"),
            "The access token is invalid, expired, revoked, or issued for a different resource.",
            None,
        )
    } else {
        (
            None,
            "A bearer access token for this MCP resource is required.",
            Some(herald_core::domain::authentication::MCP_DEFAULT_SCOPE),
        )
    };
    let challenge = bearer_challenge(resource_metadata, error, scope_hint);
    challenge_response(
        StatusCode::UNAUTHORIZED,
        challenge,
        error.unwrap_or("invalid_request"),
        description,
    )
}

/// 403 insufficient_scope challenge: the client must re-authorize with the named scope; no data has been read.
fn insufficient_scope_challenge(resource_metadata: &str, required_scope: &str) -> Response {
    let challenge = bearer_challenge(
        resource_metadata,
        Some("insufficient_scope"),
        Some(required_scope),
    );
    challenge_response(
        StatusCode::FORBIDDEN,
        challenge,
        "insufficient_scope",
        "The access token is missing a required scope; restart the authorization flow with the requested scope.",
    )
}

fn plain_json_error(status: StatusCode, error: &str, description: &str) -> Response {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json")
        .body(challenge_body(error, description))
        .expect("static error response parts")
}

pub async fn mcp_oauth_auth_middleware(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Response {
    // Per-IP cap BEFORE any DB work: the pre-auth path costs two reads and must not be probed
    // at scale. Shared ClientIp resolver so trusted-proxy handling matches every other endpoint.
    let (mut parts, body) = req.into_parts();
    let ClientIp(ip) = ClientIp::from_request_parts(&mut parts, &state)
        .await
        .expect("ClientIp extraction is infallible");
    let req = Request::from_parts(parts, body);

    if let Err(e) = rate_limit(
        &state,
        format!("rl:mcp:ip:{ip}"),
        MCP_TRANSPORT_IP_RATE_LIMIT,
    )
    .await
    {
        // Only a genuine limit rejection becomes a 429; an infrastructure failure keeps its
        // real status so monitoring does not read an outage as throttling.
        if e.status() == StatusCode::TOO_MANY_REQUESTS {
            warn!(ip = %ip, error = %e, "MCP transport per-IP rate limit exceeded");
            return plain_json_error(
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                "Too many requests. Please retry later.",
            );
        }
        warn!(ip = %ip, error = %e, "MCP transport per-IP rate limit check failed");
        return e.into_response();
    }

    let Some(realm_id) = realm_from_path(req.uri().path()) else {
        return plain_json_error(
            StatusCode::NOT_FOUND,
            "not_found",
            "Unknown MCP endpoint shape.",
        );
    };
    let realm_id = realm_id.to_string();

    // 404 before any challenge, so an agent never bootstraps authorization against a nonexistent
    // tenant; an infrastructure failure is NOT a missing realm (that would read as permanent).
    match realm_exists(&state.pool, &realm_id).await {
        Ok(true) => {}
        Ok(false) => {
            return plain_json_error(StatusCode::NOT_FOUND, "not_found", "Unknown realm.");
        }
        Err(error) => {
            warn!(realm_id = %realm_id, error = %error, "MCP realm lookup failed");
            return plain_json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "server_error",
                "The request could not be completed. Please retry later.",
            );
        }
    }

    // Canonical resource and PRM from the configured/enabled-custom-domain
    // origin — never from request Host headers.
    let origin = match realm_public_url_parts(&state, &realm_id).await {
        Ok((origin, _)) => origin,
        Err(_) => {
            return plain_json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "server_error",
                "The request could not be completed. Please retry later.",
            );
        }
    };
    let canonical = mcp_resource_uri(&origin, &realm_id);
    let prm = mcp_prm_uri(&origin, &realm_id);

    // Host gate: rmcp's static list cannot follow runtime custom domains, so the check
    // lives here with the same live canonical the audience uses.
    let request_host = req
        .headers()
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    if !host_is_acceptable(request_host, &origin) {
        warn!(realm_id = %realm_id, host = %request_host, "MCP request Host rejected");
        return plain_json_error(
            StatusCode::FORBIDDEN,
            "invalid_host",
            "The request Host is not an accepted origin for this realm's MCP endpoint.",
        );
    }

    // OAuth Bearer verification; a Bearer missing entirely is the bootstrap case.
    let token_was_present = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| !value.trim().is_empty());
    let (identity, credential_context) = match authenticate_bearer_for(
        &state,
        req.headers(),
        &ExpectedTokenAudience::McpResource(canonical),
    )
    .await
    {
        Ok(pair) => pair,
        Err(_) => {
            warn!(realm_id = %realm_id, "MCP request failed OAuth bearer verification");
            return unauthorized_challenge(&prm, token_was_present);
        }
    };

    if let Err(e) = rate_limit(
        &state,
        format!("rl:mcp:{realm_id}:{}", identity.user_id()),
        MCP_RATE_LIMIT,
    )
    .await
    {
        warn!(
            realm_id = %realm_id,
            user_id = %identity.user_id(),
            "MCP rate limit exceeded"
        );
        return e.into_response();
    }

    let mut req = req;
    req.extensions_mut().insert(identity);
    req.extensions_mut().insert(credential_context.clone());

    // POST carries the JSON-RPC envelope: buffer it (bounded), preflight, then hand the SAME bytes to rmcp.
    if req.method() == axum::http::Method::POST {
        let (mut parts, body) = req.into_parts();
        let bytes = match axum::body::to_bytes(body, MCP_MAX_BODY_BYTES).await {
            Ok(bytes) => bytes,
            Err(_) => {
                return plain_json_error(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "request_too_large",
                    "The request body exceeds the 1 MiB limit.",
                );
            }
        };

        match preflight(&bytes, &credential_context.allowed_scopes) {
            Ok(marker) => {
                if let Some(marker) = marker {
                    parts.extensions.insert(marker);
                }
            }
            Err(PreflightError::InsufficientScope(required_scope)) => {
                return insufficient_scope_challenge(&prm, required_scope);
            }
            Err(PreflightError::Batch) => {
                return plain_json_error(
                    StatusCode::BAD_REQUEST,
                    "invalid_request",
                    "JSON-RPC batch requests are not supported on this endpoint.",
                );
            }
            Err(PreflightError::DuplicateKeys) => {
                return plain_json_error(
                    StatusCode::BAD_REQUEST,
                    "invalid_request",
                    "The JSON-RPC envelope contains duplicate keys.",
                );
            }
            Err(PreflightError::Malformed) => {
                return plain_json_error(
                    StatusCode::BAD_REQUEST,
                    "invalid_request",
                    "The request body is not a valid JSON-RPC envelope.",
                );
            }
        }

        req = Request::from_parts(parts, Body::from(bytes));
    }

    info!(realm_id = %realm_id, "MCP request authenticated");
    next.run(req).await
}

/// Strict JSON-RPC POST preflight: one object only (batch rejected whole), no duplicate keys
/// anywhere (serde Value would silently collapse them — an interpretation gap vs rmcp's parse),
/// and self-tool scope must already be on the credential. Malformed method/params shapes are rmcp's contract.
fn preflight(
    body: &[u8],
    scopes: &HashSet<CredentialScope>,
) -> Result<Option<ScopePreflight>, PreflightError> {
    let value: serde_json::Value =
        serde_json::from_slice(body).map_err(|_| PreflightError::Malformed)?;
    let Some(object) = value.as_object() else {
        return Err(match value {
            serde_json::Value::Array(_) => PreflightError::Batch,
            _ => PreflightError::Malformed,
        });
    };

    // Syntactically valid here, so any strict-scan failure is a duplicate key the Value above
    // already collapsed — the scan reads the raw bytes to catch what it hid.
    strict_no_duplicate_keys(body)?;

    if object.get("method").and_then(|m| m.as_str()) != Some("tools/call") {
        return Ok(None);
    }
    let Some(name) = object
        .get("params")
        .and_then(|p| p.as_object())
        .and_then(|p| p.get("name"))
        .and_then(|n| n.as_str())
    else {
        return Ok(None);
    };

    match required_scope_for_tool(name) {
        Some((_tool, scope)) if !scopes.contains(&scope) => Err(PreflightError::InsufficientScope(
            scope.mcp_wire().unwrap_or_default(),
        )),
        Some((tool, _)) => Ok(Some(ScopePreflight { tool })),
        None => Ok(None),
    }
}

/// Walks the raw JSON with a strict visitor so duplicate keys surface before serde's Value collapses them.
fn strict_no_duplicate_keys(body: &[u8]) -> Result<(), PreflightError> {
    let mut deserializer = serde_json::Deserializer::from_slice(body);
    deserializer
        .deserialize_any(StrictKeysVisitor)
        .map_err(|_| PreflightError::DuplicateKeys)?;
    deserializer.end().map_err(|_| PreflightError::Malformed)?;
    Ok(())
}

/// Recursing stand-in for `IgnoredAny`: nested values must go through the same strict visitor,
/// or duplicate keys one level down (e.g. inside `params`) would be consumed unseen.
#[derive(Debug)]
struct StrictJson;

impl<'de> serde::Deserialize<'de> for StrictJson {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        deserializer
            .deserialize_any(StrictKeysVisitor)
            .map(|()| StrictJson)
    }
}

struct StrictKeysVisitor;

impl<'de> serde::de::Visitor<'de> for StrictKeysVisitor {
    type Value = ();

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("any JSON value without duplicate object keys")
    }

    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(())
    }

    fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
        Ok(())
    }

    fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
        Ok(())
    }

    fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
        Ok(())
    }

    fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
        Ok(())
    }

    fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
        Ok(())
    }

    fn visit_none<E>(self) -> Result<Self::Value, E> {
        Ok(())
    }

    fn visit_some<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        deserializer.deserialize_any(self)
    }

    fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
    where
        A: serde::de::SeqAccess<'de>,
    {
        while seq.next_element::<StrictJson>()?.is_some() {}
        Ok(())
    }

    fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
    where
        A: serde::de::MapAccess<'de>,
    {
        let mut seen = HashSet::new();
        while let Some(key) = map.next_key::<String>()? {
            if !seen.insert(key) {
                return Err(serde::de::Error::custom("duplicate object key"));
            }
            map.next_value::<StrictJson>()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn scopes(list: &[CredentialScope]) -> HashSet<CredentialScope> {
        list.iter().copied().collect()
    }

    // A scope-less call reaching the tool layer would turn the challenge contract into a 200 tool message.
    #[test]
    fn preflight_rejects_self_tool_without_scope() {
        let body = br#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"get_my_profile","arguments":{}}}"#;
        let err = preflight(body, &scopes(&[])).unwrap_err();
        match err {
            PreflightError::InsufficientScope("mcp:profile:read") => {}
            other => panic!("expected insufficient_scope, got {other:?}"),
        }
    }

    #[test]
    fn preflight_passes_self_tool_with_scope_and_marks_it() {
        let body = br#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"list_my_subscriptions","arguments":{}}}"#;
        let marker = preflight(body, &scopes(&[CredentialScope::McpSubscriptionsRead]))
            .unwrap()
            .expect("marker required");
        assert_eq!(marker.tool, "list_my_subscriptions");
    }

    // Admin tools require explicit mcp:admin:read scope (in addition to tool-layer RBAC);
    // discovery methods remain reachable without scopes so clients can negotiate step-up.
    #[test]
    fn preflight_gates_admin_tools_on_admin_scope_and_leaves_discovery_alone() {
        let admin = br#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"query_users","arguments":{}}}"#;
        match preflight(admin, &scopes(&[])).unwrap_err() {
            PreflightError::InsufficientScope("mcp:admin:read") => {}
            other => panic!("expected insufficient_scope(mcp:admin:read), got {other:?}"),
        }
        let marker = preflight(admin, &scopes(&[CredentialScope::McpAdminRead]))
            .unwrap()
            .expect("marker required");
        assert_eq!(marker.tool, "query_users");

        let initialize = br#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#;
        assert!(preflight(initialize, &scopes(&[])).unwrap().is_none());

        let tools_list = br#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;
        assert!(preflight(tools_list, &scopes(&[])).unwrap().is_none());
    }

    // A partially-executed batch would run some calls before failing the rest; refused whole before dispatch.
    #[test]
    fn preflight_rejects_batches_whole() {
        let body = br#"[{"jsonrpc":"2.0","id":1,"method":"tools/list"},{"jsonrpc":"2.0","id":2,"method":"ping"}]"#;
        assert!(matches!(
            preflight(body, &scopes(&[])),
            Err(PreflightError::Batch)
        ));
    }

    // serde Value collapses duplicate keys to the last; rejecting raw closes the interpretation gap vs rmcp's parse.
    #[test]
    fn preflight_rejects_duplicate_keys_at_envelope_and_params_level() {
        let envelope = br#"{"jsonrpc":"2.0","jsonrpc":"2.0","id":1,"method":"ping"}"#;
        assert!(matches!(
            preflight(envelope, &scopes(&[])),
            Err(PreflightError::DuplicateKeys)
        ));

        let params = br#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"get_my_profile","name":"query_users","arguments":{}}}"#;
        assert!(matches!(
            preflight(params, &scopes(&[])),
            Err(PreflightError::DuplicateKeys)
        ));
    }

    #[test]
    fn preflight_treats_malformed_envelope_as_malformed() {
        for body in [
            &b"not json"[..],
            &b"42"[..],
            &b"\"string\""[..],
            &b"null"[..],
        ] {
            assert!(matches!(
                preflight(body, &scopes(&[])),
                Err(PreflightError::Malformed)
            ));
        }
    }

    // Malformed method/params is rmcp's contract (invalid params); must pass through untouched.
    #[test]
    fn preflight_passes_malformed_params_to_rmcp() {
        let body = br#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":"not-an-object"}"#;
        assert!(preflight(body, &scopes(&[])).unwrap().is_none());

        let no_method = br#"{"jsonrpc":"2.0","id":1}"#;
        assert!(preflight(no_method, &scopes(&[])).unwrap().is_none());
    }

    // Unknown tool names must surface rmcp's unknown-tool error, not a scope challenge.
    #[test]
    fn preflight_ignores_unknown_tool_names() {
        let body = br#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"future_tool","arguments":{}}}"#;
        assert!(preflight(body, &scopes(&[])).unwrap().is_none());
    }

    #[test]
    fn realm_segment_extraction() {
        assert_eq!(realm_from_path("/mcp/acme"), Some("acme"));
        assert_eq!(realm_from_path("/mcp/"), None);
        assert_eq!(realm_from_path("/mcp/acme/extra"), None);
        assert_eq!(realm_from_path("/other/acme"), None);
    }

    // The WWW-Authenticate header is the contract agent clients parse; parameter order and quoting pinned.
    #[test]
    fn bearer_challenge_parameter_shape() {
        assert_eq!(
            bearer_challenge(
                "https://h.example/.well-known/oauth-protected-resource/mcp/acme",
                None,
                None
            ),
            "Bearer resource_metadata=\"https://h.example/.well-known/oauth-protected-resource/mcp/acme\""
        );
        assert_eq!(
            bearer_challenge(
                "https://prm",
                Some("insufficient_scope"),
                Some("mcp:points:read")
            ),
            "Bearer resource_metadata=\"https://prm\", error=\"insufficient_scope\", scope=\"mcp:points:read\""
        );
    }

    // The Host gate must accept the live canonical host (rmcp's static list cannot) while still rejecting rebound hosts.
    #[test]
    fn host_gate_accepts_canonical_loopback_and_custom_domain() {
        let origin = "https://api.example.com";
        assert!(host_is_acceptable("api.example.com", origin));
        assert!(host_is_acceptable("API.EXAMPLE.COM", origin));
        assert!(host_is_acceptable("api.example.com:443", origin));
        assert!(host_is_acceptable("localhost", origin));
        assert!(host_is_acceptable("127.0.0.1:9", origin));
        assert!(host_is_acceptable("[::1]:9", origin));

        let custom = "https://login.acme.com";
        assert!(host_is_acceptable("login.acme.com", custom));
    }

    #[test]
    fn host_gate_rejects_foreign_and_rebound_hosts() {
        let origin = "https://api.example.com";
        assert!(!host_is_acceptable("evil.example.net", origin));
        // Unbracketing for the loopback parse must not widen the gate: a bracketed non-loopback
        // IPv6 literal is neither loopback nor the canonical host.
        assert!(!host_is_acceptable("[2001:db8::1]", origin));
        // A PUBLIC Host against a loopback canonical origin is the classic rebinding shape and must fail.
        assert!(!host_is_acceptable(
            "evil.example.net",
            "http://localhost:8080"
        ));
        assert!(!host_is_acceptable("", origin));
        assert!(!host_is_acceptable("not a host", origin));
    }
}
