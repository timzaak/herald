use crate::tests::helpers::auth_helpers::{create_admin_session_with_user, grant_realm_admin_role};
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use herald_core::domain::authorization::permission_service::PermissionService;
use test_context::test_context;
use tower::ServiceExt;

/// Grants exactly one permission via a dedicated role (not the full realm-admin).
async fn grant_single_permission(ctx: &TestContext, user_id: &str, resource: &str, action: &str) {
    let role_uuid = uuid::Uuid::now_v7();
    sqlx::query(
        "INSERT INTO roles (id, name, description, realm_id, client_id, is_builtin)
         VALUES ($1, $2, $3, $4, $5, false)",
    )
    .bind(role_uuid)
    .bind(format!("test-role-{}-{}", resource, action))
    .bind(format!("Test role for {}.{} only", resource, action))
    .bind(&ctx._realm_id)
    .bind(&ctx._client_id)
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to create single-permission role");

    let policy_id = uuid::Uuid::now_v7();
    sqlx::query(
        "INSERT INTO role_policies (id, role_id, realm_id, resource, action)
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(policy_id)
    .bind(role_uuid)
    .bind(&ctx._realm_id)
    .bind(resource)
    .bind(action)
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to add single permission to role");

    let user_role_id = uuid::Uuid::now_v7();
    let user_uuid = uuid::Uuid::parse_str(user_id).expect("Failed to parse user_id as UUID");
    sqlx::query(
        "INSERT INTO user_roles (id, user_id, role_id, realm_id, client_id, principal_type, principal_id)
         VALUES ($1, $2, $3, $4, $5, $6, $2::text)
         ON CONFLICT DO NOTHING",
    )
    .bind(user_role_id)
    .bind(user_uuid)
    .bind(role_uuid)
    .bind(&ctx._realm_id)
    .bind(&ctx._client_id)
    .bind(herald_core::domain::authorization::principal_types::USER)
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to assign single-permission role to user");

    let _ = ctx
        ._app_state
        .permission_checker
        .invalidate_user_role_cache(&ctx._realm_id, user_id)
        .await;
}

// US-RA-010

#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_dashboard_view_grants_access(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    let (user_token, user_id) =
        create_admin_session_with_user(ctx, "dashboard-view-perm@test.com", 1800).await;
    grant_single_permission(ctx, &user_id, "dashboard", "view").await;

    let req = Request::builder()
        .method("GET")
        .uri("/api/dashboard/stats".to_string())
        .header(header::AUTHORIZATION, format!("Bearer {}", user_token))
        .body(Body::empty())
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();

    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "User with dashboard.view should get 200 OK"
    );
}

// US-RA-010

#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_dashboard_access_denied_without_view(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    let (user_token, user_id) =
        create_admin_session_with_user(ctx, "dashboard-no-view-perm@test.com", 1800).await;
    grant_single_permission(ctx, &user_id, "users", "view").await;

    let req = Request::builder()
        .method("GET")
        .uri("/api/dashboard/stats".to_string())
        .header(header::AUTHORIZATION, format!("Bearer {}", user_token))
        .body(Body::empty())
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();

    assert_eq!(
        resp.status(),
        StatusCode::FORBIDDEN,
        "User without dashboard.view should get 403 Forbidden"
    );
}

// US-AU-001

#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_audit_view_grants_list_access(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    let (user_token, user_id) =
        create_admin_session_with_user(ctx, "audit-view-list-perm@test.com", 1800).await;
    grant_single_permission(ctx, &user_id, "audit", "view").await;

    let req = Request::builder()
        .method("GET")
        .uri("/api/audit?page=0&pageSize=20".to_string())
        .header(header::AUTHORIZATION, format!("Bearer {}", user_token))
        .body(Body::empty())
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();

    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "User with audit.view should get 200 OK for audit list"
    );
}

// US-AU-003

#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_audit_view_grants_detail_access(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    let (_admin_token, admin_user_id) =
        create_admin_session_with_user(ctx, "audit-detail-admin@test.com", 1800).await;
    grant_realm_admin_role(ctx, &admin_user_id).await;

    let event_id = uuid::Uuid::now_v7();
    sqlx::query(
        "INSERT INTO audit_events (id, realm_id, category, action, actor_id, target_type, target_id, result, created_at)
         VALUES ($1, $2, 'auth', 'auth.login', $3, 'session', 'session-test', 'success', NOW())",
    )
    .bind(event_id)
    .bind(&ctx._realm_id)
    .bind(&admin_user_id)
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to seed audit event");

    let (user_token, user_id) =
        create_admin_session_with_user(ctx, "audit-view-detail-perm@test.com", 1800).await;
    grant_single_permission(ctx, &user_id, "audit", "view").await;

    let req = Request::builder()
        .method("GET")
        .uri(format!("/api/audit/{}", event_id))
        .header(header::AUTHORIZATION, format!("Bearer {}", user_token))
        .body(Body::empty())
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();

    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "User with audit.view should get 200 OK for audit event detail"
    );
}

// US-AU-001

#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_audit_users_view_insufficient(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    let (user_token, user_id) =
        create_admin_session_with_user(ctx, "audit-users-view-only@test.com", 1800).await;
    grant_single_permission(ctx, &user_id, "users", "view").await;

    let req = Request::builder()
        .method("GET")
        .uri("/api/audit?page=0&pageSize=20".to_string())
        .header(header::AUTHORIZATION, format!("Bearer {}", user_token))
        .body(Body::empty())
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();

    assert_eq!(
        resp.status(),
        StatusCode::FORBIDDEN,
        "User with only users.view should get 403 Forbidden for audit list"
    );
}

// US-AU-001, PRD §4.2 — a denied operation must leave a FAILED audit event:
// without it, repeated probing of the permission boundary is invisible to
// auditors (the 403 alone proves access control, not observability).

#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_permission_denial_writes_failed_audit_row(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    let (user_token, user_id) =
        create_admin_session_with_user(ctx, "denied-audit-row@test.com", 1800).await;
    grant_single_permission(ctx, &user_id, "users", "view").await;

    let req = Request::builder()
        .method("GET")
        .uri("/api/dashboard/stats".to_string())
        .header(header::AUTHORIZATION, format!("Bearer {}", user_token))
        .body(Body::empty())
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);

    let row: Option<(String, String, String)> = sqlx::query_as(
        "SELECT action, result, target_id FROM audit_events
         WHERE realm_id = $1 AND actor_id = $2 AND action = 'rbac.permission_denied'",
    )
    .bind(&ctx._realm_id)
    .bind(&user_id)
    .fetch_optional(&ctx._app_state.pool)
    .await
    .expect("Failed to query audit_events for permission_denied row");

    let (action, result, target_id) = row.expect(
        "a 403 denial MUST record a best-effort audit row (record_permission_denied_audit)",
    );
    assert_eq!(action, "rbac.permission_denied");
    assert_eq!(
        result, "failure",
        "a denied operation is a failed audit event"
    );
    assert_eq!(
        target_id, "dashboard.view",
        "the audit row must identify the denied permission"
    );
}
