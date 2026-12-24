//
// User Story: SDK points consumption with idempotency_key
// Covers: Idempotent consumption -- same key returns cached result without
//         duplicate deduction; different keys execute independently; absent
//         key behaves as non-idempotent consumption.
//

use crate::tests::scenarios::points::fixtures::*;
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use serde_json::json;
use test_context::test_context;
use tower::ServiceExt;
use uuid::Uuid;

fn build_consume_request(
    realm_id: &str,
    api_key: &str,
    user_id: &str,
    client_app_id: &str,
    amount: i64,
    description: &str,
    idempotency_key: Option<&str>,
) -> Request<Body> {
    let mut payload = json!({
        "userId": user_id,
        "clientAppId": client_app_id,
        "amount": amount,
        "description": description,
    });

    if let Some(key) = idempotency_key {
        payload["idempotencyKey"] = json!(key);
    }

    Request::builder()
        .method("POST")
        .uri(format!("/api/ext/points/{}/consume", realm_id))
        .header("content-type", "application/json")
        .header("X-API-Key", api_key)
        .body(Body::from(payload.to_string()))
        .unwrap()
}

async fn parse_response_body(response: axum::response::Response) -> serde_json::Value {
    let body_bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("Failed to read response body");
    serde_json::from_slice(&body_bytes).expect("Failed to parse JSON")
}

fn primary_transaction(body: &serde_json::Value) -> &serde_json::Value {
    let txns = body["transactions"]
        .as_array()
        .expect("consume response should contain a transactions array");
    assert_eq!(txns.len(), 1, "single-pool consume → 1 transaction");
    &txns[0]
}

// User Story: SDK points consumption idempotency
// Covers: Same idempotency_key on repeated calls must return the first
//         cached result without creating additional transactions or changing
//         the balance.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_consume_idempotency_same_key_returns_cached(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    let user_id =
        create_test_user(&ctx._app_state.pool, &ctx._realm_id, "user15a@example.com").await;
    let initial_balance: i64 = 5000;
    let _wallet_id =
        create_test_points_wallet(&ctx._app_state.pool, user_id, initial_balance).await;

    let client_app_id = create_test_client_app(&ctx._app_state.pool, &ctx._realm_id).await;
    let api_key = create_test_api_key(&ctx._app_state.pool, &ctx._realm_id, client_app_id).await;

    let idempotency_key = format!("req-15a-{}", Uuid::now_v7());

    let request1 = build_consume_request(
        &ctx._realm_id,
        &api_key,
        &user_id.to_string(),
        &client_app_id.to_string(),
        100,
        "AI API call",
        Some(&idempotency_key),
    );

    let response1 = app.clone().oneshot(request1).await.unwrap();
    assert_eq!(
        response1.status(),
        StatusCode::OK,
        "First consume should succeed"
    );
    let body1 = parse_response_body(response1).await;

    let txn1 = primary_transaction(&body1);
    let txn_id_1 = txn1["transactionId"]
        .as_str()
        .expect("First response must have transactionId");
    assert_eq!(
        body1["amount"].as_i64(),
        Some(100),
        "First response amount should be the total consumed (100)"
    );
    assert_eq!(
        txn1["balanceAfter"].as_i64(),
        Some(4900),
        "First response balanceAfter should be 4900"
    );

    let request2 = build_consume_request(
        &ctx._realm_id,
        &api_key,
        &user_id.to_string(),
        &client_app_id.to_string(),
        100,
        "AI API call",
        Some(&idempotency_key),
    );

    let response2 = app.clone().oneshot(request2).await.unwrap();
    assert_eq!(
        response2.status(),
        StatusCode::OK,
        "Second consume with same key should succeed"
    );
    let body2 = parse_response_body(response2).await;
    let txn2 = primary_transaction(&body2);

    assert_eq!(
        txn2["transactionId"].as_str(),
        Some(txn_id_1),
        "Second response must return the same transactionId"
    );
    assert_eq!(
        body2["amount"].as_i64(),
        Some(100),
        "Second response amount should be the total consumed (100)"
    );
    assert_eq!(
        txn2["balanceAfter"].as_i64(),
        Some(4900),
        "Second response balanceAfter should be 4900"
    );

    let (final_balance,): (i64,) =
        sqlx::query_as("SELECT COALESCE(SUM(l.remaining_amount) FILTER (WHERE l.status = 'active' AND l.remaining_amount > 0 AND (l.effective_at IS NULL OR l.effective_at <= NOW()) AND (l.expires_at IS NULL OR l.expires_at > NOW())), 0)::BIGINT AS total_balance FROM points_wallets w LEFT JOIN points_credit_ledger l ON l.realm_id = w.realm_id AND l.user_id = w.user_id AND l.bucket_id = w.bucket_id WHERE w.user_id = $1 GROUP BY w.id")
            .bind(user_id)
            .fetch_one(&ctx._app_state.pool)
            .await
            .expect("Failed to fetch account");

    assert_eq!(
        final_balance, 4900,
        "Balance should remain 4900 after duplicate idempotent request"
    );

    let (txn_count,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM points_transactions WHERE user_id = $1 AND type = 'consume'",
    )
    .bind(user_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .expect("Failed to count transactions");

    assert_eq!(
        txn_count, 1,
        "Should have exactly one consume transaction, not two"
    );
}

