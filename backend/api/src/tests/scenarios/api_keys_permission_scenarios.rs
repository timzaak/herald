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

async fn seed_api_key(ctx: &TestContext) -> String {
    let key_id = uuid::Uuid::now_v7().to_string();
    let fake_hash = format!("sha256:{}", uuid::Uuid::now_v7());

    sqlx::query(
        "INSERT INTO client_api_keys (id, name, api_key_hash, realm_id, enabled, created_at)
         VALUES ($1, $2, $3, $4, true, NOW())",
    )
    .bind(&key_id)
    .bind("seeded-test-key")
    .bind(&fake_hash)
    .bind(&ctx._realm_id)
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to seed API key");

    key_id
}

// US-RA-009

#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_api_keys_view_grants_list(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    let (user_token, user_id) =
        create_admin_session_with_user(ctx, "apikeys-view-list@test.com", 1800).await;
    grant_single_permission(ctx, &user_id, "api_keys", "view").await;

    let req = Request::builder()
        .method("GET")
        .uri("/api/api-keys".to_string())
        .header(header::AUTHORIZATION, format!("Bearer {}", user_token))
        .body(Body::empty())
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();

    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "User with api_keys.view should get 200 OK for list"
    );
}

// US-RA-009

#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_api_keys_view_grants_get_detail(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    let (_admin_token, admin_user_id) =
        create_admin_session_with_user(ctx, "apikeys-detail-admin@test.com", 1800).await;
    grant_realm_admin_role(ctx, &admin_user_id).await;
    let key_id = seed_api_key(ctx).await;

    let (user_token, user_id) =
        create_admin_session_with_user(ctx, "apikeys-view-detail@test.com", 1800).await;
    grant_single_permission(ctx, &user_id, "api_keys", "view").await;

    let req = Request::builder()
        .method("GET")
        .uri(format!("/api/api-keys/{}", key_id))
        .header(header::AUTHORIZATION, format!("Bearer {}", user_token))
        .body(Body::empty())
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();

    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "User with api_keys.view should get 200 OK for get detail"
    );
}

// US-RA-009

#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_api_keys_view_cannot_create(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    let (user_token, user_id) =
        create_admin_session_with_user(ctx, "apikeys-view-nocreate@test.com", 1800).await;
    grant_single_permission(ctx, &user_id, "api_keys", "view").await;

    // Body must be schema-valid so a 403 means permission denial, not validation.
    let body =
        r#"{"name": "should-not-succeed", "clientAppId": "00000000-0000-0000-0000-000000000000"}"#;
    let req = Request::builder()
        .method("POST")
        .uri("/api/api-keys".to_string())
        .header(header::AUTHORIZATION, format!("Bearer {}", user_token))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();

    assert_eq!(
        resp.status(),
        StatusCode::FORBIDDEN,
        "User with api_keys.view only should get 403 Forbidden for create"
    );
}

// US-RA-009

#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_api_keys_view_cannot_delete(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    let (_admin_token, admin_user_id) =
        create_admin_session_with_user(ctx, "apikeys-delseed-admin@test.com", 1800).await;
    grant_realm_admin_role(ctx, &admin_user_id).await;
    let key_id = seed_api_key(ctx).await;

    let (user_token, user_id) =
        create_admin_session_with_user(ctx, "apikeys-view-nodelete@test.com", 1800).await;
    grant_single_permission(ctx, &user_id, "api_keys", "view").await;

    let req = Request::builder()
        .method("DELETE")
        .uri(format!("/api/api-keys/{}", key_id))
        .header(header::AUTHORIZATION, format!("Bearer {}", user_token))
        .body(Body::empty())
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();

    assert_eq!(
        resp.status(),
        StatusCode::FORBIDDEN,
        "User with api_keys.view only should get 403 Forbidden for delete"
    );
}

// US-RA-009

#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_api_keys_manage_covers_view(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    let (user_token, user_id) =
        create_admin_session_with_user(ctx, "apikeys-manage-hierarchy@test.com", 1800).await;
    grant_single_permission(ctx, &user_id, "api_keys", "manage").await;

    let req = Request::builder()
        .method("GET")
        .uri("/api/api-keys".to_string())
        .header(header::AUTHORIZATION, format!("Bearer {}", user_token))
        .body(Body::empty())
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();

    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "User with api_keys.manage should get 200 OK for list (manage covers view)"
    );
}
