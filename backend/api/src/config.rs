use std::fs;

#[derive(serde::Deserialize, Clone)]
pub struct ApiConfig {
    pub database: DatabaseConfig,
    // Defaulted so memory-cache-mode configs ([cache] backend = "memory") can
    // omit the [redis] section entirely.
    #[serde(default = "default_redis_config")]
    pub redis: RedisConfig,
    #[serde(default)]
    pub cache: herald_api_base::config::CacheConfig,
    pub server: ServerConfig,
    pub frontend: FrontendConfig,
    #[serde(default)]
    pub jwt: Option<JwtConfig>,
    #[serde(default)]
    pub api_key: ApiKeyConfig,
    #[serde(default)]
    _email: Option<EmailConfig>,
    /// `cname_target` = Herald-owned CNAME target for tenants; `ask_key` = Caddy ask shared secret (validated at server build).
    #[serde(default)]
    pub custom_domain: CustomDomainSettingsConfig,
    #[serde(default)]
    pub observability: ObservabilityConfig,
    #[serde(default)]
    pub google_oauth: GoogleOAuthConfig,
    #[serde(default)]
    pub apple_oauth: AppleOAuthConfig,
    #[serde(default)]
    pub webhook_delivery: herald_core::domain::webhook_outbound::WebhookDeliveryConfig,
    #[serde(default)]
    pub enterprise_identity: EnterpriseIdentityConfig,
    #[serde(default)]
    pub outbound_scim: herald_core::domain::identity_center::OutboundScimConfig,
}

#[derive(serde::Deserialize, Clone, Debug, Default)]
pub struct EnterpriseIdentityConfig {
    #[serde(default)]
    pub enabled: bool,
}

#[derive(serde::Deserialize, Clone)]
pub struct DatabaseConfig {
    pub url: String,
    #[serde(default = "default_max_connections")]
    pub max_connections: u32,
    #[serde(default = "default_acquire_timeout_secs")]
    pub acquire_timeout_secs: u64,
    #[serde(default = "default_idle_timeout_secs")]
    pub idle_timeout_secs: u64,
    #[serde(default = "default_max_lifetime_secs")]
    pub max_lifetime_secs: u64,
    #[serde(default = "default_connect_timeout_secs")]
    pub connect_timeout_secs: u64,
}

fn default_max_connections() -> u32 {
    100
}

fn default_acquire_timeout_secs() -> u64 {
    30
}

fn default_idle_timeout_secs() -> u64 {
    600
}

fn default_max_lifetime_secs() -> u64 {
    1800
}

fn default_connect_timeout_secs() -> u64 {
    10
}

fn default_redis_config() -> RedisConfig {
    RedisConfig {
        url: default_redis_url(),
    }
}

#[derive(serde::Deserialize, Clone)]
pub struct RedisConfig {
    #[serde(default = "default_redis_url")]
    pub url: String,
}

#[derive(serde::Deserialize, Clone)]
pub struct ServerConfig {
    #[serde(default = "default_bind_address")]
    pub bind_address: String,
    #[serde(default = "default_log_level")]
    pub log_level: String,
    #[serde(default = "default_app_env")]
    pub app_env: String,
    /// Trusted reverse-proxy CIDRs; forwarded IP headers are honored only from these
    /// socket peers. Empty (default) = trust nothing (correct for direct exposure).
    #[serde(default)]
    pub trusted_proxies: Vec<String>,
    /// Header a trusted proxy writes the client IP into. "X-Forwarded-For" (default)
    /// uses the rightmost-untrusted algorithm; others are read as a single value.
    #[serde(default = "default_real_ip_header")]
    pub real_ip_header: String,
}

#[derive(serde::Deserialize, Clone)]
pub struct FrontendConfig {
    #[serde(default = "default_frontend_url")]
    pub url: String,
    #[serde(default)]
    pub static_dir: Option<String>,
}

#[derive(serde::Deserialize, Clone)]
pub struct JwtConfig {
    pub secret: String,
}

