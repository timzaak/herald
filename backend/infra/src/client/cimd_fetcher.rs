// Hardened CIMD fetcher: https-only, redirects forbidden, strict timeout,
// DNS pinned to pre-filtered public addresses (closes the check-to-use DNS
// rebinding window), size-capped streaming, JSON-only, full document validation.

use herald_domain::client::cimd::{
    CimdFetchError, ClientMetadataDocument, cimd_metadata_url, is_loopback_http_host,
    is_public_egress_addr,
};
use herald_domain::security_constants::{
    CIMD_DOC_MAX_BYTES, CIMD_FETCH_TIMEOUT_SECONDS, CIMD_REDIRECT_URIS_MAX,
};
use std::net::SocketAddr;
use std::time::Duration;

/// One-off client per fetch: pooling is not worth sharing the redirect/DNS-pin config across origins.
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
    // Re-derive defensively even though the authorize entry gates the URL shape.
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
    // `Url::host_str()` bracket-serializes IPv6 literals, which getaddrinfo
    // rejects — the DNS node is rebuilt from the parsed host (v6 literals stay
    // literal; domains unchanged).
    let dns_host = match url.host() {
        Some(url::Host::Domain(domain)) => domain.to_string(),
        Some(url::Host::Ipv4(ip)) => ip.to_string(),
        Some(url::Host::Ipv6(ip)) => ip.to_string(),
        None => return Err(CimdFetchError::NonPublicAddress),
    };

    let metadata_url = cimd_metadata_url(client_id).ok_or(CimdFetchError::InvalidDocument(
        "client_id is not a valid https URL",
    ))?;

    // Resolve, filter through the SSRF matrix, then PIN the resolved set: a
    // rebinding DNS answer between validation and connect cannot reach an
    // internal target.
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
    // Policy::none() surfaces 3xx as success, so intercept here: redirects are a
    // hard no for an identity source (Location target unvalidated).
    if status.is_redirection() {
        return Err(CimdFetchError::InvalidDocument(
            "redirect responses are not followed",
        ));
    }
    if status != reqwest::StatusCode::OK {
        return Err(CimdFetchError::HttpStatus(status.as_u16()));
    }
    // Freshness hint feeds the orchestrator's positive-cache TTL; absent → default.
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

    // Hard cap: a lying Content-Length must not change the memory ceiling.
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

/// Extracts `max-age=N`; directive names are case-insensitive (RFC 9111 §5.2).
fn parse_cache_max_age(cache_control: &str) -> Option<u64> {
    cache_control.split(',').find_map(|directive| {
        let directive = directive.trim();
        directive
            .split_once('=')
            .filter(|(name, _)| name.trim().eq_ignore_ascii_case("max-age"))
            .and_then(|(_, value)| value.trim().parse::<u64>().ok())
    })
}

/// Extra fields accepted and ignored (real clients send heterogeneous metadata).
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
    // Declared identity must EXACTLY equal the fetched client_id (CIMD §4).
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

    // Public clients only: absent method defaults to "none"; Herald cannot
    // self-assert confidential methods.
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

/// Callback shape gate: https anywhere, http only on loopback (RFC 8252);
/// userinfo/query/fragment refused everywhere. Exact matching happens in authorize.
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

    // Document validation is the CIMD trust anchor for identity, callback bounds, and client class.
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

    // Loopback http is the desktop-client contract; other http hosts are downgrade targets.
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

    // Case-insensitive parse: `Max-Age=…` is legal per RFC 9111 §5.2 and must not fall back to the default TTL.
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
