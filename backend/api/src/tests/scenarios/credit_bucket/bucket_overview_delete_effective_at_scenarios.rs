// Derived availability predicate behind bucket overview + delete guard (PRD credit-bucket.md:112). US-CB-001.
// (a) overview available balance EXCLUDES future-effective rows (never spendable balance);
// (b) future-effective-only bucket: delete 409 via historyReferences while holdersWithBalance stays 0 — sweeping would destroy a grant due to materialize;
// (c) currently-available row → 409 holdersWithBalance>=1;
// (d) active subscription → 409 regardless of balance.

#![allow(clippy::too_many_arguments)]

use crate::tests::helpers::billing_helpers::setup_billing_admin_session;
use crate::tests::helpers::credit_bucket_helpers::{
    CreditBucketOpts, attach_bucket_client_app, auth_admin_request_via_api,
    create_test_credit_bucket, seed_active_subscription_on_bucket,
};
use crate::tests::scenarios::points::fixtures::{create_test_client_app, create_test_user};
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use axum::http::StatusCode;
use chrono::{Duration, Utc};
use serde_json::Value;
use test_context::test_context;
use uuid::Uuid;

/// Availability predicate mirroring production compute_bucket_available_balances + the delete holders guard; local copy for SEED-TIME filtering only.
const DERIVED_AVAILABILITY_PREDICATE: &str = concat!(
    "status = 'active'",
    " AND remaining_amount > 0",
    " AND (effective_at IS NULL OR effective_at <= NOW())",
    " AND (expires_at IS NULL OR expires_at > NOW())"
);

/// Seeds a points_credit_ledger row on a SPECIFIC bucket with explicit effective_at/expires_at (None = immediately available / never expires).
/// Directory-specific variant: binds to a fresh bucket instead of the realm's legacy test bucket; touches no points_wallets stored columns (dropped). DB CHECK rejects effective_at > expires_at.
///
async fn seed_ledger_on_bucket_with_effective_at(
    pool: &sqlx::PgPool,
    realm_id: &str,
    user_id: Uuid,
    bucket_id: Uuid,
    credit_type: &str,
    source_type: &str,
    source_id: &str,
    amount: i64,
    expires_at: Option<chrono::DateTime<chrono::Utc>>,
    effective_at: Option<chrono::DateTime<chrono::Utc>>,
) -> Uuid {
    let ledger_id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO points_credit_ledger
            (id, user_id, realm_id, bucket_id, credit_type, source_type, source_id,
             granted_amount, used_amount, revoked_amount,
             expires_at, effective_at, status, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, 0, 0, $9, $10, 'active', NOW(), NOW())",
    )
    .bind(ledger_id)
    .bind(user_id)
    .bind(realm_id)
    .bind(bucket_id)
    .bind(credit_type)
    .bind(source_type)
    .bind(source_id)
    .bind(amount)
    .bind(expires_at)
    .bind(effective_at)
    .execute(pool)
    .await
    .expect("Failed to seed points_credit_ledger row on specific bucket");
    ledger_id
}

/// Counts rows matching the derived availability predicate (mirrors the delete holders guard) — proves which guard arm fires.
async fn count_available_ledger_rows_on_bucket(pool: &sqlx::PgPool, bucket_id: Uuid) -> i64 {
    let sql = format!(
        "SELECT COUNT(*)::BIGINT FROM points_credit_ledger
          WHERE bucket_id = $1 AND ({pred})",
        pred = DERIVED_AVAILABILITY_PREDICATE
    );
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
        .bind(bucket_id)
        .fetch_one(pool)
        .await
        .expect("Failed to count available ledger rows on bucket")
}

/// Counts ALL ledger rows on the bucket — sanity that a seeded future-effective row physically exists.
async fn count_all_ledger_rows_on_bucket(pool: &sqlx::PgPool, bucket_id: Uuid) -> i64 {
    sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*)::BIGINT FROM points_credit_ledger WHERE bucket_id = $1",
    )
    .bind(bucket_id)
    .fetch_one(pool)
    .await
    .expect("Failed to count all ledger rows on bucket")
}

fn error_code(body: &Option<Value>) -> Option<&str> {
    body.as_ref()
        .and_then(|v| v.get("code"))
        .and_then(|c| c.as_str())
}

