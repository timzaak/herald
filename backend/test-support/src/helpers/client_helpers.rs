use crate::helpers::billing_helpers::ensure_test_bucket_for_realm;
use crate::schema_test_context::SchemaTestContext as TestContext;
use chrono::{Duration, Utc};
use herald_core::domain::authorization::principal_types;
use herald_core::domain::client_api_keys::entities::ClientApiKey;
use herald_core::domain::client_api_keys::services::ClientApiKeyService;
use uuid::Uuid;

/// Shared core of the API-key fixtures: generate, hash, insert, return `(plaintext, entity)`;
/// `client_app_id` picks between an unbound key and a Client-App-bound one (required by the
/// organization ext face).
async fn create_api_key_with_client_app(
    ctx: &TestContext,
    name: &str,
    enabled: bool,
    expires_at: Option<chrono::DateTime<Utc>>,
    client_app_id: Option<Uuid>,
) -> (String, ClientApiKey) {
    let api_key_plaintext = ClientApiKeyService::generate_api_key();
    let api_key_hash = ClientApiKeyService::hash_api_key(&api_key_plaintext);

    let id = Uuid::now_v7();
    let api_key_entity = ClientApiKey {
        id: id.to_string(),
        name: name.to_string(),
        api_key_hash,
        realm_id: ctx._realm_id.clone(),
        client_app_id,
        enabled,
        expires_at,
        created_at: Utc::now(),
        last_used_at: None,
    };

    sqlx::query(
        r#"
        INSERT INTO client_api_keys (id, name, api_key_hash, realm_id, client_app_id, enabled, expires_at, created_at, last_used_at)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
        "#,
    )
    .bind(id)
    .bind(&api_key_entity.name)
    .bind(&api_key_entity.api_key_hash)
    .bind(&api_key_entity.realm_id)
    .bind(api_key_entity.client_app_id)
    .bind(api_key_entity.enabled)
    .bind(api_key_entity.expires_at)
    .bind(api_key_entity.created_at)
    .bind(api_key_entity.last_used_at)
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to create API key");

    (api_key_plaintext, api_key_entity)
}

pub async fn create_test_api_key(
    ctx: &TestContext,
    name: &str,
    enabled: bool,
    expires_at: Option<chrono::DateTime<Utc>>,
) -> (String, ClientApiKey) {
    create_api_key_with_client_app(ctx, name, enabled, expires_at, None).await
}

/// API key bound to a Client App (the organization ext face requires it).
pub async fn create_test_client_app_api_key(
    ctx: &TestContext,
    name: &str,
    enabled: bool,
    expires_at: Option<chrono::DateTime<Utc>>,
    client_app_id: Uuid,
) -> (String, ClientApiKey) {
    create_api_key_with_client_app(ctx, name, enabled, expires_at, Some(client_app_id)).await
}

pub async fn create_test_user_with_permissions(
    ctx: &TestContext,
    email: &str,
    permissions: &[(&str, &str)],
) -> (String, String) {
    use herald_core::domain::authentication::BrowserTokenService;
    use herald_core::domain::client::ports::ClientService;
    use herald_core::domain::user::UserRepository;

    let user_id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO account (id, realm_id, email, password, status) VALUES ($1, $2, $3, $4, 1)",
    )
    .bind(user_id)
    .bind(&ctx._realm_id)
    .bind(email)
    .bind("$2a$12$dummy_password_hash") // 假密码哈希
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to create user");

    let role_id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO roles (id, name, realm_id, client_id, is_builtin) VALUES ($1, $2, $3, $4, false)"
    )
    .bind(role_id)
    .bind(format!("test-role-{}", email))
    .bind(&ctx._realm_id)
    .bind(&ctx._client_id)
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to create role");

    for (resource, action) in permissions {
        if let Err(e) = sqlx::query(
            "INSERT INTO role_policies (id, role_id, realm_id, resource, action) VALUES ($1, $2, $3, $4, $5)"
        )
        .bind(Uuid::now_v7())
        .bind(role_id)
        .bind(&ctx._realm_id)
        .bind(resource)
        .bind(action)
        .execute(&ctx.app_state.pool)
        .await
        {
            tracing::warn!("Failed to grant permission: {:?}", e);
        }
    }

    sqlx::query(
        "INSERT INTO user_roles (id, user_id, role_id, realm_id, client_id, principal_type, principal_id) VALUES ($1, $2, $3, $4, $5, $6, $2::text)"
    )
    .bind(Uuid::now_v7())
    .bind(user_id)
    .bind(role_id)
    .bind(&ctx._realm_id)
    .bind(&ctx._client_id)
    .bind(principal_types::USER)
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to assign role to user");

    let user = ctx
        .app_state
        .user_repository
        .get_user_by_id(user_id)
        .await
        .unwrap();
    let client_app = ctx
        .app_state
        .service
        .client_service()
        .get_client_app_by_client_id(&ctx._realm_id, &ctx._client_id)
        .await
        .unwrap();
    let session_token = ctx
        .app_state
        .browser_token_service
        .create_first_party_token_family(&user, &client_app, None, None)
        .await
        .unwrap()
        .access_token;

    (user_id.to_string(), session_token)
}

