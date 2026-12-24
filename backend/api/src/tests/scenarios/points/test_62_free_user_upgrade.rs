// Free user upgrade (US-FU-03: upgrade preserves registration credits).
// Window-quota model: registration_credit stays a ledger row; FreePeriodic/SubscriptionCredit live in points_quota_entitlements;
// upgrading to paid revokes the free-periodic entitlement; cancelling/downgrading revokes the subscription entitlement.

use crate::tests::helpers::points_helpers::{
    assert_derived_balance, ensure_test_bucket_for_realm, get_derived_total_balance,
    get_total_quota_limit_by_type, get_user_quota_entitlements,
};
use crate::tests::helpers::webhook_helpers::{
    build_creem_subscription_canceled_with_entitlement, build_subscription_paid_event,
    generate_test_event_id, send_webhook_with_signature,
};
use crate::tests::scenarios::points::fixtures::{
    configure_test_entitlement_points, create_test_entitlement_mapping,
};
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use chrono::Utc;
use herald_core::domain::points::entities::{CreditType, QuotaEntitlementStatus};
use serde_json::json;
use test_context::test_context;
use tower::ServiceExt;

// US-FU-03
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_free_user_upgrade_preserves_registration_credits(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    println!("[Step 1] Set up realm config and create free user");

    crate::tests::helpers::points_helpers::seed_realm_registration_rules(
        &ctx._app_state.pool,
        &ctx._realm_id,
        1000,
        Some(50),
        86_400, // daily window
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
    .bind(&ctx._realm_id)
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to enable registration");

    let bucket_id = ensure_test_bucket_for_realm(&ctx._app_state.pool, &ctx._realm_id).await;

    let email = "upgrade_user@example.com";
    let password = "SecurePassword123!";

    let registration_payload = json!({
        "clientId": ctx._client_id,
        "email": email,
        "password": password,
        "turnstileToken": "dummy"
    });

    let registration_request = Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/register", ctx._realm_id))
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

    println!("[Step 1] ✓ Free user created: {}", user_id);

    assert_derived_balance(
        ctx,
        user_id,
        &ctx._realm_id,
        CreditType::RegistrationCredit,
        1000,
    )
    .await;

    let free_periodic_limit =
        get_total_quota_limit_by_type(ctx, user_id, CreditType::FreePeriodicCredit).await;
    assert_eq!(
        free_periodic_limit, 50,
        "Free-periodic quota entitlement should be active with limit 50"
    );

    let total_balance_before = get_derived_total_balance(ctx, user_id, &ctx._realm_id).await;
    assert_eq!(
        total_balance_before, 1050,
        "Total balance should be 1050 (1000 registration + 50 free-periodic quota)"
    );

    println!(
        "[Step 1] ✓ Verified initial state: 1000 registration + 50 free-periodic quota = 1050 total"
    );

    println!("[Step 2] User upgrades to pro-monthly entitlement");

    let mapping_id =
        create_test_entitlement_mapping(&ctx._app_state.pool, &ctx._realm_id, "pro-monthly", 1000)
            .await;
    let _mapping_config_id = configure_test_entitlement_points(
        &ctx._app_state.pool,
        &ctx._realm_id,
        mapping_id,
        1000,
        30,
    )
    .await;

    // The price-aware resolver keys off (provider, product, price): build_subscription_paid_event emits prod_test_monthly but the mapping registers prod_test_pro-monthly — add a generic prod_test_monthly mapping on the same entitlement_key.
    // Grant config (1000 quota / 30-day window) is a subscription_renewal rule on this mapping; initial activation grants nothing by design — the webhook is driven as a renewal.
    let generic_mapping_id = uuid::Uuid::now_v7();
    sqlx::query(
        "INSERT INTO provider_entitlement_mappings
            (id, realm_id, payment_provider, external_product_id, entitlement_key,
             billing_type, enabled, created_at, updated_at)
         VALUES ($1, $2, 'creem', 'prod_test_monthly', $3, 'recurring', true, NOW(), NOW())
         ON CONFLICT DO NOTHING",
    )
    .bind(generic_mapping_id)
    .bind(&ctx._realm_id)
    .bind(mapping_id.to_string())
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to create generic entitlement mapping for paid webhook");

    let generic_rule_id = uuid::Uuid::now_v7();
    sqlx::query(
        "INSERT INTO points_distribution_rules
            (id, realm_id, owner_type, entitlement_mapping_id, bucket_id,
             trigger_sources, grant_mode, validity_days, quota_windows,
             enabled, display_order)
         VALUES ($1, $2, 'entitlement_mapping', $3, $4, $5, 'quota', 0, $6, true, 0)",
    )
    .bind(generic_rule_id)
    .bind(&ctx._realm_id)
    .bind(generic_mapping_id)
    .bind(bucket_id)
    .bind(&["subscription_renewal"][..])
    .bind(json!([{"windowSeconds": 2_592_000, "limit": 1000, "key": "period"}]))
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to seed generic mapping subscription_renewal quota rule");

    ctx.with_creem_config(
        &ctx._realm_id,
        Some("test_api_key"),
        Some("test_webhook_secret"),
        Some(30),
    )
    .await;

    let event_id = generate_test_event_id();
    let event = build_subscription_paid_event(
        event_id.clone(),
        user_id,
        mapping_id,
        true, // renewal — the grant-bearing subscription.paid route
        &ctx._realm_id,
    );

    let webhook_response =
        send_webhook_with_signature(&app, &ctx._realm_id, event, "test_webhook_secret").await;
    assert_eq!(
        webhook_response.status(),
        StatusCode::OK,
        "Webhook should succeed"
    );

    println!("[Step 2] ✓ Subscription created via webhook");

    let free_source_id = format!("registration:{}", user_id);
    ctx._app_state
        .subscription_service
        .revoke_quota_entitlement(
            &ctx._realm_id,
            user_id,
            bucket_id,
            CreditType::FreePeriodicCredit,
            &free_source_id,
            Utc::now(),
        )
        .await
        .expect("Failed to revoke free-periodic quota entitlement");

    println!("[Step 2] ✓ Free-periodic quota entitlement revoked (upgrade path)");

    println!("[Step 3] Verify upgrade results");

    assert_derived_balance(
        ctx,
        user_id,
        &ctx._realm_id,
        CreditType::RegistrationCredit,
        1000,
    )
    .await;

    let free_periodic_limit_after =
        get_total_quota_limit_by_type(ctx, user_id, CreditType::FreePeriodicCredit).await;
    assert_eq!(
        free_periodic_limit_after, 0,
        "Free-periodic quota entitlement should be revoked (active limit 0)"
    );

    let free_entitlements =
        get_user_quota_entitlements(ctx, user_id, CreditType::FreePeriodicCredit).await;
    assert!(
        free_entitlements
            .iter()
            .any(|e| e.status == QuotaEntitlementStatus::Revoked),
        "At least one free-periodic entitlement should be revoked after upgrade"
    );

    let subscription_limit =
        get_total_quota_limit_by_type(ctx, user_id, CreditType::SubscriptionCredit).await;
    assert_eq!(
        subscription_limit, 1000,
        "Subscription quota entitlement should be active with limit 1000"
    );

    let total_balance_after = get_derived_total_balance(ctx, user_id, &ctx._realm_id).await;
    assert_eq!(
        total_balance_after, 2000,
        "Total balance should be 2000 (1000 registration + 1000 subscription)"
    );

    println!(
        "[Step 3] ✓ Registration credit preserved, free-periodic quota revoked, subscription quota active, total balance updated"
    );
}

#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_free_user_downgrade_from_paid(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    println!("[Step 1] Create paid user with subscription");

    crate::tests::helpers::points_helpers::seed_realm_registration_rules(
        &ctx._app_state.pool,
        &ctx._realm_id,
        1000,
        Some(50),
        86_400, // daily window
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
    .bind(&ctx._realm_id)
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to enable registration");

    let bucket_id = ensure_test_bucket_for_realm(&ctx._app_state.pool, &ctx._realm_id).await;

    let email = "downgrade_user@example.com";
    let password = "SecurePassword123!";

    let registration_payload = json!({
        "clientId": ctx._client_id,
        "email": email,
        "password": password,
        "turnstileToken": "dummy"
    });

    let registration_request = Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/register", ctx._realm_id))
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

    let mapping_id =
        create_test_entitlement_mapping(&ctx._app_state.pool, &ctx._realm_id, "pro-monthly", 1000)
            .await;
    let _mapping_config_id = configure_test_entitlement_points(
        &ctx._app_state.pool,
        &ctx._realm_id,
        mapping_id,
        1000,
        30,
    )
    .await;

    // Additional prod_test_monthly mapping so the cancel webhook resolves entitlement_key; grant config is a subscription_renewal quota rule (driven as a renewal, per the upgrade scenario).
    let generic_mapping_id = uuid::Uuid::now_v7();
    sqlx::query(
        "INSERT INTO provider_entitlement_mappings
            (id, realm_id, payment_provider, external_product_id, entitlement_key,
             billing_type, enabled, created_at, updated_at)
         VALUES ($1, $2, 'creem', 'prod_test_monthly', $3, 'recurring', true, NOW(), NOW())
         ON CONFLICT DO NOTHING",
    )
    .bind(generic_mapping_id)
    .bind(&ctx._realm_id)
    .bind(mapping_id.to_string())
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to create generic entitlement mapping for cancel webhook");

    let generic_rule_id = uuid::Uuid::now_v7();
    sqlx::query(
        "INSERT INTO points_distribution_rules
            (id, realm_id, owner_type, entitlement_mapping_id, bucket_id,
             trigger_sources, grant_mode, validity_days, quota_windows,
             enabled, display_order)
         VALUES ($1, $2, 'entitlement_mapping', $3, $4, $5, 'quota', 0, $6, true, 0)",
    )
    .bind(generic_rule_id)
    .bind(&ctx._realm_id)
    .bind(generic_mapping_id)
    .bind(bucket_id)
    .bind(&["subscription_renewal"][..])
    .bind(json!([{"windowSeconds": 2_592_000, "limit": 1000, "key": "period"}]))
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to seed generic mapping subscription_renewal quota rule");

    ctx.with_creem_config(
        &ctx._realm_id,
        Some("test_api_key"),
        Some("test_webhook_secret"),
        Some(30),
    )
    .await;

    let event_id = generate_test_event_id();
    let external_subscription_id = format!("sub_{}", event_id);
    let event = build_subscription_paid_event(
        event_id.clone(),
        user_id,
        mapping_id,
        true, // renewal — the grant-bearing subscription.paid route
        &ctx._realm_id,
    );

    let webhook_response =
        send_webhook_with_signature(&app, &ctx._realm_id, event, "test_webhook_secret").await;
    assert_eq!(
        webhook_response.status(),
        StatusCode::OK,
        "Webhook should succeed"
    );

    let free_source_id = format!("registration:{}", user_id);
    ctx._app_state
        .subscription_service
        .revoke_quota_entitlement(
            &ctx._realm_id,
            user_id,
            bucket_id,
            CreditType::FreePeriodicCredit,
            &free_source_id,
            Utc::now(),
        )
        .await
        .expect("Failed to revoke free-periodic quota entitlement");

    let subscription_limit =
        get_total_quota_limit_by_type(ctx, user_id, CreditType::SubscriptionCredit).await;

    assert_eq!(
        subscription_limit, 1000,
        "User should have 1000 subscription quota limit"
    );

    println!("[Step 1] ✓ Paid user created with 1000 subscription quota");

    println!("[Step 2] Cancel subscription via webhook");

    let cancel_event_id = generate_test_event_id();
    let cancel_event = build_creem_subscription_canceled_with_entitlement(
        &cancel_event_id,
        &mapping_id.to_string(),
        &ctx._realm_id,
        user_id,
        &external_subscription_id,
        "prod_test_monthly",
        false, // immediate cancel
    );

    let cancel_response =
        send_webhook_with_signature(&app, &ctx._realm_id, cancel_event, "test_webhook_secret")
            .await;
    assert_eq!(
        cancel_response.status(),
        StatusCode::OK,
        "Cancel webhook should succeed"
    );

    println!("[Step 2] ✓ Subscription cancelled via webhook");

    println!("[Step 3] Verify downgrade results");

    assert_derived_balance(
        ctx,
        user_id,
        &ctx._realm_id,
        CreditType::RegistrationCredit,
        1000,
    )
    .await;

    let subscription_limit_after =
        get_total_quota_limit_by_type(ctx, user_id, CreditType::SubscriptionCredit).await;

    assert_eq!(
        subscription_limit_after, 0,
        "Subscription quota entitlement should be revoked"
    );

    let subscription_entitlements =
        get_user_quota_entitlements(ctx, user_id, CreditType::SubscriptionCredit).await;
    assert!(
        subscription_entitlements
            .iter()
            .any(|e| e.status == QuotaEntitlementStatus::Revoked),
        "At least one subscription entitlement should be revoked after cancellation"
    );

    let total_balance_after = get_derived_total_balance(ctx, user_id, &ctx._realm_id).await;
    assert_eq!(
        total_balance_after, 1000,
        "Total balance should be 1000 (registration only)"
    );

    println!("[Step 3] ✓ Downgrade verified: registration preserved, subscription quota revoked");
}
