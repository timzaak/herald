// Each test gets its own PostgreSQL schema (clone of a migrated template), so
// the whole suite runs fully parallel without unique-constraint collisions.

use crate::application::http::oauth::device_functions::init_device_functions;
use crate::application::http::rate_limit::init_rate_limit_function;
use crate::application::http::state::AppState;
use crate::tests::shared::SharedContainers;
use herald_api_base::application::http::state::build_org_service;
use herald_core::admin::user::init_admin_user;
use herald_core::application::{ApplicationServiceBuilder, WebhookService};
use herald_core::infrastructure::PostgresCustomDomainMappingRepository;
use herald_core::infrastructure::authentication::init_authentication_functions;
use herald_core::infrastructure::authorization::{CachedPermissionChecker, PermissionCache};
use herald_core::infrastructure::cache::CacheBackend;
use herald_core::infrastructure::points::CachedIdempotencyStore;
use herald_core::infrastructure::points::init_idempotency_function;
use herald_core::infrastructure::realm_config::PostgresRealmConfigRepository;
use herald_core::infrastructure::redis::{ManagerConfig, RedisConnectionManager};
use herald_core::infrastructure::user::repositories::PostgresUserRepository;
use herald_core::infrastructure::webhook::WebhookEventRepository;
use herald_test_db::{clone_schema_from_template, create_schema_scoped_connections};
use sqlx::{PgPool, Row};
use std::sync::Arc;
use test_context::AsyncTestContext;

const SCHEMA_POOL_MAX_CONNECTIONS: u32 = 3;
const TEST_JWT_SECRET: &str = "test-jwt-secret-key-for-integration-tests-32b";

static RATE_LIMIT_INIT: tokio::sync::OnceCell<()> = tokio::sync::OnceCell::const_new();
static DEVICE_FUNCTIONS_INIT: tokio::sync::OnceCell<()> = tokio::sync::OnceCell::const_new();
static IDEMPOTENCY_INIT: tokio::sync::OnceCell<()> = tokio::sync::OnceCell::const_new();
static AUTHENTICATION_INIT: tokio::sync::OnceCell<()> = tokio::sync::OnceCell::const_new();

/// Per-test schema-isolated context; Redis isolation uses DB 1.
pub struct SchemaTestContext {
    pub app_state: Arc<AppState>,
    /// Alias of `app_state` kept for old `TestContext`-style call sites.
    pub _app_state: Arc<AppState>,
    pub schema_name: String,
    pub _realm_id: String,
    /// External identifier like 'admin-web-console'.
    pub _client_id: String,
    /// Internal client_app database UUID.
    pub _client_app_id: String,
    cleanup_pool: Arc<PgPool>,
}

