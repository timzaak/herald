// realm.manage is the sole realm-CRUD permission in the admin realm; realm.view cannot create/update; legacy permissions (realm.admin, realm.admin:{id}, realm.create) absent from RBAC init (US-AR-001, US-AR-004, US-BP-001).
//   GET  /api/realms                       — requires realm.view (admin realm only)

use crate::tests::helpers::auth_helpers::{create_admin_session_with_user, grant_realm_admin_role};
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use herald_core::domain::authorization::permission_service::PermissionService;
use serde_json::json;
use test_context::test_context;
use tower::ServiceExt;

/// Grants exactly one permission via a dedicated role (pattern shared with dashboard_audit/api_keys_permission scenarios).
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

/// US-AR-001, US-AR-004
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_realm_manage_grants_create_in_admin_realm(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    let (user_token, user_id) =
        create_admin_session_with_user(ctx, "realm-manage-create@test.com", 1800).await;
    grant_single_permission(ctx, &user_id, "realm", "manage").await;

    let _ = ctx
        ._app_state
        .permission_checker
        .invalidate_realm_cache(&ctx._realm_id)
        .await;

    let test_realm_id = format!("test-manage-create-{}", ctx._realm_id);

    let req = Request::builder()
        .method("POST")
        .uri("/api/realms")
        .header(header::AUTHORIZATION, format!("Bearer {}", user_token))
        .header("content-type", "application/json")
        .body(Body::from(
            json!({
                "id": test_realm_id,
                "name": "Test Realm Manage Create",
                "adminUser": {
                    "email": format!("admin@{}", test_realm_id),
                    "password": "Password123!"
                }
            })
            .to_string(),
        ))
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();

    assert_eq!(
        resp.status(),
        StatusCode::CREATED,
        "User with realm.manage should be able to create realm"
    );
}

/// US-AR-004
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_realm_view_cannot_create(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    let (user_token, user_id) =
        create_admin_session_with_user(ctx, "realm-view-no-create@test.com", 1800).await;
    grant_single_permission(ctx, &user_id, "realm", "view").await;

    let _ = ctx
        ._app_state
        .permission_checker
        .invalidate_realm_cache(&ctx._realm_id)
        .await;

    let test_realm_id = format!("test-view-nocreate-{}", ctx._realm_id);

    let req = Request::builder()
        .method("POST")
        .uri("/api/realms")
        .header(header::AUTHORIZATION, format!("Bearer {}", user_token))
        .header("content-type", "application/json")
        .body(Body::from(
            json!({
                "id": test_realm_id,
                "name": "Test Realm View No Create",
                "adminUser": {
                    "email": format!("admin@{}", test_realm_id),
                    "password": "Password123!"
                }
            })
            .to_string(),
        ))
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();

    assert_eq!(
        resp.status(),
        StatusCode::FORBIDDEN,
        "User with only realm.view should get 403 Forbidden when creating realm"
    );
}

/// US-AR-001
/// realm.manage is create/delete only: cross-realm metadata editing is not allowed (each realm's admin edits their own realm with settings.manage).
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_realm_manage_cannot_update_other_realm(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    let (admin_token, admin_user_id) =
        create_admin_session_with_user(ctx, "realm-update-admin@test.com", 1800).await;
    grant_realm_admin_role(ctx, &admin_user_id).await;

    let target_realm_id = format!("target-realm-update-{}", ctx._realm_id);
    let create_req = Request::builder()
        .method("POST")
        .uri("/api/realms")
        .header(header::AUTHORIZATION, format!("Bearer {}", admin_token))
        .header("content-type", "application/json")
        .body(Body::from(
            json!({
                "id": target_realm_id,
                "name": "Target Realm For Update",
                "adminUser": {
                    "email": format!("admin@{}", target_realm_id),
                    "password": "Password123!"
                }
            })
            .to_string(),
        ))
        .unwrap();

    let resp = app.clone().oneshot(create_req).await.unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::CREATED,
        "Setup: target realm creation should succeed"
    );

    let (user_token, user_id) =
        create_admin_session_with_user(ctx, "realm-manage-update@test.com", 1800).await;
    grant_single_permission(ctx, &user_id, "realm", "manage").await;

    let _ = ctx
        ._app_state
        .permission_checker
        .invalidate_realm_cache(&ctx._realm_id)
        .await;

    let update_req = Request::builder()
        .method("PUT")
        .uri(format!("/api/realms/{}", target_realm_id))
        .header(header::AUTHORIZATION, format!("Bearer {}", user_token))
        .header("content-type", "application/json")
        .body(Body::from(
            json!({
                "name": "Should Not Update",
                "description": "Should fail with 403"
            })
            .to_string(),
        ))
        .unwrap();

    let resp = app.clone().oneshot(update_req).await.unwrap();

    assert_eq!(
        resp.status(),
        StatusCode::FORBIDDEN,
        "Cross-realm editing should be forbidden even with realm.manage — only self-realm editing with settings.manage is allowed"
    );
}

