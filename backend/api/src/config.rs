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
    /// Custom-domain global configuration.
    ///
    /// `cname_target` is the Herald-owned hostname tenants must CNAME their
    /// custom login domain to; surfaced to realm admins in the GET response.
    /// `ask_key` is the shared secret for the Caddy On-Demand TLS ask
    /// authorization endpoint (validated at server build).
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
    /// Trusted reverse-proxy CIDRs. When the connection's socket peer falls in
    /// one of these, forwarded IP headers are trusted; otherwise they are
    /// ignored and the socket peer IP is used. Empty (default) = trust nothing
    /// (most secure; correct for direct exposure).
    #[serde(default)]
    pub trusted_proxies: Vec<String>,
    /// Header a trusted proxy writes the real client IP into.
    /// `"X-Forwarded-For"` (default) → rightmost-untrusted chain algorithm;
    /// `"CF-Connecting-IP"` / `"X-Real-IP"` → read a single value.
    #[serde(default = "default_real_ip_header")]
    pub real_ip_header: String,
}

#[derive(serde::Deserialize, Clone)]
pub struct FrontendConfig {
    #[serde(default = "default_frontend_url")]
    pub url: String,
    /// 静态文件目录路径，用于 SPA 托管。None 则不托管静态文件
    #[serde(default)]
    pub static_dir: Option<String>,
}

#[derive(serde::Deserialize, Clone)]
pub struct JwtConfig {
    pub secret: String,
}

/// API key hashing settings parsed from the `[api_key]` config section.
#[derive(serde::Deserialize, Clone, Default)]
pub struct ApiKeyConfig {
    /// Deployment-unique pepper mixed into API key SHA-256 digests.
    /// Required in production (non-placeholder, >= 16 chars).
    #[serde(default)]
    pub salt: String,
}

#[derive(serde::Deserialize, Clone)]
pub struct EmailConfig {
    _api_key: String,
}

/// Global custom-domain settings parsed from the `[custom_domain]` config
/// section.
#[derive(serde::Deserialize, Clone, Default)]
pub struct CustomDomainSettingsConfig {
    /// Herald-owned hostname tenants CNAME their custom login domain to
    /// (e.g. `custom.herald.com`). Surfaced to realm admins as `cnameTarget`
    /// in the GET response. Empty default keeps the field optional.
    #[serde(default)]
    pub cname_target: String,
    /// Shared secret for the Caddy On-Demand TLS ask authorization endpoint.
    /// Validated at server build; declared here so a single coordinated config
    /// section holds both keys.
    #[serde(default)]
    pub ask_key: String,
}

/// Google OAuth global settings parsed from the `[google_oauth]` config
/// section. Read from AppState (not the DB / per-realm config) so scenario
/// tests can override it on the test AppState to point at a wiremock JWKS.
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

