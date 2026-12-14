// Points System Scenario Test 3: Balance Permission
//
// **User Story**: US-PU-01 (View My Points Balance)
// **Priority**: P0
//
// Permission semantics under test (view = read, manage = write):
//
// - Scenario 1.3: a regular user's token CANNOT reach the admin wallet view
//   at all — `/api/points/*` sits behind `require_admin_console_token`
//   (FirstParty + admin web console client), so the 403 comes from the
//   session-type gate, NOT from a permission check. This must stay true even
//   though the builtin user role holds `points.view`: regular users read
//   their own balance via the self-service `/api/user/wallets` endpoint.
//
// - Scenario 1.4: a `points.view`-ONLY admin-console caller CAN read
//   cross-user wallets/transactions and the credit-bucket catalog — `points.view`
//   is the single read authority (menu-visible must mean data-reachable; the
//   old view+manage double-check produced "menu visible but 403" traps).
//
// - Scenario 1.5: the same view-only caller CANNOT write (grant) —
//   `points.manage` is write-only authority.
//

use crate::tests::helpers::auth_helpers::{create_admin_session_with_user, grant_points_view_role};
use crate::tests::helpers::test_setup_helpers::record_test_user_consent;
use crate::tests::scenarios::points::fixtures::*;
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use serde_json::json;
use test_context::test_context;
use tower::ServiceExt;

/// Mint an admin-console (FirstParty) session whose caller holds ONLY
/// `points.view` (the points-viewer role: no `points.manage`).
async fn points_view_only_console_session(ctx: &mut TestContext) -> String {
    let (token, admin_user_id) =
        create_admin_session_with_user(ctx, "points-view-only@example.com", 1800).await;
    grant_points_view_role(ctx, &admin_user_id).await;
    token
}

/// Scenario 1.3: User Cannot View Another User's Balance
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_user_cannot_view_other_user_balance(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    // Given: User A with authentication, User B with points account
    println!("[Step 1] Create test users");

    let email_a = "user3a@example.com";
    let password_a = "password123";
    let user_a_id =
        create_test_user_with_auth(&ctx._app_state.pool, &ctx._realm_id, email_a, password_a).await;
    record_test_user_consent(&ctx._app_state.pool, user_a_id, &ctx._realm_id).await;

    let user_b_id =
        create_test_user(&ctx._app_state.pool, &ctx._realm_id, "user3b@example.com").await;
    record_test_user_consent(&ctx._app_state.pool, user_b_id, &ctx._realm_id).await;
    let balance_b = 5000;

    let account_b_id = create_test_points_wallet(&ctx._app_state.pool, user_b_id, balance_b).await;

    println!(
        "[Step 1] ✓ Test data created: user_a={}, user_b={}, account_b={}",
        user_a_id, user_b_id, account_b_id
    );

    // When: User A logs in and tries to view User B's balance
    println!("[Step 2] User A logs in");

    // Login as User A
    let login_payload = json!({
        "clientId": ctx._client_id,
        "email": email_a,
        "password": password_a,
        "turnstileToken": "dummy"
    });

    let login_request = Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/login", ctx._realm_id))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "3.3.3.3")
        .body(Body::from(login_payload.to_string()))
        .unwrap();

    let login_response = app.clone().oneshot(login_request).await.unwrap();
    assert_eq!(login_response.status(), StatusCode::OK);

    // Extract session token
    let (_response, token) = crate::tests::extract_bearer_token(login_response).await;
    let token = token.expect("Login should return accessToken");

    println!("[Step 2] ✓ User A logged in: token={}", token);

    println!("[Step 3] User A tries to view User B's balance");

    let request = Request::builder()
        .method("GET")
        .uri(format!("/api/points/wallets/{}", user_b_id))
        .header("authorization", format!("Bearer {}", token))
        .body(Body::empty())
        .unwrap();

    let response = app.clone().oneshot(request).await.unwrap();

    // Then: Verify 403 Forbidden
    println!("[Step 4] Verify 403 Forbidden");

    // The 403 comes from the admin-console session-type gate
    // (`require_admin_console_token`: FirstParty + admin web console client),
    // NOT from a permission check — User A holds the builtin user role's
    // `points.view`, and under "view = read" semantics that permission alone
    // would authorize cross-user reads IF the session type allowed it. The
    // session gate is the boundary that keeps regular-user tokens on the
    // self-service `/api/user/*` endpoints.
    assert_eq!(
        response.status(),
        StatusCode::FORBIDDEN,
        "Should return 403 Forbidden when a regular-user session hits the admin wallet view"
    );

    println!("[Step 4] ✓ 403 Forbidden returned correctly");

    println!("\n✅ Scenario 1.3 完成：普通用户会话被 admin-console 会话门拦截（403）");
}