// User Story: SDK points consumption idempotency
// Covers: Different idempotency_keys must each execute independently,
//         producing separate transactions and cumulative balance deductions.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_consume_idempotency_different_keys_independent(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    let user_id =
        create_test_user(&ctx._app_state.pool, &ctx._realm_id, "user15b@example.com").await;
    let initial_balance: i64 = 5000;
    let _wallet_id =
        create_test_points_wallet(&ctx._app_state.pool, user_id, initial_balance).await;

    let client_app_id = create_test_client_app(&ctx._app_state.pool, &ctx._realm_id).await;
    let api_key = create_test_api_key(&ctx._app_state.pool, &ctx._realm_id, client_app_id).await;

    let key_a = format!("req-15b-a-{}", Uuid::now_v7());
    let key_b = format!("req-15b-b-{}", Uuid::now_v7());

    let request1 = build_consume_request(
        &ctx._realm_id,
        &api_key,
        &user_id.to_string(),
        &client_app_id.to_string(),
        100,
        "Call A",
        Some(&key_a),
    );

    let response1 = app.clone().oneshot(request1).await.unwrap();
    assert_eq!(
        response1.status(),
        StatusCode::OK,
        "First consume should succeed"
    );
    let body1 = parse_response_body(response1).await;
    assert_eq!(
        primary_transaction(&body1)["balanceAfter"].as_i64(),
        Some(4900)
    );

    let request2 = build_consume_request(
        &ctx._realm_id,
        &api_key,
        &user_id.to_string(),
        &client_app_id.to_string(),
        200,
        "Call B",
        Some(&key_b),
    );

    let response2 = app.clone().oneshot(request2).await.unwrap();
    assert_eq!(
        response2.status(),
        StatusCode::OK,
        "Second consume with different key should succeed"
    );
    let body2 = parse_response_body(response2).await;
    assert_eq!(
        primary_transaction(&body2)["balanceAfter"].as_i64(),
        Some(4700)
    );

    let (final_balance,): (i64,) =
        sqlx::query_as("SELECT COALESCE(SUM(l.remaining_amount) FILTER (WHERE l.status = 'active' AND l.remaining_amount > 0 AND (l.effective_at IS NULL OR l.effective_at <= NOW()) AND (l.expires_at IS NULL OR l.expires_at > NOW())), 0)::BIGINT AS total_balance FROM points_wallets w LEFT JOIN points_credit_ledger l ON l.realm_id = w.realm_id AND l.user_id = w.user_id AND l.bucket_id = w.bucket_id WHERE w.user_id = $1 GROUP BY w.id")
            .bind(user_id)
            .fetch_one(&ctx._app_state.pool)
            .await
            .expect("Failed to fetch account");

    assert_eq!(
        final_balance, 4700,
        "Balance should be 4700 after two independent consumptions"
    );

    let (txn_count,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM points_transactions WHERE user_id = $1 AND type = 'consume'",
    )
    .bind(user_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .expect("Failed to count transactions");

    assert_eq!(txn_count, 2, "Should have exactly two consume transactions");
}