/// Apple OAuth global settings parsed from the `[apple_oauth]` config section.
/// Same injection pattern as `GoogleOAuthConfig`: read from AppState (not the
/// DB / per-realm config) so scenario tests override it on the test AppState
/// to point at a wiremock JWKS.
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

    /// Fail closed on an unrecognized `app_env` spelling: the value is a
    /// tri-state switch for every production-only security gate, and a typo
    /// ("staging", "production " with whitespace) would silently run the
    /// deployment with all gates disabled.
    pub fn validate_app_env(&self) -> anyhow::Result<()> {
        // NOTE: the RAW value is checked — `is_production` classifies the raw
        // string, so accepting a trimmed spelling here (e.g. "production ")
        // would let a whitespace-typo silently classify as non-production in
        // every gate while passing startup validation.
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

    /// Reject a weak optional secret env var: unset or empty stays allowed
    /// (the feature keeps its own fail-closed/bootstrap default), but an
    /// explicitly armed value must be at least `min_len` characters and not a
    /// placeholder. `unset_ok` phrases the "unset (fail-closed)" alternative
    /// into the error message for vars whose unset state is a documented mode.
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
        // An explicitly-set-but-empty value is only acceptable for secrets
        // whose consumers fail closed on empty (unset_ok). For credentials
        // that would otherwise be seeded as a usable empty secret (e.g.
        // ADMIN_PASSWORD) it must be rejected.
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

        // [api_key].salt is required in production so API key hashes never
        // fall back to the source-published default v1 salt.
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

    /// User Story: Technical invariant — `ObservabilityConfig` defaults equal
    /// the design baseline.
    /// Covers: "默认值 = baseline".
    ///
    /// WHY: the baseline is a security/cost contract — `traces_enabled=false`
    /// (no trace export by default), conservative OTLP endpoint, 5s metrics
    /// cadence, 200ms sqlx slow-statement threshold. If a default drifts, the
    /// baseline stops being the baseline and every downstream "traces off"
    /// assumption silently breaks. Lock all five fields to the documented
    /// values so a future change to the `Default` impl or a `#[serde(default)]`
    /// fn is caught here, not in production traffic.
    #[test]
    fn config_observability_defaults_match_baseline() {
        let cfg = ObservabilityConfig::default();
        assert_eq!(cfg.service_name, "herald-api");
        assert_eq!(cfg.otlp_endpoint, "http://localhost:4318");
        assert_eq!(cfg.metrics_export_interval_secs, 5);
        assert!(!cfg.traces_enabled, "baseline must default traces off");
        assert_eq!(cfg.sqlx_slow_statement_ms, 200);
    }

    /// User Story: Technical invariant — legacy configs without an
    /// `[observability]` section still parse and yield the baseline
    /// (`#[serde(default)]` resilience).
    /// Covers: "缺 `[observability]` 段的旧 toml 仍解析".
    ///
    /// WHY: existing deployments ship `config.toml` files written before
    /// observability existed. A rollout of this code MUST NOT break them, and
    /// MUST NOT silently turn traces on either — the missing section must
    /// resolve to the exact baseline defaults, preserving default-off. This
    /// test fails if anyone removes `#[serde(default)]` from the `observability`
    /// field of `ApiConfig` or from the per-field defaults of
    /// `ObservabilityConfig`, either of which would make a pre-observability
    /// config fail to load or flip traces on.
    #[test]
    fn config_api_config_parses_without_observability_section() {
        // Minimal legal TOML for ApiConfig with NO `[observability]` section.
        // `database.url` is the only field without a serde default, so it must
        // be present; `[redis]`/`[server]`/`[frontend]` are required struct
        // fields but every one of their inner fields has a default, so the
        // empty section headers let them deserialize to their defaults.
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

        // The missing section must resolve to the exact baseline, NOT to
        // something that turns traces on or points at a different collector.
        assert_eq!(cfg.observability.service_name, "herald-api");
        assert_eq!(cfg.observability.otlp_endpoint, "http://localhost:4318");
        assert_eq!(cfg.observability.metrics_export_interval_secs, 5);
        assert!(
            !cfg.observability.traces_enabled,
            "missing [observability] section MUST default to traces off (baseline isolation)"
        );
        assert_eq!(cfg.observability.sqlx_slow_statement_ms, 200);
    }

    /// User Story: Technical invariant — `[server]` without the new
    /// `trusted_proxies` / `real_ip_header` fields still parses, resolving to
    /// the secure defaults (trust nothing, X-Forwarded-For).
    ///
    /// WHY: existing deployments ship config.toml files written before
    /// trusted-proxy support existed. A rollout MUST NOT break them, and MUST
    /// NOT silently widen trust — the missing fields must resolve to the exact
    /// secure defaults (empty trusted_proxies → socket IP only). This fails if
    /// anyone removes the `#[serde(default)]` on either field.
    /// User Story: Technical invariant — legacy configs without a
    /// `[webhook_delivery]` section still parse and resolve to the
    /// documented runtime defaults.
    ///
    /// WHY: existing deployments ship config.toml files written before
    /// outbound webhooks existed; a rollout MUST NOT break them, and MUST
    /// NOT silently adopt different tuning (e.g. an 8h backoff becoming
    /// infinite) either. Fails if anyone removes the `#[serde(default)]`
    /// from the field or the per-field default fns.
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
        // Equal to the canonical domain default; the exact numbers are
        // pinned once in delivery_runtime_defaults_are_pinned (delivery
        // job tests). This test's invariant is: a legacy config without
        // the section still parses and resolves to that same default.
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

    /// User Story: Technical invariant — the production-only security gates
    /// key on the shared `is_production` predicate, which recognizes the
    /// "prod" alias exactly like the Turnstile test-secret gate.
    ///
    /// WHY: every gate used to compare the exact string `app_env ==
    /// "production"`, so a deployment spelled "prod" silently skipped secret
    /// validation, the first-boot admin password requirement, base_url
    /// rejection and rate limiting — while
    /// the Turnstile gate alone treated it as production. Pin both spellings
    /// (and case-insensitivity) so the gates can never diverge again.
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

        // The alias spelling must trip the same placeholder-secret rejection
        // as the canonical "production" (old code: Ok for "prod").
        for app_env in ["production", "prod", "PROD"] {
            let cfg: ApiConfig =
                toml::from_str(&toml_template(app_env)).expect("valid TOML parses");
            assert!(
                cfg.validate_security().is_err(),
                "app_env='{app_env}' must run the production secret gates"
            );
        }

        // Non-production values still skip the gates (dev stays dev).
        for app_env in ["development", "test", ""] {
            let cfg: ApiConfig =
                toml::from_str(&toml_template(app_env)).expect("valid TOML parses");
            assert!(
                cfg.validate_security().is_ok(),
                "app_env='{app_env}' must not run the production gates"
            );
        }
    }

    /// 回归（审计 run-2：config.app-env-unrecognized-value-fail-open-gates）：
    /// app_env 是所有 production-only 安全闸门的三态开关，未识别拼写
    /// （"staging"、带空白、空串）必须在加载时拒绝启动，而不是静默按
    /// 非生产环境放开全部闸门。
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
}
