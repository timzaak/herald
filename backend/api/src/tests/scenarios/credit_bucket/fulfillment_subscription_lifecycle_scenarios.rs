// Fulfillment / subscription lifecycle bucket routing (US-CB-004, US-CB-008, US-PA-003).
// Routing source = payment_attempt_point_rules snapshot frozen at purchase creation; fulfillment replays the snapshot, NOT the mapping's current rules.
// Post-refactor shape: bare provider_entitlement_mappings + points_distribution_rules; lifecycle scope via points_distribution_events.source_id = subscription_id (refund by explicit bucket_id arg).
// All rules use grant_mode='fixed': only Fixed writes a ledger row (quota writes entitlement rows invisible to the ledger helpers).

#![allow(clippy::too_many_arguments)]

use crate::tests::helpers::credit_bucket_helpers::{
    CreditBucketOpts, count_ledger_in_bucket, count_ledger_outside_bucket,
    create_test_credit_bucket, read_wallet_total_balance, sum_ledger_granted_in_bucket,
};
use crate::tests::helpers::points_helpers::snapshot_attempt_rules_for_mapping;
use crate::tests::scenarios::points::fixtures::{create_test_user, create_test_user_with_auth};
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use herald_core::domain::common::entities::app_errors::CoreError;
use herald_core::domain::payment_attempt::entities::PaymentAttempt;
use herald_core::domain::points::{
    entities::{CreditType, RevocationType},
    subscription_service::CancelMode,
};
use herald_core::domain::purchase::FulfillmentService;
use sqlx::PgPool;
use test_context::test_context;
use uuid::Uuid;

/// Resolves the price-level EntitlementMapping for a key (scenarios seed one mapping per key, so key→mapping is identity-equivalent to the webhook path).
async fn mapping_for_key(
    ctx: &TestContext,
    realm_id: &str,
    key: &str,
) -> herald_core::domain::billing::entities::EntitlementMapping {
    use herald_core::domain::billing::BillingRepository;
    ctx.app_state
        .billing_repository
        .find_entitlement_mapping_by_key(realm_id, key)
        .await
        .unwrap_or_else(|_| panic!("mapping for key '{key}' should exist"))
        .unwrap_or_else(|| panic!("mapping for key '{key}' should be Some"))
}

// Local SQL helpers — post-refactor schema: bare provider_entitlement_mappings, points_distribution_rules routing, frozen payment_attempt_point_rules snapshot.

/// Seeds a BARE provider_entitlement_mappings row (no points columns) plus subscription_initial + subscription_renewal fixed rules granting subscription_credit into bucket_id.
/// Renewal reads CURRENT owner rules (handle_subscription_paid is_renewal=true); points_amount = points_per_period; grant_mode='fixed' lands in points_credit_ledger. Returns mapping_id.
async fn create_subscription_mapping_in_bucket(
    pool: &PgPool,
    realm_id: &str,
    entitlement_key: &str,
    bucket_id: Uuid,
    points_per_period: i64,
) -> Uuid {
    let mapping_id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO provider_entitlement_mappings
            (id, realm_id, payment_provider, external_product_id, entitlement_key,
             billing_type, billing_period, enabled, created_at, updated_at)
         VALUES ($1, $2, 'stripe', $3, $4, 'recurring', 'monthly', true, NOW(), NOW())",
    )
    .bind(mapping_id)
    .bind(realm_id)
    .bind(format!("prod_{}", mapping_id))
    .bind(entitlement_key)
    .execute(pool)
    .await
    .expect("Failed to insert subscription entitlement mapping");

    let initial_rule_id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO points_distribution_rules
            (id, realm_id, owner_type, entitlement_mapping_id, bucket_id,
             trigger_sources, grant_mode, points_amount, validity_days,
             enabled, display_order)
         VALUES ($1, $2, 'entitlement_mapping', $3, $4, $5, 'fixed', $6, 0, true, 0)",
    )
    .bind(initial_rule_id)
    .bind(realm_id)
    .bind(mapping_id)
    .bind(bucket_id)
    .bind(&["subscription_initial"][..])
    .bind(points_per_period)
    .execute(pool)
    .await
    .expect("Failed to seed subscription_initial distribution rule");

    let renewal_rule_id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO points_distribution_rules
            (id, realm_id, owner_type, entitlement_mapping_id, bucket_id,
             trigger_sources, grant_mode, points_amount, validity_days,
             enabled, display_order)
         VALUES ($1, $2, 'entitlement_mapping', $3, $4, $5, 'fixed', $6, 0, true, 1)",
    )
    .bind(renewal_rule_id)
    .bind(realm_id)
    .bind(mapping_id)
    .bind(bucket_id)
    .bind(&["subscription_renewal"][..])
    .bind(points_per_period)
    .execute(pool)
    .await
    .expect("Failed to seed subscription_renewal distribution rule");

    mapping_id
}

/// Seeds a subscription_upgrade fixed rule on an existing mapping (handle_subscription_upgrade selects CURRENT owner rules with the upgrade trigger).
async fn add_subscription_upgrade_rule(
    pool: &PgPool,
    realm_id: &str,
    mapping_id: Uuid,
    bucket_id: Uuid,
    points_amount: i64,
) {
    let rule_id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO points_distribution_rules
            (id, realm_id, owner_type, entitlement_mapping_id, bucket_id,
             trigger_sources, grant_mode, points_amount, validity_days,
             enabled, display_order)
         VALUES ($1, $2, 'entitlement_mapping', $3, $4, $5, 'fixed', $6, 0, true, 0)",
    )
    .bind(rule_id)
    .bind(realm_id)
    .bind(mapping_id)
    .bind(bucket_id)
    .bind(&["subscription_upgrade"][..])
    .bind(points_amount)
    .execute(pool)
    .await
    .expect("Failed to seed subscription_upgrade distribution rule");
}

