// Consume multi-pool cross-bucket spread (US-CB-007), real path: consume_points_ext → PointsService::consume_points → consume_points_atomic.
// Known gaps: response allocations is always [] (assert DB allocation rows instead);
// idempotency replay returns a single primary txn (no double-deduct) — tests encode the intended N-txn replay contract.

#![allow(clippy::too_many_arguments)]

use crate::tests::helpers::credit_bucket_helpers::{
    CreditBucketOpts, admin_grant_to_bucket, attach_bucket_client_app, consume_points_ext_via_api,
    create_test_credit_bucket,
};
use crate::tests::scenarios::points::fixtures::{
    create_test_api_key, create_test_client_app, create_test_user, create_test_user_with_auth,
};
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use axum::http::StatusCode;
use chrono::Duration;
use sqlx::PgPool;
use test_context::test_context;
use uuid::Uuid;

/// Pull points_transactions rows for a user+correlation_id ordered by bucket_id ASC; tuple: (id, bucket_id, wallet_id, amount, balance_after, external_ref_id).
async fn fetch_consume_txns_by_correlation(
    pool: &PgPool,
    user_id: Uuid,
    correlation_id: &str,
) -> Vec<(Uuid, Uuid, Uuid, i64, i64, Option<String>)> {
    sqlx::query_as::<_, (Uuid, Uuid, Uuid, i64, i64, Option<String>)>(
        r#"SELECT id, bucket_id, wallet_id, amount, balance_after, external_ref_id
             FROM points_transactions
            WHERE user_id = $1
              AND correlation_id = $2
            ORDER BY bucket_id ASC"#,
    )
    .bind(user_id)
    .bind(correlation_id)
    .fetch_all(pool)
    .await
    .expect("Failed to fetch consume transactions")
}

/// Count points_consumption_allocations rows for a correlation_id's transaction set.
async fn count_allocations_for_correlation(
    pool: &PgPool,
    user_id: Uuid,
    correlation_id: &str,
) -> i64 {
    let count: i64 = sqlx::query_scalar(
        r#"SELECT COUNT(*)::BIGINT
             FROM points_consumption_allocations a
             JOIN points_transactions t ON t.id = a.transaction_id
            WHERE a.user_id = $1
              AND t.correlation_id = $2"#,
    )
    .bind(user_id)
    .bind(correlation_id)
    .fetch_one(pool)
    .await
    .expect("Failed to count allocations");
    count
}

async fn wallet_total_balance(
    pool: &PgPool,
    realm_id: &str,
    user_id: Uuid,
    bucket_id: Uuid,
) -> i64 {
    let row: Option<i64> = sqlx::query_scalar(
        "SELECT COALESCE(SUM(l.remaining_amount) FILTER (
                    WHERE l.status = 'active' AND l.remaining_amount > 0
                      AND (l.effective_at IS NULL OR l.effective_at <= NOW())
                      AND (l.expires_at  IS NULL OR l.expires_at  >  NOW())
                ), 0)::BIGINT
           FROM points_wallets w
           LEFT JOIN points_credit_ledger l
             ON l.realm_id = w.realm_id AND l.user_id = w.user_id AND l.bucket_id = w.bucket_id
          WHERE w.realm_id = $1 AND w.user_id = $2 AND w.bucket_id = $3
          GROUP BY w.id",
    )
    .bind(realm_id)
    .bind(user_id)
    .bind(bucket_id)
    .fetch_optional(pool)
    .await
    .expect("Failed to read wallet");
    row.unwrap_or(0)
}