fn int_field(body: &Option<Value>, field: &str) -> Option<i64> {
    body.as_ref()
        .and_then(|v| v.get(field))
        .and_then(|n| n.as_i64())
}

fn find_overview_row(body: &Value, bucket_id: Uuid) -> Option<&serde_json::Map<String, Value>> {
    body.get("rows").and_then(|v| v.as_array()).and_then(|arr| {
        arr.iter().find_map(|r| {
            r.as_object().filter(|m| {
                m.get("bucketId").and_then(|v| v.as_str()) == Some(&bucket_id.to_string())
            })
        })
    })
}

/// US-CB-001
/// Overview builds bucketTotal from the DERIVED SUM with the availability predicate; a future-effective-only bucket lists with bucketTotal == 0 (regression to the dropped stored column fails loud).
#[test_context(TestContext)]
#[tokio::test]
async fn test_bucket_overview_excludes_future_effective(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let token = setup_billing_admin_session(ctx, "cb_t10_ov_future@example.com").await;
    let pool = &ctx.app_state.pool;

    let client_app = create_test_client_app(pool, &realm_id).await;
    let bucket = create_test_credit_bucket(
        pool,
        &realm_id,
        CreditBucketOpts {
            name: Some("Future-Effective Only".into()),
            bucket_key: Some(format!("future-only-{}", Uuid::now_v7())),
            ..Default::default()
        },
    )
    .await;
    attach_bucket_client_app(pool, &realm_id, bucket, client_app).await;

    // Row is future-effective (NOW+1d), expiry wide — the ONLY reason it is excluded is the effective_at predicate, the exact regression pinned.
    let holder = create_test_user(pool, &realm_id, "cb_t10_ov_future_holder@example.com").await;
    let future_effective = Some(Utc::now() + Duration::days(1));
    let wide_expiry = Some(Utc::now() + Duration::days(30));
    seed_ledger_on_bucket_with_effective_at(
        pool,
        &realm_id,
        holder,
        bucket,
        "granted_credit",
        "admin_grant",
        &format!("t10-ov-future-{}", Uuid::now_v7()),
        400,
        wide_expiry,
        future_effective,
    )
    .await;

    assert_eq!(
        count_available_ledger_rows_on_bucket(pool, bucket).await,
        0,
        "future-effective row must NOT match the availability predicate"
    );
    assert_eq!(
        count_all_ledger_rows_on_bucket(pool, bucket).await,
        1,
        "the seeded future-effective row must still exist on the bucket"
    );

    let (status, body) = auth_admin_request_via_api(
        ctx,
        "GET",
        "/api/bill/credit-buckets/overview",
        &token,
        None,
    )
    .await;

    assert_eq!(
        status,
        StatusCode::OK,
        "overview: {:?} body={:?}",
        status,
        body
    );
    let body = body.expect("overview body must be present");

    let row = find_overview_row(&body, bucket).unwrap_or_else(|| {
        panic!(
            "future-effective-only bucket must still appear in overview rows; body: {}",
            body
        )
    });

    let bucket_total = row
        .get("bucketTotal")
        .and_then(|v| v.as_i64())
        .unwrap_or(-1);
    assert_eq!(
        bucket_total, 0,
        "bucketTotal MUST be 0 for a future-effective-only bucket (derived \
         predicate excludes effective_at > NOW()); got {} — overview is leaking \
         future-effective rows into the displayed available balance; body: {}",
        bucket_total, body
    );

    if let Some(by_ct) = row.get("byCreditType").and_then(|v| v.as_object()) {
        for typed_field in [
            "topup",
            "subscription",
            "granted",
            "registration",
            "freePeriodic",
        ] {
            if let Some(val) = by_ct.get(typed_field).and_then(|v| v.as_i64()) {
                assert_eq!(
                    val, 0,
                    "byCreditType.{} MUST be 0 for a future-effective-only bucket; \
                     got {} — body: {}",
                    typed_field, val, body
                );
            }
        }
    }
}

// No active subscription: the future-effective row is a history reference that blocks the delete; balance arm stays 0.

