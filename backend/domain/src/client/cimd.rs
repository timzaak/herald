// Client ID Metadata Document (CIMD) domain port.
//
// A CIMD client_id is an https URL: the authorization server fetches the
// metadata document hosted at that URL's `/.well-known/oauth-authorization-server`
// insertion, validates it, and treats the https identity as the client — no
// persistent client_app row. This module owns the request-side
// classification (`is_cimd_client_id` lives in `client::mod`), the metadata
// URL derivation, the SSRF egress matrix as a pure function, and the
// fetcher port implemented by the infra reqwest adapter (replaced by a
// stub in scenario tests — `LdapAuthenticator` hand-written-future
// pattern).

use crate::common::entities::app_errors::CoreError;
use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::pin::Pin;

/// Deterministic UUID namespace for CIMD client identities. Token families
/// need a `client_app_id`-shaped key (Redis Lua re-checks and
/// `bt:client_fams:` sets are Uuid-keyed), but CIMD clients have no local
/// row, so the id is derived as UUID v5 over `{realm_id}\0{client_id}` —
/// stable across processes and realms never collide on the same https id.
/// Fixed, deliberately chosen value (RFC 4122 reserves none for Herald);
/// changing it would orphan every existing CIMD token family's
/// `client_app_id` binding.
pub const CIMD_CLIENT_UUID_NAMESPACE: uuid::Uuid =
    uuid::Uuid::from_u128(0x8f3d_d6a2_5c47_4f3b_9a10_1e2c_34d5_b6a7);

/// Deterministic `client_app_id` for a CIMD client in a realm: UUID v5 of
/// `"{realm_id}\0{client_id}"` under [`CIMD_CLIENT_UUID_NAMESPACE`].
/// Determinism (same input → same output) and realm separation are pinned
/// by unit tests; the NUL separator prevents
/// `("a\x00b", "c") == ("a", "b\x00c")` concatenation collisions.
pub fn cimd_client_uuid(realm_id: &str, client_id: &str) -> uuid::Uuid {
    let material = format!("{realm_id}\x00{client_id}");
    uuid::Uuid::new_v5(&CIMD_CLIENT_UUID_NAMESPACE, material.as_bytes())
}

/// The well-known metadata document URL for a CIMD client_id: the
/// `/.well-known/oauth-authorization-server` insertion between host and
/// path of the https client_id (CIMD §3: "path component, if any" — an
/// authority-only client_id contributes no path, so no trailing slash).
/// `None` for anything that is not a well-formed https URL with a host
/// (the caller treats that as an invalid client before any network I/O).
pub fn cimd_metadata_url(client_id: &str) -> Option<String> {
    let url = url::Url::parse(client_id).ok()?;
    if url.scheme() != "https" || url.host_str().is_none() {
        return None;
    }
    let path = url.path();
    // `Url::path()` returns "/" for authority-only URLs; the well-known
    // insertion must not double it into a trailing slash. Non-root paths
    // keep their exact bytes (the doc client_id comparison is exact).
    let path = if path == "/" { "" } else { path };
    // The authority keeps an explicit port: `host_str()` alone drops it,
    // which would fetch :443 for a `:8443` identity while the fetcher's
    // DNS pin still resolves the declared port — identity and fetch
    // anchor must not drift apart (the doc identity check compares
    // against the client_id string, not the fetch URL).
    let authority = match url.port() {
        Some(port) => format!("{}:{port}", url.host_str().unwrap_or_default()),
        None => url.host_str().unwrap_or_default().to_string(),
    };
    Some(format!(
        "https://{authority}/.well-known/oauth-authorization-server{path}",
    ))
}

/// Whether the URL's host is a loopback address — the `localhost` domain or
/// a loopback IP literal (RFC 8252 native-app callback class). Shared by the
/// CIMD document shape gate, the CIMD loopback-template matcher and the MCP
/// loopback redirect matcher, so "what counts as loopback" is decided in
/// exactly one place: a drift would let the same callback be accepted at
/// fetch time and misclassified at authorize time.
pub fn is_loopback_http_host(url: &url::Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(domain)) => domain == "localhost",
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

