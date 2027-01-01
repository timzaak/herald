//! Client App settings validation: redirect URIs and browser origins

use crate::common::entities::app_errors::CoreError;
use url::Url;

pub fn validate_origin(origin: &str) -> Result<String, CoreError> {
    if origin.contains('*') {
        return Err(CoreError::BadRequest(
            "Origin wildcards are not allowed".to_string(),
        ));
    }
    let url = Url::parse(origin)
        .map_err(|_| CoreError::BadRequest(format!("Invalid origin: {origin}")))?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || url.username() != ""
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(CoreError::BadRequest(
            "Origin must contain only scheme, host, and optional port".to_string(),
        ));
    }
    let is_loopback = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    if url.scheme() != "https" && !is_loopback {
        return Err(CoreError::BadRequest(
            "Origins must use HTTPS except for loopback development hosts".to_string(),
        ));
    }
    Ok(url.origin().ascii_serialization())
}

pub fn normalize_origins(origins: &[String]) -> Result<Vec<String>, CoreError> {
    let mut normalized = origins
        .iter()
        .map(|origin| validate_origin(origin))
        .collect::<Result<Vec<_>, _>>()?;
    normalized.sort();
    normalized.dedup();
    Ok(normalized)
}

/// The icon renders in first-party/custom-UI pages, so an arbitrary scheme like `javascript:` is a
/// stored XSS vector. `None`/empty = unset; otherwise an absolute http(s) URL is required.
pub fn validate_icon_url(url: Option<&String>) -> Result<(), CoreError> {
    let Some(url) = url else {
        return Ok(());
    };
    if url.is_empty() {
        return Ok(());
    }
    let parsed =
        Url::parse(url).map_err(|_| CoreError::BadRequest(format!("Invalid icon URL: {url}")))?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err(CoreError::BadRequest(
            "Icon URL must be an absolute http(s) URL".to_string(),
        ));
    }
    Ok(())
}

/// Redirect URI security rules: valid URL, no `javascript:`, no protocol-relative `//`, only
/// http/https. Outside development, plain `http` is loopback-only (RFC 8252 §7.3) — an http web
/// redirect would leak the authorization code in cleartext.
pub fn validate_redirect_uri(uri: &str, is_development: bool) -> Result<(), CoreError> {
    if uri.starts_with("//") {
        return Err(CoreError::BadRequest(
            "Protocol-relative URLs (starting with //) are not allowed for redirect URIs"
                .to_string(),
        ));
    }

    if uri.to_lowercase().starts_with("javascript:") {
        return Err(CoreError::BadRequest(
            "javascript: protocol is not allowed for redirect URIs".to_string(),
        ));
    }

    let url = Url::parse(uri)
        .map_err(|_| CoreError::BadRequest(format!("Invalid redirect URI: {}", uri)))?;

    if url.scheme().is_empty() {
        return Err(CoreError::BadRequest(
            "Redirect URI must have a scheme (http:// or https://)".to_string(),
        ));
    }

    match url.scheme() {
        "https" => Ok(()),
        "http" => {
            if is_development || url.host_str().is_some_and(is_loopback_host) {
                Ok(())
            } else {
                Err(CoreError::BadRequest(format!(
                    "http redirect URIs are only allowed for loopback hosts outside development: {uri}"
                )))
            }
        }
        scheme => Err(CoreError::BadRequest(format!(
            "Unsupported URL scheme: {scheme}. Only http and https are allowed"
        ))),
    }
}

/// RFC 8252 §7.3 loopback host check: `localhost`, the IPv4 loopback range and `[::1]`
fn is_loopback_host(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    host == "localhost" || host == "::1" || host == "[::1]" || is_127_loopback_literal(&host)
}

/// Anchored dotted-quad match in 127.0.0.0/8 (same guard as the Node SDK's `/^127\.\d+\.\d+\.\d+$/`).
/// An unanchored `starts_with("127.")` would admit look-alike DNS names like `127.0.0.1.evil.com`,
/// letting a redirect hand the authorization code to a non-loopback host over plaintext http.
fn is_127_loopback_literal(host: &str) -> bool {
    let mut octets = host.split('.');
    let first = octets.next();
    let rest: Vec<&str> = octets.collect();
    first == Some("127") && rest.len() == 3 && rest.iter().all(|octet| octet.parse::<u8>().is_ok())
}

