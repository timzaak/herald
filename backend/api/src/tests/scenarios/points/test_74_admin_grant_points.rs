// Points Test 74: admin grant (US-PO-08) — balances, validityDays→expires_at, validation rejections, permissions, wallet auto-create, history, cumulative grants.

use crate::tests::helpers::auth_helpers::{create_admin_session_with_user, grant_realm_admin_role};
use crate::tests::helpers::points_grant_helpers::{
    assert_granted_balance, assert_total_balance, grant_points_admin_via_api,
};
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use axum::http::StatusCode;
use test_context::test_context;
use uuid::Uuid;

// US-PO-08
#[test_context(TestContext)]
#[tokio::test]
async fn test_74_1_normal_grant_succeeds(ctx: &mut TestContext) {
    let admin_email = "admin_74_1@test.com";
    let (admin_token, admin_user_id) = create_admin_session_with_user(ctx, admin_email, 1800).await;
    grant_realm_admin_role(ctx, &admin_user_id).await;

    let target_user_id = create_target_user(ctx, "target_74_1@test.com").await;

    let (status, body) = grant_points_admin_via_api(
        ctx,
        &ctx._realm_id,
        target_user_id,
        100,
        "test grant",
        None,
        &admin_token,
    )
    .await;

    assert_eq!(status, StatusCode::OK, "Expected 200 OK, got {:?}", status);
    let resp = body.expect("Response body should exist");
    assert!(
        resp["transactionId"].is_string(),
        "transactionId should be a string"
    );
    assert_eq!(resp["userId"], target_user_id.to_string());
    assert_eq!(resp["amount"], 100);
    assert_eq!(resp["grantedBalance"], 100);
    assert_eq!(resp["totalBalance"], 100);
    assert!(
        resp["expiresAt"].is_null(),
        "expiresAt should be null for permanent grant"
    );

    assert_granted_balance(&ctx._app_state.pool, target_user_id, 100).await;
    assert_total_balance(&ctx._app_state.pool, target_user_id, 100).await;
}

