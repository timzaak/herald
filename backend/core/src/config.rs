use std::fs;

#[derive(serde::Deserialize)]
pub struct AppConfig {
    pub postgresql_uri: String,
    pub redis_uri: String,
    pub turnstile: TurnstileConfig,
    #[serde(default)]
    pub public_base_url: String,
    #[serde(default)]
    pub permission: PermissionConfig,
}

#[derive(serde::Deserialize, Default, Clone)]
pub struct PermissionConfig {
    #[serde(default)]
    pub allowed_ips: Vec<String>,
}

#[derive(serde::Deserialize)]
pub struct TurnstileConfig {
    pub secret: String,
}

/// Production predicate shared by every production-only security gate; "prod" is an alias so that
/// spelling cannot silently skip the gates.
pub fn is_production(app_env: &str) -> bool {
    app_env.eq_ignore_ascii_case("production") || app_env.eq_ignore_ascii_case("prod")
}

/// An unrecognized `app_env` spelling (typo, trailing space, "staging") silently classifies as
/// non-production and disables every production-only security gate — callers must fail startup on
/// false instead of failing every gate open (audit run-2: config.app-env-unrecognized-value-fail-open-gates).
pub fn is_recognized_app_env(app_env: &str) -> bool {
    const RECOGNIZED: [&str; 6] = ["production", "prod", "demo", "development", "dev", "test"];
    RECOGNIZED
        .iter()
        .any(|value| app_env.eq_ignore_ascii_case(value))
}

impl AppConfig {
    pub fn load(path: &str) -> anyhow::Result<AppConfig> {
        let config = fs::read_to_string(path)?;
        let mut cfg: AppConfig = toml::from_str(&config)?;
        if cfg.public_base_url.is_empty() {
            cfg.public_base_url = "http://localhost:8080".to_string();
        }
        Ok(cfg)
    }
}
