use axum::extract::FromRequestParts;
use serde::Deserialize;
use tokio::time::{Duration, timeout};

use crate::application::http::real_ip::RealIpConfig;
use crate::application::http::server::api_entities::ApiError;
use crate::application::http::state::AppState;
use herald_core::domain::authorization::permission_service::PermissionService;
use herald_core::domain::client::entities::ClientApp;
use herald_core::domain::ldap::{LdapDirectorySettings, LdapLoginConfig};
use herald_core::infrastructure::cache::CacheBackend;
use herald_core::infrastructure::cache::CacheError;

pub use crate::application::http::rate_limit::rate_limit_hit;

pub fn user_agent_from_headers(headers: &axum::http::HeaderMap) -> Option<String> {
    headers
        .get("user-agent")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string())
}

/// Trusted-proxy-aware client IP extractor: forwarded headers are trusted only when the socket peer is a
/// configured trusted proxy; otherwise the socket IP is used — never a client-supplied header value.
#[derive(Debug)]
pub struct ClientIp(pub String);

impl<S: Send + Sync> FromRequestParts<S> for ClientIp {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _state: &S,
    ) -> Result<Self, Self::Rejection> {
        let socket_ip = parts
            .extensions
            .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
            .map(|ci| ci.0.ip());
        let cfg = parts.extensions.get::<RealIpConfig>();
        Ok(ClientIp(resolve_client_ip(socket_ip, &parts.headers, cfg)))
    }
}

/// Trust-resolution core of the `ClientIp` extractor; pure so it is unit-testable without a router.
fn resolve_client_ip(
    socket_ip: Option<std::net::IpAddr>,
    headers: &axum::http::HeaderMap,
    cfg: Option<&RealIpConfig>,
) -> String {
    // No trusted-proxy config injected → safe default: socket IP only (empty if unknown).
    let Some(cfg) = cfg else {
        return socket_ip.map(|ip| ip.to_string()).unwrap_or_default();
    };
    // Socket peer unknown → cannot establish trust → must not read headers.
    let Some(socket_ip) = socket_ip else {
        return String::new();
    };
    // Socket peer NOT a trusted proxy → forwarded headers may be forged.
    if !cfg.trusts(socket_ip) {
        return socket_ip.to_string();
    }
    let resolved = if cfg.is_xff_chain() {
        headers
            .get("X-Forwarded-For")
            .and_then(|v| v.to_str().ok())
            .and_then(|xff| first_untrusted_in_xff(xff, cfg))
    } else {
        headers
            .get(&cfg.real_ip_header)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<std::net::IpAddr>().ok())
    };
    resolved
        .map(|ip| ip.to_string())
        .unwrap_or_else(|| socket_ip.to_string())
}

/// Walk an `X-Forwarded-For` chain right-to-left, return the first IP not in the trusted-proxy CIDRs;
/// `None` when every IP is trusted (callers fall back to the socket peer).
fn first_untrusted_in_xff(xff: &str, cfg: &RealIpConfig) -> Option<std::net::IpAddr> {
    xff.split(',')
        .rev()
        .map(|s| s.trim())
        .filter_map(|s| s.parse::<std::net::IpAddr>().ok())
        .find(|ip| !cfg.trusts(*ip))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(trusted: &[&str], header: &str) -> RealIpConfig {
        RealIpConfig::new(
            &trusted.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
            header,
        )
        .expect("test fixture CIDRs are valid")
    }

    fn headers(pairs: &[(&str, &str)]) -> axum::http::HeaderMap {
        let mut h = axum::http::HeaderMap::new();
        for (k, v) in pairs {
            h.insert(
                axum::http::HeaderName::from_bytes(k.as_bytes()).unwrap(),
                v.parse().unwrap(),
            );
        }
        h
    }

    /// WHY: a router missing the RealIpConfig extension must never start trusting client-supplied
    /// forwarded headers (recreates the IP-spoofing bug).
    #[test]
    fn no_config_ignores_headers_returns_socket_ip() {
        let h = headers(&[("X-Real-IP", "9.9.9.9"), ("X-Forwarded-For", "9.9.9.9")]);
        let ip = resolve_client_ip(Some("1.2.3.4".parse().unwrap()), &h, None);
        assert_eq!(ip, "1.2.3.4");
    }

    /// WHY: a directly-connecting client can forge every forwarded header; ignoring them is the core
    /// anti-spoofing guarantee (else rate-limit bypass and audit-IP corruption).
    #[test]
    fn untrusted_socket_ignores_forged_headers() {
        let cfg = cfg(&["10.0.0.0/8"], "CF-Connecting-IP");
        let h = headers(&[
            ("X-Real-IP", "9.9.9.9"),
            ("X-Forwarded-For", "9.9.9.9"),
            ("CF-Connecting-IP", "8.8.8.8"),
        ]);
        let ip = resolve_client_ip(Some("5.5.5.5".parse().unwrap()), &h, Some(&cfg));
        assert_eq!(ip, "5.5.5.5");
    }

    /// WHY: behind Cloudflare the socket peer IS a CF IP and CF writes the real client IP into
    /// CF-Connecting-IP — the production happy path.
    #[test]
    fn trusted_socket_reads_cf_connecting_ip() {
        let cfg = cfg(&["10.0.0.0/8"], "CF-Connecting-IP");
        let h = headers(&[("CF-Connecting-IP", "203.0.113.42")]);
        let ip = resolve_client_ip(Some("10.0.0.1".parse().unwrap()), &h, Some(&cfg));
        assert_eq!(ip, "203.0.113.42");
    }

    /// WHY: the leftmost XFF entry (client-set, possibly forged) must never win — an attacker could
    /// otherwise prepend a fake IP and defeat the trust check.
    #[test]
    fn trusted_socket_xff_rightmost_untrusted() {
        let cfg = cfg(&["10.0.0.0/8"], "X-Forwarded-For");
        let h = headers(&[("X-Forwarded-For", "1.1.1.1, 203.0.113.55, 10.0.0.2")]);
        let ip = resolve_client_ip(Some("10.0.0.1".parse().unwrap()), &h, Some(&cfg));
        assert_eq!(ip, "203.0.113.55");
    }

    /// WHY: a trusted proxy with a missing configured header (misconfiguration/health check) must fall
    /// back to the socket peer — an empty IP corrupts audits and makes rate-limit buckets unkeyable.
    #[test]
    fn trusted_socket_missing_header_falls_back_to_socket() {
        let cfg = cfg(&["10.0.0.0/8"], "CF-Connecting-IP");
        let h = headers(&[]); // no CF-Connecting-IP present
        let ip = resolve_client_ip(Some("10.0.0.1".parse().unwrap()), &h, Some(&cfg));
        assert_eq!(ip, "10.0.0.1");
    }

    /// WHY: with an unknown socket peer but a config present, trust cannot be decided — must return
    /// empty rather than read any header.
    #[test]
    fn unknown_socket_returns_empty_even_with_config() {
        let cfg = cfg(&["10.0.0.0/8"], "CF-Connecting-IP");
        let h = headers(&[("CF-Connecting-IP", "203.0.113.99")]);
        let ip = resolve_client_ip(None, &h, Some(&cfg));
        assert_eq!(
            ip, "",
            "unknown socket + present config must not trust any header"
        );
    }

    #[test]
    fn disposable_email_list_matches_flagship_disposable_providers() {
        // A miss means the bundled file was replaced/truncated and no longer covers its threat.
        for domain in ["mailinator.com", "10minutemail.com", "guerrillamail.com"] {
            assert!(
                is_disposable_email(&format!("user@{domain}")),
                "{domain} must be in the bundled list"
            );
        }
    }

    #[test]
    fn disposable_email_list_is_substantially_sized() {
        // Floor guards against a quiet upstream stub (upstream ships ~9,900 domains).
        assert!(DISPOSABLE_EMAIL_DOMAINS.len() > 3_000);
    }

    #[test]
    fn disposable_email_check_spares_ordinary_domains() {
        assert!(!is_disposable_email("user@gmail.com"));
        assert!(!is_disposable_email("user@example.com"));
    }

    #[test]
    fn disposable_email_check_normalizes_domain_case() {
        // Must stay correct even if callers stop pre-normalizing.
        assert!(is_disposable_email("USER@MAILINATOR.COM"));
    }

    #[test]
    fn disposable_email_check_requires_an_at() {
        // Must never fire on non-emails.
        assert!(!is_disposable_email("mailinator.com"));
    }
}

