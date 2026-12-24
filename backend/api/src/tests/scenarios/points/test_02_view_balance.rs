// Points Test 2: admin wallet view (US-PO-02). GET /api/points/wallets/{userId} sits behind require_admin_console_token (FirstParty admin-console;
// plain CustomUserUi login tokens rejected by design). The regular-user US-PU-01 story is the self-service /api/user/wallets (bucket_query_scenarios, US-CB-005).

use crate::tests::helpers::auth_helpers::{create_admin_session_with_user, grant_realm_admin_role};
use crate::tests::helpers::points_helpers::{
    assert_derived_balance, count_future_effective_active_rows,
    create_credit_ledger_entry_with_effective_at,
};
use crate::tests::scenarios::points::fixtures::*;
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use chrono::{Duration, Utc};
use test_context::test_context;
use tower::ServiceExt;

/// Mints an admin-console (FirstParty) session with points.view; plain login tokens are 403 on the admin wallet view by design.
async fn admin_points_view_session(ctx: &mut TestContext) -> String {
    let (token, admin_user_id) =
        create_admin_session_with_user(ctx, "points-view-admin@example.com", 1800).await;
    grant_realm_admin_role(ctx, &admin_user_id).await;
    token
}

#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_admin_view_user_wallet(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    println!("[Step 1] Create test user and points account");

    let email = "user2@example.com";
    let user_id =
        create_test_user_with_auth(&ctx._app_state.pool, &ctx._realm_id, email, "password123")
            .await;

    let balance = 5000;
    let total_recharged = 10000;
    let total_consumed = 5000;

    let wallet_id = create_test_points_wallet(&ctx._app_state.pool, user_id, balance).await;

    sqlx::query(
        "UPDATE points_wallets SET total_recharged = $1, total_consumed = $2 WHERE id = $3",
    )
    .bind(total_recharged)
    .bind(total_consumed)
    .bind(wallet_id)
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to update account totals");

    println!(
        "[Step 1] ✓ Test data created: user={}, account={}, balance={}, recharged={}, consumed={}",
        user_id, wallet_id, balance, total_recharged, total_consumed
    );

    println!("[Step 2] Admin opens an admin-console session");
    let token = admin_points_view_session(ctx).await;

    println!("[Step 3] Admin requests the user's wallet");

    let request = Request::builder()
        .method("GET")
        .uri(format!("/api/points/wallets/{}", user_id))
        .header("authorization", format!("Bearer {}", token))
        .body(Body::empty())
        .unwrap();

    let response = app.clone().oneshot(request).await.unwrap();

    println!("[Step 4] Verify balance response");

    assert_eq!(
        response.status(),
        StatusCode::OK,
        "Get balance should return 200 OK"
    );

    let body_bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("Failed to read response body");
    let body: serde_json::Value =
        serde_json::from_slice(&body_bytes).expect("Failed to parse JSON");

    assert_eq!(
        body["balance"].as_i64(),
        Some(balance),
        "Balance should be 5000"
    );
    assert_eq!(
        body["totalRecharged"].as_i64(),
        Some(total_recharged),
        "Total recharged should be 10000"
    );
    assert_eq!(
        body["totalConsumed"].as_i64(),
        Some(total_consumed),
        "Total consumed should be 5000"
    );
    assert_eq!(
        body["currency"].as_str(),
        Some("points"),
        "Currency should be 'points'"
    );
    assert_eq!(
        body["userId"].as_str(),
        Some(user_id.to_string().as_str()),
        "User ID should match"
    );

    println!(
        "[Step 4] ✓ Balance verified: balance={}, recharged={}, consumed={}",
        balance, total_recharged, total_consumed
    );

    println!("\n✅ Scenario 1.2 完成：管理员成功查看用户积分钱包");
}

