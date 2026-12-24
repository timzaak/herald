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

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_assign_role_to_user(ctx: &mut SchemaTestContext) {
    let (token, user_id_str) = create_admin_session_with_user(ctx, "test-admin", 1800).await;
    grant_realm_admin_role(ctx, &user_id_str).await;

    let user_id = create_simple_test_user(ctx, "user-1@example.com")
        .await
        .to_string();

    let role_id = create_role(ctx, &ctx._realm_id, &token, "role-a", "Role A").await;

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

    let status = resp.status();
    if status != StatusCode::CREATED {
        eprintln!("Error response status: {}", status);
        let error_json: serde_json::Value = response_json(resp).await;
        eprintln!("Error response body: {}", error_json);
    }
    assert_eq!(status, StatusCode::CREATED);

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

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_remove_role_from_user(ctx: &mut SchemaTestContext) {
    let (token, user_id_str) = create_admin_session_with_user(ctx, "test-admin", 1800).await;
    grant_realm_admin_role(ctx, &user_id_str).await;

    let user_id = create_simple_test_user(ctx, "user-2@example.com").await;
    let role_id = create_role(ctx, &ctx._realm_id, &token, "role-a", "Role A").await;
    assign_role_to_user(ctx, &ctx._realm_id, &token, user_id, role_id).await;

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

    assert_eq!(resp.status(), StatusCode::NO_CONTENT);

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

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_assign_multiple_roles(ctx: &mut SchemaTestContext) {
    let (token, user_id_str) = create_admin_session_with_user(ctx, "test-admin", 1800).await;
    grant_realm_admin_role(ctx, &user_id_str).await;

    let user_id = create_simple_test_user(ctx, "multi-roles-user@example.com").await;

    let role_a = create_role(ctx, &ctx._realm_id, &token, "role-a", "Role A").await;
    let role_b = create_role(ctx, &ctx._realm_id, &token, "role-b", "Role B").await;
    let role_c = create_role(ctx, &ctx._realm_id, &token, "role-c", "Role C").await;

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

/// 回归：find_by_ids 曾按 ID 全表取角色（无 realm 谓词），自助角色列表的租户隔离完全依赖"user_roles 无跨 realm 引用"的上游假设；
/// 修复后仓储层强制 realm 过滤——即使关联表有脏数据，外域角色也不出现在返回中（租户边界由读取路径自身保证，而非依赖上游无缺陷）。
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_user_roles_hides_cross_realm_role_references(ctx: &mut SchemaTestContext) {
    let (user_uuid, token) = crate::tests::helpers::test_setup_helpers::create_user_and_login(
        ctx,
        "roles-leak-canary@example.com",
        "SecurePassword123!",
    )
    .await;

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

    use herald_core::domain::authorization::permission_service::PermissionService;
    ctx._app_state
        .permission_checker
        .invalidate_user_role_cache(&ctx._realm_id, &user_uuid.to_string())
        .await
        .expect("Failed to invalidate user role cache");

    let app = ctx.create_unified_test_router();
    let req = Request::builder()
        .method("GET")
        .uri("/api/user/roles")
        .header(header::AUTHORIZATION, format!("Bearer {}", token))
        .body(Body::empty())
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();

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

/// POST /api/permission/users/{id}/roles 与 PUT /api/users/{userId}/roles 是同一"手工授予"的两个写入面；manual 行唯一键不含 client_id，PUT 契约是"替换全部角色"——
/// 旧代码 POST 写 client_id='' 而 PUT 只删 client_id='admin-web-console' 的 manual 行 → 显式降权后角色仍生效、重授同角色撞唯一键 500。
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

    let req = Request::builder()
        .method("PUT")
        .uri(format!("/api/users/{}/roles", user_id))
        .header("content-type", "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {}", token))
        .body(Body::from(json!({ "roleIds": [role_b] }).to_string()))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK, "PUT replace must succeed");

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

/// 跨 realm 资源一律 404（permissions.md §4.2）：旧实现先全局查用户再校验归属——跨 realm 403、未知 404 的区分泄露其他 realm 用户存在性；
/// 修复后首查按 admin 会话 realm 过滤，跨 realm 与未知 id 等价 404；域内行为不变。
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_cross_realm_user_role_endpoints_return_404(ctx: &mut SchemaTestContext) {
    let (token, admin_user_id) = create_admin_session_with_user(ctx, "test-admin", 1800).await;
    grant_realm_admin_role(ctx, &admin_user_id).await;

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

/// effective-permissions：仅持 users.view（无 roles.view）的管理员可读去重后的有效权限，携带 description 与完整 sources（角色列表 + direct）。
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

    let role_alpha_id = create_role(ctx, &realm_id, &admin_token, "role-alpha", "Alpha role").await;
    let role_beta_id = create_role(ctx, &realm_id, &admin_token, "role-beta", "Beta role").await;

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