// User Story: SDK points consumption idempotency
// Covers: When idempotency_key is absent, the endpoint must behave as a
//         normal (non-idempotent) consume operation. Two calls without the
//         key should each succeed and deduct independently.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_consume_idempotency_no_key_normal_consumption(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    let user_id =
        create_test_user(&ctx._app_state.pool, &ctx._realm_id, "user15c@example.com").await;
    let initial_balance: i64 = 5000;
    let _wallet_id =
        create_test_points_wallet(&ctx._app_state.pool, user_id, initial_balance).await;

    let client_app_id = create_test_client_app(&ctx._app_state.pool, &ctx._realm_id).await;
    let api_key = create_test_api_key(&ctx._app_state.pool, &ctx._realm_id, client_app_id).await;

    let request1 = build_consume_request(
        &ctx._realm_id,
        &api_key,
        &user_id.to_string(),
        &client_app_id.to_string(),
        100,
        "Non-idempotent call 1",
        None,
    );

    let response1 = app.clone().oneshot(request1).await.unwrap();
    assert_eq!(
        response1.status(),
        StatusCode::OK,
        "First consume should succeed"
    );
    let body1 = parse_response_body(response1).await;
    assert_eq!(
        primary_transaction(&body1)["balanceAfter"].as_i64(),
        Some(4900)
    );

    let request2 = build_consume_request(
        &ctx._realm_id,
        &api_key,
        &user_id.to_string(),
        &client_app_id.to_string(),
        100,
        "Non-idempotent call 2",
        None,
    );

    let response2 = app.clone().oneshot(request2).await.unwrap();
    assert_eq!(
        response2.status(),
        StatusCode::OK,
        "Second consume without key should also succeed"
    );
    let body2 = parse_response_body(response2).await;
    assert_eq!(
        primary_transaction(&body2)["balanceAfter"].as_i64(),
        Some(4800)
    );

    let (final_balance,): (i64,) =
        sqlx::query_as("SELECT COALESCE(SUM(l.remaining_amount) FILTER (WHERE l.status = 'active' AND l.remaining_amount > 0 AND (l.effective_at IS NULL OR l.effective_at <= NOW()) AND (l.expires_at IS NULL OR l.expires_at > NOW())), 0)::BIGINT AS total_balance FROM points_wallets w LEFT JOIN points_credit_ledger l ON l.realm_id = w.realm_id AND l.user_id = w.user_id AND l.bucket_id = w.bucket_id WHERE w.user_id = $1 GROUP BY w.id")
            .bind(user_id)
            .fetch_one(&ctx._app_state.pool)
            .await
            .expect("Failed to fetch account");

    assert_eq!(
        final_balance, 4800,
        "Balance should be 4800 after two non-idempotent consumptions"
    );

    let (txn_count,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM points_transactions WHERE user_id = $1 AND type = 'consume'",
    )
    .bind(user_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .expect("Failed to count transactions");

    assert_eq!(txn_count, 2, "Should have exactly two consume transactions");
}