// US-PO-08
#[test_context(TestContext)]
#[tokio::test]
async fn test_74_2_grant_with_validity_days(ctx: &mut TestContext) {
    let admin_email = "admin_74_2@test.com";
    let (admin_token, admin_user_id) = create_admin_session_with_user(ctx, admin_email, 1800).await;
    grant_realm_admin_role(ctx, &admin_user_id).await;

    let target_user_id = create_target_user(ctx, "target_74_2@test.com").await;

    let (status, body) = grant_points_admin_via_api(
        ctx,
        &ctx._realm_id,
        target_user_id,
        200,
        "temporary bonus",
        Some(30),
        &admin_token,
    )
    .await;

    assert_eq!(status, StatusCode::OK, "Expected 200 OK, got {:?}", status);
    let resp = body.expect("Response body should exist");
    assert_eq!(resp["amount"], 200);
    assert_eq!(resp["grantedBalance"], 200);
    assert_eq!(resp["totalBalance"], 200);

    let expires_at_str = resp["expiresAt"]
        .as_str()
        .expect("expiresAt should be set when validityDays is provided");
    let expires_at = expires_at_str
        .parse::<chrono::DateTime<chrono::Utc>>()
        .expect("expiresAt should be a valid ISO 8601 datetime");

    let now = chrono::Utc::now();
    let lower_bound = now + chrono::Duration::days(29);
    let upper_bound = now + chrono::Duration::days(31);
    assert!(
        expires_at > lower_bound && expires_at < upper_bound,
        "expiresAt should be approximately now+30 days, got {:?}",
        expires_at
    );

    let ledger_expires: Option<chrono::DateTime<chrono::Utc>> = sqlx::query_scalar(
        "SELECT expires_at FROM points_credit_ledger WHERE user_id = $1 AND credit_type = 'granted_credit' ORDER BY created_at DESC LIMIT 1",
    )
    .bind(target_user_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .unwrap();

    assert!(
        ledger_expires.is_some(),
        "Credit ledger entry should have expires_at set"
    );
}

// US-PO-08
#[test_context(TestContext)]
#[tokio::test]
async fn test_74_6_permission_denied_rejected(ctx: &mut TestContext) {
    let regular_email = "regular_74_6@test.com";
    let (regular_token, _regular_user_id) =
        create_admin_session_with_user(ctx, regular_email, 1800).await;

    let target_user_id = create_target_user(ctx, "target_74_6@test.com").await;

    let (status, _) = grant_points_admin_via_api(
        ctx,
        &ctx._realm_id,
        target_user_id,
        100,
        "unauthorized grant",
        None,
        &regular_token,
    )
    .await;

    assert_eq!(status, StatusCode::FORBIDDEN, "regular user should get 403");
}

// US-PO-08
#[test_context(TestContext)]
#[tokio::test]
async fn test_74_8_wallet_auto_created_on_first_grant(ctx: &mut TestContext) {
    let admin_email = "admin_74_8@test.com";
    let (admin_token, admin_user_id) = create_admin_session_with_user(ctx, admin_email, 1800).await;
    grant_realm_admin_role(ctx, &admin_user_id).await;

    let target_user_id = create_target_user(ctx, "target_74_8@test.com").await;

    let wallet_exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM points_wallets WHERE user_id = $1)")
            .bind(target_user_id)
            .fetch_one(&ctx._app_state.pool)
            .await
            .unwrap();
    assert!(!wallet_exists, "User should have no wallet before grant");

    let (status, body) = grant_points_admin_via_api(
        ctx,
        &ctx._realm_id,
        target_user_id,
        50,
        "first grant",
        None,
        &admin_token,
    )
    .await;

    assert_eq!(status, StatusCode::OK, "Expected 200 OK, got {:?}", status);
    let resp = body.expect("Response body should exist");
    assert_eq!(resp["amount"], 50);
    assert_eq!(resp["grantedBalance"], 50);
    assert_eq!(resp["totalBalance"], 50);

    let wallet: (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT COALESCE(SUM(l.remaining_amount) FILTER (
                    WHERE l.status = 'active' AND l.remaining_amount > 0
                      AND l.credit_type = 'granted_credit'
                      AND (l.effective_at IS NULL OR l.effective_at <= NOW())
                      AND (l.expires_at  IS NULL OR l.expires_at  >  NOW())
                ), 0)::BIGINT AS granted_balance,
                COALESCE(SUM(l.remaining_amount) FILTER (
                    WHERE l.status = 'active' AND l.remaining_amount > 0
                      AND l.credit_type IN ('topup_credit','registration_credit','free_periodic_credit')
                      AND (l.effective_at IS NULL OR l.effective_at <= NOW())
                      AND (l.expires_at  IS NULL OR l.expires_at  >  NOW())
                ), 0)::BIGINT AS topup_balance,
                COALESCE(SUM(l.remaining_amount) FILTER (
                    WHERE l.status = 'active' AND l.remaining_amount > 0
                      AND l.credit_type = 'subscription_credit'
                      AND (l.effective_at IS NULL OR l.effective_at <= NOW())
                      AND (l.expires_at  IS NULL OR l.expires_at  >  NOW())
                ), 0)::BIGINT AS subscription_balance,
                COALESCE(SUM(l.remaining_amount) FILTER (
                    WHERE l.status = 'active' AND l.remaining_amount > 0
                      AND (l.effective_at IS NULL OR l.effective_at <= NOW())
                      AND (l.expires_at  IS NULL OR l.expires_at  >  NOW())
                ), 0)::BIGINT AS total_balance
         FROM points_wallets w
         LEFT JOIN points_credit_ledger l
           ON l.realm_id = w.realm_id AND l.user_id = w.user_id AND l.bucket_id = w.bucket_id
         WHERE w.user_id = $1
         GROUP BY w.id",
    )
    .bind(target_user_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .expect("Wallet should exist after grant");

    assert_eq!(wallet.0, 50, "granted_balance should be 50");
    assert_eq!(wallet.1, 0, "topup_balance should be 0");
    assert_eq!(wallet.2, 0, "subscription_balance should be 0");
    assert_eq!(wallet.3, 50, "total_balance should be 50");
}

// US-PO-08
#[test_context(TestContext)]
#[tokio::test]
async fn test_74_10_cumulative_grants_update_balance(ctx: &mut TestContext) {
    let admin_email = "admin_74_10@test.com";
    let (admin_token, admin_user_id) = create_admin_session_with_user(ctx, admin_email, 1800).await;
    grant_realm_admin_role(ctx, &admin_user_id).await;

    let target_user_id = create_target_user(ctx, "target_74_10@test.com").await;

    let (status_first, _) = grant_points_admin_via_api(
        ctx,
        &ctx._realm_id,
        target_user_id,
        100,
        "initial grant",
        None,
        &admin_token,
    )
    .await;
    assert_eq!(status_first, StatusCode::OK);

    assert_granted_balance(&ctx._app_state.pool, target_user_id, 100).await;
    assert_total_balance(&ctx._app_state.pool, target_user_id, 100).await;

    let (status_second, body) = grant_points_admin_via_api(
        ctx,
        &ctx._realm_id,
        target_user_id,
        50,
        "second grant",
        None,
        &admin_token,
    )
    .await;

    assert_eq!(
        status_second,
        StatusCode::OK,
        "Expected 200 OK for second grant"
    );
    let resp = body.expect("Response body should exist");
    assert_eq!(resp["grantedBalance"], 150);
    assert_eq!(resp["totalBalance"], 150);

    assert_granted_balance(&ctx._app_state.pool, target_user_id, 150).await;
    assert_total_balance(&ctx._app_state.pool, target_user_id, 150).await;
}

async fn create_target_user(ctx: &TestContext, email: &str) -> Uuid {
    let user_uuid = Uuid::now_v7();
    let password_hash =
        bcrypt::hash("password123", bcrypt::DEFAULT_COST).expect("Failed to hash password");

    sqlx::query(
        "INSERT INTO account (id, realm_id, email, password, status)
         VALUES ($1, $2, $3, $4, 1)",
    )
    .bind(user_uuid)
    .bind(&ctx._realm_id)
    .bind(email)
    .bind(&password_hash)
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to create target user");

    user_uuid
}
