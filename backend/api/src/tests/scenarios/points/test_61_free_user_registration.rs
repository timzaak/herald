// Free-user registration (US-FU-01): initial bonus, duplicate prevention, custom config, concurrency, invalid inputs.

use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use herald_core::domain::points::entities::{
    CreditSourceType, CreditType, QuotaEntitlementStatus, QuotaSourceType,
};
use serde_json::json;
use std::sync::Arc;
use test_context::test_context;
use tower::ServiceExt;

// US-FU-01
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_free_user_registration_grants_initial_bonus(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let realm_id = ctx._realm_id.clone();
    let registration_bonus: i64 = 1000;
    let free_periodic_amount: i64 = 50;

    // Free-periodic quota window (BE-D07): the grant is a points_quota_entitlements row, not a ledger row.
    println!("[Step 1] Set up realm default config");

    crate::tests::helpers::points_helpers::seed_realm_registration_rules(
        &ctx._app_state.pool,
        &realm_id,
        registration_bonus,
        Some(free_periodic_amount),
        86400, // daily window
        1,     // validity_days
    )
    .await;

    sqlx::query(
        r#"
        INSERT INTO realm_config (realm_id, config_type, config_key, config_value, enabled)
        VALUES ($1, 'registration', 'enabled', 'true', true)
        ON CONFLICT (realm_id, config_type, config_key)
        DO UPDATE SET config_value = EXCLUDED.config_value, enabled = EXCLUDED.enabled
        "#,
    )
    .bind(&realm_id)
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to enable registration");

    println!("[Step 1] ✓ Realm default config created");

    // Materialize the realm's registration-pool bucket so both the registration ledger grant and the free-periodic entitlement land there.
    crate::tests::helpers::points_helpers::ensure_test_bucket_for_realm(
        &ctx._app_state.pool,
        &realm_id,
    )
    .await;

    println!("[Step 2] New user registers");

    let email = "newuser@example.com";
    let password = "SecurePassword123!";
    let registration_payload = json!({
        "clientId": ctx._client_id,
        "email": email,
        "password": password,
        "turnstileToken": "dummy"
    });

    let registration_request = Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/register", realm_id))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "1.1.1.1")
        .body(Body::from(registration_payload.to_string()))
        .unwrap();

    let registration_response = app.clone().oneshot(registration_request).await.unwrap();
    assert_eq!(registration_response.status(), StatusCode::OK);

    let user_id: String = sqlx::query_scalar("SELECT id::text FROM account WHERE email = $1")
        .bind(email)
        .fetch_one(&ctx._app_state.pool)
        .await
        .expect("Failed to fetch user_id");
    let user_id = uuid::Uuid::parse_str(&user_id).expect("Invalid user ID");

    println!("[Step 2] ✓ User registered: {}", user_id);

    println!("[Step 3] Verify registration credit grant");

    let registration_ledgers =
        crate::tests::helpers::points_helpers::get_user_ledgers_by_credit_type(
            ctx,
            user_id,
            CreditType::RegistrationCredit,
        )
        .await;
    assert_eq!(
        registration_ledgers.len(),
        1,
        "registration_credit must be a single ledger row"
    );
    let reg_row = &registration_ledgers[0];
    assert_eq!(reg_row.granted_amount, registration_bonus);
    assert_eq!(reg_row.source_type, CreditSourceType::Registration);
    assert!(
        reg_row.expires_at.is_none(),
        "Registration credit should be permanent (expires_at = NULL)"
    );

    let transaction_type: String = sqlx::query_scalar(
        "SELECT type FROM points_transactions WHERE user_id = $1 AND type = 'registration_grant'",
    )
    .bind(user_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .expect("Registration transaction not found");

    assert_eq!(transaction_type, "registration_grant");

    let free_entitlements = crate::tests::helpers::points_helpers::get_user_quota_entitlements(
        ctx,
        user_id,
        CreditType::FreePeriodicCredit,
    )
    .await;
    assert_eq!(
        free_entitlements.len(),
        1,
        "free_periodic_credit must be a single quota entitlement"
    );
    let fp = &free_entitlements[0];
    assert_eq!(fp.status, QuotaEntitlementStatus::Active);
    assert_eq!(fp.source_type, QuotaSourceType::FreePeriodicGrant);
    assert_eq!(
        fp.quota_windows.first().map(|w| w.limit).unwrap_or(0),
        free_periodic_amount
    );

    let total_balance =
        crate::tests::helpers::points_helpers::get_derived_total_balance(ctx, user_id, &realm_id)
            .await;
    assert_eq!(total_balance, registration_bonus + free_periodic_amount);

    println!(
        "[Step 3] ✓ Registration credit verified: {} points ({} registration + {} periodic quota)",
        total_balance, registration_bonus, free_periodic_amount
    );
}

/// Registration completion must include every registration and free-periodic target.
#[test_context(TestContext)]
#[tokio::test]
async fn test_multi_wallet_grant_rule_registration_and_free_periodic_multi_account(
    ctx: &mut TestContext,
) {
    let user_id = crate::tests::scenarios::points::fixtures::create_test_user(
        &ctx.app_state.pool,
        &ctx._realm_id,
        &format!(
            "multi-wallet-registration-{}@example.com",
            uuid::Uuid::now_v7()
        ),
    )
    .await;
    let bucket_a =
        super::multi_wallet_grant_rule_scenarios::seed_bucket(ctx, &ctx._realm_id, true).await;
    let bucket_b =
        super::multi_wallet_grant_rule_scenarios::seed_bucket(ctx, &ctx._realm_id, true).await;
    super::multi_wallet_grant_rule_scenarios::seed_rule(
        ctx,
        &ctx._realm_id,
        None,
        bucket_a,
        &["registration"],
        "fixed",
        Some(20),
        true,
        0,
    )
    .await;
    super::multi_wallet_grant_rule_scenarios::seed_rule(
        ctx,
        &ctx._realm_id,
        None,
        bucket_b,
        &["free_periodic_grant"],
        "quota",
        None,
        true,
        1,
    )
    .await;
    ctx.app_state
        .registration_service
        .handle_user_registration(user_id, &ctx._realm_id)
        .await
        .expect("registration rule set executes atomically");
    let results: i64 = sqlx::query_scalar(
        "SELECT
           (SELECT COUNT(*) FROM points_credit_ledger WHERE user_id = $1)
         + (SELECT COUNT(*) FROM points_quota_entitlements WHERE user_id = $1)",
    )
    .bind(user_id)
    .fetch_one(&ctx.app_state.pool)
    .await
    .unwrap();
    assert_eq!(results, 2, "both registration rule families must execute");
}

// US-FU-01
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_free_user_registration_prevents_duplicate_bonuses(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let realm_id = ctx._realm_id.clone();
    let registration_bonus: i64 = 1000;
    let free_periodic_amount: i64 = 50;

    println!("[Step 1] Create user with registration bonus");

    crate::tests::helpers::points_helpers::seed_realm_registration_rules(
        &ctx._app_state.pool,
        &realm_id,
        registration_bonus,
        Some(free_periodic_amount),
        86400, // daily window
        1,     // validity_days
    )
    .await;

    sqlx::query(
        r#"
        INSERT INTO realm_config (realm_id, config_type, config_key, config_value, enabled)
        VALUES ($1, 'registration', 'enabled', 'true', true)
        ON CONFLICT (realm_id, config_type, config_key)
        DO UPDATE SET config_value = EXCLUDED.config_value, enabled = EXCLUDED.enabled
        "#,
    )
    .bind(&realm_id)
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to enable registration");

    crate::tests::helpers::points_helpers::ensure_test_bucket_for_realm(
        &ctx._app_state.pool,
        &realm_id,
    )
    .await;

    let email = "existinguser@example.com";
    let password = "SecurePassword123!";

    let registration_payload = json!({
        "clientId": ctx._client_id,
        "email": email,
        "password": password,
        "turnstileToken": "dummy"
    });

    let registration_request = Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/register", realm_id))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "1.1.1.1")
        .body(Body::from(registration_payload.to_string()))
        .unwrap();

    let registration_response = app.clone().oneshot(registration_request).await.unwrap();
    assert_eq!(registration_response.status(), StatusCode::OK);

    let user_id: String = sqlx::query_scalar("SELECT id::text FROM account WHERE email = $1")
        .bind(email)
        .fetch_one(&ctx._app_state.pool)
        .await
        .expect("Failed to fetch user_id");
    let user_id = uuid::Uuid::parse_str(&user_id).expect("Invalid user ID");

    let initial_balance =
        crate::tests::helpers::points_helpers::get_derived_total_balance(ctx, user_id, &realm_id)
            .await;
    assert_eq!(initial_balance, registration_bonus + free_periodic_amount);

    let initial_free_entitlements =
        crate::tests::helpers::points_helpers::get_user_quota_entitlements(
            ctx,
            user_id,
            CreditType::FreePeriodicCredit,
        )
        .await;
    assert_eq!(initial_free_entitlements.len(), 1);

    println!(
        "[Step 1] ✓ User created with registration bonus: {}",
        user_id
    );

    println!("[Step 2] Attempt duplicate registration");

    let duplicate_payload = json!({
        "clientId": ctx._client_id,
        "email": email,
        "password": "AnotherPassword123!",
        "turnstileToken": "dummy"
    });

    let duplicate_request = Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/register", realm_id))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "1.1.1.2")
        .body(Body::from(duplicate_payload.to_string()))
        .unwrap();

    let duplicate_response = app.clone().oneshot(duplicate_request).await.unwrap();

    assert_eq!(duplicate_response.status(), StatusCode::CONFLICT);

    let error_body = extract_error_body(duplicate_response).await;
    assert!(
        error_body.contains("Email already registered")
            || error_body.contains("already registered")
    );

    let final_balance =
        crate::tests::helpers::points_helpers::get_derived_total_balance(ctx, user_id, &realm_id)
            .await;
    assert_eq!(
        final_balance,
        registration_bonus + free_periodic_amount,
        "Balance should remain unchanged"
    );

    let final_free_entitlements =
        crate::tests::helpers::points_helpers::get_user_quota_entitlements(
            ctx,
            user_id,
            CreditType::FreePeriodicCredit,
        )
        .await;
    assert_eq!(
        final_free_entitlements.len(),
        1,
        "Free-periodic entitlement must stay idempotent"
    );

    let registration_credit_balance: i64 = sqlx::query_scalar(
        "SELECT CAST(COALESCE(SUM(granted_amount), 0) AS BIGINT) FROM points_credit_ledger WHERE user_id = $1 AND credit_type = 'registration_credit'"
    )
    .bind(user_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .unwrap_or(0);

    assert_eq!(
        registration_credit_balance, registration_bonus,
        "Registration credit should remain unchanged"
    );

    println!("[Step 2] ✓ Duplicate registration prevented, balance unchanged");
}

// US-FU-01
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_free_user_registration_periodic_points_disabled(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let realm_id = ctx._realm_id.clone();

    println!("[Step 1] Set up realm config with periodic points disabled");

    // Periodic-disabled: seed ONLY the registration rule — the event produces a registration_credit ledger row and zero periodic entitlements.
    crate::tests::helpers::points_helpers::seed_realm_registration_rules(
        &ctx._app_state.pool,
        &realm_id,
        1000,
        None, // no free_periodic_grant rule
        86400,
        1,
    )
    .await;

    sqlx::query(
        r#"
        INSERT INTO realm_config (realm_id, config_type, config_key, config_value, enabled)
        VALUES ($1, 'registration', 'enabled', 'true', true)
        ON CONFLICT (realm_id, config_type, config_key)
        DO UPDATE SET config_value = EXCLUDED.config_value, enabled = EXCLUDED.enabled
        "#,
    )
    .bind(&realm_id)
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to enable registration");

    println!("[Step 1] ✓ Realm config created with periodic points disabled");

    crate::tests::helpers::points_helpers::ensure_test_bucket_for_realm(
        &ctx._app_state.pool,
        &realm_id,
    )
    .await;

    println!("[Step 2] New user registers");

    let email = "nodailyuser@example.com";
    let password = "SecurePassword123!";

    let registration_payload = json!({
        "clientId": ctx._client_id,
        "email": email,
        "password": password,
        "turnstileToken": "dummy"
    });

    let registration_request = Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/register", realm_id))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "1.1.1.1")
        .body(Body::from(registration_payload.to_string()))
        .unwrap();

    let registration_response = app.clone().oneshot(registration_request).await.unwrap();
    assert_eq!(registration_response.status(), StatusCode::OK);

    let user_id: String = sqlx::query_scalar("SELECT id::text FROM account WHERE email = $1")
        .bind(email)
        .fetch_one(&ctx._app_state.pool)
        .await
        .expect("Failed to fetch user_id");
    let user_id = uuid::Uuid::parse_str(&user_id).expect("Invalid user ID");

    println!("[Step 2] ✓ User registered: {}", user_id);

    println!("[Step 3] Verify registration credit and no periodic grant");

    let registration_credit_amount: i64 = sqlx::query_scalar(
        "SELECT CAST(COALESCE(SUM(granted_amount), 0) AS BIGINT) FROM points_credit_ledger WHERE user_id = $1 AND credit_type = 'registration_credit'"
    )
    .bind(user_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .expect("Failed to fetch registration credit");

    assert_eq!(registration_credit_amount, 1000);

    let free_entitlements = crate::tests::helpers::points_helpers::get_user_quota_entitlements(
        ctx,
        user_id,
        CreditType::FreePeriodicCredit,
    )
    .await;
    assert!(
        free_entitlements.is_empty(),
        "No periodic quota entitlement should be granted when free_periodic_quota_windows is empty"
    );

    println!("[Step 3] ✓ Registration credit (1000) verified, no periodic quota entitlement");
}

// BE-D07: free-periodic grants are window-quota entitlements, registration credits remain ledger rows — these tests assert that split.
use herald_core::domain::points::GrantScheduler;

// US-FU-004
// First-period free-periodic grant is an active, immediately available quota entitlement (effective_from <= now).
#[test_context(TestContext)]
#[tokio::test]
async fn test_free_periodic_first_period_immediately_available(ctx: &mut TestContext) {
    let pool = &ctx._app_state.pool;
    let realm_id = ctx._realm_id.clone();
    let points_per_period: i64 = 50;

    crate::tests::helpers::points_helpers::ensure_test_bucket_for_realm(pool, &realm_id).await;

    crate::tests::helpers::points_helpers::seed_realm_registration_rules(
        pool,
        &realm_id,
        0, // no registration bonus -> no registration rule
        Some(points_per_period),
        86400, // daily window
        1,
    )
    .await;

    sqlx::query(
        r#"
        INSERT INTO realm_config (realm_id, config_type, config_key, config_value, enabled)
        VALUES ($1, 'registration', 'enabled', 'true', true)
        ON CONFLICT (realm_id, config_type, config_key)
        DO UPDATE SET config_value = EXCLUDED.config_value, enabled = EXCLUDED.enabled
        "#,
    )
    .bind(&realm_id)
    .execute(pool)
    .await
    .expect("Failed to enable registration");

    let app = ctx.create_unified_test_router();
    let email = format!("free-periodic-first-{}@test.com", uuid::Uuid::now_v7());
    let registration_payload = json!({
        "clientId": ctx._client_id,
        "email": email,
        "password": "SecurePassword123!",
        "turnstileToken": "dummy"
    });
    let registration_request = Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/register", realm_id))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "1.1.1.1")
        .body(Body::from(registration_payload.to_string()))
        .unwrap();
    let registration_response = app.clone().oneshot(registration_request).await.unwrap();
    assert_eq!(registration_response.status(), StatusCode::OK);

    let user_id_str: String = sqlx::query_scalar("SELECT id::text FROM account WHERE email = $1")
        .bind(&email)
        .fetch_one(pool)
        .await
        .expect("Failed to fetch registered user id");
    let user_id = uuid::Uuid::parse_str(&user_id_str).expect("Invalid user ID");

    let entitlements = crate::tests::helpers::points_helpers::get_user_quota_entitlements(
        ctx,
        user_id,
        CreditType::FreePeriodicCredit,
    )
    .await;
    assert_eq!(
        entitlements.len(),
        1,
        "free_periodic_credit must be granted as a single quota entitlement"
    );
    let entitlement = &entitlements[0];
    assert_eq!(entitlement.status, QuotaEntitlementStatus::Active);
    assert_eq!(entitlement.source_type, QuotaSourceType::FreePeriodicGrant);
    assert!(
        entitlement.effective_from <= chrono::Utc::now(),
        "first-period entitlement must be effective immediately"
    );

    let free_periodic_ledgers =
        crate::tests::helpers::points_helpers::get_user_ledgers_by_credit_type(
            ctx,
            user_id,
            CreditType::FreePeriodicCredit,
        )
        .await;
    assert!(
        free_periodic_ledgers.is_empty(),
        "free_periodic_credit must NOT be written to points_credit_ledger"
    );

    crate::tests::helpers::points_helpers::assert_derived_balance(
        ctx,
        user_id,
        &realm_id,
        CreditType::FreePeriodicCredit,
        points_per_period,
    )
    .await;
}

// US-FU-001 + US-FU-002
// Registration bonus and free_periodic first period are TWO DIFFERENT sources (ledger vs quota entitlement) — they must not substitute for each other.
#[test_context(TestContext)]
#[tokio::test]
async fn test_registration_credit_and_free_periodic_two_distinct_sources(ctx: &mut TestContext) {
    let pool = &ctx._app_state.pool;
    let realm_id = ctx._realm_id.clone();
    let registration_bonus: i64 = 1000;
    let free_periodic_amount: i64 = 50;

    crate::tests::helpers::points_helpers::seed_realm_registration_rules(
        pool,
        &realm_id,
        registration_bonus,
        Some(free_periodic_amount),
        86400, // daily window
        1,
    )
    .await;

    sqlx::query(
        r#"
        INSERT INTO realm_config (realm_id, config_type, config_key, config_value, enabled)
        VALUES ($1, 'registration', 'enabled', 'true', true)
        ON CONFLICT (realm_id, config_type, config_key)
        DO UPDATE SET config_value = EXCLUDED.config_value, enabled = EXCLUDED.enabled
        "#,
    )
    .bind(&realm_id)
    .execute(pool)
    .await
    .expect("Failed to enable registration");

    crate::tests::helpers::points_helpers::ensure_test_bucket_for_realm(pool, &realm_id).await;

    let app = ctx.create_unified_test_router();
    let email = format!("two-sources-{}@test.com", uuid::Uuid::now_v7());
    let registration_payload = json!({
        "clientId": ctx._client_id,
        "email": email,
        "password": "SecurePassword123!",
        "turnstileToken": "dummy"
    });
    let registration_request = Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/register", realm_id))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "1.1.1.1")
        .body(Body::from(registration_payload.to_string()))
        .unwrap();
    let registration_response = app.clone().oneshot(registration_request).await.unwrap();
    assert_eq!(registration_response.status(), StatusCode::OK);

    let user_id_str: String = sqlx::query_scalar("SELECT id::text FROM account WHERE email = $1")
        .bind(&email)
        .fetch_one(pool)
        .await
        .expect("Failed to fetch registered user id");
    let user_id = uuid::Uuid::parse_str(&user_id_str).expect("Invalid user ID");

    let registration_ledgers =
        crate::tests::helpers::points_helpers::get_user_ledgers_by_credit_type(
            ctx,
            user_id,
            CreditType::RegistrationCredit,
        )
        .await;
    let free_periodic_entitlements =
        crate::tests::helpers::points_helpers::get_user_quota_entitlements(
            ctx,
            user_id,
            CreditType::FreePeriodicCredit,
        )
        .await;

    assert!(
        !registration_ledgers.is_empty(),
        "A10 violation: registration_credit ledger row missing"
    );
    assert!(
        !free_periodic_entitlements.is_empty(),
        "A10 violation: free_periodic_credit quota entitlement missing"
    );

    let reg_row = &registration_ledgers[0];
    let fp_row = &free_periodic_entitlements[0];
    assert_eq!(
        reg_row.source_type,
        CreditSourceType::Registration,
        "registration_credit row must carry source_type=Registration"
    );
    assert_eq!(
        fp_row.source_type,
        QuotaSourceType::FreePeriodicGrant,
        "free_periodic entitlement must carry source_type=FreePeriodicGrant"
    );
    assert_ne!(
        reg_row.credit_type, fp_row.credit_type,
        "the two sources must have different credit_types"
    );
    assert_eq!(
        reg_row.granted_amount, registration_bonus,
        "registration credit amount must be the configured bonus"
    );
    assert_eq!(
        fp_row.quota_windows.first().map(|w| w.limit).unwrap_or(0),
        free_periodic_amount,
        "free_periodic amount must be the configured per-period amount"
    );

    crate::tests::helpers::points_helpers::assert_derived_balance(
        ctx,
        user_id,
        &realm_id,
        CreditType::RegistrationCredit,
        registration_bonus,
    )
    .await;
    crate::tests::helpers::points_helpers::assert_derived_balance(
        ctx,
        user_id,
        &realm_id,
        CreditType::FreePeriodicCredit,
        free_periodic_amount,
    )
    .await;
    let total =
        crate::tests::helpers::points_helpers::get_derived_total_balance(ctx, user_id, &realm_id)
            .await;
    assert_eq!(
        total,
        registration_bonus + free_periodic_amount,
        "derived total balance must be the SUM of the two distinct sources"
    );
}

// US-FU-004
// A future-effective_from entitlement is active but contributes zero window availability until the boundary; moving effective_from to the past makes it available.
#[test_context(TestContext)]
#[tokio::test]
async fn test_free_periodic_pre_grant_lead_time_effective_at_future(ctx: &mut TestContext) {
    let pool = &ctx._app_state.pool;
    let realm_id = ctx._realm_id.clone();
    let points_per_period: i64 = 30;

    crate::tests::helpers::points_helpers::ensure_test_bucket_for_realm(pool, &realm_id).await;

    crate::tests::helpers::points_helpers::seed_realm_registration_rules(
        pool,
        &realm_id,
        0, // no registration bonus
        Some(points_per_period),
        2_592_000, // monthly window
        1,
    )
    .await;

    sqlx::query(
        r#"
        INSERT INTO realm_config (realm_id, config_type, config_key, config_value, enabled)
        VALUES ($1, 'registration', 'enabled', 'true', true)
        ON CONFLICT (realm_id, config_type, config_key)
        DO UPDATE SET config_value = EXCLUDED.config_value, enabled = EXCLUDED.enabled
        "#,
    )
    .bind(&realm_id)
    .execute(pool)
    .await
    .expect("Failed to enable registration");

    let app = ctx.create_unified_test_router();
    let email = format!("pre-grant-{}@test.com", uuid::Uuid::now_v7());
    let registration_payload = json!({
        "clientId": ctx._client_id,
        "email": email,
        "password": "SecurePassword123!",
        "turnstileToken": "dummy"
    });
    let registration_request = Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/register", realm_id))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "1.1.1.1")
        .body(Body::from(registration_payload.to_string()))
        .unwrap();
    let registration_response = app.clone().oneshot(registration_request).await.unwrap();
    assert_eq!(registration_response.status(), StatusCode::OK);

    let user_id_str: String = sqlx::query_scalar("SELECT id::text FROM account WHERE email = $1")
        .bind(&email)
        .fetch_one(pool)
        .await
        .expect("Failed to fetch registered user id");
    let user_id = uuid::Uuid::parse_str(&user_id_str).expect("Invalid user ID");

    let entitlements = crate::tests::helpers::points_helpers::get_user_quota_entitlements(
        ctx,
        user_id,
        CreditType::FreePeriodicCredit,
    )
    .await;
    assert_eq!(entitlements.len(), 1);
    let entitlement_id = entitlements[0].id;
    let bucket_id =
        crate::tests::helpers::points_helpers::ensure_test_bucket_for_realm(pool, &realm_id).await;

    let now = chrono::Utc::now();
    let future = now + chrono::Duration::hours(2);
    sqlx::query(
        "UPDATE points_quota_entitlements SET effective_from = $1, updated_at = NOW() WHERE id = $2",
    )
    .bind(future)
    .bind(entitlement_id)
    .execute(pool)
    .await
    .expect("Failed to move entitlement effective_from to the future");

    let entitlements_after = crate::tests::helpers::points_helpers::get_user_quota_entitlements(
        ctx,
        user_id,
        CreditType::FreePeriodicCredit,
    )
    .await;
    assert_eq!(entitlements_after[0].status, QuotaEntitlementStatus::Active);
    assert!(entitlements_after[0].effective_from > now);

    assert_eq!(
        crate::tests::helpers::points_helpers::count_all_quota_entitlements(
            ctx,
            &realm_id,
            user_id,
            bucket_id,
            CreditType::FreePeriodicCredit,
        )
        .await,
        1
    );
    assert_eq!(
        crate::tests::helpers::points_helpers::count_active_quota_entitlements(
            ctx,
            &realm_id,
            user_id,
            bucket_id,
            CreditType::FreePeriodicCredit,
        )
        .await,
        0,
        "future-effective entitlement must not count as active"
    );

    crate::tests::helpers::points_helpers::assert_derived_balance(
        ctx,
        user_id,
        &realm_id,
        CreditType::FreePeriodicCredit,
        0,
    )
    .await;

    sqlx::query(
        "UPDATE points_quota_entitlements SET effective_from = $1, updated_at = NOW() WHERE id = $2",
    )
    .bind(now - chrono::Duration::seconds(1))
    .bind(entitlement_id)
    .execute(pool)
    .await
    .expect("Failed to move entitlement effective_from to the past");

    assert_eq!(
        crate::tests::helpers::points_helpers::count_active_quota_entitlements(
            ctx,
            &realm_id,
            user_id,
            bucket_id,
            CreditType::FreePeriodicCredit,
        )
        .await,
        1
    );
    crate::tests::helpers::points_helpers::assert_derived_balance(
        ctx,
        user_id,
        &realm_id,
        CreditType::FreePeriodicCredit,
        points_per_period,
    )
    .await;
}

// US-FU-004
// Under the window model the free-periodic entitlement is ongoing (effective_until=NULL); the scheduler sweeps any entitlement whose effective_until has passed.
#[test_context(TestContext)]
#[tokio::test]
async fn test_free_periodic_expires_anchored_to_grant_time(ctx: &mut TestContext) {
    let pool = &ctx._app_state.pool;
    let realm_id = ctx._realm_id.clone();
    let points_per_period: i64 = 40;

    crate::tests::helpers::points_helpers::ensure_test_bucket_for_realm(pool, &realm_id).await;

    crate::tests::helpers::points_helpers::seed_realm_registration_rules(
        pool,
        &realm_id,
        0, // no registration bonus
        Some(points_per_period),
        86400, // daily window
        1,
    )
    .await;

    sqlx::query(
        r#"
        INSERT INTO realm_config (realm_id, config_type, config_key, config_value, enabled)
        VALUES ($1, 'registration', 'enabled', 'true', true)
        ON CONFLICT (realm_id, config_type, config_key)
        DO UPDATE SET config_value = EXCLUDED.config_value, enabled = EXCLUDED.enabled
        "#,
    )
    .bind(&realm_id)
    .execute(pool)
    .await
    .expect("Failed to enable registration");

    let app = ctx.create_unified_test_router();
    let email = format!("expires-anchor-{}@test.com", uuid::Uuid::now_v7());
    let registration_payload = json!({
        "clientId": ctx._client_id,
        "email": email,
        "password": "SecurePassword123!",
        "turnstileToken": "dummy"
    });
    let registration_request = Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/register", realm_id))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "1.1.1.1")
        .body(Body::from(registration_payload.to_string()))
        .unwrap();
    let registration_response = app.clone().oneshot(registration_request).await.unwrap();
    assert_eq!(registration_response.status(), StatusCode::OK);

    let user_id_str: String = sqlx::query_scalar("SELECT id::text FROM account WHERE email = $1")
        .bind(&email)
        .fetch_one(pool)
        .await
        .expect("Failed to fetch registered user id");
    let user_id = uuid::Uuid::parse_str(&user_id_str).expect("Invalid user ID");

    let free_entitlements = crate::tests::helpers::points_helpers::get_user_quota_entitlements(
        ctx,
        user_id,
        CreditType::FreePeriodicCredit,
    )
    .await;
    assert_eq!(free_entitlements.len(), 1);
    assert!(
        free_entitlements[0].effective_until.is_none(),
        "free_periodic entitlement must be ongoing (effective_until = NULL)"
    );

    let bucket_id =
        crate::tests::helpers::points_helpers::ensure_test_bucket_for_realm(pool, &realm_id).await;
    let past = chrono::Utc::now() - chrono::Duration::hours(1);
    let expired_id = crate::tests::helpers::points_helpers::grant_quota_entitlement_for_test(
        ctx,
        &realm_id,
        user_id,
        bucket_id,
        CreditType::FreePeriodicCredit,
        QuotaSourceType::FreePeriodicGrant,
        "future-expired",
        &[(86400, 10, "day")],
        past,
        Some(past),
    )
    .await;

    let scheduler = GrantScheduler::new(
        Arc::clone(&ctx._app_state.points_repository),
        Arc::clone(&ctx._app_state.points_service),
    );
    let summary = scheduler
        .expire_quota_entitlements()
        .await
        .expect("GrantScheduler::expire_quota_entitlements failed");
    assert!(
        summary.processed >= 1,
        "expected the scheduler to expire the lapsed entitlement; got summary {:?}",
        summary
    );

    let expired = crate::tests::helpers::points_helpers::get_user_quota_entitlements(
        ctx,
        user_id,
        CreditType::FreePeriodicCredit,
    )
    .await
    .into_iter()
    .find(|e| e.id == expired_id)
    .expect("expired entitlement row not found");
    assert_eq!(
        expired.status,
        QuotaEntitlementStatus::Expired,
        "scheduler must mark lapsed effective_until rows as expired"
    );

    let ongoing = crate::tests::helpers::points_helpers::get_user_quota_entitlements(
        ctx,
        user_id,
        CreditType::FreePeriodicCredit,
    )
    .await
    .into_iter()
    .find(|e| e.id == free_entitlements[0].id)
    .expect("ongoing entitlement row not found");
    assert_eq!(ongoing.status, QuotaEntitlementStatus::Active);
}

async fn extract_error_body(response: axum::response::Response) -> String {
    let body_bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    String::from_utf8(body_bytes.to_vec())
        .unwrap_or_else(|_| "Unable to extract error body".to_string())
}
