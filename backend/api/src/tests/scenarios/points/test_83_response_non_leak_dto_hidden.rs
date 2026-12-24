// Point-time non-leak invariants: admin list_wallets must not leak future-effective rows; PointsTransactionResponse.effective_at is admin/audit-only
// (points.view JSON must have the effectiveAt key ABSENT via skip_serializing_if; points.manage includes the real value); no read path may touch removed wallet Stored columns.
// JSON inspected via serde_json::Value to assert KEY presence/absence (the skip_serializing_if contract), not just value.

use crate::tests::helpers::auth_helpers::{create_admin_session_with_user, grant_realm_admin_role};
use crate::tests::helpers::points_helpers::{
    assert_derived_balance, count_future_effective_active_rows,
    create_credit_ledger_entry_with_effective_at,
};
use crate::tests::helpers::test_setup_helpers::record_test_user_consent;
use crate::tests::scenarios::points::fixtures::*;
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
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

/// Creates a points_wallets row with the post-migration schema (no stored balance columns); the legacy fixture still writes deleted columns.
async fn create_wallet_row_post_be_d11(
    ctx: &mut TestContext,
    user_id: Uuid,
    realm_id: &str,
) -> Uuid {
    let bucket_id = crate::tests::helpers::points_helpers::ensure_test_bucket_for_realm(
        &ctx._app_state.pool,
        realm_id,
    )
    .await;
    let wallet_id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO points_wallets
            (id, user_id, realm_id, bucket_id, total_recharged, total_consumed,
             total_topup_granted, total_subscription_granted, status)
         VALUES ($1, $2, $3, $4, 0, 0, 0, 0, 'active')
         ON CONFLICT (realm_id, user_id, bucket_id) DO NOTHING",
    )
    .bind(wallet_id)
    .bind(user_id)
    .bind(realm_id)
    .bind(bucket_id)
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to create points_wallets row (post-refactor schema)");

    sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM points_wallets WHERE realm_id = $1 AND user_id = $2 AND bucket_id = $3",
    )
    .bind(realm_id)
    .bind(user_id)
    .bind(bucket_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .expect("Failed to fetch wallet after ensure")
}

/// Seeds a recharge transaction whose external_ref_id matches the production LEFT JOIN pattern ("<source_id>:<txn_id>") so it resolves effective_at from the linked ledger.
async fn seed_topup_transaction_linked_to_ledger(
    ctx: &mut TestContext,
    user_id: Uuid,
    realm_id: &str,
    wallet_id: Uuid,
    ledger_source_id: &str,
    txn_type: &str,
    amount: i64,
) -> Uuid {
    let row = sqlx::query("SELECT bucket_id FROM points_wallets WHERE id = $1")
        .bind(wallet_id)
        .fetch_one(&ctx._app_state.pool)
        .await
        .expect("Failed to fetch wallet bucket_id");
    let bucket_id: Uuid = row.get("bucket_id");

    let txn_id = Uuid::now_v7();
    let external_ref_id = format!("{}:{}", ledger_source_id, txn_id);

    sqlx::query(
        "INSERT INTO points_transactions
            (id, wallet_id, user_id, realm_id, bucket_id, type, amount,
             balance_after, credit_type, external_ref_id, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $7, $8, $9, NOW(), NOW())",
    )
    .bind(txn_id)
    .bind(wallet_id)
    .bind(user_id)
    .bind(realm_id)
    .bind(bucket_id)
    .bind(txn_type)
    .bind(amount)
    .bind(CreditType::TopupCredit.to_string())
    .bind(&external_ref_id)
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to seed topup transaction linked to ledger");

    txn_id
}

async fn login(ctx: &mut TestContext, app_url: &str, email: &str, password: &str) -> String {
    let login_payload = json!({
        "clientId": ctx._client_id,
        "email": email,
        "password": password,
        "turnstileToken": "dummy"
    });
    let login_request = Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/login", ctx._realm_id))
        .header("content-type", "application/json")
        .header("x-forwarded-for", app_url)
        .body(Body::from(login_payload.to_string()))
        .unwrap();
    let login_response = ctx
        .create_unified_test_router()
        .oneshot(login_request)
        .await
        .unwrap();
    assert_eq!(login_response.status(), StatusCode::OK);
    let (_response, token) = crate::tests::extract_bearer_token(login_response).await;
    token.expect("Login should return accessToken")
}

