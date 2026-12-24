// Test-data fixtures for the Points system scenarios.

use herald_core::domain::client_api_keys::services::ClientApiKeyService;
use sqlx::{PgPool, Row};
use uuid::Uuid;

pub async fn create_test_user_with_auth(
    pool: &PgPool,
    realm_id: &str,
    email: &str,
    password: &str,
) -> Uuid {
    let user_uuid = Uuid::now_v7();
    let password_hash =
        bcrypt::hash(password, bcrypt::DEFAULT_COST).expect("Failed to hash password");

    sqlx::query(
        "INSERT INTO account (id, realm_id, email, password, status)
         VALUES ($1, $2, $3, $4, 1)",
    )
    .bind(user_uuid)
    .bind(realm_id)
    .bind(email)
    .bind(&password_hash)
    .execute(pool)
    .await
    .expect("Failed to create test user");

    let user_role_id: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM roles WHERE name = 'user' AND realm_id = $1 LIMIT 1")
            .bind(realm_id)
            .fetch_optional(pool)
            .await
            .expect("Failed to find user role");

    if let Some(role_id) = user_role_id {
        let client_id: Option<String> =
            sqlx::query_scalar("SELECT client_id FROM client_app WHERE client_id = 'admin-web-console' AND realm_id = $1 LIMIT 1")
                .bind(realm_id)
                .fetch_optional(pool)
                .await
                .expect("Failed to find admin-web-console client_app");

        if let Some(client_id) = client_id {
            sqlx::query(
                "INSERT INTO user_roles (id, user_id, role_id, realm_id, client_id, principal_type, principal_id)
                 VALUES ($1, $2, $3, $4, $5, $6, $2::text)
                 ON CONFLICT DO NOTHING",
            )
            .bind(Uuid::now_v7())
            .bind(user_uuid)
            .bind(role_id)
            .bind(realm_id)
            .bind(&client_id)
            .bind(herald_core::domain::authorization::principal_types::USER)
            .execute(pool)
            .await
            .expect("Failed to assign user role");
        }
    }

    user_uuid
}

pub async fn create_test_user(pool: &PgPool, realm_id: &str, email: &str) -> Uuid {
    create_test_user_with_auth(pool, realm_id, email, "password123").await
}

/// Creates the points_wallets entry + corresponding points_credit_ledger entries (ledger-based points system). Returns the account ID.
pub async fn create_test_points_wallet(pool: &PgPool, user_id: Uuid, balance: i64) -> Uuid {
    let realm_id: String = sqlx::query_scalar("SELECT realm_id FROM account WHERE id = $1")
        .bind(user_id)
        .fetch_one(pool)
        .await
        .expect("Failed to get user realm_id");

    // Ensure a legacy credit bucket exists for this realm so the NOT NULL bucket_id constraints hold.
    let bucket_id =
        crate::tests::helpers::points_helpers::ensure_test_bucket_for_realm(pool, &realm_id).await;

    let wallet_id = Uuid::now_v7();

    // Wallet has no stored balance columns (point-time); available balance derives from points_credit_ledger (seeded below);
    // total_subscription_granted is a retained lifetime-analytics column.
    sqlx::query(
        "INSERT INTO points_wallets (id, user_id, realm_id, bucket_id, total_subscription_granted, total_topup_granted, total_recharged, total_consumed, status)
         VALUES ($1, $2, $3, $4, $5, 0, $5, 0, 'active')
         ON CONFLICT (realm_id, user_id, bucket_id) DO NOTHING",
    )
    .bind(wallet_id)
    .bind(user_id)
    .bind(&realm_id)
    .bind(bucket_id)
    .bind(balance)
    .execute(pool)
    .await
    .expect("Failed to create points account");

    let wallet_id: Uuid = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM points_wallets WHERE realm_id = $1 AND user_id = $2 AND bucket_id = $3",
    )
    .bind(&realm_id)
    .bind(user_id)
    .bind(bucket_id)
    .fetch_one(pool)
    .await
    .expect("Failed to fetch points wallet after ensure");

    // Corresponding credit ledger entry for subscription credits (required by the ledger-based system).
    let ledger_id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO points_credit_ledger (id, user_id, realm_id, bucket_id, credit_type, source_type, source_id, granted_amount, used_amount, revoked_amount, status)
         VALUES ($1, $2, $3, $4, 'subscription_credit', 'system_grant', $5, $6, 0, 0, 'active')",
    )
    .bind(ledger_id)
    .bind(user_id)
    .bind(&realm_id)
    .bind(bucket_id)
    .bind(format!("test-grant-{}", wallet_id))
    .bind(balance)
    .execute(pool)
    .await
    .expect("Failed to create credit ledger entry");

    wallet_id
}

