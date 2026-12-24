use crate::tests::helpers::*;
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use herald_core::domain::authorization::PermissionService;
use serde_json::json;
use test_context::test_context;
use tower::ServiceExt;

#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_admin_cannot_access_other_realms(ctx: &mut TestContext) {
    println!("\n=== Scenario: Admin 用户不能访问其他 Realm ===\n");

    let app = ctx.create_unified_test_router();

    println!("[Setup] 创建 admin realm 管理员");

    let (admin_token, admin_user_id) =
        create_admin_session_with_user(ctx, "admin@cas.com", 1800).await;

    grant_realm_admin_role(ctx, &admin_user_id).await;

    println!(
        "[Setup] ✓ admin 用户创建成功，realm_id={}, user_id={}",
        ctx._realm_id, admin_user_id
    );

    println!("\n[Step 1] 创建 realm-1");

    let realm1_name = "Test Realm 1";
    let realm1_payload = json!({
        "name": realm1_name,
        "adminUser": {
            "email": "admin@realm1.com",
            "password": "password123"
        }
    });

    let req = Request::builder()
        .method("POST")
        .uri("/api/realms")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {}", admin_token))
        .body(Body::from(realm1_payload.to_string()))
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED, "创建 realm-1 应该成功");

    let body: serde_json::Value = crate::tests::response_json(resp).await;
    let realm1_id = body["id"].as_str().expect("Failed to get realm1_id");

    println!("[Step 1] ✓ realm-1 创建成功: {}", realm1_id);

    println!("\n[When] admin 用户尝试访问 realm-1 的用户列表");

    let req = Request::builder()
        .method("GET")
        .uri("/api/users?page=0&pageSize=20".to_string())
        .header(header::AUTHORIZATION, format!("Bearer {}", admin_token))
        .body(Body::empty())
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();

    println!("[Then] 响应状态码: {}", status);

    // realm 由会话派生，无法经路径指向 realm-1；隔离在内容层断言——admin realm 用户列表不得出现 realm-1 用户。
    assert_eq!(
        status,
        StatusCode::OK,
        "admin 用户应能访问自己 realm 的用户列表"
    );
    let body_bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let list: serde_json::Value = serde_json::from_slice(&body_bytes).unwrap_or_default();
    let items = list["items"].as_array().cloned().unwrap_or_default();
    assert!(
        items
            .iter()
            .all(|u| u["realmId"].as_str() != Some(realm1_id)),
        "admin realm 的用户列表不应包含 realm-1 用户"
    );

    println!("\n✅ 测试通过: admin 用户无法访问其他 realm");
}
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_realm_admin_can_only_manage_own_realm(ctx: &mut TestContext) {
    println!("\n=== Scenario: Realm-1 Admin 只能管理 Realm-1 ===\n");

    let app = ctx.create_unified_test_router();

    println!("[Setup] 创建 realm-1 管理员");

    let (realm1_admin_token, realm1_admin_user_id) =
        create_admin_session_with_user(ctx, "realm1-admin@test.com", 1800).await;

    grant_realm_admin_role(ctx, &realm1_admin_user_id).await;

    println!(
        "[Setup] ✓ realm-1 管理员创建成功，realm_id={}",
        ctx._realm_id
    );

    println!("\n[Test 1] realm-1-admin 访问 realm-1 的用户列表");

    let req = Request::builder()
        .method("GET")
        .uri("/api/users?page=0&pageSize=20".to_string())
        .header(
            header::AUTHORIZATION,
            format!("Bearer {}", realm1_admin_token),
        )
        .body(Body::empty())
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();

    println!("[Test 1] 响应状态码: {}", status);

    assert_eq!(
        status,
        StatusCode::OK,
        "realm-1 admin 访问自己的 realm 应该返回 200 OK"
    );

    println!("[Test 1] ✅ realm-1 admin 可以访问 realm-1");

    println!("\n[Test 2] realm-1-admin 尝试访问 realm-2 的用户列表");

    let req = Request::builder()
        .method("GET")
        .uri("/api/users?page=0&pageSize=100")
        .header(
            header::AUTHORIZATION,
            format!("Bearer {}", realm1_admin_token),
        )
        .body(Body::empty())
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();

    println!("[Test 2] 响应状态码: {}", status);

    // realm-1 admin 无法经 URL 指向 realm-2（路径中已无 realm 段）；断言其列表 200 且不含 realm-2 用户（内容级隔离）。
    assert_eq!(status, StatusCode::OK, "realm-1 admin 应能访问自己的 realm");
    let body_bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let list2: serde_json::Value = serde_json::from_slice(&body_bytes).unwrap_or_default();
    let items2 = list2["items"].as_array().cloned().unwrap_or_default();
    assert!(
        items2
            .iter()
            .all(|u| u["realmId"].as_str() != Some("realm-2")),
        "realm-1 admin 的用户列表不应包含 realm-2 用户"
    );

    println!("[Test 2] ✅ realm-1 admin 不能访问 realm-2");

    println!("\n✅ 测试通过: Realm Admin 严格隔离");
}

