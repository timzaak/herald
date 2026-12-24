// DB-level idempotency guards: grant_points_internal (no duplicate ledger rows), revoke_quota_entitlement (idempotent by (realm,user,bucket,type,source_id)),
// revoke_topup_proportional_atomic (no duplicate revocation); subscription grants idempotent via the UNIQUE (…, idempotency_key) constraint on points_quota_entitlements.

use crate::tests::helpers::points_helpers::*;
use crate::tests::scenarios::points::fixtures::*;
use crate::tests::schema_test_context::SchemaTestContext;
use herald_core::domain::points::dtos::RevokePointsOutput;
use herald_core::domain::points::entities::{
    CreditSourceType, CreditType, QuotaEntitlementStatus, QuotaSourceType,
};
use herald_core::domain::points::ports::PointsRepository;
use test_context::test_context;
use uuid::Uuid;

/// Seeds a subscription row bound to the realm's legacy test bucket (so the schedule's subscription_id is known ahead of the service call).
async fn seed_subscription_row_77(
    ctx: &mut SchemaTestContext,
    user_id: Uuid,
    realm_id: &str,
    entitlement_key: &str,
) -> Uuid {
    let subscription_id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO subscription
            (id, realm_id, user_id, status, entitlement_key,
             external_subscription_id, external_product_id, payment_provider,
             current_period_start, current_period_end, cancel_at_period_end,
             created_at, updated_at, billing_type)
         VALUES ($1, $2, $3, 'active', $4, $5, $6, 'creem',
                 NOW(), NOW() + INTERVAL '30 days', false, NOW(), NOW(), 'recurring')",
    )
    .bind(subscription_id)
    .bind(realm_id)
    .bind(user_id)
    .bind(entitlement_key)
    .bind(format!("sub_be_t04_77_{}", subscription_id))
    .bind(format!("prod_be_t04_{}", entitlement_key))
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to seed subscription row for idempotency test");
    subscription_id
}

// Retrying a grant-points request with the same explicit idempotency key must not create a duplicate ledger or inflate balance (grant_points_atomic guard).
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_grant_idempotency_prevents_duplicate_ledger(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let user_id =
        create_test_user(&ctx.app_state.pool, &realm_id, "idempotency77a@example.com").await;

    create_points_wallet(ctx, user_id, &realm_id).await;

    let source_id = Uuid::now_v7().to_string();
    let idempotency_key = format!("grant:AdminGrant:{}", source_id);

    // Grant/revoke require an explicit bucket_id: the wallet lives on the realm's legacy bucket, so grant/replay/read must all target that SAME bucket —
    // otherwise the grant silently lands on a second pool while the unscoped read stays on the empty legacy wallet. This test is about idempotency, not routing.
    use crate::tests::helpers::points_helpers::ensure_test_bucket_for_realm;
    let bucket_id = ensure_test_bucket_for_realm(&ctx.app_state.pool, &realm_id).await;

    let result1 = ctx
        .app_state
        .points_service
        .grant_points_internal(
            &realm_id,
            user_id,
            bucket_id,
            CreditType::GrantedCredit,
            CreditSourceType::AdminGrant,
            500,
            None,
            None,
            Some(source_id.clone()),
            Some("idempotency test: first grant".to_string()),
            Some(idempotency_key.clone()),
        )
        .await;

    assert!(result1.is_ok(), "First grant should succeed: {:?}", result1);

    let result2 = ctx
        .app_state
        .points_service
        .grant_points_internal(
            &realm_id,
            user_id,
            bucket_id,
            CreditType::GrantedCredit,
            CreditSourceType::AdminGrant,
            500,
            None,
            None,
            Some(source_id.clone()),
            Some("idempotency test: duplicate grant".to_string()),
            Some(idempotency_key),
        )
        .await;

    assert!(
        result2.is_ok(),
        "Second grant should succeed (idempotent response): {:?}",
        result2
    );

    let ledgers = get_user_ledgers(ctx, user_id).await;
    let non_idempotency_ledgers: Vec<_> = ledgers
        .iter()
        .filter(|l| l.source_id != "idempotency")
        .collect();

    assert_eq!(
        non_idempotency_ledgers.len(),
        1,
        "Exactly one real ledger should exist (no duplicates)"
    );
    assert_eq!(
        non_idempotency_ledgers[0].granted_amount, 500,
        "Real ledger should have granted_amount=500"
    );

    let balance: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(l.remaining_amount) FILTER (
                    WHERE l.status = 'active' AND l.remaining_amount > 0
                      AND (l.effective_at IS NULL OR l.effective_at <= NOW())
                      AND (l.expires_at  IS NULL OR l.expires_at  >  NOW())
                ), 0)::BIGINT
         FROM points_wallets w
         LEFT JOIN points_credit_ledger l
           ON l.realm_id = w.realm_id AND l.user_id = w.user_id AND l.bucket_id = w.bucket_id
         WHERE w.user_id = $1 AND w.realm_id = $2
         GROUP BY w.id",
    )
    .bind(user_id)
    .bind(&realm_id)
    .fetch_one(&ctx.app_state.pool)
    .await
    .expect("Failed to fetch wallet balance");

    assert_eq!(
        balance, 500,
        "Wallet balance should be 500 (not inflated by duplicate grant)"
    );
}

