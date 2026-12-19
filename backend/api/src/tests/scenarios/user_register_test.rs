// =============================================================================
// User Register API Scenarios Tests
// =============================================================================
//
// 测试 /api/auth/{realmId}/register API
//
// **测试目标**：
// 1. 验证用户注册 API 返回正确的响应
// 2. 验证注册后用户状态为 0（等待邮箱验证）
// 3. 验证注册后未验证邮箱无法登录
// 4. 验证邮箱重复注册被正确拒绝
//
// **运行方式**：
// ```bash
// cargo nextest run --workspace user_register
// ```
//
// =============================================================================

use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use serde_json::json;
use test_context::test_context;
use tower::ServiceExt;

fn response_message(body: &serde_json::Value) -> &str {
    body.get("message")
        .or_else(|| body.get("error"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
}

/// ============================================================================
/// User Story: 用户注册成功
///
/// **场景描述**：
/// 新用户在 realm1 下注册账号，验证注册 API 返回正确的响应。
///
/// **测试步骤**：
/// 1. 启用 realm 的注册功能
/// 2. 使用有效的邮箱和密码注册
/// 3. 验证响应状态码为 200
/// 4. 验证返回的消息包含验证要求
/// 5. 验证用户已创建且状态为 0（等待验证）
/// 6. 验证邮箱验证码已生成
///
/// **验收标准**：
/// - 注册成功，返回 200 状态码
/// - 响应包含 verification_required: true
/// - 用户状态为 0（等待验证）
/// - 邮箱验证码已存储在数据库中
///
/// **测试账号**：
/// - Email: test-register@cas.com
/// - Password: password123
/// - Realm: realm1
///
/// **运行方式**：
/// ```bash
/// cargo nextest run test_scenario_user_register_success
/// ```
/// ============================================================================
/// User Story: 邮箱重复注册被拒绝
///
/// **场景描述**：
/// 尝试使用已注册的邮箱再次注册，系统应该拒绝请求。
///
/// **测试步骤**：
/// 1. 启用注册功能并注册新用户
/// 2. 尝试使用相同的邮箱再次注册
/// 3. 验证返回 409 Conflict
///
/// **验收标准**：
/// - 返回 409 Conflict
/// - 返回错误信息 "email already registered"
///
/// **运行方式**：
/// ```bash
/// cargo nextest run test_scenario_user_register_duplicate_email
/// ```
/// ============================================================================
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_user_register_duplicate_email(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    // ============================================================================
    // Step 1: 启用注册功能并注册新用户
    // ============================================================================
    println!("[Step 1] 注册新用户: duplicate@cas.com");
    sqlx::query(
        "INSERT INTO realm_config (realm_id, config_type, config_key, config_value, enabled)
         VALUES ($1, 'registration', 'enabled', 'true', true)",
    )
    .bind(&ctx._realm_id)
    .execute(&ctx._app_state.pool)
    .await
    .unwrap();

    let email = "duplicate@cas.com";

    let payload = json!({
        "clientId": ctx._client_id,
        "email": email,
        "password": "password123",
        "turnstileToken": "dummy"
    });

    let request = Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/register", ctx._realm_id))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "3.3.3.3")
        .body(Body::from(payload.to_string()))
        .unwrap();

    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    println!("[Step 1] ✓ 用户注册成功");

    // ============================================================================
    // Step 2: 尝试使用相同的邮箱再次注册
    // ============================================================================
    println!("[Step 2] 尝试重复注册");
    let duplicate_request = Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/register", ctx._realm_id))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "3.3.3.3")
        .body(Body::from(payload.to_string()))
        .unwrap();

    let duplicate_response = app.clone().oneshot(duplicate_request).await.unwrap();

    // ============================================================================
    // Step 3: 验证返回 409 Conflict
    // ============================================================================
    println!("[Step 3] 验证返回 409 Conflict");
    assert_eq!(
        duplicate_response.status(),
        StatusCode::CONFLICT,
        "Should return 409 Conflict for duplicate email"
    );

    // 验证错误信息
    let body_bytes = axum::body::to_bytes(duplicate_response.into_body(), usize::MAX)
        .await
        .expect("Failed to read response body");
    let body: serde_json::Value =
        serde_json::from_slice(&body_bytes).expect("Failed to parse JSON");

    assert!(
        response_message(&body)
            .to_lowercase()
            .contains("email already registered"),
        "Error message should mention email already registered"
    );

    println!("[Step 3] ✓ 返回 409 Conflict，错误信息正确");

    // 清理测试数据
    sqlx::query("DELETE FROM email_verification_code WHERE email = $1")
        .bind(email)
        .execute(&ctx._app_state.pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM account WHERE email = $1")
        .bind(email)
        .execute(&ctx._app_state.pool)
        .await
        .unwrap();

    println!("\n✅ User Story 完成：邮箱重复注册被正确拒绝");
}

/// ============================================================================
/// User Story: 注册功能禁用时无法注册
///
/// **场景描述**：
/// 当 realm 的注册功能被禁用时，尝试注册应该失败。
///
/// **测试步骤**：
/// 1. 不启用注册功能（或显式禁用）
/// 2. 尝试注册新用户
/// 3. 验证返回 400 Bad Request
///
/// **验收标准**：
/// - 返回 400 Bad Request
/// - 返回错误信息 "Registration is not enabled for this realm"
///
/// **运行方式**：
/// ```bash
/// cargo nextest run test_scenario_user_register_disabled
/// ```
/// ============================================================================
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_user_register_disabled(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    // ============================================================================
    // Step 1: 不启用注册功能
    // ============================================================================
    println!("[Step 1] 确认注册功能未启用");

    // ============================================================================
    // Step 2: 尝试注册新用户
    // ============================================================================
    println!("[Step 2] 尝试注册（注册功能未启用）");
    let payload = json!({
        "clientId": ctx._client_id,
        "email": "disabled@cas.com",
        "password": "password123",
        "turnstileToken": "dummy"
    });

    let request = Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/register", ctx._realm_id))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "3.3.3.3")
        .body(Body::from(payload.to_string()))
        .unwrap();

    let response = app.clone().oneshot(request).await.unwrap();

    // ============================================================================
    // Step 3: 验证返回 400 Bad Request
    // ============================================================================
    println!("[Step 3] 验证返回 400 Bad Request");
    assert_eq!(
        response.status(),
        StatusCode::BAD_REQUEST,
        "Should return 400 Bad Request when registration is disabled"
    );

    // 验证错误信息
    let body_bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("Failed to read response body");
    let body: serde_json::Value =
        serde_json::from_slice(&body_bytes).expect("Failed to parse JSON");

    assert!(
        response_message(&body)
            .to_lowercase()
            .contains("registration is not enabled"),
        "Error message should mention registration not enabled"
    );

    println!("[Step 3] ✓ 返回 400 Bad Request，错误信息正确");

    println!("\n✅ User Story 完成：注册功能禁用时无法注册");
}
/// ============================================================================
/// User Story: 不需要邮箱验证时注册创建激活用户
///
/// **场景描述**：
/// 当 realm 配置 `require_email_verification = false` 或未配置时，注册应该：
/// - 创建状态为 1（已激活）的用户
/// - 不生成邮箱验证码
/// - 返回 verification_required: false
///
/// **测试步骤**：
/// 1. 启用注册功能
/// 2. 禁用邮箱验证要求 (require_email_verification = false)
/// 3. 注册新用户
/// 4. 验证用户状态为 1（已激活）
/// 5. 验证邮箱验证码未生成
/// 6. 验证响应包含 verification_required: false
///
/// **验收标准**：
/// - 用户状态为 1（已激活）
/// - 邮箱验证码不存在于数据库
/// - verification_required 为 false
/// - 消息提示注册成功
///
/// **运行方式**：
/// ```bash
/// cargo nextest run test_scenario_user_register_without_verification_required
/// ```
/// ============================================================================
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_user_register_without_verification_required(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    // ============================================================================
    // Step 1: 启用注册功能
    // ============================================================================
    println!("[Step 1] 启用注册功能");
    sqlx::query(
        "INSERT INTO realm_config (realm_id, config_type, config_key, config_value, enabled)
         VALUES ($1, 'registration', 'enabled', 'true', true)",
    )
    .bind(&ctx._realm_id)
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to enable registration");

    // ============================================================================
    // Step 2: 禁用邮箱验证要求
    // ============================================================================
    println!("[Step 2] 禁用邮箱验证要求 (require_email_verification = false)");
    sqlx::query(
        "INSERT INTO realm_config (realm_id, config_type, config_key, config_value, enabled)
         VALUES ($1, 'registration', 'require_email_verification', 'false', true)",
    )
    .bind(&ctx._realm_id)
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to disable email verification requirement");
    println!("[Step 2] ✓ 邮箱验证要求已禁用");

    // ============================================================================
    // Step 3: 注册新用户
    // ============================================================================
    println!("[Step 3] 注册新用户: no-verify-required@cas.com");
    let email = "no-verify-required@cas.com";
    let password = "password123";

    let payload = json!({
        "clientId": ctx._client_id,
        "email": email,
        "password": password,
        "turnstileToken": "dummy"
    });

    let request = Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/register", ctx._realm_id))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "3.3.3.3")
        .body(Body::from(payload.to_string()))
        .unwrap();

    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "Registration should succeed"
    );
    println!("[Step 3] ✓ 注册请求完成");

    // ============================================================================
    // Step 4: 验证用户状态为 1（已激活）
    // ============================================================================
    println!("[Step 4] 验证用户状态");
    let (user_id, status): (String, i16) =
        sqlx::query_as("SELECT id::text, status FROM account WHERE realm_id = $1 AND email = $2")
            .bind(&ctx._realm_id)
            .bind(email)
            .fetch_one(&ctx._app_state.pool)
            .await
            .expect("Failed to fetch user");

    assert_eq!(status, 1, "User status should be 1 (active)");
    println!(
        "[Step 4] ✓ 用户状态正确: user_id={}, status=1 (active)",
        user_id
    );

    // ============================================================================
    // Step 5: 验证邮箱验证码未生成
    // ============================================================================
    println!("[Step 5] 验证邮箱验证码不存在");
    let code_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM email_verification_code WHERE email = $1 AND type = 'register'",
    )
    .bind(email)
    .fetch_one(&ctx._app_state.pool)
    .await
    .expect("Failed to count verification codes");

    assert_eq!(code_count, 0, "Should have no verification code");
    println!("[Step 5] ✓ 邮箱验证码未生成: count=0");

    // ============================================================================
    // Step 6: 验证响应包含 verification_required: false
    // ============================================================================
    println!("[Step 6] 验证响应 JSON");
    let body_bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("Failed to read response body");
    let body: serde_json::Value =
        serde_json::from_slice(&body_bytes).expect("Failed to parse JSON");

    assert_eq!(
        body["verificationRequired"], false,
        "verification_required should be false"
    );
    assert_eq!(
        body["message"].as_str().unwrap(),
        "Registration successful.",
        "Message should indicate successful registration"
    );
    println!(
        "[Step 6] ✓ 响应正确: verification_required=false, message={}",
        body["message"]
    );

    // 清理测试数据
    sqlx::query("DELETE FROM account WHERE email = $1")
        .bind(email)
        .execute(&ctx._app_state.pool)
        .await
        .unwrap();

    println!("\n✅ User Story 完成：不需要邮箱验证时注册创建激活用户");
}
/// ============================================================================
/// User Story: 场景 1d - 重新发送验证邮件
///
/// **场景描述**：
/// 用户在邮箱验证页面点击"重新发送验证邮件"按钮，系统应该重新发送验证邮件到用户邮箱。
///
/// **测试步骤**：
/// 1. 启用注册功能和邮箱验证
/// 2. 注册新用户（状态为 0，等待验证）
/// 3. 记录初始验证码数量
/// 4. 调用重新发送验证邮件 API
/// 5. 验证新的验证码已生成
/// 6. 验证响应状态码正确
///
/// **验收标准**：
/// - 重新发送 API 返回 200 OK
/// - 验证码数量增加（或被更新）
/// - 响应消息提示验证邮件已发送
///
/// **API 端点**：
/// POST /api/auth/{realmId}/verify_email/trigger
///
/// **运行方式**：
/// ```bash
/// cargo nextest run test_scenario_resend_verification_email
/// ```
/// ============================================================================
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_resend_verification_email(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    // ============================================================================
    // Step 1: 启用注册功能和邮箱验证
    // ============================================================================
    println!("[Step 1] 启用注册功能和邮箱验证");
    sqlx::query(
        "INSERT INTO realm_config (realm_id, config_type, config_key, config_value, enabled)
         VALUES ($1, 'registration', 'enabled', 'true', true)",
    )
    .bind(&ctx._realm_id)
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to enable registration");

    sqlx::query(
        "INSERT INTO realm_config (realm_id, config_type, config_key, config_value, enabled)
         VALUES ($1, 'registration', 'require_email_verification', 'true', true)",
    )
    .bind(&ctx._realm_id)
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to enable email verification requirement");

    println!("[Step 1] ✓ 注册功能和邮箱验证已启用");

    // ============================================================================
    // Step 2: 注册新用户（状态为 0，等待验证）
    // ============================================================================
    println!("[Step 2] 注册新用户: resend-test@cas.com");
    let email = "resend-test@cas.com";
    let password = "password123";

    let payload = json!({
        "clientId": ctx._client_id,
        "email": email,
        "password": password,
        "turnstileToken": "dummy"
    });

    let request = Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/register", ctx._realm_id))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "3.3.3.3")
        .body(Body::from(payload.to_string()))
        .unwrap();

    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "Registration should succeed"
    );
    println!("[Step 2] ✓ 用户注册成功，状态为 0（等待验证）");

    // ============================================================================
    // Step 3: 记录当前最新验证码
    // ============================================================================
    println!("[Step 3] 记录当前最新验证码");
    let initial_latest_code: Option<String> =
        sqlx::query_scalar("SELECT verification_code FROM email_verification_code WHERE email = $1 ORDER BY id DESC LIMIT 1")
            .bind(email)
            .fetch_optional(&ctx._app_state.pool)
            .await
            .expect("Failed to read latest verification code");
    println!("[Step 3] ✓ 初始验证码: {:?}", initial_latest_code);

    // ============================================================================
    // Step 4: 调用重新发送验证邮件 API
    // ============================================================================
    println!("[Step 4] 调用重新发送验证邮件 API");
    let resend_payload = json!({
        "clientId": ctx._client_id,
        "email": email,
        "turnstileToken": "dummy"
    });

    let resend_request = Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/verify_email/trigger", ctx._realm_id))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "3.3.3.3")
        .body(Body::from(resend_payload.to_string()))
        .unwrap();

    let resend_response = app
        .clone()
        .oneshot(resend_request)
        .await
        .expect("Failed to send resend request");
    println!("[Step 4] ✓ 重新发送请求完成");

    // ============================================================================
    // Step 5: 验证响应状态码正确
    // ============================================================================
    println!("[Step 5] 验证响应状态码");
    assert_eq!(
        resend_response.status(),
        StatusCode::OK,
        "Resend should return 200 OK"
    );

    let body_bytes = axum::body::to_bytes(resend_response.into_body(), usize::MAX)
        .await
        .expect("Failed to read response body");
    let body: serde_json::Value =
        serde_json::from_slice(&body_bytes).expect("Failed to parse JSON");

    assert_eq!(
        body["message"].as_str().unwrap(),
        "ok",
        "Message should be 'ok'"
    );
    println!("[Step 5] ✓ 响应状态码为 200，消息正确");

    // ============================================================================
    // Step 6: 验证新的验证码已生成
    // ============================================================================
    // Issuing a new code invalidates prior ones (newest-code-wins), so the
    // assertion is on the code VALUE changing, not on the row count growing.
    println!("[Step 6] 验证新的验证码已生成");
    let final_latest_code: Option<String> =
        sqlx::query_scalar("SELECT verification_code FROM email_verification_code WHERE email = $1 ORDER BY id DESC LIMIT 1")
            .bind(email)
            .fetch_optional(&ctx._app_state.pool)
            .await
            .expect("Failed to read latest verification code");

    assert!(
        final_latest_code.is_some() && final_latest_code != initial_latest_code,
        "Resend should replace the previous verification code with a new one"
    );
    println!("[Step 6] ✓ 新验证码已生成: {:?}", final_latest_code);

    // 清理测试数据
    sqlx::query("DELETE FROM email_verification_code WHERE email = $1")
        .bind(email)
        .execute(&ctx._app_state.pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM account WHERE email = $1")
        .bind(email)
        .execute(&ctx._app_state.pool)
        .await
        .unwrap();

    println!("\n✅ User Story 场景 1d 完成：重新发送验证邮件");
}

/// 回归（审计 run-2：verify-email-confirm-unbans-forbidden-user）：
/// verify_email 对 (realm,email) 解析账号后无条件 update_user_status(1)，
/// 无认证的邮件确认链接因此能把管理员封禁（Forbidden=2）/删除（Deleted=3）
/// 的账号翻回 Normal —— 被封用户用自己的邮箱即可自助解封。修复后：确认
/// 只对 WaitVerified 激活，对禁用态一律以同形 bad_request 拒绝，状态不变、
/// 登录仍被拒；WaitVerified → Normal 的正常激活路径不受影响。
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_verify_email_confirm_cannot_unban_forbidden_user(ctx: &mut TestContext) {
    // 直接建一个 WaitVerified 账号（不经注册接口：测试 schema 未配置邮箱
    // 通道时注册会降级为免验证直接激活，与本回归的行为无关）。
    let email = "verify-unban@cas.com";
    let password = "password123";
    let user_uuid = uuid::Uuid::now_v7();
    let password_hash = bcrypt::hash(password, bcrypt::DEFAULT_COST).expect("password should hash");
    sqlx::query(
        "INSERT INTO account (id, realm_id, email, password, status)
         VALUES ($1, $2, $3, $4, 0)",
    )
    .bind(user_uuid)
    .bind(&ctx._realm_id)
    .bind(email)
    .bind(&password_hash)
    .execute(&ctx._app_state.pool)
    .await
    .expect("WaitVerified account should insert");

    // 触发验证邮件并读取最新验证码（邮件投递由测试环境承担，码本身在库中）。
    let trigger_and_read_code = || async {
        let trigger_payload = json!({
            "clientId": ctx._client_id,
            "email": email,
            "turnstileToken": "dummy"
        });
        let trigger_request = Request::builder()
            .method("POST")
            .uri(format!("/api/auth/{}/verify_email/trigger", ctx._realm_id))
            .header("content-type", "application/json")
            .header("x-forwarded-for", "3.3.3.3")
            .body(Body::from(trigger_payload.to_string()))
            .unwrap();
        let trigger_response = ctx
            .create_unified_test_router()
            .oneshot(trigger_request)
            .await
            .unwrap();
        assert_eq!(trigger_response.status(), StatusCode::OK);

        // The row stores only the digest (audit F-17) — read the issued raw
        // code from the non-production debug echo.
        crate::tests::helpers::otp_helpers::read_email_code_debug_echo(
            &ctx._app_state,
            &ctx._realm_id,
            "verify_email",
            email,
        )
        .await
        .expect("the issued verification code should exist in the debug echo")
    };

    let confirm = |code: String| {
        let req = Request::builder()
            .method("GET")
            .uri(format!(
                "/api/auth/{}/verify_email/confirm/{}",
                ctx._realm_id, code
            ))
            .header("x-forwarded-for", "3.3.3.3")
            .body(Body::empty())
            .unwrap();
        async { ctx.create_unified_test_router().oneshot(req).await.unwrap() }
    };

    let attempt_login = |pw: &str| {
        let payload = json!({
            "clientId": ctx._client_id,
            "email": email,
            "password": pw,
            "turnstileToken": "dummy"
        });
        let req = Request::builder()
            .method("POST")
            .uri(format!("/api/auth/{}/login", ctx._realm_id))
            .header("content-type", "application/json")
            .header("x-forwarded-for", "3.3.3.3")
            .body(Body::from(payload.to_string()))
            .unwrap();
        async { ctx.create_unified_test_router().oneshot(req).await.unwrap() }
    };

    // 正常激活路径（对照）：WaitVerified → confirm 302 → status=1 → 可登录。
    let code = trigger_and_read_code().await;
    let resp = confirm(code).await;
    assert_eq!(
        resp.status(),
        StatusCode::FOUND,
        "WaitVerified activation keeps working"
    );
    let (_, status): (String, i16) =
        sqlx::query_as("SELECT id::text, status FROM account WHERE realm_id = $1 AND email = $2")
            .bind(&ctx._realm_id)
            .bind(email)
            .fetch_one(&ctx._app_state.pool)
            .await
            .unwrap();
    assert_eq!(status, 1, "activation sets Normal");
    let resp = attempt_login(password).await;
    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "activated account can log in"
    );

    // 封禁（管理员动作等价：直接置 status=2），登录必须 Forbidden。
    sqlx::query(
        "UPDATE account SET status = 2, updated_at = NOW() WHERE realm_id = $1 AND email = $2",
    )
    .bind(&ctx._realm_id)
    .bind(email)
    .execute(&ctx._app_state.pool)
    .await
    .expect("account should be banned");
    let resp = attempt_login(password).await;
    assert_eq!(
        resp.status(),
        StatusCode::FORBIDDEN,
        "banned account cannot log in"
    );

    // 被封用户用自己邮箱触发确认信并点击 —— 修复后必须拒绝。
    let code = trigger_and_read_code().await;
    let resp = confirm(code).await;
    assert_ne!(
        resp.status(),
        StatusCode::FOUND,
        "the confirm link must not activate a banned account"
    );
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let (_, status): (String, i16) =
        sqlx::query_as("SELECT id::text, status FROM account WHERE realm_id = $1 AND email = $2")
            .bind(&ctx._realm_id)
            .bind(email)
            .fetch_one(&ctx._app_state.pool)
            .await
            .unwrap();
    assert_eq!(
        status, 2,
        "the banned status must survive the confirm attempt"
    );
    let resp = attempt_login(password).await;
    assert_eq!(
        resp.status(),
        StatusCode::FORBIDDEN,
        "login stays blocked after the refused confirm"
    );

    // Deleted（管理员置 3）同样不可被确认信复活。
    sqlx::query(
        "UPDATE account SET status = 3, updated_at = NOW() WHERE realm_id = $1 AND email = $2",
    )
    .bind(&ctx._realm_id)
    .bind(email)
    .execute(&ctx._app_state.pool)
    .await
    .expect("account should be marked deleted");
    let code = trigger_and_read_code().await;
    let resp = confirm(code).await;
    assert_eq!(
        resp.status(),
        StatusCode::BAD_REQUEST,
        "the confirm link must not resurrect a deleted account"
    );
    let (_, status): (String, i16) =
        sqlx::query_as("SELECT id::text, status FROM account WHERE realm_id = $1 AND email = $2")
            .bind(&ctx._realm_id)
            .bind(email)
            .fetch_one(&ctx._app_state.pool)
            .await
            .unwrap();
    assert_eq!(
        status, 3,
        "the deleted status must survive the confirm attempt"
    );

    // 清理。
    sqlx::query("DELETE FROM email_verification_code WHERE email = $1")
        .bind(email)
        .execute(&ctx._app_state.pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM account WHERE email = $1")
        .bind(email)
        .execute(&ctx._app_state.pool)
        .await
        .unwrap();
}

/// ============================================================================
/// User Story: 注册昵称落库
///
/// **场景描述**：
/// 注册接口的 `nickname` 字段必须写入用户的 profile 行——账户表没有昵称列，
/// profile 是 GET /api/user/profile 的数据源；跳过这次写入会静默丢失 UI 必填
/// 的昵称（历史上的 `username` 字段就是被这样丢弃的）。
///
/// **验收标准**：
/// - 携带 nickname 注册成功后，profile.nickname 与提交值一致
/// - 不带 nickname 的注册（SDK/程序化调用）依旧成功，且不产生 profile 行
/// - 超长 nickname（51 字符）被 400 拒绝
/// ============================================================================
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_user_register_persists_nickname(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    sqlx::query(
        "INSERT INTO realm_config (realm_id, config_type, config_key, config_value, enabled)
         VALUES ($1, 'registration', 'enabled', 'true', true)",
    )
    .bind(&ctx._realm_id)
    .execute(&ctx._app_state.pool)
    .await
    .unwrap();

    // --- 携带昵称注册 → profile 行写入提交值 ---
    let email_with_nickname = "nickname-persist@cas.com";
    let payload = json!({
        "clientId": ctx._client_id,
        "email": email_with_nickname,
        "nickname": "Nick Tester",
        "password": "password123",
        "turnstileToken": "dummy"
    });
    let request = Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/register", ctx._realm_id))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "3.3.3.4")
        .body(Body::from(payload.to_string()))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "registration must succeed"
    );

    let stored_nickname: Option<String> = sqlx::query_scalar(
        "SELECT p.nickname FROM profile p JOIN account a ON a.id = p.id WHERE a.email = $1",
    )
    .bind(email_with_nickname)
    .fetch_one(&ctx._app_state.pool)
    .await
    .unwrap();
    assert_eq!(
        stored_nickname.as_deref(),
        Some("Nick Tester"),
        "the registration nickname must land in the profile row"
    );

    // --- 不带昵称注册（程序化调用）→ 依旧成功，无 profile 行 ---
    let email_no_nickname = "no-nickname@cas.com";
    let payload = json!({
        "clientId": ctx._client_id,
        "email": email_no_nickname,
        "password": "password123",
        "turnstileToken": "dummy"
    });
    let request = Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/register", ctx._realm_id))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "3.3.3.5")
        .body(Body::from(payload.to_string()))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "registering without a nickname (programmatic callers) must stay allowed"
    );
    let user_id: uuid::Uuid = sqlx::query_scalar("SELECT id FROM account WHERE email = $1")
        .bind(email_no_nickname)
        .fetch_one(&ctx._app_state.pool)
        .await
        .unwrap();
    let profile_rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM profile WHERE id = $1")
        .bind(user_id)
        .fetch_one(&ctx._app_state.pool)
        .await
        .unwrap();
    assert_eq!(profile_rows, 0, "no nickname supplied → no profile row");

    // --- 超长昵称 → 400 校验拒绝 ---
    let email_long_nickname = "long-nickname@cas.com";
    let payload = json!({
        "clientId": ctx._client_id,
        "email": email_long_nickname,
        "nickname": "x".repeat(51),
        "password": "password123",
        "turnstileToken": "dummy"
    });
    let request = Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/register", ctx._realm_id))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "3.3.3.6")
        .body(Body::from(payload.to_string()))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(
        response.status(),
        StatusCode::BAD_REQUEST,
        "a 51-character nickname must fail validation"
    );

    for email in [email_with_nickname, email_no_nickname, email_long_nickname] {
        sqlx::query("DELETE FROM email_verification_code WHERE email = $1")
            .bind(email)
            .execute(&ctx._app_state.pool)
            .await
            .unwrap();
        sqlx::query("DELETE FROM account WHERE email = $1")
            .bind(email)
            .execute(&ctx._app_state.pool)
            .await
            .unwrap();
    }
}

