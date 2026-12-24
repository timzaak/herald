// Per-bucket query surface (US-CB-005, US-CB-006).
// Known contract gaps: (a) paged total reflects the PRE-filter page (tests assert only that returned items respect the filter);
// (b) WalletByBucket.name/enabled may serialize null — presence asserted, null tolerated;
// (c) a single GET /api/points/wallets handler groups by (bucket_id, user_id); user-facing and admin scenarios both use it.

#![allow(clippy::too_many_arguments)]

use crate::tests::helpers::billing_helpers::setup_billing_admin_session_with_user;
use crate::tests::helpers::credit_bucket_helpers::{
    CreditBucketOpts, admin_grant_to_bucket, auth_user_get_via_api, create_test_credit_bucket,
    grant_points_to_bucket, seed_transaction_on_bucket,
};
use crate::tests::helpers::{create_admin_session_with_user, grant_points_view_role};
use crate::tests::scenarios::points::fixtures::create_test_user;
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use axum::http::StatusCode;
use serde_json::Value;
use test_context::test_context;
use uuid::Uuid;

fn items_array(body: &Option<Value>) -> Option<&Vec<Value>> {
    body.as_ref()
        .and_then(|v| v.get("items"))
        .and_then(|i| i.as_array())
}

fn cross_bucket_total(body: &Option<Value>) -> Option<i64> {
    body.as_ref()
        .and_then(|v| v.get("crossBucketTotal"))
        .and_then(|n| n.as_i64())
}

fn find_row_by_bucket<'a>(items: &'a [Value], bucket_id: &str) -> Option<&'a Value> {
    items.iter().find(|r| {
        r.get("bucketId")
            .and_then(|v| v.as_str())
            .map(|s| s == bucket_id)
            .unwrap_or(false)
    })
}

/// US-CB-005
#[test_context(TestContext)]
#[tokio::test]
async fn user_wallets_grouped_by_bucket_with_cross_bucket_total(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let pool = ctx.app_state.pool.clone();

    let (token, user_id) =
        setup_billing_admin_session_with_user(ctx, "cb_t05_wallets_multi@example.com").await;

    let bucket_a = create_test_credit_bucket(
        &pool,
        &realm_id,
        CreditBucketOpts {
            name: Some("Bucket A".into()),
            bucket_key: Some(format!("bucket-a-{}", Uuid::now_v7())),
            ..Default::default()
        },
    )
    .await;
    let bucket_b = create_test_credit_bucket(
        &pool,
        &realm_id,
        CreditBucketOpts {
            name: Some("Bucket B".into()),
            bucket_key: Some(format!("bucket-b-{}", Uuid::now_v7())),
            ..Default::default()
        },
    )
    .await;

    let amount_a: i64 = 100;
    let amount_b: i64 = 250;
    admin_grant_to_bucket(ctx, &realm_id, user_id, bucket_a, amount_a, None).await;
    admin_grant_to_bucket(ctx, &realm_id, user_id, bucket_b, amount_b, None).await;

    let (status, body) = auth_user_get_via_api(ctx, "/api/points/wallets", "", &token).await;

    assert_eq!(
        status,
        StatusCode::OK,
        "wallets grouped: {:?} body={:?}",
        status,
        body
    );

    let items = items_array(&body).expect("wallets response must contain items[]");
    assert!(
        !items.is_empty(),
        "seeded two buckets — items[] must not be empty: {:?}",
        body
    );

    let row_a = find_row_by_bucket(items, &bucket_a.to_string())
        .expect("wallets items[] must contain bucket A row");
    let row_b = find_row_by_bucket(items, &bucket_b.to_string())
        .expect("wallets items[] must contain bucket B row");

    // Intended contract: rows expose bucketId/balancesByType/bucketTotal; name/enabled may be null (gap b) — assert presence only.
    for row in [row_a, row_b] {
        assert!(
            row.get("bucketId").is_some(),
            "row missing bucketId: {:?}",
            row
        );
        assert!(
            row.get("balancesByType").is_some(),
            "row missing balancesByType: {:?}",
            row
        );
        assert!(
            row.get("bucketTotal").is_some(),
            "row missing bucketTotal: {:?}",
            row
        );
        assert!(
            row.get("userId").is_some(),
            "row missing userId (WalletByBucket): {:?}",
            row
        );
        assert!(
            row.get("name").is_some(),
            "row missing `name` field (intended contract): {:?}",
            row
        );
        assert!(
            row.get("enabled").is_some(),
            "row missing `enabled` field (intended contract): {:?}",
            row
        );
    }

    let total_a = row_a
        .get("bucketTotal")
        .and_then(|v| v.as_i64())
        .expect("bucket A bucketTotal must be an integer");
    let total_b = row_b
        .get("bucketTotal")
        .and_then(|v| v.as_i64())
        .expect("bucket B bucketTotal must be an integer");
    assert_eq!(
        total_a, amount_a,
        "bucket A bucketTotal must equal its grant"
    );
    assert_eq!(
        total_b, amount_b,
        "bucket B bucketTotal must equal its grant"
    );

    let cross_total = cross_bucket_total(&body).expect("response must carry crossBucketTotal");
    assert_eq!(
        cross_total,
        amount_a + amount_b,
        "crossBucketTotal must equal the sum of per-bucket totals: body={:?}",
        body
    );
}

