// Reqwest CIMD metadata fetcher — the hardened outbound face behind
// `domain::client::cimd::CimdMetadataFetcher`.
//
// Hardening set: https-only targets, redirects forbidden, strict total
// timeout, DNS resolution pinned to pre-filtered public addresses (closing
// the check-to-use DNS rebinding window), response size capped via
// Content-Length precheck + streaming truncation, JSON-only bodies, and
// full document validation (identity match, redirect list bounds,
// public-client auth method). Rejections surface as typed errors; the
// api-oauth orchestration owns the `cimd_fetch_rejected` warn (it also
// knows the realm).

use herald_domain::client::cimd::{
    CimdFetchError, ClientMetadataDocument, cimd_metadata_url, is_loopback_http_host,
    is_public_egress_addr,
};
use herald_domain::security_constants::{
    CIMD_DOC_MAX_BYTES, CIMD_FETCH_TIMEOUT_SECONDS, CIMD_REDIRECT_URIS_MAX,
};
use std::net::SocketAddr;
use std::time::Duration;

/// Reqwest-backed fetcher. A one-off client per fetch: CIMD pulls are
/// low-frequency and doubly rate-limited, so connection pooling is not
/// worth sharing the redirect/DNS-pin configuration across origins.
#[derive(Default)]
pub struct ReqwestCimdMetadataFetcher;

impl ReqwestCimdMetadataFetcher {
    pub fn new() -> Self {
        Self
    }
}

impl herald_domain::client::cimd::CimdMetadataFetcher for ReqwestCimdMetadataFetcher {
    fn fetch<'a>(
        &'a self,
        client_id: &'a str,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<Output = Result<ClientMetadataDocument, CimdFetchError>>
                + Send
                + 'a,
        >,
    > {
        Box::pin(async move { fetch_metadata(client_id).await })
    }
}

async fn fetch_metadata(client_id: &str) -> Result<ClientMetadataDocument, CimdFetchError> {
    // The URL shape was already gated by `is_cimd_client_id` at the authorize
    // entry; re-derive defensively so the fetcher stays safe if ever called
    // from a path that skipped the gate.
    let url = url::Url::parse(client_id)
        .map_err(|_| CimdFetchError::InvalidDocument("client_id is not a valid URL"))?;
    if url.scheme() != "https" {
        return Err(CimdFetchError::NonPublicAddress);
    }
    let host = url
        .host_str()
        .filter(|h| !h.is_empty())
        .ok_or(CimdFetchError::NonPublicAddress)?
        .to_string();
    let port = url.port_or_known_default().unwrap_or(443);
    // `Url::host_str()` bracket-serializes IPv6 literals
    // (`[2606:4700::1]`), which getaddrinfo rejects as a node name — the
    // SSRF matrix explicitly allows public v6 literals, so the DNS node
    // is rebuilt from the parsed host (literals stay literal; domains are
    // unchanged). `resolve_to_addrs` keeps the URL-serialized form, which
    // is what the client keys its pin on.
    let dns_host = match url.host() {
        Some(url::Host::Domain(domain)) => domain.to_string(),
        Some(url::Host::Ipv4(ip)) => ip.to_string(),
        Some(url::Host::Ipv6(ip)) => ip.to_string(),
        None => return Err(CimdFetchError::NonPublicAddress),
    };

    let metadata_url = cimd_metadata_url(client_id).ok_or(CimdFetchError::InvalidDocument(
        "client_id is not a valid https URL",
    ))?;

    // Resolve first, filter every resolved address through the SSRF matrix,
    // then PIN the resolved set onto the client: the connection can only
    // reach addresses that were public at check time, so a rebinding DNS
    // answer between validation and connect cannot reach an internal target.
    let resolved = tokio::net::lookup_host((dns_host.as_str(), port))
        .await
        .map_err(|_| CimdFetchError::Network)?;
    let mut pinned: Vec<SocketAddr> = Vec::new();
    for addr in resolved {
        if is_public_egress_addr(addr) {
            pinned.push(addr);
        }
    }
    if pinned.is_empty() {
        return Err(CimdFetchError::NonPublicAddress);
    }

    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(CIMD_FETCH_TIMEOUT_SECONDS))
        .connect_timeout(Duration::from_secs(CIMD_FETCH_TIMEOUT_SECONDS))
        .resolve_to_addrs(&host, &pinned)
        .build()
        .map_err(|_| CimdFetchError::Network)?;

    let response = client.get(&metadata_url).send().await.map_err(|error| {
        if error.is_timeout() {
            CimdFetchError::Timeout
        } else {
            CimdFetchError::Network
        }
    })?;

    let status = response.status();
    // Policy::none() surfaces 3xx as successful responses, never as send
    // errors: intercept them here — redirects are a hard no for an
    // identity source (the Location target is unvalidated).
    if status.is_redirection() {
        return Err(CimdFetchError::InvalidDocument(
            "redirect responses are not followed",
        ));
    }
    if status != reqwest::StatusCode::OK {
        return Err(CimdFetchError::HttpStatus(status.as_u16()));
    }
    // The document origin's freshness hint feeds the orchestrator's
    // positive-cache TTL (capped there); absent → the default TTL.
    let cache_control = response
        .headers()
        .get(reqwest::header::CACHE_CONTROL)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let cache_max_age = cache_control.as_deref().and_then(parse_cache_max_age);
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    if !content_type
        .split(';')
        .next()
        .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("application/json"))
    {
        return Err(CimdFetchError::InvalidDocument(
            "content type must be application/json",
        ));
    }
    if let Some(length) = response
        .headers()
        .get(reqwest::header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<usize>().ok())
        && length > CIMD_DOC_MAX_BYTES
    {
        return Err(CimdFetchError::TooLarge);
    }

    // Stream with a hard cap — a lying Content-Length must not change the
    // memory ceiling.
    let mut body: Vec<u8> = Vec::with_capacity(usize::min(CIMD_DOC_MAX_BYTES, 8 * 1024));
    let mut response = response;
    loop {
        let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| CimdFetchError::Network)?
        else {
            break;
        };
        if body.len().saturating_add(chunk.len()) > CIMD_DOC_MAX_BYTES {
            return Err(CimdFetchError::TooLarge);
        }
        body.extend_from_slice(&chunk);
    }

    let document: serde_json::Value = serde_json::from_slice(&body)
        .map_err(|_| CimdFetchError::InvalidDocument("body is not valid JSON"))?;
    let mut document = validate_document(&document, client_id)?;
    document.cache_max_age = cache_max_age;
    Ok(document)
}