/// Enable Realm registration for the test realm (idempotent).
async fn enable_registration(ctx: &TestContext) {
    sqlx::query(
        "INSERT INTO realm_config (realm_id, config_type, config_key, config_value, enabled)
         VALUES ($1, 'registration', 'enabled', 'true', true)
         ON CONFLICT (realm_id, config_type, config_key) DO UPDATE SET config_value = 'true', enabled = true",
    )
    .bind(&ctx._realm_id)
    .execute(&ctx._app_state.pool)
    .await
    .expect("failed to enable registration");
}

/// Enable the registration `block_disposable_domains` toggle so the bundled
/// disposable-domain list is enforced on the password-register path.
async fn enable_disposable_domain_block(ctx: &TestContext) {
    sqlx::query(
        "INSERT INTO realm_config (realm_id, config_type, config_key, config_value, enabled)
         VALUES ($1, 'registration', 'block_disposable_domains', 'true', true)
         ON CONFLICT (realm_id, config_type, config_key) DO UPDATE SET config_value = 'true', enabled = true",
    )
    .bind(&ctx._realm_id)
    .execute(&ctx._app_state.pool)
    .await
    .expect("failed to enable block_disposable_domains");
}

/// Build the register request shared by the block_disposable_domains
/// scenarios; `client_ip` varies per test so IP rate-limit state never
/// bleeds between scenarios.
fn register_request(ctx: &TestContext, email: &str, client_ip: &str) -> Request<Body> {
    let payload = json!({
        "clientId": ctx._client_id,
        "email": email,
        "password": "password123",
        "turnstileToken": "dummy"
    });
    Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/register", ctx._realm_id))
        .header("content-type", "application/json")
        .header("x-forwarded-for", client_ip)
        .body(Body::from(payload.to_string()))
        .unwrap()
}