/// US-CB-005
#[test_context(TestContext)]
#[tokio::test]
async fn user_wallets_single_bucket_no_cross_bucket_total_degradation(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let pool = ctx.app_state.pool.clone();
    let (token, user_id) =
        setup_billing_admin_session_with_user(ctx, "cb_t05_wallets_single@example.com").await;

    let bucket = create_test_credit_bucket(
        &pool,
        &realm_id,
        CreditBucketOpts {
            name: Some("Only Bucket".into()),
            bucket_key: Some(format!("only-bucket-{}", Uuid::now_v7())),
            ..Default::default()
        },
    )
    .await;

    let amount: i64 = 80;
    admin_grant_to_bucket(ctx, &realm_id, user_id, bucket, amount, None).await;

    let (status, body) = auth_user_get_via_api(ctx, "/api/points/wallets", "", &token).await;

    assert_eq!(
        status,
        StatusCode::OK,
        "wallets single: {:?} body={:?}",
        status,
        body
    );

    let cross_total = cross_bucket_total(&body).expect("crossBucketTotal must always be present");
    let items = items_array(&body).expect("wallets response must contain items[]");

    let row = find_row_by_bucket(items, &bucket.to_string())
        .expect("single bucket must appear in items[]");
    let bucket_total = row
        .get("bucketTotal")
        .and_then(|v| v.as_i64())
        .expect("bucketTotal must be an integer");
    assert_eq!(
        bucket_total, amount,
        "single bucket total must equal its grant"
    );
    assert_eq!(
        cross_total, bucket_total,
        "single-bucket crossBucketTotal must equal that bucket's total: body={:?}",
        body
    );
}

/// US-CB-005
#[test_context(TestContext)]
#[tokio::test]
async fn user_wallets_empty_when_no_buckets(ctx: &mut TestContext) {
    let _realm_id = ctx._realm_id.clone();
    let (token, _user_id) =
        setup_billing_admin_session_with_user(ctx, "cb_t05_wallets_empty@example.com").await;

    let (status, body) = auth_user_get_via_api(ctx, "/api/points/wallets", "", &token).await;

    assert_eq!(
        status,
        StatusCode::OK,
        "wallets empty: {:?} body={:?}",
        status,
        body
    );

    let items = items_array(&body).expect("wallets response must contain items[] (possibly empty)");
    assert!(
        items.is_empty(),
        "user with no buckets must get an empty items[]: {:?}",
        body
    );
    let cross_total = cross_bucket_total(&body).expect("crossBucketTotal must always be present");
    assert_eq!(
        cross_total, 0,
        "empty wallets crossBucketTotal must be 0: body={:?}",
        body
    );
}

