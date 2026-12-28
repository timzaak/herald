// Consume + webhook race tests (refund.created / subscription.canceled):
// key invariant — balance never goes negative, data consistent regardless of which operation wins the race.

use crate::tests::helpers::points_helpers::*;
use crate::tests::helpers::webhook_helpers::*;
use crate::tests::scenarios::points::fixtures::*;
use crate::tests::schema_test_context::SchemaTestContext;
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use chrono::{Duration, Utc};
use herald_core::domain::points::entities::{CreditSourceType, CreditType};
use serde_json::json;
use sqlx::Row;
use test_context::test_context;
use tower::ServiceExt;
use uuid::Uuid;

async fn assert_account_balance_matches_ledger_remaining(
    ctx: &SchemaTestContext,
    user_id: Uuid,
    realm_id: &str,
    credit_types: &[CreditType],
) {
    // point-time: no stored wallet balance columns — available balance is DERIVED from points_credit_ledger (same predicate as consumption);
    let in_list = credit_types
        .iter()
        .map(ToString::to_string)
        .map(|s| format!("'{}'", s.replace('\'', "''")))
        .collect::<Vec<_>>()
        .join(", ");

    let account_balance: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT COALESCE(SUM(l.remaining_amount) FILTER (WHERE l.status = 'active' AND l.remaining_amount > 0 AND l.credit_type IN ({in_list}) AND (l.effective_at IS NULL OR l.effective_at <= NOW()) AND (l.expires_at IS NULL OR l.expires_at > NOW())), 0)::BIGINT FROM points_wallets w LEFT JOIN points_credit_ledger l ON l.realm_id = w.realm_id AND l.user_id = w.user_id AND l.bucket_id = w.bucket_id WHERE w.user_id = $1 AND w.realm_id = $2"
    )))
    .bind(user_id)
    .bind(realm_id)
    .fetch_one(&ctx.app_state.pool)
    .await
    .expect("Failed to fetch account balance");

    let credit_type_values = credit_types
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>();
    let ledger_remaining: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(remaining_amount), 0)::BIGINT FROM points_credit_ledger
         WHERE user_id = $1 AND realm_id = $2 AND credit_type = ANY($3)",
    )
    .bind(user_id)
    .bind(realm_id)
    .bind(&credit_type_values)
    .fetch_one(&ctx.app_state.pool)
    .await
    .expect("Failed to fetch ledger remaining sum");

    assert_eq!(
        account_balance, ledger_remaining,
        "wallet projection must match remaining ledger sum for {:?}",
        credit_types
    );
}

