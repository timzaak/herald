use sqlx::PgPool;
use tracing::debug;

pub async fn cleanup_schema_if_needed(
    schema_name: &str,
    cleanup_pool: &PgPool,
) -> Result<(), sqlx::Error> {
    debug!("🗑️  Dropping test schema: {}", schema_name);
    sqlx::query(sqlx::AssertSqlSafe(format!(
        r#"DROP SCHEMA IF EXISTS "{}" CASCADE"#,
        schema_name
    )))
    .execute(cleanup_pool)
    .await?;
    Ok(())
}