/// US-CB-006
#[test_context(TestContext)]
#[tokio::test]
async fn user_transactions_include_bucket_id_field(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let pool = ctx.app_state.pool.clone();
    let (token, user_id) =
        setup_billing_admin_session_with_user(ctx, "cb_t05_txn_field@example.com").await;

    let bucket = create_test_credit_bucket(
        &pool,
        &realm_id,
        CreditBucketOpts {
            name: Some("Txn Bucket".into()),
            bucket_key: Some(format!("txn-bucket-{}", Uuid::now_v7())),
            ..Default::default()
        },
    )
    .await;

    grant_points_to_bucket(
        ctx,
        &realm_id,
        user_id,
        bucket,
        herald_core::domain::points::entities::CreditType::GrantedCredit,
        herald_core::domain::points::entities::CreditSourceType::SystemGrant,
        50,
        None,
        Some(format!("txn-field-{}", Uuid::now_v7())),
        Some("txn field seed".into()),
        None,
    )
    .await
    .expect("grant_points_to_bucket for txn field scenario");

    let (status, body) = auth_user_get_via_api(
        ctx,
        "/api/points/transactions",
        &format!("userId={}", user_id),
        &token,
    )
    .await;

    assert_eq!(
        status,
        StatusCode::OK,
        "txn list: {:?} body={:?}",
        status,
        body
    );

    let items = body
        .as_ref()
        .and_then(|v| v.get("items"))
        .and_then(|i| i.as_array())
        .expect("transactions response must contain items[]");
    assert!(
        !items.is_empty(),
        "seeded one transaction — items[] must not be empty: {:?}",
        body
    );

    for row in items {
        assert!(
            row.get("bucketId").is_some(),
            "transaction row missing bucketId: {:?}",
            row
        );
    }
    let ours = items
        .iter()
        .find(|r| {
            r.get("bucketId")
                .and_then(|v| v.as_str())
                .map(|s| s == bucket.to_string())
                .unwrap_or(false)
        })
        .expect("seeded transaction must surface with its bucket's bucketId");
    assert_eq!(
        ours.get("bucketId").and_then(|v| v.as_str()),
        Some(bucket.to_string()).as_deref(),
        "seeded txn bucketId must match its pool: {:?}",
        ours
    );
}

/// US-CB-006
// Gap (a): the filter is applied handler-side on the returned page — asserts items belong to the filtered bucket, NOT that total reflects the filtered count.
#[test_context(TestContext)]
#[tokio::test]
async fn user_transactions_filtered_by_bucket_id(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let pool = ctx.app_state.pool.clone();
    let (token, user_id) =
        setup_billing_admin_session_with_user(ctx, "cb_t05_txn_filter@example.com").await;

    let bucket_keep = create_test_credit_bucket(
        &pool,
        &realm_id,
        CreditBucketOpts {
            name: Some("Keep Bucket".into()),
            bucket_key: Some(format!("keep-bucket-{}", Uuid::now_v7())),
            ..Default::default()
        },
    )
    .await;
    let bucket_drop = create_test_credit_bucket(
        &pool,
        &realm_id,
        CreditBucketOpts {
            name: Some("Drop Bucket".into()),
            bucket_key: Some(format!("drop-bucket-{}", Uuid::now_v7())),
            ..Default::default()
        },
    )
    .await;

    seed_transaction_on_bucket(
        &pool,
        &realm_id,
        user_id,
        bucket_keep,
        "grant",
        30,
        chrono::Utc::now(),
    )
    .await;
    seed_transaction_on_bucket(
        &pool,
        &realm_id,
        user_id,
        bucket_drop,
        "grant",
        40,
        chrono::Utc::now(),
    )
    .await;

    let query = format!("userId={}&bucketId={}", user_id, bucket_keep);
    let (status, body) =
        auth_user_get_via_api(ctx, "/api/points/transactions", &query, &token).await;

    assert_eq!(
        status,
        StatusCode::OK,
        "txn filtered: {:?} body={:?}",
        status,
        body
    );

    let items = body
        .as_ref()
        .and_then(|v| v.get("items"))
        .and_then(|i| i.as_array())
        .expect("filtered transactions response must contain items[]");

    for row in items {
        let row_bucket = row
            .get("bucketId")
            .and_then(|v| v.as_str())
            .unwrap_or("<missing>");
        assert_eq!(
            row_bucket,
            bucket_keep.to_string(),
            "filtered txn row must belong to bucket_keep, got {}: {:?}",
            row_bucket,
            row
        );
    }

    assert!(
        items
            .iter()
            .any(|r| r.get("bucketId").and_then(|v| v.as_str())
                == Some(bucket_keep.to_string()).as_deref()),
        "filtered items[] must contain the keep-bucket transaction: {:?}",
        body
    );
    assert!(
        !items
            .iter()
            .any(|r| r.get("bucketId").and_then(|v| v.as_str())
                == Some(bucket_drop.to_string()).as_deref()),
        "filtered items[] must NOT contain the drop-bucket transaction: {:?}",
        body
    );
}