/// Extract `max-age=N` (seconds) from a Cache-Control header, if present.
/// Directive names are case-insensitive (RFC 9111 §5.2): `Max-Age=3600`
/// must not silently fall back to the default TTL.
fn parse_cache_max_age(cache_control: &str) -> Option<u64> {
    cache_control.split(',').find_map(|directive| {
        let directive = directive.trim();
        directive
            .split_once('=')
            .filter(|(name, _)| name.trim().eq_ignore_ascii_case("max-age"))
            .and_then(|(_, value)| value.trim().parse::<u64>().ok())
    })
}

/// Validate the metadata document into [`ClientMetadataDocument`]. Extra
/// fields are accepted and ignored — real clients send heterogeneous
/// metadata sets (same posture as the pass-through registration gate).
fn validate_document(
    document: &serde_json::Value,
    client_id: &str,
) -> Result<ClientMetadataDocument, CimdFetchError> {
    let object = document.as_object().ok_or(CimdFetchError::InvalidDocument(
        "document must be a JSON object",
    ))?;

    let doc_client_id = object
        .get("client_id")
        .and_then(serde_json::Value::as_str)
        .ok_or(CimdFetchError::InvalidDocument(
            "client_id must be a string",
        ))?;
    // The document's declared identity must EXACTLY equal the https client_id
    // it was fetched from (CIMD §4) — otherwise a host could mint documents
    // for other clients' identities.
    if doc_client_id != client_id {
        return Err(CimdFetchError::InvalidDocument(
            "document client_id does not match the fetch URL",
        ));
    }

    let redirect_uris: Vec<String> = object
        .get("redirect_uris")
        .and_then(serde_json::Value::as_array)
        .ok_or(CimdFetchError::InvalidDocument(
            "redirect_uris must be a non-empty array",
        ))?
        .iter()
        .map(|value| {
            value
                .as_str()
                .map(str::to_string)
                .ok_or(CimdFetchError::InvalidDocument(
                    "redirect_uris entries must be strings",
                ))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if redirect_uris.is_empty() || redirect_uris.len() > CIMD_REDIRECT_URIS_MAX {
        return Err(CimdFetchError::InvalidDocument(
            "redirect_uris must contain 1-8 entries",
        ));
    }
    for uri in &redirect_uris {
        if !valid_redirect_uri_shape(uri) {
            return Err(CimdFetchError::InvalidDocument(
                "redirect_uris entries must be https URLs (or http loopback) without userinfo/query/fragment",
            ));
        }
    }

    // Public clients only: an absent method defaults to "none"; anything
    // else (client_secret_jwt, private_key_jwt, ...) is not a client Herald
    // can self-assert.
    let auth_method = object
        .get("token_endpoint_auth_method")
        .and_then(serde_json::Value::as_str);
    if auth_method.is_some_and(|method| method != "none") {
        return Err(CimdFetchError::InvalidDocument(
            "only public clients (token_endpoint_auth_method absent or 'none') may self-assert",
        ));
    }

    let client_name = match object.get("client_name") {
        None | Some(serde_json::Value::Null) => None,
        Some(value) => Some(
            value
                .as_str()
                .ok_or(CimdFetchError::InvalidDocument(
                    "client_name must be a string",
                ))?
                .to_string(),
        ),
    };

    Ok(ClientMetadataDocument {
        client_id: doc_client_id.to_string(),
        client_name,
        redirect_uris,
        cache_max_age: None,
    })
}

/// Shape gate for a declared callback: https with any host, or http on a
/// loopback host (RFC 8252 native-app callbacks); userinfo, query and
/// fragment are refused everywhere. Exact matching against the authorize
/// request happens later in authorize — this only bounds the accepted
/// shapes so a hostile document cannot seed exotic targets.
fn valid_redirect_uri_shape(uri: &str) -> bool {
    let Ok(url) = url::Url::parse(uri) else {
        return false;
    };
    if !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    if url.query().is_some() || url.fragment().is_some() {
        return false;
    }
    match url.scheme() {
        "https" => url.host_str().is_some_and(|host| !host.is_empty()),
        "http" => is_loopback_http_host(&url),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // WHY: the document validation is the CIMD trust anchor — a host serving
    // a document for someone else's identity, a loopback-less redirect zoo,
    // or a confidential client's auth method would each undermine a
    // different gate (identity, callback bounds, client class).
    #[test]
    fn validate_document_accepts_a_conforming_public_client() {
        let doc: serde_json::Value = serde_json::json!({
            "client_id": "https://mcp.example.com",
            "client_name": "Example MCP",
            "redirect_uris": ["http://127.0.0.1:43119/callback", "https://app.example.com/cb"],
            "token_endpoint_auth_method": "none",
            "jwks_uri": "https://mcp.example.com/jwks.json", // ignored
        });
        let parsed = validate_document(&doc, "https://mcp.example.com").expect("valid doc");
        assert_eq!(parsed.client_id, "https://mcp.example.com");
        assert_eq!(parsed.client_name.as_deref(), Some("Example MCP"));
        assert_eq!(parsed.redirect_uris.len(), 2);
    }

    #[test]
    fn validate_document_rejects_identity_mismatch_and_bad_shapes() {
        let mismatch = serde_json::json!({
            "client_id": "https://other.example.com",
            "redirect_uris": ["http://127.0.0.1/callback"],
        });
        assert!(matches!(
            validate_document(&mismatch, "https://mcp.example.com"),
            Err(CimdFetchError::InvalidDocument(_))
        ));

        let missing_redirects = serde_json::json!({
            "client_id": "https://mcp.example.com",
        });
        assert!(matches!(
            validate_document(&missing_redirects, "https://mcp.example.com"),
            Err(CimdFetchError::InvalidDocument(_))
        ));

        let too_many_redirects = serde_json::json!({
            "client_id": "https://mcp.example.com",
            "redirect_uris": (0..9).map(|_| "http://127.0.0.1/callback").collect::<Vec<_>>(),
        });
        assert!(matches!(
            validate_document(&too_many_redirects, "https://mcp.example.com"),
            Err(CimdFetchError::InvalidDocument(_))
        ));

        let confidential_client = serde_json::json!({
            "client_id": "https://mcp.example.com",
            "redirect_uris": ["http://127.0.0.1/callback"],
            "token_endpoint_auth_method": "client_secret_basic",
        });
        assert!(matches!(
            validate_document(&confidential_client, "https://mcp.example.com"),
            Err(CimdFetchError::InvalidDocument(_))
        ));
    }

    // WHY: loopback http callbacks are the desktop-client contract; every
    // other http host is an attacker-controlled downgrade target.
    #[test]
    fn redirect_shape_accepts_https_and_loopback_http_only() {
        for accepted in [
            "https://app.example.com/cb",
            "http://127.0.0.1:43119/callback",
            "http://localhost:8080/callback",
            "http://[::1]:65535/callback",
        ] {
            assert!(valid_redirect_uri_shape(accepted), "must accept {accepted}");
        }
        for refused in [
            "http://evil.example/callback",
            "http://sub.localhost/callback",
            "https://app.example.com/cb?x=1",
            "https://user@app.example.com/cb",
            "https://app.example.com/cb#frag",
            "not a url",
        ] {
            assert!(!valid_redirect_uri_shape(refused), "must refuse {refused}");
        }
    }

    // WHY: the origin's freshness hint is the positive-cache TTL; a
    // case-sensitive parse would silently ignore `Max-Age=…` (legal per RFC
    // 9111 §5.2) and refetch at the default cadence, and a missing-value or
    // zero parse must not be mistaken for absence.
    #[test]
    fn parse_cache_max_age_is_case_insensitive_and_exact() {
        assert_eq!(parse_cache_max_age("max-age=3600"), Some(3600));
        assert_eq!(parse_cache_max_age("Max-Age=3600"), Some(3600));
        assert_eq!(parse_cache_max_age("MAX-AGE=86400"), Some(86400));
        assert_eq!(parse_cache_max_age("no-store, max-age=0"), Some(0));
        assert_eq!(parse_cache_max_age("no-cache"), None);
        assert_eq!(parse_cache_max_age("max-size=5"), None);
        assert_eq!(parse_cache_max_age("max-age=not-a-number"), None);
    }
}