#[derive(serde::Deserialize, Clone, Default)]
pub struct ApiKeyConfig {
    /// Deployment-unique pepper mixed into API key SHA-256 digests; required in production.
    #[serde(default)]
    pub salt: String,
}

#[derive(serde::Deserialize, Clone)]
pub struct EmailConfig {
    _api_key: String,
}

#[derive(serde::Deserialize, Clone, Default)]
pub struct CustomDomainSettingsConfig {
    /// Herald-owned hostname tenants CNAME their custom login domain to; surfaced to realm admins as `cnameTarget`.
    #[serde(default)]
    pub cname_target: String,
    /// Shared secret for the Caddy On-Demand TLS ask endpoint; validated at server build.
    #[serde(default)]
    pub ask_key: String,
}

/// Read from AppState (not the DB) so scenario tests can point the JWKS at a wiremock.
#[derive(serde::Deserialize, Clone)]
pub struct GoogleOAuthConfig {
    #[serde(default = "default_google_jwks_url")]
    pub jwks_url: String,
}

fn default_google_jwks_url() -> String {
    herald_core::infrastructure::oauth::google::GoogleOAuthProvider::GOOGLE_JWKS_URL.to_string()
}

impl Default for GoogleOAuthConfig {
    fn default() -> Self {
        Self {
            jwks_url: default_google_jwks_url(),
        }
    }
}

/// Same AppState injection as `GoogleOAuthConfig` (wiremock-overridable in tests).
#[derive(serde::Deserialize, Clone)]
pub struct AppleOAuthConfig {
    #[serde(default = "default_apple_jwks_url")]
    pub jwks_url: String,
}

fn default_apple_jwks_url() -> String {
    herald_core::infrastructure::oauth::apple::AppleOAuthProvider::JWKS_URL.to_string()
}

impl Default for AppleOAuthConfig {
    fn default() -> Self {
        Self {
            jwks_url: default_apple_jwks_url(),
        }
    }
}

#[derive(serde::Deserialize, Clone)]
pub struct ObservabilityConfig {
    #[serde(default = "default_service_name")]
    pub service_name: String,
    #[serde(default = "default_otlp_endpoint")]
    pub otlp_endpoint: String,
    #[serde(default = "default_metrics_export_interval_secs")]
    pub metrics_export_interval_secs: u64,
    #[serde(default)]
    pub traces_enabled: bool,
    #[serde(default = "default_sqlx_slow_statement_ms")]
    pub sqlx_slow_statement_ms: u64,
}

impl Default for ObservabilityConfig {
    fn default() -> Self {
        Self {
            service_name: default_service_name(),
            otlp_endpoint: default_otlp_endpoint(),
            metrics_export_interval_secs: default_metrics_export_interval_secs(),
            traces_enabled: false,
            sqlx_slow_statement_ms: default_sqlx_slow_statement_ms(),
        }
    }
}

fn default_service_name() -> String {
    "herald-api".to_string()
}

fn default_otlp_endpoint() -> String {
    "http://localhost:4318".to_string()
}

fn default_metrics_export_interval_secs() -> u64 {
    5
}

fn default_sqlx_slow_statement_ms() -> u64 {
    200
}

fn default_redis_url() -> String {
    "redis://127.0.0.1:6379".to_string()
}

fn default_bind_address() -> String {
    "0.0.0.0:3000".to_string()
}

fn default_log_level() -> String {
    "info".to_string()
}

fn default_app_env() -> String {
    "production".to_string()
}

fn default_real_ip_header() -> String {
    "X-Forwarded-For".to_string()
}

fn default_frontend_url() -> String {
    "http://localhost:5173".to_string()
}

impl ApiConfig {
    pub fn load(path: &str) -> anyhow::Result<ApiConfig> {
        let config = fs::read_to_string(path)?;
        let cfg: ApiConfig = toml::from_str(&config)?;
        cfg.validate_app_env()?;
        Ok(cfg)
    }

