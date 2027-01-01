//
// 适用于需要登录、会话、基础 auth 流程的测试
// 需要 admin realm / admin user
// 但不需要完整 billing / points / purchase 服务
//

use herald_core::admin::init_admin_realm_rbac;
use herald_core::admin::user::init_admin_user;
use herald_core::application::{ApplicationServiceBuilder, WebhookService};
use herald_core::infrastructure::authorization::{CachedPermissionChecker, PermissionCache};
use herald_core::infrastructure::cache::CacheBackend;
use herald_core::infrastructure::redis::{ManagerConfig, RedisConnectionManager};
use herald_core::infrastructure::user::repositories::PostgresUserRepository;
use herald_core::infrastructure::webhook::WebhookEventRepository;
use sqlx::Row;
use std::sync::Arc;
use test_context::AsyncTestContext;

pub struct AuthSchemaTestContext {
    pub schema_name: String,
    pub realm_id: String,
    pub client_id: String,
    pub client_app_id: String,
    pub pool: Arc<sqlx::PgPool>,
    pub db: Arc<sea_orm::DatabaseConnection>,
    pub redis_manager: Arc<RedisConnectionManager>,
    pub permission_checker: Arc<CachedPermissionChecker>,
    pub application_service: herald_core::application::ApplicationService,
    pub user_repository: Arc<PostgresUserRepository>,
    pub webhook_service: Arc<WebhookService>,
    cleanup_pool: Arc<sqlx::PgPool>,
}

impl AsyncTestContext for AuthSchemaTestContext {
    async fn setup() -> Self {
        let _ = tracing_subscriber::fmt().try_init();

        let shared = crate::shared::SharedContainers::get().await;

        let schema_name = format!(
            "test_{}",
            uuid::Uuid::now_v7().to_string().replace("-", "_")
        );

        tracing::debug!("📦 创建认证测试 Schema: {}", schema_name);

        herald_test_db::clone_schema_from_template(
            &shared.pool,
            &shared.template_schema_name,
            &schema_name,
        )
        .await;

        let (pool_with_schema, sea_conn) = herald_test_db::create_schema_scoped_connections(
            &shared.pg_host,
            shared.pg_port,
            &schema_name,
            3, // SCHEMA_POOL_MAX_CONNECTIONS
        )
        .await;

        // Test mode uses Redis DB 1.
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

        let redis_config = ManagerConfig {
            url: redis_url_with_db,
            default_db: 1,
            test_mode: false,
            test_db: 1,
        };

        let redis_manager = Arc::new(
            RedisConnectionManager::new(redis_config)
                .await
                .expect("Failed to create RedisConnectionManager"),
        );

        // 6. 创建 CachedPermissionChecker
        let redis_cache = PermissionCache::new(CacheBackend::redis((*redis_manager).clone()));
        let permission_checker = Arc::new(CachedPermissionChecker::new(
            Arc::new(sea_conn.clone()),
            Arc::new(tokio::sync::RwLock::new(redis_cache)),
        ));

        let application_service = ApplicationServiceBuilder::new()
            .with_database(Arc::new(sea_conn.clone()))
            .with_permission_checker(permission_checker.clone())
            .build()
            .expect("Failed to build ApplicationService");

        let rbac_init_service = application_service.realm_service().get_rbac_init_service();
        init_admin_realm_rbac(&pool_with_schema, rbac_init_service)
            .await
            .expect("Failed to initialize admin realm RBAC");

        init_admin_user(&pool_with_schema, "test")
            .await
            .expect("Failed to initialize admin user");
        // The harness bypasses production startup, so bind the code-digest
        // pepper the same way — OTP digests must be keyed here too.
        herald_core::domain::common::code_digest::init_code_digest_pepper(crate::TEST_JWT_SECRET);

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
        let webhook_service = Arc::new(WebhookService::new(Arc::new(WebhookEventRepository::new(
            pool_with_schema.clone(),
        ))));

        tracing::debug!(
            schema_name = %schema_name,
            "AuthSchemaTestContext setup completed"
        );

        Self {
            schema_name,
            realm_id,
            client_id,
            client_app_id,
            pool: Arc::new(pool_with_schema),
            db: Arc::new(sea_conn),
            redis_manager,
            permission_checker,
            application_service,
            user_repository,
            webhook_service,
            cleanup_pool: shared.pool.clone(),
        }
    }

    async fn teardown(self) {
        let Self {
            ref schema_name,
            pool,
            db,
            cleanup_pool,
            ..
        } = self;

        pool.close().await;
        let _ = (*db).clone().close().await;

        if let Err(error) =
            crate::helpers::cleanup_schema_if_needed(schema_name, &cleanup_pool).await
        {
            tracing::warn!(schema_name = %schema_name, %error, "Failed to drop test schema");
        }
    }
}
