// Tests for user role management API

use crate::tests::helpers::*;
use crate::tests::response_json;
use crate::tests::schema_test_context::SchemaTestContext;
use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use serde_json::json;
use test_context::test_context;
use tower::ServiceExt;

/// **Given**: 用户 user-1 没有任何角色
/// **When**: POST /api/admin/users/user-1/roles, body: { role_ids: ["role-a"] }
/// **Then**: HTTP 200 OK
/// **And**: GET /api/admin/users/user-1/roles 返回包含 role-a
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_assign_role_to_user(ctx: &mut SchemaTestContext) {
    let (token, user_id_str) = create_admin_session_with_user(ctx, "test-admin", 1800).await;
    grant_realm_admin_role(ctx, &user_id_str).await;

    // Given: Create user without roles
    let user_id = create_simple_test_user(ctx, "user-1@example.com")
        .await
        .to_string();

    // Given: Create role
    let role_id = create_role(ctx, &ctx._realm_id, &token, "role-a", "Role A").await;

    // When: Assign role to user
    let app = ctx.create_unified_test_router();
    let req_body = json!({
        "roleIds": [role_id]
    })
    .to_string();

    let req = Request::builder()
        .method("POST")
        .uri(format!("/api/permission/users/{}/roles", user_id))
        .header("content-type", "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {}", token))
        .body(Body::from(req_body))
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();

    // Then: HTTP 201 CREATED
    let status = resp.status();
    if status != StatusCode::CREATED {
        eprintln!("Error response status: {}", status);
        let error_json: serde_json::Value = response_json(resp).await;
        eprintln!("Error response body: {}", error_json);
    }
    assert_eq!(status, StatusCode::CREATED);

    // And: Verify role is assigned
    let req = Request::builder()
        .method("GET")
        .uri(format!("/api/permission/users/{}/roles", user_id))
        .header(header::AUTHORIZATION, format!("Bearer {}", token))
        .body(Body::empty())
        .unwrap();

    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let resp_json: serde_json::Value = response_json(resp).await;
    assert_eq!(resp_json["roles"].as_array().unwrap().len(), 1);
    assert_eq!(resp_json["roles"][0]["id"], serde_json::json!(role_id));
}

/// **Given**: 用户 user-1 有 role-a 角色
/// **When**: DELETE /api/admin/users/user-1/roles/role-a
/// **Then**: HTTP 204 No Content
/// **And**: GET /api/admin/users/user-1/roles 不包含 role-a
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_remove_role_from_user(ctx: &mut SchemaTestContext) {
    let (token, user_id_str) = create_admin_session_with_user(ctx, "test-admin", 1800).await;
    grant_realm_admin_role(ctx, &user_id_str).await;

    // Given: Create user with role
    let user_id = create_simple_test_user(ctx, "user-2@example.com").await;
    let role_id = create_role(ctx, &ctx._realm_id, &token, "role-a", "Role A").await;
    assign_role_to_user(ctx, &ctx._realm_id, &token, user_id, role_id).await;

    // When: Remove role from user
    let app = ctx.create_unified_test_router();
    let req = Request::builder()
        .method("DELETE")
        .uri(format!(
            "/api/permission/users/{}/roles/{}",
            user_id, role_id
        ))
        .header(header::AUTHORIZATION, format!("Bearer {}", token))
        .body(Body::empty())
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();

    // Then: HTTP 204 No Content
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);

    // And: Verify role is removed
    let req = Request::builder()
        .method("GET")
        .uri(format!("/api/permission/users/{}/roles", user_id))
        .header(header::AUTHORIZATION, format!("Bearer {}", token))
        .body(Body::empty())
        .unwrap();

    let resp = app.oneshot(req).await.unwrap();
    let resp_json: serde_json::Value = response_json(resp).await;

    assert_eq!(resp_json["roles"].as_array().unwrap().len(), 0);
}
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_assign_duplicate_role_ids_in_single_request(ctx: &mut SchemaTestContext) {
    let (token, user_id_str) = create_admin_session_with_user(ctx, "test-admin", 1800).await;
    grant_realm_admin_role(ctx, &user_id_str).await;

    let user_id = create_simple_test_user(ctx, "user-duplicate-role-request@example.com").await;
    let role_id = create_role(ctx, &ctx._realm_id, &token, "role-dup", "Role Dup").await;

    let app = ctx.create_unified_test_router();
    let req_body = json!({
        "roleIds": [role_id, role_id]
    })
    .to_string();

    let req = Request::builder()
        .method("POST")
        .uri(format!("/api/permission/users/{}/roles", user_id))
        .header("content-type", "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {}", token))
        .body(Body::from(req_body))
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);

    let req = Request::builder()
        .method("GET")
        .uri(format!("/api/permission/users/{}/roles", user_id))
        .header(header::AUTHORIZATION, format!("Bearer {}", token))
        .body(Body::empty())
        .unwrap();

    let resp = app.oneshot(req).await.unwrap();
    let resp_json: serde_json::Value = response_json(resp).await;

    let roles = resp_json["roles"].as_array().unwrap();
    assert!(roles.len() == 1, "Expected 1 role, got {}", roles.len());
    assert_eq!(resp_json["roles"][0]["id"], serde_json::json!(role_id));
}