/// True when `addr` is a public unicast address CIMD egress may target.
/// The SSRF matrix: loopback, private, link-local, multicast, unspecified,
/// documentation, benchmarking and CGNAT ranges are refused on both
/// stacks, plus IPv4-mapped IPv6 and the `::ffff:0:0/96` translation
/// range, Teredo `2001::/32`, and everything below the global unicast
/// floor on IPv6 that is not otherwise classified. Pure so the whole
/// matrix is unit-testable without network I/O.
pub fn is_public_egress_addr(addr: SocketAddr) -> bool {
    match addr.ip() {
        IpAddr::V4(v4) => is_public_egress_v4(v4),
        IpAddr::V6(v6) => is_public_egress_v6(v6),
    }
}

fn is_public_egress_v4(v4: Ipv4Addr) -> bool {
    !(v4.is_loopback()
        || v4.is_private()
        || v4.is_link_local()
        || v4.is_multicast()
        || v4.is_unspecified()
        || v4.is_broadcast()
        // Documentation ranges 192.0.2/24, 198.51.100/24, 203.0.113/24.
        || v4.is_documentation()
        // 100.64.0.0/10 CGNAT (RFC 6598) — shared address space, never a
        // public origin. (Ipv4Addr::is_shared is still unstable, so the
        // range check is spelled out: second octet 64..=127.)
        || v4.octets()[0] == 100 && (v4.octets()[1] & 0xc0) == 0x40
        // 198.18.0.0/15 benchmarking (RFC 2544).
        || v4.octets()[0] == 198 && (v4.octets()[1] == 18 || v4.octets()[1] == 19)
        // IETF protocol assignments 192.0.0.0/24
        || v4.octets()[0] == 192 && v4.octets()[1] == 0 && v4.octets()[2] == 0
        // 240.0.0.0/4 reserved (Ipv4Addr::is_reserved is unstable).
        || v4.octets()[0] & 0xf0 == 0xf0)
}

fn is_public_egress_v6(v6: Ipv6Addr) -> bool {
    // IPv4-mapped (::ffff:0:0/96) and IPv4-translated (:::ffff:0:0/96)
    // must re-enter the v4 matrix — otherwise `::ffff:127.0.0.1` would
    // bypass the loopback refusal.
    if let Some(v4) = v6.to_ipv4_mapped() {
        return is_public_egress_v4(v4);
    }
    // Compatibility forms that embed IPv4 semantics: IPv4-compatible
    // (::a.b.c.d, deprecated) and NAT64 well-known prefix 64:ff9b::/96 —
    // both can reach IPv4 infrastructure the matrix refuses.
    let segments = v6.segments();
    if segments[0] == 0x64 && segments[1] == 0xff9b && segments[2..6] == [0; 4] {
        let v4 = Ipv4Addr::new(
            (segments[6] >> 8) as u8,
            (segments[6] & 0xff) as u8,
            (segments[7] >> 8) as u8,
            (segments[7] & 0xff) as u8,
        );
        return is_public_egress_v4(v4);
    }
    if segments[0..6] == [0; 6] && segments[6] != 0 && segments[7] != 1 {
        // ::/96 IPv4-compatible remainder — treat the embedded v4 through
        // the matrix (except :: and ::1 already excluded below).
        let v4 = Ipv4Addr::new(
            (segments[6] >> 8) as u8,
            (segments[6] & 0xff) as u8,
            (segments[7] >> 8) as u8,
            (segments[7] & 0xff) as u8,
        );
        return is_public_egress_v4(v4);
    }
    !(v6.is_loopback()
        || v6.is_unspecified()
        || v6.is_multicast()
        // Teredo 2001::/32 and 6to4 2002::/16 tunnel embeddings can carry
        // private IPv4 behind them; refused outright.
        || segments[0] == 0x2001 && segments[1] == 0
        || segments[0] == 0x2002
        // Documentation 2001:db8::/32.
        || segments[0] == 0x2001 && segments[1] == 0x0db8
        // Unique-local fc00::/7, link-local fe80::/10, and the whole
        // currently-unallocated space below the 2000::/3 global unicast
        // floor (everything else < 2000::/3 falls here).
        || segments[0] & 0xfe00 == 0xfc00
        || segments[0] & 0xffc0 == 0xfe80
        || segments[0] & 0xe000 != 0x2000)
}