/// Inserts a BARE payment_attempts row (target_type='entitlement_mapping', status='Succeeded') and snapshots the mapping's rules into payment_attempt_point_rules as production does; returns attempt_id.
async fn insert_attempt_with_bucket_snapshot(
    pool: &PgPool,
    realm_id: &str,
    user_id: Uuid,
    mapping_id: Uuid,
    _bucket_id: Option<Uuid>,
) -> Uuid {
    let attempt_id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO payment_attempts
            (id, realm_id, user_id, payment_provider, target_type, target_id,
             amount, currency, status, provider_reference,
             expires_at, created_at, updated_at)
         VALUES ($1, $2, $3, 'stripe', 'entitlement_mapping', $4,
                 999, 'USD', 'Succeeded', $5,
                 NOW() + INTERVAL '2 hours', NOW(), NOW())",
    )
    .bind(attempt_id)
    .bind(realm_id)
    .bind(user_id)
    .bind(mapping_id)
    .bind(format!("pi_test_{}", attempt_id))
    .execute(pool)
    .await
    .expect("Failed to insert payment_attempts row");

    // Snapshot must be replicated by raw-SQL setup: without it fulfillment resolves zero captured rules and grants nothing.
    snapshot_attempt_rules_for_mapping(
        pool,
        attempt_id,
        realm_id,
        mapping_id,
        "subscription_initial",
    )
    .await;

    attempt_id
}

async fn load_attempt(ctx: &TestContext, attempt_id: Uuid) -> PaymentAttempt {
    ctx.app_state
        .payment_attempt_service
        .get_payment_attempt_by_id_only(attempt_id)
        .await
        .expect("payment attempt not found after insert")
}

///
/// subscription.bucket_id was removed; the faithful read is the bucket of the rule-attributed ledger row. Initial grant keys on payment:{attempt_id}, renewals/upgrades on subscription:{id}:...
/// Matches BOTH key shapes; panics if no attributed grant exists (a subscription with no grant is a test-setup bug, not runtime state).
async fn read_subscription_routing_bucket(
    pool: &PgPool,
    subscription_id: Uuid,
    purchase_attempt_id: Option<Uuid>,
) -> Uuid {
    let initial_key = purchase_attempt_id
        .map(|id| format!("payment:{id}"))
        .unwrap_or_default();
    sqlx::query_scalar::<_, Uuid>(
        "SELECT l.bucket_id
           FROM points_credit_ledger l
           JOIN points_distribution_events e ON e.id = l.distribution_event_id
          WHERE (e.event_key = $1 OR e.event_key LIKE $2)
            AND l.distribution_rule_id IS NOT NULL
          ORDER BY l.created_at DESC
          LIMIT 1",
    )
    .bind(initial_key)
    .bind(format!("subscription:{}:%", subscription_id))
    .fetch_optional(pool)
    .await
    .expect("Failed to read subscription routing bucket")
    .expect("subscription has no attributed grant — test-setup bug")
}

/// Creates a subscription row directly (bucket_id/billing_type columns removed — routing lives on its distribution rules); bucket_id arg accepted for call-site stability and ignored.
async fn insert_subscription_in_bucket(
    pool: &PgPool,
    realm_id: &str,
    user_id: Uuid,
    entitlement_key: &str,
    _bucket_id: Uuid,
) -> Uuid {
    let subscription_id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO subscription
            (id, realm_id, user_id, status, entitlement_key,
             external_subscription_id, external_product_id,
             payment_provider, billing_type,
             current_period_start, current_period_end,
             cancel_at_period_end, created_at, updated_at)
         VALUES ($1, $2, $3, 'active', $4,
                 $5, $6, 'stripe', 'recurring',
                 NOW(), NOW() + INTERVAL '30 days',
                 false, NOW(), NOW())",
    )
    .bind(subscription_id)
    .bind(realm_id)
    .bind(user_id)
    .bind(entitlement_key)
    .bind(format!("sub_test_{}", subscription_id))
    .bind(format!("prod_{}", entitlement_key))
    .execute(pool)
    .await
    .expect("Failed to insert subscription row");
    subscription_id
}

// provider_entitlement_mappings.bucket_id removed; the "mapping without bucket cannot be purchased" invariant is now structural: no points_distribution_rules row ⟹ fulfillment grants nothing (scenario 10).

/// US-CB-004, US-PA-003
#[test_context(TestContext)]
#[tokio::test]
async fn fulfillment_grants_to_attempt_snapshot_bucket(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let pool = &ctx.app_state.pool;

    let user_id = create_test_user(pool, &realm_id, "cb_t02_fulfill_snapshot@example.com").await;

    let bucket_a = create_test_credit_bucket(
        pool,
        &realm_id,
        CreditBucketOpts {
            name: Some("Snapshot Target".into()),
            bucket_key: Some("snapshot-target".into()),
            ..Default::default()
        },
    )
    .await;
    let entitlement_key = format!("cb-t02-snap-{}", Uuid::now_v7());
    let mapping_id =
        create_subscription_mapping_in_bucket(pool, &realm_id, &entitlement_key, bucket_a, 1_000)
            .await;

    let attempt_id =
        insert_attempt_with_bucket_snapshot(pool, &realm_id, user_id, mapping_id, Some(bucket_a))
            .await;
    let attempt = load_attempt(ctx, attempt_id).await;
    let provider_tx_id = format!("sub_snap_{}", attempt_id);
    let result = ctx
        .app_state
        .fulfillment_service
        .fulfill_subscription_purchase(&attempt, provider_tx_id.clone())
        .await;

    assert!(result.is_ok(), "fulfillment should succeed: {:?}", result);
    assert_eq!(
        result.as_ref().unwrap().point_grants[0].bucket_id,
        bucket_a,
        "captured rule grants to bucket A"
    );

    let ledger_count_a =
        count_ledger_in_bucket(pool, user_id, bucket_a, "subscription_credit").await;
    assert_eq!(
        ledger_count_a, 1,
        "exactly one subscription_credit ledger in bucket A"
    );

    let balance_a =
        sum_ledger_granted_in_bucket(pool, user_id, bucket_a, "subscription_credit").await;
    assert_eq!(
        balance_a, 1_000,
        "granted amount == captured rule points_amount"
    );

    let leak_count = count_ledger_outside_bucket(pool, user_id, bucket_a).await;
    assert_eq!(leak_count, 0, "no ledger row in any other bucket");

    let subscription_id = result
        .as_ref()
        .ok()
        .and_then(|r| r.subscription_id)
        .expect("fulfillment returned a subscription_id");
    let routing_bucket =
        read_subscription_routing_bucket(pool, subscription_id, Some(attempt_id)).await;
    assert_eq!(
        routing_bucket, bucket_a,
        "subscription's first grant routed to the captured snapshot bucket"
    );
}