/// US-AR-001, US-AR-004
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_realm_view_cannot_update_other_realm(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    let (admin_token, admin_user_id) =
        create_admin_session_with_user(ctx, "realm-view-update-admin@test.com", 1800).await;
    grant_realm_admin_role(ctx, &admin_user_id).await;

    let target_realm_id = format!("target-realm-viewupd-{}", ctx._realm_id);
    let create_req = Request::builder()
        .method("POST")
        .uri("/api/realms")
        .header(header::AUTHORIZATION, format!("Bearer {}", admin_token))
        .header("content-type", "application/json")
        .body(Body::from(
            json!({
                "id": target_realm_id,
                "name": "Target Realm View Update",
                "adminUser": {
                    "email": format!("admin@{}", target_realm_id),
                    "password": "Password123!"
                }
            })
            .to_string(),
        ))
        .unwrap();

    let resp = app.clone().oneshot(create_req).await.unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::CREATED,
        "Setup: target realm creation should succeed"
    );

    let (user_token, user_id) =
        create_admin_session_with_user(ctx, "realm-view-no-update@test.com", 1800).await;
    grant_single_permission(ctx, &user_id, "realm", "view").await;

    let _ = ctx
        ._app_state
        .permission_checker
        .invalidate_realm_cache(&ctx._realm_id)
        .await;

    let update_req = Request::builder()
        .method("PUT")
        .uri(format!("/api/realms/{}", target_realm_id))
        .header(header::AUTHORIZATION, format!("Bearer {}", user_token))
        .header("content-type", "application/json")
        .body(Body::from(
            json!({
                "name": "Should Not Update",
                "description": "Should fail with 403"
            })
            .to_string(),
        ))
        .unwrap();

    let resp = app.clone().oneshot(update_req).await.unwrap();

    assert_eq!(
        resp.status(),
        StatusCode::FORBIDDEN,
        "User with only realm.view should get 403 Forbidden when updating another realm"
    );
}

/// US-BP-001
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_no_realm_admin_in_rbac_init(ctx: &mut TestContext) {
    let admin_action_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM role_policies WHERE realm_id = $1 AND resource = 'realm' AND action = 'admin'",
    )
    .bind(&ctx._realm_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .expect("Failed to query role_policies for admin action");

    assert_eq!(
        admin_action_count, 0,
        "No policy with action='admin' on resource='realm' should exist — legacy 'realm.admin' permission has been removed"
    );

    let realm_admin_wildcard_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM role_policies WHERE realm_id = $1 AND resource LIKE 'realm.admin%'",
    )
    .bind(&ctx._realm_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .expect("Failed to query role_policies for realm.admin wildcard");

    assert_eq!(
        realm_admin_wildcard_count, 0,
        "No policy with resource matching 'realm.admin:*' should exist — legacy pattern has been removed"
    );
}

/// US-AR-004
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_no_realm_create_in_rbac_init(ctx: &mut TestContext) {
    let create_action_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM role_policies WHERE realm_id = $1 AND resource = 'realm' AND action = 'create'",
    )
    .bind(&ctx._realm_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .expect("Failed to query role_policies for create action");

    assert_eq!(
        create_action_count, 0,
        "No policy with action='create' on resource='realm' should exist — legacy 'realm.create' permission has been replaced by 'realm.manage'"
    );

    if ctx._realm_id == "admin" {
        let manage_action_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM role_policies WHERE realm_id = $1 AND resource = 'realm' AND action = 'manage'",
        )
        .bind(&ctx._realm_id)
        .fetch_one(&ctx._app_state.pool)
        .await
        .expect("Failed to query role_policies for manage action");

        assert!(
            manage_action_count > 0,
            "Policy with action='manage' on resource='realm' MUST exist in admin realm — this is the new permission that replaces legacy realm.create"
        );
    }
}

/// Builtin user role must NOT receive points.view during RBAC init: it is an admin realm-wide read authority (cross-user wallets/transactions/stats/MCP admin tools); regular users read via /api/user/*.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_user_role_has_no_points_view_in_rbac_init(ctx: &mut TestContext) {
    let user_role_perm_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)
         FROM role_permissions rp
         JOIN roles r ON r.id = rp.role_id
         WHERE r.realm_id = $1 AND r.name = 'user' AND r.is_builtin = true",
    )
    .bind(&ctx._realm_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .expect("Failed to query user role permissions");

    assert_eq!(
        user_role_perm_count, 0,
        "Builtin `user` role must not have any default role_permissions (points.view is admin-only)"
    );

    let user_role_policy_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)
         FROM role_policies rp
         JOIN roles r ON r.id = rp.role_id
         WHERE r.realm_id = $1 AND r.name = 'user' AND r.is_builtin = true",
    )
    .bind(&ctx._realm_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .expect("Failed to query user role policies");

    assert_eq!(
        user_role_policy_count, 0,
        "Builtin `user` role must not have any default role_policies (points.view is admin-only)"
    );

    let admin_points_view_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)
         FROM role_policies rp
         JOIN roles r ON r.id = rp.role_id
         WHERE r.realm_id = $1
           AND r.name = 'realm-admin'
           AND r.is_builtin = true
           AND rp.resource = 'points'
           AND rp.action = 'view'",
    )
    .bind(&ctx._realm_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .expect("Failed to query realm-admin points.view policy");

    assert_eq!(
        admin_points_view_count, 1,
        "Builtin `realm-admin` role must still carry points.view"
    );
}