// points.view response hides effectiveAt (key ABSENT, US-PU-002/003): the handler forces effective_at=None on the view path AND skip_serializing_if drops the key —
// asserting KEY ABSENCE is load-bearing: without the attribute the field would leak as "effectiveAt": null to regular users (metadata disclosure).
#[test_context(TestContext)]
#[tokio::test]
async fn test_user_transaction_response_hides_effective_at_for_view(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let app = ctx.create_unified_test_router();

    let email = "be-t09-view@example.com";
    let password = "password123";
    let user_id =
        create_test_user_with_auth(&ctx._app_state.pool, &realm_id, email, password).await;
    record_test_user_consent(&ctx._app_state.pool, user_id, &realm_id).await;

    let wallet_id = create_wallet_row_post_be_d11(ctx, user_id, &realm_id).await;

    let future_effective_at = Utc::now() + Duration::days(1);
    let ledger_source_id = format!("be-t09-view-ledger-{}", Uuid::now_v7());
    let ledger_id = create_credit_ledger_entry_with_effective_at(
        ctx,
        user_id,
        &realm_id,
        CreditType::TopupCredit,
        CreditSourceType::Topup,
        ledger_source_id.clone(),
        5_000,
        None,
        Some(future_effective_at),
    )
    .await;

    let txn_id = seed_topup_transaction_linked_to_ledger(
        ctx,
        user_id,
        &realm_id,
        wallet_id,
        &ledger_source_id,
        "recharge",
        5_000,
    )
    .await;

    assert_eq!(
        count_future_effective_active_rows(ctx, user_id, &realm_id).await,
        1,
        "precondition: the future-effective row exists"
    );
    let _ = (ledger_id, txn_id);

    let token = login(ctx, "3.3.4.1", email, password).await;
    let request = Request::builder()
        .method("GET")
        .uri("/api/user/transactions")
        .header("authorization", format!("Bearer {}", token))
        .body(Body::empty())
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let body_bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("Failed to read response body");
    let body: serde_json::Value =
        serde_json::from_slice(&body_bytes).expect("Failed to parse JSON");

    let items = body["items"]
        .as_array()
        .expect("response should contain items[]");
    let matching = items
        .iter()
        .find(|item| item["transactionType"].as_str() == Some("recharge"))
        .expect("the seeded recharge transaction should be in the response");

    assert!(
        matching.get("effectiveAt").is_none(),
        "points.view response must OMIT the `effectiveAt` key entirely (skip_serializing_if); \
         got: {:?}. If the key appears as `null`, someone removed the \
         skip_serializing_if attribute and regular users would see a \
         metadata field that should not exist on their view.",
        matching.get("effectiveAt")
    );
    assert!(
        !matching
            .as_object()
            .map(|o| o.contains_key("effectiveAt"))
            .unwrap_or(false),
        "points.view response must NOT contain `effectiveAt` key in any form (null or value)"
    );
}

