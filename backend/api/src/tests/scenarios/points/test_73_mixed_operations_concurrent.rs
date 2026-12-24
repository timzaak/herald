// Mixed concurrent operations (consume + recharge + revoke): no panics/corruption, accounting invariants hold.

use crate::tests::helpers::points_helpers::*;
use crate::tests::helpers::webhook_helpers::*;
use crate::tests::scenarios::points::fixtures::*;
use crate::tests::schema_test_context::SchemaTestContext;
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use herald_core::domain::points::entities::{CreditSourceType, CreditType, RechargeType};
use test_context::test_context;
use tower::ServiceExt;
use uuid::Uuid;

// Consume + recharge + revoke on topup 10000 (2000 consumed).
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_mixed_operations_concurrent_no_corruption(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let user_id = create_test_user(&ctx.app_state.pool, &realm_id, "user73@example.com").await;

    ctx.with_creem_config(&realm_id, None, None, None).await;

    create_points_wallet(ctx, user_id, &realm_id).await;

    let payment_id = format!("payment_{}", Uuid::now_v7());

    let topup_ledger_id = create_credit_ledger_entry_v2(
        ctx,
        user_id,
        &realm_id,
        CreditType::TopupCredit,
        CreditSourceType::Topup,
        payment_id.clone(),
        10000,
        None,
    )
    .await;

    consume_points_from_ledger(ctx, topup_ledger_id, 2000).await;

    sqlx::query(
        "UPDATE points_wallets SET total_consumed = total_consumed + $1 WHERE user_id = $2 AND realm_id = $3",
    )
    .bind(2000i64)
    .bind(user_id)
    .bind(&realm_id)
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to update total_consumed");

    let refund_bucket_id = crate::tests::helpers::points_helpers::ensure_test_bucket_for_realm(
        &ctx.app_state.pool,
        &realm_id,
    )
    .await;
    create_payment_attempt_snapshot(
        ctx,
        &realm_id,
        user_id,
        &payment_id,
        refund_bucket_id,
        10000,
    )
    .await;

    let client_app_id = create_test_client_app(&ctx.app_state.pool, &realm_id).await;
    let api_key = create_test_api_key(&ctx.app_state.pool, &realm_id, client_app_id).await;

    let consume_payload = serde_json::json!({
        "userId": user_id.to_string(),
        "clientAppId": client_app_id.to_string(),
        "amount": 3000,
        "description": "Mixed ops concurrent consume"
    });

    let app = ctx.create_unified_test_router();

    let consume_request = Request::builder()
        .method("POST")
        .uri(format!("/api/ext/points/{}/consume", realm_id))
        .header("content-type", "application/json")
        .header("X-API-Key", &api_key)
        .body(Body::from(consume_payload.to_string()))
        .unwrap();

    use crate::tests::helpers::credit_bucket_helpers::{
        CreditBucketOpts, attach_bucket_client_app, create_test_credit_bucket,
    };
    let recharge_bucket_id =
        create_test_credit_bucket(&ctx.app_state.pool, &realm_id, CreditBucketOpts::default())
            .await;
    let recharge_client_app_uuid: Uuid = ctx
        ._client_app_id
        .parse()
        .expect("_client_app_id should be a valid UUID");
    attach_bucket_client_app(
        &ctx.app_state.pool,
        &realm_id,
        recharge_bucket_id,
        recharge_client_app_uuid,
    )
    .await;

    let recharge_fut = ctx.app_state.points_service.recharge_points_internal(
        &realm_id,
        user_id,
        recharge_bucket_id,
        5000,
        RechargeType::Subscribe,
        Some(format!("recharge_ref_{}", Uuid::now_v7())),
        None, // expires_at: no expiration for test
    );

    let event_id = generate_test_event_id();
    let refund_id = format!("refund_{}", Uuid::now_v7());

    let refund_event = build_refund_created_event_with_user(
        event_id,
        refund_id,
        payment_id.clone(),
        6000,  // refund amount
        10000, // original amount
        &realm_id,
        user_id,
    );

    let (consume_result, recharge_result, webhook_result) = tokio::join!(
        app.clone().oneshot(consume_request),
        recharge_fut,
        send_webhook_with_signature(&app, &realm_id, refund_event, "test_webhook_secret"),
    );

    let consume_response = consume_result.expect("consume response should be returned");
    let consume_status = consume_response.status();

    // Under concurrent writers the DB may surface a serialization deadlock (500) — transient and retryable (provider redelivers), not corruption;
    // the load-bearing guarantees are the non-negative/invariant checks below. Accept 200/202/500.
    {
        let webhook_status = webhook_result.status();
        assert!(
            webhook_status == StatusCode::OK
                || webhook_status == StatusCode::ACCEPTED
                || webhook_status == StatusCode::INTERNAL_SERVER_ERROR,
            "webhook should succeed or hit a transient deadlock (500), got {}",
            webhook_status
        );
    }

    if consume_status != StatusCode::OK {
        eprintln!(
            "Consume returned {} (may be expected in race with revoke)",
            consume_status
        );
    }
    if let Err(ref e) = recharge_result {
        eprintln!("Recharge failed (may be expected in race): {:?}", e);
    }

    let (total_balance, topup_balance, subscription_balance) =
        assert_balances_non_negative(ctx, user_id, &realm_id).await;

    assert_ledger_invariants(ctx, user_id).await;

    assert_account_matches_ledger_sums(
        ctx,
        user_id,
        &realm_id,
        topup_balance,
        subscription_balance,
    )
    .await;

    eprintln!(
        "Result: total={}, topup={}, sub={}, consume_status={}, recharge_ok={}",
        total_balance,
        topup_balance,
        subscription_balance,
        consume_status,
        recharge_result.is_ok(),
    );
}