// Wallet is per-(user, bucket): a bare GET for a wallet-less user returns a synthesized zero-balance user-total view and persists NO bucket_id=NULL row (NOT NULL).
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_get_wallet_auto_creates_empty_wallet(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    let user_id = create_test_user_with_auth(
        &ctx._app_state.pool,
        &ctx._realm_id,
        "user2-auto-create@example.com",
        "password123",
    )
    .await;

    let wallet_count_before: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM points_wallets WHERE user_id = $1")
            .bind(user_id)
            .fetch_one(&ctx._app_state.pool)
            .await
            .expect("Failed to count wallets before request");
    assert_eq!(
        wallet_count_before, 0,
        "Precondition matters: this scenario verifies GET returns a usable view when no wallet exists"
    );

    let token = admin_points_view_session(ctx).await;

    let request = Request::builder()
        .method("GET")
        .uri(format!("/api/points/wallets/{}", user_id))
        .header("authorization", format!("Bearer {}", token))
        .body(Body::empty())
        .unwrap();

    let response = app.clone().oneshot(request).await.unwrap();

    assert_eq!(
        response.status(),
        StatusCode::OK,
        "Get wallet should return 200 OK with a zero-balance view"
    );

    let body_bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("Failed to read response body");
    let body: serde_json::Value =
        serde_json::from_slice(&body_bytes).expect("Failed to parse JSON");

    assert_eq!(body["balance"].as_i64(), Some(0));
    assert_eq!(body["status"].as_str(), Some("active"));
    assert_eq!(body["totalRecharged"].as_i64(), Some(0));
    assert_eq!(body["totalConsumed"].as_i64(), Some(0));
    assert_eq!(body["userId"].as_str(), Some(user_id.to_string().as_str()));

    let wallet_count_after: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM points_wallets WHERE user_id = $1")
            .bind(user_id)
            .fetch_one(&ctx._app_state.pool)
            .await
            .expect("Failed to count wallets after request");
    assert_eq!(
        wallet_count_after, 0,
        "GET must NOT persist a bucket-less wallet row; bucket-wallets are created lazily on grant/consume"
    );
}

// Scenario 1.4: user PointsWalletResponse does NOT leak future-effective rows (US-PU-001/004/005).
// get_balance assembles balance from the DERIVED SUM (predicate includes effective_at <= NOW()); a future-effective row must not show — else "balance you see == balance you can spend" breaks.
// Also confirms the row IS in the ledger (the non-leak is a predicate effect, not a missing row).
#[test_context(TestContext)]
#[tokio::test]
async fn test_user_balance_excludes_future_effective(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let realm_id = ctx._realm_id.clone();

    let user_id = create_test_user_with_auth(
        &ctx._app_state.pool,
        &realm_id,
        "user-be-t09-noleak@example.com",
        "password123",
    )
    .await;

    let amount_immediate = 2_000;
    let amount_future = 3_000;
    let future_effective_at = Utc::now() + Duration::days(1);

    let _imm_ledger = create_credit_ledger_entry_with_effective_at(
        ctx,
        user_id,
        &realm_id,
        herald_core::domain::points::entities::CreditType::SubscriptionCredit,
        herald_core::domain::points::entities::CreditSourceType::SubscriptionInitial,
        format!("be-t09-noleak-imm-{}", uuid::Uuid::now_v7()),
        amount_immediate,
        None,
        None, // effective_at=NULL ⟺ immediately available
    )
    .await;
    let _fut_ledger = create_credit_ledger_entry_with_effective_at(
        ctx,
        user_id,
        &realm_id,
        herald_core::domain::points::entities::CreditType::SubscriptionCredit,
        herald_core::domain::points::entities::CreditSourceType::SubscriptionInitial,
        format!("be-t09-noleak-fut-{}", uuid::Uuid::now_v7()),
        amount_future,
        None,
        Some(future_effective_at), // future ⟺ excluded from derived SUM
    )
    .await;

    assert_derived_balance(
        ctx,
        user_id,
        &realm_id,
        herald_core::domain::points::entities::CreditType::SubscriptionCredit,
        amount_immediate,
    )
    .await;
    assert_eq!(
        count_future_effective_active_rows(ctx, user_id, &realm_id).await,
        1,
        "future-effective row is present in the ledger (the non-leak is a predicate effect, not a missing row)"
    );

    let token = admin_points_view_session(ctx).await;

    let request = Request::builder()
        .method("GET")
        .uri(format!("/api/points/wallets/{}", user_id))
        .header("authorization", format!("Bearer {}", token))
        .body(Body::empty())
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();

    assert_eq!(
        response.status(),
        StatusCode::OK,
        "Get wallet should return 200 OK"
    );
    let body_bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("Failed to read response body");
    let body: serde_json::Value =
        serde_json::from_slice(&body_bytes).expect("Failed to parse JSON");

    assert_eq!(
        body["balance"].as_i64(),
        Some(amount_immediate),
        "PointsWalletResponse.balance must be the derived SUM excluding future-effective rows; \
         expected {} (immediate only), got {:?}",
        amount_immediate,
        body["balance"].as_i64()
    );

    println!(
        "\n✅ Scenario 1.4 完成：钱包视图 PointsWalletResponse 不含 future-effective（balance={}，未泄漏未来期 {}）",
        amount_immediate, amount_future
    );
}