#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_consume_idempotency_same_key_different_payload_conflicts(
    ctx: &mut TestContext,
) {
    let app = ctx.create_unified_test_router();

    let user_id =
        create_test_user(&ctx._app_state.pool, &ctx._realm_id, "user15d@example.com").await;
    let _wallet_id = create_test_points_wallet(&ctx._app_state.pool, user_id, 5000).await;

    let client_app_id = create_test_client_app(&ctx._app_state.pool, &ctx._realm_id).await;
    let api_key = create_test_api_key(&ctx._app_state.pool, &ctx._realm_id, client_app_id).await;

    let idempotency_key = format!("req-15d-{}", Uuid::now_v7());

    let request1 = build_consume_request(
        &ctx._realm_id,
        &api_key,
        &user_id.to_string(),
        &client_app_id.to_string(),
        100,
        "AI API call",
        Some(&idempotency_key),
    );
    let response1 = app.clone().oneshot(request1).await.unwrap();
    assert_eq!(response1.status(), StatusCode::OK);
    let body1 = parse_response_body(response1).await;
    assert_eq!(body1["amount"].as_i64(), Some(100));

    let request2 = build_consume_request(
        &ctx._realm_id,
        &api_key,
        &user_id.to_string(),
        &client_app_id.to_string(),
        999,
        "AI API call — corrected amount",
        Some(&idempotency_key),
    );
    let response2 = app.clone().oneshot(request2).await.unwrap();
    assert_eq!(
        response2.status(),
        StatusCode::CONFLICT,
        "key reuse with a different payload must 409, not replay the original consume"
    );
    let body2 = parse_response_body(response2).await;
    assert!(
        body2["transactions"].is_null(),
        "the conflict response must not carry the original consume's transactions: {body2}"
    );

    let request3 = build_consume_request(
        &ctx._realm_id,
        &api_key,
        &user_id.to_string(),
        &client_app_id.to_string(),
        100,
        "AI API call",
        Some(&idempotency_key),
    );
    let response3 = app.clone().oneshot(request3).await.unwrap();
    assert_eq!(
        response3.status(),
        StatusCode::OK,
        "identical replay must succeed"
    );
    let body3 = parse_response_body(response3).await;
    assert_eq!(body3["amount"].as_i64(), Some(100));

    let (txn_count,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM points_transactions WHERE user_id = $1 AND type = 'consume'",
    )
    .bind(user_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .expect("Failed to count transactions");
    assert_eq!(txn_count, 1, "exactly one consume may take effect");
}

async fn scan_idempotency_keys(ctx: &TestContext, pattern: &str) -> Vec<String> {
    let conn = &ctx._app_state.cache;
    conn.scan_keys(pattern).await.unwrap()
}

/// 回归（status-loss-failopen-double-consume）：check_or_create 曾把"主键存在但状态非 Processing"当新请求（fail open）——状态键丢失后字节相同的重放会再次扣减。
/// 修复后：主键存在 + 状态未知/已完成 → 409 失败关闭；正常缓存重放不受影响。
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_consume_idempotency_status_loss_fails_closed(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    let user_id = create_test_user(
        &ctx._app_state.pool,
        &ctx._realm_id,
        "user15-statusloss@example.com",
    )
    .await;
    let _wallet_id = create_test_points_wallet(&ctx._app_state.pool, user_id, 5000).await;
    let client_app_id = create_test_client_app(&ctx._app_state.pool, &ctx._realm_id).await;
    let api_key = create_test_api_key(&ctx._app_state.pool, &ctx._realm_id, client_app_id).await;

    let idempotency_key = format!("req-statusloss-{}", Uuid::now_v7());
    let request = |amount: i64| {
        build_consume_request(
            &ctx._realm_id,
            &api_key,
            &user_id.to_string(),
            &client_app_id.to_string(),
            amount,
            "AI API call",
            Some(&idempotency_key),
        )
    };

    let response = app.clone().oneshot(request(100)).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let replay = app.clone().oneshot(request(100)).await.unwrap();
    assert_eq!(
        replay.status(),
        StatusCode::OK,
        "cached replay must keep working"
    );

    // 模拟完成标记丢失：主键回退为请求 JSON 并删除 :status 键（get_from_cache 不可解析，判定落到 lock/status 分类）。
    let main_keys = scan_idempotency_keys(ctx, &format!("idempotency:*:{}", idempotency_key)).await;
    let main_key = main_keys
        .iter()
        .find(|k| !k.ends_with(":status") && !k.contains(":reqfp:"))
        .expect("the main idempotency record should exist");
    let status_keys =
        scan_idempotency_keys(ctx, &format!("idempotency:*:{}:status", idempotency_key)).await;
    assert!(
        !status_keys.is_empty(),
        "the :status sibling key should exist"
    );
    let conn = &ctx._app_state.cache;
    let main_ttl: i64 = conn.ttl(main_key).await.unwrap();
    let _: () = conn
        .set_ex(
            main_key.as_str(),
            r#"{"userId":"mid-flight","amount":100}"#,
            main_ttl.max(1) as u64,
        )
        .await
        .unwrap();
    conn.delete_keys(&status_keys).await.unwrap();

    let after_loss = app.clone().oneshot(request(100)).await.unwrap();
    assert_eq!(
        after_loss.status(),
        StatusCode::CONFLICT,
        "a lost state marker must fail closed instead of re-executing"
    );

    let (txn_count,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM points_transactions WHERE user_id = $1 AND type = 'consume'",
    )
    .bind(user_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .unwrap();
    assert_eq!(txn_count, 1, "no second deduction may land");
}

/// 回归（fingerprint-horizon-gap）：指纹 TTL（起点 24h+1h）与缓存 TTL（完成时点 24h）的覆盖前提曾无强制——完成滞后 >1h 时指纹先亡，异载重放以新 amount 回放旧交易。
/// 修复后：ext 路由 60s 请求上限（前提强制），指纹层把"缓存记录比指纹活得久"判为时域违规 → 409。
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_consume_idempotency_fingerprint_horizon_violation_conflicts(
    ctx: &mut TestContext,
) {
    let app = ctx.create_unified_test_router();

    let user_id = create_test_user(
        &ctx._app_state.pool,
        &ctx._realm_id,
        "user15-horizon@example.com",
    )
    .await;
    let _wallet_id = create_test_points_wallet(&ctx._app_state.pool, user_id, 5000).await;
    let client_app_id = create_test_client_app(&ctx._app_state.pool, &ctx._realm_id).await;
    let api_key = create_test_api_key(&ctx._app_state.pool, &ctx._realm_id, client_app_id).await;

    let idempotency_key = format!("req-horizon-{}", Uuid::now_v7());
    let request = |amount: i64| {
        build_consume_request(
            &ctx._realm_id,
            &api_key,
            &user_id.to_string(),
            &client_app_id.to_string(),
            amount,
            "AI API call",
            Some(&idempotency_key),
        )
    };

    let response = app.clone().oneshot(request(100)).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let fp_keys =
        scan_idempotency_keys(ctx, &format!("idempotency:reqfp:*:{}", idempotency_key)).await;
    assert!(!fp_keys.is_empty(), "the fingerprint key should exist");
    let conn = &ctx._app_state.cache;
    conn.delete_keys(&fp_keys).await.unwrap();

    let replay = app.oneshot(request(200)).await.unwrap();
    assert_eq!(
        replay.status(),
        StatusCode::CONFLICT,
        "a replay whose fingerprint horizon was violated must conflict, not fabricate an amount"
    );

    let (txn_count,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM points_transactions WHERE user_id = $1 AND type = 'consume'",
    )
    .bind(user_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .unwrap();
    assert_eq!(txn_count, 1, "no second deduction may land");
}

/// 回归（key-uncapped-redis-retention）：调用方选定的 idempotency_key 曾以任意长度进入 Redis 键名与存储值（24h+ TTL、失败不清理）——已授权 API key 可留下无上限持久字节。
/// 修复后：超 255 字节的键 400，且不留任何幂等键。
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_consume_idempotency_oversized_key_rejected(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    let user_id = create_test_user(
        &ctx._app_state.pool,
        &ctx._realm_id,
        "user15-oversize@example.com",
    )
    .await;
    let _wallet_id = create_test_points_wallet(&ctx._app_state.pool, user_id, 5000).await;
    let client_app_id = create_test_client_app(&ctx._app_state.pool, &ctx._realm_id).await;
    let api_key = create_test_api_key(&ctx._app_state.pool, &ctx._realm_id, client_app_id).await;

    let oversized_key = format!("k-{}", "x".repeat(64 * 1024));
    let request = build_consume_request(
        &ctx._realm_id,
        &api_key,
        &user_id.to_string(),
        &client_app_id.to_string(),
        100,
        "AI API call",
        Some(&oversized_key),
    );
    let response = app.oneshot(request).await.unwrap();
    assert_eq!(
        response.status(),
        StatusCode::BAD_REQUEST,
        "an oversized idempotency key must be rejected before any Redis write"
    );

    let leftover = scan_idempotency_keys(ctx, "*x{64}*").await;
    let leftover = leftover
        .into_iter()
        .filter(|k| k.contains(&oversized_key[..64]))
        .count();
    assert_eq!(leftover, 0, "no idempotency Redis keys may be written");

    let (txn_count,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM points_transactions WHERE user_id = $1 AND type = 'consume'",
    )
    .bind(user_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .unwrap();
    assert_eq!(txn_count, 0);
}