/// **Given**: 用户 user-1 没有任何角色
/// **When**: POST /api/admin/users/user-1/roles, body: { role_ids: ["role-a", "role-b", "role-c"] }
/// **Then**: HTTP 200 OK
/// **And**: 用户拥有所有三个角色
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_assign_multiple_roles(ctx: &mut SchemaTestContext) {
    let (token, user_id_str) = create_admin_session_with_user(ctx, "test-admin", 1800).await;
    grant_realm_admin_role(ctx, &user_id_str).await;

    // Given: User without roles
    let user_id = create_simple_test_user(ctx, "multi-roles-user@example.com").await;

    // Given: Create three roles
    let role_a = create_role(ctx, &ctx._realm_id, &token, "role-a", "Role A").await;
    let role_b = create_role(ctx, &ctx._realm_id, &token, "role-b", "Role B").await;
    let role_c = create_role(ctx, &ctx._realm_id, &token, "role-c", "Role C").await;

    // When: Assign all three roles
    let app = ctx.create_unified_test_router();
    let req_body = json!({
        "roleIds": [role_a.clone(), role_b.clone(), role_c.clone()]
    })
    .to_string();

    let req = Request::builder()
        .method("POST")
        .uri(format!("/api/permission/users/{}/roles", user_id))
        .header("content-type", "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {}", token))
        .body(Body::from(req_body))
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);

    // Then: Verify user has all three roles
    let req = Request::builder()
        .method("GET")
        .uri(format!("/api/permission/users/{}/roles", user_id))
        .header(header::AUTHORIZATION, format!("Bearer {}", token))
        .body(Body::empty())
        .unwrap();

    let resp = app.oneshot(req).await.unwrap();
    let resp_json: serde_json::Value = response_json(resp).await;

    let roles = resp_json["roles"].as_array().unwrap();
    assert_eq!(roles.len(), 3);

    let role_ids: Vec<uuid::Uuid> = roles
        .iter()
        .filter_map(|r| r["id"].as_str().and_then(|s| uuid::Uuid::parse_str(s).ok()))
        .collect();

    assert!(role_ids.contains(&role_a));
    assert!(role_ids.contains(&role_b));
    assert!(role_ids.contains(&role_c));
}

/// **Given**: 普通用户没有 `roles.manage` 权限
/// **When**: POST /api/permission/users/{userId}/roles
/// **Then**: HTTP 403 Forbidden
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_assign_role_requires_roles_manage(ctx: &mut SchemaTestContext) {
    let (admin_token, admin_user_id) =
        create_admin_session_with_user(ctx, "setup-admin@example.com", 1800).await;
    grant_realm_admin_role(ctx, &admin_user_id).await;

    let (user_token, _user_id) =
        create_admin_session_with_user(ctx, "plain-user@example.com", 1800).await;

    let target_user_id = create_simple_test_user(ctx, "assign-target@example.com").await;
    let role_id = create_role(ctx, &ctx._realm_id, &admin_token, "limited-role", "Limited").await;

    let app = ctx.create_unified_test_router();
    let req = Request::builder()
        .method("POST")
        .uri(format!("/api/permission/users/{}/roles", target_user_id))
        .header("content-type", "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {}", user_token))
        .body(Body::from(
            json!({
                "roleIds": [role_id]
            })
            .to_string(),
        ))
        .unwrap();

    let resp = app.oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

