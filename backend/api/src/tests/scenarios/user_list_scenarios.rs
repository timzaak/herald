use crate::tests::helpers::*;
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use test_context::test_context;
use tower::ServiceExt;

#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_admin_list_users_success(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    println!("[Setup] 创建管理员会话");

    let (admin_token, admin_user_id) =
        create_admin_session_with_user(ctx, "admin-list-users@test.com", 1800).await;

    grant_realm_admin_role(ctx, &admin_user_id).await;

    println!("[Setup] ✓ 管理员会话创建成功，user_id={}", admin_user_id);

    println!("[Step 1] 调用 GET /api/users?page=0&pageSize=20");

    let req = Request::builder()
        .method("GET")
        .uri("/api/users?page=0&pageSize=20".to_string())
        .header(header::AUTHORIZATION, format!("Bearer {}", admin_token))
        .body(Body::empty())
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();

    println!("[Step 1] 响应状态码: {}", status);

    println!("[Step 2] 验证响应状态码");

    if status == StatusCode::INTERNAL_SERVER_ERROR {
        let body_bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let body_str =
            String::from_utf8(body_bytes.to_vec()).unwrap_or_else(|_| "<invalid utf8>".to_string());

        println!("\n❌ 测试失败：API 返回 500 Internal Server Error");
        println!("\n错误响应内容:");
        println!("{}", body_str);

        println!("\n=== 数据库调试信息 ===");

        let realm_check: Option<(String, String)> =
            sqlx::query_as("SELECT id, name FROM realm WHERE id::text = $1")
                .bind(&ctx._realm_id)
                .fetch_optional(&ctx._app_state.pool)
                .await
                .unwrap_or_else(|e| {
                    println!("数据库查询失败: {}", e);
                    None
                });

        if let Some((id, name)) = realm_check {
            println!("Realm 存在: {} ({})", name, id);
        } else {
            println!("⚠️  Realm 不存在或查询失败: {}", ctx._realm_id);
        }

        let user_count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM account WHERE realm_id::text = $1")
                .bind(&ctx._realm_id)
                .fetch_one(&ctx._app_state.pool)
                .await
                .unwrap_or_else(|e| {
                    println!("查询用户数量失败: {}", e);
                    -1
                });

        println!("用户表记录数: {}", user_count);

        println!("\n=== 权限配置检查 ===");

        let user_roles: Vec<(String, String)> = sqlx::query_as(
            "SELECT r.name, r.id::text
             FROM user_roles ur
             JOIN roles r ON ur.role_id = r.id
             WHERE ur.user_id::text = $1 AND ur.realm_id::text = $2",
        )
        .bind(&admin_user_id)
        .bind(&ctx._realm_id)
        .fetch_all(&ctx._app_state.pool)
        .await
        .unwrap_or_else(|e| {
            println!("查询用户角色失败: {}", e);
            vec![]
        });

        println!("管理员的角色:");
        for (role_name, role_id) in &user_roles {
            println!("  - {} (ID: {})", role_name, role_id);
        }

        if !user_roles.is_empty() {
            let role_policies: Vec<(String, String)> = sqlx::query_as(
                "SELECT resource, action
                 FROM role_policies
                 WHERE role_id::text = $1 AND realm_id::text = $2",
            )
            .bind(&user_roles[0].1) // 使用第一个角色的 ID
            .bind(&ctx._realm_id)
            .fetch_all(&ctx._app_state.pool)
            .await
            .unwrap_or_else(|e| {
                println!("查询角色权限失败: {}", e);
                vec![]
            });

            println!("角色权限:");
            for (resource, action) in &role_policies {
                println!("  - {} : {}", resource, action);
            }

            let has_users_view = role_policies
                .iter()
                .any(|(r, a)| r == "users" && a == "view");

            if has_users_view {
                println!("✓ 找到 users.view 权限");
            } else {
                println!("⚠️  缺少 users.view 权限");
            }
        }

        panic!(
            "用户列表 API 应该返回 200 OK，但返回了 500 Internal Server Error\n\n\
             请查看上述调试信息来定位问题根源。"
        );
    } else if status == StatusCode::FORBIDDEN {
        let body_bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let _body_str =
            String::from_utf8(body_bytes.to_vec()).unwrap_or_else(|_| "<invalid utf8>".to_string());

        println!("\n❌ 测试失败：API 返回 403 Forbidden");
        println!("原因：管理员缺少 users.view 权限");

        let user_roles: Vec<(String, String)> = sqlx::query_as(
            "SELECT r.name, r.id::text
             FROM user_roles ur
             JOIN roles r ON ur.role_id = r.id
             WHERE ur.user_id::text = $1 AND ur.realm_id::text = $2",
        )
        .bind(&admin_user_id)
        .bind(&ctx._realm_id)
        .fetch_all(&ctx._app_state.pool)
        .await
        .unwrap_or_default();

        println!("管理员的角色:");
        for (role_name, role_id) in &user_roles {
            println!("  - {} (ID: {})", role_name, role_id);

            let role_policies: Vec<(String, String)> = sqlx::query_as(
                "SELECT resource, action
                 FROM role_policies
                 WHERE role_id::text = $1 AND realm_id::text = $2",
            )
            .bind(role_id)
            .bind(&ctx._realm_id)
            .fetch_all(&ctx._app_state.pool)
            .await
            .unwrap_or_default();

            println!("  权限:");
            for (resource, action) in &role_policies {
                println!("    - {} : {}", resource, action);
            }
        }

        panic!(
            "用户列表 API 应该返回 200 OK，但返回了 403 Forbidden\n\n\
             请确保管理员拥有 users.view 权限。"
        );
    } else if status != StatusCode::OK {
        let body_bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let body_str =
            String::from_utf8(body_bytes.to_vec()).unwrap_or_else(|_| "<invalid utf8>".to_string());

        println!("\n❌ 测试失败：API 返回意外的状态码");
        println!("状态码: {}", status);
        println!("响应内容: {}", body_str);

        panic!(
            "用户列表 API 返回了意外的状态码: {} (期望 200 OK)\n响应: {}",
            status, body_str
        );
    }

    println!("[Step 2] ✅ 状态码验证通过: 200 OK");

    println!("[Step 3] 验证响应内容");

    let body: serde_json::Value = crate::tests::response_json(resp).await;

    assert!(body["items"].is_array(), "响应应包含 items 数组");
    let users = body["items"].as_array().unwrap();
    println!("[Step 3] ✅ items 数组存在，共 {} 个用户", users.len());

    assert_eq!(body["page"], 0, "page 应该是 0 (从请求参数 page=0)");
    assert_eq!(
        body["pageSize"], 20,
        "pageSize 应该是 20 (从请求参数 pageSize=20)"
    );

    let total_count = body["total"].as_i64().unwrap_or(0);

    println!(
        "[Step 3] ✅ page 信息正确: page={}, pageSize={}, total_count={}",
        body["page"], body["pageSize"], total_count
    );

    println!("\n✅ 用户列表 API 测试通过！");
    println!("   - 状态码: 200 OK");
    println!("   - 用户数量: {}", users.len());
    println!("   - 总记录数: {}", total_count);
}
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_user_list_includes_nicknames(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    let (admin_token, admin_user_id) =
        create_admin_session_with_user(ctx, "admin-nick@test.com", 1800).await;
    grant_realm_admin_role(ctx, &admin_user_id).await;

    let user1_id = create_simple_test_user(ctx, "user1@test.com")
        .await
        .to_string();
    let user2_id = create_simple_test_user(ctx, "user2@test.com")
        .await
        .to_string();

    let update_payload = serde_json::json!({
        "nickname": "Alice"
    });

    let req = Request::builder()
        .method("PUT")
        .uri(format!("/api/users/{}", user1_id))
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {}", admin_token))
        .body(Body::from(serde_json::to_string(&update_payload).unwrap()))
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let req = Request::builder()
        .method("GET")
        .uri("/api/users?page=0&pageSize=20".to_string())
        .header(header::AUTHORIZATION, format!("Bearer {}", admin_token))
        .body(Body::empty())
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let body: serde_json::Value = crate::tests::response_json(resp).await;
    let users = body["items"].as_array().unwrap();

    let user1 = users
        .iter()
        .find(|u| u["id"].as_str() == Some(user1_id.as_str()))
        .unwrap();
    let user2 = users
        .iter()
        .find(|u| u["id"].as_str() == Some(user2_id.as_str()))
        .unwrap();

    assert_eq!(
        user1["nickname"], "Alice",
        "User1 should have nickname 'Alice'"
    );
    assert!(
        user2["nickname"].is_null(),
        "User2 should have null nickname"
    );

    println!("\n✅ 用户列表 nickname 字段测试通过！");
    println!(
        "   - User1 ({}): nickname = {}",
        user1_id, user1["nickname"]
    );
    println!("   - User2 ({}): nickname = null", user2_id);
}