// Retrying a subscription-credit revocation with the same source_id must not duplicate or alter the revoked entitlement (revoke_quota_entitlement).
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_revoke_subscription_quota_entitlement_idempotency(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let user_id =
        create_test_user(&ctx.app_state.pool, &realm_id, "idempotency77b@example.com").await;

    create_points_wallet(ctx, user_id, &realm_id).await;

    let bucket_id = ensure_test_bucket_for_realm(&ctx.app_state.pool, &realm_id).await;
    let source_id = Uuid::now_v7().to_string();
    let now = chrono::Utc::now();

    grant_quota_entitlement_for_test(
        ctx,
        &realm_id,
        user_id,
        bucket_id,
        CreditType::SubscriptionCredit,
        QuotaSourceType::SubscriptionInitial,
        &source_id,
        &[(2_592_000, 1_000, "period")],
        now - chrono::Duration::hours(1),
        Some(now + chrono::Duration::days(30)),
    )
    .await;

    let result1 = ctx
        .app_state
        .subscription_service
        .revoke_quota_entitlement(
            &realm_id,
            user_id,
            bucket_id,
            CreditType::SubscriptionCredit,
            &source_id,
            now,
        )
        .await;
    assert!(
        result1.is_ok(),
        "First revoke should succeed: {:?}",
        result1
    );

    let entitlements_after_first =
        get_user_quota_entitlements(ctx, user_id, CreditType::SubscriptionCredit).await;
    assert_eq!(
        entitlements_after_first.len(),
        1,
        "Exactly one subscription entitlement should exist after first revoke"
    );
    assert_eq!(
        entitlements_after_first[0].status,
        QuotaEntitlementStatus::Revoked,
        "Entitlement should be revoked after first call"
    );
    assert!(
        entitlements_after_first[0].effective_until.is_some(),
        "Revoked entitlement should have effective_until set"
    );

    let result2 = ctx
        .app_state
        .subscription_service
        .revoke_quota_entitlement(
            &realm_id,
            user_id,
            bucket_id,
            CreditType::SubscriptionCredit,
            &source_id,
            now,
        )
        .await;
    assert!(
        result2.is_ok(),
        "Second revoke should succeed (idempotent response): {:?}",
        result2
    );

    let entitlements_after_second =
        get_user_quota_entitlements(ctx, user_id, CreditType::SubscriptionCredit).await;
    assert_eq!(
        entitlements_after_second.len(),
        1,
        "No duplicate entitlement should be created on duplicate revoke"
    );
    assert_eq!(
        entitlements_after_second[0].status,
        QuotaEntitlementStatus::Revoked,
        "Entitlement should stay revoked after second call"
    );
}

// Retrying a topup proportional revocation with the same refund_id must not revoke additional credits ("refund:topup:{refund_id}").
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_revoke_topup_proportional_idempotency(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let user_id =
        create_test_user(&ctx.app_state.pool, &realm_id, "idempotency77c@example.com").await;

    create_points_wallet(ctx, user_id, &realm_id).await;

    let source_id = Uuid::now_v7().to_string();
    let ledger_id = create_credit_ledger_entry_v2(
        ctx,
        user_id,
        &realm_id,
        CreditType::TopupCredit,
        CreditSourceType::Topup,
        source_id,
        2000,
        None,
    )
    .await;

    let refund_id = Uuid::now_v7().to_string();

    // Revoke requires an explicit bucket_id: the ledger lives on the realm's legacy bucket and revoke_topup_proportional_atomic scopes by bucket_id —
    // revoking on any other bucket finds nothing. Target the SAME bucket so this exercises revoke idempotency, not routing.
    use crate::tests::helpers::points_helpers::ensure_test_bucket_for_realm;
    let topup_bucket_id = ensure_test_bucket_for_realm(&ctx.app_state.pool, &realm_id).await;

    let result1: Result<RevokePointsOutput, _> = ctx
        .app_state
        .points_repository
        .revoke_topup_proportional_atomic(
            &realm_id,
            user_id,
            topup_bucket_id,
            1000, // refund_amount
            2000, // original_payment_amount
            &refund_id,
        )
        .await;

    assert!(
        result1.is_ok(),
        "First topup revoke should succeed: {:?}",
        result1
    );
    let output1 = result1.unwrap();
    assert!(
        output1.total_revoked > 0,
        "First revoke should revoke some credits, got {}",
        output1.total_revoked
    );

    let ledger = get_ledger_by_id(ctx, ledger_id).await;
    assert!(
        ledger.revoked_amount > 0,
        "Ledger should show some revoked amount after first revoke"
    );

    let revocation_count_before = get_revocation_records(ctx, user_id).await.len();

    let result2: Result<RevokePointsOutput, _> = ctx
        .app_state
        .points_repository
        .revoke_topup_proportional_atomic(
            &realm_id,
            user_id,
            topup_bucket_id,
            1000, // refund_amount
            2000, // original_payment_amount
            &refund_id,
        )
        .await;

    assert!(
        result2.is_ok(),
        "Second topup revoke should succeed (idempotent response): {:?}",
        result2
    );
    let output2 = result2.unwrap();
    assert_eq!(
        output2.total_revoked, 0,
        "Second revoke should return total_revoked=0 (idempotent)"
    );
    assert!(
        output2.ledger_ids.is_empty(),
        "Second revoke should return empty ledger_ids"
    );

    let revocation_count_after = get_revocation_records(ctx, user_id).await.len();
    assert_eq!(
        revocation_count_before, revocation_count_after,
        "No new revocation record should be created on duplicate call"
    );
}

