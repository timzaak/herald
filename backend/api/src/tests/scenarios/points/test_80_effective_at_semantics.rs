// effective_at semantics (point-time). Core claims:
// (3) future-effective active rows are excluded from consumption selection AND derived balance — no leak into any available口径;
// (4) ZERO-DELAY availability (core): a future-effective row becomes available the moment the clock passes effective_at purely via the predicate — no worker/state machine;
// (5) effective_at = NULL ⟺ immediately available (zero regression; the production default).

use crate::tests::helpers::points_helpers::{
    assert_derived_balance, count_future_effective_active_rows,
    create_credit_ledger_entry_with_effective_at, create_test_third_party_identity,
    get_derived_total_balance, get_ledger_by_id,
};
use crate::tests::scenarios::points::fixtures::*;
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use chrono::{Duration, Utc};
use herald_core::domain::common::entities::app_errors::CoreError;
use herald_core::domain::points::dtos::ConsumePointsInput;
use herald_core::domain::points::entities::{CreditSourceType, CreditType};
use test_context::test_context;
use uuid::Uuid;

// US-PU-001/004/005
// The consumption selection and derived-balance predicates share the same effective_at <= NOW() gate — a future-effective row is excluded from BOTH, else "balance you see == balance you can spend" breaks.
#[test_context(TestContext)]
#[tokio::test]
async fn test_future_effective_not_visible_not_consumable(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let user_id = create_test_user(&ctx.app_state.pool, &realm_id, "be-t02-future@exam.com").await;

    let _immediate_id = create_credit_ledger_entry_with_effective_at(
        ctx,
        user_id,
        &realm_id,
        CreditType::TopupCredit,
        CreditSourceType::Topup,
        format!("be-t02-future-imm-{}", Uuid::now_v7()),
        2000,
        None,
        None,
    )
    .await;

    let future_effective = Utc::now() + Duration::days(1);
    let future_id = create_credit_ledger_entry_with_effective_at(
        ctx,
        user_id,
        &realm_id,
        CreditType::TopupCredit,
        CreditSourceType::Topup,
        format!("be-t02-future-next-{}", Uuid::now_v7()),
        3000,
        None,
        Some(future_effective),
    )
    .await;

    assert_derived_balance(ctx, user_id, &realm_id, CreditType::TopupCredit, 2000).await;
    assert_eq!(
        count_future_effective_active_rows(ctx, user_id, &realm_id).await,
        1,
        "exactly one future-effective active row should be present"
    );

    let identity = create_test_third_party_identity(&realm_id);
    let input = ConsumePointsInput {
        user_id: user_id.to_string(),
        client_app_id: ctx._client_app_id.clone(),
        amount: 2500,
        description: Some("be-t02 future-effective exclusion".to_string()),
    };
    let result = ctx
        .app_state
        .points_service
        .consume_points(identity, &realm_id, input)
        .await;

    match result {
        Err(CoreError::BadRequest(msg))
            if msg.contains("Insufficient points balance") || msg.contains("Insufficient") => {}
        other => panic!(
            "consume of 2500 with only 2000 available (3000 future-effective) must fail with \
             Insufficient points; the future row must NOT be spent. got: {:?}",
            other
        ),
    }

    let future = get_ledger_by_id(ctx, future_id).await;
    assert_eq!(
        future.used_amount, 0,
        "future-effective row must not be consumed when effective_at > NOW"
    );
    assert_eq!(
        future.remaining_amount, 3000,
        "future-effective row remaining must be unchanged"
    );
    assert_eq!(
        future.status.as_str(),
        "active",
        "future-effective row stays active (only the predicate excludes it; no state flip)"
    );
}