/// US-CB-005
#[test_context(TestContext)]
#[tokio::test]
async fn admin_wallets_cross_tenant_with_user_id(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let pool = ctx.app_state.pool.clone();

    let (admin_token, admin_id) =
        setup_billing_admin_session_with_user(ctx, "cb_t05_admin_view@example.com").await;

    let user_a = create_test_user(&pool, &realm_id, "cb_t05_user_a@example.com").await;
    let user_b = create_test_user(&pool, &realm_id, "cb_t05_user_b@example.com").await;

    let shared_bucket = create_test_credit_bucket(
        &pool,
        &realm_id,
        CreditBucketOpts {
            name: Some("Shared Bucket".into()),
            bucket_key: Some(format!("shared-bucket-{}", Uuid::now_v7())),
            ..Default::default()
        },
    )
    .await;

    admin_grant_to_bucket(ctx, &realm_id, user_a, shared_bucket, 60, None).await;
    admin_grant_to_bucket(ctx, &realm_id, user_b, shared_bucket, 90, None).await;

    let (status, body) = auth_user_get_via_api(ctx, "/api/points/wallets", "", &admin_token).await;

    assert_eq!(
        status,
        StatusCode::OK,
        "admin wallets: {:?} body={:?}",
        status,
        body
    );

    let items = items_array(&body).expect("admin wallets response must contain items[]");

    let bucket_str = shared_bucket.to_string();
    let bucket_rows: Vec<&Value> = items
        .iter()
        .filter(|r| r.get("bucketId").and_then(|v| v.as_str()) == Some(bucket_str.as_str()))
        .collect();

    assert!(
        bucket_rows.len() >= 2,
        "admin view must expand per (user, bucket) — expected ≥2 rows for shared bucket, got {}: {:?}",
        bucket_rows.len(),
        body
    );

    let user_ids: Vec<String> = bucket_rows
        .iter()
        .filter_map(|r| r.get("userId").and_then(|v| v.as_str()).map(String::from))
        .collect();
    assert!(
        user_ids.contains(&user_a.to_string()),
        "admin view must include user_a's row for shared bucket: {:?}",
        body
    );
    assert!(
        user_ids.contains(&user_b.to_string()),
        "admin view must include user_b's row for shared bucket: {:?}",
        body
    );

    assert!(
        !user_ids.contains(&admin_id.to_string()),
        "admin viewer without a shared-bucket wallet must not appear: {:?}",
        body
    );

    let row_a = bucket_rows
        .iter()
        .find(|r| r.get("userId").and_then(|v| v.as_str()) == Some(user_a.to_string()).as_deref())
        .expect("user_a row must be present");
    let row_b = bucket_rows
        .iter()
        .find(|r| r.get("userId").and_then(|v| v.as_str()) == Some(user_b.to_string()).as_deref())
        .expect("user_b row must be present");
    assert_eq!(
        row_a.get("bucketTotal").and_then(|v| v.as_i64()),
        Some(60),
        "user_a bucketTotal must equal her grant: {:?}",
        row_a
    );
    assert_eq!(
        row_b.get("bucketTotal").and_then(|v| v.as_i64()),
        Some(90),
        "user_b bucketTotal must equal her grant: {:?}",
        row_b
    );
}