/// Non-empty list, each URI passing [`validate_redirect_uri`]
pub fn validate_redirect_uris(uris: &[String], is_development: bool) -> Result<(), CoreError> {
    if uris.is_empty() {
        return Err(CoreError::BadRequest(
            "At least one redirect URI is required".to_string(),
        ));
    }

    for uri in uris {
        validate_redirect_uri(uri, is_development)
            .map_err(|e| CoreError::BadRequest(format!("Invalid redirect URI '{}': {}", uri, e)))?;
    }

    Ok(())
}

pub fn validate_login_url(value: Option<&str>) -> Result<(), CoreError> {
    let Some(value) = value.filter(|s| !s.is_empty()) else {
        return Ok(());
    };
    if value.len() <= 2048
        && value
            .split_once("://")
            .is_some_and(|(_, rest)| !rest.starts_with('/'))
        && !value.contains(['\\', '\r', '\n', '\t'])
        && Url::parse(value).is_ok_and(|url| {
            matches!(url.scheme(), "http" | "https")
                && url.host_str().is_some()
                && url.username().is_empty()
                && url.password().is_none()
        })
    {
        Ok(())
    } else {
        Err(CoreError::BadRequest(
            "Invalid application login URL".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_normalization_deduplicates_equivalent_origins() {
        let origins = vec![
            "https://EXAMPLE.com".to_string(),
            "https://example.com:443".to_string(),
        ];
        assert_eq!(
            normalize_origins(&origins).unwrap(),
            vec!["https://example.com"]
        );
    }

    #[test]
    fn origin_rejects_paths_wildcards_and_credentials() {
        for origin in [
            "https://example.com/path",
            "https://*.example.com",
            "https://user@example.com",
            "http://example.com",
        ] {
            assert!(
                validate_origin(origin).is_err(),
                "unsafe origin must be rejected: {origin}"
            );
        }
    }

    #[test]
    fn test_validate_redirect_uri_valid_https() {
        assert!(validate_redirect_uri("https://example.com/callback", false).is_ok());
    }

    #[test]
    fn test_validate_redirect_uri_valid_http_development() {
        assert!(validate_redirect_uri("http://localhost:3000/callback", true).is_ok());
    }

    #[test]
    fn test_validate_redirect_uri_http_allowed_in_production() {
        // Plain http in production only for loopback (RFC 8252 §7.3) — other http redirects leak
        // the authorization code in cleartext. Loopback matching must be anchored to full IP
        // literals; a "127." prefix would admit look-alike DNS names.
        assert!(validate_redirect_uri("http://127.0.0.1:3218/api/auth/callback", false).is_ok());
        assert!(validate_redirect_uri("http://localhost:9000/callback", false).is_ok());
        assert!(validate_redirect_uri("http://example.com/callback", false).is_err());
        assert!(validate_redirect_uri("http://intranet.corp/callback", false).is_err());
        assert!(validate_redirect_uri("http://127.0.0.1.evil.com/callback", false).is_err());
        assert!(validate_redirect_uri("http://127.evil.com/callback", false).is_err());
    }

    #[test]
    fn test_validate_redirect_uri_http_anywhere_in_development() {
        // Dev keeps the historical behavior: LAN test hosts use non-loopback http in dev/demo
        assert!(validate_redirect_uri("http://example.com/callback", true).is_ok());
    }

    #[test]
    fn test_validate_redirect_uri_javascript_protocol_rejected() {
        assert!(validate_redirect_uri("javascript:alert('xss')", true).is_err());
    }

    #[test]
    fn test_validate_redirect_uri_protocol_relative_rejected() {
        assert!(validate_redirect_uri("//evil.com/callback", true).is_err());
    }

    #[test]
    fn test_validate_redirect_uri_invalid_url() {
        assert!(validate_redirect_uri("not-a-url", true).is_err());
    }

    #[test]
    fn test_validate_redirect_uris_requires_at_least_one() {
        assert!(validate_redirect_uris(&[], true).is_err());
    }

    #[test]
    fn test_validate_redirect_uris_valid_list() {
        let uris = vec![
            "https://example.com/callback".to_string(),
            "https://app.example.com/auth".to_string(),
        ];
        assert!(validate_redirect_uris(&uris, false).is_ok());
    }
}