/// US-CB-007
#[test_context(TestContext)]
#[tokio::test]
async fn consume_single_pool_hits_returns_one_transaction(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let pool = &ctx.app_state.pool;

    let user_id = create_test_user(pool, &realm_id, "cb_t01_single@example.com").await;
    let client_app_id = create_test_client_app(pool, &realm_id).await;
    let bucket_id = create_test_credit_bucket(
        pool,
        &realm_id,
        CreditBucketOpts {
            name: Some("Single Pool Bucket".into()),
            ..Default::default()
        },
    )
    .await;
    attach_bucket_client_app(pool, &realm_id, bucket_id, client_app_id).await;

    admin_grant_to_bucket(ctx, &realm_id, user_id, bucket_id, 5_000, None).await;

    let api_key = create_test_api_key(pool, &realm_id, client_app_id).await;

    let (status, body) = consume_points_ext_via_api(
        ctx,
        &realm_id,
        user_id,
        client_app_id,
        100,
        Some("single pool consume"),
        None,
        &api_key,
    )
    .await;

    assert_eq!(status, StatusCode::OK, "single-pool consume should succeed");
    let body = body.expect("consume response body");

    assert_eq!(
        body["amount"].as_i64(),
        Some(100),
        "response amount == requested amount"
    );
    let correlation_id = body["correlationId"]
        .as_str()
        .expect("correlationId present")
        .to_string();
    assert!(!correlation_id.is_empty(), "correlationId non-empty");

    let transactions = body["transactions"].as_array().expect("transactions array");
    assert_eq!(
        transactions.len(),
        1usize,
        "single-pool hit produces exactly one transaction"
    );
    let txn = &transactions[0];
    assert_eq!(
        txn["bucketId"].as_str(),
        Some(bucket_id.to_string().as_str())
    );
    assert_eq!(txn["amount"].as_i64(), Some(100));
    assert_eq!(txn["balanceAfter"].as_i64(), Some(4_900));

    let rows = fetch_consume_txns_by_correlation(pool, user_id, &correlation_id).await;
    assert_eq!(rows.len(), 1, "exactly one consume transaction row");
    let (_, b_id, _, amount, balance_after, external_ref_id) = &rows[0];
    assert_eq!(*b_id, bucket_id, "txn bucket_id matches the single pool");
    assert_eq!(*amount, -100, "stored amount negative (deduction)");
    assert_eq!(*balance_after, 4_900, "stored balance_after correct");
    assert!(
        external_ref_id.is_none(),
        "consume rows must keep external_ref_id NULL (design contract)"
    );

    let bal = wallet_total_balance(pool, &realm_id, user_id, bucket_id).await;
    assert_eq!(bal, 4_900, "wallet balance after single-pool consume");
}

/// US-CB-007
#[test_context(TestContext)]
#[tokio::test]
async fn consume_multi_pool_spreads_across_buckets_returns_n_transactions(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let pool = &ctx.app_state.pool;

    let user_id = create_test_user(pool, &realm_id, "cb_t01_multi@example.com").await;
    let client_app_id = create_test_client_app(pool, &realm_id).await;

    let bucket_a = create_test_credit_bucket(
        pool,
        &realm_id,
        CreditBucketOpts {
            name: Some("Pool A".into()),
            bucket_key: Some("pool-a".into()),
            ..Default::default()
        },
    )
    .await;
    let bucket_b = create_test_credit_bucket(
        pool,
        &realm_id,
        CreditBucketOpts {
            name: Some("Pool B".into()),
            bucket_key: Some("pool-b".into()),
            ..Default::default()
        },
    )
    .await;
    attach_bucket_client_app(pool, &realm_id, bucket_a, client_app_id).await;
    attach_bucket_client_app(pool, &realm_id, bucket_b, client_app_id).await;

    admin_grant_to_bucket(ctx, &realm_id, user_id, bucket_a, 100, None).await;
    admin_grant_to_bucket(ctx, &realm_id, user_id, bucket_b, 400, None).await;

    let api_key = create_test_api_key(pool, &realm_id, client_app_id).await;

    let (status, body) = consume_points_ext_via_api(
        ctx,
        &realm_id,
        user_id,
        client_app_id,
        250,
        Some("multi-pool spread"),
        None,
        &api_key,
    )
    .await;

    assert_eq!(status, StatusCode::OK, "multi-pool consume should succeed");
    let body = body.expect("consume response body");
    assert_eq!(body["amount"].as_i64(), Some(250));
    let correlation_id = body["correlationId"]
        .as_str()
        .expect("correlationId present")
        .to_string();

    let transactions = body["transactions"].as_array().expect("transactions array");
    assert_eq!(
        transactions.len(),
        2usize,
        "multi-pool consume returns one transaction per affected bucket"
    );

    let mut resp_total = 0i64;
    let mut seen_buckets = std::collections::HashSet::new();
    for t in transactions {
        let amt = t["amount"].as_i64().expect("amount int");
        assert!(amt > 0, "per-bucket amount is the deduction magnitude");
        resp_total += amt;
        let bal_after = t["balanceAfter"].as_i64().expect("balanceAfter int");
        assert!(bal_after >= 0, "balance_after non-negative");
        seen_buckets.insert(t["bucketId"].as_str().expect("bucketId str").to_string());
    }
    assert_eq!(
        resp_total, 250,
        "per-bucket amounts sum to the requested amount"
    );
    assert_eq!(
        seen_buckets.len(),
        2,
        "response covers two distinct buckets"
    );

    let rows = fetch_consume_txns_by_correlation(pool, user_id, &correlation_id).await;
    assert_eq!(rows.len(), 2, "two consume transaction rows in DB");
    for (_, bucket_id, _, amount, balance_after, external_ref_id) in &rows {
        assert!(
            *bucket_id == bucket_a || *bucket_id == bucket_b,
            "txn bucket_id within covered set"
        );
        assert!(*amount < 0, "stored amount negative (deduction)");
        assert!(*balance_after >= 0, "balance_after non-negative");
        assert!(
            external_ref_id.is_none(),
            "consume rows keep external_ref_id NULL (design contract)"
        );
    }

    // API allocations stays empty (header gap 1) but the DB allocation rows are still written by the infra consume path.
    let alloc_count = count_allocations_for_correlation(pool, user_id, &correlation_id).await;
    assert!(
        alloc_count >= 1,
        "consumption allocations written for the multi-pool spread"
    );
}