// points.manage response includes effectiveAt with the real ledger value — admins/auditors distinguish pre-generated future periods from effective ones;
// the handler populates it only when the points.manage probe succeeds.
#[test_context(TestContext)]
#[tokio::test]
async fn test_admin_transaction_response_includes_effective_at_for_manage(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let app = ctx.create_unified_test_router();

    let user_email = "be-t09-manage-user@example.com";
    let user_password = "password123";
    let user_id =
        create_test_user_with_auth(&ctx._app_state.pool, &realm_id, user_email, user_password)
            .await;
    record_test_user_consent(&ctx._app_state.pool, user_id, &realm_id).await;

    let wallet_id = create_wallet_row_post_be_d11(ctx, user_id, &realm_id).await;

    let future_effective_at = Utc::now() + Duration::days(1);
    let ledger_source_id = format!("be-t09-manage-ledger-{}", Uuid::now_v7());
    create_credit_ledger_entry_with_effective_at(
        ctx,
        user_id,
        &realm_id,
        CreditType::TopupCredit,
        CreditSourceType::Topup,
        ledger_source_id.clone(),
        7_000,
        None,
        Some(future_effective_at),
    )
    .await;
    seed_topup_transaction_linked_to_ledger(
        ctx,
        user_id,
        &realm_id,
        wallet_id,
        &ledger_source_id,
        "recharge",
        7_000,
    )
    .await;

    let (token, _admin_user_id) =
        create_admin_session_with_user(ctx, "be-t09-admin@example.com", 1800).await;
    grant_realm_admin_role(ctx, &_admin_user_id).await;

    let request = Request::builder()
        .method("GET")
        .uri(format!("/api/points/transactions?userId={}", user_id))
        .header("authorization", format!("Bearer {}", token))
        .body(Body::empty())
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let body_bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("Failed to read response body");
    let body: serde_json::Value =
        serde_json::from_slice(&body_bytes).expect("Failed to parse JSON");

    let items = body["items"]
        .as_array()
        .expect("response should contain items[]");
    let matching = items
        .iter()
        .find(|item| item["transactionType"].as_str() == Some("recharge"))
        .expect("the seeded recharge transaction should be in the response");

    assert!(
        matching.get("effectiveAt").is_some(),
        "points.manage response MUST include the `effectiveAt` key (P1-2 admin/audit \
         path); got object keys: {:?}",
        matching.as_object().map(|o| o.keys().collect::<Vec<_>>())
    );
    let resp_effective = matching["effectiveAt"]
        .as_str()
        .expect("effectiveAt should serialize as an RFC3339 string");
    let parsed = chrono::DateTime::parse_from_rfc3339(resp_effective)
        .expect("effectiveAt should be a valid RFC3339 timestamp")
        .with_timezone(&Utc);
    let skew = (parsed - future_effective_at).num_seconds().abs();
    assert!(
        skew < 2,
        "points.manage effectiveAt ({}) should match the ledger future-effective timestamp ({}); \
         skew={}s",
        resp_effective,
        future_effective_at,
        skew
    );
}