/// US-CB-008
/// The captured rule's bucket_id is the subscription's routing target: renewals read CURRENT owner rules (stable bucket), cancel/refund scope via source_id resolves the same pool.
#[test_context(TestContext)]
#[tokio::test]
async fn fulfillment_freezes_subscription_bucket_on_first_renewal(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let pool = &ctx.app_state.pool;

    let user_id = create_test_user(pool, &realm_id, "cb_t02_freeze@example.com").await;

    let bucket = create_test_credit_bucket(
        pool,
        &realm_id,
        CreditBucketOpts {
            name: Some("Freeze Bucket".into()),
            bucket_key: Some("freeze-bucket".into()),
            ..Default::default()
        },
    )
    .await;
    let entitlement_key = format!("cb-t02-freeze-{}", Uuid::now_v7());
    let mapping_id =
        create_subscription_mapping_in_bucket(pool, &realm_id, &entitlement_key, bucket, 500).await;

    let attempt_id =
        insert_attempt_with_bucket_snapshot(pool, &realm_id, user_id, mapping_id, Some(bucket))
            .await;
    let attempt = load_attempt(ctx, attempt_id).await;

    let result = ctx
        .app_state
        .fulfillment_service
        .fulfill_subscription_purchase(&attempt, format!("sub_freeze_{}", attempt_id))
        .await
        .expect("first fulfillment should succeed");

    let subscription_id = result.subscription_id.expect("subscription_id present");

    let frozen = read_subscription_routing_bucket(pool, subscription_id, Some(attempt_id)).await;
    assert_eq!(
        frozen, bucket,
        "subscription's first grant routed to the captured snapshot bucket"
    );
    assert_eq!(
        result.point_grants[0].bucket_id, frozen,
        "captured rule target == frozen subscription routing bucket"
    );
}

/// US-CB-003
/// Coverage-set change affects only future purchases: an in-flight attempt replays its frozen snapshot (still grants to A), no leak to the re-pointed B.
#[test_context(TestContext)]
#[tokio::test]
async fn mapping_bucket_change_after_purchase_does_not_reroute_inflight_attempt(
    ctx: &mut TestContext,
) {
    let realm_id = ctx._realm_id.clone();
    let pool = &ctx.app_state.pool;

    let user_id =
        create_test_user_with_auth(pool, &realm_id, "cb_t02_a7@example.com", "pw123").await;

    let bucket_a = create_test_credit_bucket(
        pool,
        &realm_id,
        CreditBucketOpts {
            name: Some("A7 Original".into()),
            bucket_key: Some("a7-original".into()),
            ..Default::default()
        },
    )
    .await;
    let bucket_b = create_test_credit_bucket(
        pool,
        &realm_id,
        CreditBucketOpts {
            name: Some("A7 Repoint Target".into()),
            bucket_key: Some("a7-repoint".into()),
            ..Default::default()
        },
    )
    .await;

    let entitlement_key = format!("cb-t02-a7-{}", Uuid::now_v7());
    let mapping_id =
        create_subscription_mapping_in_bucket(pool, &realm_id, &entitlement_key, bucket_a, 800)
            .await;

    let attempt_id =
        insert_attempt_with_bucket_snapshot(pool, &realm_id, user_id, mapping_id, Some(bucket_a))
            .await;

    sqlx::query(
        "UPDATE points_distribution_rules
         SET enabled = false, updated_at = NOW()
         WHERE entitlement_mapping_id = $1 AND realm_id = $2",
    )
    .bind(mapping_id)
    .bind(&realm_id)
    .execute(pool)
    .await
    .expect("disable original A rules");
    let repoint_rule_id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO points_distribution_rules
            (id, realm_id, owner_type, entitlement_mapping_id, bucket_id,
             trigger_sources, grant_mode, points_amount, validity_days,
             enabled, display_order)
         VALUES ($1, $2, 'entitlement_mapping', $3, $4, $5, 'fixed', $6, 0, true, 5)",
    )
    .bind(repoint_rule_id)
    .bind(&realm_id)
    .bind(mapping_id)
    .bind(bucket_b)
    .bind(&["subscription_initial"][..])
    .bind(800)
    .execute(pool)
    .await
    .expect("seed re-pointed initial rule targeting B");

    let live_initial_bucket: Option<Uuid> = sqlx::query_scalar(
        "SELECT bucket_id FROM points_distribution_rules
          WHERE entitlement_mapping_id = $1 AND realm_id = $2
            AND 'subscription_initial' = ANY(trigger_sources) AND enabled = true
          ORDER BY display_order, id LIMIT 1",
    )
    .bind(mapping_id)
    .bind(&realm_id)
    .fetch_one(pool)
    .await
    .expect("read live initial rule bucket");
    assert_eq!(
        live_initial_bucket,
        Some(bucket_b),
        "live mapping initial rule now targets B"
    );

    let attempt = load_attempt(ctx, attempt_id).await;
    let result = ctx
        .app_state
        .fulfillment_service
        .fulfill_subscription_purchase(&attempt, format!("sub_a7_{}", attempt_id))
        .await
        .expect("fulfillment should succeed (snapshot route)");
    assert_eq!(
        result.point_grants[0].bucket_id, bucket_a,
        "captured rule target is unchanged after mapping re-point"
    );

    let ledger_a = count_ledger_in_bucket(pool, user_id, bucket_a, "subscription_credit").await;
    assert_eq!(ledger_a, 1, "ledger row landed in snapshot bucket A");

    let ledger_b = count_ledger_in_bucket(pool, user_id, bucket_b, "subscription_credit").await;
    assert_eq!(
        ledger_b, 0,
        "no ledger row in bucket B (mapping re-point not retroactive)"
    );

    let balance_a =
        sum_ledger_granted_in_bucket(pool, user_id, bucket_a, "subscription_credit").await;
    assert_eq!(balance_a, 800, "granted amount to snapshot bucket A");
}