/// **WHY**: `RoleRepository::find_by_ids` 曾按 ID 全表取角色（无 realm 谓词），
/// 自助角色列表 `/api/user/roles` 的租户隔离完全依赖"user_roles 不会出现跨
/// realm 引用"这一上游数据完整性假设。一旦任一写入路径出现缺陷（或数据被
/// 直接污染），A realm 用户就能看到 B realm 的角色名。修复后仓储层强制
/// realm 过滤：即使关联表存在脏数据，外域角色也不会出现在返回中——租户
/// 边界由读取路径自身保证，而非依赖上游无缺陷。
///
/// **Given**: 用户在本 realm 拥有一个正常角色
/// **And**: user_roles 中存在一条指向外 realm 角色的脏引用
/// **When**: 用户 GET /api/user/roles
/// **Then**: 本 realm 角色正常返回，外 realm 角色名不出现
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_user_roles_hides_cross_realm_role_references(ctx: &mut SchemaTestContext) {
    // Given: 创建并登录普通用户
    let (user_uuid, token) = crate::tests::helpers::test_setup_helpers::create_user_and_login(
        ctx,
        "roles-leak-canary@example.com",
        "SecurePassword123!",
    )
    .await;

    // 本 realm 的正常角色（保证返回列表非空，避免测试假阳性）
    let local_role_id = uuid::Uuid::now_v7();
    sqlx::query(
        "INSERT INTO roles (id, name, description, realm_id, client_id, is_builtin)
         VALUES ($1, 'legit-local-role', NULL, $2, $3, false)",
    )
    .bind(local_role_id)
    .bind(&ctx._realm_id)
    .bind(&ctx._client_id)
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to create local role");

    // And: 外 realm 的金丝雀角色 + 一条脏的 user_roles 引用（模拟上游写入
    // 缺陷或数据污染：本 realm 的 user_roles 行指向外 realm 角色）
    let foreign_realm = format!("{}-foreign", ctx._realm_id);
    let foreign_role_id = uuid::Uuid::now_v7();
    let foreign_role_name = format!("foreign-canary-{}", foreign_role_id.simple());
    sqlx::query(
        "INSERT INTO roles (id, name, description, realm_id, client_id, is_builtin)
         VALUES ($1, $2, NULL, $3, $4, false)",
    )
    .bind(foreign_role_id)
    .bind(&foreign_role_name)
    .bind(&foreign_realm)
    .bind(&ctx._client_id)
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to create foreign realm role");

    for role_id in [local_role_id, foreign_role_id] {
        sqlx::query(
            "INSERT INTO user_roles (id, user_id, role_id, realm_id, client_id, principal_type, principal_id)
             VALUES ($1, $2, $3, $4, $5, 'user', $2::text)",
        )
        .bind(uuid::Uuid::now_v7())
        .bind(user_uuid)
        .bind(role_id)
        .bind(&ctx._realm_id)
        .bind(&ctx._client_id)
        .execute(&ctx._app_state.pool)
        .await
        .expect("Failed to create user role binding");
    }

    // 直插 SQL 绕过了缓存失效路径，主动失效以保证读取走 DB
    use herald_core::domain::authorization::permission_service::PermissionService;
    ctx._app_state
        .permission_checker
        .invalidate_user_role_cache(&ctx._realm_id, &user_uuid.to_string())
        .await
        .expect("Failed to invalidate user role cache");

    // When: 获取自助角色列表
    let app = ctx.create_unified_test_router();
    let req = Request::builder()
        .method("GET")
        .uri("/api/user/roles")
        .header(header::AUTHORIZATION, format!("Bearer {}", token))
        .body(Body::empty())
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();

    // Then: 本 realm 角色返回，外 realm 角色名被过滤
    assert_eq!(resp.status(), StatusCode::OK, "获取自助角色应返回 200");
    let result: serde_json::Value = response_json(resp).await;

    let roles: Vec<String> = result["roles"]
        .as_array()
        .expect("roles should be an array")
        .iter()
        .filter_map(|v| v.as_str().map(String::from))
        .collect();

    assert!(
        roles.contains(&"legit-local-role".to_string()),
        "same-realm role must be returned, got: {roles:?}"
    );
    assert!(
        !roles.contains(&foreign_role_name),
        "cross-realm role name must not leak into the self-service role list, got: {roles:?}"
    );
}

