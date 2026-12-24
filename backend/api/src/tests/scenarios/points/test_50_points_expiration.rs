// Points expiration tests (US-PO-06: expired points automatically revoked).

use crate::tests::helpers::points_helpers::*;
use crate::tests::scenarios::points::fixtures::*;
use crate::tests::schema_test_context::SchemaTestContext;
use chrono::{Duration, Utc};
use herald_core::domain::points::ExpirationService;
use herald_core::domain::points::dtos::ConsumePointsInput;
use herald_core::domain::points::entities::{CreditSourceType, CreditType};
use test_context::test_context;
use uuid::Uuid;

// US-PO-06
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_expired_points_cannot_consume(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let user_id = create_test_user(&ctx.app_state.pool, &realm_id, "user@example.com").await;
    let plan_id = Uuid::now_v7();

    create_points_wallet(ctx, user_id, &realm_id).await;

    let expired_at = Utc::now() - Duration::days(10);
    let expired_ledger_id = create_credit_ledger_entry_v2(
        ctx,
        user_id,
        &realm_id,
        CreditType::SubscriptionCredit,
        CreditSourceType::SubscriptionInitial,
        plan_id.to_string(),
        10000,
        Some(expired_at),
    )
    .await;

    sqlx::query(
        "UPDATE points_credit_ledger
         SET status = 'expired',
             revoked_amount = granted_amount,
             updated_at = NOW()
         WHERE id = $1",
    )
    .bind(expired_ledger_id)
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to mark expired ledger as expired");

    let topup_ledger_id = create_credit_ledger_entry_v2(
        ctx,
        user_id,
        &realm_id,
        CreditType::TopupCredit,
        CreditSourceType::Topup,
        Uuid::now_v7().to_string(),
        5000,
        None,
    )
    .await;

    let identity = create_test_third_party_identity(&realm_id);
    let input = ConsumePointsInput {
        user_id: user_id.to_string(),
        client_app_id: ctx._client_app_id.clone(),
        amount: 5000,
        description: Some("test_consumption".to_string()),
    };
    let result = ctx
        .app_state
        .points_service
        .consume_points(identity, &realm_id, input)
        .await;

    assert!(result.is_ok(), "Should consume available topup credits");

    let transaction = &result.unwrap()[0];
    assert_eq!(
        transaction.amount, -5000,
        "Should record a 5000-point consumption from topup credits"
    );

    let expired_ledger = get_ledger_by_id(ctx, expired_ledger_id).await;
    assert_eq!(
        expired_ledger.remaining_amount, 0,
        "Expired credits should remain unavailable after expiration"
    );
    assert_eq!(expired_ledger.used_amount, 0, "No usage of expired credits");
    assert_eq!(
        expired_ledger.revoked_amount, 10000,
        "Expired credits should be fully revoked"
    );

    let topup_ledger = get_ledger_by_id(ctx, topup_ledger_id).await;
    assert_eq!(topup_ledger.remaining_amount, 0, "Topup credits consumed");
    assert_eq!(topup_ledger.used_amount, 5000, "Topup credits fully used");
}

// Expiration regression (P0 + risk P1). WHY:
// (a) the job sweeps status='active' AND expires_at<=NOW() AND remaining>0 — a future-effective row is never swept (expires_at>=effective_at per CHECK; the job never mentions effective_at);
// (b) derived balance drops expired rows via the predicate alone — correctness does NOT depend on the job having marked them;
// (c) future effective_at AND future expires_at is doubly protected (neither swept nor available);
// helper policy: derived-balance helpers only — legacy helpers touch dropped points_wallets balance columns.

async fn ledger_status(ctx: &SchemaTestContext, ledger_id: Uuid) -> String {
    let (status,): (String,) =
        sqlx::query_as("SELECT status::text FROM points_credit_ledger WHERE id = $1")
            .bind(ledger_id)
            .fetch_one(&ctx.app_state.pool)
            .await
            .expect("Failed to fetch ledger status");
    status
}

// Test #1: job sweeps past-expired but NOT future-effective rows (US-PO-06, risk P1).
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_expiration_job_skips_future_effective_rows(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let user_id =
        create_test_user(&ctx.app_state.pool, &realm_id, "t07-exp-skip@example.com").await;
    create_points_wallet(ctx, user_id, &realm_id).await;

    let now = Utc::now();

    let expired_row = create_credit_ledger_entry_with_effective_at(
        ctx,
        user_id,
        &realm_id,
        CreditType::TopupCredit,
        CreditSourceType::Topup,
        Uuid::now_v7().to_string(),
        1_000,
        Some(now - Duration::days(1)), // expires_at in the past
        None,                          // effective_at NULL ⟹ immediately available
    )
    .await;

    let future_row = create_credit_ledger_entry_with_effective_at(
        ctx,
        user_id,
        &realm_id,
        CreditType::SubscriptionCredit,
        CreditSourceType::SubscriptionRenewal,
        Uuid::now_v7().to_string(),
        2_000,
        Some(now + Duration::days(30)), // expires_at in the future
        Some(now + Duration::days(1)),  // effective_at in the future
    )
    .await;

    assert_eq!(ledger_status(ctx, expired_row).await, "active");
    assert_eq!(ledger_status(ctx, future_row).await, "active");

    let expiration_service = ExpirationService::new(ctx.app_state.points_repository.clone());
    let summary = expiration_service
        .scan_and_expire_points(100)
        .await
        .expect("expiration job should succeed");

    assert_eq!(
        summary.expired_count, 1,
        "only the past-expired row should be swept; the future-effective row \
         has expires_at in the future and must NOT be touched"
    );
    assert_eq!(
        ledger_status(ctx, expired_row).await,
        "expired",
        "past-expired row must be marked expired by the job"
    );
    assert_eq!(
        ledger_status(ctx, future_row).await,
        "active",
        "future-effective row must remain active — its expires_at is in the \
         future (effective_at <= expires_at invariant), so the job's \
         `expires_at <= NOW()` predicate does not match it"
    );
    assert_eq!(
        count_future_effective_active_rows(ctx, user_id, &realm_id).await,
        1,
        "the future-effective active row must still be present and active"
    );
}