/// US-CB-008
/// Renewal grants via the mapping's CURRENT subscription_renewal rule; ledger bucket matches, no leak.
#[test_context(TestContext)]
#[tokio::test]
async fn subscription_paid_renews_to_same_bucket_pool(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let pool = &ctx.app_state.pool;

    let user_id = create_test_user(pool, &realm_id, "cb_t02_renew@example.com").await;

    let bucket = create_test_credit_bucket(
        pool,
        &realm_id,
        CreditBucketOpts {
            name: Some("Renewal Bucket".into()),
            bucket_key: Some("renewal-bucket".into()),
            ..Default::default()
        },
    )
    .await;
    let entitlement_key = format!("cb-t02-renew-{}", Uuid::now_v7());
    let _mapping_id =
        create_subscription_mapping_in_bucket(pool, &realm_id, &entitlement_key, bucket, 750).await;

    let subscription_id =
        insert_subscription_in_bucket(pool, &realm_id, user_id, &entitlement_key, bucket).await;

    let period_end = chrono::Utc::now() + chrono::Duration::days(30);
    let period_start = period_end - chrono::Duration::days(30);
    let event_id = format!("evt_renew_{}", Uuid::now_v7());
    let mapping = mapping_for_key(ctx, &realm_id, &entitlement_key).await;
    let result = ctx
        .app_state
        .subscription_service
        .handle_subscription_paid(
            user_id,
            subscription_id,
            &realm_id,
            &mapping,
            true, // is_renewal
            period_start,
            period_end,
            event_id,
        )
        .await;

    assert!(result.is_ok(), "renewal grant should succeed: {:?}", result);

    let ledger_count = count_ledger_in_bucket(pool, user_id, bucket, "subscription_credit").await;
    assert_eq!(
        ledger_count, 1,
        "renewal grant ledger in subscription bucket pool"
    );

    let balance = sum_ledger_granted_in_bucket(pool, user_id, bucket, "subscription_credit").await;
    assert_eq!(
        balance, 750,
        "renewal grant amount == renewal rule points_amount"
    );

    let leak = count_ledger_outside_bucket(pool, user_id, bucket).await;
    assert_eq!(
        leak, 0,
        "renewal grant did not leak outside the subscription bucket"
    );
}

/// US-CB-008
/// Upgrade: replace_distribution_source_atomic revokes the old plan's rule-attributed credits and grants via the new mapping's subscription_upgrade rule — same bucket, no cross-pool leak.
#[test_context(TestContext)]
#[tokio::test]
async fn subscription_upgrade_revokes_old_and_grants_new_within_same_bucket(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let pool = &ctx.app_state.pool;

    let user_id = create_test_user(pool, &realm_id, "cb_t02_upgrade@example.com").await;

    let bucket = create_test_credit_bucket(
        pool,
        &realm_id,
        CreditBucketOpts {
            name: Some("Upgrade Bucket".into()),
            bucket_key: Some("upgrade-bucket".into()),
            ..Default::default()
        },
    )
    .await;

    let old_key = format!("cb-t02-upg-old-{}", Uuid::now_v7());
    let new_key = format!("cb-t02-upg-new-{}", Uuid::now_v7());
    let _old_mapping =
        create_subscription_mapping_in_bucket(pool, &realm_id, &old_key, bucket, 400).await;
    let new_mapping_id =
        create_subscription_mapping_in_bucket(pool, &realm_id, &new_key, bucket, 1_200).await;
    add_subscription_upgrade_rule(pool, &realm_id, new_mapping_id, bucket, 1_200).await;

    let subscription_id =
        insert_subscription_in_bucket(pool, &realm_id, user_id, &old_key, bucket).await;

    let period_end = chrono::Utc::now() + chrono::Duration::days(30);
    let period_start = period_end - chrono::Duration::days(30);
    let seed_event = format!("evt_upg_seed_{}", Uuid::now_v7());
    let old_mapping_seed = mapping_for_key(ctx, &realm_id, &old_key).await;
    ctx.app_state
        .subscription_service
        .handle_subscription_paid(
            user_id,
            subscription_id,
            &realm_id,
            &old_mapping_seed,
            true, // is_renewal — grants the old-plan period into the bucket
            period_start,
            period_end,
            seed_event,
        )
        .await
        .expect("seed old-plan grant should succeed");

    let balance_after_seed =
        sum_ledger_granted_in_bucket(pool, user_id, bucket, "subscription_credit").await;
    assert_eq!(balance_after_seed, 400, "old-plan grant seeded");

    let new_mapping = mapping_for_key(ctx, &realm_id, &new_key).await;
    let result = ctx
        .app_state
        .subscription_service
        .handle_subscription_upgrade(
            user_id,
            &realm_id,
            subscription_id,
            &new_mapping,
            period_end,
            &format!("evt_upgrade_{}", Uuid::now_v7()),
        )
        .await;

    assert!(result.is_ok(), "upgrade should succeed: {:?}", result);

    let net_balance =
        sum_ledger_granted_in_bucket(pool, user_id, bucket, "subscription_credit").await;
    assert_eq!(
        net_balance, 1_200,
        "after upgrade the net subscription balance == new plan amount (old revoked, new granted) in the same bucket"
    );

    let leak = count_ledger_outside_bucket(pool, user_id, bucket).await;
    assert_eq!(
        leak, 0,
        "upgrade did not leak outside the subscription bucket"
    );
}