    /// Fail closed on an unrecognized `app_env`: it gates every production-only
    /// security check, and a typo would silently disable them all.
    pub fn validate_app_env(&self) -> anyhow::Result<()> {
        // The RAW value is checked: `is_production` classifies the raw string, so
        // accepting a trimmed spelling here would let a whitespace typo classify
        // as non-production in every gate.
        let app_env = self.server.app_env.as_str();
        if !herald_core::config::is_recognized_app_env(app_env) {
            anyhow::bail!(
                "Configuration error: unrecognized [server].app_env '{}' — expected one of production | prod | demo | development | dev | test. An unrecognized spelling disables every production-only security gate, refusing to start instead.",
                self.server.app_env
            );
        }
        Ok(())
    }

    fn is_placeholder_secret(value: &str) -> bool {
        let lower = value.trim().to_ascii_lowercase();
        lower.starts_with("change-me")
            || lower.starts_with("replace-with-")
            || matches!(lower.as_str(), "password" | "admin" | "secret")
    }

    /// Rejects a weak optional secret env var: unset/empty stays allowed only when the
    /// consumer fails closed on empty (`unset_ok`); an armed value must be non-placeholder
    /// and at least `min_len` characters.
    fn reject_weak_optional_env(
        name: &str,
        min_len: usize,
        kind: &str,
        unset_ok: bool,
    ) -> anyhow::Result<()> {
        let Ok(value) = std::env::var(name) else {
            return Ok(());
        };
        let trimmed = value.trim();
        if trimmed.is_empty() {
            if unset_ok {
                return Ok(());
            }
            anyhow::bail!(
                "Configuration error: production {name} must be a non-empty non-placeholder {kind} of at least {min_len} characters"
            );
        }
        if trimmed.len() >= min_len && !Self::is_placeholder_secret(trimmed) {
            return Ok(());
        }
        anyhow::bail!(
            "Configuration error: production {name} must be a non-placeholder {kind} of at least {min_len} characters"
        );
    }