pub fn normalize_email(email: &str) -> String {
    email.trim().to_ascii_lowercase()
}

pub use herald_core::domain::user::phone::{
    ParsedPhone, extract_phone_region, is_supported_country_code, mask_phone, normalize_phone,
    parse_phone,
};

pub fn epoch_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Deserialize)]
struct TurnstileSiteVerifyResp {
    success: bool,
}

/// Turnstile is fully delegated to the Client App (D-PROTECT-01): disabled = skip; enabled = valid token required.
pub async fn verify_turnstile_for_client_app(
    state: &AppState,
    client_app: &ClientApp,
    token: Option<&str>,
    ip: &str,
) -> Result<(), ApiError> {
    if !client_app.turnstile_enabled {
        return Ok(());
    }

    let secret = client_app
        .turnstile_secret_key
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            tracing::error!(
                client_id = %client_app.client_id,
                "Turnstile is enabled but secret key is not configured"
            );
            ApiError::internal("Turnstile secret key is not configured")
        })?;

    let token = token
        .filter(|t| !t.trim().is_empty())
        .ok_or_else(|| ApiError::bad_request("turnstile token is required"))?;

    // Cloudflare Turnstile official test secret: allowed in dev/test, rejected in production —
    // otherwise the captcha silently no-ops (app_env defaults to "production").
    if secret.trim() == "1x0000000000000000000000000000000AA" {
        if herald_core::config::is_production(&state.app_env) {
            tracing::error!(
                client_id = %client_app.client_id,
                "Turnstile test secret is configured in a production environment — rejecting"
            );
            return Err(ApiError::bad_request("Turnstile verification failed"));
        }
        return Ok(());
    }

    let mut form = vec![("secret", secret), ("response", token)];
    if !ip.trim().is_empty() {
        form.push(("remoteip", ip));
    }

    let resp = state
        .http_client
        .post("https://challenges.cloudflare.com/turnstile/v0/siteverify")
        .form(&form)
        .send()
        .await
        .map_err(|_| ApiError::internal("Internal server error"))?;

    let body: TurnstileSiteVerifyResp = resp
        .json()
        .await
        .map_err(|_| ApiError::internal("Internal server error"))?;

    if !body.success {
        return Err(ApiError::unauthorized("turnstile verification failed"));
    }

    Ok(())
}

/// Registration gate; defaults to disabled when no config row exists (fail-closed).
pub async fn is_registration_enabled(state: &AppState, realm_id: &str) -> Result<bool, ApiError> {
    let row = sqlx::query_as::<_, (String,)>(
        "SELECT config_value FROM realm_config
         WHERE realm_id = $1 AND config_type = 'registration' AND config_key = 'enabled' AND enabled = true",
    )
    .bind(realm_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|e| {
        tracing::error!("Failed to query registration config: {e}");
        ApiError::internal("Failed to query registration config")
    })?;

    let enabled = row
        .and_then(|(value,)| match value.to_lowercase().as_str() {
            "true" | "1" | "yes" => Some(true),
            "false" | "0" | "no" => Some(false),
            _ => None,
        })
        .unwrap_or(false); // Default to disabled if no config found

    Ok(enabled)
}