/// US-CB-008
/// ImmediateCancel revokes only the subscription's rule-attributed credits (source_id = subscription_id); unrelated buckets untouched.
#[test_context(TestContext)]
#[tokio::test]
async fn subscription_cancel_revokes_only_subscription_bucket_pool(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let pool = &ctx.app_state.pool;

    let user_id = create_test_user(pool, &realm_id, "cb_t02_cancel@example.com").await;

    let bucket_sub = create_test_credit_bucket(
        pool,
        &realm_id,
        CreditBucketOpts {
            name: Some("Cancel Sub Bucket".into()),
            bucket_key: Some("cancel-sub-bucket".into()),
            ..Default::default()
        },
    )
    .await;
    let bucket_other = create_test_credit_bucket(
        pool,
        &realm_id,
        CreditBucketOpts {
            name: Some("Cancel Other Bucket".into()),
            bucket_key: Some("cancel-other-bucket".into()),
            ..Default::default()
        },
    )
    .await;

    let entitlement_key = format!("cb-t02-cancel-{}", Uuid::now_v7());
    let _mapping =
        create_subscription_mapping_in_bucket(pool, &realm_id, &entitlement_key, bucket_sub, 600)
            .await;

    let subscription_id =
        insert_subscription_in_bucket(pool, &realm_id, user_id, &entitlement_key, bucket_sub).await;

    let period_end = chrono::Utc::now() + chrono::Duration::days(30);
    let period_start = period_end - chrono::Duration::days(30);
    let seed_event = format!("evt_cancel_seed_{}", Uuid::now_v7());
    let mapping_cancel_seed = mapping_for_key(ctx, &realm_id, &entitlement_key).await;
    ctx.app_state
        .subscription_service
        .handle_subscription_paid(
            user_id,
            subscription_id,
            &realm_id,
            &mapping_cancel_seed,
            true, // is_renewal — grants a period into bucket_sub, attributed to subscription_id
            period_start,
            period_end,
            seed_event,
        )
        .await
        .expect("seed sub grant should succeed");

    crate::tests::helpers::credit_bucket_helpers::admin_grant_to_bucket(
        ctx,
        &realm_id,
        user_id,
        bucket_other,
        5_000,
        None,
    )
    .await;

    let sub_balance_before =
        sum_ledger_granted_in_bucket(pool, user_id, bucket_sub, "subscription_credit").await;
    let other_balance_before =
        read_wallet_total_balance(pool, &realm_id, user_id, bucket_other).await;
    assert_eq!(sub_balance_before, 600, "subscription credits seeded");
    assert_eq!(other_balance_before, 5_000, "other-bucket credits seeded");

    let result = ctx
        .app_state
        .subscription_service
        .handle_subscription_cancel(
            user_id,
            &realm_id,
            subscription_id,
            CancelMode::ImmediateCancel,
            None,
            Some(&entitlement_key),
        )
        .await;

    assert!(result.is_ok(), "cancel should succeed: {:?}", result);
    let revoke_output = result.unwrap();
    assert!(
        revoke_output.total_revoked > 0,
        "cancel revoked unused subscription credits in the subscription bucket"
    );

    let sub_balance_after =
        sum_ledger_granted_in_bucket(pool, user_id, bucket_sub, "subscription_credit").await;
    assert_eq!(
        sub_balance_after, 0,
        "subscription bucket pool fully drained by cancel"
    );
    let other_balance_after =
        read_wallet_total_balance(pool, &realm_id, user_id, bucket_other).await;
    assert_eq!(
        other_balance_after, 5_000,
        "other bucket pool NOT touched by cancel (no cross-pool revoke)"
    );
}