    pub fn validate_security(&self) -> anyhow::Result<()> {
        if herald_core::config::is_production(&self.server.app_env)
            && self.outbound_scim.allow_loopback_in_non_prod
        {
            anyhow::bail!("Outbound SCIM loopback is not permitted in production")
        }
        if !herald_core::config::is_production(&self.server.app_env) {
            return Ok(());
        }

        let ask_key = self.custom_domain.ask_key.trim();
        if ask_key.len() < 32 || Self::is_placeholder_secret(ask_key) {
            anyhow::bail!(
                "Configuration error: production [custom_domain].ask_key must be a non-placeholder secret of at least 32 characters"
            );
        }

        let jwt_secret = self
            .jwt
            .as_ref()
            .map(|jwt| jwt.secret.trim())
            .unwrap_or_default();
        if jwt_secret.len() < 32 || Self::is_placeholder_secret(jwt_secret) {
            anyhow::bail!(
                "Configuration error: production [jwt].secret must be a non-placeholder secret of at least 32 characters"
            );
        }

        // INTERNAL_API_KEY is optional (unset/empty = fail-closed on /api/internal/*).
        // When explicitly armed in production, enforce non-placeholder + >=32 chars.
        Self::reject_weak_optional_env("INTERNAL_API_KEY", 32, "secret", true)?;

        Self::reject_weak_optional_env("ADMIN_PASSWORD", 12, "password", false)?;

        Self::reject_weak_optional_env("TOTP_SECRET_KEY", 32, "secret", false)?;

        // Required so API key hashes never fall back to the source-published default v1 salt.
        let api_key_salt = self.api_key.salt.trim();
        if api_key_salt.len() < 16
            || Self::is_placeholder_secret(api_key_salt)
            || api_key_salt == herald_core::domain::client_api_keys::constants::API_KEY_SALT_V1
        {
            anyhow::bail!(
                "Configuration error: production [api_key].salt must be set to a unique non-placeholder secret of at least 16 characters"
            );
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WHY: the observability baseline is a security/cost contract (traces off by
    /// default, 5s metrics cadence, 200ms slow-statement threshold); a drifting
    /// default silently breaks every downstream "traces off" assumption.
    #[test]
    fn config_observability_defaults_match_baseline() {
        let cfg = ObservabilityConfig::default();
        assert_eq!(cfg.service_name, "herald-api");
        assert_eq!(cfg.otlp_endpoint, "http://localhost:4318");
        assert_eq!(cfg.metrics_export_interval_secs, 5);
        assert!(!cfg.traces_enabled, "baseline must default traces off");
        assert_eq!(cfg.sqlx_slow_statement_ms, 200);
    }

    /// WHY: pre-observability config.toml files must keep parsing and must not flip
    /// traces on; fails if the `#[serde(default)]` on the field or any per-field default is removed.
    #[test]
    fn config_api_config_parses_without_observability_section() {
        let toml = r#"
[database]
url = "postgres://test:test@localhost/test"

[redis]

[server]

[frontend]
"#;
        let cfg: ApiConfig = toml::from_str(toml).expect(
            "ApiConfig MUST parse a pre-observability config (no [observability] section) — \
             #[serde(default)] on the field is load-bearing for backwards compatibility",
        );

        assert_eq!(cfg.observability.service_name, "herald-api");
        assert_eq!(cfg.observability.otlp_endpoint, "http://localhost:4318");
        assert_eq!(cfg.observability.metrics_export_interval_secs, 5);
        assert!(
            !cfg.observability.traces_enabled,
            "missing [observability] section MUST default to traces off (baseline isolation)"
        );
        assert_eq!(cfg.observability.sqlx_slow_statement_ms, 200);
    }

    /// WHY: legacy configs without a `[webhook_delivery]` section must still parse and
    /// resolve to the documented runtime defaults, never different tuning.
    #[test]
    fn config_webhook_delivery_defaults_when_section_missing() {
        let toml = r#"
[database]
url = "postgres://test:test@localhost/test"

[redis]

[server]

[frontend]
"#;
        let cfg: ApiConfig = toml::from_str(toml)
            .expect("ApiConfig MUST parse a pre-webhook config (no [webhook_delivery] section)");
        assert_eq!(
            cfg.webhook_delivery,
            herald_core::domain::webhook_outbound::WebhookDeliveryConfig::default()
        );
    }

    #[test]
    fn config_server_real_ip_defaults_when_section_empty() {
        let toml = r#"
[database]
url = "postgres://test:test@localhost/test"

[redis]

[server]

[frontend]
"#;
        let cfg: ApiConfig = toml::from_str(toml).expect(
            "ApiConfig MUST parse a config with an empty [server] section — \
             both new fields have #[serde(default)]",
        );
        assert!(
            cfg.server.trusted_proxies.is_empty(),
            "missing trusted_proxies MUST default to empty (trust nothing)"
        );
        assert_eq!(
            cfg.server.real_ip_header.as_str(),
            "X-Forwarded-For",
            "missing real_ip_header MUST default to X-Forwarded-For"
        );
    }

    #[test]
    fn production_rejects_repository_placeholder_secrets() {
        let toml = r#"
[database]
url = "postgres://test:test@localhost/test"
[redis]
[server]
app_env = "production"
[frontend]
[jwt]
secret = "change-me-in-production"
[custom_domain]
ask_key = "change-me-in-production"
cname_target = "custom.example.com"
"#;
        let cfg: ApiConfig = toml::from_str(toml).unwrap();
        let error = cfg
            .validate_security()
            .expect_err("known production placeholders must fail startup");
        assert!(error.to_string().contains("ask_key"));
    }

    #[test]
    fn non_production_keeps_local_development_secrets_compatible() {
        let toml = r#"
[database]
url = "postgres://test:test@localhost/test"
[redis]
[server]
app_env = "demo"
[frontend]
[custom_domain]
ask_key = "dev-key"
cname_target = "custom.localhost"
"#;
        let cfg: ApiConfig = toml::from_str(toml).unwrap();
        assert!(cfg.validate_security().is_ok());
    }

    /// A "prod" deployment must hit the same gates as "production": pins alias +
    /// case-insensitive recognition so secret validation is never silently skipped.
    #[test]
    fn config_prod_alias_triggers_production_gates() {
        let toml_template = |app_env: &str| {
            format!(
                r#"
[database]
url = "postgres://test:test@localhost/test"

[redis]

[server]
app_env = "{app_env}"

[frontend]

[custom_domain]
ask_key = "change-me-in-production"
"#
            )
        };

        for app_env in ["production", "prod", "PROD"] {
            let cfg: ApiConfig =
                toml::from_str(&toml_template(app_env)).expect("valid TOML parses");
            assert!(
                cfg.validate_security().is_err(),
                "app_env='{app_env}' must run the production secret gates"
            );
        }

        for app_env in ["development", "test", ""] {
            let cfg: ApiConfig =
                toml::from_str(&toml_template(app_env)).expect("valid TOML parses");
            assert!(
                cfg.validate_security().is_ok(),
                "app_env='{app_env}' must not run the production gates"
            );
        }
    }

    /// WHY: app_env 开关所有 production-only 安全闸门，未识别拼写必须在加载时拒绝启动。
    #[test]
    fn unrecognized_app_env_spellings_fail_closed_at_load() {
        let toml_template = |app_env: &str| {
            format!(
                r#"
[database]
url = "postgres://test:test@localhost/test"
[redis]
[server]
app_env = "{app_env}"
[frontend]
[custom_domain]
ask_key = "dev-key"
cname_target = "custom.localhost"
"#
            )
        };
        for app_env in ["staging", "production ", "", "prod ", "Production1"] {
            let cfg: ApiConfig =
                toml::from_str(&toml_template(app_env)).expect("valid TOML parses");
            assert!(
                cfg.validate_app_env().is_err(),
                "app_env='{app_env}' must be rejected at startup"
            );
        }
        for app_env in [
            "production",
            "prod",
            "PROD",
            "demo",
            "development",
            "dev",
            "test",
        ] {
            let cfg: ApiConfig =
                toml::from_str(&toml_template(app_env)).expect("valid TOML parses");
            assert!(
                cfg.validate_app_env().is_ok(),
                "app_env='{app_env}' is a recognized spelling"
            );
        }
    }

    /// WHY: a regression in `reject_weak_optional_env` silently weakens the
    /// production startup guard for INTERNAL_API_KEY / ADMIN_PASSWORD /
    /// TOTP_SECRET_KEY, so each contract branch is pinned directly.
    #[test]
    fn reject_weak_optional_env_branches() {
        let name = "T6_TEST_WEAK_SECRET_A";

        // SAFETY (edition-2024): test-only var name, unique to this test; nextest
        // runs each test in its own process so no cross-test interference.
        // Unset passes regardless of unset_ok (an absent var is the consumer's
        // fail-closed responsibility).
        unsafe {
            std::env::remove_var(name);
        }
        assert!(ApiConfig::reject_weak_optional_env(name, 8, "secret", true).is_ok());
        assert!(ApiConfig::reject_weak_optional_env(name, 8, "secret", false).is_ok());

        // Explicitly empty: allowed only when the consumer tolerates empty.
        unsafe {
            std::env::set_var(name, "   ");
        }
        assert!(ApiConfig::reject_weak_optional_env(name, 8, "secret", true).is_ok());
        assert!(ApiConfig::reject_weak_optional_env(name, 8, "secret", false).is_err());

        // Armed placeholder values are rejected even at sufficient length
        // ("change-me…" prefixes and the exact words password/admin/secret
        // would otherwise sneak past the length bar).
        unsafe {
            std::env::set_var(name, "change-me-please-long-enough");
        }
        assert!(ApiConfig::reject_weak_optional_env(name, 8, "secret", true).is_err());
        unsafe {
            std::env::set_var(name, "password");
        }
        assert!(ApiConfig::reject_weak_optional_env(name, 8, "password", false).is_err());

        // Armed but shorter than min_len is rejected.
        unsafe {
            std::env::set_var(name, "short");
        }
        assert!(ApiConfig::reject_weak_optional_env(name, 8, "secret", true).is_err());

        unsafe {
            std::env::set_var(name, "a-value-of-sufficient-length");
        }
        assert!(ApiConfig::reject_weak_optional_env(name, 8, "secret", true).is_ok());

        unsafe {
            std::env::remove_var(name);
        }
    }
}
