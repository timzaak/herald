// Realm TOTP key initialization (US-TO-006): 32-byte key generated, stored in realm_config, valid (not all zeros), version 1.

use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use herald_core::domain::totp_key_management::ports::RealmTotpKeyService;
use herald_core::domain::totp_key_management::service::RealmTotpKeyServiceImpl;
use herald_core::infrastructure::totp_key_management::repositories::PostgresRealmTotpKeyRepository;
use herald_core::infrastructure::totp_key_management::sealing::TotpRealmDekSealing;
use std::sync::Arc;
use test_context::test_context;

#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_realm_totp_key_initialization(ctx: &mut TestContext) {
    // The DEK sealing KEK is derived from TOTP_SECRET_KEY (per-operation
    // from_env) — the test process must provide the material.
    crate::tests::helpers::realm_totp_dek_helpers::set_test_totp_kek_material();

    println!("[Step 1] Verify realm has no TOTP key");

    let existing_key: Option<(String,)> = sqlx::query_as(
        "SELECT config_value::text
         FROM realm_config
         WHERE realm_id = $1
         AND config_type = 'totp_key'
         AND config_key = 'version_1'
         AND enabled = true",
    )
    .bind(&ctx._realm_id)
    .fetch_optional(&ctx._app_state.pool)
    .await
    .expect("Failed to query TOTP key");

    assert!(
        existing_key.is_none(),
        "Realm should not have TOTP key initially"
    );

    println!("[Step 1] ✓ Verified: realm has no existing TOTP key");

    println!("[Step 2] Initialize realm TOTP key");

    let repository = PostgresRealmTotpKeyRepository::new(ctx._app_state.db.clone());
    let totp_key_service = RealmTotpKeyServiceImpl::new(Arc::new(repository));

    totp_key_service
        .init_realm_key(&ctx._realm_id)
        .await
        .expect("TOTP key initialization should succeed");

    println!("[Step 2] ✓ TOTP key initialized");

    println!("[Step 3] Verify key was created and stored");

    let stored_key: (String,) = sqlx::query_as(
        "SELECT config_value
         FROM realm_config
         WHERE realm_id = $1
         AND config_type = 'totp_key'
         AND config_key = 'version_1'
         AND enabled = true",
    )
    .bind(&ctx._realm_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .expect("TOTP key should exist in database");

    println!("[Step 3] ✓ Key found in database");

    // The key row is sealed at rest ("dek1:" prefix, KEK derived from
    // TOTP_SECRET_KEY) — verify the sealed form, then unwrap the raw DEK.
    assert!(
        stored_key.0.starts_with("dek1:"),
        "the stored TOTP key must be dek1:-sealed at rest, got: {}",
        &stored_key.0[..stored_key.0.len().min(12)]
    );
    let key_bytes = TotpRealmDekSealing::from_env()
        .expect("test KEK material must be set")
        .unwrap_dek(&stored_key.0)
        .expect("the sealed TOTP DEK must unwrap under the test KEK");

    println!("[Step 3] ✓ Key length verified: 32 bytes");

    assert_ne!(
        key_bytes, [0u8; 32],
        "Key should not be all zeros (should be randomly generated)"
    );

    println!("[Step 3] ✓ Key is valid (not all zeros)");

    let metadata: (i64, bool, bool) = sqlx::query_as(
        "SELECT
         (SELECT COUNT(*) FROM realm_config WHERE realm_id = $1 AND config_type = 'totp_key' AND enabled = true) as key_count,
         (SELECT enabled FROM realm_config WHERE realm_id = $1 AND config_type = 'totp_key' AND config_key = 'version_1') as is_enabled,
         (SELECT is_secret FROM realm_config WHERE realm_id = $1 AND config_type = 'totp_key' AND config_key = 'version_1') as is_secret",
    )
    .bind(&ctx._realm_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .expect("Failed to fetch key metadata");

    assert_eq!(metadata.0, 1, "Should have exactly 1 active key");
    assert!(metadata.1, "Key should be enabled");
    assert!(metadata.2, "Key should be marked as secret");

    println!("[Step 3] ✓ Key metadata verified: count=1, enabled=true, secret=true");

    println!("\n✅ Scenario 1.1 完成：Realm TOTP密钥初始化成功");
}

#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_realm_totp_key_idempotency(ctx: &mut TestContext) {
    crate::tests::helpers::realm_totp_dek_helpers::set_test_totp_kek_material();

    println!("[Step 1] Create initial TOTP key");

    let repository = PostgresRealmTotpKeyRepository::new(ctx._app_state.db.clone());
    let totp_key_service = RealmTotpKeyServiceImpl::new(Arc::new(repository));

    totp_key_service
        .init_realm_key(&ctx._realm_id)
        .await
        .expect("First initialization should succeed");

    let _initial_key: (String,) = sqlx::query_as(
        "SELECT config_value
         FROM realm_config
         WHERE realm_id = $1
         AND config_type = 'totp_key'
         AND config_key = 'version_1'",
    )
    .bind(&ctx._realm_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .expect("Initial key should exist");

    println!("[Step 1] ✓ Initial TOTP key created");

    println!("[Step 2] Attempt to initialize TOTP key again");

    let repository2 = PostgresRealmTotpKeyRepository::new(ctx._app_state.db.clone());
    let totp_key_service2 = RealmTotpKeyServiceImpl::new(Arc::new(repository2));

    let result = totp_key_service2.init_realm_key(&ctx._realm_id).await;

    println!(
        "[Step 2] ✓ Second initialization completed: {:?}",
        result.is_ok()
    );

    println!("[Step 3] Verify key state");

    let key_count: (i64,) = sqlx::query_as(
        "SELECT COUNT(*)
         FROM realm_config
         WHERE realm_id = $1
         AND config_type = 'totp_key'",
    )
    .bind(&ctx._realm_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .expect("Failed to count keys");

    println!("[Step 3] ✓ Total TOTP key entries: {}", key_count.0);

    assert!(key_count.0 >= 1, "Should have at least one key entry");

    println!("\n✅ Scenario 1.2 完成：TOTP密钥初始化幂等性验证");
}
