// Lint ratchet: both lints fixed to zero in non-test code; CI -D warnings blocks regressions.
#![cfg_attr(
    not(test),
    warn(clippy::indexing_slicing, clippy::arithmetic_side_effects)
)]
// Test-only: scenario tests println! diagnostics; serving code logs via tracing.
#![cfg_attr(test, allow(clippy::print_stdout, clippy::print_stderr))]

use anyhow::Result;
use clap::Parser;
use std::env;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use tracing::info;

pub mod application;
pub mod config;
pub mod observability;

#[cfg(test)]
mod tests;

pub use application::http::server::create_api_routes;

pub use application::http::state::AppState;
pub use herald_api_base::application::http::real_ip::RealIpConfig;
use herald_api_base::application::http::state::build_org_service;
pub use herald_api_billing::WebhookEventProcessorImpl;

use application::http::oauth::device_functions::init_device_functions;
use application::http::rate_limit::init_rate_limit_function;
use application::http::server;
use config::ApiConfig;
use herald_api_base::config::CacheBackendKind;
use herald_core::admin::rbac::init_admin_realm_rbac;
use herald_core::admin::user::init_admin_user;
use herald_core::application::WebhookService;
use herald_core::domain::billing;
use herald_core::domain::legal::LegalService;
use herald_core::domain::payment_attempt;
use herald_core::domain::points;
use herald_core::domain::user::services::SelfDeleteService;
use herald_core::domain::user::services::admin::{
    AdminUserServiceImpl, RoleAssignmentServiceImpl, UserPermissionServiceImpl,
};
use herald_core::domain::webhook_outbound::WebhookOutboundService;
use herald_core::infrastructure::PostgresCustomDomainMappingRepository;
use herald_core::infrastructure::audit::PostgresAuditEventRepository;
use herald_core::infrastructure::authentication::{
    BrowserTokenStore, MemoryBrowserTokenService, MemoryReauthStore, ReauthStore,
    RedisBrowserTokenService, RedisReauthStore, init_authentication_functions,
};
use herald_core::infrastructure::authorization::{
    CachedPermissionChecker, PermissionCache,
    policies::{PermissionBasedBillingPolicy, PermissionBasedPointsPolicy},
};
use herald_core::infrastructure::billing::{
    ConfiguredProviderProductApi, PostgresBillingRepository, PostgresCreditNoteRepository,
    PostgresInvoiceRepository,
};
use herald_core::infrastructure::cache::CacheBackend;
use herald_core::infrastructure::client_api_keys::{ApiKeyCache, ClientApiKeyRepository};
use herald_core::infrastructure::legal::{
    PostgresLegalAgreementRepository, PostgresUserConsentRepository,
};
use herald_core::infrastructure::payment_attempt::PostgresPaymentAttemptRepository;
use herald_core::infrastructure::points::PostgresPointsRepository;
use herald_core::infrastructure::points::init_idempotency_function;
use herald_core::infrastructure::purchase::{PostgresFulfillmentService, PurchaseService};
use herald_core::infrastructure::realm_config::PostgresRealmConfigRepository;
use herald_core::infrastructure::redis::{ManagerConfig, RedisConnectionManager};
use herald_core::infrastructure::user::repositories::PostgresUserRepository;
use herald_core::infrastructure::user::{
    PostgresAdminUserRepository, PostgresRolePolicyRepository, PostgresUserRoleRepository,
};
use herald_core::infrastructure::user_totp::PostgresUserTotpRepository;
use herald_core::infrastructure::webhook::WebhookEventRepository;
use herald_core::infrastructure::webhook_outbound::{
    PostgresOutboundEventRepository, PostgresWebhookSubscriptionRepository,
};

/// Herald API Server
#[derive(Parser, Debug)]
#[command(version, about, long_about = None)]
struct Args {
    /// Export OpenAPI JSON to the specified file and exit
    #[arg(long)]
    export_openapi: Option<PathBuf>,
}