// Admin list_wallets cross-user batched derived assembly must not leak future-effective rows (US-PO-02): typed balances/bucket_total from the batched derived SUM (same predicate as consumption),
// never from stored columns; a future-effective-only user shows zero available while lifetime analytics (stored) stay non-zero independently.
#[test_context(TestContext)]
#[tokio::test]
async fn test_admin_list_wallets_excludes_future_effective(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let app = ctx.create_unified_test_router();

    let user_future_email = "be-t09-lw-future@example.com";
    let user_now_email = "be-t09-lw-now@example.com";
    let user_pwd = "password123";
    let user_future =
        create_test_user_with_auth(&ctx._app_state.pool, &realm_id, user_future_email, user_pwd)
            .await;
    record_test_user_consent(&ctx._app_state.pool, user_future, &realm_id).await;
    let user_now =
        create_test_user_with_auth(&ctx._app_state.pool, &realm_id, user_now_email, user_pwd).await;
    record_test_user_consent(&ctx._app_state.pool, user_now, &realm_id).await;

    let wallet_future = create_wallet_row_post_be_d11(ctx, user_future, &realm_id).await;
    let wallet_now = create_wallet_row_post_be_d11(ctx, user_now, &realm_id).await;

    let future_at = Utc::now() + Duration::days(2);
    create_credit_ledger_entry_with_effective_at(
        ctx,
        user_future,
        &realm_id,
        CreditType::TopupCredit,
        CreditSourceType::Topup,
        format!("be-t09-lw-fut-a-{}", Uuid::now_v7()),
        2_500,
        None,
        Some(future_at),
    )
    .await;
    create_credit_ledger_entry_with_effective_at(
        ctx,
        user_future,
        &realm_id,
        CreditType::TopupCredit,
        CreditSourceType::Topup,
        format!("be-t09-lw-fut-b-{}", Uuid::now_v7()),
        1_500,
        None,
        Some(future_at),
    )
    .await;
    create_credit_ledger_entry_with_effective_at(
        ctx,
        user_now,
        &realm_id,
        CreditType::TopupCredit,
        CreditSourceType::Topup,
        format!("be-t09-lw-now-{}", Uuid::now_v7()),
        3_000,
        None,
        None, // effective_at=NULL ⟺ immediately available
    )
    .await;

    sqlx::query("UPDATE points_wallets SET total_recharged = 9999 WHERE id = $1")
        .bind(wallet_future)
        .execute(&ctx._app_state.pool)
        .await
        .expect("Failed to stamp analytics on user_future wallet");
    sqlx::query("UPDATE points_wallets SET total_recharged = 9999 WHERE id = $1")
        .bind(wallet_now)
        .execute(&ctx._app_state.pool)
        .await
        .expect("Failed to stamp analytics on user_now wallet");

    assert_derived_balance(ctx, user_future, &realm_id, CreditType::TopupCredit, 0).await;
    assert_derived_balance(ctx, user_now, &realm_id, CreditType::TopupCredit, 3_000).await;
    assert_eq!(
        count_future_effective_active_rows(ctx, user_future, &realm_id).await,
        2,
        "user_future has two future-effective rows that must not leak"
    );

    let (token, _admin_user_id) =
        create_admin_session_with_user(ctx, "be-t09-lw-admin@example.com", 1800).await;
    grant_realm_admin_role(ctx, &_admin_user_id).await;

    let request = Request::builder()
        .method("GET")
        .uri("/api/points/wallets".to_string())
        .header("authorization", format!("Bearer {}", token))
        .body(Body::empty())
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "admin list_wallets should return 200"
    );

    let body_bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("Failed to read response body");
    let body: serde_json::Value =
        serde_json::from_slice(&body_bytes).expect("Failed to parse JSON");

    let items = body["items"]
        .as_array()
        .expect("list_wallets response should contain items[]");

    let row_future = items
        .iter()
        .find(|item| item["userId"].as_str() == Some(user_future.to_string().as_str()))
        .unwrap_or_else(|| {
            panic!(
                "user_future should appear in list_wallets; items = {:?}",
                items
            )
        });
    assert_eq!(
        row_future["bucketTotal"].as_i64(),
        Some(0),
        "user_future (future-effective only) must show bucketTotal=0 in list_wallets — \
         future-effective rows must NOT leak into the admin available-balance view"
    );
    assert_eq!(
        row_future["balancesByType"]["topup"].as_i64(),
        Some(0),
        "user_future typed topup balance must be 0 (future-effective excluded)"
    );

    let row_now = items
        .iter()
        .find(|item| item["userId"].as_str() == Some(user_now.to_string().as_str()))
        .unwrap_or_else(|| {
            panic!(
                "user_now should appear in list_wallets; items = {:?}",
                items
            )
        });
    assert_eq!(
        row_now["bucketTotal"].as_i64(),
        Some(3_000),
        "user_now (immediately-available) bucketTotal should equal the active ledger sum"
    );
    assert_eq!(
        row_now["balancesByType"]["topup"].as_i64(),
        Some(3_000),
        "user_now typed topup balance should equal the immediately-available row"
    );

    // spendableFromPool regression guard: a pool-only bucket must surface its real pool balance, not null (gating predicate: non-zero OR has window view) —
    // without it user_now would render "充值余额 0" despite holding 3000 topup.
    assert_eq!(
        row_now["spendableFromPool"].as_i64(),
        Some(3_000),
        "user_now (pool-only bucket, active topup) must surface spendableFromPool=3000, \
         not null — pool-only buckets report their real pool balance"
    );
    assert!(
        row_future["spendableFromPool"].is_null(),
        "user_future (zero active pool balance, no quota windows) must keep \
         spendableFromPool null — both sides zero omits the field"
    );

    println!(
        "\n✅ Scenario #3 完成：管理员 list_wallets 跨用户批量派生不泄漏 future-effective \
         (user_future bucketTotal=0, user_now bucketTotal=3000)"
    );
}