/// Scenario 1.4: points.view-only console caller CAN read cross-user data
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_view_only_console_reads_cross_user(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    // Given: User B with a points account, and a points.view-ONLY
    // admin-console session (no points.manage).
    println!("[Step 1] Create target user with wallet");

    let user_b_id = create_test_user(
        &ctx._app_state.pool,
        &ctx._realm_id,
        "user3b-view@example.com",
    )
    .await;

    let account_b_id = create_test_points_wallet(&ctx._app_state.pool, user_b_id, 5000).await;

    println!("[Step 2] Mint points.view-only console session");
    let token = points_view_only_console_session(ctx).await;

    // When/Then: every admin read surface answers 200 for the view-only
    // caller — `points.view` is the single read authority. If any of these
    // regress to 403, the "menu visible but data 403" trap is back: the admin
    // sidebar shows these pages on `points.view`.
    let read_cases: [(&str, &str); 4] = [
        ("GET", &format!("/api/points/wallets/{}", user_b_id)),
        ("GET", "/api/points/wallets"),
        ("GET", "/api/points/transactions"),
        ("GET", "/api/bill/credit-buckets"),
    ];

    for (method, uri) in read_cases {
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header("authorization", format!("Bearer {}", token))
            .body(Body::empty())
            .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        assert_eq!(
            response.status(),
            StatusCode::OK,
            "points.view-only console caller must read {} {} — view is the read authority",
            method,
            uri
        );
    }

    println!("[Step 3] ✓ All read surfaces 200 for points.view-only caller");
    let _ = account_b_id; // wallet row exists so get_wallet returns real data
    println!("\n✅ Scenario 1.4 完成：仅持 points.view 的控制台会话可跨用户读取");
}

/// Scenario 1.5: points.view-only console caller CANNOT write (manage=write)
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_view_only_console_cannot_write(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    // Given: User B with a wallet; a points.view-only console session.
    let user_b_id = create_test_user(
        &ctx._app_state.pool,
        &ctx._realm_id,
        "user3b-write@example.com",
    )
    .await;
    let _account_b_id = create_test_points_wallet(&ctx._app_state.pool, user_b_id, 5000).await;

    let token = points_view_only_console_session(ctx).await;

    // When: the view-only caller tries to grant points (write).
    let grant_payload = json!({
        "userId": user_b_id.to_string(),
        "bucketId": "00000000-0000-0000-0000-000000000001",
        "amount": 100,
        "reason": "view-only write probe"
    });
    let request = Request::builder()
        .method("POST")
        .uri("/api/points/grant")
        .header("authorization", format!("Bearer {}", token))
        .header("content-type", "application/json")
        .body(Body::from(grant_payload.to_string()))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();

    // Then: 403 — `points.manage` is write-only authority; a reader must
    // never mutate balances. (If this flips to 200, read and write authority
    // have collapsed into one permission.)
    assert_eq!(
        response.status(),
        StatusCode::FORBIDDEN,
        "points.view-only console caller must NOT grant points — manage is write-only"
    );

    println!("✅ Scenario 1.5 完成：仅持 points.view 的控制台会话不可写（manage=纯写）");
}