/// US-CB-001
/// Future-effective-only bucket: 409 via historyReferences (a pre-grant row is history that will materialize); holdersWithBalance stays 0; nothing swept.
#[test_context(TestContext)]
#[tokio::test]
async fn test_bucket_delete_rejected_when_only_future_effective(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let token = setup_billing_admin_session(ctx, "cb_t10_del_future@example.com").await;
    let pool = &ctx.app_state.pool;

    let client_app = create_test_client_app(pool, &realm_id).await;
    let bucket = create_test_credit_bucket(
        pool,
        &realm_id,
        CreditBucketOpts {
            name: Some("Del Future-Only".into()),
            bucket_key: Some(format!("del-future-{}", Uuid::now_v7())),
            ..Default::default()
        },
    )
    .await;
    attach_bucket_client_app(pool, &realm_id, bucket, client_app).await;

    let holder = create_test_user(pool, &realm_id, "cb_t10_del_future_holder@example.com").await;
    let future_effective = Some(Utc::now() + Duration::days(1));
    let wide_expiry = Some(Utc::now() + Duration::days(30));
    let ledger_id = seed_ledger_on_bucket_with_effective_at(
        pool,
        &realm_id,
        holder,
        bucket,
        "granted_credit",
        "admin_grant",
        &format!("t10-del-future-{}", Uuid::now_v7()),
        500,
        wide_expiry,
        future_effective,
    )
    .await;

    assert_eq!(
        count_available_ledger_rows_on_bucket(pool, bucket).await,
        0,
        "future-effective row must NOT count toward the balance arm of the delete guard"
    );

    let (status, body) = auth_admin_request_via_api(
        ctx,
        "DELETE",
        &format!("/api/bill/credit-buckets/{}", bucket),
        &token,
        None,
    )
    .await;

    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "delete of a future-effective-only bucket MUST be 409 bucket_in_use \
         (the pre-grant row is a history reference per PRD credit-bucket.md:112; \
         use disable to retire the bucket); got {}: {:?}",
        status,
        body
    );
    assert_eq!(
        error_code(&body),
        Some("bucket_in_use"),
        "expected bucket_in_use code, got: {:?}",
        body
    );
    assert!(
        int_field(&body, "historyReferences")
            .map(|n| n >= 1)
            .unwrap_or(false),
        "historyReferences MUST be >= 1 (the future-effective ledger row is counted \
         as history); got: {:?}",
        body
    );
    assert_eq!(
        int_field(&body, "holdersWithBalance"),
        Some(0),
        "holdersWithBalance MUST stay 0 — the future-effective row is not spendable \
         and must not leak into the balance arm; got: {:?}",
        body
    );
    assert_eq!(
        int_field(&body, "activeSubscriptions"),
        Some(0),
        "activeSubscriptions MUST be 0 (none seeded); got: {:?}",
        body
    );

    let still_exists: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM credit_buckets WHERE id = $1")
            .bind(bucket)
            .fetch_optional(pool)
            .await
            .expect("check bucket present after refused delete");
    assert!(
        still_exists.is_some(),
        "credit_buckets row MUST survive a refused delete"
    );

    // The future-effective ledger row survives the refused delete — no history sweep (destroying it would cancel a pending grant).
    let ledger_still: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM points_credit_ledger WHERE id = $1")
            .bind(ledger_id)
            .fetch_optional(pool)
            .await
            .expect("check ledger row present after refused delete");
    assert!(
        ledger_still.is_some(),
        "future-effective ledger row MUST survive a refused bucket delete — \
         history is preserved for the disable-instead remedy"
    );
}