// Two defense-in-depth idempotency layers (must hold independently):
// (1) PERIOD/SCHEDULE: points_grant_records(schedule_id, period_number) UNIQUE — pre-grant path and renewal webhook converge here; a duplicate is rejected and treated as no-re-grant;
// (2) PROVIDER EVENT: the webhook layer caches creem_{event_id} — duplicate deliveries never re-enter handle_subscription_paid.

/// US-EM-004 场景2
/// The (schedule_id, period_number) UNIQUE constraint is the single source of truth: a second insert MUST be rejected at the DB level.
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_period_schedule_business_idempotency_dedup(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let user_id = create_test_user(
        &ctx.app_state.pool,
        &realm_id,
        "be_t04_period_dedup@example.com",
    )
    .await;

    let entitlement_key = format!("be-t04-dedup-{}", Uuid::now_v7());
    let points_per_period: i64 = 600;

    crate::tests::helpers::webhook_helpers::setup_test_entitlement_mapping_for_webhook(
        ctx,
        &realm_id,
        "creem",
        &format!("prod_be_t04_{}", entitlement_key),
        &entitlement_key,
        points_per_period,
        true,
        true,
    )
    .await;

    let subscription_id = seed_subscription_row_77(ctx, user_id, &realm_id, &entitlement_key).await;

    let now = chrono::Utc::now();
    let first_period_start = now - chrono::Duration::days(30);
    let period_start = now;

    let schedule_id = create_subscription_grant_schedule(
        ctx,
        user_id,
        &realm_id,
        subscription_id,
        &entitlement_key,
        points_per_period,
        period_start,
        first_period_start,
        0,
    )
    .await;

    let ledger_id = create_credit_ledger_entry_with_effective_at(
        ctx,
        user_id,
        &realm_id,
        CreditType::SubscriptionCredit,
        CreditSourceType::SubscriptionRenewal,
        format!("schedule:{}:period:2", schedule_id),
        points_per_period,
        Some(period_start + chrono::Duration::days(30)),
        Some(period_start),
    )
    .await;

    create_grant_record(
        ctx,
        schedule_id,
        2,
        points_per_period,
        period_start,
        ledger_id,
    )
    .await;

    let ledger_count_before =
        get_user_ledgers_by_credit_type(ctx, user_id, CreditType::SubscriptionCredit)
            .await
            .len();

    let duplicate_insert_result = sqlx::query(
        "INSERT INTO points_grant_records
            (id, schedule_id, user_id, realm_id, period_number, granted_amount, grant_time, ledger_id, created_at)
         VALUES ($1, $2, $3, $4, 5, 100, NOW(), $6, NOW())",
    )
    .bind(Uuid::now_v7())
    .bind(schedule_id)
    .bind(user_id)
    .bind(&realm_id)
    .bind(ledger_id)
    .execute(&ctx.app_state.pool)
    .await;

    assert!(
        duplicate_insert_result.is_err(),
        "UNIQUE(schedule_id, period_number) must reject duplicate grant_record (business idempotency gate)"
    );

    let ledger_count_after =
        get_user_ledgers_by_credit_type(ctx, user_id, CreditType::SubscriptionCredit)
            .await
            .len();
    assert_eq!(
        ledger_count_before, ledger_count_after,
        "no new ledger row should be created when period-level idempotency gate holds"
    );

    let resolved = find_ledger_id_by_schedule_period(ctx, schedule_id, 2)
        .await
        .expect("grant_record for period_number=2 must resolve to its ledger");
    assert_eq!(
        resolved, ledger_id,
        "the (schedule_id, period_number) key must resolve to the single pre-granted ledger row"
    );
}
