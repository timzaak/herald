// Points Test 32: frozen account (US-PU-01 场景3, US-PA-02 场景3): frozen cannot consume or recharge; unfreeze restores.
// WalletStatus: Active/Frozen/Closed — the service blocks consume and recharge for non-Active accounts.

use crate::tests::scenarios::points::fixtures::*;
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use serde_json::json;
use test_context::test_context;
use tower::ServiceExt;

#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_frozen_account_cannot_consume(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    let user_id = create_test_user(
        &ctx._app_state.pool,
        &ctx._realm_id,
        "user32-frozen@example.com",
    )
    .await;
    let balance = 1000;

    let wallet_id = create_test_points_wallet(&ctx._app_state.pool, user_id, balance).await;

    sqlx::query("UPDATE points_wallets SET status = 'frozen' WHERE id = $1")
        .bind(wallet_id)
        .execute(&ctx._app_state.pool)
        .await
        .expect("Failed to set account status to frozen");

    let client_app_id = create_test_client_app(&ctx._app_state.pool, &ctx._realm_id).await;
    let api_key = create_test_api_key(&ctx._app_state.pool, &ctx._realm_id, client_app_id).await;

    let consume_payload = json!({
        "userId": user_id.to_string(),
        "clientAppId": client_app_id.to_string(),
        "amount": 100,
        "description": "Attempt to consume from frozen account"
    });

    let request = Request::builder()
        .method("POST")
        .uri(format!("/api/ext/points/{}/consume", ctx._realm_id))
        .header("content-type", "application/json")
        .header("X-API-Key", api_key)
        .body(Body::from(consume_payload.to_string()))
        .unwrap();

    let response = app.clone().oneshot(request).await.unwrap();

    assert_eq!(
        response.status(),
        StatusCode::BAD_REQUEST,
        "Frozen account should return 400 Bad Request on consume attempt"
    );

    let transaction_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM points_transactions WHERE user_id = $1")
            .bind(user_id)
            .fetch_one(&ctx._app_state.pool)
            .await
            .expect("Failed to count transactions");

    assert_eq!(
        transaction_count, 0,
        "No transaction should be created for frozen account"
    );
}

#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_unfreeze_restores_consume(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    let user_id = create_test_user(
        &ctx._app_state.pool,
        &ctx._realm_id,
        "user32-unfreeze@example.com",
    )
    .await;
    let balance = 1000;

    let wallet_id = create_test_points_wallet(&ctx._app_state.pool, user_id, balance).await;

    sqlx::query("UPDATE points_wallets SET status = 'frozen' WHERE id = $1")
        .bind(wallet_id)
        .execute(&ctx._app_state.pool)
        .await
        .expect("Failed to set account status to frozen");

    sqlx::query("UPDATE points_wallets SET status = 'active' WHERE id = $1")
        .bind(wallet_id)
        .execute(&ctx._app_state.pool)
        .await
        .expect("Failed to set account status back to active");

    let client_app_id = create_test_client_app(&ctx._app_state.pool, &ctx._realm_id).await;
    let api_key = create_test_api_key(&ctx._app_state.pool, &ctx._realm_id, client_app_id).await;

    let consume_payload = json!({
        "userId": user_id.to_string(),
        "clientAppId": client_app_id.to_string(),
        "amount": 100,
        "description": "Consume after unfreezing"
    });

    let request = Request::builder()
        .method("POST")
        .uri(format!("/api/ext/points/{}/consume", ctx._realm_id))
        .header("content-type", "application/json")
        .header("X-API-Key", api_key)
        .body(Body::from(consume_payload.to_string()))
        .unwrap();

    let response = app.clone().oneshot(request).await.unwrap();

    assert_eq!(
        response.status(),
        StatusCode::OK,
        "Unfrozen account should allow consume"
    );

    let remaining_balance: i64 =
        sqlx::query_scalar("SELECT COALESCE(SUM(l.remaining_amount) FILTER (WHERE l.status = 'active' AND l.remaining_amount > 0 AND (l.effective_at IS NULL OR l.effective_at <= NOW()) AND (l.expires_at IS NULL OR l.expires_at > NOW())), 0)::BIGINT FROM points_wallets w LEFT JOIN points_credit_ledger l ON l.realm_id = w.realm_id AND l.user_id = w.user_id AND l.bucket_id = w.bucket_id WHERE w.id = $1 GROUP BY w.id")
            .bind(wallet_id)
            .fetch_one(&ctx._app_state.pool)
            .await
            .expect("Failed to get remaining balance");

    assert_eq!(
        remaining_balance, 900,
        "Balance should be deducted after unfreeze and consume"
    );
}