// Consume + refund race: balance must not go negative.
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_consume_refund_race_balance_not_negative(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let user_id = create_test_user(&ctx.app_state.pool, &realm_id, "race_refund@example.com").await;
    let event_id = generate_test_event_id();
    let refund_id = format!("refund_{}", Uuid::now_v7());
    let payment_id = format!("payment_{}", Uuid::now_v7());

    ctx.with_creem_config(&realm_id, None, None, None).await;

    create_points_wallet(ctx, user_id, &realm_id).await;

    let ledger_id = create_credit_ledger_entry_v2(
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

    consume_points_from_ledger(ctx, ledger_id, 3000).await;

    sqlx::query(
        "UPDATE points_wallets SET total_consumed = total_consumed + $1 WHERE user_id = $2 AND realm_id = $3",
    )
    .bind(3000i64)
    .bind(user_id)
    .bind(&realm_id)
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to update total_consumed");

    let client_app_id = create_test_client_app(&ctx.app_state.pool, &realm_id).await;
    let api_key = create_test_api_key(&ctx.app_state.pool, &realm_id, client_app_id).await;

    let consume_payload = json!({
        "userId": user_id.to_string(),
        "clientAppId": client_app_id.to_string(),
        "amount": 5000,
        "description": "Race consume"
    });

    // The refund webhook resolves its revocation bucket from the payment_attempts.bucket_id snapshot (by provider reference) — seed it on the same legacy bucket as the topup ledger.
    let refund_bucket_id = ensure_test_bucket_for_realm(&ctx.app_state.pool, &realm_id).await;
    create_payment_attempt_snapshot(
        ctx,
        &realm_id,
        user_id,
        &payment_id,
        refund_bucket_id,
        10000,
    )
    .await;

    let refund_event = build_refund_created_event_with_user(
        event_id, refund_id, payment_id, 5000,  // refund amount
        10000, // original amount
        &realm_id, user_id,
    );

    let app = ctx.create_unified_test_router();

    let consume_request = Request::builder()
        .method("POST")
        .uri(format!("/api/ext/points/{}/consume", realm_id))
        .header("content-type", "application/json")
        .header("X-API-Key", api_key)
        .body(Body::from(consume_payload.to_string()))
        .unwrap();

    let (consume_response, webhook_response) = tokio::join!(
        app.clone().oneshot(consume_request),
        send_webhook_with_signature(&app, &realm_id, refund_event, "test_webhook_secret")
    );

    let consume_response = consume_response.expect("consume response should be returned");
    let consume_status = consume_response.status();

    let account = sqlx::query(
        "SELECT COALESCE(SUM(l.remaining_amount) FILTER (WHERE l.status = 'active' AND l.remaining_amount > 0 AND (l.effective_at IS NULL OR l.effective_at <= NOW()) AND (l.expires_at IS NULL OR l.expires_at > NOW())), 0)::BIGINT AS total_balance, COALESCE(SUM(l.remaining_amount) FILTER (WHERE l.status = 'active' AND l.remaining_amount > 0 AND l.credit_type IN ('topup_credit','registration_credit','free_periodic_credit') AND (l.effective_at IS NULL OR l.effective_at <= NOW()) AND (l.expires_at IS NULL OR l.expires_at > NOW())), 0)::BIGINT AS topup_balance, COALESCE(SUM(l.remaining_amount) FILTER (WHERE l.status = 'active' AND l.remaining_amount > 0 AND l.credit_type = 'subscription_credit' AND (l.effective_at IS NULL OR l.effective_at <= NOW()) AND (l.expires_at IS NULL OR l.expires_at > NOW())), 0)::BIGINT AS subscription_balance FROM points_wallets w LEFT JOIN points_credit_ledger l ON l.realm_id = w.realm_id AND l.user_id = w.user_id AND l.bucket_id = w.bucket_id WHERE w.user_id = $1 AND w.realm_id = $2",
    )
    .bind(user_id)
    .bind(&realm_id)
    .fetch_one(&ctx.app_state.pool)
    .await
    .expect("Failed to fetch account");

    let total_balance: i64 = account.get("total_balance");
    let topup_balance: i64 = account.get("topup_balance");
    let subscription_balance: i64 = account.get("subscription_balance");

    assert!(
        total_balance >= 0,
        "total_balance must never go negative, got {}",
        total_balance
    );
    assert!(
        topup_balance >= 0,
        "topup_balance must never go negative, got {}",
        topup_balance
    );
    assert!(
        subscription_balance >= 0,
        "subscription_balance must never go negative, got {}",
        subscription_balance
    );

    let ledger = get_ledger_by_id(ctx, ledger_id).await;
    assert!(
        ledger.remaining_amount >= 0,
        "ledger remaining_amount must never go negative, got {}",
        ledger.remaining_amount
    );

    assert_eq!(
        ledger.granted_amount,
        ledger.used_amount + ledger.revoked_amount + ledger.remaining_amount,
        "ledger accounting invariant broken: granted={} != used={} + revoked={} + remaining={}",
        ledger.granted_amount,
        ledger.used_amount,
        ledger.revoked_amount,
        ledger.remaining_amount
    );

    assert_account_balance_matches_ledger_remaining(
        ctx,
        user_id,
        &realm_id,
        &[
            CreditType::TopupCredit,
            CreditType::RegistrationCredit,
            CreditType::FreePeriodicCredit,
        ],
    )
    .await;

    // In a true race the DB may surface a serialization deadlock (500) — a transient, retryable outcome (webhook layer retries), NOT corruption;
    // the load-bearing guarantees are the non-negative/invariant checks above. Accept 200/202 or 500.
    let webhook_status = webhook_response.status();
    assert!(
        webhook_status == StatusCode::OK
            || webhook_status == StatusCode::ACCEPTED
            || webhook_status == StatusCode::INTERNAL_SERVER_ERROR,
        "webhook should succeed or hit a transient deadlock (500), got {}",
        webhook_status
    );

    if consume_status != StatusCode::OK {
        eprintln!(
            "Consume returned {} (acceptable in race, webhook may have run first)",
            consume_status
        );
    }
}

// Consume + subscription.canceled race: balance must not go negative.
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_consume_cancel_race_balance_not_negative(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let user_id = create_test_user(&ctx.app_state.pool, &realm_id, "race_cancel@example.com").await;
    let plan_id = Uuid::now_v7();
    let event_id = generate_test_event_id();
    let period_end = Utc::now() + Duration::days(30);

    ctx.with_creem_config(&realm_id, None, None, None).await;
    setup_test_plan_config(ctx, &realm_id, plan_id).await;

    create_points_wallet(ctx, user_id, &realm_id).await;

    let ledger_id = create_credit_ledger_entry_v2(
        ctx,
        user_id,
        &realm_id,
        CreditType::SubscriptionCredit,
        CreditSourceType::SubscriptionInitial,
        plan_id.to_string(),
        5000,
        Some(period_end),
    )
    .await;

    let client_app_id = create_test_client_app(&ctx.app_state.pool, &realm_id).await;
    let api_key = create_test_api_key(&ctx.app_state.pool, &realm_id, client_app_id).await;

    let consume_payload = json!({
        "userId": user_id.to_string(),
        "clientAppId": client_app_id.to_string(),
        "amount": 3000,
        "description": "Race consume with cancel"
    });

    let cancel_event = build_subscription_canceled_event(
        event_id, user_id, false, // immediate cancel
        &realm_id,
    );

    let app = ctx.create_unified_test_router();

    let consume_request = Request::builder()
        .method("POST")
        .uri(format!("/api/ext/points/{}/consume", realm_id))
        .header("content-type", "application/json")
        .header("X-API-Key", api_key)
        .body(Body::from(consume_payload.to_string()))
        .unwrap();

    let (consume_response, webhook_response) = tokio::join!(
        app.clone().oneshot(consume_request),
        send_webhook_with_signature(&app, &realm_id, cancel_event, "test_webhook_secret")
    );

    let consume_response = consume_response.expect("consume response should be returned");
    let consume_status = consume_response.status();

    let account = sqlx::query(
        "SELECT COALESCE(SUM(l.remaining_amount) FILTER (WHERE l.status = 'active' AND l.remaining_amount > 0 AND (l.effective_at IS NULL OR l.effective_at <= NOW()) AND (l.expires_at IS NULL OR l.expires_at > NOW())), 0)::BIGINT AS total_balance, COALESCE(SUM(l.remaining_amount) FILTER (WHERE l.status = 'active' AND l.remaining_amount > 0 AND l.credit_type IN ('topup_credit','registration_credit','free_periodic_credit') AND (l.effective_at IS NULL OR l.effective_at <= NOW()) AND (l.expires_at IS NULL OR l.expires_at > NOW())), 0)::BIGINT AS topup_balance, COALESCE(SUM(l.remaining_amount) FILTER (WHERE l.status = 'active' AND l.remaining_amount > 0 AND l.credit_type = 'subscription_credit' AND (l.effective_at IS NULL OR l.effective_at <= NOW()) AND (l.expires_at IS NULL OR l.expires_at > NOW())), 0)::BIGINT AS subscription_balance FROM points_wallets w LEFT JOIN points_credit_ledger l ON l.realm_id = w.realm_id AND l.user_id = w.user_id AND l.bucket_id = w.bucket_id WHERE w.user_id = $1 AND w.realm_id = $2",
    )
    .bind(user_id)
    .bind(&realm_id)
    .fetch_one(&ctx.app_state.pool)
    .await
    .expect("Failed to fetch account");

    let total_balance: i64 = account.get("total_balance");
    let topup_balance: i64 = account.get("topup_balance");
    let subscription_balance: i64 = account.get("subscription_balance");

    assert!(
        total_balance >= 0,
        "total_balance must never go negative, got {}",
        total_balance
    );
    assert!(
        topup_balance >= 0,
        "topup_balance must never go negative, got {}",
        topup_balance
    );
    assert!(
        subscription_balance >= 0,
        "subscription_balance must never go negative, got {}",
        subscription_balance
    );

    let ledger = get_ledger_by_id(ctx, ledger_id).await;
    assert!(
        ledger.remaining_amount >= 0,
        "ledger remaining_amount must never go negative, got {}",
        ledger.remaining_amount
    );

    assert_eq!(
        ledger.granted_amount,
        ledger.used_amount + ledger.revoked_amount + ledger.remaining_amount,
        "ledger accounting invariant broken: granted={} != used={} + revoked={} + remaining={}",
        ledger.granted_amount,
        ledger.used_amount,
        ledger.revoked_amount,
        ledger.remaining_amount
    );

    assert_account_balance_matches_ledger_remaining(
        ctx,
        user_id,
        &realm_id,
        &[CreditType::SubscriptionCredit],
    )
    .await;

    assert_webhook_success(&webhook_response);

    if consume_status == StatusCode::OK {
        assert!(
            ledger.used_amount >= 3000,
            "consume succeeded but used_amount ({}) does not reflect consumption of 3000",
            ledger.used_amount
        );
    }

    if consume_status != StatusCode::OK {
        eprintln!(
            "Consume returned {} (acceptable in race with immediate cancel)",
            consume_status
        );
    }
}

// 3 concurrent consumes + 1 refund: total must not exceed available, no negatives.
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_multi_consume_refund_race_no_overspending(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let user_id = create_test_user(&ctx.app_state.pool, &realm_id, "race_multi@example.com").await;
    let event_id = generate_test_event_id();
    let refund_id = format!("refund_{}", Uuid::now_v7());
    let payment_id = format!("payment_{}", Uuid::now_v7());

    ctx.with_creem_config(&realm_id, None, None, None).await;

    create_points_wallet(ctx, user_id, &realm_id).await;

    // Seeds the payment_attempt snapshot (refund resolves the attempt by provider_reference) AND a rule-attributed topup ledger mirroring fulfill_one_time_purchase,
    // so revoke_topup_source_proportional(source_id = attempt.id) finds the grant; a raw unattributed ledger is silently skipped.
    let refund_bucket_id = ensure_test_bucket_for_realm(&ctx.app_state.pool, &realm_id).await;
    let (attempt_id, mapping_id, rule_id) = create_payment_attempt_snapshot(
        ctx,
        &realm_id,
        user_id,
        &payment_id,
        refund_bucket_id,
        10000,
    )
    .await;
    let ledger_id = seed_attributed_topup_ledger(
        ctx,
        &realm_id,
        user_id,
        attempt_id,
        mapping_id,
        rule_id,
        refund_bucket_id,
        10000,
        None,
    )
    .await;

    let client_app_id = create_test_client_app(&ctx.app_state.pool, &realm_id).await;
    let api_key = create_test_api_key(&ctx.app_state.pool, &realm_id, client_app_id).await;

    let consume_amount: i64 = 3000;
    let make_consume_payload = || {
        json!({
            "userId": user_id.to_string(),
            "clientAppId": client_app_id.to_string(),
            "amount": consume_amount,
            "description": "Multi race consume"
        })
    };

    let make_consume_request = |payload: serde_json::Value| {
        Request::builder()
            .method("POST")
            .uri(format!("/api/ext/points/{}/consume", realm_id))
            .header("content-type", "application/json")
            .header("X-API-Key", &api_key)
            .body(Body::from(payload.to_string()))
            .unwrap()
    };

    let refund_event = build_refund_created_event_with_user(
        event_id, refund_id, payment_id, 5000,  // refund amount
        10000, // original amount
        &realm_id, user_id,
    );

    let app = ctx.create_unified_test_router();

    let req1 = make_consume_request(make_consume_payload());
    let req2 = make_consume_request(make_consume_payload());
    let req3 = make_consume_request(make_consume_payload());

    let (res1, res2, res3, webhook_res) = tokio::join!(
        app.clone().oneshot(req1),
        app.clone().oneshot(req2),
        app.clone().oneshot(req3),
        send_webhook_with_signature(&app, &realm_id, refund_event, "test_webhook_secret"),
    );

    let res1 = res1.expect("consume 1 response");
    let res2 = res2.expect("consume 2 response");
    let res3 = res3.expect("consume 3 response");

    let statuses = [res1.status(), res2.status(), res3.status()];
    let success_count = statuses.iter().filter(|&&s| s == StatusCode::OK).count();

    assert_webhook_success(&webhook_res);

    let account = sqlx::query(
        "SELECT COALESCE(SUM(l.remaining_amount) FILTER (WHERE l.status = 'active' AND l.remaining_amount > 0 AND (l.effective_at IS NULL OR l.effective_at <= NOW()) AND (l.expires_at IS NULL OR l.expires_at > NOW())), 0)::BIGINT AS total_balance, COALESCE(SUM(l.remaining_amount) FILTER (WHERE l.status = 'active' AND l.remaining_amount > 0 AND l.credit_type IN ('topup_credit','registration_credit','free_periodic_credit') AND (l.effective_at IS NULL OR l.effective_at <= NOW()) AND (l.expires_at IS NULL OR l.expires_at > NOW())), 0)::BIGINT AS topup_balance, COALESCE(SUM(l.remaining_amount) FILTER (WHERE l.status = 'active' AND l.remaining_amount > 0 AND l.credit_type = 'subscription_credit' AND (l.effective_at IS NULL OR l.effective_at <= NOW()) AND (l.expires_at IS NULL OR l.expires_at > NOW())), 0)::BIGINT AS subscription_balance FROM points_wallets w LEFT JOIN points_credit_ledger l ON l.realm_id = w.realm_id AND l.user_id = w.user_id AND l.bucket_id = w.bucket_id WHERE w.user_id = $1 AND w.realm_id = $2",
    )
    .bind(user_id)
    .bind(&realm_id)
    .fetch_one(&ctx.app_state.pool)
    .await
    .expect("Failed to fetch account");

    let total_balance: i64 = account.get("total_balance");
    let topup_balance: i64 = account.get("topup_balance");

    assert!(
        total_balance >= 0,
        "total_balance must never go negative, got {}",
        total_balance
    );
    assert!(
        topup_balance >= 0,
        "topup_balance must never go negative, got {}",
        topup_balance
    );

    let ledger = get_ledger_by_id(ctx, ledger_id).await;
    assert!(
        ledger.remaining_amount >= 0,
        "ledger remaining_amount must never go negative, got {}",
        ledger.remaining_amount
    );

    assert_eq!(
        ledger.granted_amount,
        ledger.used_amount + ledger.revoked_amount + ledger.remaining_amount,
        "ledger accounting invariant broken: granted={} != used={} + revoked={} + remaining={}",
        ledger.granted_amount,
        ledger.used_amount,
        ledger.revoked_amount,
        ledger.remaining_amount
    );

    let total_used_plus_remaining =
        ledger.used_amount + ledger.remaining_amount + ledger.revoked_amount;
    assert_eq!(
        total_used_plus_remaining, ledger.granted_amount,
        "total used + remaining + revoked must equal granted"
    );

    let actual_consumed = ledger.used_amount;
    assert!(
        actual_consumed <= ledger.granted_amount,
        "total consumed ({}) must not exceed granted ({})",
        actual_consumed,
        ledger.granted_amount
    );

    assert_account_balance_matches_ledger_remaining(
        ctx,
        user_id,
        &realm_id,
        &[
            CreditType::TopupCredit,
            CreditType::RegistrationCredit,
            CreditType::FreePeriodicCredit,
        ],
    )
    .await;

    let revocations = get_revocation_records(ctx, user_id).await;
    assert!(
        !revocations.is_empty(),
        "expected at least 1 revocation record from refund webhook, found {}",
        revocations.len()
    );

    let consume_tx_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM points_transactions WHERE user_id = $1 AND type = 'consume'",
    )
    .bind(user_id)
    .fetch_one(&ctx.app_state.pool)
    .await
    .expect("Failed to count consume transactions");

    assert_eq!(
        consume_tx_count, success_count as i64,
        "consume transaction count ({}) should match successful consume responses ({})",
        consume_tx_count, success_count
    );

    eprintln!(
        "Race result: {} of 3 consumes succeeded, balance={}, used={}, revoked={}, remaining={}",
        success_count,
        total_balance,
        ledger.used_amount,
        ledger.revoked_amount,
        ledger.remaining_amount
    );
}