/// Remove the account and any pending verification code for an email so
/// scenarios whose registration succeeds leave no rows behind.
async fn delete_registered_account(ctx: &TestContext, email: &str) {
    sqlx::query("DELETE FROM email_verification_code WHERE email = $1")
        .bind(email)
        .execute(&ctx._app_state.pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM account WHERE email = $1")
        .bind(email)
        .execute(&ctx._app_state.pool)
        .await
        .unwrap();
}

/// ============================================================================
/// User Story: block_disposable_domains 拦截一次性邮箱注册
///
/// **场景**：realm 开启 registration/block_disposable_domains 后，内置一次性
/// 域名列表中的邮箱（mailinator.com）注册被拒绝；响应复用域名拒绝契约
/// （400 + "Email domain is not allowed for registration"），不引入新错误码。
/// ============================================================================
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_register_disposable_domain_blocked_when_toggle_on(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    enable_registration(ctx).await;
    enable_disposable_domain_block(ctx).await;

    let response = app
        .oneshot(register_request(
            ctx,
            "blocked-user@mailinator.com",
            "3.3.4.1",
        ))
        .await
        .unwrap();
    assert_eq!(
        response.status(),
        StatusCode::BAD_REQUEST,
        "disposable-domain email must be rejected when the toggle is on"
    );
    let body: serde_json::Value = crate::tests::response_json(response).await;
    assert_eq!(
        response_message(&body),
        "Email domain is not allowed for registration",
        "must reuse the domain-rejection message, not a new error surface"
    );

    // 拦截意味着不能建号：mailbox 里不允许留下半成品账号。
    let account_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM account WHERE email = $1")
        .bind("blocked-user@mailinator.com")
        .fetch_one(&ctx._app_state.pool)
        .await
        .unwrap();
    assert_eq!(
        account_count, 0,
        "no account may be created for a blocked disposable email"
    );
}

/// ============================================================================
/// User Story: block_disposable_domains 开启时不误伤普通邮箱
///
/// **场景**：开关开启，普通域邮箱注册照常成功——拦截范围必须是列表精确
/// 匹配，不能变成一刀切。
/// ============================================================================
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_register_normal_domain_allowed_when_toggle_on(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    enable_registration(ctx).await;
    enable_disposable_domain_block(ctx).await;

    let email = "disposable-toggle-normal@cas.com";
    let response = app
        .oneshot(register_request(ctx, email, "3.3.4.2"))
        .await
        .unwrap();
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "ordinary domains must register normally while the toggle is on"
    );

    delete_registered_account(ctx, email).await;
}

/// ============================================================================
/// User Story: 未配置 block_disposable_domains 时行为零变化
///
/// **场景**：只开启注册、不配置拦截开关，一次性域名邮箱照常注册成功——
/// 现有部署升级后，只要管理员不主动开启开关，任何注册行为都不变。
/// ============================================================================
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_register_disposable_domain_allowed_when_toggle_absent(
    ctx: &mut TestContext,
) {
    let app = ctx.create_unified_test_router();

    enable_registration(ctx).await;

    let email = "disposable-default-off@10minutemail.com";
    let response = app
        .oneshot(register_request(ctx, email, "3.3.4.3"))
        .await
        .unwrap();
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "absent toggle must keep pre-feature behavior: disposable domains register freely"
    );

    delete_registered_account(ctx, email).await;
}