/// Loads `HERALD_CONFIG` (default `config/config.toml`) and starts the server; used by the app crate.
pub async fn run() -> Result<()> {
    let args = Args::parse();

    if let Some(output_path) = args.export_openapi {
        return export_openapi(&output_path);
    }

    let config_path = env::var("HERALD_CONFIG").unwrap_or("config/config.toml".to_owned());
    let config = config::ApiConfig::load(&config_path)?;

    run_with_config(config).await
}

pub async fn run_with_config(config: ApiConfig) -> Result<()> {
    // Tracing is initialized by main.rs; do not register another subscriber here.
    tracing::info!("Starting Herald API Server");
    tracing::info!("Bind address: {}", config.server.bind_address);
    tracing::info!("Frontend URL: {}", config.frontend.url);
    if let Some(ref dir) = config.frontend.static_dir {
        tracing::info!("Static files directory: {}", dir);
    }

    let state = build_app_state(&config).await?;

    start_server(state, config).await
}

pub async fn build_app_state(config: &ApiConfig) -> Result<Arc<AppState>> {
    build_app_state_with_migrations(config, sqlx::migrate!("../app/migrations")).await
}

pub async fn build_app_state_with_migrations(
    config: &ApiConfig,
    migrations: sqlx::migrate::Migrator,
) -> Result<Arc<AppState>> {
    config.validate_security()?;
    herald_core::domain::client_api_keys::set_api_key_salt(config.api_key.salt.clone());
    // Fail-fast: an empty ask_key either authorizes nothing (all 401) or, without the
    // runtime check, would accept any caller. Tests build AppState directly and bypass this.
    if config.custom_domain.ask_key.trim().is_empty() {
        return Err(anyhow::anyhow!(
            "Configuration error: [custom_domain].ask_key must be set to a non-empty shared \
             secret. It gates the Caddy On-Demand TLS ask endpoint \
             (GET /api/internal/custom-domain/authorize via the X-Herald-Ask-Key header)."
        ));
    }

    // Empty cname_target leaves realm admins without CNAME guidance; mirrors the ask_key fail-fast.
    if config.custom_domain.cname_target.trim().is_empty() {
        return Err(anyhow::anyhow!(
            "Configuration error: [custom_domain].cname_target must be set to the Herald \
             hostname that Realm Admins should point their custom domain's CNAME record at. \
             See PRD §5.1."
        ));
    }

    let mut connect_options = sea_orm::ConnectOptions::new(&config.database.url);
    connect_options
        .max_connections(config.database.max_connections)
        .acquire_timeout(std::time::Duration::from_secs(
            config.database.acquire_timeout_secs,
        ))
        .idle_timeout(std::time::Duration::from_secs(
            config.database.idle_timeout_secs,
        ))
        .max_lifetime(std::time::Duration::from_secs(
            config.database.max_lifetime_secs,
        ))
        .connect_timeout(std::time::Duration::from_secs(
            config.database.connect_timeout_secs,
        ))
        // Slow-statement logging emits raw SQL via tracing; sensitive-value
        // governance is handled at the tracing layer.
        .sqlx_logging(true)
        .sqlx_slow_statements_logging_settings(
            log::LevelFilter::Warn,
            std::time::Duration::from_millis(config.observability.sqlx_slow_statement_ms),
        );
    let db: sea_orm::DatabaseConnection = sea_orm::Database::connect(connect_options).await?;
    tracing::info!(
        "Connected to database (max_connections: {}, acquire_timeout: {}s)",
        config.database.max_connections,
        config.database.acquire_timeout_secs
    );

    let pg_pool = db.get_postgres_connection_pool();
    migrations.run(pg_pool).await?;
    info!("Database migrations completed");

    if herald_core::config::is_production(&config.server.app_env) {
        for url in sqlx::query_scalar::<_, String>(
            "SELECT base_url FROM eic_scim_outbound_configs WHERE enabled",
        )
        .fetch_all(pg_pool)
        .await?
        {
            if herald_core::infrastructure::scim_outbound_client::endpoint(&url, false).is_none() {
                anyhow::bail!("Invalid production SCIM endpoint")
            }
        }
        let mut override_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM realm_config
             WHERE enabled = true
               AND config_key = 'base_url'
               AND BTRIM(config_value) <> ''
               AND config_type IN ('stripe', 'creem', 'apple', 'google', 'wechat', 'sms', 'email')",
        )
        .fetch_one(pg_pool)
        .await?;

        let sms_routing_values: Vec<String> = sqlx::query_scalar(
            "SELECT config_value FROM realm_config
             WHERE enabled = true
               AND config_type = 'sms'
               AND config_key = 'routing_v2'",
        )
        .fetch_all(pg_pool)
        .await?;
        for raw in sms_routing_values {
            let has_base_url = serde_json::from_str::<serde_json::Value>(&raw)
                .ok()
                .and_then(|v| v.get("channels")?.as_array().cloned())
                .is_some_and(|channels| {
                    channels.iter().any(|ch| {
                        ch.get("baseUrl")
                            .and_then(|u| u.as_str())
                            .is_some_and(|s| !s.trim().is_empty())
                    })
                });
            if has_base_url {
                override_count = override_count.saturating_add(1);
            }
        }

        if override_count > 0 {
            anyhow::bail!(
                "Configuration error: production contains {override_count} enabled provider base_url override(s); remove or disable them before startup"
            );
        }
    }

    let sqlx_pool = pg_pool.clone();

    let redis_config = ManagerConfig {
        url: config.redis.url.clone(),
        default_db: 0,
        test_mode: config.server.app_env == "test",
        test_db: 1,
    };

    // Cache backend selection: Redis (default) or the in-process moka store
    // (no Redis service required).
    let (cache, redis_manager) = match config.cache.backend {
        CacheBackendKind::Redis => {
            let redis_manager = RedisConnectionManager::new(redis_config)
                .await
                .map_err(|e| anyhow::anyhow!("Failed to create Redis manager: {}", e))?;
            redis_manager
                .health_check()
                .await
                .map_err(|e| anyhow::anyhow!("Redis health check failed: {}", e))?;
            let redis_db = config
                .redis
                .url
                .split('/')
                .next_back()
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(0);
            info!(
                "Connected to Redis with RedisConnectionManager (DB: {})",
                redis_db
            );
            (
                CacheBackend::redis(redis_manager.clone()),
                Some(redis_manager),
            )
        }
        CacheBackendKind::Memory => {
            info!("Cache backend is memory: running without a Redis service");
            (CacheBackend::memory(), None)
        }
    };

    let redis_cache = PermissionCache::new(cache.clone());
    let permission_checker = Arc::new(CachedPermissionChecker::new(
        Arc::new(db.clone()),
        Arc::new(tokio::sync::RwLock::new(redis_cache)),
    ));
    info!("PermissionChecker initialized");

    let user_repository = Arc::new(PostgresUserRepository::new(db.clone().into()));
    let billing_repository = Arc::new(PostgresBillingRepository::new(db.clone()));
    let invoice_repository = Arc::new(PostgresInvoiceRepository::new(db.clone()));
    let credit_note_repository = Arc::new(PostgresCreditNoteRepository::new(db.clone()));
    let audit_event_repository = Arc::new(PostgresAuditEventRepository::new(db.clone()));
    let realm_config_repository =
        Arc::new(PostgresRealmConfigRepository::new(Arc::new(db.clone())));

    // Shared by lifecycle handlers and the middleware/CORS/ask/resolve consumers.
    let custom_domain_mapping_repo = Arc::new(PostgresCustomDomainMappingRepository::new(
        Arc::new(db.clone()),
    ));

    let external_mcp_resource_repo = Arc::new(
        herald_core::infrastructure::mcp_resources::PostgresExternalMcpResourceRepository::new(
            Arc::new(db.clone()),
        ),
    );

    let legal_repository = Arc::new(PostgresLegalAgreementRepository::new(db.clone()));
    let user_consent_repository = Arc::new(PostgresUserConsentRepository::new(db.clone()));
    let legal_service = Arc::new(LegalService::new(
        legal_repository.clone(),
        user_consent_repository.clone(),
        audit_event_repository.clone(),
    ));
    info!("Legal service initialized");

    let org_service = build_org_service(
        db.clone(),
        pg_pool.clone(),
        cache.clone(),
        audit_event_repository.clone(),
        user_repository.clone(),
    )?;
    info!("Organization service initialized");

    let browser_token_service = Arc::new(match &redis_manager {
        Some(manager) => BrowserTokenStore::Redis(RedisBrowserTokenService::new(manager.clone())),
        None => BrowserTokenStore::Memory(MemoryBrowserTokenService::new()),
    });
    let reauth_store = Arc::new(match &redis_manager {
        Some(manager) => ReauthStore::Redis(RedisReauthStore::new(manager.clone())),
        None => ReauthStore::Memory(MemoryReauthStore::new()),
    });
    let user_totp_repository = Arc::new(PostgresUserTotpRepository::new(db.clone().into()));
    let self_delete_service = Arc::new(SelfDeleteService::new(
        user_repository.clone(),
        user_totp_repository,
        billing_repository.clone(),
        browser_token_service.clone(),
        audit_event_repository.clone(),
    ));
    info!("Self-delete service initialized");

    let billing_policy = PermissionBasedBillingPolicy::new(permission_checker.clone());
    let entitlement_mapping_service = Arc::new(billing::EntitlementMappingService::new(
        billing_repository.clone(),
        Arc::new(billing_policy.clone()),
    ));
    info!("Entitlement mapping service initialized with PermissionBasedBillingPolicy");

    let provider_product_api = Arc::new(ConfiguredProviderProductApi::new(pg_pool.clone()));
    let provider_product_sync_service = Arc::new(billing::ProviderProductSyncService::new(
        billing_repository.clone(),
        Arc::new(billing_policy),
        provider_product_api,
    ));
    info!("Provider product sync service initialized");

    let points_repository = Arc::new(PostgresPointsRepository::new(
        Arc::new(db.clone()),
        sqlx_pool.clone(),
    ));
    let points_policy = PermissionBasedPointsPolicy::new(permission_checker.clone());
    let points_service = Arc::new(points::PointsService::new(
        points_repository.clone(),
        Arc::new(points_policy.clone()),
    ));
    info!("Points service initialized with PermissionBasedPointsPolicy");

    // Built ahead of the subscription service so the ImmediateCancel revoke can be wired in at construction time.
    let user_role_repository = Arc::new(PostgresUserRoleRepository::new(pg_pool.clone()));

    // Built before the deep billing services that receive it as a publisher (they cannot reach handler-layer AppState).
    let webhook_outbound_service = Arc::new(WebhookOutboundService::new(
        Arc::new(PostgresWebhookSubscriptionRepository::new(Arc::new(
            pg_pool.clone(),
        ))),
        Arc::new(PostgresOutboundEventRepository::new(Arc::new(
            pg_pool.clone(),
        ))),
    ));
    let webhook_publisher: Arc<dyn herald_core::domain::webhook_outbound::OutboundEventPublisher> =
        webhook_outbound_service.clone();
    info!("Webhook outbound service initialized");

    // Single gate behind the admin/ext/self attribute surfaces and the OIDC claim read.
    let user_attribute_service = Arc::new(
        herald_core::domain::user_attributes::UserAttributeService::new(
            Arc::new(
                herald_core::infrastructure::user_attributes::PostgresUserAttributeRepository::new(
                    Arc::new(pg_pool.clone()),
                ),
            ),
            user_repository.clone(),
            audit_event_repository.clone(),
        ),
    );

    let subscription_service = Arc::new(points::SubscriptionService::new(
        points_service.clone(),
        points_repository.clone(),
        user_role_repository.clone(),
        permission_checker.clone(),
        None,
        webhook_publisher.clone(),
    ));
    info!("Subscription service initialized");

    let registration_service = Arc::new(points::services::RegistrationService::new(
        points_repository.clone(),
    ));
    info!("Registration service initialized");

    let admin_user_repository = Arc::new(PostgresAdminUserRepository::new(pg_pool.clone()));
    let role_policy_repository = Arc::new(PostgresRolePolicyRepository::new(pg_pool.clone()));
    info!("Admin user repositories initialized");

    let admin_user_service = Arc::new(AdminUserServiceImpl::new(
        admin_user_repository.clone(),
        user_role_repository.clone(),
        role_policy_repository.clone(),
        permission_checker.clone(),
        audit_event_repository.clone(),
        browser_token_service.clone(),
    ));
    let role_assignment_service = Arc::new(RoleAssignmentServiceImpl::new(
        user_role_repository.clone(),
        role_policy_repository.clone(),
        permission_checker.clone(),
    ));
    let user_permission_service = Arc::new(UserPermissionServiceImpl::new(
        user_role_repository.clone(),
        role_policy_repository.clone(),
        permission_checker.clone(),
    ));
    info!("Admin user services initialized");

    let payment_attempt_repository = Arc::new(PostgresPaymentAttemptRepository::new(
        Arc::new(db.clone()),
        pg_pool.clone(),
    ));
    let payment_attempt_service = Arc::new(payment_attempt::PaymentAttemptService::new(
        payment_attempt_repository.clone(),
    ));
    info!("Payment attempt service initialized");

    let fulfillment_service = Arc::new(PostgresFulfillmentService::new(
        points_repository.clone(),
        billing_repository.clone(),
        payment_attempt_repository.clone(),
        user_role_repository.clone(),
        permission_checker.clone(),
        webhook_publisher.clone(),
    ));
    info!("Fulfillment service initialized");

    let purchase_service = Arc::new(PurchaseService::new(
        pg_pool.clone(),
        config.frontend.url.clone(),
        billing_repository.clone(),
        payment_attempt_service.clone(),
        payment_attempt_repository.clone(),
        user_role_repository.clone(),
        fulfillment_service.clone(),
    ));
    info!("Purchase service initialized");

    let jwt_secret = config
        .jwt
        .as_ref()
        .map(|j| j.secret.clone())
        .unwrap_or_default();
    // Fail fast: OIDC signing keys are sealed with a KEK derived from this secret;
    // an empty secret would 500 discovery/JWKS and fail every openid exchange.
    if jwt_secret.is_empty() {
        anyhow::bail!(
            "Configuration error: [jwt].secret must be set. It backs the OAuth JWT flows and \
             the OIDC signing-key encryption key."
        );
    }

    // Process-global KEK (same [jwt] secret) for at-rest sealing of secret realm_config
    // values; initialized before any config reader so raw-SQL readers can unseal globally.
    herald_core::infrastructure::secret_sealing::init_secret_sealing(&jwt_secret)
        .map_err(|e| anyhow::anyhow!("Failed to initialize secret sealing: {e}"))?;

    let oidc_signing_key_store = std::sync::Arc::new(
        herald_core::infrastructure::oidc_signing_key::OidcSigningKeyStore::new(
            pg_pool.clone(),
            &jwt_secret,
        )
        .map_err(|e| anyhow::anyhow!("Failed to build OIDC signing key store: {e}"))?,
    );

    let application_service = herald_core::application::ApplicationServiceBuilder::new()
        .with_database(Arc::new(db.clone()))
        .with_permission_checker(permission_checker.clone())
        .build()
        .map_err(|e| anyhow::anyhow!("Failed to build application service: {}", e))?;

    application_service
        .initialize_application()
        .await
        .map_err(|e| anyhow::anyhow!("Failed to initialize application: {}", e))?;

    let rbac_init_service = application_service.realm_service().get_rbac_init_service();

    init_admin_realm_rbac(pg_pool, rbac_init_service)
        .await
        .map_err(|e| anyhow::anyhow!("Failed to initialize admin realm RBAC: {}", e))?;

    init_admin_user(pg_pool, &config.server.app_env).await?;

    // Bind OTP/verification code digests to the deployment secret so read-only
    // Redis/DB leaks cannot offline-enumerate 6-digit codes.
    if let Some(secret) = config
        .jwt
        .as_ref()
        .map(|j| j.secret.as_str())
        .filter(|s| !s.trim().is_empty())
    {
        herald_core::domain::common::code_digest::init_code_digest_pepper(secret);
    }

    ensure_platform_signup_default(pg_pool)
        .await
        .map_err(|e| anyhow::anyhow!("Failed to seed platform signup toggle: {e}"))?;

    ensure_welcome_email_defaults(pg_pool)
        .await
        .map_err(|e| anyhow::anyhow!("Failed to seed welcome email defaults: {e}"))?;

    let startup_time = std::time::Instant::now();
    let api_key_cache = ApiKeyCache::new(cache.clone());
    let api_key_repo = Arc::new(ClientApiKeyRepository::new(db.clone().into()));
    let idempotency_service = Arc::new(points::IdempotencyService::new(Arc::new(
        herald_core::infrastructure::points::CachedIdempotencyStore::new(cache.clone()),
    )));
    let webhook_event_repository = Arc::new(WebhookEventRepository::new(pg_pool.clone()));
    let webhook_service = Arc::new(WebhookService::new(webhook_event_repository));

    let http_client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| anyhow::anyhow!("Failed to build HTTP client: {}", e))?;

    let enterprise_identity_repo = Arc::new(
        herald_core::infrastructure::enterprise_identity::PostgresEnterpriseIdentityRepository::new(
            pg_pool.clone(),
            jwt_secret.clone(),
        ),
    );

    let state = Arc::new(AppState {
        service: application_service,
        pool: pg_pool.clone(),
        db: Arc::new(db),
        http_client,
        cache: cache.clone(),
        browser_token_service,
        reauth_store,
        billing_repository,
        invoice_repository,
        credit_note_repository,
        audit_event_repository,
        entitlement_mapping_service,
        provider_product_sync_service,
        public_base_url: config.frontend.url.clone(),
        permission_checker,
        app_env: config.server.app_env.clone(),
        user_repository,
        api_key_cache,
        api_key_repo,
        idempotency_service,
        webhook_service,
        startup_time,
        points_repository,
        points_service,
        subscription_service,
        registration_service,
        admin_user_service,
        role_assignment_service,
        user_permission_service,
        payment_attempt_service,
        payment_attempt_repository,
        fulfillment_service,
        purchase_service,
        jwt_secret,
        user_role_repository,
        role_policy_repository,
        realm_config_repository,
        legal_repository,
        user_consent_repository,
        legal_service,
        self_delete_service,
        custom_domain_mapping_repo,
        custom_domain_cname_target: config.custom_domain.cname_target.clone(),
        custom_domain_ask_key: config.custom_domain.ask_key.clone(),
        google_jwks_url: config.google_oauth.jwks_url.clone(),
        apple_jwks_url: config.apple_oauth.jwks_url.clone(),
        ldap_authenticator: std::sync::Arc::new(
            herald_core::infrastructure::ldap::Ldap3Authenticator::default(),
        ),
        oidc_signing_key_store,
        external_mcp_resource_repo,
        cimd_metadata_fetcher: std::sync::Arc::new(
            herald_core::infrastructure::client::cimd_fetcher::ReqwestCimdMetadataFetcher::new(),
        ),
        org_service,
        webhook_outbound: webhook_outbound_service,
        user_attribute_service,
        enterprise_identity_enabled: config.enterprise_identity.enabled,
        outbound_scim_config: config.outbound_scim.clone(),
        enterprise_identity_repo,
    });

    // Initialize the Redis Function libraries (no-ops on the memory backend,
    // which runs the in-process equivalents instead)
    init_rate_limit_function(&state)
        .await
        .map_err(|e| anyhow::anyhow!("Failed to initialize Redis Functions: {:?}", e))?;
    info!("Rate-limit function init done (skipped in memory mode)");

    init_device_functions(&state).await.map_err(|e| {
        anyhow::anyhow!("Failed to initialize device-flow Redis Functions: {:?}", e)
    })?;
    info!("Device-flow function init done (skipped in memory mode)");

    if let Some(manager) = &redis_manager {
        init_idempotency_function(manager).await.map_err(|e| {
            anyhow::anyhow!("Failed to initialize idempotency Redis Function: {:?}", e)
        })?;
        info!("Idempotency Redis Function initialized");

        init_authentication_functions(manager).await.map_err(|e| {
            anyhow::anyhow!("Failed to initialize authentication Redis Functions: {e}")
        })?;
        info!("Authentication Redis Functions initialized");
    }

    // Idempotent bootstrap; concurrent instances are arbitrated by the partial unique index.
    state
        .oidc_signing_key_store
        .ensure_active_key()
        .await
        .map_err(|e| anyhow::anyhow!("Failed to bootstrap OIDC signing key: {e}"))?;
    info!("OIDC signing key ensured");

    Ok(state)
}