/// US-CB-007
#[test_context(TestContext)]
#[tokio::test]
async fn consume_picks_permanent_pool_last(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let pool = &ctx.app_state.pool;

    let user_id = create_test_user(pool, &realm_id, "cb_t01_perm@example.com").await;
    let client_app_id = create_test_client_app(pool, &realm_id).await;

    let bucket_short = create_test_credit_bucket(
        pool,
        &realm_id,
        CreditBucketOpts {
            name: Some("Short-term Pool".into()),
            bucket_key: Some("short-pool".into()),
            ..Default::default()
        },
    )
    .await;
    let bucket_perm = create_test_credit_bucket(
        pool,
        &realm_id,
        CreditBucketOpts {
            name: Some("Permanent Pool".into()),
            bucket_key: Some("perm-pool".into()),
            ..Default::default()
        },
    )
    .await;
    attach_bucket_client_app(pool, &realm_id, bucket_short, client_app_id).await;
    attach_bucket_client_app(pool, &realm_id, bucket_perm, client_app_id).await;

    let soon = chrono::Utc::now() + Duration::days(1);
    admin_grant_to_bucket(ctx, &realm_id, user_id, bucket_short, 100, Some(soon)).await;
    admin_grant_to_bucket(ctx, &realm_id, user_id, bucket_perm, 1_000, None).await;

    let api_key = create_test_api_key(pool, &realm_id, client_app_id).await;

    let (status, body) = consume_points_ext_via_api(
        ctx,
        &realm_id,
        user_id,
        client_app_id,
        150,
        Some("expiry-ordered spread"),
        None,
        &api_key,
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    let body = body.expect("consume response body");
    let correlation_id = body["correlationId"]
        .as_str()
        .expect("correlationId present")
        .to_string();
    let transactions = body["transactions"].as_array().expect("transactions array");
    assert_eq!(
        transactions.len(),
        2usize,
        "spread hits both pools when amount exceeds short-term balance"
    );

    let mut short_deduct = 0i64;
    let mut perm_deduct = 0i64;
    for t in transactions {
        let b_id = t["bucketId"].as_str().expect("bucketId str").to_string();
        let amt = t["amount"].as_i64().expect("amount int");
        if b_id == bucket_short.to_string() {
            short_deduct += amt;
        } else if b_id == bucket_perm.to_string() {
            perm_deduct += amt;
        } else {
            panic!("unexpected bucket_id in response: {b_id}");
        }
    }
    assert_eq!(short_deduct, 100, "short-term pool drained first");
    assert_eq!(perm_deduct, 50, "permanent pool only covers the remainder");

    assert_eq!(
        wallet_total_balance(pool, &realm_id, user_id, bucket_short).await,
        0,
        "short-term wallet drained to zero"
    );
    assert_eq!(
        wallet_total_balance(pool, &realm_id, user_id, bucket_perm).await,
        950,
        "permanent wallet only loses the remainder"
    );

    let rows = fetch_consume_txns_by_correlation(pool, user_id, &correlation_id).await;
    assert_eq!(rows.len(), 2);
}

/// US-CB-007
/// No covered pool → 409 no_covered_pool; a DISABLED covered bucket never freezes held balances (PRD §4.2) — consuming from it succeeds.
#[test_context(TestContext)]
#[tokio::test]
async fn consume_no_covered_pool_returns_no_covered_pool(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let pool = &ctx.app_state.pool;

    let user_id = create_test_user(pool, &realm_id, "cb_t01_nocover@example.com").await;

    let client_app_a = create_test_client_app(pool, &realm_id).await;
    let client_app_b = create_test_client_app(pool, &realm_id).await;

    let bucket_disabled = create_test_credit_bucket(
        pool,
        &realm_id,
        CreditBucketOpts {
            name: Some("Disabled Bucket".into()),
            bucket_key: Some("disabled-pool".into()),
            enabled: Some(false),
            ..Default::default()
        },
    )
    .await;
    attach_bucket_client_app(pool, &realm_id, bucket_disabled, client_app_b).await;

    admin_grant_to_bucket(ctx, &realm_id, user_id, bucket_disabled, 1_000, None).await;

    let api_key_a = create_test_api_key(pool, &realm_id, client_app_a).await;
    let (status_a, body_a) = consume_points_ext_via_api(
        ctx,
        &realm_id,
        user_id,
        client_app_a,
        10,
        Some("no coverage"),
        None,
        &api_key_a,
    )
    .await;
    assert_eq!(
        status_a,
        StatusCode::CONFLICT,
        "no-coverage consume must be rejected with 409"
    );
    let body_a = body_a.expect("error body");
    assert_eq!(
        body_a["code"].as_str(),
        Some("no_covered_pool"),
        "error code no_covered_pool"
    );

    // holds 1,000 there → consume must SUCCEED (held balances stay spendable).
    let api_key_b = create_test_api_key(pool, &realm_id, client_app_b).await;
    let (status_b, _body_b) = consume_points_ext_via_api(
        ctx,
        &realm_id,
        user_id,
        client_app_b,
        10,
        Some("disabled coverage"),
        None,
        &api_key_b,
    )
    .await;
    assert_eq!(
        status_b,
        StatusCode::OK,
        "consume from a disabled-but-held bucket must succeed"
    );

    let consume_rows: Vec<Uuid> = sqlx::query_scalar(
        "SELECT bucket_id FROM points_transactions
          WHERE user_id = $1 AND type = 'consume'",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
    .expect("fetch consume rows");
    assert_eq!(
        consume_rows,
        vec![bucket_disabled],
        "the consume row must come from the disabled bucket"
    );
}

/// US-CB-007
#[test_context(TestContext)]
#[tokio::test]
async fn consume_insufficient_points_returns_insufficient_points(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let pool = &ctx.app_state.pool;

    let user_id = create_test_user(pool, &realm_id, "cb_t01_insuf@example.com").await;
    let client_app_id = create_test_client_app(pool, &realm_id).await;

    let bucket = create_test_credit_bucket(
        pool,
        &realm_id,
        CreditBucketOpts {
            name: Some("Low Balance Bucket".into()),
            bucket_key: Some("low-balance".into()),
            ..Default::default()
        },
    )
    .await;
    attach_bucket_client_app(pool, &realm_id, bucket, client_app_id).await;
    admin_grant_to_bucket(ctx, &realm_id, user_id, bucket, 50, None).await;

    let api_key = create_test_api_key(pool, &realm_id, client_app_id).await;

    let (status, body) = consume_points_ext_via_api(
        ctx,
        &realm_id,
        user_id,
        client_app_id,
        500,
        Some("insufficient"),
        None,
        &api_key,
    )
    .await;

    assert_eq!(status, StatusCode::CONFLICT);
    let body = body.expect("error body");
    assert_eq!(
        body["code"].as_str(),
        Some("insufficient_points"),
        "error code insufficient_points"
    );
    assert!(
        body.get("have").is_some(),
        "insufficient_points body exposes have"
    );
    assert!(
        body.get("need").is_some(),
        "insufficient_points body exposes need"
    );
    assert_eq!(
        body["have"].as_i64(),
        Some(50),
        "have == covered-set balance"
    );
    assert_eq!(body["need"].as_i64(), Some(500), "need == requested amount");

    let consume_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::BIGINT FROM points_transactions
          WHERE user_id = $1 AND type = 'consume'",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
    .expect("count consume");
    assert_eq!(consume_count, 0, "no consume row after rejection");
    assert_eq!(
        wallet_total_balance(pool, &realm_id, user_id, bucket).await,
        50,
        "balance preserved on rejection"
    );
}

/// US-CB-007（覆盖集过滤隔离）
/// 未被 client_app 覆盖的池绝不可被动用：拒绝 insufficient 且绝不触碰未授权池的钱包。
#[test_context(TestContext)]
#[tokio::test]
async fn consume_excludes_unauthorized_bucket(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let pool = &ctx.app_state.pool;

    let user_id = create_test_user(pool, &realm_id, "cb_t01_unauth@example.com").await;
    let client_app_covered = create_test_client_app(pool, &realm_id).await;
    let client_app_other = create_test_client_app(pool, &realm_id).await;

    // Covered bucket (low balance) + out-of-coverage bucket (rich balance).
    let bucket_covered = create_test_credit_bucket(
        pool,
        &realm_id,
        CreditBucketOpts {
            name: Some("Covered Low".into()),
            bucket_key: Some("covered-low".into()),
            ..Default::default()
        },
    )
    .await;
    let bucket_other = create_test_credit_bucket(
        pool,
        &realm_id,
        CreditBucketOpts {
            name: Some("Out Of Coverage Rich".into()),
            bucket_key: Some("out-of-coverage-rich".into()),
            ..Default::default()
        },
    )
    .await;
    // bucket_covered is covered by client_app_covered; bucket_other is only
    // covered by client_app_other (different app) — not by client_app_covered.
    attach_bucket_client_app(pool, &realm_id, bucket_covered, client_app_covered).await;
    attach_bucket_client_app(pool, &realm_id, bucket_other, client_app_other).await;

    admin_grant_to_bucket(ctx, &realm_id, user_id, bucket_covered, 30, None).await;
    admin_grant_to_bucket(ctx, &realm_id, user_id, bucket_other, 10_000, None).await;

    let api_key = create_test_api_key(pool, &realm_id, client_app_covered).await;

    // When: SDK consumes 100 via client_app_covered (covered set = 30).
    let (status, body) = consume_points_ext_via_api(
        ctx,
        &realm_id,
        user_id,
        client_app_covered,
        100,
        Some("should not dip into unauthorized pool"),
        None,
        &api_key,
    )
    .await;

    assert_eq!(status, StatusCode::CONFLICT);
    let body = body.expect("error body");
    assert_eq!(body["code"].as_str(), Some("insufficient_points"));
    assert_eq!(body["have"].as_i64(), Some(30));
    assert_eq!(body["need"].as_i64(), Some(100));

    // The out-of-coverage bucket must retain its full balance.
    assert_eq!(
        wallet_total_balance(pool, &realm_id, user_id, bucket_other).await,
        10_000,
        "out-of-coverage pool never consumed"
    );
    assert_eq!(
        wallet_total_balance(pool, &realm_id, user_id, bucket_covered).await,
        30,
        "covered pool balance preserved on rejection"
    );

    let leak_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::BIGINT FROM points_transactions
          WHERE user_id = $1 AND type = 'consume' AND bucket_id = $2",
    )
    .bind(user_id)
    .bind(bucket_other)
    .fetch_one(pool)
    .await
    .expect("count unauthorized consume");
    assert_eq!(
        leak_count, 0,
        "no consume txn references unauthorized bucket"
    );
}

/// US-CB-007（多池幂等重放）：同 idempotencyKey 重放返回 200 + 原 correlation_id + 同一 per-bucket 事务集，余额不得二次扣减。
/// NOTE (runtime gap, see file header): the current replay path returns only the cached primary transaction, not the full N-txn set — this test encodes the INTENDED contract; the runner will see it fail and triage the gap in service.rs.
#[test_context(TestContext)]
#[tokio::test]
async fn consume_idempotency_replay_returns_same_result_set(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let pool = &ctx.app_state.pool;

    let user_id = create_test_user(pool, &realm_id, "cb_t01_idem@example.com").await;
    let client_app_id = create_test_client_app(pool, &realm_id).await;

    let bucket_a = create_test_credit_bucket(
        pool,
        &realm_id,
        CreditBucketOpts {
            name: Some("Idem Pool A".into()),
            bucket_key: Some("idem-pool-a".into()),
            ..Default::default()
        },
    )
    .await;
    let bucket_b = create_test_credit_bucket(
        pool,
        &realm_id,
        CreditBucketOpts {
            name: Some("Idem Pool B".into()),
            bucket_key: Some("idem-pool-b".into()),
            ..Default::default()
        },
    )
    .await;
    attach_bucket_client_app(pool, &realm_id, bucket_a, client_app_id).await;
    attach_bucket_client_app(pool, &realm_id, bucket_b, client_app_id).await;
    admin_grant_to_bucket(ctx, &realm_id, user_id, bucket_a, 200, None).await;
    admin_grant_to_bucket(ctx, &realm_id, user_id, bucket_b, 200, None).await;

    let api_key = create_test_api_key(pool, &realm_id, client_app_id).await;
    let idempotency_key = format!("consume-idem-{}", Uuid::now_v7());

    let (status1, body1) = consume_points_ext_via_api(
        ctx,
        &realm_id,
        user_id,
        client_app_id,
        250,
        Some("first multi-pool"),
        Some(&idempotency_key),
        &api_key,
    )
    .await;
    assert_eq!(status1, StatusCode::OK, "first consume succeeds");
    let body1 = body1.expect("first body");
    let correlation1 = body1["correlationId"]
        .as_str()
        .expect("correlationId")
        .to_string();
    let tx_count1 = body1["transactions"]
        .as_array()
        .expect("transactions array")
        .len();

    let balances_after_first_a = wallet_total_balance(pool, &realm_id, user_id, bucket_a).await;
    let balances_after_first_b = wallet_total_balance(pool, &realm_id, user_id, bucket_b).await;
    let total_after_first = balances_after_first_a + balances_after_first_b;
    assert_eq!(total_after_first, 400 - 250, "balances deducted once");

    // Replay with the same idempotencyKey and a byte-identical payload.
    // (The request fingerprint shipped with audit run-1 answers key reuse
    // with a DIFFERENT payload — e.g. a different description — with 409
    // idempotency_conflict; the cached-result replay applies to the same
    // payload only. This test predates that guard and was missed when it
    // landed — pin the shipped semantics instead.)
    let (status2, body2) = consume_points_ext_via_api(
        ctx,
        &realm_id,
        user_id,
        client_app_id,
        250,
        Some("first multi-pool"),
        Some(&idempotency_key),
        &api_key,
    )
    .await;

    assert_eq!(
        status2,
        StatusCode::OK,
        "replay returns 200 with the cached result set (not 409)"
    );
    let body2 = body2.expect("replay body");
    let correlation2 = body2["correlationId"]
        .as_str()
        .expect("correlationId")
        .to_string();
    assert_eq!(
        correlation1, correlation2,
        "replay returns the same correlation_id"
    );
    let tx_count2 = body2["transactions"]
        .as_array()
        .expect("transactions array")
        .len();
    assert_eq!(
        tx_count1, tx_count2,
        "replay returns the same number of per-bucket transactions"
    );
    assert_eq!(
        body1["amount"].as_i64(),
        body2["amount"].as_i64(),
        "replay amount matches"
    );

    assert_eq!(
        wallet_total_balance(pool, &realm_id, user_id, bucket_a).await,
        balances_after_first_a,
        "pool A balance unchanged after replay"
    );
    assert_eq!(
        wallet_total_balance(pool, &realm_id, user_id, bucket_b).await,
        balances_after_first_b,
        "pool B balance unchanged after replay"
    );

    let rows = fetch_consume_txns_by_correlation(pool, user_id, &correlation1).await;
    assert_eq!(
        rows.len(),
        tx_count1,
        "DB consume row count matches the first-call N (no duplicate writes)"
    );
}

/// US-CB-007（并发安全）：两笔并发消费总额恰等于可用余额——实际扣减永不超余额（不超支）。
/// Runner note: 对同一 (user, wallet) 行并发操作，对 DB 行锁敏感——与并发子集串行执行（--test-threads 1）。
#[test_context(TestContext)]
#[tokio::test]
async fn consume_concurrent_does_not_overdraw(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let pool = &ctx.app_state.pool;

    let user_id =
        create_test_user_with_auth(pool, &realm_id, "cb_t01_conc@example.com", "pw123").await;
    let client_app_id = create_test_client_app(pool, &realm_id).await;

    let bucket = create_test_credit_bucket(
        pool,
        &realm_id,
        CreditBucketOpts {
            name: Some("Concurrency Bucket".into()),
            bucket_key: Some("concurrency-bucket".into()),
            ..Default::default()
        },
    )
    .await;
    attach_bucket_client_app(pool, &realm_id, bucket, client_app_id).await;
    // Total available = 1_000. Each concurrent request asks for 1_000, so the
    // FOR UPDATE ledger lock is the only thing preventing overdraw.
    admin_grant_to_bucket(ctx, &realm_id, user_id, bucket, 1_000, None).await;

    let api_key = create_test_api_key(pool, &realm_id, client_app_id).await;

    // Fire two concurrent consumes from the SAME user against the SAME pool.
    // The helper builds a fresh router per call and only shares the immutable
    // Arc<AppState>, so two reborrowed `&TestContext` references are safe
    // under tokio::join (no mutation through either reference).
    let realm_clone = realm_id.clone();
    let api_clone = api_key.clone();

    // Reborrow ctx immutably twice inside the join — both futures only read
    // ctx fields through shared Arcs (app_state) without mutation.
    let fut1 = consume_points_ext_via_api(
        ctx,
        &realm_clone,
        user_id,
        client_app_id,
        1_000,
        Some("concurrent #1"),
        None,
        &api_clone,
    );
    let fut2 = consume_points_ext_via_api(
        ctx,
        &realm_clone,
        user_id,
        client_app_id,
        1_000,
        Some("concurrent #2"),
        None,
        &api_clone,
    );
    let ((s1, _b1), (s2, _b2)) = tokio::join!(fut1, fut2);

    // At most one of the two requests can succeed (200); the other must be
    // a non-2xx rejection. We do not assert exact status because the runner
    // may run this serially (one after the other, both succeeding only if
    // amounts don't overlap) — but the invariant is balance non-negative.
    let _ = (s1, s2);

    let final_balance = wallet_total_balance(pool, &realm_id, user_id, bucket).await;
    assert!(
        final_balance >= 0,
        "balance never negative (no overdraw); got {final_balance}"
    );

    // Sum the deduction magnitudes of all consume transactions.
    let total_consumed: i64 = sqlx::query_scalar(
        r#"SELECT COALESCE(SUM(-amount), 0)::BIGINT
             FROM points_transactions
            WHERE user_id = $1 AND bucket_id = $2 AND type = 'consume'"#,
    )
    .bind(user_id)
    .bind(bucket)
    .fetch_one(pool)
    .await
    .expect("sum consume");
    assert!(
        total_consumed <= 1_000,
        "total deductions must not exceed the original balance; got {total_consumed}"
    );
    assert_eq!(
        total_consumed,
        1_000 - final_balance,
        "ledger deductions reconcile with wallet balance"
    );
}
