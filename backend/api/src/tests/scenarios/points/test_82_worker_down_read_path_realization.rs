// US-FU-004 场景1.1 (read-path realization when the worker never runs) + realization write-failure fail-loud. Core invariants:
// (1) worker-down still usable — get_balance/consume realize the due period inline (worker is preheat, not a correctness boundary);
// (2) N=3 cap per call; (3) idempotent under concurrency (grant_records UNIQUE + schedule FOR UPDATE); (4) subscription_id IS NULL only (subscriptions are event-driven);
// (5) lead_time=0 (never grants ahead); (6) FAIL-LOUD: realization write failure → DatabaseError (HTTP 500), never masked as BadRequest insufficient points.
// Derived-predicate helpers only; worker never started; clock via SQL UPDATE (test_80 idiom). Fail-loud tests assert service-level errors (get_wallet does not call reconcile_due_for_user).

use crate::tests::helpers::points_helpers::{
    assert_derived_balance, create_free_grant_schedule, create_subscription_grant_schedule,
    create_test_third_party_identity, grant_record_exists,
};
use crate::tests::scenarios::points::fixtures::create_test_user;
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use chrono::{Duration, Utc};
use herald_core::domain::common::entities::app_errors::CoreError;
use herald_core::domain::points::dtos::ConsumePointsInput;
use herald_core::domain::points::entities::CreditType;
use std::sync::Arc;
use test_context::test_context;
use uuid::Uuid;

// Worker 未运行仍可用 (US-FU-004 场景1.1): get_balance/consume synchronously backfill the due period via reconcile_due_for_user (single-user, idempotent, lead_time=0, subscription_id IS NULL only, fail-loud 5xx).
// WHY: GrantScheduler was dead code before this feature and remains a warming path — without read-path reconciliation a free user would see zero balance whenever the worker is down.
// Seeds a due schedule and calls get_balance with NO scheduler; the inline grant + immediate balance is the correctness claim.
#[test_context(TestContext)]
#[tokio::test]
async fn test_free_periodic_worker_down_read_path_realization(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let user_id = create_test_user(
        &ctx.app_state.pool,
        &realm_id,
        "be-t08-fu004-getbalance@exam.com",
    )
    .await;

    let now = Utc::now();
    let points_per_period: i64 = 100;
    let validity_days: i64 = 30;

    let schedule_id = create_free_grant_schedule(
        ctx,
        user_id,
        &realm_id,
        "monthly",
        points_per_period,
        validity_days,
        now - Duration::hours(1),
        0,
        "",
    )
    .await;

    assert_derived_balance(ctx, user_id, &realm_id, CreditType::FreePeriodicCredit, 0).await;
    assert!(
        !grant_record_exists(ctx, schedule_id, 1).await,
        "precondition: no grant_record for period 1 yet"
    );

    let identity = create_test_third_party_identity(&realm_id);
    let balance = ctx
        .app_state
        .points_service
        .get_balance(identity, &realm_id, user_id)
        .await
        .expect("get_balance must succeed — read-path realization is the backstop");

    assert!(
        grant_record_exists(ctx, schedule_id, 1).await,
        "read-path realization must write the period-1 grant_record"
    );

    assert_eq!(
        balance.free_periodic_balance, points_per_period,
        "free_periodic_balance must reflect the just-realized period"
    );
    assert_derived_balance(
        ctx,
        user_id,
        &realm_id,
        CreditType::FreePeriodicCredit,
        points_per_period,
    )
    .await;
}

// Consume also realizes inline (order guarantee: reconcile_due_for_user runs BEFORE the consume transaction opens) — else the first consume of a new period would falsely report insufficient points.