/// Missing or blank `allowed_domains` row = unrestricted; otherwise the email domain must
/// exactly match one comma-separated entry.
pub async fn is_registration_email_domain_allowed(
    state: &AppState,
    realm_id: &str,
    email: &str,
) -> Result<bool, ApiError> {
    let configured: Option<String> = sqlx::query_scalar(
        "SELECT config_value FROM realm_config
         WHERE realm_id = $1
           AND config_type = 'registration'
           AND config_key = 'allowed_domains'
           AND enabled = true",
    )
    .bind(realm_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|error| {
        tracing::error!(%error, %realm_id, "Failed to query registration domain allowlist");
        ApiError::internal("Failed to query registration config")
    })?;

    let Some(configured) = configured.filter(|value| !value.trim().is_empty()) else {
        return Ok(true);
    };
    let Some(email_domain) = normalized_email_domain(email) else {
        return Ok(false);
    };
    Ok(configured
        .split(',')
        .map(|domain| domain.trim().trim_start_matches('@').to_ascii_lowercase())
        .any(|domain| !domain.is_empty() && domain == email_domain))
}

/// Bundled disposable-domain list, compiled in from OUT_DIR by `build.rs` (pinned + sha256-verified;
/// provenance lives there). Entries are lowercased at load so the lowercased query side keeps matching.
static DISPOSABLE_EMAIL_DOMAINS: std::sync::LazyLock<std::collections::HashSet<String>> =
    std::sync::LazyLock::new(|| {
        include_str!(concat!(env!("OUT_DIR"), "/disposable_email_blocklist.conf"))
            .lines()
            .map(|line| line.trim().to_ascii_lowercase())
            .filter(|domain| !domain.is_empty() && !domain.starts_with('#'))
            .collect()
    });

/// Exact-match email-domain extraction shared by the registration allowlist and the disposable list —
/// the realm-settings PRD pins both gates to identical semantics, so they must not normalize independently.
fn normalized_email_domain(email: &str) -> Option<String> {
    email
        .rsplit_once('@')
        .map(|(_, domain)| domain.trim().to_ascii_lowercase())
}

/// Whether the email's domain is in the bundled disposable-domain list.
pub fn is_disposable_email(email: &str) -> bool {
    normalized_email_domain(email)
        .is_some_and(|domain| DISPOSABLE_EMAIL_DOMAINS.contains(domain.as_str()))
}

/// Missing or non-true toggle row = check off (the default can never reject). The in-memory list lookup
/// runs first so ordinary domains skip the config round-trip.
pub async fn is_registration_disposable_email_blocked(
    state: &AppState,
    realm_id: &str,
    email: &str,
) -> Result<bool, ApiError> {
    if !is_disposable_email(email) {
        return Ok(false);
    }
    let row = sqlx::query_scalar::<_, String>(
        "SELECT config_value FROM realm_config
         WHERE realm_id = $1
           AND config_type = 'registration'
           AND config_key = 'block_disposable_domains'
           AND enabled = true",
    )
    .bind(realm_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|error| {
        tracing::error!(%error, %realm_id, "Failed to query block_disposable_domains config");
        ApiError::internal("Failed to query registration config")
    })?;

    let enabled = row
        .map(|value| matches!(value.to_lowercase().as_str(), "true" | "1" | "yes"))
        .unwrap_or(false);
    Ok(enabled)
}

/// Email-verification gate; defaults to not required when no config row exists.
pub async fn is_email_verification_required(
    state: &AppState,
    realm_id: &str,
) -> Result<bool, ApiError> {
    let row = sqlx::query_as::<_, (String,)>(
        "SELECT config_value FROM realm_config
         WHERE realm_id = $1
           AND config_type = 'registration'
           AND config_key = 'require_email_verification'
           AND enabled = true",
    )
    .bind(realm_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|e| {
        tracing::error!("Failed to query email verification config: {e}");
        ApiError::internal("Failed to query email verification config")
    })?;

    let required = row
        .and_then(|(value,)| match value.to_lowercase().as_str() {
            "true" | "1" | "yes" => Some(true),
            "false" | "0" | "no" => Some(false),
            _ => None,
        })
        .unwrap_or(false); // Default to NOT required if no config found

    if required {
        let email_ready = is_email_configured(state, realm_id).await?;
        if !email_ready {
            tracing::warn!(
                realm_id = %realm_id,
                "Email verification requested but email not configured, forcing false"
            );
            return Ok(false);
        }
    }

    Ok(required)
}

/// Public signup toggle; fail-closed — a missing or non-true row refuses provisioning.
pub async fn is_platform_signup_enabled(state: &AppState) -> Result<bool, ApiError> {
    admin_realm_bool_config(state, "platform_signup", "platform signup").await
}

/// Fail-closed read of an admin-realm boolean switch: the row must exist, be enabled, and carry a
/// true-ish value; surrounding whitespace is ignored.
async fn admin_realm_bool_config(
    state: &AppState,
    config_type: &str,
    log_label: &str,
) -> Result<bool, ApiError> {
    let row = sqlx::query_as::<_, (String,)>(
        "SELECT config_value FROM realm_config
         WHERE realm_id = $1 AND config_type = $2 AND config_key = 'enabled' AND enabled = true",
    )
    .bind(herald_core::domain::realm::ADMIN_REALM_ID)
    .bind(config_type)
    .fetch_optional(&state.pool)
    .await
    .map_err(|e| {
        tracing::error!("Failed to query {log_label} config: {e}");
        ApiError::internal(format!("Failed to query {log_label} config"))
    })?;

    let enabled = row
        .and_then(|(value,)| {
            crate::application::http::common::public_helper::parse_bool(value.trim())
        })
        .unwrap_or(false);

    Ok(enabled)
}

