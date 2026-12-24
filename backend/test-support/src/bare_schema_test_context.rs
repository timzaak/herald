use herald_test_db::{clone_schema_from_template, create_schema_scoped_connections};
use sqlx::PgPool;
use std::sync::Arc;
use test_context::AsyncTestContext;

const SCHEMA_POOL_MAX_CONNECTIONS: u32 = 3;

pub struct BareSchemaTestContext {
    pub schema_name: String,
    pub pool: Arc<PgPool>,
    pub db: Arc<sea_orm::DatabaseConnection>,
    cleanup_pool: Arc<PgPool>,
}

impl AsyncTestContext for BareSchemaTestContext {
    async fn setup() -> Self {
        let _ = tracing_subscriber::fmt().try_init();

        let shared = crate::shared::SharedContainers::get().await;

        let schema_name = format!(
            "test_{}",
            uuid::Uuid::now_v7().to_string().replace("-", "_")
        );

        tracing::debug!("📦 创建轻量级测试 Schema: {}", schema_name);

        clone_schema_from_template(&shared.pool, &shared.template_schema_name, &schema_name).await;

        let (pool_with_schema, sea_conn) = create_schema_scoped_connections(
            &shared.pg_host,
            shared.pg_port,
            &schema_name,
            SCHEMA_POOL_MAX_CONNECTIONS,
        )
        .await;

        tracing::debug!(
            schema_name = %schema_name,
            "BareSchemaTestContext setup completed"
        );

        Self {
            schema_name,
            pool: Arc::new(pool_with_schema),
            db: Arc::new(sea_conn),
            cleanup_pool: shared.pool.clone(),
        }
    }

    async fn teardown(self) {
        let Self {
            ref schema_name,
            pool,
            db,
            cleanup_pool,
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