/// User list carries bound roles (roles field): 列表页与"角色管理"弹窗读同一批 user_roles 行——漏绑会造成两处不一致的角色视图。
/// 有角色用户返回全部角色名；无角色用户返回空数组（非 null，前端据此显示"无角色"）。
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_user_list_includes_roles(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    let (admin_token, admin_user_id) =
        create_admin_session_with_user(ctx, "admin-list-roles@test.com", 1800).await;
    grant_realm_admin_role(ctx, &admin_user_id).await;

    let role_a = create_role(ctx, &ctx._realm_id, &admin_token, "list-role-a", "Role A").await;
    let role_b = create_role(ctx, &ctx._realm_id, &admin_token, "list-role-b", "Role B").await;

    let user1_id = create_simple_test_user(ctx, "user-list-roles-1@test.com")
        .await
        .to_string();
    let user2_id = create_simple_test_user(ctx, "user-list-roles-2@test.com")
        .await
        .to_string();

    let req = Request::builder()
        .method("PUT")
        .uri(format!("/api/users/{}/roles", user1_id))
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {}", admin_token))
        .body(Body::from(
            serde_json::json!({ "roleIds": [role_a, role_b] }).to_string(),
        ))
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let req = Request::builder()
        .method("GET")
        .uri("/api/users?page=0&pageSize=20".to_string())
        .header(header::AUTHORIZATION, format!("Bearer {}", admin_token))
        .body(Body::empty())
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let body: serde_json::Value = crate::tests::response_json(resp).await;
    let users = body["items"].as_array().unwrap();

    let user1 = users
        .iter()
        .find(|u| u["id"].as_str() == Some(user1_id.as_str()))
        .unwrap();
    let user2 = users
        .iter()
        .find(|u| u["id"].as_str() == Some(user2_id.as_str()))
        .unwrap();

    let role_names: Vec<&str> = user1["roles"]
        .as_array()
        .expect("roles must serialize as an array, never be omitted")
        .iter()
        .filter_map(|r| r["name"].as_str())
        .collect();
    assert!(
        role_names.contains(&"list-role-a"),
        "user1 roles missing list-role-a, got {role_names:?}"
    );
    assert!(
        role_names.contains(&"list-role-b"),
        "user1 roles missing list-role-b, got {role_names:?}"
    );

    assert!(
        user2["roles"].as_array().is_some_and(|r| r.is_empty()),
        "unbound user must serialize roles as [], got {}",
        user2["roles"]
    );

    println!("\n✅ 用户列表 roles 字段测试通过！");
    println!("   - User1 ({}): roles = {:?}", user1_id, role_names);
    println!("   - User2 ({}): roles = []", user2_id);
}
