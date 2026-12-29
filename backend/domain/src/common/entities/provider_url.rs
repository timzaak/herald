// Client-side validation of realm-configured provider base URLs. The write-time rejection and
// boot-time audit are gated on the production label, so this label-independent backstop exists:
// a provider client never transmits credentials to a destination that is not an allowed HTTPS
// endpoint (loopback HTTP only for local test fixtures).

use crate::common::entities::app_errors::CoreError;

const ALLOWED_PROVIDER_HOSTS: &[&str] = &[
    "api.stripe.com",
    "api.creem.io",
    "test-api.creem.io",
    "api.mch.weixin.qq.com",
    "api2.mch.weixin.qq.com",
    "api.storekit.itunes.apple.com",
    "api.storekit-sandbox.itunes.apple.com",
    "androidpublisher.googleapis.com",
    "oauth2.googleapis.com",
    "api.resend.com",
    "dysmsapi.aliyuncs.com",
    "api.twilio.com",
];

fn is_loopback_host(host: &str) -> bool {
    host == "localhost"
        || host
            .parse::<std::net::Ipv4Addr>()
            .is_ok_and(|ip| ip.is_loopback())
        || host
            .parse::<std::net::Ipv6Addr>()
            .is_ok_and(|ip| ip.is_loopback())
}

fn is_allowed_https_host(host: &str) -> bool {
    let lower = host.to_ascii_lowercase();
    if ALLOWED_PROVIDER_HOSTS.contains(&lower.as_str()) || is_loopback_host(&lower) {
        return true;
    }
    if let Ok(extra) = std::env::var("HERALD_ALLOWED_PROVIDER_HOSTS") {
        return extra
            .split(',')
            .map(|h| h.trim().to_ascii_lowercase())
            .any(|h| !h.is_empty() && h == lower);
    }
    false
}

/// Validate a provider base URL before a client will transmit credentials to
/// it. Accepts `https://…` only for known official payment-provider hosts,
/// loopback hosts, or hosts explicitly listed in `HERALD_ALLOWED_PROVIDER_HOSTS`;
/// accepts `http://…` only for loopback hosts (`localhost`, `127.0.0.0/8`,
/// `[::1]`) used by local test fixtures.
pub fn validate_provider_base_url(raw: &str) -> Result<(), CoreError> {
    let parsed = url::Url::parse(raw).map_err(|_| invalid(raw))?;
    let host = parsed
        .host_str()
        .ok_or_else(|| invalid(raw))?
        .trim_start_matches('[')
        .trim_end_matches(']');
    match parsed.scheme() {
        "https" => {
            if is_allowed_https_host(host) {
                Ok(())
            } else {
                Err(invalid(raw))
            }
        }
        "http" => {
            // Loopback class decided by parsing, not a "127." prefix: a DNS name like
            // 127.0.0.1.attacker.example would otherwise ride the prefix and receive credentials.
            if is_loopback_host(host) {
                Ok(())
            } else {
                Err(invalid(raw))
            }
        }
        _ => Err(invalid(raw)),
    }
}

fn invalid(raw: &str) -> CoreError {
    CoreError::BadRequest(format!(
        "provider base_url must be an allowed https provider endpoint (or loopback for local tests): {raw}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn https_is_accepted_only_for_allowed_hosts() {
        assert!(validate_provider_base_url("https://api.creem.io").is_ok());
        assert!(validate_provider_base_url("https://api.stripe.com/v1").is_ok());
        assert!(validate_provider_base_url("https://api.resend.com").is_ok());
        assert!(validate_provider_base_url("https://dysmsapi.aliyuncs.com").is_ok());
        assert!(validate_provider_base_url("https://api.twilio.com").is_ok());
        assert!(validate_provider_base_url("https://127.0.0.1:8443/base").is_ok());
        // Third-party HTTPS hosts rejected to prevent credential exfiltration outside production labels
        assert!(validate_provider_base_url("https://attacker.example/v1").is_err());
    }

    #[test]
    fn plain_http_is_accepted_only_on_loopback() {
        assert!(validate_provider_base_url("http://127.0.0.1:8080").is_ok());
        assert!(validate_provider_base_url("http://localhost:8080").is_ok());
        assert!(validate_provider_base_url("http://[::1]:8080").is_ok());
        // 客户端不得向任意明文主机传输原始凭证
        assert!(validate_provider_base_url("http://attacker.example").is_err());
        assert!(validate_provider_base_url("ftp://api.creem.io").is_err());
        assert!(validate_provider_base_url("not a url").is_err());
    }

    #[test]
    fn loopback_is_decided_by_parsing_not_by_a_127_prefix() {
        // "127." 前缀曾把任意 127. 开头的 DNS 名当作 loopback 放行 —— 必须由地址解析判定
        assert!(validate_provider_base_url("http://127.0.0.1.attacker.example").is_err());
        assert!(validate_provider_base_url("http://127.foo.example").is_err());
        // 127.0.0.0/8 真实地址放行；WHATWG 解析把 IPv4 简写归一化（127.1 ≡ 127.0.0.1）
        assert!(validate_provider_base_url("http://127.0.0.1").is_ok());
        assert!(validate_provider_base_url("http://127.255.255.254:9443").is_ok());
        assert!(validate_provider_base_url("http://127.1").is_ok());
    }
}
