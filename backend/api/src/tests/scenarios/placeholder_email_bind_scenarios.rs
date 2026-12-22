use crate::tests::helpers::email_config_helpers::{
    delete_email_config_direct, insert_unreachable_smtp_email_config_direct,
};
use crate::tests::helpers::test_setup_helpers::*;
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::response::Response;
use herald_core::domain::authentication::BrowserTokenService;
use herald_core::domain::security_constants::PLACEHOLDER_EMAIL_BIND_SESSION_MAX_AGE_SECONDS;
use herald_core::infrastructure::authentication::RedisBrowserTokenService;
use redis::AsyncCommands;
use serde_json::json;
use test_context::test_context;
use tower::ServiceExt;

// User Stories: US-RU-016（场景 9/10：占位邮箱账户绑定首个真实邮箱）
//
// 占位邮箱（*.placeholder）账号补全真实邮箱
//
// 第三方登录未返回邮箱时账号以确定性占位邮箱创建（无密码/无 TOTP/无 Passkey，
// reauth 因子为空），因此 change_email::request 为这类账号开放"免 reauth、
// 以新鲜登录会话为补偿控制"的绑定路径。本文件钉住该放宽的边界：
//
// - 场景 1：新鲜会话（家族登录时间 ≤ 15 分钟）可免 reauth 发起绑定并完成确认；
// - 场景 2：会话过期（家族登录时间 > 15 分钟）必须 401 session_stale 拒绝，
//   且不签发任何确认码 —— 长寿命/被盗会话不能悄然挂接自己控制的邮箱；
// - 场景 3：真实邮箱账号不因该放宽受益 —— 缺 reauth_token 仍 400；
// - 场景 4：新邮箱本身是占位邮箱 → 400（绑定是为了替换占位邮箱，不是再造一个）。