pub async fn start_server(state: Arc<AppState>, config: ApiConfig) -> Result<()> {
    let _frontend_url_valid = config
        .frontend
        .url
        .parse::<axum::http::HeaderValue>()
        .map_err(|e| {
            tracing::error!("Invalid frontend URL '{}': {}", config.frontend.url, e);
            anyhow::anyhow!("Invalid frontend URL: must be a valid HTTP header value")
        })?;
    tracing::info!("Frontend URL validated: {}", config.frontend.url);

    // Fail loud on invalid CIDR/header: a typo must abort startup rather than
    // silently narrow the trust set (degrading audit/rate-limit IP correctness).
    let real_ip_config = RealIpConfig::new(
        &config.server.trusted_proxies,
        &config.server.real_ip_header,
    )
    .map_err(|e| {
        tracing::error!("Invalid [server].trusted_proxies / real_ip_header: {e}");
        anyhow::anyhow!("Invalid real IP config: {e}")
    })?;

    let app = server::create_router(
        state,
        config.frontend.url,
        config.frontend.static_dir,
        real_ip_config,
    );

    let listener = tokio::net::TcpListener::bind(&config.server.bind_address).await?;
    tracing::info!("Server listening on {}", config.server.bind_address);

    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await?;

    tracing::info!("Server shutdown complete");

    Ok(())
}