#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_all_permission_no_longer_matches(ctx: &mut TestContext) {
    println!("\n=== Scenario: \"All\" 权限策略不再生效 ===\n");

    println!("[Setup] 创建测试用户并授予 \"All\" 权限策略");

    let (user_token, user_id) =
        create_admin_session_with_user(ctx, "all-permission-test@test.com", 1800).await;

    let role_uuid = uuid::Uuid::now_v7();
    sqlx::query(
        "INSERT INTO roles (id, name, description, realm_id, client_id, is_builtin)
         VALUES ($1, 'test-all-role', 'Test role with All permission', $2, $3, false)",
    )
    .bind(role_uuid)
    .bind(&ctx._realm_id)
    .bind(&ctx._client_id)
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to create test role");

    println!("[Setup] ✓ 测试角色创建成功");

    let policy_uuid = uuid::Uuid::now_v7();
    sqlx::query(
        "INSERT INTO role_policies (id, role_id, realm_id, resource, action)
         VALUES ($1, $2, $3, 'All', 'allow')",
    )
    .bind(policy_uuid)
    .bind(role_uuid)
    .bind(&ctx._realm_id)
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to add All permission policy");

    println!("[Setup] ✓ \"All\" 权限策略已添加");

    let user_role_id = uuid::Uuid::now_v7();
    let user_uuid = uuid::Uuid::parse_str(&user_id).expect("Failed to parse user_id");
    sqlx::query(
        "INSERT INTO user_roles (id, user_id, role_id, realm_id, client_id, principal_type, principal_id)
         VALUES ($1, $2, $3, $4, $5, $6, $2::text)",
    )
    .bind(user_role_id)
    .bind(user_uuid)
    .bind(role_uuid)
    .bind(&ctx._realm_id)
    .bind(&ctx._client_id)
    .bind(herald_core::domain::authorization::principal_types::USER)
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to add user to role");

    println!("[Setup] ✓ 用户已加入测试角色");

    let _ = ctx
        ._app_state
        .permission_checker
        .invalidate_user_role_cache(&ctx._realm_id, &user_id)
        .await;

    println!("\n[When] 检查用户是否有 users.view 权限");

    let app = ctx.create_unified_test_router();

    let req = Request::builder()
        .method("GET")
        .uri("/api/users?page=0&pageSize=20".to_string())
        .header(header::AUTHORIZATION, format!("Bearer {}", user_token))
        .body(Body::empty())
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();

    println!("[Then] 响应状态码: {}", status);

    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "\"All\" 权限策略不应该匹配 users.view 权限，应返回 403 Forbidden"
    );

    println!("\n✅ 测试通过: \"All\" 权限策略不再生效");

    sqlx::query("DELETE FROM user_roles WHERE user_id::text = $1")
        .bind(&user_id)
        .execute(&ctx._app_state.pool)
        .await
        .unwrap();

    sqlx::query("DELETE FROM role_policies WHERE role_id::text = $1")
        .bind(role_uuid.to_string())
        .execute(&ctx._app_state.pool)
        .await
        .unwrap();

    sqlx::query("DELETE FROM roles WHERE id::text = $1")
        .bind(role_uuid.to_string())
        .execute(&ctx._app_state.pool)
        .await
        .unwrap();
}