#[allow(clippy::too_many_arguments)]
pub async fn create_test_transaction(
    pool: &PgPool,
    wallet_id: Uuid,
    user_id: Uuid,
    transaction_type: &str,
    amount: i64,
    balance_after: i64,
    description: Option<&str>,
    client_app_id: Option<Uuid>,
) -> Uuid {
    let row = sqlx::query("SELECT realm_id, bucket_id FROM points_wallets WHERE id = $1")
        .bind(wallet_id)
        .fetch_one(pool)
        .await
        .expect("Failed to get account realm_id / bucket_id");
    let realm_id: String = row.get("realm_id");
    let bucket_id: Uuid = row.get("bucket_id");

    let transaction_id = Uuid::now_v7();

    sqlx::query(
        "INSERT INTO points_transactions (id, wallet_id, user_id, realm_id, bucket_id, type, amount, balance_after, description, client_app_id)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(transaction_id)
    .bind(wallet_id)
    .bind(user_id)
    .bind(&realm_id)
    .bind(bucket_id)
    .bind(transaction_type)
    .bind(amount)
    .bind(balance_after)
    .bind(description)
    .bind(client_app_id)
    .execute(pool)
    .await
    .expect("Failed to create transaction");

    transaction_id
}

/// Creates a test entitlement mapping. Distribution-rules model: grant config lives in points_distribution_rules; the mapping row carries no grant columns.
/// Callers recharge explicitly or drive grants via the admin API — no rule is created here; points_per_period retained for call-site stability. Returns the mapping ID.
pub async fn create_test_entitlement_mapping(
    pool: &PgPool,
    realm_id: &str,
    entitlement_name: &str,
    _points_per_period: i64,
) -> Uuid {
    let mapping_id = Uuid::now_v7();
    let external_product_id = format!("prod_test_{}", entitlement_name);

    sqlx::query(
        "INSERT INTO provider_entitlement_mappings
            (id, realm_id, payment_provider, external_product_id, entitlement_key, enabled)
         VALUES ($1, $2, 'creem', $3, $4, true)",
    )
    .bind(mapping_id)
    .bind(realm_id)
    .bind(&external_product_id)
    .bind(mapping_id.to_string())
    .execute(pool)
    .await
    .expect("Failed to create entitlement mapping");

    mapping_id
}

/// Configures a test entitlement mapping points policy. In the distribution-rules model the policy lives on points_distribution_rules; the removed mapping columns no longer exist.
/// Retained (signature unchanged) for call-site stability; now only refreshes updated_at. Returns the mapping ID.
pub async fn configure_test_entitlement_points(
    pool: &PgPool,
    realm_id: &str,
    mapping_id: Uuid,
    _points_per_period: i64,
    _validity_days: i64,
) -> Uuid {
    sqlx::query(
        "UPDATE provider_entitlement_mappings
         SET updated_at = NOW()
         WHERE id = $1 AND realm_id = $2",
    )
    .bind(mapping_id)
    .bind(realm_id)
    .execute(pool)
    .await
    .expect("Failed to touch entitlement mapping");

    mapping_id
}

pub async fn create_test_subscription(
    pool: &PgPool,
    user_id: Uuid,
    mapping_id: Uuid,
    realm_id: &str,
) -> Uuid {
    let subscription_id = Uuid::now_v7();
    // subscription.bucket_id was removed (routing via distribution rules) so no bucket is bound; billing_type is NOT NULL (0011_pay_model).
    sqlx::query(
        "INSERT INTO subscription
            (id, realm_id, user_id, external_subscription_id, external_product_id, payment_provider,
             status, entitlement_key, current_period_start, current_period_end,
             cancel_at_period_end, created_at, updated_at, billing_type)
         VALUES ($1, $2, $3, $4, $5, 'creem', 'active', $6, NOW(), NOW() + INTERVAL '30 days',
                 false, NOW(), NOW(), 'recurring')",
    )
    .bind(subscription_id)
    .bind(realm_id)
    .bind(user_id)
    .bind(format!("ext-sub-{}", subscription_id))
    .bind("test_product_id")
    .bind(mapping_id.to_string())
    .execute(pool)
    .await
    .expect("Failed to create subscription");

    subscription_id
}

pub async fn create_test_api_key(pool: &PgPool, realm_id: &str, client_app_id: Uuid) -> String {
    let api_key_plaintext = ClientApiKeyService::generate_api_key();

    sqlx::query(
        "INSERT INTO client_app (id, realm_id, client_id, name, enabled)
         VALUES ($1, $2, $3, $4, true)
         ON CONFLICT (id) DO NOTHING",
    )
    .bind(client_app_id)
    .bind(realm_id)
    .bind(format!("client-{}", client_app_id))
    .bind("Test Client App")
    .execute(pool)
    .await
    .expect("Failed to create client app");

    crate::tests::helpers::points_helpers::attach_client_app_to_legacy_bucket(
        pool,
        realm_id,
        client_app_id,
    )
    .await;

    let api_key_hash = ClientApiKeyService::hash_api_key(&api_key_plaintext);

    let api_key_id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO client_api_keys (id, realm_id, api_key_hash, client_app_id, name, enabled, created_at, last_used_at)
         VALUES ($1, $2, $3, $4, $5, true, NOW(), NULL)",
    )
    .bind(api_key_id)
    .bind(realm_id)
    .bind(&api_key_hash)
    .bind(client_app_id)
    .bind("Test API Key")
    .execute(pool)
    .await
    .expect("Failed to create API key");

    let client_id = format!("client-{}", client_app_id);
    herald_test_support::helpers::grant_api_key_permissions(
        pool,
        realm_id,
        &client_id,
        &api_key_id.to_string(),
        &[
            ("billing", "view"),
            ("points", "view"),
            ("points", "manage"),
        ],
    )
    .await;

    api_key_plaintext
}

pub async fn create_test_client_app(pool: &PgPool, realm_id: &str) -> Uuid {
    let client_app_id = Uuid::now_v7();
    let client_id = format!("client-{}", Uuid::now_v7());

    sqlx::query(
        "INSERT INTO client_app (id, realm_id, client_id, name, enabled)
         VALUES ($1, $2, $3, $4, true)",
    )
    .bind(client_app_id)
    .bind(realm_id)
    .bind(&client_id)
    .bind("Test Client App")
    .execute(pool)
    .await
    .expect("Failed to create client app");

    crate::tests::helpers::points_helpers::attach_client_app_to_legacy_bucket(
        pool,
        realm_id,
        client_app_id,
    )
    .await;

    client_app_id
}