/// POST /api/permission/users/{id}/roles 与 PUT /api/users/{userId}/roles
/// 是同一逻辑"手工授予"的两个授权写入面。manual 行的唯一键不含 client_id
/// （0001_core.sql idx_user_roles_principal_role_manual），PUT replace 的文档
/// 契约是"替换全部角色"——所以 POST 写入的授予必须能被 PUT 替换撤销，且重授
/// 同一角色不能撞唯一键 500。旧代码：POST 写 client_id=''（Identity::client_id()
/// 对 User 恒为空串），PUT 的 DELETE 只删 client_id='admin-web-console' 的 manual
/// 行 → 显式降权后角色仍然生效（运行时权限检查器不按 client_id 过滤），重授
/// 同角色 500。
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_permission_post_grant_is_revocable_by_put_replace(
    ctx: &mut SchemaTestContext,
) {
    let (token, admin_user_id) = create_admin_session_with_user(ctx, "prov-admin", 1800).await;
    grant_realm_admin_role(ctx, &admin_user_id).await;

    let user_id = create_simple_test_user(ctx, "provenance-user@example.com").await;
    let app = ctx.create_unified_test_router();

    let role_r = create_role(ctx, &ctx._realm_id, &token, "prov-role-r", "Role R").await;
    let role_b = create_role(ctx, &ctx._realm_id, &token, "prov-role-b", "Role B").await;

    // 权限模块 POST 面授予 R —— 必须记录与其他管理面一致的 admin-console 溯源
    let req = Request::builder()
        .method("POST")
        .uri(format!("/api/permission/users/{}/roles", user_id))
        .header("content-type", "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {}", token))
        .body(Body::from(json!({ "roleIds": [role_r] }).to_string()))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);

    let stored_client_id: Option<String> = sqlx::query_scalar(
        "SELECT client_id FROM user_roles \
         WHERE user_id = $1 AND role_id = $2 AND source = 'manual'",
    )
    .bind(user_id)
    .bind(role_r)
    .fetch_one(&ctx._app_state.pool)
    .await
    .unwrap();
    assert_eq!(
        stored_client_id.as_deref(),
        Some("admin-web-console"),
        "permission-module POST must write the same manual-grant provenance as every other admin surface"
    );

    // 用户模块 PUT 面替换角色集：R → B
    let req = Request::builder()
        .method("PUT")
        .uri(format!("/api/users/{}/roles", user_id))
        .header("content-type", "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {}", token))
        .body(Body::from(json!({ "roleIds": [role_b] }).to_string()))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK, "PUT replace must succeed");

    // 替换后角色列表不得再含 R（运行时权限检查器读的是同一批行）
    let req = Request::builder()
        .method("GET")
        .uri(format!("/api/permission/users/{}/roles", user_id))
        .header(header::AUTHORIZATION, format!("Bearer {}", token))
        .body(Body::empty())
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let resp_json: serde_json::Value = response_json(resp).await;
    let ids: Vec<serde_json::Value> = resp_json["roles"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].clone())
        .collect();
    assert!(
        !ids.contains(&serde_json::json!(role_r)),
        "PUT replace must revoke the POST-granted role, got {ids:?}"
    );
    assert!(ids.contains(&serde_json::json!(role_b)));

    // 重授 R 必须干净地 201，而不是撞 manual 唯一键 500
    let req = Request::builder()
        .method("POST")
        .uri(format!("/api/permission/users/{}/roles", user_id))
        .header("content-type", "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {}", token))
        .body(Body::from(json!({ "roleIds": [role_r] }).to_string()))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::CREATED,
        "re-granting the replaced role must not collide with a surviving row"
    );
}