/// A validated CIMD client metadata document (CIMD §2): only the fields
/// Herald enforces. Unknown fields are accepted and ignored by the fetcher.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ClientMetadataDocument {
    pub client_id: String,
    /// `client_name` when the document declares one; consent-page and audit
    /// presentation fall back to the https client_id itself when absent.
    pub client_name: Option<String>,
    pub redirect_uris: Vec<String>,
    /// Response `Cache-Control max-age` in seconds, when the origin sent
    /// one. The orchestrator caps it and uses it as the positive-cache TTL;
    /// `None` falls back to the default TTL.
    pub cache_max_age: Option<u64>,
}

/// Fetch failures the authorize path maps to its 400 face (callback is
/// untrusted → never a 302) and the negative cache.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CimdFetchError {
    /// The client_id's host resolved only to non-public addresses (SSRF
    /// matrix) or had no usable A/AAAA records.
    NonPublicAddress,
    /// The response was reachable but not a valid metadata document for
    /// this client_id (shape, identity mismatch, redirect/callback limits).
    InvalidDocument(&'static str),
    /// Non-200 status from the document origin.
    HttpStatus(u16),
    /// Document exceeded `CIMD_DOC_MAX_BYTES`.
    TooLarge,
    Timeout,
    Network,
}

impl std::fmt::Display for CimdFetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NonPublicAddress => write!(f, "client metadata host is not a public address"),
            Self::InvalidDocument(reason) => {
                write!(f, "invalid client metadata document: {reason}")
            }
            Self::HttpStatus(status) => write!(f, "metadata endpoint returned status {status}"),
            Self::TooLarge => write!(f, "metadata document exceeds the size limit"),
            Self::Timeout => write!(f, "metadata fetch timed out"),
            Self::Network => write!(f, "metadata fetch network failure"),
        }
    }
}

/// Outbound CIMD metadata fetch port (manual `Pin<Box<dyn Future>>` shape
/// mirrors `LdapAuthenticator` so `Arc<dyn CimdMetadataFetcher>` composes
/// into AppState and scenario-test stubs).
pub trait CimdMetadataFetcher: Send + Sync {
    fn fetch<'a>(
        &'a self,
        client_id: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<ClientMetadataDocument, CimdFetchError>> + Send + 'a>>;
}

