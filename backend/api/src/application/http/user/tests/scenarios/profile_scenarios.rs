use crate::tests::helpers::*;
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use serde_json::json;
use test_context::test_context;
use tower::ServiceExt;

#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_view_profile(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    println!("[Setup] 创建测试用户");
    let email = "view_profile@example.com";
    let password = "SecurePassword123!";
    let user_id = register_and_verify_user(ctx, &ctx._realm_id, email, password).await;
    println!("[Setup] ✓ 用户创建成功: {}", user_id);

    println!("[Setup] 用户登录");
    let token = login_user(ctx, &ctx._realm_id, &ctx._client_id, email, password).await;
    println!("[Setup] ✓ 用户登录成功");

    println!("[Step 1] 访问个人资料 API");
    let req = Request::builder()
        .method("GET")
        .uri(format!("/api/users/{}/profile", ctx._realm_id))
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();

    assert_eq!(resp.status(), StatusCode::OK, "访问资料应返回 200");

    let body: serde_json::Value = crate::tests::response_json(resp).await;
    assert_eq!(body["id"], user_id, "用户 ID 应匹配");
    assert_eq!(body["email"], email, "邮箱应匹配");
    assert_eq!(body["status"], 1, "用户状态应为 active (1)");
    println!("[Step 1] ✓ 个人资料获取成功");

    println!("\n✅ User Story 1 完成：用户查看个人资料成功");
}

#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_update_profile(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    println!("[Setup] 创建测试用户");
    let email = "update_profile@example.com";
    let password = "SecurePassword123!";
    register_and_verify_user(ctx, &ctx._realm_id, email, password).await;
    println!("[Setup] ✓ 用户创建成功");

    println!("[Setup] 用户登录");
    let token = login_user(ctx, &ctx._realm_id, &ctx._client_id, email, password).await;
    println!("[Setup] ✓ 用户登录成功");

    println!("[Step 1] 更新个人资料（设置昵称）");
    let new_nickname = "Test User";
    let req_body = json!({
        "nickname": new_nickname
    })
    .to_string();

    let req = Request::builder()
        .method("PUT")
        .uri(format!("/api/users/{}/profile", ctx._realm_id))
        .header("content-type", "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::from(req_body))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();

    assert_eq!(resp.status(), StatusCode::OK, "更新资料应返回 200");
    println!("[Step 1] ✓ 个人资料更新成功");

    println!("[Step 2] 验证更新后的资料");
    let req = Request::builder()
        .method("GET")
        .uri(format!("/api/users/{}/profile", ctx._realm_id))
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();

    let body: serde_json::Value = crate::tests::response_json(resp).await;
    assert_eq!(body["nickname"], new_nickname, "昵称应已更新");
    println!("[Step 2] ✓ 资料验证成功，昵称已更新");

    println!("\n✅ User Story 2 完成：用户更新个人资料成功");
}

#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_change_password(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    println!("[Setup] 创建测试用户");
    let email = "change_password@example.com";
    let old_password = "OldPassword123!";
    register_and_verify_user(ctx, &ctx._realm_id, email, old_password).await;
    println!("[Setup] ✓ 用户创建成功");

    println!("[Setup] 用户登录");
    let token = login_user(ctx, &ctx._realm_id, &ctx._client_id, email, old_password).await;
    println!("[Setup] ✓ 用户登录成功");

    println!("[Step 1] 修改密码");
    let new_password = "NewPassword456!";
    let req_body = json!({
        "oldPass": old_password,
        "newPass": new_password
    })
    .to_string();

    let req = Request::builder()
        .method("POST")
        .uri(format!("/api/users/{}/change-password", ctx._realm_id))
        .header("content-type", "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::from(req_body))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();

    assert_eq!(resp.status(), StatusCode::OK, "修改密码应返回 200");
    println!("[Step 1] ✓ 密码修改成功");

    println!("[Step 2] 旧密码无法登录");
    let req_body = json!({
        "client_id": ctx._client_id,
        "email": email,
        "password": old_password,
        "turnstile_token": "dummy"
    })
    .to_string();

    let req = Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/login", ctx._realm_id))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "3.3.3.3")
        .body(Body::from(req_body))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();

    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "旧密码应无法登录");
    println!("[Step 2] ✓ 旧密码无法登录");

    println!("[Step 3] 新密码登录");
    let _token = login_user(ctx, &ctx._realm_id, &ctx._client_id, email, new_password).await;
    println!("[Step 3] ✓ 新密码登录成功");

    println!("\n✅ User Story 3 完成：用户修改密码成功");
}