#[test_context(TestContext)]
#[tokio::test]
async fn test_free_periodic_consume_triggers_realization(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let user_id = create_test_user(
        &ctx.app_state.pool,
        &realm_id,
        "be-t08-fu004-consume@exam.com",
    )
    .await;

    let now = Utc::now();
    let points_per_period: i64 = 200;
    let validity_days: i64 = 30;
    let consume_amount: i64 = 50; // <= points_per_period so consume succeeds

    let schedule_id = create_free_grant_schedule(
        ctx,
        user_id,
        &realm_id,
        "monthly",
        points_per_period,
        validity_days,
        now - Duration::hours(1),
        0,
        "",
    )
    .await;

    assert_derived_balance(ctx, user_id, &realm_id, CreditType::FreePeriodicCredit, 0).await;

    let identity = create_test_third_party_identity(&realm_id);
    let input = ConsumePointsInput {
        user_id: user_id.to_string(),
        client_app_id: ctx._client_app_id.clone(),
        amount: consume_amount,
        description: Some("be-t08 consume triggers realization".to_string()),
    };
    let txns = ctx
        .app_state
        .points_service
        .consume_points(identity, &realm_id, input)
        .await
        .expect("consume must succeed — realization runs before the consume transaction");

    assert!(
        grant_record_exists(ctx, schedule_id, 1).await,
        "consume must trigger read-path realization for period 1"
    );
    assert!(
        !txns.is_empty(),
        "consume should produce per-bucket transactions"
    );

    assert_derived_balance(
        ctx,
        user_id,
        &realm_id,
        CreditType::FreePeriodicCredit,
        points_per_period - consume_amount,
    )
    .await;
}

// Concurrent get_balance must NOT double-grant (US-FU-004): idempotency from points_grant_records(schedule_id, period_number) UNIQUE + schedule row FOR UPDATE,
// not test-side serialization — N concurrent futures, exactly ONE ledger row and ONE grant_record afterwards.
// Without either guard, two callers could both observe "no grant yet" and double the grant.
#[test_context(TestContext)]
#[tokio::test]
async fn test_realization_concurrent_no_duplicate_grant(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let user_id =
        create_test_user(&ctx.app_state.pool, &realm_id, "be-t08-concurrent@exam.com").await;

    let now = Utc::now();
    let points_per_period: i64 = 100;
    let validity_days: i64 = 30;

    let schedule_id = create_free_grant_schedule(
        ctx,
        user_id,
        &realm_id,
        "monthly",
        points_per_period,
        validity_days,
        now - Duration::minutes(1),
        0,
        "",
    )
    .await;

    let points_service = Arc::clone(&ctx.app_state.points_service);
    let realm_id_clone = realm_id.clone();
    let n = 8;
    let mut handles = Vec::with_capacity(n);
    for _ in 0..n {
        let svc = Arc::clone(&points_service);
        let realm = realm_id_clone.clone();
        handles.push(tokio::spawn(async move {
            let identity = create_test_third_party_identity(&realm);
            let _ = svc.get_balance(identity, &realm, user_id).await;
        }));
    }
    for h in handles {
        let _ = h.await;
    }

    let grant_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::BIGINT FROM points_grant_records
         WHERE schedule_id = $1 AND period_number = 1",
    )
    .bind(schedule_id)
    .fetch_one(&ctx.app_state.pool)
    .await
    .expect("count grant_records");
    assert_eq!(
        grant_count, 1,
        "concurrent realization must produce exactly ONE grant_record for period 1, got {}",
        grant_count
    );

    let ledger_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::BIGINT FROM points_credit_ledger
         WHERE user_id = $1 AND realm_id = $2
           AND credit_type = 'free_periodic_credit'
           AND source_id LIKE 'distribution:%'",
    )
    .bind(user_id)
    .bind(&realm_id)
    .fetch_one(&ctx.app_state.pool)
    .await
    .expect("count free_periodic ledger");
    assert_eq!(
        ledger_count, 1,
        "concurrent realization must produce exactly ONE ledger row for period 1, got {}",
        ledger_count
    );

    assert_derived_balance(
        ctx,
        user_id,
        &realm_id,
        CreditType::FreePeriodicCredit,
        points_per_period,
    )
    .await;
}