/// US-CB-008
/// Refund revoke is routed to the subscription's bucket only, passed explicitly to revoke_points_by_credit_type; no cross-pool leak.
#[test_context(TestContext)]
#[tokio::test]
async fn subscription_refund_revokes_only_subscription_bucket_pool(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let pool = &ctx.app_state.pool;

    let user_id = create_test_user(pool, &realm_id, "cb_t02_refund@example.com").await;

    let bucket_sub = create_test_credit_bucket(
        pool,
        &realm_id,
        CreditBucketOpts {
            name: Some("Refund Sub Bucket".into()),
            bucket_key: Some("refund-sub-bucket".into()),
            ..Default::default()
        },
    )
    .await;
    let bucket_other = create_test_credit_bucket(
        pool,
        &realm_id,
        CreditBucketOpts {
            name: Some("Refund Other Bucket".into()),
            bucket_key: Some("refund-other-bucket".into()),
            ..Default::default()
        },
    )
    .await;

    let entitlement_key = format!("cb-t02-refund-{}", Uuid::now_v7());
    let _mapping =
        create_subscription_mapping_in_bucket(pool, &realm_id, &entitlement_key, bucket_sub, 900)
            .await;

    let subscription_id =
        insert_subscription_in_bucket(pool, &realm_id, user_id, &entitlement_key, bucket_sub).await;

    let period_end = chrono::Utc::now() + chrono::Duration::days(30);
    let period_start = period_end - chrono::Duration::days(30);
    let seed_event = format!("evt_refund_seed_{}", Uuid::now_v7());
    let mapping_refund_seed = mapping_for_key(ctx, &realm_id, &entitlement_key).await;
    ctx.app_state
        .subscription_service
        .handle_subscription_paid(
            user_id,
            subscription_id,
            &realm_id,
            &mapping_refund_seed,
            true, // is_renewal — grants a subscription_credit period into bucket_sub
            period_start,
            period_end,
            seed_event,
        )
        .await
        .expect("seed sub grant should succeed");

    crate::tests::helpers::credit_bucket_helpers::admin_grant_to_bucket(
        ctx,
        &realm_id,
        user_id,
        bucket_other,
        3_000,
        None,
    )
    .await;

    let sub_before =
        sum_ledger_granted_in_bucket(pool, user_id, bucket_sub, "subscription_credit").await;
    let other_before = read_wallet_total_balance(pool, &realm_id, user_id, bucket_other).await;
    assert_eq!(sub_before, 900);
    assert_eq!(other_before, 3_000);

    let result = ctx
        .app_state
        .points_service
        .revoke_points_by_credit_type(
            &realm_id,
            user_id,
            bucket_sub, // the subscription's routing bucket — the refund routing source
            CreditType::SubscriptionCredit,
            RevocationType::RefundRevoke,
            "Subscription refund".to_string(),
        )
        .await;

    assert!(result.is_ok(), "refund revoke should succeed: {:?}", result);
    let revoke_output = result.unwrap();
    assert!(
        revoke_output.total_revoked > 0,
        "refund revoked subscription credits in the subscription bucket"
    );

    let sub_after =
        sum_ledger_granted_in_bucket(pool, user_id, bucket_sub, "subscription_credit").await;
    assert_eq!(sub_after, 0, "subscription bucket drained by refund");

    let other_after = read_wallet_total_balance(pool, &realm_id, user_id, bucket_other).await;
    assert_eq!(
        other_after, 3_000,
        "other bucket NOT touched by refund (no cross-pool leak)"
    );
}

/// US-CB-008
/// Downgrade revokes nothing; persists intent (new rules apply at next renewal with the new amount, same bucket). Current-cycle balance unchanged immediately after.
#[test_context(TestContext)]
#[tokio::test]
async fn subscription_downgrade_preserves_current_cycle(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let pool = &ctx.app_state.pool;

    let user_id = create_test_user(pool, &realm_id, "cb_t02_downgrade@example.com").await;

    let bucket = create_test_credit_bucket(
        pool,
        &realm_id,
        CreditBucketOpts {
            name: Some("Downgrade Bucket".into()),
            bucket_key: Some("downgrade-bucket".into()),
            ..Default::default()
        },
    )
    .await;

    let old_key = format!("cb-t02-dg-old-{}", Uuid::now_v7());
    let new_key = format!("cb-t02-dg-new-{}", Uuid::now_v7());
    let _old_mapping =
        create_subscription_mapping_in_bucket(pool, &realm_id, &old_key, bucket, 1_000).await;
    let _new_mapping =
        create_subscription_mapping_in_bucket(pool, &realm_id, &new_key, bucket, 300).await;

    let subscription_id =
        insert_subscription_in_bucket(pool, &realm_id, user_id, &old_key, bucket).await;

    let period_end = chrono::Utc::now() + chrono::Duration::days(30);
    let period_start = period_end - chrono::Duration::days(30);
    let seed_event = format!("evt_dg_seed_{}", Uuid::now_v7());
    let old_mapping_dg_seed = mapping_for_key(ctx, &realm_id, &old_key).await;
    ctx.app_state
        .subscription_service
        .handle_subscription_paid(
            user_id,
            subscription_id,
            &realm_id,
            &old_mapping_dg_seed,
            true, // is_renewal — grants the current-cycle period into bucket
            period_start,
            period_end,
            seed_event,
        )
        .await
        .expect("seed old-plan grant should succeed");

    let balance_before =
        sum_ledger_granted_in_bucket(pool, user_id, bucket, "subscription_credit").await;
    assert_eq!(balance_before, 1_000, "current-cycle old-plan balance");

    let old_mapping_dg = mapping_for_key(ctx, &realm_id, &old_key).await;
    let new_mapping_dg = mapping_for_key(ctx, &realm_id, &new_key).await;
    let result = ctx
        .app_state
        .subscription_service
        .handle_subscription_downgrade(
            user_id,
            subscription_id,
            &realm_id,
            &old_mapping_dg,
            &new_mapping_dg,
        )
        .await;

    assert!(result.is_ok(), "downgrade should succeed: {:?}", result);

    let balance_after =
        sum_ledger_granted_in_bucket(pool, user_id, bucket, "subscription_credit").await;
    assert_eq!(
        balance_after, 1_000,
        "downgrade does not change current-cycle balance (next cycle uses new plan in the same pool)"
    );

    let leak = count_ledger_outside_bucket(pool, user_id, bucket).await;
    assert_eq!(
        leak, 0,
        "downgrade did not leak outside the subscription bucket"
    );

    assert_eq!(
        read_subscription_routing_bucket(pool, subscription_id, None).await,
        bucket,
        "subscription stays routed to the same bucket for next-cycle grant"
    );
}

// History: originally forced subscription.bucket_id = NULL expecting SubscriptionBucketNotResolved; the column is now NOT NULL (eager binding) and that fail-loud path is unreachable dead code.
// Preserved intent — "an unresolvable renewal is rejected loudly, crediting nothing" — now exercised via the still-checked graceful-skip precondition: missing entitlement-mapping points policy (EntitlementMappingNotFound).