/// Welcome-email toggle; fail-closed like platform signup and independent of it.
pub async fn is_welcome_email_enabled(state: &AppState) -> Result<bool, ApiError> {
    admin_realm_bool_config(state, "welcome_email", "welcome email").await
}

pub async fn is_email_configured(state: &AppState, realm_id: &str) -> Result<bool, ApiError> {
    let status =
        herald_core::third::email::EmailService::is_email_configured(&state.pool, realm_id)
            .await
            .map_err(|e| {
                tracing::error!("Failed to query email config: {e}");
                ApiError::internal("Failed to query email config")
            })?;

    Ok(status.configured)
}

/// `email_otp`/`settings` JSON; `#[serde(default)]` degrades partial/legacy payloads to disabled.
#[derive(serde::Deserialize, Default)]
#[serde(default)]
pub struct EmailOtpSettings {
    pub enabled: bool,
    pub auto_register: bool,
}

/// Loads `email_otp`/`settings`; missing or malformed payload yields the all-false default, never an
/// error. Callers needing both flags should call this once to avoid a double row read.
pub async fn load_email_otp_settings(
    state: &AppState,
    realm_id: &str,
) -> Result<EmailOtpSettings, ApiError> {
    let row = sqlx::query_as::<_, (String,)>(
        "SELECT config_value FROM realm_config
         WHERE realm_id = $1 AND config_type = 'email_otp' AND config_key = 'settings' AND enabled = true",
    )
    .bind(realm_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|e| {
        tracing::error!("Failed to query email OTP config: {e}");
        ApiError::internal("Failed to query email OTP config")
    })?;

    let Some((raw,)) = row else {
        return Ok(EmailOtpSettings::default());
    };

    let settings: EmailOtpSettings = serde_json::from_str(&raw).unwrap_or_else(|e| {
        tracing::error!("Failed to parse email OTP settings JSON: {e}; using default");
        EmailOtpSettings::default()
    });

    Ok(settings)
}

/// Opt-in per realm: false unless the `email_otp`/`settings` row is active with `enabled: true`.
pub async fn is_email_otp_enabled(state: &AppState, realm_id: &str) -> Result<bool, ApiError> {
    let settings = load_email_otp_settings(state, realm_id).await?;
    Ok(settings.enabled)
}

/// `phone_login`/`settings` JSON. Fail-closed: missing `enabled` = disabled; a missing country code
/// falls back to CN (an empty region would 400 every `normalize_phone` while status reports enabled).
#[derive(serde::Deserialize, Default, serde::Serialize)]
#[serde(default)]
pub struct PhoneLoginSettings {
    pub enabled: bool,
    #[serde(default = "phone_login_default_country_code")]
    pub default_country_code: String,
}

fn phone_login_default_country_code() -> String {
    "CN".to_string()
}

impl PhoneLoginSettings {
    pub fn disabled_default() -> Self {
        Self {
            enabled: false,
            default_country_code: phone_login_default_country_code(),
        }
    }
}

/// Fail-closed: a missing, disabled, or malformed row yields the disabled default.
pub async fn load_phone_login_settings_with_executor<'e, E>(
    executor: E,
    realm_id: &str,
) -> Result<PhoneLoginSettings, ApiError>
where
    E: sqlx::Executor<'e, Database = sqlx::Postgres>,
{
    let row = sqlx::query_as::<_, (String,)>(
        "SELECT config_value FROM realm_config
         WHERE realm_id = $1 AND config_type = 'phone_login' AND config_key = 'settings' AND enabled = true",
    )
    .bind(realm_id)
    .fetch_optional(executor)
    .await
    .map_err(|e| {
        tracing::error!("Failed to query phone login config: {e}");
        ApiError::internal("Failed to query phone login config")
    })?;

    let Some((raw,)) = row else {
        return Ok(PhoneLoginSettings::disabled_default());
    };

    let settings: PhoneLoginSettings = serde_json::from_str(&raw).unwrap_or_else(|e| {
        tracing::error!("Failed to parse phone login settings JSON: {e}; using default");
        PhoneLoginSettings::disabled_default()
    });
    Ok(settings)
}

pub async fn load_phone_login_settings(
    state: &AppState,
    realm_id: &str,
) -> Result<PhoneLoginSettings, ApiError> {
    load_phone_login_settings_with_executor(&state.pool, realm_id).await
}

pub async fn is_phone_login_enabled(state: &AppState, realm_id: &str) -> Result<bool, ApiError> {
    let settings = load_phone_login_settings(state, realm_id).await?;
    Ok(settings.enabled)
}

/// `legal`/`settings` consent switch. Fail-open, unlike every other realm switch: public realms rely
/// on consent being on, so a missing/malformed row must preserve enabled behavior. `enabled` is
/// required on purpose — a serde default would silently flip a keyless row to disabled.
#[derive(serde::Deserialize)]
pub struct LegalConsentSettings {
    pub enabled: bool,
}

impl LegalConsentSettings {
    pub fn enabled_default() -> Self {
        Self { enabled: true }
    }
}