// Self-service GET /api/user/wallets (regular-user read surface): /api/points/* sits behind the admin-console session gate, so the user points.view story lives here.
// points.view-only caller sees only its own rows (hard-scoped by handler + token scope); ?search is ignored (no such field);
// crossBucketTotal is the caller's OWN sum, not the realm-wide total.
#[test_context(TestContext)]
#[tokio::test]
async fn points_view_only_user_sees_only_own_wallets(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let pool = ctx.app_state.pool.clone();

    let other_user = create_test_user(&pool, &realm_id, "cb_t05_view_only_other@example.com").await;

    let (viewer_token, viewer_id_str) =
        create_admin_session_with_user(ctx, "cb_t05_view_only@example.com", 1800).await;
    let viewer_id = Uuid::parse_str(&viewer_id_str).expect("viewer user_id must parse as UUID");
    grant_points_view_role(ctx, &viewer_id_str).await;

    let shared_bucket = create_test_credit_bucket(
        &pool,
        &realm_id,
        CreditBucketOpts {
            name: Some("Shared Bucket (view-only)".into()),
            bucket_key: Some(format!("shared-vo-{}", Uuid::now_v7())),
            ..Default::default()
        },
    )
    .await;

    let viewer_amount: i64 = 50;
    let other_amount: i64 = 777; // sentinel: must NEVER appear in the viewer's response
    admin_grant_to_bucket(
        ctx,
        &realm_id,
        viewer_id,
        shared_bucket,
        viewer_amount,
        None,
    )
    .await;
    admin_grant_to_bucket(
        ctx,
        &realm_id,
        other_user,
        shared_bucket,
        other_amount,
        None,
    )
    .await;

    let (status, body) = auth_user_get_via_api(ctx, "/api/user/wallets", "", &viewer_token).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "points.view-only user must list wallets (Gap #2): status={:?} body={:?}",
        status,
        body
    );

    let items = items_array(&body).expect("viewer wallets response must contain items[]");

    for row in items {
        let row_user = row
            .get("userId")
            .and_then(|v| v.as_str())
            .expect("row must carry userId");
        assert_eq!(
            row_user,
            viewer_id_str.as_str(),
            "DATA ISOLATION (Gap #2): points.view-only user must never see another \
             user's wallet row: row={:?}",
            row
        );
    }

    let viewer_row = find_row_by_bucket(items, &shared_bucket.to_string())
        .expect("viewer must see its own shared-bucket row");
    assert_eq!(
        viewer_row.get("bucketTotal").and_then(|v| v.as_i64()),
        Some(viewer_amount),
        "viewer's own bucketTotal must equal its grant: row={:?}",
        viewer_row
    );
    assert_eq!(
        cross_bucket_total(&body),
        Some(viewer_amount),
        "self-scoped crossBucketTotal must be the viewer's own sum ({}), not the \
         realm-wide sum ({}): body={:?}",
        viewer_amount,
        viewer_amount + other_amount,
        body
    );

    let (status2, body2) = auth_user_get_via_api(
        ctx,
        "/api/user/wallets",
        &format!("search={}", other_user),
        &viewer_token,
    )
    .await;
    assert_eq!(
        status2,
        StatusCode::OK,
        "search-of-other-user must still 200 (search stripped for non-managers): body={:?}",
        body2
    );
    let items2 = items_array(&body2).expect("search response must contain items[]");
    for row in items2 {
        let row_user = row
            .get("userId")
            .and_then(|v| v.as_str())
            .expect("row must carry userId");
        assert_eq!(
            row_user,
            viewer_id_str.as_str(),
            "DATA ISOLATION: search=<other-user> must not leak other user's row: row={:?}",
            row
        );
    }
    assert_eq!(
        cross_bucket_total(&body2),
        Some(viewer_amount),
        "search=<other-user> must yield the same self-scoped total (search ignored): body={:?}",
        body2
    );
}