// 兑现期数上限 N=3 (US-FU-004): a single request must not write unbounded rows when many schedules are overdue — lock contention/transaction size/tail latency;
// seeds 5 due schedules, one get_balance, asserts ≤3 grant_records. Cap granularity: ONE period per schedule per call, so the cap = "≤3 schedules per call";
// a single long-overdue schedule yields exactly 1 ledger row per call regardless.
#[test_context(TestContext)]
#[tokio::test]
async fn test_realization_period_cap_n(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let user_id = create_test_user(&ctx.app_state.pool, &realm_id, "be-t08-cap-n@exam.com").await;

    let now = Utc::now();
    let points_per_period: i64 = 50;
    let validity_days: i64 = 30;

    let mut schedule_ids = Vec::with_capacity(5);
    for i in 0..5 {
        let schedule_id = create_free_grant_schedule(
            ctx,
            user_id,
            &realm_id,
            "monthly",
            points_per_period,
            validity_days,
            now - Duration::hours(2) - Duration::minutes(i),
            0,
            "",
        )
        .await;
        schedule_ids.push(schedule_id);
    }

    let identity = create_test_third_party_identity(&realm_id);
    let _ = ctx
        .app_state
        .points_service
        .get_balance(identity, &realm_id, user_id)
        .await
        .expect("get_balance must succeed (5 due schedules, all valid)");

    let granted_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::BIGINT FROM points_grant_records
         WHERE user_id = $1 AND realm_id = $2 AND period_number = 1
           AND schedule_id = ANY($3)",
    )
    .bind(user_id)
    .bind(&realm_id)
    .bind(&schedule_ids)
    .fetch_one(&ctx.app_state.pool)
    .await
    .expect("count grant_records across seeded schedules");

    assert!(
        granted_count <= 3,
        "read-path realization cap (N=3) violated: {} schedules granted in one call, expected ≤ 3",
        granted_count
    );
    assert!(
        granted_count >= 1,
        "read-path realization should have made progress on at least one schedule, got {}",
        granted_count
    );

    let identity2 = create_test_third_party_identity(&realm_id);
    let _ = ctx
        .app_state
        .points_service
        .get_balance(identity2, &realm_id, user_id)
        .await
        .expect("second get_balance must succeed");
    let granted_count_after_second: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::BIGINT FROM points_grant_records
         WHERE user_id = $1 AND realm_id = $2 AND period_number = 1
           AND schedule_id = ANY($3)",
    )
    .bind(user_id)
    .bind(&realm_id)
    .bind(&schedule_ids)
    .fetch_one(&ctx.app_state.pool)
    .await
    .expect("count grant_records after second call");
    assert!(
        granted_count_after_second >= granted_count,
        "second call should not regress granted count"
    );
}

// lead_time=0 (US-FU-004): realization is a catch-up path, never a pre-grant — the worker pre-grants with a lead_time map, the read path only catches up next_grant_time <= now;
// else a request right after sign-up would grant next month early, breaking cadence and next_grant_time analytics. Seeds next_grant_time = now+1h, asserts untouched.
#[test_context(TestContext)]
#[tokio::test]
async fn test_realization_lead_time_zero_no_advance(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let user_id =
        create_test_user(&ctx.app_state.pool, &realm_id, "be-t08-lead-zero@exam.com").await;

    let now = Utc::now();
    let points_per_period: i64 = 100;
    let validity_days: i64 = 30;

    let schedule_id = create_free_grant_schedule(
        ctx,
        user_id,
        &realm_id,
        "daily",
        points_per_period,
        validity_days,
        now + Duration::hours(1),
        0,
        "",
    )
    .await;

    let identity = create_test_third_party_identity(&realm_id);
    let balance = ctx
        .app_state
        .points_service
        .get_balance(identity, &realm_id, user_id)
        .await
        .expect("get_balance must succeed (no due schedule ⟹ pure read)");

    assert!(
        !grant_record_exists(ctx, schedule_id, 1).await,
        "lead_time=0: realization must NOT pre-grant a not-yet-due schedule"
    );

    assert_eq!(
        balance.free_periodic_balance, 0,
        "no balance should be visible for a not-yet-due schedule"
    );
    assert_derived_balance(ctx, user_id, &realm_id, CreditType::FreePeriodicCredit, 0).await;
}