/// Loads the consent switch; missing or malformed rows yield the enabled default — never an error.
pub async fn load_legal_consent_settings(
    state: &AppState,
    realm_id: &str,
) -> Result<LegalConsentSettings, ApiError> {
    let row = sqlx::query_as::<_, (String,)>(
        "SELECT config_value FROM realm_config
         WHERE realm_id = $1 AND config_type = 'legal' AND config_key = 'settings' AND enabled = true",
    )
    .bind(realm_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|e| {
        tracing::error!("Failed to query legal consent config: {e}");
        ApiError::internal("Failed to query legal consent config")
    })?;

    let Some((raw,)) = row else {
        return Ok(LegalConsentSettings::enabled_default());
    };

    let settings: LegalConsentSettings = serde_json::from_str(&raw).unwrap_or_else(|e| {
        tracing::error!(
            "Failed to parse legal consent settings JSON: {e}; using default (enabled)"
        );
        LegalConsentSettings::enabled_default()
    });
    Ok(settings)
}

/// Storage errors degrade to "gate on" (fail-open) so logins are never bricked.
pub async fn legal_consent_enabled_or_default(state: &AppState, realm_id: &str) -> bool {
    match load_legal_consent_settings(state, realm_id).await {
        Ok(settings) => settings.enabled,
        Err(e) => {
            tracing::warn!(
                realm_id = realm_id,
                error = %e,
                "legal consent switch lookup failed; treating as enabled (fail-open)"
            );
            true
        }
    }
}

pub async fn is_sms_configured(state: &AppState, realm_id: &str) -> Result<bool, ApiError> {
    herald_core::third::sms::SmsService::is_sms_configured(&state.pool, realm_id)
        .await
        .map_err(|e| {
            tracing::error!("Failed to query SMS config: {e}");
            ApiError::internal("Failed to query SMS config")
        })
}

// Shared by the login, bind and admin-rebind OTP families: the claim protocol and constant-time
// comparison must exist exactly once.

/// Purpose of a scoped SMS OTP challenge (US-SP-001): prevents cross-purpose reuse.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SmsOtpPurpose {
    Login,
    Bind,
    AdminRebind,
}

/// Context-bound SMS OTP payload (US-SP-001): locks the code to `(realm_id, client_id,
/// user_id, phone_e164, purpose, phone_version)` so cross-app, cross-purpose, and
/// post-rebind/unbind/deletion submissions (including A -> B -> A) fail immediately.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedSmsOtp {
    pub code: String,
    pub realm_id: String,
    pub client_id: String,
    pub user_id: uuid::Uuid,
    pub phone_e164: String,
    pub purpose: SmsOtpPurpose,
    pub phone_version: i64,
    pub max_attempts: i64,
    pub expires_at_ms: u64,
}

impl ScopedSmsOtp {
    /// Verify the context-bound OTP invariants (US-SP-001). Optional dimensions
    /// (`user_id`, `phone_e164`, `phone_version`) are checked when provided.
    pub fn matches_context(
        &self,
        realm_id: &str,
        client_id: &str,
        user_id: Option<uuid::Uuid>,
        phone_e164: Option<&str>,
        purpose: SmsOtpPurpose,
        phone_version: Option<i64>,
    ) -> bool {
        self.realm_id == realm_id
            && self.client_id == client_id
            && self.purpose == purpose
            && user_id.is_none_or(|uid| self.user_id == uid)
            && phone_e164.is_none_or(|p| self.phone_e164 == p)
            && phone_version.is_none_or(|v| self.phone_version == v)
    }
}

impl OtpRecord for ScopedSmsOtp {
    fn code(&self) -> &str {
        &self.code
    }
    fn max_attempts(&self) -> i64 {
        self.max_attempts
    }
    fn expires_at_ms(&self) -> u64 {
        self.expires_at_ms
    }
}

/// Lets OTP families with extra payload fields share the claim/store primitives.
pub trait OtpRecord: serde::Serialize + serde::de::DeserializeOwned {
    fn code(&self) -> &str;
    fn max_attempts(&self) -> i64;
    fn expires_at_ms(&self) -> u64;
}

pub fn now_epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// sha256 hex digest of an OTP code: the at-rest representation, so a Redis read-only leak exposes
/// nothing redeemable. Alias of `hash_verification_code` so the DB and Redis write paths cannot drift.
pub fn hash_otp_code(code: &str) -> String {
    herald_core::domain::common::code_digest::hash_verification_code(code)
}

/// Debug companion key (`{key}:debug`): non-production send paths mirror the raw code so demo/E2E
/// suites without a readable mailbox can complete OTP flows; production never writes it.
pub fn otp_debug_key(key: &str) -> String {
    format!("{key}:debug")
}

/// Debug-echo key for an email verification code, keyed by the sha256 digest of the normalized email
/// (no PII in keys). Same non-production-only contract as [`otp_debug_key`].
pub fn email_code_debug_key(realm_id: &str, code_type: &str, email: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(normalize_email(email).as_bytes());
    let digest = hex::encode(hasher.finalize());
    format!("emailcode:{realm_id}:{code_type}:{digest}")
}

/// Mirror the raw OTP code under [`otp_debug_key`]; no-op in production (the raw code must never reach
/// production Redis). The redeemable digest is already stored by then, so echo failures degrade to a warn.
pub async fn store_otp_debug_echo(
    cache: &CacheBackend,
    key: &str,
    code: &str,
    ttl_secs: u64,
    app_env: &str,
) -> Result<(), ApiError> {
    if herald_core::config::is_production(app_env) {
        return Ok(());
    }
    let echo_key = otp_debug_key(key);
    if let Err(e) = cache
        .set_ex(&echo_key, code.as_bytes().to_vec(), ttl_secs)
        .await
    {
        tracing::warn!(error = %e, "Failed to store OTP debug echo in the cache backend");
    }
    Ok(())
}