pub fn export_openapi_to_file(output_path: &PathBuf) -> Result<()> {
    export_openapi(output_path)
}

// CLI export: printing the result path to stdout is the intended UX, not server logging.
#[allow(clippy::print_stdout)]
fn export_openapi(output_path: &PathBuf) -> Result<()> {
    let openapi_schema = server::build_openapi_spec();
    let json = serde_json::to_string_pretty(&openapi_schema)?;

    if let Some(parent) = output_path.parent() {
        fs::create_dir_all(parent)?;
    }

    fs::write(output_path, json)?;
    println!("OpenAPI JSON exported to: {}", output_path.display());

    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c()
            .await
            .expect("failed to install Ctrl+C handler");
    };

    #[cfg(unix)]
    let terminate = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("failed to install signal handler")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {
            tracing::info!("Received Ctrl+C, initiating graceful shutdown");
        }
        _ = terminate => {
            tracing::info!("Received SIGTERM, initiating graceful shutdown");
        }
    }
}

/// Seeds the platform signup toggle disabled (fail-closed); idempotent (DO NOTHING). Note
/// `enabled` (row active) and `config_value` (switch off) are independent axes.
async fn ensure_platform_signup_default(pool: &sqlx::PgPool) -> anyhow::Result<()> {
    sqlx::query(
        "INSERT INTO realm_config (realm_id, config_type, config_key, config_value, is_secret, enabled, metadata)
         VALUES ('admin', 'platform_signup', 'enabled', 'false', false, true, '{}'::jsonb)
         ON CONFLICT (realm_id, config_type, config_key) DO NOTHING",
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Seeds the welcome-email switch ON (outbound channel must work out of the box); idempotent.
/// `reply_to` is deliberately not seeded — it is operator-specific, set via the configs API.
async fn ensure_welcome_email_defaults(pool: &sqlx::PgPool) -> anyhow::Result<()> {
    sqlx::query(
        "INSERT INTO realm_config (realm_id, config_type, config_key, config_value, is_secret, enabled, metadata)
         VALUES ('admin', 'welcome_email', 'enabled', 'true', false, true, '{}'::jsonb)
         ON CONFLICT (realm_id, config_type, config_key) DO NOTHING",
    )
    .execute(pool)
    .await?;
    Ok(())
}