// 兑现仅 subscription_id IS NULL (US-PU-010 场景1): the request path cannot know whether a renewal was actually paid — guessing would hand credits to silently-failed renewals;
// subscriptions route through event-driven chained pre-grant (handle_subscription_paid writes period N + pre-grants N+1) and are excluded from read-path realization.
// Seeds a due subscription schedule and asserts the read path leaves it alone.
#[test_context(TestContext)]
#[tokio::test]
async fn test_realization_skips_subscription_schedule(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let user_id =
        create_test_user(&ctx.app_state.pool, &realm_id, "be-t08-skip-sub@exam.com").await;

    let now = Utc::now();
    let points_per_period: i64 = 500;
    let subscription_id = Uuid::now_v7();

    let schedule_id = create_subscription_grant_schedule(
        ctx,
        user_id,
        &realm_id,
        subscription_id,
        "ent:pro-monthly",
        points_per_period,
        now - Duration::hours(1), // due
        now - Duration::hours(1), // base_time
        0,                        // granted_periods
    )
    .await;

    let identity = create_test_third_party_identity(&realm_id);
    let balance = ctx
        .app_state
        .points_service
        .get_balance(identity, &realm_id, user_id)
        .await
        .expect("get_balance must succeed (no due FREE schedule ⟹ pure read)");

    assert!(
        !grant_record_exists(ctx, schedule_id, 1).await,
        "read-path realization must NOT grant a subscription-bound schedule"
    );

    assert_eq!(
        balance.subscription_balance, 0,
        "subscription_balance must remain 0 — read path does not realize subscription schedules"
    );
    assert_derived_balance(ctx, user_id, &realm_id, CreditType::SubscriptionCredit, 0).await;
}

// Fail-loud (US-FU-004): a realization WRITE failure must surface as a system error, never be masked as user-visible "low balance" or silently return stale balance.
// Injection: due free schedule with points_per_period = 0 (its own CHECK allows 0) → the realization INSERT violates the ledger CHECK granted_amount > 0 (20260211_billing.sql:263) →
// pregrant_next_period_atomic wraps it in CoreError::DatabaseError → reconcile_due_for_user propagates unchanged → get_balance returns it. A REAL DB constraint violation, not a mock.
// Service-direct evidence: the HTTP get_wallet route does not call reconcile_due_for_user; DatabaseError maps to HTTP 500 via app_errors.rs::status_code().
#[test_context(TestContext)]
#[tokio::test]
async fn test_realization_failure_fail_loud_get_balance_5xx(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let user_id = create_test_user(
        &ctx.app_state.pool,
        &realm_id,
        "be-t08-fail-loud-get@exam.com",
    )
    .await;

    let now = Utc::now();
    let validity_days: i64 = 30;

    let schedule_id = create_free_grant_schedule(
        ctx,
        user_id,
        &realm_id,
        "monthly",
        0, // ← drives the INSERT to violate granted_amount > 0
        validity_days,
        now - Duration::hours(1),
        0,
        "",
    )
    .await;

    assert!(
        !grant_record_exists(ctx, schedule_id, 1).await,
        "precondition: no grant_record yet"
    );

    let identity = create_test_third_party_identity(&realm_id);
    let result = ctx
        .app_state
        .points_service
        .get_balance(identity, &realm_id, user_id)
        .await;

    let err = result.expect_err(
        "get_balance MUST fail loud when realization write fails — silently returning the old \
         balance would mask a system fault as stale data",
    );

    match &err {
        CoreError::DatabaseError(_) => { /* expected */ }
        CoreError::BadRequest(msg) => panic!(
            "fail-loud violation: get_balance returned BadRequest (400) with message {:?} — \
             DatabaseError (500) was expected. This means the realization write fault was \
             rewritten to a user-visible business error, masking a system fault.",
            msg
        ),
        other => panic!(
            "fail-loud violation: expected CoreError::DatabaseError (maps to HTTP 500), got {:?}. \
             The error variant determines the HTTP status code; only DatabaseError surfaces as 5xx.",
            other
        ),
    }

    // (c) The error message must NOT mention "insufficient" — that wording
    //     is the user-visible signal for "low balance" (InsufficientBalance
    //     semantics). A write fault must not be disguised as such.
    let msg = match err {
        CoreError::DatabaseError(m) => m,
        _ => unreachable!("checked above"),
    };
    let lower = msg.to_lowercase();
    assert!(
        !lower.contains("insufficient"),
        "fail-loud violation: DatabaseError message must not contain 'insufficient' (would \
         masquerade as InsufficientBalance). Got message: {:?}",
        msg
    );

    // (d) No grant_record was written — the transaction rolled back.
    assert!(
        !grant_record_exists(ctx, schedule_id, 1).await,
        "no grant_record should survive a failed realization (transaction must roll back)"
    );
}

