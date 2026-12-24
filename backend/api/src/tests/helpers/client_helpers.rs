use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use chrono::{Duration, Utc};
use herald_core::domain::authorization::principal_types;
use herald_core::domain::client_api_keys::ADMIN_API_CLIENT_ID;
use herald_core::domain::client_api_keys::entities::ClientApiKey;
use herald_core::domain::client_api_keys::services::ClientApiKeyService;
use herald_core::infrastructure::client_api_keys::cache::ApiKeyCacheValue;
use uuid::Uuid;

pub async fn create_test_api_key(
    ctx: &TestContext,
    name: &str,
    enabled: bool,
    expires_at: Option<chrono::DateTime<Utc>>,
) -> (String, ClientApiKey) {
    let api_key_plaintext = ClientApiKeyService::generate_api_key();

    let api_key_hash = ClientApiKeyService::hash_api_key(&api_key_plaintext);

    let id = Uuid::now_v7();
    let api_key_entity = ClientApiKey {
        id: id.to_string(),
        name: name.to_string(),
        api_key_hash,
        realm_id: ctx._realm_id.clone(),
        client_app_id: None,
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
    .bind(Uuid::parse_str(&api_key_entity.id).expect("Failed to parse API key ID as UUID"))
    .bind(&api_key_entity.name)
    .bind(&api_key_entity.api_key_hash)
    .bind(&api_key_entity.realm_id)
    .bind(api_key_entity.client_app_id)
    .bind(api_key_entity.enabled)
    .bind(api_key_entity.expires_at)
    .bind(api_key_entity.created_at)
    .bind(api_key_entity.last_used_at)
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to create API key");

    (api_key_plaintext, api_key_entity)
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
    .execute(&ctx._app_state.pool)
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
    .execute(&ctx._app_state.pool)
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
        .execute(&ctx._app_state.pool)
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
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to assign role to user");

    let user = ctx
        ._app_state
        .user_repository
        .get_user_by_id(user_id)
        .await
        .expect("Failed to load test user");
    let client_app = ctx
        ._app_state
        .service
        .client_service()
        .get_client_app_by_client_id(&ctx._realm_id, &ctx._client_id)
        .await
        .expect("Failed to load test client app");
    let session_token = ctx
        ._app_state
        .browser_token_service
        .create_first_party_token_family(&user, &client_app, None, None)
        .await
        .expect("Failed to create FirstParty token family")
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
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to create subscription owner");

    // external_product_id is required by the schema but unused by these tests.
    sqlx::query(
        r#"
        INSERT INTO subscription
            (id, realm_id, user_id, external_subscription_id, external_product_id, payment_provider,
             status, entitlement_key, current_period_start, current_period_end,
             created_at, updated_at, billing_type)
        VALUES ($1, $2, $3, $4, $5, 'creem', $6, $7, $8, $9, $10, $10, 'recurring')
        "#,
    )
    .bind(subscription_id)
    .bind(&ctx._realm_id)
    .bind(user_id)
    .bind(format!("ext-sub-thirdparty-{}", subscription_id))
    .bind("test_product_dummy")
    .bind(status)
    .bind(entitlement_key)
    .bind(Utc::now())
    .bind(Utc::now() + Duration::days(30))
    .bind(Utc::now())
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to create subscription");

    subscription_id.to_string()
}

/// Deletes every `api_key:*` Redis key so subsequent requests hit the database.
pub async fn clear_api_key_cache(ctx: &TestContext) {
    let cache = ctx._app_state.cache.clone();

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

pub async fn disable_api_key(ctx: &TestContext, api_key_id: &str, api_key_plaintext: &str) {
    sqlx::query("UPDATE client_api_keys SET enabled = false WHERE id = $1")
        .bind(api_key_id)
        .execute(&ctx._app_state.pool)
        .await
        .expect("Failed to disable API key");

    // Mirrors production: the management path overwrites the cache entry with
    // a disabled tombstone instead of deleting it, so scenarios pin that.
    tracing::debug!(
        api_key_id = %api_key_id,
        api_key_length = api_key_plaintext.len(),
        "Disabling API key and writing the disabled tombstone"
    );

    let cache_key = ClientApiKeyService::hash_api_key(api_key_plaintext);
    ctx._app_state
        .api_key_cache
        .set(
            &cache_key,
            &ApiKeyCacheValue {
                id: api_key_id.to_string(),
                name: String::new(),
                api_key_hash: cache_key.clone(),
                realm_id: String::new(),
                client_app_id: None,
                enabled: false,
                client_app_enabled: true,
                expires_at: None,
                created_at: chrono::Utc::now().to_rfc3339(),
            },
            300,
        )
        .await
        .expect("Failed to write API key tombstone to cache");

    tracing::debug!("API key tombstone written");
}

pub async fn delete_api_key_with_plaintext(
    ctx: &TestContext,
    api_key_id: &str,
    api_key_plaintext: &str,
) {
    sqlx::query("DELETE FROM client_api_keys WHERE id::text = $1")
        .bind(api_key_id)
        .execute(&ctx._app_state.pool)
        .await
        .expect("Failed to delete API key");

    let cache_key = ClientApiKeyService::hash_api_key(api_key_plaintext);
    ctx._app_state
        .api_key_cache
        .delete(&cache_key)
        .await
        .expect("Failed to delete API key from cache");
}

pub async fn get_api_key_stats(
    ctx: &TestContext,
    api_key_id: &str,
) -> Option<chrono::DateTime<Utc>> {
    let row: (Option<chrono::DateTime<Utc>>,) =
        sqlx::query_as("SELECT last_used_at FROM client_api_keys WHERE id::text = $1")
            .bind(api_key_id)
            .fetch_one(&ctx._app_state.pool)
            .await
            .expect("Failed to query API key last_used_at");

    row.0
}

/// Idempotent; re-enables an existing row because the seed default is DISABLED
/// (opt-in) while these scenarios assert the post-opt-in state. Seeded only at
/// realm creation — no auto-recreation path.
pub async fn seed_realm_api_key_client(ctx: &TestContext) -> uuid::Uuid {
    let app_id = uuid::Uuid::now_v7();
    let inserted: Option<(uuid::Uuid,)> = sqlx::query_as(
        "INSERT INTO client_app (id, realm_id, client_id, name, enabled, redirect_uris, browser_refresh_absolute_ttl_seconds)
         VALUES ($1, $2, $3, 'API Key Client', true, '[]'::jsonb, 86400)
         ON CONFLICT (realm_id, client_id) DO NOTHING
         RETURNING id",
    )
    .bind(app_id)
    .bind(&ctx._realm_id)
    .bind(ADMIN_API_CLIENT_ID)
    .fetch_optional(&ctx._app_state.pool)
    .await
    .expect("Failed to seed realm API Key Client App");

    if let Some((id,)) = inserted {
        return id;
    }

    let (existing_id,): (uuid::Uuid,) =
        sqlx::query_as("SELECT id FROM client_app WHERE realm_id = $1 AND client_id = $2")
            .bind(&ctx._realm_id)
            .bind(ADMIN_API_CLIENT_ID)
            .fetch_one(&ctx._app_state.pool)
            .await
            .expect("Failed to find existing realm API Key Client App");
    sqlx::query("UPDATE client_app SET enabled = true WHERE id = $1")
        .bind(existing_id)
        .execute(&ctx._app_state.pool)
        .await
        .expect("Failed to enable realm API Key Client App");

    existing_id
}