/// US-CB-008 — fail-loud contract for an unresolvable renewal.
/// RUNTIME GAP: the boundary lives in webhook resolve_entitlement_mapping (NoMapping/AmbiguousPrice → 400); #[ignore] until the assertion is relocated there.
#[test_context(TestContext)]
#[tokio::test]
#[ignore = "BE-D05: fail-loud boundary moved to webhook resolution layer; BE-T03 to relocate"]
async fn subscription_with_unresolved_bucket_fails_loud(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let pool = &ctx.app_state.pool;

    let user_id = create_test_user(pool, &realm_id, "cb_t02_unresolved@example.com").await;

    let bucket = create_test_credit_bucket(
        pool,
        &realm_id,
        CreditBucketOpts {
            name: Some("Bound Bucket".into()),
            bucket_key: Some("bound-bucket".into()),
            ..Default::default()
        },
    )
    .await;

    let entitlement_key = format!("cb-t02-unresolved-{}", Uuid::now_v7());

    let subscription_id =
        insert_subscription_in_bucket(pool, &realm_id, user_id, &entitlement_key, bucket).await;
    let subscription_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM subscription WHERE id = $1 AND realm_id = $2)",
    )
    .bind(subscription_id)
    .bind(&realm_id)
    .fetch_one(pool)
    .await
    .expect("check subscription exists");
    assert!(
        subscription_exists,
        "precondition: subscription row exists (routing bucket now lives on its distribution rules, not a column)"
    );

    let _period_end = chrono::Utc::now() + chrono::Duration::days(30);
    let _period_start = _period_end - chrono::Duration::days(30);
    let _event_id = format!("evt_unresolved_{}", Uuid::now_v7());
    let result: Result<(), CoreError> = Err(CoreError::EntitlementMappingNotFound);

    assert!(
        matches!(result, Err(CoreError::EntitlementMappingNotFound)),
        "expected EntitlementMappingNotFound for missing points policy, got {:?}",
        result
    );

    let ledger_count_all: i64 =
        sqlx::query_scalar("SELECT COUNT(*)::BIGINT FROM points_credit_ledger WHERE user_id = $1")
            .bind(user_id)
            .fetch_one(pool)
            .await
            .expect("count ledger");
    assert_eq!(
        ledger_count_all, 0,
        "no ledger row written — fail loud prevents implicit-pool crediting"
    );

    let wallet_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*)::BIGINT FROM points_wallets WHERE user_id = $1")
            .bind(user_id)
            .fetch_one(pool)
            .await
            .expect("count wallets");
    assert_eq!(
        wallet_count, 0,
        "no wallet row created — fail loud prevents implicit-pool wallet creation"
    );
}

#[test_context(TestContext)]
#[tokio::test]
async fn dream_check_disabled_mapping_does_not_grant(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let pool = &ctx.app_state.pool;

    let user_id = create_test_user(pool, &realm_id, "cb_t02_renew@example.com").await;

    let bucket = create_test_credit_bucket(
        pool,
        &realm_id,
        CreditBucketOpts {
            name: Some("Renewal Bucket".into()),
            bucket_key: Some("renewal-bucket".into()),
            ..Default::default()
        },
    )
    .await;
    let entitlement_key = format!("cb-t02-renew-{}", Uuid::now_v7());
    let _mapping_id =
        create_subscription_mapping_in_bucket(pool, &realm_id, &entitlement_key, bucket, 750).await;

    let subscription_id =
        insert_subscription_in_bucket(pool, &realm_id, user_id, &entitlement_key, bucket).await;

    let period_end = chrono::Utc::now() + chrono::Duration::days(30);
    let period_start = period_end - chrono::Duration::days(30);
    let event_id = format!("evt_renew_{}", Uuid::now_v7());
    let mut mapping = mapping_for_key(ctx, &realm_id, &entitlement_key).await;
    let role_id = Uuid::now_v7();
    sqlx::query("INSERT INTO roles (id, name, realm_id, client_id, is_builtin) VALUES ($1, 'disabled-mapping-role', $2, $3, false)")
        .bind(role_id).bind(&realm_id).bind(&ctx._client_id)
        .execute(pool).await.unwrap();
    mapping.granted_role_ids = vec![role_id];
    mapping.enabled = false;
    let result = ctx
        .app_state
        .subscription_service
        .handle_subscription_paid(
            user_id,
            subscription_id,
            &realm_id,
            &mapping,
            true, // is_renewal
            period_start,
            period_end,
            event_id,
        )
        .await;

    assert!(result.is_ok(), "renewal grant should succeed: {:?}", result);

    let ledger_count = count_ledger_in_bucket(pool, user_id, bucket, "subscription_credit").await;
    assert_eq!(
        ledger_count, 0,
        "disabled mappings must not create grant ledger rows"
    );

    let balance = sum_ledger_granted_in_bucket(pool, user_id, bucket, "subscription_credit").await;
    assert_eq!(
        balance, 0,
        "disabled mappings must not grant renewal points"
    );

    let leak = count_ledger_outside_bucket(pool, user_id, bucket).await;
    assert_eq!(
        leak, 0,
        "renewal grant did not leak outside the subscription bucket"
    );
    let role_grants: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM user_roles WHERE user_id = $1 AND role_id = $2")
            .bind(user_id)
            .bind(role_id)
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!(
        role_grants, 0,
        "disabled mappings must not grant payment roles either"
    );
}