// US-PU-010：SDK 消费入口同样 fail-loud——consume 事务内的前置 realization 步骤写入失败必须冒泡为 DatabaseError（5xx），
// 不得伪造 insufficient_points/BadRequest（若 realization 被静默跳过而余额为 0，自然响应恰是 insufficient points——那正是要防的错误路径）。
// 失败传播路径与上方 get_balance fail-loud 测试同机制同理由（service-direct Err）。
#[test_context(TestContext)]
#[tokio::test]
async fn test_realization_failure_consume_fail_loud(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let user_id = create_test_user(
        &ctx.app_state.pool,
        &realm_id,
        "be-t08-fail-loud-consume@exam.com",
    )
    .await;

    let now = Utc::now();
    let validity_days: i64 = 30;

    // Same fault-injection shape as the get_balance test: due schedule with
    // points_per_period = 0 → realization INSERT violates granted_amount > 0.
    let schedule_id = create_free_grant_schedule(
        ctx,
        user_id,
        &realm_id,
        "monthly",
        0,
        validity_days,
        now - Duration::hours(1),
        0,
        "",
    )
    .await;

    // Sanity: precondition (no prior grant_record).
    assert!(
        !grant_record_exists(ctx, schedule_id, 1).await,
        "precondition: no grant_record yet"
    );

    let identity = create_test_third_party_identity(&realm_id);
    let input = ConsumePointsInput {
        user_id: user_id.to_string(),
        client_app_id: ctx._client_app_id.clone(),
        amount: 10, // any positive amount; consume will never reach the
        // availability check because realization fails first
        description: Some("be-t08 consume fail-loud".to_string()),
    };
    let result = ctx
        .app_state
        .points_service
        .consume_points(identity, &realm_id, input)
        .await;

    // (a) consume returns Err — it did NOT swallow the realization fault
    //     and report "insufficient points" (which would be the response if
    //     realization were silently skipped and the user had 0 balance).
    let err = result.expect_err(
        "consume MUST fail loud when the前置 realization write fails — returning InsufficientBalance \
         would disguise the system fault as the user's 'low balance'",
    );

    // (b) The error variant is DatabaseError (HTTP 500), not BadRequest
    //     (the variant `insufficient_points` → 400 maps to).
    match &err {
        CoreError::DatabaseError(_) => { /* expected */ }
        CoreError::BadRequest(msg) => {
            let lower = msg.to_lowercase();
            if lower.contains("insufficient") {
                panic!(
                    "fail-loud violation: consume returned InsufficientBalance (BadRequest 400) \
                     with message {:?} when the actual cause was a realization write fault. \
                     DatabaseError (500) was expected.",
                    msg
                );
            }
            panic!(
                "fail-loud violation: consume returned BadRequest (400) with message {:?}; \
                 DatabaseError (500) was expected for a realization write fault.",
                msg
            );
        }
        other => panic!(
            "fail-loud violation: expected CoreError::DatabaseError (HTTP 500), got {:?}",
            other
        ),
    }

    assert!(
        !grant_record_exists(ctx, schedule_id, 1).await,
        "no grant_record should survive a failed realization"
    );
}
