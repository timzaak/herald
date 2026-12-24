#![allow(dead_code)]

use crate::schema_test_context::SchemaTestContext as TestContext;

pub async fn create_test_user(ctx: &TestContext, email: &str) -> uuid::Uuid {
    let user_uuid = uuid::Uuid::now_v7();
    sqlx::query(
        "INSERT INTO account (id, realm_id, email, password, status) VALUES ($1, $2, $3, $4, 1)",
    )
    .bind(user_uuid)
    .bind(&ctx._realm_id)
    .bind(email)
    .bind("$2a$12$dummy_password_hash") // 假密码哈希
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to create test user");
    user_uuid
}