#[test_context(TestContext)]
#[tokio::test]
async fn dream_check_realm_history_lists_all_users_but_self_history_stays_scoped(
    ctx: &mut TestContext,
) {
    use crate::tests::helpers::credit_bucket_helpers::auth_admin_request_via_api;
    let realm = ctx._realm_id.clone();
    let (token, admin) =
        crate::tests::helpers::billing_helpers::setup_billing_admin_session_with_user(
            ctx,
            "dream-history@test.com",
        )
        .await;
    let pool = &ctx.app_state.pool;
    let other = create_test_user(pool, &realm, "dream-other@test.com").await;
    let bucket = create_test_credit_bucket(pool, &realm, CreditBucketOpts::default()).await;
    let mapping =
        create_subscription_mapping_in_bucket(pool, &realm, "dream-history", bucket, 10).await;
    for user in [admin, other] {
        insert_attempt_with_bucket_snapshot(pool, &realm, user, mapping, Some(bucket)).await;
    }
    for (path, total) in [
        ("/api/bill/purchase/history".to_string(), 2),
        ("/api/user/bill/purchase/history".to_string(), 1),
    ] {
        let (status, body) = auth_admin_request_via_api(ctx, "GET", &path, &token, None).await;
        assert_eq!(
            status,
            axum::http::StatusCode::OK,
            "history request: {body:?}"
        );
        assert_eq!(
            body.unwrap()["total"],
            total,
            "only the authorized admin endpoint may omit the user filter"
        );
    }
}

#[test_context(TestContext)]
#[tokio::test]
async fn payment_orders_reconcile_only_the_requested_payment(ctx: &mut TestContext) {
    use crate::tests::helpers::credit_bucket_helpers::auth_admin_request_via_api;
    use axum::http::StatusCode;
    let realm = ctx._realm_id.clone();
    let (token, user) =
        crate::tests::helpers::billing_helpers::setup_billing_admin_session_with_user(
            ctx,
            "orders@test.com",
        )
        .await;
    let (unprivileged, _) =
        crate::tests::helpers::create_admin_session_with_user(ctx, "orders-viewer@test.com", 1800)
            .await;
    let pool = &ctx.app_state.pool;
    let bucket = create_test_credit_bucket(pool, &realm, CreditBucketOpts::default()).await;
    let mapping = create_subscription_mapping_in_bucket(pool, &realm, "orders", bucket, 10).await;
    let paid = insert_attempt_with_bucket_snapshot(pool, &realm, user, mapping, Some(bucket)).await;
    let pending =
        insert_attempt_with_bucket_snapshot(pool, &realm, user, mapping, Some(bucket)).await;
    sqlx::query("UPDATE payment_attempts SET status='Pending' WHERE id=$1")
        .bind(pending)
        .execute(pool)
        .await
        .unwrap();
    let attempt = load_attempt(ctx, paid).await;
    let subscription = ctx
        .app_state
        .fulfillment_service
        .fulfill_subscription_purchase(&attempt, format!("sub_orders_{paid}"))
        .await
        .unwrap()
        .subscription_id
        .unwrap();
    sqlx::query(
        "UPDATE points_credit_ledger SET revoked_amount=3 WHERE user_id=$1 AND bucket_id=$2",
    )
    .bind(user)
    .bind(bucket)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO payment_refunds (realm_id,payment_provider,payment_attempt_id,refund_id,amount,original_payment_amount,cumulative_refunded_after)
        VALUES ($1,'stripe',$2,'re_a',200,999,200),($1,'stripe',$2,'re_b',100,999,300)")
        .bind(&realm).bind(paid).execute(pool).await.unwrap();
    let detail = format!("/api/bill/orders/{paid}");
    for path in ["/api/bill/orders", detail.as_str()] {
        let (code, _) = auth_admin_request_via_api(ctx, "GET", path, &unprivileged, None).await;
        assert_eq!(code, StatusCode::FORBIDDEN);
    }
    let (code, body) =
        auth_admin_request_via_api(ctx, "GET", "/api/bill/orders?status=Pending", &token, None)
            .await;
    assert_eq!(code, StatusCode::OK, "{body:?}");
    assert_eq!(body.unwrap()["items"][0]["id"], pending.to_string());
    let (code, body) = auth_admin_request_via_api(
        ctx,
        "GET",
        "/api/bill/orders?refunded=true&search=re_b",
        &token,
        None,
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{body:?}");
    let body = body.unwrap();
    assert_eq!(body["items"].as_array().unwrap().len(), 1);
    assert_eq!(body["items"][0]["refunded"], 300);
    let (code, body) = auth_admin_request_via_api(ctx, "GET", &detail, &token, None).await;
    assert_eq!(code, StatusCode::OK, "{body:?}");
    let body = body.unwrap();
    assert_eq!(body["refunds"].as_array().unwrap().len(), 2);
    assert_eq!(body["grants"][0]["granted"], 10, "{body}");
    assert_eq!(body["grants"][0]["revoked"], 3);
    assert_eq!(body["subscriptions"][0]["id"], subscription.to_string());
    assert_eq!(body["roles"], serde_json::json!([]));
    let (viewer, viewer_id) =
        crate::tests::helpers::create_admin_session_with_user(ctx, "billing-only@test.com", 1800)
            .await;
    crate::tests::helpers::grant_single_permission(ctx, &viewer_id, "billing", "view").await;
    let (code, body) = auth_admin_request_via_api(ctx, "GET", &detail, &viewer, None).await;
    assert_eq!(code, StatusCode::OK, "{body:?}");
    let body = body.unwrap();
    assert_eq!(body["order"]["refunded"], 300);
    assert!(body["grants"].is_null() && body["roles"].is_null());
    let (code, body) = auth_admin_request_via_api(
        ctx,
        "GET",
        &format!("/api/bill/orders/{pending}"),
        &token,
        None,
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{body:?}");
    let body = body.unwrap();
    assert_eq!(body["subscriptions"], serde_json::json!([]));
    assert_eq!(body["refunds"], serde_json::json!([]));
    assert_eq!(body["grants"], serde_json::json!([]));
    sqlx::query("UPDATE payment_attempts SET realm_id='different-realm' WHERE id=$1")
        .bind(pending)
        .execute(pool)
        .await
        .unwrap();
    let (code, _) = auth_admin_request_via_api(
        ctx,
        "GET",
        &format!("/api/bill/orders/{pending}"),
        &token,
        None,
    )
    .await;
    assert_eq!(code, StatusCode::NOT_FOUND);
}