/// US-MWGR-004
#[test_context(TestContext)]
#[tokio::test]
async fn test_multi_wallet_grant_rule_bucket_references_and_user_non_leak(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let bucket = crate::tests::scenarios::points::multi_wallet_grant_rule_scenarios::seed_bucket(
        ctx, &realm_id, true,
    )
    .await;
    let mapping = crate::tests::scenarios::points::multi_wallet_grant_rule_scenarios::seed_mapping(
        ctx, &realm_id, "one_time",
    )
    .await;
    let mapping_rule =
        crate::tests::scenarios::points::multi_wallet_grant_rule_scenarios::seed_rule(
            ctx,
            &realm_id,
            Some(mapping),
            bucket,
            &["topup"],
            "fixed",
            Some(10),
            false,
            0,
        )
        .await;
    let registration_rule =
        crate::tests::scenarios::points::multi_wallet_grant_rule_scenarios::seed_rule(
            ctx,
            &realm_id,
            None,
            bucket,
            &["registration"],
            "fixed",
            Some(5),
            true,
            1,
        )
        .await;

    let token = crate::tests::helpers::billing_helpers::setup_billing_admin_session(
        ctx,
        "multi-wallet-bucket-reference@test.com",
    )
    .await;
    let (status, body) = crate::tests::helpers::credit_bucket_helpers::auth_admin_request_via_api(
        ctx,
        "GET",
        &format!("/api/bill/credit-buckets/{bucket}"),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let refs = body
        .as_ref()
        .and_then(|b| b.get("ruleReferences"))
        .and_then(Value::as_array)
        .expect("management detail carries ruleReferences");
    assert_eq!(refs.len(), 2);
    assert!(refs.iter().any(|r| {
        r["ruleId"] == mapping_rule.to_string()
            && r["ownerType"] == "entitlement_mapping"
            && r["enabled"] == false
    }));
    assert!(refs.iter().any(|r| {
        r["ruleId"] == registration_rule.to_string()
            && r["ownerType"] == "realm_registration"
            && r["enabled"] == true
    }));

    let empty_bucket =
        crate::tests::scenarios::points::multi_wallet_grant_rule_scenarios::seed_bucket(
            ctx, &realm_id, true,
        )
        .await;
    let (status, empty) = crate::tests::helpers::credit_bucket_helpers::auth_admin_request_via_api(
        ctx,
        "GET",
        &format!("/api/bill/credit-buckets/{empty_bucket}"),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        empty.as_ref().unwrap()["ruleReferences"]
            .as_array()
            .unwrap()
            .len(),
        0
    );

    let (user_token, user_id) =
        create_admin_session_with_user(ctx, "multi-wallet-reference-user@test.com", 1800).await;
    grant_points_view_role(ctx, &user_id).await;
    admin_grant_to_bucket(
        ctx,
        &realm_id,
        Uuid::parse_str(&user_id).expect("user id"),
        bucket,
        7,
        None,
    )
    .await;
    let (status, user_wallets) =
        auth_user_get_via_api(ctx, "/api/user/wallets", "", &user_token).await;
    assert_eq!(status, StatusCode::OK);
    let user_items = items_array(&user_wallets).expect("user wallet response carries items");
    let user_bucket = find_row_by_bucket(user_items, &bucket.to_string())
        .expect("user wallet response contains granted bucket");
    assert!(
        user_bucket.get("ruleReferences").is_none(),
        "ordinary user response must not leak ruleReferences"
    );

    let spec: Value =
        serde_json::to_value(crate::application::http::server::build_openapi_spec()).unwrap();
    let wallet_schema = &spec["components"]["schemas"]["WalletByBucket"]["properties"];
    assert!(
        wallet_schema.get("ruleReferences").is_none(),
        "ordinary wallet schema must not leak ruleReferences"
    );
}

// WHY: grant-time expires_at was only echoed in the grant write response — query surfaces had no supply for points.md §4.1 「查看即将过期的池子类型积分」.
// Pinned: by-bucket expiresAt = MIN over live expiring ledger rows; permanent-only pools keep null; flat + self-service views share the projection.
// expiry written at grant time (`points_credit_ledger.expires_at`) was only
#[test_context(TestContext)]
#[tokio::test]
async fn wallet_queries_surface_pool_expiry(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let pool = ctx.app_state.pool.clone();

    let (token, user_id) =
        setup_billing_admin_session_with_user(ctx, "cb_t05_pool_expiry@example.com").await;

    let bucket_a = create_test_credit_bucket(
        &pool,
        &realm_id,
        CreditBucketOpts {
            name: Some("Expiring Pool A".into()),
            bucket_key: Some(format!("bucket-exp-a-{}", Uuid::now_v7())),
            ..Default::default()
        },
    )
    .await;
    let bucket_b = create_test_credit_bucket(
        &pool,
        &realm_id,
        CreditBucketOpts {
            name: Some("Permanent Pool B".into()),
            bucket_key: Some(format!("bucket-exp-b-{}", Uuid::now_v7())),
            ..Default::default()
        },
    )
    .await;

    let earlier_expiry = chrono::Utc::now() + chrono::Duration::days(5);
    let later_expiry = chrono::Utc::now() + chrono::Duration::days(30);
    admin_grant_to_bucket(ctx, &realm_id, user_id, bucket_a, 120, Some(earlier_expiry)).await;
    admin_grant_to_bucket(ctx, &realm_id, user_id, bucket_a, 30, Some(later_expiry)).await;
    admin_grant_to_bucket(ctx, &realm_id, user_id, bucket_b, 80, None).await;

    let (status, body) = auth_user_get_via_api(ctx, "/api/points/wallets", "", &token).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "wallets list must succeed: status={status:?} body={body:?}"
    );

    let items = items_array(&body).expect("wallets response must contain items[]");
    let row_a = find_row_by_bucket(items, &bucket_a.to_string())
        .expect("items[] must contain the expiring pool row");
    let row_b = find_row_by_bucket(items, &bucket_b.to_string())
        .expect("items[] must contain the permanent pool row");

    let got_a = row_a
        .get("expiresAt")
        .and_then(|v| v.as_str())
        .expect(
            "expiring pool row must carry expiresAt — without it the 即将过期 capability \
             has no backend supply",
        )
        .parse::<chrono::DateTime<chrono::Utc>>()
        .expect("expiresAt must be a valid RFC3339 timestamp");
    assert!(
        (got_a - earlier_expiry).num_seconds().abs() < 1,
        "pool row expiresAt must equal the EARLIEST grant-time expiry (MIN over live \
         expiring ledger rows): expected ~{earlier_expiry:?}, got {got_a:?}"
    );
    assert!(
        row_b.get("expiresAt").is_none_or(|v| v.is_null()),
        "permanent-only pool must keep expiresAt null (永久有效 has no upcoming \
         expiry): row={row_b:?}"
    );

    let (status, body) =
        auth_user_get_via_api(ctx, &format!("/api/points/wallets/{}", user_id), "", &token).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "flat wallet view must succeed: status={status:?} body={body:?}"
    );
    let got_flat = body
        .as_ref()
        .and_then(|v| v.get("expiresAt"))
        .and_then(|v| v.as_str())
        .expect("flat wallet view must carry the user-total earliest pool expiry")
        .parse::<chrono::DateTime<chrono::Utc>>()
        .expect("expiresAt must be a valid RFC3339 timestamp");
    assert!(
        (got_flat - earlier_expiry).num_seconds().abs() < 1,
        "flat view expiresAt must be the earliest expiry across the user's pools \
         (~{earlier_expiry:?}), got {got_flat:?}"
    );

    let (status, body) = auth_user_get_via_api(ctx, "/api/user/wallets", "", &token).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "self-service wallets must succeed: status={status:?} body={body:?}"
    );
    let items = items_array(&body).expect("user wallets response must contain items[]");
    let user_row_a = find_row_by_bucket(items, &bucket_a.to_string())
        .expect("user wallets items[] must contain the expiring pool row");
    let user_row_b = find_row_by_bucket(items, &bucket_b.to_string())
        .expect("user wallets items[] must contain the permanent pool row");
    let got_user_a = user_row_a
        .get("expiresAt")
        .and_then(|v| v.as_str())
        .expect("self-service view must carry the pool expiry for the end user")
        .parse::<chrono::DateTime<chrono::Utc>>()
        .expect("expiresAt must be a valid RFC3339 timestamp");
    assert!(
        (got_user_a - earlier_expiry).num_seconds().abs() < 1,
        "self-service expiresAt must equal the earliest grant-time expiry: \
         expected ~{earlier_expiry:?}, got {got_user_a:?}"
    );
    assert!(
        user_row_b.get("expiresAt").is_none_or(|v| v.is_null()),
        "self-service permanent-only pool must keep expiresAt null: row={user_row_b:?}"
    );
}
