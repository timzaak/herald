//! Trusted-proxy-aware real client IP config, parsed from `[server]`, injected by `create_router`,
//! read by the `ClientIp` extractor. Forwarded headers are consulted only when the socket peer is
//! inside `trusted_proxies`; empty (default) trusts nothing — correct for direct exposure.

use axum::http::HeaderName;
use ipnetwork::IpNetwork;

/// When `real_ip_header` equals this, the extractor applies the rightmost-untrusted chain algorithm
/// instead of reading a single value (as for `CF-Connecting-IP` / `X-Real-IP`).
pub const X_FORWARDED_FOR: &str = "x-forwarded-for";

/// Parsed trusted-proxy configuration consumed by the `ClientIp` extractor.
#[derive(Debug, Clone)]
pub struct RealIpConfig {
    /// CIDRs allowed to set trusted forwarded headers. Empty = trust nothing.
    pub trusted_proxies: Vec<IpNetwork>,
    /// Header a trusted proxy writes the real client IP into.
    pub real_ip_header: HeaderName,
}

impl RealIpConfig {
    /// Fails loud on the first invalid CIDR/header so startup cannot silently degrade to an insecure default.
    pub fn new(trusted_proxies: &[String], real_ip_header: &str) -> anyhow::Result<Self> {
        let mut nets = Vec::with_capacity(trusted_proxies.len());
        for raw in trusted_proxies {
            let trimmed = raw.trim();
            let net = trimmed
                .parse::<IpNetwork>()
                .map_err(|e| anyhow::anyhow!("invalid CIDR in trusted_proxies '{raw}': {e}"))?;
            nets.push(net);
        }
        let header = HeaderName::from_bytes(real_ip_header.as_bytes())
            .map_err(|e| anyhow::anyhow!("invalid real_ip_header '{real_ip_header}': {e}"))?;
        Ok(Self {
            trusted_proxies: nets,
            real_ip_header: header,
        })
    }

    pub fn trusts(&self, ip: std::net::IpAddr) -> bool {
        self.trusted_proxies.iter().any(|net| net.contains(ip))
    }

    pub fn is_xff_chain(&self) -> bool {
        self.real_ip_header.as_str() == X_FORWARDED_FOR
    }
}

impl Default for RealIpConfig {
    /// Default = trust nothing; if trusted later, use X-Forwarded-For semantics.
    fn default() -> Self {
        Self {
            trusted_proxies: Vec::new(),
            real_ip_header: HeaderName::from_static(X_FORWARDED_FOR),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WHY: a typo in `trusted_proxies` must fail startup loud, not silently change the trust set.
    #[test]
    fn new_rejects_invalid_cidr() {
        let err = RealIpConfig::new(&["not-a-cidr".to_string()], "CF-Connecting-IP")
            .expect_err("invalid CIDR MUST error, not silently drop");
        let msg = format!("{err}");
        assert!(
            msg.contains("not-a-cidr"),
            "error should name the offending CIDR: {msg}"
        );
    }

    /// WHY: silent fallback on a bad header name would change trust semantics undetectably.
    #[test]
    fn new_rejects_invalid_header_name() {
        RealIpConfig::new(&[], "bad header").expect_err("invalid header name MUST error");
    }

    /// WHY: dual-stack deployments (e.g. IPv6 Cloudflare ranges alongside v4) use one config field.
    #[test]
    fn new_parses_v4_and_v6_cidrs() {
        let cfg = RealIpConfig::new(
            &["10.0.0.0/8".to_string(), "2001:db8::/32".to_string()],
            "X-Real-IP",
        )
        .expect("valid v4 + v6 CIDRs parse");
        assert!(cfg.trusts("10.1.2.3".parse().unwrap()));
        assert!(cfg.trusts("2001:db8::1".parse().unwrap()));
        assert!(!cfg.trusts("8.8.8.8".parse().unwrap()));
    }

    /// WHY: `HeaderName` lower-cases, so any spelling of X-Forwarded-For must still trigger chain mode.
    #[test]
    fn xff_header_detected_regardless_of_case() {
        for spelling in ["X-Forwarded-For", "x-forwarded-for", "X-FORWARDED-FOR"] {
            let cfg = RealIpConfig::new(&[], spelling).expect("valid header");
            assert!(
                cfg.is_xff_chain(),
                "spelling '{spelling}' should be detected as the XFF chain header"
            );
        }
    }

    /// WHY: the extractor's single-value branch depends on non-XFF headers returning false here.
    #[test]
    fn non_xff_header_is_single_value() {
        let cfg = RealIpConfig::new(&[], "CF-Connecting-IP").expect("valid header");
        assert!(!cfg.is_xff_chain());
    }
}
