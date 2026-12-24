use crate::application::http::public_config::PublicConfigResponse;
use crate::tests::helpers::test_setup_helpers::*;
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use axum::{
    body::Body,
    http::{Method, Request, StatusCode, header},
};
use serde_json::json;
use test_context::test_context;
use tower::ServiceExt;

#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_complete_login_flow(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let realm_id = ctx._realm_id.clone();

    println!("[Step 1] 创建测试用户: newuser@cas.com");
    let email = "newuser@cas.com";
    let password = "password123";

    let (user_id, _token) = create_user_and_login(ctx, email, password).await;
    println!("[Step 1] ✓ 用户创建成功: user_id={}", user_id);

    println!("[Step 2] 检查未认证状态");
    let status_request = Request::builder()
        .uri("/api/auth/status")
        .method(Method::GET)
        .body(Body::empty())
        .unwrap();

    let status_response = app.clone().oneshot(status_request).await.unwrap();
    assert_eq!(
        status_response.status(),
        StatusCode::UNAUTHORIZED,
        "Bearer-only status must reject a missing Authorization header"
    );

    println!("[Step 3] 获取公共配置（无需认证）");
    let app = ctx.create_unified_test_router();
    let public_config_request = Request::builder()
        .uri(format!("/api/public-config/{}", realm_id))
        .method(Method::GET)
        .body(Body::empty())
        .unwrap();

    let public_config_response = app.clone().oneshot(public_config_request).await.unwrap();

    let public_config_body = axum::body::to_bytes(public_config_response.into_body(), usize::MAX)
        .await
        .unwrap();
    let public_config_json: PublicConfigResponse =
        serde_json::from_slice(&public_config_body).expect("Failed to parse public config data");

    println!(
        "[Step 3] ✓ 公共配置获取成功: registration.enabled={}, oauth_providers.len()={}",
        public_config_json.registration.enabled,
        public_config_json.oauth_providers.len()
    );

    println!("[Step 4] 执行登录");
    let login_payload = json!({
        "clientId": ctx._client_id,
        "email": email,
        "password": password,
        "turnstileToken": "dummy"
    });

    let login_request = Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/login", realm_id))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "3.3.3.3")
        .body(Body::from(login_payload.to_string()))
        .unwrap();

    let login_response = app.clone().oneshot(login_request).await.unwrap();

    assert_eq!(
        login_response.status(),
        StatusCode::OK,
        "Login should return 200 OK"
    );

    assert!(
        !login_response.headers().contains_key(header::SET_COOKIE),
        "Browser-token login must not set a cookie"
    );

    let login_body = axum::body::to_bytes(login_response.into_body(), usize::MAX)
        .await
        .expect("Failed to read login response body");
    let login_json: serde_json::Value =
        serde_json::from_slice(&login_body).expect("Failed to parse login JSON");

    let token = login_json["accessToken"]
        .as_str()
        .expect("login should return accessToken")
        .to_owned();
    assert!(login_json["refreshToken"].is_string());
    assert_eq!(login_json["tokenType"], "Bearer");

    println!("[Step 4] ✓ 登录成功: user_id={}, token={}", user_id, token);

    println!("[Step 5] 检查已认证状态");
    let authenticated_status_request = Request::builder()
        .uri("/api/auth/status")
        .method(Method::GET)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap();

    let authenticated_status_response = app
        .clone()
        .oneshot(authenticated_status_request)
        .await
        .unwrap();
    assert_eq!(
        authenticated_status_response.status(),
        StatusCode::OK,
        "Status endpoint should return 200 OK after login"
    );

    let authenticated_status_body =
        axum::body::to_bytes(authenticated_status_response.into_body(), usize::MAX)
            .await
            .expect("Failed to read status response body");
    let authenticated_status_json: serde_json::Value =
        serde_json::from_slice(&authenticated_status_body).expect("Failed to parse status data");
    let status_data = authenticated_status_json
        .get("data")
        .unwrap_or(&authenticated_status_json);
    assert_eq!(status_data["authenticated"], true);
    assert_eq!(
        status_data["realmId"].as_str(),
        Some(realm_id.as_str()),
        "realm_id should match"
    );
    assert_eq!(
        status_data["userId"].as_str(),
        Some(user_id.to_string().as_str()),
        "user_id should match"
    );
    println!(
        "[Step 5] ✓ 已认证状态正确: authenticated=true, user_id={}, realm_id={}",
        status_data["userId"], status_data["realmId"]
    );

    sqlx::query("DELETE FROM account WHERE email = $1")
        .bind(email)
        .execute(&ctx._app_state.pool)
        .await
        .unwrap();

    println!("\n✅ User Story 完成：完整登录流程测试成功");
}
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_user_login_wrong_password(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    println!("[Step 1] 创建测试用户");
    let email = "wrongpassword@cas.com";
    let password = "correctpassword";

    let _user_id = create_test_user(ctx, email, password).await;
    println!("[Step 1] ✓ 用户创建成功");

    println!("[Step 2] 使用错误密码登录");
    let payload = json!({
        "clientId": ctx._client_id,
        "email": email,
        "password": "wrongpassword",
        "turnstileToken": "dummy"
    });

    let request = Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/login", ctx._realm_id))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "3.3.3.3")
        .body(Body::from(payload.to_string()))
        .unwrap();

    let response = app.clone().oneshot(request).await.unwrap();

    println!("[Step 3] 验证返回 401 Unauthorized");
    assert_eq!(
        response.status(),
        StatusCode::UNAUTHORIZED,
        "Should return 401 Unauthorized for wrong password"
    );

    assert!(
        !response.headers().contains_key(header::SET_COOKIE),
        "Failed Bearer login must not set a cookie"
    );

    let body_bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("Failed to read response body");
    let body: serde_json::Value =
        serde_json::from_slice(&body_bytes).expect("Failed to parse JSON");

    assert_response_error(&body, None);

    let error_message = body
        .get("error")
        .or_else(|| body.get("message"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    assert!(
        error_message.contains("invalid credentials"),
        "Error message should contain 'invalid credentials'"
    );

    println!("[Step 3] ✓ 返回 401 Unauthorized，错误信息正确");

    sqlx::query("DELETE FROM account WHERE email = $1")
        .bind(email)
        .execute(&ctx._app_state.pool)
        .await
        .unwrap();

    println!("\n✅ User Story 完成：错误密码登录被正确拒绝");
}

#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_user_login_inactive_user(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    println!("[Step 1] 创建未激活的测试用户");
    let email = "inactive@cas.com";
    let password = "password123";

    let user_uuid = uuid::Uuid::now_v7();
    let password_hash =
        bcrypt::hash(password, bcrypt::DEFAULT_COST).expect("Failed to hash password");

    sqlx::query(
        "INSERT INTO account (id, realm_id, email, password, status)
         VALUES ($1, $2, $3, $4, 0)", // status=0 表示未激活
    )
    .bind(user_uuid)
    .bind(&ctx._realm_id)
    .bind(email)
    .bind(&password_hash)
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to create test user");

    let status: i16 = sqlx::query_scalar("SELECT status FROM account WHERE email = $1")
        .bind(email)
        .fetch_one(&ctx._app_state.pool)
        .await
        .expect("Failed to fetch user status");

    assert_eq!(status, 0, "User status should be 0 (inactive)");
    println!("[Step 1] ✓ 未激活用户创建成功: status={}", status);

    println!("[Step 2] 使用正确的邮箱和密码登录");
    let payload = json!({
        "clientId": ctx._client_id,
        "email": email,
        "password": password,
        "turnstileToken": "dummy"
    });

    let request = Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/login", ctx._realm_id))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "3.3.3.3")
        .body(Body::from(payload.to_string()))
        .unwrap();

    let response = app.clone().oneshot(request).await.unwrap();

    println!("[Step 3] 验证返回 403 Forbidden");
    assert_eq!(
        response.status(),
        StatusCode::FORBIDDEN,
        "Should return 403 Forbidden for inactive user"
    );

    let body_bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("Failed to read response body");
    let body: serde_json::Value =
        serde_json::from_slice(&body_bytes).expect("Failed to parse JSON");

    assert_response_error(&body, None);

    let error_message = body
        .get("error")
        .or_else(|| body.get("message"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    assert!(
        error_message.contains("email not verified or account not active"),
        "Error message should mention inactive account"
    );

    println!("[Step 3] ✓ 返回 403 Forbidden，错误信息正确");

    sqlx::query("DELETE FROM account WHERE email = $1")
        .bind(email)
        .execute(&ctx._app_state.pool)
        .await
        .unwrap();

    println!("\n✅ User Story 完成：未激活用户登录被正确拒绝");
}