pub async fn create_third_party_test_subscription(
    ctx: &TestContext,
    status: &str,
    entitlement_key: &str,
    _plan_name: Option<&str>,
) -> String {
    let subscription_id = Uuid::now_v7();
    let user_id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO account (id, realm_id, email, password, status)
         VALUES ($1, $2, $3, '$2a$12$dummy_password_hash', 1)",
    )
    .bind(user_id)
    .bind(&ctx._realm_id)
    .bind(format!("thirdparty-sub-owner-{}@test.com", user_id))
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to create subscription owner");
    let bucket_id = ensure_test_bucket_for_realm(&ctx.app_state.pool, &ctx._realm_id).await;

    sqlx::query(
        r#"
        INSERT INTO subscription
            (id, realm_id, user_id, external_subscription_id, external_product_id, payment_provider,
             status, entitlement_key, current_period_start, current_period_end,
             created_at, updated_at, bucket_id, billing_type)
        VALUES ($1, $2, $3, $4, $5, 'creem', $6, $7, $8, $9, $10, $10, $11, 'recurring')
        "#,
    )
    .bind(subscription_id)
    .bind(&ctx._realm_id)
    .bind(user_id)
    .bind(format!("ext_sub_{}", subscription_id))
    .bind("test_product_dummy")
    .bind(status)
    .bind(entitlement_key)
    .bind(Utc::now())
    .bind(Utc::now() + Duration::days(30))
    .bind(Utc::now())
    .bind(bucket_id)
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to create subscription");

    subscription_id.to_string()
}

/// Deletes all `api_key:*` Redis cache entries (for cache-miss scenarios).
pub async fn clear_api_key_cache(ctx: &TestContext) {
    let cache = ctx.app_state.cache.clone();

    let keys = cache
        .scan_keys("api_key:*")
        .await
        .expect("Failed to scan keys");

    if !keys.is_empty() {
        cache
            .delete_keys(&keys)
            .await
            .expect("Failed to delete keys");
    }
}

/// Disables the key and deletes its cache entry.
pub async fn disable_api_key(ctx: &TestContext, api_key_id: &str, api_key_plaintext: &str) {
    sqlx::query("UPDATE client_api_keys SET enabled = false WHERE id = $1")
        .bind(api_key_id)
        .execute(&ctx.app_state.pool)
        .await
        .expect("Failed to disable API key");

    tracing::debug!(
        api_key_id = %api_key_id,
        api_key_length = api_key_plaintext.len(),
        "Disabling API key and deleting from cache"
    );

    let cache_key = ClientApiKeyService::hash_api_key(api_key_plaintext);
    ctx.app_state
        .api_key_cache
        .delete(&cache_key)
        .await
        .expect("Failed to delete API key from cache");

    tracing::debug!("API key cache deletion completed");
}

pub async fn delete_api_key_with_plaintext(
    ctx: &TestContext,
    api_key_id: &str,
    api_key_plaintext: &str,
) {
    sqlx::query("DELETE FROM client_api_keys WHERE id::text = $1")
        .bind(api_key_id)
        .execute(&ctx.app_state.pool)
        .await
        .expect("Failed to delete API key");

    let cache_key = ClientApiKeyService::hash_api_key(api_key_plaintext);
    ctx.app_state
        .api_key_cache
        .delete(&cache_key)
        .await
        .expect("Failed to delete API key from cache");
}

pub async fn get_api_key_stats(
    ctx: &TestContext,
    api_key_id: &str,
) -> Option<chrono::DateTime<Utc>> {
    // usage_count column removed; this helper now returns only last_used_at.
    let row: (Option<chrono::DateTime<Utc>>,) =
        sqlx::query_as("SELECT last_used_at FROM client_api_keys WHERE id::text = $1")
            .bind(api_key_id)
            .fetch_one(&ctx.app_state.pool)
            .await
            .expect("Failed to query API key last_used_at");

    row.0
}

/// Creates a role for the API key principal (ext endpoints check RBAC via `require_principal_permission`).
pub async fn grant_api_key_permissions(
    pool: &sqlx::PgPool,
    realm_id: &str,
    client_id: &str,
    api_key_id: &str,
    permissions: &[(&str, &str)],
) {
    let role_id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO roles (id, name, realm_id, client_id, is_builtin) VALUES ($1, $2, $3, $4, false)"
    )
    .bind(role_id)
    // Full key id: truncating collides when several helpers run in the same millisecond.
    .bind(format!("test-api-key-role-{}", api_key_id))
    .bind(realm_id)
    .bind(client_id)
    .execute(pool)
    .await
    .expect("Failed to create role for API key");

    for (resource, action) in permissions {
        sqlx::query(
            "INSERT INTO role_policies (id, role_id, realm_id, resource, action) VALUES ($1, $2, $3, $4, $5)"
        )
        .bind(Uuid::now_v7())
        .bind(role_id)
        .bind(realm_id)
        .bind(resource)
        .bind(action)
        .execute(pool)
        .await
        .expect("Failed to grant permission to API key role");
    }

    sqlx::query(
        "INSERT INTO user_roles (id, user_id, role_id, realm_id, client_id, principal_type, principal_id) VALUES ($1, NULL, $2, $3, $4, 'api_key', $5)"
    )
    .bind(Uuid::now_v7())
    .bind(role_id)
    .bind(realm_id)
    .bind(client_id)
    .bind(api_key_id)
    .execute(pool)
    .await
    .expect("Failed to assign role to API key");
}