/// Best-effort non-production debug echo for email verification codes; owns production gating, Redis
/// connection, key derivation and TTL so each send path is a single call. Failures degrade to a warn.
pub async fn store_email_code_debug_echo(
    state: &AppState,
    realm_id: &str,
    code_type: &str,
    email: &str,
    code: &str,
) {
    use herald_core::domain::security_constants::EMAIL_VERIFICATION_CODE_TTL_SECONDS;

    if herald_core::config::is_production(&state.app_env) {
        return;
    }
    let key = email_code_debug_key(realm_id, code_type, email);
    let _ = store_otp_debug_echo(
        &state.cache,
        &key,
        code,
        EMAIL_VERIFICATION_CODE_TTL_SECONDS,
        &state.app_env,
    )
    .await;
}

/// Constant-time comparison; every SMS OTP code check must go through this,
/// never `==`.
pub fn constant_time_eq(a: &str, b: &str) -> bool {
    let (a_bytes, b_bytes) = (a.as_bytes(), b.as_bytes());
    if a_bytes.len() != b_bytes.len() {
        return false;
    }
    let mut diff: u8 = 0;
    for (x, y) in a_bytes.iter().zip(b_bytes.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Why a code attempt failed. All variants map to 400; callers with family-specific wording map the
/// variants themselves instead of using [`sms_otp_failure_error`].
pub enum SmsOtpFailure {
    Expired,
    Invalid,
    Exhausted,
}

pub fn sms_otp_failure_error(failure: SmsOtpFailure) -> ApiError {
    let message = match failure {
        SmsOtpFailure::Expired => "Verification code expired, please request a new one",
        SmsOtpFailure::Invalid => "Invalid or expired verification code",
        SmsOtpFailure::Exhausted => "Too many attempts, please request a new code",
    };
    ApiError::bad_request(message)
}

/// Atomic GET+DEL claim: two concurrent requests presenting the same code cannot both consume it. On
/// mismatch the code is restored (NX, unless attempts ran out); attempts count in a separate INCR key
/// so concurrent guesses cannot undercount.
pub async fn claim_sms_otp_code<T: OtpRecord>(
    cache: &CacheBackend,
    key: &str,
    attempts_key: &str,
    code: &str,
    app_env: &str,
) -> Result<Result<T, SmsOtpFailure>, ApiError> {
    let cache_err = |e: CacheError| {
        tracing::error!(error = %e, "Cache operation error in SMS OTP claim");
        ApiError::internal("Redis operation error")
    };
    let stored_raw: Option<String> = cache
        .get_del(key)
        .await
        .map_err(&cache_err)?
        .and_then(|bytes| String::from_utf8(bytes).ok());
    // Drop the non-production debug echo with the record so the raw code
    // never outlives the consumable it mirrors. Production never writes an
    // echo (see `store_otp_debug_echo`) and skips the DEL; elsewhere a
    // failed echo cleanup must at least surface in the logs.
    if !herald_core::config::is_production(app_env)
        && let Err(e) = cache.del(&otp_debug_key(key)).await
    {
        tracing::warn!(error = %e, "Failed to drop OTP debug echo after claim");
    }
    let Some(stored_json) = stored_raw else {
        return Ok(Err(SmsOtpFailure::Expired));
    };
    let stored: T = serde_json::from_str(&stored_json).map_err(|e| {
        tracing::error!(error = %e, "Failed to parse stored SMS OTP JSON");
        ApiError::internal("Redis operation error")
    })?;

    if constant_time_eq(&hash_otp_code(code), stored.code()) {
        cache.del(attempts_key).await.map_err(&cache_err)?;
        return Ok(Ok(stored));
    }

    let attempts: i64 = cache.incr(attempts_key, 1).await.map_err(&cache_err)?;
    if attempts == 1 {
        // TTL recomputed from the stored absolute expiry (post-claim TTL is negative); `.max(1)` avoids
        // leaving the counter with no TTL at all.
        let remaining_secs = (stored.expires_at_ms().saturating_sub(now_epoch_ms()) / 1000).max(1);
        cache
            .expire(attempts_key, remaining_secs as u64)
            .await
            .map_err(&cache_err)?;
    }
    if attempts >= stored.max_attempts() {
        // Burned: drop the counter too so the user must request a new code.
        cache.del(attempts_key).await.map_err(cache_err)?;
        return Ok(Err(SmsOtpFailure::Exhausted));
    }
    // NX so a newer code is never clobbered; a failed restore burns the code.
    // Millisecond TTL: the restore must not outlive the recorded absolute
    // expiry (the claim path re-checks nothing).
    let remaining_ms = stored.expires_at_ms().saturating_sub(now_epoch_ms());
    if remaining_ms > 0 {
        let restore = cache
            .set_if_absent_ms(key, stored_json.as_bytes().to_vec(), remaining_ms as u64)
            .await;
        if let Err(e) = restore {
            tracing::warn!(error = %e, "Failed to restore claimed SMS OTP code");
        }
    }
    Ok(Err(SmsOtpFailure::Invalid))
}

/// Newest-wins SET EX plus a cleared attempt counter: a leftover counter must not count against the new code.
pub async fn store_otp_record<T: OtpRecord>(
    cache: &CacheBackend,
    key: &str,
    attempts_key: &str,
    record: &T,
    ttl_secs: u64,
) -> Result<(), ApiError> {
    let stored_json = serde_json::to_string(record)
        .map_err(|_| ApiError::internal("Failed to serialize OTP state"))?;
    cache
        .set_ex(key, stored_json.as_bytes().to_vec(), ttl_secs)
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "Failed to store SMS OTP code in the cache backend");
            ApiError::internal("Redis operation error")
        })?;
    cache.del(attempts_key).await.map_err(|e| {
        tracing::error!(error = %e, "Failed to reset SMS OTP attempt counter");
        ApiError::internal("Redis operation error")
    })?;
    Ok(())
}