/// US-CB-001
/// Currently-effective row → 409 holdersWithBalance>=1; pairs with the future-effective case to lock the derived predicate as sole authority for the count.
#[test_context(TestContext)]
#[tokio::test]
async fn test_bucket_delete_rejected_when_has_effective_balance(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let token = setup_billing_admin_session(ctx, "cb_t10_del_eff_bal@example.com").await;
    let pool = &ctx.app_state.pool;

    let client_app = create_test_client_app(pool, &realm_id).await;
    let bucket = create_test_credit_bucket(
        pool,
        &realm_id,
        CreditBucketOpts {
            name: Some("Del Effective Bal".into()),
            bucket_key: Some(format!("del-eff-bal-{}", Uuid::now_v7())),
            ..Default::default()
        },
    )
    .await;
    attach_bucket_client_app(pool, &realm_id, bucket, client_app).await;

    let holder = create_test_user(pool, &realm_id, "cb_t10_del_eff_bal_holder@example.com").await;
    seed_ledger_on_bucket_with_effective_at(
        pool,
        &realm_id,
        holder,
        bucket,
        "granted_credit",
        "admin_grant",
        &format!("t10-del-eff-bal-{}", Uuid::now_v7()),
        300,
        Some(Utc::now() + Duration::days(30)),
        None, // effective_at = NULL ⟺ immediately available
    )
    .await;

    assert_eq!(
        count_available_ledger_rows_on_bucket(pool, bucket).await,
        1,
        "currently-effective row MUST count under the availability predicate"
    );

    let (status, body) = auth_admin_request_via_api(
        ctx,
        "DELETE",
        &format!("/api/bill/credit-buckets/{}", bucket),
        &token,
        None,
    )
    .await;

    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "delete with currently-effective available balance MUST be 409 bucket_in_use \
         (derived guard); got {}: {:?}",
        status,
        body
    );
    assert_eq!(
        error_code(&body),
        Some("bucket_in_use"),
        "expected bucket_in_use code, got: {:?}",
        body
    );
    assert!(
        int_field(&body, "holdersWithBalance")
            .map(|n| n >= 1)
            .unwrap_or(false),
        "holdersWithBalance MUST be >= 1 (currently-effective row counted by the \
         derived guard); got: {:?}",
        body
    );

    let still_exists: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM credit_buckets WHERE id = $1")
            .bind(bucket)
            .fetch_optional(pool)
            .await
            .expect("check bucket still present after rejected delete");
    assert!(
        still_exists.is_some(),
        "credit_buckets row MUST still exist after a rejected delete (rollback)"
    );
}

// of ledger effective state)

/// US-CB-001
/// In-flight subscription blocks delete REGARDLESS of balance: paired with a future-effective-only ledger (derived balance 0) to prove the subscription arm is independent, not short-circuited by balance==0.
#[test_context(TestContext)]
#[tokio::test]
async fn test_bucket_delete_rejected_when_has_active_subscription(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let token = setup_billing_admin_session(ctx, "cb_t10_del_sub@example.com").await;
    let pool = &ctx.app_state.pool;

    let client_app = create_test_client_app(pool, &realm_id).await;
    let bucket = create_test_credit_bucket(
        pool,
        &realm_id,
        CreditBucketOpts {
            name: Some("Del Active Sub".into()),
            bucket_key: Some(format!("del-active-sub-{}", Uuid::now_v7())),
            ..Default::default()
        },
    )
    .await;
    attach_bucket_client_app(pool, &realm_id, bucket, client_app).await;

    seed_active_subscription_on_bucket(pool, &realm_id, bucket).await;

    // Also seed a future-effective row so derived balance is 0 — a regression skipping the subscription check when balance==0 would wrongly allow the delete.
    let holder = create_test_user(pool, &realm_id, "cb_t10_del_sub_holder@example.com").await;
    seed_ledger_on_bucket_with_effective_at(
        pool,
        &realm_id,
        holder,
        bucket,
        "subscription_credit",
        "subscription_initial",
        &format!("t10-del-sub-{}", Uuid::now_v7()),
        1000,
        Some(Utc::now() + Duration::days(30)),
        Some(Utc::now() + Duration::days(1)), // future-effective ⟹ not counted
    )
    .await;

    assert_eq!(
        count_available_ledger_rows_on_bucket(pool, bucket).await,
        0,
        "future-effective row must NOT count; the only blocker must be the subscription"
    );

    let (status, body) = auth_admin_request_via_api(
        ctx,
        "DELETE",
        &format!("/api/bill/credit-buckets/{}", bucket),
        &token,
        None,
    )
    .await;

    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "delete with an active subscription MUST be 409 bucket_in_use, even when \
         derived balance is 0 (subscription check is independent); \
         got {}: {:?}",
        status,
        body
    );
    assert_eq!(
        error_code(&body),
        Some("bucket_in_use"),
        "expected bucket_in_use code, got: {:?}",
        body
    );
    assert!(
        int_field(&body, "activeSubscriptions")
            .map(|n| n >= 1)
            .unwrap_or(false),
        "activeSubscriptions MUST be >= 1; got: {:?}",
        body
    );

    let still_exists: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM credit_buckets WHERE id = $1")
            .bind(bucket)
            .fetch_optional(pool)
            .await
            .expect("check bucket still present after rejected delete");
    assert!(
        still_exists.is_some(),
        "credit_buckets row MUST still exist after a rejected delete (rollback)"
    );
}
