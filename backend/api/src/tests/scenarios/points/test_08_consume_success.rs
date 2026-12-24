// Points Test 8: third-party consume success (US-PU-01). POST /api/ext/points/{realmId}/consume: transactionId, amount=-100, balanceAfter, DB + totals updated.

use crate::tests::helpers::points_helpers::{
    assert_derived_balance, create_credit_ledger_entry_with_effective_at,
};
use crate::tests::scenarios::points::fixtures::*;
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use herald_core::domain::points::entities::{CreditSourceType, CreditType};
use serde_json::json;
use test_context::test_context;
use tower::ServiceExt;
use uuid::Uuid;

#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_consume_points_success(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    println!("[Step 1] Create test user and API Key");

    let user_id = create_test_user(&ctx._app_state.pool, &ctx._realm_id, "user8@example.com").await;
    let initial_balance = 5000;

    let wallet_id = create_test_points_wallet(&ctx._app_state.pool, user_id, initial_balance).await;

    let client_app_id = create_test_client_app(&ctx._app_state.pool, &ctx._realm_id).await;
    let api_key = create_test_api_key(&ctx._app_state.pool, &ctx._realm_id, client_app_id).await;

    let consume_amount = 100;
    let description = "AI API call";

    println!(
        "[Step 1] ✓ Test data created: user={}, account={}, client_app={}, api_key={}",
        user_id, wallet_id, client_app_id, api_key
    );

    println!("[Step 2] Third party consumes points");

    let consume_payload = json!({
        "userId": user_id.to_string(),
        "clientAppId": client_app_id.to_string(),
        "amount": consume_amount,
        "description": description.to_string()
    });

    let request = Request::builder()
        .method("POST")
        .uri(format!("/api/ext/points/{}/consume", ctx._realm_id))
        .header("content-type", "application/json")
        .header("X-API-Key", api_key)
        .body(Body::from(consume_payload.to_string()))
        .unwrap();

    let response = app.clone().oneshot(request).await.unwrap();

    println!("[Step 3] Verify consumption response");

    assert_eq!(
        response.status(),
        StatusCode::OK,
        "Consumption should succeed with 200 OK"
    );

    let body_bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("Failed to read response body");
    let body: serde_json::Value =
        serde_json::from_slice(&body_bytes).expect("Failed to parse JSON");

    assert!(
        body["transactions"].is_array(),
        "Response should contain a transactions array (multi-bucket consume)"
    );
    let transactions = body["transactions"].as_array().unwrap();
    assert_eq!(
        transactions.len(),
        1,
        "Single-pool consume produces exactly one per-bucket transaction"
    );
    let txn = &transactions[0];
    assert!(
        txn["transactionId"].is_string(),
        "Per-bucket transaction should contain transactionId"
    );
    assert_eq!(
        body["amount"].as_i64(),
        Some(consume_amount),
        "Response amount should be the total consumed (100)"
    );
    assert_eq!(
        txn["amount"].as_i64(),
        Some(consume_amount),
        "Per-bucket transaction amount should be 100 (deduction magnitude)"
    );
    assert_eq!(
        txn["balanceAfter"].as_i64(),
        Some(initial_balance - consume_amount),
        "Per-bucket transaction balanceAfter should be 4900"
    );

    let expected_balance_after = initial_balance - consume_amount;
    println!(
        "[Step 3] ✓ Response verified: transactionId={}, amount={}, balanceAfter={}",
        txn["transactionId"], txn["amount"], txn["balanceAfter"]
    );

    println!("[Step 4] Verify database state");

    let (new_balance, total_consumed): (i64, i64) = sqlx::query_as(
        "SELECT COALESCE(SUM(l.remaining_amount) FILTER (
                    WHERE l.status = 'active' AND l.remaining_amount > 0
                      AND (l.effective_at IS NULL OR l.effective_at <= NOW())
                      AND (l.expires_at  IS NULL OR l.expires_at  >  NOW())
                ), 0)::BIGINT AS new_balance,
                w.total_consumed AS total_consumed
         FROM points_wallets w
         LEFT JOIN points_credit_ledger l
           ON l.realm_id = w.realm_id AND l.user_id = w.user_id AND l.bucket_id = w.bucket_id
         WHERE w.id = $1
         GROUP BY w.id, w.total_consumed",
    )
    .bind(wallet_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .expect("Failed to fetch account");

    assert_eq!(
        new_balance, expected_balance_after,
        "Account balance should be updated to 4900"
    );
    assert_eq!(
        total_consumed, consume_amount,
        "Total consumed should be increased by 100"
    );

    println!(
        "[Step 4] ✓ Database verified: balance={}, total_consumed={}",
        new_balance, total_consumed
    );

    println!("[Step 5] Verify transaction record");

    let (txn_type, txn_amount, txn_balance_after, txn_description): (
        String,
        i64,
        i64,
        Option<String>,
    ) = sqlx::query_as(
        "SELECT type, amount, balance_after, description
             FROM points_transactions
             WHERE user_id = $1 AND type = 'consume'
             ORDER BY created_at DESC
             LIMIT 1",
    )
    .bind(user_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .expect("Failed to fetch transaction");

    assert_eq!(txn_type, "consume", "Transaction type should be consume");
    assert_eq!(
        txn_amount, -consume_amount,
        "Transaction amount should be -100"
    );
    assert_eq!(
        txn_balance_after, expected_balance_after,
        "Transaction balance_after should be 4900"
    );
    assert!(
        txn_description.is_some(),
        "Transaction description should exist"
    );
    assert_eq!(
        txn_description.unwrap(),
        description,
        "Transaction description should match"
    );

    println!(
        "[Step 5] ✓ Transaction verified: type={}, amount={}",
        txn_type, txn_amount
    );

    // The seed wrote a subscription_credit ledger row (granted=5000, effective_at=NULL); consume decremented 100. Available balance is a derived SUM gated by the
    // active/remaining/effective/expires predicate — for all-NULL rows it MUST equal the legacy stored口径 (4900); divergence fails here (P0 regression lock).
    // MUST NOT SELECT subscription_balance FROM points_wallets: that column was physically removed.
    println!("[Step 6] point-time zero-regression: assert derived balance == legacy seed baseline");

    assert_derived_balance(
        ctx,
        user_id,
        &ctx._realm_id,
        CreditType::SubscriptionCredit,
        initial_balance - consume_amount,
    )
    .await;

    println!("[Step 6] ✓ Derived balance = 4900 (matches legacy Stored口径 for effective_at=NULL)");

    println!("\n✅ Scenario 2.1 完成：第三方成功消耗积分");
}

// P0: wallet balance columns physically dropped (topup/subscription/granted/registration/free_periodic/total); available balance is exclusively the derived SUM.
// If any dropped column re-appears (or a lifetime-analytics column is removed), this test fails — schema invariant lock.
#[test_context(TestContext)]
#[tokio::test]
async fn test_wallet_balance_columns_dropped(ctx: &mut TestContext) {
    let columns: Vec<String> =
        sqlx::query_scalar("SELECT column_name FROM information_schema.columns WHERE table_name = 'points_wallets' ORDER BY column_name")
            .fetch_all(&ctx.app_state.pool)
            .await
            .expect("Failed to introspect points_wallets columns");

    let has = |name: &str| -> bool { columns.iter().any(|c| c == name) };

    for dropped in [
        "topup_balance",
        "subscription_balance",
        "granted_balance",
        "registration_balance",
        "free_periodic_balance",
        "total_balance",
    ] {
        assert!(
            !has(dropped),
            "invariant: points_wallets.{} should be physically removed, but column still present. columns = {:?}",
            dropped,
            columns
        );
    }

    for retained in [
        "total_consumed",
        "total_recharged",
        "total_topup_granted",
        "total_subscription_granted",
    ] {
        assert!(
            has(retained),
            "invariant: points_wallets.{} analytics column must remain, but it is missing. columns = {:?}",
            retained,
            columns
        );
    }
}

// P0: balance_after is a REAL derived snapshot, not seed-0. Before the migration several insert sites (webhook_common.rs:20-22) seeded 0 placeholders;
// now consume computes the real derived SUM in-transaction. Asserts balance_after is NON-ZERO and equals the derived SUM at that moment;
// a re-introduced seed-0 placeholder fails here.
#[test_context(TestContext)]
#[tokio::test]
async fn test_balance_after_is_real_snapshot(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let user_id = create_test_user(&ctx.app_state.pool, &realm_id, "be-t02-ba@exam.com").await;

    let _ledger_id = create_credit_ledger_entry_with_effective_at(
        ctx,
        user_id,
        &realm_id,
        CreditType::TopupCredit,
        CreditSourceType::Topup,
        format!("be-t02-ba-{}", Uuid::now_v7()),
        3000,
        None,
        None,
    )
    .await;

    assert_derived_balance(ctx, user_id, &realm_id, CreditType::TopupCredit, 3000).await;

    let identity =
        crate::tests::helpers::points_helpers::create_test_third_party_identity(&realm_id);
    let input = herald_core::domain::points::dtos::ConsumePointsInput {
        user_id: user_id.to_string(),
        client_app_id: ctx._client_app_id.clone(),
        amount: 1000,
        description: Some("be-t02 balance_after snapshot".to_string()),
    };
    let saved = ctx
        .app_state
        .points_service
        .consume_points(identity, &realm_id, input)
        .await
        .expect("consume must succeed");
    assert_eq!(saved.len(), 1, "single-bucket consume");
    let txn_id = saved[0].id;

    let row = sqlx::query(
        "SELECT balance_after, topup_balance_after, subscription_balance_after, bucket_id
         FROM points_transactions WHERE id = $1",
    )
    .bind(txn_id)
    .fetch_one(&ctx.app_state.pool)
    .await
    .expect("Failed to fetch consume transaction row");

    use sqlx::Row;
    let balance_after: i64 = row.get("balance_after");
    let topup_after: Option<i64> = row.get("topup_balance_after");
    let subscription_after: Option<i64> = row.get("subscription_balance_after");
    let bucket_id: Uuid = row.get("bucket_id");

    assert_ne!(
        balance_after, 0,
        "balance_after must be a real derived snapshot, not the legacy seed-0 placeholder"
    );

    let expected_derived: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(remaining_amount), 0)::BIGINT FROM points_credit_ledger
         WHERE realm_id = $1 AND user_id = $2 AND bucket_id = $3
           AND status = 'active' AND remaining_amount > 0
           AND (effective_at IS NULL OR effective_at <= NOW())
           AND (expires_at  IS NULL OR expires_at  >  NOW())",
    )
    .bind(&realm_id)
    .bind(user_id)
    .bind(bucket_id)
    .fetch_one(&ctx.app_state.pool)
    .await
    .expect("Failed to compute expected derived balance for snapshot assertion");

    assert_eq!(
        balance_after, expected_derived,
        "balance_after ({}) must equal post-consume derived SUM ({}) for the same bucket — derived-balance contract",
        balance_after, expected_derived
    );

    assert_eq!(
        topup_after,
        Some(2000),
        "topup_balance_after must be the real derived topup available (2000), not a placeholder"
    );
    assert_eq!(
        subscription_after,
        Some(0),
        "subscription_balance_after must be the real derived subscription available (0)"
    );
}