/// Short-circuiting policy check for session `auth_method`: non-phone auth methods
/// are always allowed without querying `realm_config`.
pub async fn client_allows_session_auth_method(
    state: &AppState,
    realm_id: &str,
    phone_policy: herald_core::domain::client::entities::ClientPhonePolicy,
    auth_method: herald_core::domain::authentication::entities::AuthMethod,
) -> Result<bool, ApiError> {
    if !auth_method.is_phone_auth() {
        return Ok(true);
    }
    let realm_phone_enabled = is_phone_login_enabled(state, realm_id).await?;
    Ok(phone_policy.allows_session_auth_method(realm_phone_enabled, auth_method))
}

pub async fn store_scoped_sms_otp_code(
    cache: &CacheBackend,
    key: &str,
    attempts_key: &str,
    code: &str,
    realm_id: &str,
    client_id: &str,
    user_id: uuid::Uuid,
    phone_e164: &str,
    purpose: SmsOtpPurpose,
    phone_version: i64,
) -> Result<(), ApiError> {
    let record = ScopedSmsOtp {
        code: hash_otp_code(code),
        realm_id: realm_id.to_string(),
        client_id: client_id.to_string(),
        user_id,
        phone_e164: phone_e164.to_string(),
        purpose,
        phone_version,
        max_attempts: herald_core::domain::security_constants::SMS_OTP_MAX_ATTEMPTS,
        expires_at_ms: now_epoch_ms().saturating_add(
            herald_core::domain::security_constants::SMS_OTP_CODE_TTL_SECONDS.saturating_mul(1000),
        ),
    };
    store_otp_record(
        cache,
        key,
        attempts_key,
        &record,
        herald_core::domain::security_constants::SMS_OTP_CODE_TTL_SECONDS,
    )
    .await
}

/// Unconfigured channel / unlisted region / unavailable channel → 400 (no fake success);
/// upstream failure → 502. Shared so status codes cannot drift between send entrances.
pub fn map_sms_send_error(e: herald_core::third::sms::SmsError) -> ApiError {
    match e {
        herald_core::third::sms::SmsError::NotConfigured => {
            ApiError::bad_request("SMS channel is not configured")
        }
        herald_core::third::sms::SmsError::UnsupportedDestination => {
            ApiError::bad_request("Destination is not supported by the configured SMS provider")
        }
        herald_core::third::sms::SmsError::RegionNotAllowed(region) => ApiError::bad_request(
            format!("SMS delivery to region {region} is not enabled for this realm"),
        ),
        herald_core::third::sms::SmsError::ChannelUnavailable(_) => {
            ApiError::bad_request("Configured SMS channel for this region is unavailable")
        }
        herald_core::third::sms::SmsError::Upstream(_) => ApiError::new(
            axum::http::StatusCode::BAD_GATEWAY,
            "Upstream service unavailable",
        ),
    }
}

/// 409 body for `phone_already_in_use`; the frontend and tests key on this code string.
pub fn phone_in_use_conflict() -> ApiError {
    ApiError::with_json(
        axum::http::StatusCode::CONFLICT,
        serde_json::json!({
            "code": "phone_already_in_use",
            "message": "Phone number is already in use"
        }),
    )
}

/// Parse and gate the `ldap/settings` JSON: `None` when malformed, not enabled, or the credential
/// channel is insecure (legacy `ldap://` rows without StartTLS fail closed). Shared by the login and
/// status paths.
fn parse_enabled_ldap_settings(raw: &str) -> Option<LdapDirectorySettings> {
    let settings: LdapDirectorySettings = serde_json::from_str(raw).unwrap_or_else(|e| {
        tracing::error!("Failed to parse LDAP settings JSON: {e}; treating as disabled");
        LdapDirectorySettings::default()
    });
    (settings.enabled && settings.is_credential_channel_secure()).then_some(settings)
}

/// Load the LDAP login config (`ldap/settings` + separately-stored `ldap/bind_password`). Returns
/// `Ok(None)` — treated as "not enabled" by both the status endpoint and the login gate — when the
/// settings row is missing, malformed, not enabled, or insecure.
pub async fn load_ldap_config(
    state: &AppState,
    realm_id: &str,
) -> Result<Option<LdapLoginConfig>, ApiError> {
    // One round trip for both keys. No row-level `enabled` filter: the JSON `enabled` field is the sole
    // enablement signal; the row-level column is display redundancy only.
    let rows = sqlx::query_as::<_, (String, String)>(
        "SELECT config_key, config_value FROM realm_config
         WHERE realm_id = $1 AND config_type = 'ldap'
           AND config_key IN ('settings', 'bind_password')",
    )
    .bind(realm_id)
    .fetch_all(&state.pool)
    .await
    .map_err(|e| {
        tracing::error!("Failed to query LDAP config: {e}");
        ApiError::internal("Failed to query LDAP config")
    })?;

    let mut raw_settings: Option<String> = None;
    let mut bind_password: Option<String> = None;
    for (key, value) in rows {
        match key.as_str() {
            "settings" => raw_settings = Some(value),
            // Sealed at rest — unseal on the way out; legacy plaintext passes through unchanged.
            "bind_password" => {
                bind_password = Some(
                    herald_core::infrastructure::secret_sealing::unseal_secret_or_passthrough(
                        &value,
                    ),
                )
            }
            _ => {}
        }
    }

    let settings = raw_settings
        .as_deref()
        .and_then(parse_enabled_ldap_settings);

    let Some(settings) = settings else {
        return Ok(None);
    };

    // An absent bind_password row + configured bind_dn is a directory misconfiguration the adapter
    // reports as "unavailable" (the adapter owns that classification).
    Ok(Some(LdapLoginConfig {
        settings,
        bind_password,
    }))
}