async fn change_email_code_count(pool: &sqlx::PgPool, realm_id: &str) -> i64 {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM email_verification_code WHERE realm_id = $1 AND type = 'change_email'",
    )
    .bind(realm_id)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn account_email(pool: &sqlx::PgPool, user_id: uuid::Uuid) -> String {
    sqlx::query_scalar("SELECT email FROM account WHERE id = $1")
        .bind(user_id)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// `reauth_token` 为 `None` 时请求体完全省略该字段 —— 正是占位账号的发送形态。
async fn post_bind_email_request(
    app: &axum::Router,
    realm_id: &str,
    token: &str,
    new_email: &str,
    reauth_token: Option<&str>,
) -> Response {
    let body = match reauth_token {
        Some(reauth_token) => json!({ "newEmail": new_email, "reauthToken": reauth_token }),
        None => json!({ "newEmail": new_email }),
    };
    let req = Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/change_email/request", realm_id))
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {}", token))
        .body(Body::from(body.to_string()))
        .unwrap();
    app.clone().oneshot(req).await.unwrap()
}

async fn get_change_email_confirm(
    app: &axum::Router,
    realm_id: &str,
    token: &str,
    code: &str,
) -> Response {
    let req = Request::builder()
        .method("GET")
        .uri(format!(
            "/api/auth/{}/change_email/confirm/{}",
            realm_id, code
        ))
        .header("authorization", format!("Bearer {}", token))
        .body(Body::empty())
        .unwrap();
    app.clone().oneshot(req).await.unwrap()
}

/// 把该用户所有 browser family 的会话元数据 created_at 回拨 age_seconds，
/// 模拟"登录发生在阈值之外"。直接改写 bt:meta:{familyId}（与生产键名机械
/// 同步，手法同 otp_helpers 的键推导）；无 meta 的旧家族本来就是"年龄未知，
/// 按不新鲜处理"，无需回拨。
async fn age_out_user_sessions(ctx: &TestContext, user_id: uuid::Uuid, age_seconds: i64) {
    let service = RedisBrowserTokenService::new(ctx._app_state.redis_manager.clone());
    let sessions = service
        .list_user_sessions(&user_id.to_string())
        .await
        .expect("failed to list user sessions");
    assert!(
        !sessions.is_empty(),
        "fixture must have at least one browser family to age out"
    );
    let aged_ts = chrono::Utc::now().timestamp() - age_seconds;
    let mut conn = ctx
        ._app_state
        .redis_manager
        .get()
        .await
        .expect("failed to get Redis connection");
    for session in sessions {
        let key = format!("bt:meta:{}", session.family_id);
        let raw: Option<String> = conn.get(&key).await.unwrap();
        if let Some(raw) = raw {
            let mut meta: serde_json::Value = serde_json::from_str(&raw).unwrap();
            meta["created_at"] = serde_json::json!(aged_ts);
            let _: () = conn
                .set_ex(key, serde_json::to_string(&meta).unwrap(), 3600)
                .await
                .unwrap();
        }
    }
}

// 场景 1 —— 新鲜会话免 reauth 绑定 + 确认落库 + 审计标注
//
// WHY：占位账号没有任何 reauth 因子，若不放宽将永远无法绑定真实邮箱；
// 放宽必须留下可区分的审计痕迹（method=bind_email, from_placeholder），
// 否则"未出示第二因子就挂接邮箱"在审计上与普通改邮箱不可区分。
#[test_context(TestContext)]
#[tokio::test]
async fn test_placeholder_account_binds_real_email_without_reauth_on_fresh_session(
    ctx: &mut TestContext,
) {
    let app = ctx.create_unified_test_router();
    let realm_id = ctx._realm_id.clone();

    // OAuth-only 账号的占位邮箱形态；密码只是建号 fixture，绑定路径不读它。
    let (user_id, _pw_token) =
        create_user_and_login(ctx, "native-sub@apple.placeholder", "password123").await;
    // ChangeEmail 是 FirstParty-only scope，绑定走 FirstParty 会话；
    // 刚铸造的家族 created_at=now，天然"新鲜"。
    let token = crate::tests::helpers::auth_helpers::mint_first_party_session(ctx, user_id).await;

    // 不可达 SMTP（127.0.0.1:9）：request 走到发送步骤即 500，但码已先行
    // 落库 —— 证明请求穿过了免 reauth 门并到达发送（同 change_email 手法）。
    insert_unreachable_smtp_email_config_direct(&ctx._app_state.pool, &realm_id).await;

    let request_resp =
        post_bind_email_request(&app, &realm_id, &token, "real-mailbox@cas.com", None).await;
    assert_eq!(
        request_resp.status(),
        StatusCode::INTERNAL_SERVER_ERROR,
        "the unreachable relay makes the send fail after the gate passed and the code persisted"
    );
    assert_eq!(
        change_email_code_count(&ctx._app_state.pool, &realm_id).await,
        1,
        "the bind code must be persisted before the send attempt"
    );

    // 审计必须能把这次"无第二因子挂接"与普通改邮箱区分开。
    let audit_method: Option<String> = sqlx::query_scalar(
        "SELECT details->>'method' FROM audit_events
         WHERE realm_id = $1 AND actor_id = $2 AND action = 'user.update'
         ORDER BY created_at DESC LIMIT 1",
    )
    .bind(&realm_id)
    .bind(user_id.to_string())
    .fetch_one(&ctx._app_state.pool)
    .await
    .unwrap();
    assert_eq!(
        audit_method.as_deref(),
        Some("bind_email"),
        "the reauth-exempt bind must be audited with method=bind_email"
    );

    let code = crate::tests::helpers::otp_helpers::read_email_code_debug_echo(
        &ctx._app_state,
        &realm_id,
        "change_email",
        "real-mailbox@cas.com",
    )
    .await
    .expect("the issued bind code must be mirrored in the non-production debug echo");

    // 删除邮件通道后确认仍须 200： displaced 地址是占位邮箱，本就不发通知，
    // 通道缺失更不能影响已提交的变更（尽力通知语义的占位分支）。
    delete_email_config_direct(&ctx._app_state.pool, &realm_id).await;

    let confirm_resp = get_change_email_confirm(&app, &realm_id, &token, &code).await;
    assert_eq!(confirm_resp.status(), StatusCode::OK);

    assert_eq!(
        account_email(&ctx._app_state.pool, user_id).await,
        "real-mailbox@cas.com",
        "confirm must replace the placeholder with the bound real mailbox"
    );
}

// 场景 2 —— 会话过期（家族登录时间超过阈值）拒绝
//
// WHY：家族登录时间（而非刷新轮换出的访问令牌年龄）是唯一的"用户刚在
// 提供方重新认证过"信号 —— refresh 轮换能让长寿命会话永远持有年轻令牌。
// 过期会话必须拿到可编程识别的 401 session_stale（前端据此引导重新登录），
// 且不签发确认码。
#[test_context(TestContext)]
#[tokio::test]
async fn test_placeholder_bind_rejected_when_login_session_is_stale(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let realm_id = ctx._realm_id.clone();

    let (user_id, _pw_token) =
        create_user_and_login(ctx, "stale-sub@apple.placeholder", "password123").await;
    let token = crate::tests::helpers::auth_helpers::mint_first_party_session(ctx, user_id).await;

    age_out_user_sessions(
        ctx,
        user_id,
        PLACEHOLDER_EMAIL_BIND_SESSION_MAX_AGE_SECONDS + 1,
    )
    .await;

    insert_unreachable_smtp_email_config_direct(&ctx._app_state.pool, &realm_id).await;

    let resp = post_bind_email_request(&app, &realm_id, &token, "stale-new@cas.com", None).await;
    assert_eq!(
        resp.status(),
        StatusCode::UNAUTHORIZED,
        "a session older than the freshness window must not bind without re-login"
    );
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    assert_eq!(
        body["code"], "session_stale",
        "the frontend needs a machine-readable code to route the user to re-login"
    );

    assert_eq!(
        change_email_code_count(&ctx._app_state.pool, &realm_id).await,
        0,
        "a stale-session rejection must not issue any confirmation code"
    );
}

// 场景 3 —— 真实邮箱账号不因放宽受益：缺 reauth_token 仍 400
//
// WHY：放宽只针对"从未拥有真实邮箱"的占位账号。真实邮箱账号的改邮箱
// 维持原有 reauth 强校验 —— 否则任何拿到普通会话的攻击者都能换邮箱。
#[test_context(TestContext)]
#[tokio::test]
async fn test_real_email_account_without_reauth_token_is_rejected(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let realm_id = ctx._realm_id.clone();

    let (user_id, _pw_token) = create_user_and_login(ctx, "has-real@cas.com", "password123").await;
    let token = crate::tests::helpers::auth_helpers::mint_first_party_session(ctx, user_id).await;

    insert_unreachable_smtp_email_config_direct(&ctx._app_state.pool, &realm_id).await;

    let resp = post_bind_email_request(&app, &realm_id, &token, "other@cas.com", None).await;
    assert_eq!(
        resp.status(),
        StatusCode::BAD_REQUEST,
        "a real-mailbox account must still present a reauth ticket"
    );
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    assert!(
        body["message"]
            .as_str()
            .unwrap_or("")
            .contains("reauth_token is required"),
        "error should name the missing ticket, got: {:?}",
        body
    );

    assert_eq!(
        change_email_code_count(&ctx._app_state.pool, &realm_id).await,
        0
    );
}

// 场景 4 —— 新邮箱本身是占位邮箱 → 400
//
// WHY：绑定流程的目的就是消除占位邮箱；接受占位目标会原地再造同一状态
// （且占位地址不可投递，确认邮件永远到不了）。
#[test_context(TestContext)]
#[tokio::test]
async fn test_bind_rejects_placeholder_new_email(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let realm_id = ctx._realm_id.clone();

    let (user_id, _pw_token) =
        create_user_and_login(ctx, "target-sub@apple.placeholder", "password123").await;
    let token = crate::tests::helpers::auth_helpers::mint_first_party_session(ctx, user_id).await;

    insert_unreachable_smtp_email_config_direct(&ctx._app_state.pool, &realm_id).await;

    let resp = post_bind_email_request(
        &app,
        &realm_id,
        &token,
        "someone-else@wechat.placeholder",
        None,
    )
    .await;
    assert_eq!(
        resp.status(),
        StatusCode::BAD_REQUEST,
        "a placeholder target address must be rejected"
    );
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    assert!(
        body["message"]
            .as_str()
            .unwrap_or("")
            .contains("New email must be a real address"),
        "error should name the placeholder-target rejection, got: {:?}",
        body
    );

    assert_eq!(
        change_email_code_count(&ctx._app_state.pool, &realm_id).await,
        0
    );
}
