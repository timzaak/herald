// Code-review regression guards: (1) expired-but-unmarked ledgers must not be consumed; (2) grant_points must reject frozen/closed wallets in-transaction.

use crate::tests::helpers::points_helpers::*;
use crate::tests::scenarios::points::fixtures::*;
use crate::tests::schema_test_context::SchemaTestContext;
use chrono::{Duration, Utc};
use herald_core::domain::points::dtos::{ConsumePointsInput, GrantPointsInput};
use herald_core::domain::points::entities::{CreditSourceType, CreditType};
use test_context::test_context;
use uuid::Uuid;

// find_active_ledgers_by_expiration_for_update must filter expires_at > NOW(): ordering by expires_at ASC alone consumes an expired-but-active ledger first, letting users spend expired credits.
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_expired_unmarked_ledger_skipped_during_consume(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let user_id =
        create_test_user(&ctx.app_state.pool, &realm_id, "regression76a@example.com").await;

    create_points_wallet(ctx, user_id, &realm_id).await;

    let expired_at = Utc::now() - Duration::hours(1);
    let expired_ledger_id = create_credit_ledger_entry_v2(
        ctx,
        user_id,
        &realm_id,
        CreditType::SubscriptionCredit,
        CreditSourceType::SubscriptionInitial,
        Uuid::now_v7().to_string(),
        10000,
        Some(expired_at),
    )
    .await;

    let ledger = get_ledger_by_id(ctx, expired_ledger_id).await;
    assert_eq!(
        ledger.remaining_amount, 10000,
        "Ledger should have full remaining_amount"
    );

    let valid_ledger_id = create_credit_ledger_entry_v2(
        ctx,
        user_id,
        &realm_id,
        CreditType::TopupCredit,
        CreditSourceType::Topup,
        Uuid::now_v7().to_string(),
        5000,
        None, // permanent — no expiration
    )
    .await;

    let identity = create_test_third_party_identity(&realm_id);
    let input = ConsumePointsInput {
        user_id: user_id.to_string(),
        client_app_id: ctx._client_app_id.clone(),
        amount: 5000,
        description: Some("regression: consume should skip expired".to_string()),
    };
    let result = ctx
        .app_state
        .points_service
        .consume_points(identity, &realm_id, input)
        .await;

    assert!(
        result.is_ok(),
        "Consume should succeed using only valid ledger"
    );

    let expired_ledger = get_ledger_by_id(ctx, expired_ledger_id).await;
    assert_eq!(
        expired_ledger.used_amount, 0,
        "Expired-unmarked ledger must not be consumed"
    );
    assert_eq!(
        expired_ledger.remaining_amount, 10000,
        "Expired-unmarked ledger remaining must be untouched"
    );

    let valid_ledger = get_ledger_by_id(ctx, valid_ledger_id).await;
    assert_eq!(
        valid_ledger.used_amount, 5000,
        "Valid ledger should be fully consumed"
    );
    assert_eq!(
        valid_ledger.remaining_amount, 0,
        "Valid ledger remaining should be 0"
    );
}

// All ledgers past expires_at (status still active) → consumption fails with insufficient balance.
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_consume_fails_when_only_expired_unmarked_ledgers(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let user_id =
        create_test_user(&ctx.app_state.pool, &realm_id, "regression76b@example.com").await;

    create_points_wallet(ctx, user_id, &realm_id).await;

    let expired_at = Utc::now() - Duration::minutes(30);
    create_credit_ledger_entry_v2(
        ctx,
        user_id,
        &realm_id,
        CreditType::SubscriptionCredit,
        CreditSourceType::SubscriptionInitial,
        Uuid::now_v7().to_string(),
        10000,
        Some(expired_at),
    )
    .await;

    let identity = create_test_third_party_identity(&realm_id);
    let input = ConsumePointsInput {
        user_id: user_id.to_string(),
        client_app_id: ctx._client_app_id.clone(),
        amount: 100,
        description: Some("regression: only expired ledgers".to_string()),
    };
    let result = ctx
        .app_state
        .points_service
        .consume_points(identity, &realm_id, input)
        .await;

    assert!(
        result.is_err(),
        "Consume must fail when all ledgers are expired"
    );
}

// grant_points_atomic must check wallet.status inside the transaction; a service-layer-only check (outside tx) leaves a TOCTOU window.
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_grant_points_rejected_for_frozen_wallet(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let user_id =
        create_test_user(&ctx.app_state.pool, &realm_id, "regression76c@example.com").await;

    let wallet_id = create_points_wallet(ctx, user_id, &realm_id).await;

    sqlx::query("UPDATE points_wallets SET status = 'frozen' WHERE id = $1")
        .bind(wallet_id)
        .execute(&ctx.app_state.pool)
        .await
        .expect("Failed to freeze wallet");

    let bucket_id: Uuid = sqlx::query_scalar("SELECT bucket_id FROM points_wallets WHERE id = $1")
        .bind(wallet_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .expect("Failed to read frozen wallet bucket_id");

    let input = GrantPointsInput {
        user_id,
        bucket_id,
        source_type: CreditSourceType::AdminGrant,
        amount: 100,
        reason: "regression test: grant to frozen wallet".to_string(),
        source_id: Uuid::now_v7().to_string(),
        validity_days: None,
    };
    let result = ctx
        .app_state
        .points_service
        .grant_points_for_sdk(&realm_id, input)
        .await;

    assert!(
        result.is_err(),
        "grant_points must be rejected for frozen wallet"
    );

    let ledger_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM points_credit_ledger WHERE user_id = $1")
            .bind(user_id)
            .fetch_one(&ctx.app_state.pool)
            .await
            .expect("Failed to count ledgers");

    assert_eq!(
        ledger_count, 0,
        "No ledger should be created for frozen wallet"
    );
}

// Test 4: grant_points rejected for closed wallet (in-tx status check)
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_grant_points_rejected_for_closed_wallet(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let user_id =
        create_test_user(&ctx.app_state.pool, &realm_id, "regression76d@example.com").await;

    let wallet_id = create_points_wallet(ctx, user_id, &realm_id).await;

    sqlx::query("UPDATE points_wallets SET status = 'closed' WHERE id = $1")
        .bind(wallet_id)
        .execute(&ctx.app_state.pool)
        .await
        .expect("Failed to close wallet");

    let bucket_id: Uuid = sqlx::query_scalar("SELECT bucket_id FROM points_wallets WHERE id = $1")
        .bind(wallet_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .expect("Failed to read closed wallet bucket_id");

    let input = GrantPointsInput {
        user_id,
        bucket_id,
        source_type: CreditSourceType::AdminGrant,
        amount: 100,
        reason: "regression test: grant to closed wallet".to_string(),
        source_id: Uuid::now_v7().to_string(),
        validity_days: None,
    };
    let result = ctx
        .app_state
        .points_service
        .grant_points_for_sdk(&realm_id, input)
        .await;

    assert!(
        result.is_err(),
        "grant_points must be rejected for closed wallet"
    );
}