// Test #2: derived balance excludes expired rows even before the job marks them (US-PU-001「正确性不依赖」+ 派生余额=可消费额).
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_derived_balance_excludes_expired_rows(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let user_id = create_test_user(
        &ctx.app_state.pool,
        &realm_id,
        "t07-derived-excl@example.com",
    )
    .await;
    create_points_wallet(ctx, user_id, &realm_id).await;

    let now = Utc::now();

    let _expired_row = create_credit_ledger_entry_with_effective_at(
        ctx,
        user_id,
        &realm_id,
        CreditType::TopupCredit,
        CreditSourceType::Topup,
        Uuid::now_v7().to_string(),
        1_000,
        Some(now - Duration::days(1)), // expired
        None,                          // immediately available (ignoring expiry)
    )
    .await;

    let _available_row = create_credit_ledger_entry_with_effective_at(
        ctx,
        user_id,
        &realm_id,
        CreditType::TopupCredit,
        CreditSourceType::Topup,
        Uuid::now_v7().to_string(),
        3_000,
        Some(now + Duration::days(30)), // valid
        None,                           // immediately available
    )
    .await;

    assert_eq!(
        ledger_status(ctx, _expired_row).await,
        "active",
        "precondition: row is still active (job not run yet)"
    );
    assert_derived_balance(ctx, user_id, &realm_id, CreditType::TopupCredit, 3_000).await;
}

// Test #3: a purely future-effective row is neither swept nor available (doubly protected; risk P1).
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_future_effective_row_with_future_expires_not_scanned(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let user_id = create_test_user(
        &ctx.app_state.pool,
        &realm_id,
        "t07-pure-future@example.com",
    )
    .await;
    create_points_wallet(ctx, user_id, &realm_id).await;

    let now = Utc::now();

    let future_row = create_credit_ledger_entry_with_effective_at(
        ctx,
        user_id,
        &realm_id,
        CreditType::SubscriptionCredit,
        CreditSourceType::SubscriptionInitial,
        Uuid::now_v7().to_string(),
        5_000,
        Some(now + Duration::days(30)), // future expires_at
        Some(now + Duration::days(1)),  // future effective_at
    )
    .await;

    assert_derived_balance(ctx, user_id, &realm_id, CreditType::SubscriptionCredit, 0).await;

    let expiration_service = ExpirationService::new(ctx.app_state.points_repository.clone());
    let summary = expiration_service
        .scan_and_expire_points(100)
        .await
        .expect("expiration job should succeed");

    assert_eq!(
        summary.expired_count, 0,
        "no rows should be swept — the only row has a future expires_at"
    );
    assert_eq!(
        ledger_status(ctx, future_row).await,
        "active",
        "future-effective row must remain active"
    );
    assert_eq!(
        count_future_effective_active_rows(ctx, user_id, &realm_id).await,
        1,
        "future-effective active row must still be present"
    );
    assert_derived_balance(ctx, user_id, &realm_id, CreditType::SubscriptionCredit, 0).await;
}

// Test #4: zero-regression — effective_at=NULL behaves identically to pre-point-time for sweep and derived balance (P0).
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_expiration_with_effective_at_null_zero_regression(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let user_id = create_test_user(
        &ctx.app_state.pool,
        &realm_id,
        "t07-null-regress@example.com",
    )
    .await;
    create_points_wallet(ctx, user_id, &realm_id).await;

    let now = Utc::now();

    let past_expire_row = create_credit_ledger_entry_with_effective_at(
        ctx,
        user_id,
        &realm_id,
        CreditType::TopupCredit,
        CreditSourceType::Topup,
        Uuid::now_v7().to_string(),
        1_000,
        Some(now - Duration::days(1)), // past expires_at
        None,                          // effective_at NULL — zero-regression shape
    )
    .await;
    let future_expire_row = create_credit_ledger_entry_with_effective_at(
        ctx,
        user_id,
        &realm_id,
        CreditType::TopupCredit,
        CreditSourceType::Topup,
        Uuid::now_v7().to_string(),
        4_000,
        Some(now + Duration::days(30)), // future expires_at
        None,                           // effective_at NULL — zero-regression shape
    )
    .await;

    assert_derived_balance(ctx, user_id, &realm_id, CreditType::TopupCredit, 4_000).await;
    assert_eq!(
        count_future_effective_active_rows(ctx, user_id, &realm_id).await,
        0,
        "no future-effective rows — all effective_at IS NULL"
    );

    let expiration_service = ExpirationService::new(ctx.app_state.points_repository.clone());
    let summary = expiration_service
        .scan_and_expire_points(100)
        .await
        .expect("expiration job should succeed");

    assert_eq!(
        summary.expired_count, 1,
        "only the past-expired row is swept"
    );
    assert_eq!(
        ledger_status(ctx, past_expire_row).await,
        "expired",
        "past-expired row is swept (zero-regression: same as pre-point-time)"
    );
    assert_eq!(
        ledger_status(ctx, future_expire_row).await,
        "active",
        "future-expired row remains active"
    );
    assert_derived_balance(ctx, user_id, &realm_id, CreditType::TopupCredit, 4_000).await;
}