/// PRD permissions.md §4.2：管理端点路径不含 {realmId} 段，realm 由 admin
/// 会话 token 钉定，跨 realm 资源返回 404。旧实现先全局查用户再
/// require_in_realm 校验归属：跨 realm 用户 403、未知用户 404——403/404 的
/// 区分向本 realm 管理员泄露其他 realm 的用户存在性。修复后首查按 admin
/// 会话 realm 域内过滤，跨 realm 与未知 id 得到等价的 404；域内行为不变
/// （同 realm 分配/查询由上方场景覆盖）。
///
/// **Given**: realm-b 存在用户 user-b 与角色 role-b，且 user-b 已持有 role-b
/// **When**: admin realm 管理员 GET/POST/DELETE /api/permission/users/{user-b}/roles
/// **Then**: 一律 404；user-b 的既有角色分配保持原样
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_cross_realm_user_role_endpoints_return_404(ctx: &mut SchemaTestContext) {
    let (token, admin_user_id) = create_admin_session_with_user(ctx, "test-admin", 1800).await;
    grant_realm_admin_role(ctx, &admin_user_id).await;

    // Given: a user + role (already assigned) in another realm
    let realm_b = format!("realm-x-{}", uuid::Uuid::now_v7().simple());
    sqlx::query("INSERT INTO realm (id, name) VALUES ($1, 'Cross Realm')")
        .bind(&realm_b)
        .execute(&ctx._app_state.pool)
        .await
        .expect("Failed to insert realm-b");

    let user_b = uuid::Uuid::now_v7();
    sqlx::query(
        "INSERT INTO account (id, realm_id, email, password, status)
         VALUES ($1, $2, 'cross-realm-user@example.com', '$2a$12$dummy_password_hash', 1)",
    )
    .bind(user_b)
    .bind(&realm_b)
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to insert user-b");

    let role_b = uuid::Uuid::now_v7();
    sqlx::query(
        "INSERT INTO roles (id, name, description, realm_id, client_id, is_builtin)
         VALUES ($1, 'role-b', 'Foreign role', $2, $3, false)",
    )
    .bind(role_b)
    .bind(&realm_b)
    .bind(&ctx._client_id)
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to insert role-b");

    sqlx::query(
        "INSERT INTO user_roles (id, user_id, role_id, realm_id, client_id, principal_type, principal_id)
         VALUES ($1, $2, $3, $4, $5, 'user', $2::text)",
    )
    .bind(uuid::Uuid::now_v7())
    .bind(user_b)
    .bind(role_b)
    .bind(&realm_b)
    .bind(&ctx._client_id)
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to assign role-b to user-b");

    let app = ctx.create_unified_test_router();

    // When/Then: GET cross-realm user's roles -> 404
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!("/api/permission/users/{}/roles", user_b))
                .header(header::AUTHORIZATION, format!("Bearer {}", token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::NOT_FOUND,
        "cross-realm user must be a uniform 404, not a 403 realm tell"
    );

    // When/Then: POST assign a role to the cross-realm user -> 404
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/permission/users/{}/roles", user_b))
                .header("content-type", "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {}", token))
                .body(Body::from(json!({ "roleIds": [role_b] }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);

    // When/Then: DELETE the cross-realm assignment -> 404, assignment survives
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri(format!("/api/permission/users/{}/roles/{}", user_b, role_b))
                .header(header::AUTHORIZATION, format!("Bearer {}", token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);

    let surviving: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM user_roles WHERE user_id = $1 AND role_id = $2")
            .bind(user_b)
            .bind(role_b)
            .fetch_one(&ctx._app_state.pool)
            .await
            .expect("Failed to query user-b roles");
    assert_eq!(
        surviving, 1,
        "cross-realm assignment must survive untouched"
    );

    // And: an unknown user id is indistinguishable from a cross-realm one
    let resp = app
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!(
                    "/api/permission/users/{}/roles",
                    uuid::Uuid::now_v7()
                ))
                .header(header::AUTHORIZATION, format!("Bearer {}", token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

/// **Given**: 用户同时拥有两个角色（role-alpha、role-beta）和一条直接权限，且两个角色与直接权限
///            都授予了 `reports.view`，`role-beta` 额外授予了 `reports.export`，`permissions` 表
///            包含这两条权限的 description。
/// **When**: 仅持有 `users.view`（无 `roles.view`）的管理员调用 GET /api/users/{userId}/effective-permissions
/// **Then**: HTTP 200 OK，返回去重后的有效权限，携带 description 与完整的 sources（角色列表 + direct）。
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_get_effective_permissions_aggregates_sources_and_descriptions(
    ctx: &mut SchemaTestContext,
) {
    let (admin_token, admin_user_id) =
        create_admin_session_with_user(ctx, "test-admin", 1800).await;
    grant_realm_admin_role(ctx, &admin_user_id).await;

    let realm_id = ctx._realm_id.clone();
    let target_user_id = create_simple_test_user(ctx, "effective-perm-target@example.com").await;

    // Seed two custom roles in the realm
    let role_alpha_id = create_role(ctx, &realm_id, &admin_token, "role-alpha", "Alpha role").await;
    let role_beta_id = create_role(ctx, &realm_id, &admin_token, "role-beta", "Beta role").await;

    // Seed permission definitions with descriptions
    sqlx::query(
        "INSERT INTO permissions (id, name, resource, action, description, realm_id, is_builtin)
         VALUES ($1, 'reports.view', 'reports', 'view', 'View analytics reports', $3, false),
                ($2, 'reports.export', 'reports', 'export', 'Export analytics reports', $3, false)",
    )
    .bind(uuid::Uuid::now_v7())
    .bind(uuid::Uuid::now_v7())
    .bind(&realm_id)
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to insert permission definitions");

    // Seed role_policies for both roles and a direct user policy
    sqlx::query(
        "INSERT INTO role_policies (id, role_id, realm_id, resource, action)
         VALUES ($1, $4, $7, 'reports', 'view'),
                ($2, $5, $7, 'reports', 'view'),
                ($3, $5, $7, 'reports', 'export'),
                ($6, $8, $7, 'reports', 'view')",
    )
    .bind(uuid::Uuid::now_v7())
    .bind(uuid::Uuid::now_v7())
    .bind(uuid::Uuid::now_v7())
    .bind(role_alpha_id)
    .bind(role_beta_id)
    .bind(uuid::Uuid::now_v7())
    .bind(&realm_id)
    .bind(target_user_id)
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to insert role_policies");

    // Assign both roles to the target user
    sqlx::query(
        "INSERT INTO user_roles (id, user_id, principal_id, role_id, realm_id)
         VALUES ($1, $3, $3, $4, $6), ($2, $3, $3, $5, $6)",
    )
    .bind(uuid::Uuid::now_v7())
    .bind(uuid::Uuid::now_v7())
    .bind(target_user_id)
    .bind(role_alpha_id)
    .bind(role_beta_id)
    .bind(&realm_id)
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to assign roles to target user");

    // Create a view-only admin who holds ONLY users.view (no roles.view)
    let (viewer_token, viewer_user_id_str) =
        create_admin_session_with_user(ctx, "view-only-admin", 1800).await;
    let viewer_user_id = uuid::Uuid::parse_str(&viewer_user_id_str).unwrap();
    sqlx::query(
        "INSERT INTO role_policies (id, role_id, realm_id, resource, action)
         VALUES ($1, $2, $3, 'users', 'view')",
    )
    .bind(uuid::Uuid::now_v7())
    .bind(viewer_user_id)
    .bind(&realm_id)
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to grant users.view to viewer");

    // When: view-only admin fetches effective permissions
    let app = ctx.create_unified_test_router();
    let resp = app
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!(
                    "/api/users/{}/effective-permissions",
                    target_user_id
                ))
                .header(header::AUTHORIZATION, format!("Bearer {}", viewer_token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::OK);
    let body: serde_json::Value = response_json(resp).await;
    let perms = body["permissions"].as_array().expect("permissions array");
    assert_eq!(perms.len(), 2);

    // Sorted deterministically by (resource, action): reports.export then reports.view
    assert_eq!(perms[0]["name"], "reports.export");
    assert_eq!(perms[0]["resource"], "reports");
    assert_eq!(perms[0]["action"], "export");
    assert_eq!(perms[0]["description"], "Export analytics reports");
    let export_sources = perms[0]["sources"].as_array().unwrap();
    assert_eq!(export_sources.len(), 1);
    assert_eq!(export_sources[0]["source"], "role");
    assert_eq!(export_sources[0]["roleId"], role_beta_id.to_string());
    assert_eq!(export_sources[0]["roleName"], "role-beta");

    assert_eq!(perms[1]["name"], "reports.view");
    assert_eq!(perms[1]["description"], "View analytics reports");
    let view_sources = perms[1]["sources"].as_array().unwrap();
    assert_eq!(view_sources.len(), 3);
    assert_eq!(view_sources[0]["source"], "role");
    assert_eq!(view_sources[0]["roleName"], "role-alpha");
    assert_eq!(view_sources[1]["source"], "role");
    assert_eq!(view_sources[1]["roleName"], "role-beta");
    assert_eq!(view_sources[2]["source"], "direct");
    assert!(view_sources[2]["roleId"].is_null());
}