impl AsyncTestContext for SchemaTestContext {
    async fn setup() -> Self {
        let _ = tracing_subscriber::fmt().try_init();
        let setup_started = std::time::Instant::now();

        let shared = SharedContainers::get().await;

        let schema_name = format!(
            "test_{}",
            uuid::Uuid::now_v7().to_string().replace("-", "_")
        );

        tracing::debug!("📦 创建测试 Schema: {}", schema_name);

        let clone_started = std::time::Instant::now();
        clone_schema_from_template(&shared.pool, &shared.template_schema_name, &schema_name).await;
        tracing::debug!(
            schema_name = %schema_name,
            elapsed_ms = clone_started.elapsed().as_millis(),
            "Schema clone completed"
        );

        let pool_started = std::time::Instant::now();
        let (pool_with_schema, sea_conn) = create_schema_scoped_connections(
            &shared.pg_host,
            shared.pg_port,
            &schema_name,
            SCHEMA_POOL_MAX_CONNECTIONS,
        )
        .await;
        tracing::debug!(
            schema_name = %schema_name,
            elapsed_ms = pool_started.elapsed().as_millis(),
            "Schema-scoped pools created"
        );

        // Rewrite the Redis URL's trailing DB number to /1 for test isolation.
        let redis_url_with_db = if let Some(last_slash_pos) = shared.redis_url.rfind('/') {
            let after_slash = &shared.redis_url[last_slash_pos + 1..];
            if after_slash.chars().all(|c| c.is_ascii_digit()) {
                format!("{}{}", &shared.redis_url[..last_slash_pos + 1], "1")
            } else {
                format!("{}/1", shared.redis_url)
            }
        } else {
            format!("{}/1", shared.redis_url)
        };

        tracing::debug!(
            original_url = %shared.redis_url,
            modified_url = %redis_url_with_db,
            "Creating RedisConnectionManager with DB 1"
        );

        let redis_config = ManagerConfig {
            url: redis_url_with_db,
            default_db: 1,    // 测试环境使用 DB 1
            test_mode: false, // 禁用自动 SELECT，因为 URL 已包含 DB
            test_db: 1,
        };

        let redis_manager = Arc::new(
            RedisConnectionManager::new(redis_config)
                .await
                .expect("Failed to create RedisConnectionManager"),
        );

        // 7. 创建 CachedPermissionChecker（使用新的 PermissionCache）
        let cache = CacheBackend::redis((*redis_manager).clone());
        let redis_cache = PermissionCache::new(cache.clone());
        let permission_checker = Arc::new(CachedPermissionChecker::new(
            Arc::new(sea_conn.clone()),
            Arc::new(tokio::sync::RwLock::new(redis_cache)),
        ));

        // Must be built before init_admin_realm_rbac.
        let application_service = ApplicationServiceBuilder::new()
            .with_database(Arc::new(sea_conn.clone()))
            .with_permission_checker(permission_checker.clone())
            .build()
            .expect("Failed to build ApplicationService");

        // Must run before init_admin_user: creates the default realm-admin /
        // user roles and their permission policies.
        let rbac_init_service = application_service.realm_service().get_rbac_init_service();
        herald_core::admin::init_admin_realm_rbac(&pool_with_schema, rbac_init_service)
            .await
            .expect("Failed to initialize admin realm RBAC");

        init_admin_user(&pool_with_schema, "test")
            .await
            .expect("Failed to initialize admin user");

        let realm_id: String = sqlx::query("select id from realm limit 1")
            .fetch_one(&pool_with_schema)
            .await
            .map(|x| x.get("id"))
            .expect("Failed to get realm_id");
        let (client_id, client_app_id): (String, String) = sqlx::query_as(
            "select client_id, id::text from client_app where client_id = 'admin-web-console' and realm_id = $1 limit 1"
        )
            .bind(&realm_id)
            .fetch_one(&pool_with_schema)
            .await
            .expect("Failed to get admin-web-console client_id and UUID");

        let user_repository = Arc::new(PostgresUserRepository::new(sea_conn.clone().into()));
        let billing_repository = Arc::new(
            herald_core::infrastructure::billing::PostgresBillingRepository::new(sea_conn.clone()),
        );

        use herald_core::domain::billing::EntitlementMappingService;
        use herald_core::infrastructure::authorization::policies::PermissionBasedBillingPolicy;
        let billing_policy = PermissionBasedBillingPolicy::new(permission_checker.clone());
        let entitlement_mapping_service = Arc::new(EntitlementMappingService::new(
            billing_repository.clone(),
            Arc::new(billing_policy.clone()),
        ));
        let provider_product_sync_service = Arc::new(
            herald_core::domain::billing::ProviderProductSyncService::new(
                billing_repository.clone(),
                Arc::new(billing_policy),
                Arc::new(
                    herald_core::infrastructure::billing::ConfiguredProviderProductApi::new(
                        pool_with_schema.clone(),
                    ),
                ),
            ),
        );

        let api_key_cache =
            herald_core::infrastructure::client_api_keys::ApiKeyCache::new(cache.clone());
        let api_key_repo = Arc::new(
            herald_core::infrastructure::client_api_keys::ClientApiKeyRepository::new(Arc::new(
                sea_conn.clone(),
            )),
        );

        use herald_core::infrastructure::user::{
            PostgresAdminUserRepository, PostgresRolePolicyRepository, PostgresUserRoleRepository,
        };
        let admin_user_repository =
            Arc::new(PostgresAdminUserRepository::new(pool_with_schema.clone()));
        let user_role_repository =
            Arc::new(PostgresUserRoleRepository::new(pool_with_schema.clone()));
        let role_policy_repository =
            Arc::new(PostgresRolePolicyRepository::new(pool_with_schema.clone()));

        use herald_core::domain::user::services::admin::{
            AdminUserServiceImpl, RoleAssignmentServiceImpl, UserPermissionServiceImpl,
        };
        let audit_event_repository = Arc::new(
            herald_core::infrastructure::audit::PostgresAuditEventRepository::new(sea_conn.clone()),
        );
        let admin_token_service = Arc::new(
            herald_core::infrastructure::authentication::BrowserTokenStore::Redis(
                herald_core::infrastructure::authentication::RedisBrowserTokenService::new(
                    (*redis_manager).clone(),
                ),
            ),
        );
        let admin_user_service = Arc::new(AdminUserServiceImpl::new(
            admin_user_repository.clone(),
            user_role_repository.clone(),
            role_policy_repository.clone(),
            permission_checker.clone(),
            audit_event_repository.clone(),
            admin_token_service.clone(),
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

        let payment_attempt_repository = Arc::new(
            herald_core::infrastructure::payment_attempt::PostgresPaymentAttemptRepository::new(
                Arc::new(sea_conn.clone()),
                pool_with_schema.clone(),
            ),
        );
        // Real (non-mock) implementation over the schema-scoped pool.
        let webhook_outbound_service = Arc::new(
            herald_core::domain::webhook_outbound::WebhookOutboundService::new(
                Arc::new(
                    herald_core::infrastructure::webhook_outbound::PostgresWebhookSubscriptionRepository::new(Arc::new(pool_with_schema.clone())),
                ),
                Arc::new(
                    herald_core::infrastructure::webhook_outbound::PostgresOutboundEventRepository::new(Arc::new(pool_with_schema.clone())),
                ),
            ),
        );
        let webhook_publisher: Arc<
            dyn herald_core::domain::webhook_outbound::OutboundEventPublisher,
        > = webhook_outbound_service.clone();

        let user_attribute_service = Arc::new(
            herald_core::domain::user_attributes::UserAttributeService::new(
                Arc::new(
                    herald_core::infrastructure::user_attributes::
                        PostgresUserAttributeRepository::new(Arc::new(pool_with_schema.clone())),
                ),
                user_repository.clone(),
                audit_event_repository.clone(),
            ),
        );

        let fulfillment_service = Arc::new(
            herald_core::infrastructure::purchase::PostgresFulfillmentService::new(
                Arc::new(
                    herald_core::infrastructure::points::PostgresPointsRepository::new(
                        Arc::new(sea_conn.clone()),
                        pool_with_schema.clone(),
                    ),
                ),
                billing_repository.clone(),
                payment_attempt_repository.clone(),
                user_role_repository.clone(),
                permission_checker.clone(),
                webhook_publisher.clone(),
            ),
        );
        let payment_attempt_service = Arc::new(
            herald_core::domain::payment_attempt::PaymentAttemptService::new(
                payment_attempt_repository.clone(),
            ),
        );
        let purchase_service =
            Arc::new(herald_core::infrastructure::purchase::PurchaseService::new(
                pool_with_schema.clone(),
                "http://localhost:8080".to_string(),
                billing_repository.clone(),
                payment_attempt_service.clone(),
                payment_attempt_repository.clone(),
                user_role_repository.clone(),
                fulfillment_service.clone(),
            ));

        let org_service = build_org_service(
            sea_conn.clone(),
            pool_with_schema.clone(),
            cache.clone(),
            Arc::new(
                herald_core::infrastructure::audit::PostgresAuditEventRepository::new(
                    sea_conn.clone(),
                ),
            ),
            user_repository.clone(),
        )
        .expect("Failed to assemble organization service");

        let app_state = Arc::new(AppState {
            service: application_service,
            pool: pool_with_schema.clone(),
            db: Arc::new(sea_conn.clone()),
            http_client: reqwest::Client::new(),
            cache: cache.clone(),
            browser_token_service: admin_token_service.clone(),
            reauth_store: Arc::new(
                herald_core::infrastructure::authentication::ReauthStore::Redis(
                    herald_core::infrastructure::authentication::RedisReauthStore::new(
                        (*redis_manager).clone(),
                    ),
                ),
            ),
            billing_repository: billing_repository.clone(),
            role_policy_repository: role_policy_repository.clone(),
            invoice_repository: Arc::new(
                herald_core::infrastructure::billing::PostgresInvoiceRepository::new(sea_conn.clone()),
            ),
            credit_note_repository: Arc::new(
                herald_core::infrastructure::billing::PostgresCreditNoteRepository::new(
                    sea_conn.clone(),
                ),
            ),
            audit_event_repository: Arc::new(
                herald_core::infrastructure::audit::PostgresAuditEventRepository::new(sea_conn.clone()),
            ),
            entitlement_mapping_service,
            provider_product_sync_service,
            public_base_url: "http://localhost:8080".to_string(),
            permission_checker: permission_checker.clone(),
            app_env: "test".to_string(),
            user_repository: user_repository.clone(),
            api_key_cache,
            api_key_repo,
            startup_time: std::time::Instant::now(),
            points_repository: Arc::new(
                herald_core::infrastructure::points::PostgresPointsRepository::new(
                    Arc::new(sea_conn.clone()),
                    pool_with_schema.clone(),
                ),
            ),
            points_service: Arc::new(herald_core::domain::points::service::PointsService::new(
                Arc::new(
                    herald_core::infrastructure::points::PostgresPointsRepository::new(
                        Arc::new(sea_conn.clone()),
                        pool_with_schema.clone(),
                    ),
                ),
                Arc::new(
                    herald_core::infrastructure::authorization::policies::PermissionBasedPointsPolicy::new(
                        permission_checker.clone(),
                    ),
                ),
            )),
            subscription_service: Arc::new(
                herald_core::domain::points::subscription_service::SubscriptionService::new(
                    Arc::new(herald_core::domain::points::service::PointsService::new(
                        Arc::new(
                            herald_core::infrastructure::points::PostgresPointsRepository::new(
                                Arc::new(sea_conn.clone()),
                                pool_with_schema.clone(),
                            ),
                        ),
                        Arc::new(
                            herald_core::infrastructure::authorization::policies::PermissionBasedPointsPolicy::new(
                                permission_checker.clone(),
                            ),
                        ),
                    )), // SubscriptionService::new() second parameter
                    Arc::new(
                        herald_core::infrastructure::points::PostgresPointsRepository::new(
                            Arc::new(sea_conn.clone()),
                            pool_with_schema.clone(),
                        ),
                    ),
                    // Backs the ImmediateCancel role revoke (BE-D05).
                    user_role_repository.clone(),
                    // Backs the role-cache invalidation after a payment-driven grant (BE-T05).
                    permission_checker.clone(),
                    None,
                    webhook_publisher.clone(),
                ),
            ),
            idempotency_service: Arc::new(herald_core::domain::points::IdempotencyService::new(
                Arc::new(CachedIdempotencyStore::new(cache.clone())),
            )), // 测试环境配置幂等性服务
            webhook_service: Arc::new(WebhookService::new(Arc::new(WebhookEventRepository::new(
                pool_with_schema.clone(),
            )))),
            webhook_outbound: webhook_outbound_service,
            user_attribute_service,
            registration_service: Arc::new(
                herald_core::domain::points::services::RegistrationService::new(
                    Arc::new(
                        herald_core::infrastructure::points::PostgresPointsRepository::new(
                            Arc::new(sea_conn.clone()),
                            pool_with_schema.clone(),
                        ),
                    ),
                ),
            ),
            admin_user_service,
            role_assignment_service,
            user_permission_service,
            fulfillment_service,
            payment_attempt_service,
            payment_attempt_repository,
            purchase_service,
            jwt_secret: TEST_JWT_SECRET.to_string(),
            user_role_repository,
            realm_config_repository: Arc::new(PostgresRealmConfigRepository::new(Arc::new(sea_conn.clone()))),
            legal_repository: Arc::new(
                herald_core::infrastructure::legal::PostgresLegalAgreementRepository::new(
                    sea_conn.clone(),
                ),
            ),
            user_consent_repository: Arc::new(
                herald_core::infrastructure::legal::PostgresUserConsentRepository::new(
                    sea_conn.clone(),
                ),
            ),
            legal_service: Arc::new(herald_core::domain::legal::LegalService::new(
                Arc::new(
                    herald_core::infrastructure::legal::PostgresLegalAgreementRepository::new(
                        sea_conn.clone(),
                    ),
                ),
                Arc::new(
                    herald_core::infrastructure::legal::PostgresUserConsentRepository::new(
                        sea_conn.clone(),
                    ),
                ),
                Arc::new(
                    herald_core::infrastructure::audit::PostgresAuditEventRepository::new(
                        sea_conn.clone(),
                    ),
                ),
            )),
            self_delete_service: Arc::new(
                herald_core::domain::user::services::SelfDeleteService::new(
                    Arc::new(PostgresUserRepository::new(sea_conn.clone().into())),
                    Arc::new(
                        herald_core::infrastructure::user_totp::PostgresUserTotpRepository::new(
                            Arc::new(sea_conn.clone()),
                        ),
                    ),
                    billing_repository.clone(),
                    admin_token_service.clone(),
                    Arc::new(
                        herald_core::infrastructure::audit::PostgresAuditEventRepository::new(
                            sea_conn.clone(),
                        ),
                    ),
                ),
            ),
            custom_domain_mapping_repo: Arc::new(PostgresCustomDomainMappingRepository::new(
                Arc::new(sea_conn.clone()),
            )),
            custom_domain_cname_target: String::new(),
            // Tests bypass build_app_state_with_migrations (which validates
            // non-empty); the empty key keeps the authorize handler's runtime
            // mismatch path (any caller → 401) exercised.
            custom_domain_ask_key: String::new(),
            // Production defaults; scenarios override via
            // `create_unified_test_router_with_state`.
            google_jwks_url: herald_core::infrastructure::oauth::google::GoogleOAuthProvider::GOOGLE_JWKS_URL.to_string(),
            apple_jwks_url:
                herald_core::infrastructure::oauth::apple::AppleOAuthProvider::JWKS_URL.to_string(),
            ldap_authenticator: std::sync::Arc::new(
                herald_core::infrastructure::ldap::Ldap3Authenticator::default(),
            ),
            external_mcp_resource_repo: std::sync::Arc::new(
                herald_core::infrastructure::mcp_resources::PostgresExternalMcpResourceRepository::new(
                    Arc::new(sea_conn.clone()),
                ),
            ),
            cimd_metadata_fetcher: std::sync::Arc::new(
                herald_core::infrastructure::client::cimd_fetcher::ReqwestCimdMetadataFetcher::new(),
            ),
            enterprise_identity_enabled: false,
            enterprise_identity_repo: std::sync::Arc::new(
                herald_core::infrastructure::enterprise_identity::PostgresEnterpriseIdentityRepository::new(
                    pool_with_schema.clone(),
                    TEST_JWT_SECRET.to_string(),
                ),
            ),
            // No key generated here (RSA-2048 keygen per schema would tax every
            // scenario); OIDC scenarios bootstrap lazily via `ensure_active_key`.
            oidc_signing_key_store: std::sync::Arc::new(
                herald_core::infrastructure::oidc_signing_key::OidcSigningKeyStore::new(
                    pool_with_schema.clone(),
                    TEST_JWT_SECRET,
                )
                .expect("test JWT secret must initialize the OIDC signing key store"),
            ),
            org_service,
        });

        // Process-global KEK derived from the same test JWT secret; repo-level
        // seal/unseal of is_secret realm_config values depends on it.
        herald_core::infrastructure::secret_sealing::init_secret_sealing(TEST_JWT_SECRET)
            .expect("test JWT secret must initialize secret sealing");

        RATE_LIMIT_INIT
            .get_or_init(|| async {
                init_rate_limit_function(&app_state)
                    .await
                    .expect("Failed to initialize Redis rate limiting functions");
            })
            .await;

        DEVICE_FUNCTIONS_INIT
            .get_or_init(|| async {
                init_device_functions(&app_state)
                    .await
                    .expect("Failed to initialize device-flow Redis Functions");
            })
            .await;

        // Redis Function libraries only exist on the Redis backend; the
        // memory backend runs in-process equivalents and needs no loading.
        if let Some(manager) = app_state.cache.redis_manager() {
            IDEMPOTENCY_INIT
                .get_or_init(|| async {
                    init_idempotency_function(manager)
                        .await
                        .expect("Failed to initialize idempotency Redis Function");
                })
                .await;

            AUTHENTICATION_INIT
                .get_or_init(|| async {
                    init_authentication_functions(manager)
                        .await
                        .expect("Failed to initialize authentication Redis Functions");
                })
                .await;
        }

        tracing::debug!(
            schema_name = %schema_name,
            elapsed_ms = setup_started.elapsed().as_millis(),
            "SchemaTestContext setup completed"
        );

        Self {
            app_state: app_state.clone(),
            _app_state: app_state,
            schema_name,
            _realm_id: realm_id,
            _client_id: client_id,
            _client_app_id: client_app_id,
            cleanup_pool: shared.pool.clone(),
        }
    }

    async fn teardown(self) {
        let SchemaTestContext {
            app_state,
            _app_state,
            ref schema_name,
            cleanup_pool,
            ..
        } = self;

        // Close schema-bound connections first, or DROP SCHEMA can time out
        // while teardown still holds live connections.
        let schema_pool = app_state.pool.clone();
        let schema_db = app_state.db.clone();
        drop(_app_state);
        drop(app_state);

        tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;

        schema_pool.close().await;
        let _ = schema_db.as_ref().clone().close().await;

        if let Err(error) = cleanup_schema_if_needed(schema_name, &cleanup_pool).await {
            tracing::warn!(schema_name = %schema_name, %error, "Failed to drop test schema");
        }

        // Redis DB 1 isolation needs no cleanup; session keys expire on their own.
        tracing::debug!("🗑️  Redis DB 1 will be used for test isolation (no cleanup needed)");
    }
}

async fn cleanup_schema_if_needed(
    schema_name: &str,
    cleanup_pool: &PgPool,
) -> Result<(), sqlx::Error> {
    tracing::debug!("🗑️  Dropping test schema: {}", schema_name);
    sqlx::query(sqlx::AssertSqlSafe(format!(
        r#"DROP SCHEMA IF EXISTS "{}" CASCADE"#,
        schema_name
    )))
    .execute(cleanup_pool)
    .await?;
    Ok(())
}

impl SchemaTestContext {
    /// Reuses the production `create_api_routes` so test routing matches prod.
    pub fn create_unified_test_router(&self) -> axum::Router {
        let state = (*self.app_state).clone();

        let api_routes =
            crate::application::http::server::create_api_routes(self.app_state.clone());

        api_routes.with_state(state)
    }

    /// Like [`create_unified_test_router`](Self::create_unified_test_router),
    /// but applies `override_state` to a private owned `AppState` copy; the
    /// shared Arc is untouched, so this is safe under parallel nextest runs.
    pub fn create_unified_test_router_with_state(
        &self,
        override_state: impl FnOnce(&mut AppState),
    ) -> axum::Router {
        let mut state = (*self.app_state).clone();
        override_state(&mut state);
        let api_routes =
            crate::application::http::server::create_api_routes(self.app_state.clone());
        api_routes.with_state(state)
    }

    pub async fn with_creem_config(
        &self,
        realm_id: &str,
        api_key: Option<&str>,
        webhook_secret: Option<&str>,
        timeout: Option<u64>,
    ) {
        let api_key = api_key.unwrap_or("test_api_key");
        let webhook_secret = webhook_secret.unwrap_or("test_webhook_secret");
        let timeout = timeout.unwrap_or(30);

        sqlx::query(
            "INSERT INTO realm_config (realm_id, config_type, config_key, config_value, is_secret, enabled, metadata)
             VALUES ($1, 'creem', 'api_key', $2, true, true, null)
             ON CONFLICT (realm_id, config_type, config_key)
             DO UPDATE SET config_value = EXCLUDED.config_value, updated_at = CURRENT_TIMESTAMP"
        )
        .bind(realm_id)
        .bind(api_key)
        .execute(&self.app_state.pool)
        .await
        .expect("Failed to insert test Creem API key config");

        sqlx::query(
            "INSERT INTO realm_config (realm_id, config_type, config_key, config_value, is_secret, enabled, metadata)
             VALUES ($1, 'creem', 'webhook_secret', $2, true, true, null)
             ON CONFLICT (realm_id, config_type, config_key)
             DO UPDATE SET config_value = EXCLUDED.config_value, updated_at = CURRENT_TIMESTAMP"
        )
        .bind(realm_id)
        .bind(webhook_secret)
        .execute(&self.app_state.pool)
        .await
        .expect("Failed to insert test Creem webhook secret config");

        sqlx::query(
            "INSERT INTO realm_config (realm_id, config_type, config_key, config_value, is_secret, enabled, metadata)
             VALUES ($1, 'creem', 'timeout', $2, false, true, null)
             ON CONFLICT (realm_id, config_type, config_key)
             DO UPDATE SET config_value = EXCLUDED.config_value, updated_at = CURRENT_TIMESTAMP"
        )
        .bind(realm_id)
        .bind(timeout.to_string())
        .execute(&self.app_state.pool)
        .await
        .expect("Failed to insert test Creem timeout config");

        tracing::debug!(
            realm_id = %realm_id,
            "Inserted test Creem config for realm"
        );
    }
}