// Zero-delay availability (THE core point-time claim): a pre-written future-effective row enters the available set purely because the predicate flips when the clock advances —
// no worker, no pending→active state machine. Simulated by UPDATE-ing effective_at to the past (testing.md virtual-clock idiom; no injectable now).
// If availability required a job, this test fails — precisely the regression locked out.
#[test_context(TestContext)]
#[tokio::test]
async fn test_zero_delay_available_advance_clock_only(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let user_id =
        create_test_user(&ctx.app_state.pool, &realm_id, "be-t02-zerodelay@exam.com").await;

    let future_effective = Utc::now() + Duration::days(1);
    let ledger_id = create_credit_ledger_entry_with_effective_at(
        ctx,
        user_id,
        &realm_id,
        CreditType::TopupCredit,
        CreditSourceType::Topup,
        format!("be-t02-zerodelay-{}", Uuid::now_v7()),
        5000,
        None,
        Some(future_effective),
    )
    .await;

    assert_derived_balance(ctx, user_id, &realm_id, CreditType::TopupCredit, 0).await;
    assert_eq!(
        count_future_effective_active_rows(ctx, user_id, &realm_id).await,
        1,
        "row is future-effective before clock advance"
    );

    sqlx::query(
        "UPDATE points_credit_ledger
         SET effective_at = NOW() - INTERVAL '1 second', updated_at = NOW()
         WHERE id = $1",
    )
    .bind(ledger_id)
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to advance effective_at via SQL UPDATE (virtual-clock idiom)");

    assert_derived_balance(ctx, user_id, &realm_id, CreditType::TopupCredit, 5000).await;
    assert_eq!(
        count_future_effective_active_rows(ctx, user_id, &realm_id).await,
        0,
        "row is no longer future-effective after clock advance"
    );

    let identity = create_test_third_party_identity(&realm_id);
    let input = ConsumePointsInput {
        user_id: user_id.to_string(),
        client_app_id: ctx._client_app_id.clone(),
        amount: 5000,
        description: Some("be-t02 zero-delay consume after clock advance".to_string()),
    };
    let result = ctx
        .app_state
        .points_service
        .consume_points(identity, &realm_id, input)
        .await
        .expect("consume after clock advance must succeed — row is now available");
    assert_eq!(
        result.len(),
        1,
        "single-bucket consume produces one per-bucket transaction"
    );

    let ledger = get_ledger_by_id(ctx, ledger_id).await;
    assert_eq!(ledger.used_amount, 5000);
    assert_eq!(ledger.remaining_amount, 0);
}

// effective_at = NULL ⟺ immediately available (zero regression — the production default, column added nullable without backfill);

#[test_context(TestContext)]
#[tokio::test]
async fn test_immediate_available_when_effective_at_null(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let user_id =
        create_test_user(&ctx.app_state.pool, &realm_id, "be-t02-immediate@exam.com").await;

    let _topup = create_credit_ledger_entry_with_effective_at(
        ctx,
        user_id,
        &realm_id,
        CreditType::TopupCredit,
        CreditSourceType::Topup,
        format!("be-t02-imm-topup-{}", Uuid::now_v7()),
        1500,
        None,
        None, // ← NULL: immediately available
    )
    .await;
    let _granted = create_credit_ledger_entry_with_effective_at(
        ctx,
        user_id,
        &realm_id,
        CreditType::GrantedCredit,
        CreditSourceType::AdminGrant,
        format!("be-t02-imm-granted-{}", Uuid::now_v7()),
        4000,
        None,
        None,
    )
    .await;
    let _reg = create_credit_ledger_entry_with_effective_at(
        ctx,
        user_id,
        &realm_id,
        CreditType::RegistrationCredit,
        CreditSourceType::Registration,
        format!("be-t02-imm-reg-{}", Uuid::now_v7()),
        500,
        None,
        None,
    )
    .await;

    assert_derived_balance(ctx, user_id, &realm_id, CreditType::TopupCredit, 1500).await;
    assert_derived_balance(ctx, user_id, &realm_id, CreditType::GrantedCredit, 4000).await;
    assert_derived_balance(ctx, user_id, &realm_id, CreditType::RegistrationCredit, 500).await;

    assert_eq!(
        get_derived_total_balance(ctx, user_id, &realm_id).await,
        1500 + 4000 + 500,
        "total derived available balance must equal sum of all effective_at=NULL rows"
    );
}