/// Public enablement signal for `GET /api/auth/{realmId}/ldap/status` — true only when a well-formed,
/// enabled, encrypted-channel `ldap/settings` row exists (fail-closed). Reads only the settings row:
/// the unauthenticated endpoint must not load the `bind_password` secret.
pub async fn is_ldap_enabled(state: &AppState, realm_id: &str) -> Result<bool, ApiError> {
    let row = sqlx::query_as::<_, (String,)>(
        "SELECT config_value FROM realm_config
         WHERE realm_id = $1 AND config_type = 'ldap' AND config_key = 'settings'",
    )
    .bind(realm_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|e| {
        tracing::error!("Failed to query LDAP settings config: {e}");
        ApiError::internal("Failed to query LDAP config")
    })?;

    Ok(row
        .and_then(|(raw,)| parse_enabled_ldap_settings(&raw))
        .is_some())
}

/// Centralized permission check with timeout and consistent error conversion.
pub async fn check_permission_with_timeout(
    state: &AppState,
    realm_id: &str,
    user_id: &str,
    resource: &str,
    action: &str,
) -> Result<bool, ApiError> {
    let permission_checker = &state.permission_checker;

    let result = timeout(
        Duration::from_secs(5),
        permission_checker.check_permission(realm_id, user_id, resource, action),
    )
    .await
    .map_err(|e| ApiError::internal(format!("Permission check timeout: {}", e)))?;

    result.map_err(|e| ApiError::internal(format!("Permission check failed: {}", e)))
}

/// Require a specific permission, returning Forbidden if not granted.
pub async fn require_permission(
    state: &AppState,
    realm_id: &str,
    user_id: &str,
    resource: &str,
    action: &str,
    permission_name: &str,
) -> Result<(), ApiError> {
    let has_permission =
        check_permission_with_timeout(state, realm_id, user_id, resource, action).await?;

    if !has_permission {
        // Audit PRD §4.2: denied (403) operations must also produce a failed audit event; best-effort.
        crate::application::http::common::auth_utils::record_permission_denied_audit(
            state, realm_id, user_id, None, resource, action,
        )
        .await;
        return Err(ApiError::forbidden(format!(
            "Missing {permission_name} permission"
        )));
    }

    Ok(())
}

#[cfg(test)]
mod sms_otp_tests {
    use super::*;

    // WHY: the stored JSON is a live wire format — changing a serde field
    // name would invalidate every in-flight stored code.
    #[test]
    fn scoped_sms_otp_round_trips_wire_fields() {
        let user_id = uuid::Uuid::nil();
        let stored = ScopedSmsOtp {
            code: "123456".to_string(),
            realm_id: "master".to_string(),
            client_id: "portal".to_string(),
            user_id,
            phone_e164: "+8613800138000".to_string(),
            purpose: SmsOtpPurpose::Login,
            phone_version: 2,
            max_attempts: 5,
            expires_at_ms: 1_700_000_000_000,
        };
        let json = serde_json::to_string(&stored).unwrap();
        assert!(
            json.contains("\"code\":\"123456\""),
            "stored JSON must carry the code field verbatim; got {json}"
        );
        let back: ScopedSmsOtp = serde_json::from_str(&json).unwrap();
        assert_eq!(back.code, "123456");
        assert_eq!(back.max_attempts, 5);
        assert!(back.matches_context(
            "master",
            "portal",
            Some(user_id),
            Some("+8613800138000"),
            SmsOtpPurpose::Login,
            Some(2),
        ));
        assert!(!back.matches_context(
            "master",
            "other",
            Some(user_id),
            Some("+8613800138000"),
            SmsOtpPurpose::Login,
            Some(2),
        ));
    }

    // WHY: must agree with plain equality while never short-circuiting (timing side-channel).
    #[test]
    fn constant_time_eq_matches_equality() {
        assert!(constant_time_eq("abc", "abc"));
        assert!(constant_time_eq("123456", "123456"));
        assert!(!constant_time_eq("abc", "abd"));
        assert!(!constant_time_eq("abc", "abcd"));
        assert!(!constant_time_eq("123456", "654321"));
    }

    // WHY: the 400/502 mapping is shared by send paths in three crates; drift would change one entrance only.
    #[test]
    fn sms_send_error_mapping_keeps_the_contract() {
        assert_eq!(
            map_sms_send_error(herald_core::third::sms::SmsError::NotConfigured).status(),
            axum::http::StatusCode::BAD_REQUEST
        );
        assert_eq!(
            map_sms_send_error(herald_core::third::sms::SmsError::UnsupportedDestination).status(),
            axum::http::StatusCode::BAD_REQUEST
        );
        assert_eq!(
            map_sms_send_error(herald_core::third::sms::SmsError::RegionNotAllowed(
                "GB".into()
            ))
            .status(),
            axum::http::StatusCode::BAD_REQUEST
        );
        assert_eq!(
            map_sms_send_error(herald_core::third::sms::SmsError::ChannelUnavailable(
                "ch-1".into()
            ))
            .status(),
            axum::http::StatusCode::BAD_REQUEST
        );
        assert_eq!(
            map_sms_send_error(herald_core::third::sms::SmsError::Upstream(
                "signature=s3cret".into()
            ))
            .status(),
            axum::http::StatusCode::BAD_GATEWAY
        );
    }

    // WHY: a missing country code must fall back to CN — an empty region 400s every phone while status reports enabled.
    #[test]
    fn phone_login_settings_missing_country_falls_back_to_cn() {
        let settings: PhoneLoginSettings = serde_json::from_str(r#"{"enabled":true}"#).unwrap();
        assert!(settings.enabled);
        assert_eq!(settings.default_country_code, "CN");
        assert_eq!(
            PhoneLoginSettings::disabled_default().default_country_code,
            "CN"
        );
    }
}