/// Map a fetch failure onto the CoreError face the shared error plumbing
/// understands (the api-oauth orchestration turns it into the OAuth 400).
impl From<CimdFetchError> for CoreError {
    fn from(error: CimdFetchError) -> Self {
        CoreError::BadRequest(error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // WHY: this matrix is the SSRF boundary for the only new outbound call
    // surface Herald gains in this feature. Every refused range is an
    // internal/infrastructure target a crafted client_id could otherwise
    // probe or pivot through; each row pins one refusal class so a future
    // "simplification" that widens egress must visibly break a test.
    #[test]
    fn ssrf_matrix_refuses_internal_and_reserved_targets() {
        let refused: Vec<SocketAddr> = [
            // v4 loopback / unspecified / broadcast
            "127.0.0.1:443",
            "127.8.8.8:443",
            "0.0.0.0:443",
            "255.255.255.255:443",
            // v4 private (RFC 1918)
            "10.1.2.3:443",
            "172.16.0.1:443",
            "172.31.255.255:443",
            "192.168.1.1:443",
            // v4 link-local (169.254/16, incl. cloud metadata)
            "169.254.169.254:80",
            // CGNAT 100.64/10
            "100.64.0.1:443",
            "100.127.255.254:443",
            // benchmarking 198.18/15
            "198.18.0.1:443",
            "198.19.255.255:443",
            // IETF protocol assignments 192.0.0.0/24
            "192.0.0.8:443",
            // documentation ranges
            "192.0.2.1:443",
            "198.51.100.7:443",
            "203.0.113.9:443",
            // reserved 240/4
            "240.1.2.3:443",
            // v6 loopback / unspecified / multicast
            "[::1]:443",
            "[::]:443",
            "[ff02::1]:443",
            // v6 unique-local / link-local
            "[fc00::1]:443",
            "[fd12:3456::1]:443",
            "[fe80::1]:443",
            // v6 documentation / Teredo / 6to4
            "[2001:db8::1]:443",
            "[2001:0:db8::1]:443",
            "[2002:c000:201::]:443",
            // IPv4-mapped forms must re-enter the v4 matrix
            "[::ffff:127.0.0.1]:443",
            "[::ffff:10.0.0.1]:443",
            "[::ffff:169.254.169.254]:80",
            // NAT64 well-known prefix wrapping a private v4
            "[64:ff9b::a00:1]:443",
        ]
        .iter()
        .map(|s| s.parse().expect("test address parses"))
        .collect();
        for addr in refused {
            assert!(
                !is_public_egress_addr(addr),
                "{addr} is internal/reserved and must be refused"
            );
        }
    }

    #[test]
    fn ssrf_matrix_allows_genuine_public_unicast() {
        for addr in [
            "93.184.216.34:443",          // historical example.com v4
            "8.8.8.8:53",                 // public resolver
            "[2606:4700:4700::1111]:443", // public resolver v6 (global unicast)
        ] {
            let addr: SocketAddr = addr.parse().expect("test address parses");
            assert!(
                is_public_egress_addr(addr),
                "{addr} is public and must pass"
            );
        }
        // 100.64/10 boundary: 100.63 is ordinary private-adjacent public? No —
        // 100.64.0.0/10 starts at 100.64; 100.63.x is ordinary unallocated
        // public space, so it passes.
        let below: SocketAddr = "100.63.255.255:443".parse().unwrap();
        assert!(is_public_egress_addr(below));
    }

    // WHY: the derived UUID is the Redis family key identity for CIMD
    // clients. Determinism keeps refresh bindings stable across processes;
    // realm separation keeps one tenant's family set invisible to another.
    #[test]
    fn cimd_client_uuid_is_deterministic_and_realm_separated() {
        let a = cimd_client_uuid("acme", "https://mcp.example.com");
        assert_eq!(a, cimd_client_uuid("acme", "https://mcp.example.com"));
        assert_ne!(a, cimd_client_uuid("other", "https://mcp.example.com"));
        assert_ne!(a, cimd_client_uuid("acme", "https://other.example.com"));
        // The NUL separator prevents plain concatenation collisions:
        // ("ab", "c") and ("a", "bc") must not share a derived id.
        assert_ne!(cimd_client_uuid("ab", "c"), cimd_client_uuid("a", "bc"));
    }

    #[test]
    fn cimd_metadata_url_inserts_well_known_path() {
        assert_eq!(
            cimd_metadata_url("https://mcp.example.com").as_deref(),
            Some("https://mcp.example.com/.well-known/oauth-authorization-server")
        );
        assert_eq!(
            cimd_metadata_url("https://mcp.example.com/sub").as_deref(),
            Some("https://mcp.example.com/.well-known/oauth-authorization-server/sub")
        );
        // WHY: an explicit port is part of the identity `is_cimd_client_id`
        // accepts; dropping it would fetch :443 while the fetcher's DNS pin
        // resolves the declared port, so the origin serving the document and
        // the identity being asserted would be different servers.
        assert_eq!(
            cimd_metadata_url("https://mcp.example.com:8443").as_deref(),
            Some("https://mcp.example.com:8443/.well-known/oauth-authorization-server")
        );
        assert_eq!(
            cimd_metadata_url("https://[2606:4700::1111]:8443/").as_deref(),
            Some("https://[2606:4700::1111]:8443/.well-known/oauth-authorization-server")
        );
        assert_eq!(
            cimd_metadata_url("https://[2606:4700::1111]/").as_deref(),
            Some("https://[2606:4700::1111]/.well-known/oauth-authorization-server")
        );
        // Non-https, hostless and unparseable ids have no metadata URL.
        assert_eq!(cimd_metadata_url("http://mcp.example.com"), None);
        assert_eq!(cimd_metadata_url("registered-client"), None);
        assert_eq!(cimd_metadata_url("not a url"), None);
    }
}
