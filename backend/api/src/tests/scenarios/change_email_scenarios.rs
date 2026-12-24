use crate::tests::helpers::auth_helpers::obtain_reauth_token;
use crate::tests::helpers::email_config_helpers::{
    delete_email_config_direct, insert_unreachable_smtp_email_config_direct,
};
use crate::tests::helpers::test_setup_helpers::*;
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::response::Response;
use serde_json::json;
use test_context::test_context;
use tower::ServiceExt;

// US-RU-016 场景2/3/4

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

#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_change_email_request_rejected_without_email_config(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let realm_id = ctx._realm_id.clone();

    let email = "changeme@cas.com";
    let password = "password123";
    let (user_id, _token) = create_user_and_login(ctx, email, password).await;

    // 双轨凭证类：密码登录签 CustomUserUi family（不含 ChangeEmail scope），
    // 改邮箱需要 FirstParty 会话（生产路径为直登/换客户端入口）。
    let token = crate::tests::helpers::auth_helpers::mint_first_party_session(ctx, user_id).await;

    // 未配置邮件通道必须明确拒绝，而非静默跳过发送返回假成功让用户死等永不到达的邮件。
    delete_email_config_direct(&ctx._app_state.pool, &realm_id).await;

    let reauth_token = obtain_reauth_token(ctx, &token, "change_email", password).await;

    let request_resp =
        post_change_email_request(&app, &realm_id, &token, "newemail@cas.com", &reauth_token).await;
    assert_eq!(
        request_resp.status(),
        StatusCode::BAD_REQUEST,
        "request must be rejected when the realm has no email channel"
    );
    let body: serde_json::Value = crate::tests::response_json(request_resp).await;
    assert!(
        body["message"]
            .as_str()
            .unwrap_or("")
            .contains("Email is not configured for this realm"),
        "error message should mention the missing email channel, got: {:?}",
        body
    );

    assert_eq!(
        change_email_code_count(&ctx._app_state.pool, &realm_id).await,
        0,
        "no change_email code may be issued on rejection"
    );

    // 门控必须在消耗一次性 reauth 票据之前拒绝（若先烧票，同票据重发会 401 而到不了发送步骤）。
    // 配置不可达本地 SMTP 后重发如实 500（wire 上统一脱敏为 Internal server error），码已先行落库。
    insert_unreachable_smtp_email_config_direct(&ctx._app_state.pool, &realm_id).await;
    let probe_resp =
        post_change_email_request(&app, &realm_id, &token, "newemail@cas.com", &reauth_token).await;
    assert_eq!(
        probe_resp.status(),
        StatusCode::INTERNAL_SERVER_ERROR,
        "probe must reach the send step: 401 would mean the gated 400 burned the \
         reauth ticket, 409 a ticket-consumption conflict; the unreachable local \
         SMTP relay makes the send itself fail honestly and offline"
    );

    assert_eq!(
        change_email_code_count(&ctx._app_state.pool, &realm_id).await,
        1,
        "the code must be persisted before the send attempt"
    );

    delete_email_config_direct(&ctx._app_state.pool, &realm_id).await;
}

#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_change_email_confirm_requires_same_authenticated_user(
    ctx: &mut TestContext,
) {
    let app = ctx.create_unified_test_router();
    let realm_id = ctx._realm_id.clone();

    let (user_a_id, _pw_token_a) =
        create_user_and_login(ctx, "change-owner@cas.com", "password123").await;
    let (_user_b_id, _pw_token_b) =
        create_user_and_login(ctx, "change-attacker@cas.com", "password123").await;

    // request/confirm 都要求 FirstParty 会话；密码登录的 CustomUserUi family 不含 ChangeEmail scope。
    let token_a =
        crate::tests::helpers::auth_helpers::mint_first_party_session(ctx, user_a_id).await;
    // 403 必须来自 confirm 的 same-authenticated-user 校验而非 token scope（攻击者同样持 FirstParty 会话）。
    let token_b =
        crate::tests::helpers::auth_helpers::mint_first_party_session(ctx, _user_b_id).await;

    // 码必须来自真实 request 路径（库里只存摘要，从非生产 debug echo 取出），使 generate→parse 耦合始终被执行。
    // 取码后删除邮件配置：钉住无通道时旧邮箱通知静默跳过、不回滚、不 5xx 的尽力送达语义。
    insert_unreachable_smtp_email_config_direct(&ctx._app_state.pool, &realm_id).await;
    let reauth_token = obtain_reauth_token(ctx, &token_a, "change_email", "password123").await;
    let request_resp = post_change_email_request(
        &app,
        &realm_id,
        &token_a,
        "owner-new@cas.com",
        &reauth_token,
    )
    .await;
    assert_eq!(
        request_resp.status(),
        StatusCode::INTERNAL_SERVER_ERROR,
        "the unreachable relay makes the send fail after the code is persisted"
    );

    let change_code = crate::tests::helpers::otp_helpers::read_email_code_debug_echo(
        &ctx._app_state,
        &realm_id,
        "change_email",
        "owner-new@cas.com",
    )
    .await
    .expect("the issued change-email code must be mirrored in the non-production debug echo");
    assert!(
        change_code.contains(&user_a_id.to_string()),
        "the issued code must embed the requesting user (got: {change_code})"
    );

    delete_email_config_direct(&ctx._app_state.pool, &realm_id).await;

    let attacker_confirm_resp =
        get_change_email_confirm(&app, &realm_id, &token_b, &change_code).await;
    assert_eq!(attacker_confirm_resp.status(), StatusCode::FORBIDDEN);

    let owner_confirm_resp =
        get_change_email_confirm(&app, &realm_id, &token_a, &change_code).await;
    assert_eq!(owner_confirm_resp.status(), StatusCode::OK);

    assert_eq!(
        account_email(&ctx._app_state.pool, user_a_id).await,
        "owner-new@cas.com"
    );
}

async fn post_change_email_request(
    app: &axum::Router,
    realm_id: &str,
    token: &str,
    new_email: &str,
    reauth_token: &str,
) -> Response {
    let req = Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/change_email/request", realm_id))
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {}", token))
        .body(Body::from(
            json!({ "newEmail": new_email, "reauthToken": reauth_token }).to_string(),
        ))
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

/// Issues a change-email request through a failing relay (reaches send step: 500, code persisted) and extracts the raw code from the non-production debug echo (DB stores only the digest).
async fn issue_code_via_failing_send(
    ctx: &TestContext,
    app: &axum::Router,
    realm_id: &str,
    token: &str,
    new_email: &str,
) -> String {
    let reauth_token = obtain_reauth_token(ctx, token, "change_email", "password123").await;
    let resp = post_change_email_request(app, realm_id, token, new_email, &reauth_token).await;
    assert_eq!(
        resp.status(),
        StatusCode::INTERNAL_SERVER_ERROR,
        "the unreachable relay makes the send fail after the code is persisted"
    );
    crate::tests::helpers::otp_helpers::read_email_code_debug_echo(
        &ctx._app_state,
        realm_id,
        "change_email",
        new_email,
    )
    .await
    .expect("the issued change-email code must be mirrored in the non-production debug echo")
}

// US-RU-016 场景2
// 重复发起以最新确认链接为准（newest-wins）：旧链接若在 TTL 内仍可用，读到旧邮件的人可完成非最新请求的邮箱接管；实现是 delete-then-insert。
#[test_context(TestContext)]
#[tokio::test]
async fn test_us_ru_016_scenario_2_resend_invalidates_previous_change_code(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let realm_id = ctx._realm_id.clone();

    let (user_id, _pw_token) =
        create_user_and_login(ctx, "newest-owner@cas.com", "password123").await;
    let token = crate::tests::helpers::auth_helpers::mint_first_party_session(ctx, user_id).await;

    // 不可达 SMTP（127.0.0.1:9）：request 到发送步骤即 500，但码已先行落库（签发/作废语义不依赖邮件发出）。
    insert_unreachable_smtp_email_config_direct(&ctx._app_state.pool, &realm_id).await;

    let new_email = "newest-new@cas.com";

    let first_code = issue_code_via_failing_send(ctx, &app, &realm_id, &token, new_email).await;
    let second_code = issue_code_via_failing_send(ctx, &app, &realm_id, &token, new_email).await;
    assert_eq!(
        change_email_code_count(&ctx._app_state.pool, &realm_id).await,
        1,
        "resend must delete the previous code row (newest-wins)"
    );
    assert_ne!(
        first_code, second_code,
        "the surviving row must be the newly issued code"
    );

    delete_email_config_direct(&ctx._app_state.pool, &realm_id).await;

    let old_link_resp = get_change_email_confirm(&app, &realm_id, &token, &first_code).await;
    assert_eq!(
        old_link_resp.status(),
        StatusCode::BAD_REQUEST,
        "the previous confirmation link must be dead after a resend"
    );
    let body: serde_json::Value = crate::tests::response_json(old_link_resp).await;
    assert_eq!(body["message"], "change code not found");
    assert_eq!(
        account_email(&ctx._app_state.pool, user_id).await,
        "newest-owner@cas.com",
        "a dead link must not touch the account email"
    );

    let latest_link_resp = get_change_email_confirm(&app, &realm_id, &token, &second_code).await;
    assert_eq!(
        latest_link_resp.status(),
        StatusCode::OK,
        "the newest confirmation link must complete the change"
    );
    assert_eq!(
        account_email(&ctx._app_state.pool, user_id).await,
        new_email
    );
}

// US-RU-016 场景3
// created_at 回拨至 TTL(1800s) 外后提交正确码 → 400 且行不被删除（TTL 拒绝不是消费，区别于消费路径的 DELETE）。
#[test_context(TestContext)]
#[tokio::test]
async fn test_us_ru_016_scenario_3_expired_change_code_rejected(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let realm_id = ctx._realm_id.clone();

    let (user_id, _pw_token) = create_user_and_login(ctx, "ttl-owner@cas.com", "password123").await;
    let token = crate::tests::helpers::auth_helpers::mint_first_party_session(ctx, user_id).await;

    insert_unreachable_smtp_email_config_direct(&ctx._app_state.pool, &realm_id).await;

    let new_email = "ttl-new@cas.com";
    let code = issue_code_via_failing_send(ctx, &app, &realm_id, &token, new_email).await;

    delete_email_config_direct(&ctx._app_state.pool, &realm_id).await;

    // 1801s = EMAIL_VERIFICATION_CODE_TTL_SECONDS (1800) + 1: the row falls outside the confirm lookup's created_at cutoff.
    sqlx::query(
        "UPDATE email_verification_code SET created_at = NOW() - INTERVAL '1801 seconds'
         WHERE realm_id = $1 AND email = $2 AND type = 'change_email'",
    )
    .bind(&realm_id)
    .bind(new_email)
    .execute(&ctx._app_state.pool)
    .await
    .expect("failed to age the change-email code row");

    let confirm_resp = get_change_email_confirm(&app, &realm_id, &token, &code).await;
    assert_eq!(
        confirm_resp.status(),
        StatusCode::BAD_REQUEST,
        "an expired confirmation link must not complete the change"
    );
    let body: serde_json::Value = crate::tests::response_json(confirm_resp).await;
    assert_eq!(body["message"], "change code not found");

    assert_eq!(
        account_email(&ctx._app_state.pool, user_id).await,
        "ttl-owner@cas.com"
    );

    assert_eq!(
        change_email_code_count(&ctx._app_state.pool, &realm_id).await,
        1,
        "TTL rejection must not consume (delete) the code row"
    );
}

// US-RU-016 场景4
// 409 来自 account(realm_id,email) 唯一索引（23505）；放任穿透会造成同 Realm 双同邮箱账户、登录身份二义。码行不消费（保留重试能力）。
#[test_context(TestContext)]
#[tokio::test]
async fn test_us_ru_016_scenario_4_confirm_conflict_email_in_use_returns_409(
    ctx: &mut TestContext,
) {
    let app = ctx.create_unified_test_router();
    let realm_id = ctx._realm_id.clone();

    let (user_b_id, _pw_token_b) =
        create_user_and_login(ctx, "conflict-taken@cas.com", "password123").await;
    let (user_a_id, _pw_token_a) =
        create_user_and_login(ctx, "conflict-owner@cas.com", "password123").await;
    let token_a =
        crate::tests::helpers::auth_helpers::mint_first_party_session(ctx, user_a_id).await;

    insert_unreachable_smtp_email_config_direct(&ctx._app_state.pool, &realm_id).await;

    let new_email = "conflict-taken@cas.com";
    let code = issue_code_via_failing_send(ctx, &app, &realm_id, &token_a, new_email).await;

    delete_email_config_direct(&ctx._app_state.pool, &realm_id).await;

    let confirm_resp = get_change_email_confirm(&app, &realm_id, &token_a, &code).await;
    assert_eq!(
        confirm_resp.status(),
        StatusCode::CONFLICT,
        "confirming onto a same-realm occupied mailbox must be a 409 conflict"
    );
    let body: serde_json::Value = crate::tests::response_json(confirm_resp).await;
    assert_eq!(body["message"], "email already in use");

    assert_eq!(
        account_email(&ctx._app_state.pool, user_a_id).await,
        "conflict-owner@cas.com",
        "the requester keeps their mailbox"
    );
    assert_eq!(
        account_email(&ctx._app_state.pool, user_b_id).await,
        "conflict-taken@cas.com",
        "the incumbent keeps their mailbox"
    );

    assert_eq!(
        change_email_code_count(&ctx._app_state.pool, &realm_id).await,
        1,
        "a rejected confirm must not consume the code row"
    );
}

// US-EE-001 场景 5: 换绑语言经 state.cache 传递并在确认后清理，无缓存时回退 en。
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_change_email_caches_normalized_locale_across_request_and_confirm(
    ctx: &mut TestContext,
) {
    let app = ctx.create_unified_test_router();
    let realm_id = ctx._realm_id.clone();

    let (user_id, _pw_token) =
        create_user_and_login(ctx, "locale-owner@cas.com", "password123").await;
    let token = crate::tests::helpers::auth_helpers::mint_first_party_session(ctx, user_id).await;

    insert_unreachable_smtp_email_config_direct(&ctx._app_state.pool, &realm_id).await;
    let reauth_token = obtain_reauth_token(ctx, &token, "change_email", "password123").await;

    let req = Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/change_email/request", realm_id))
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {}", token))
        .header("accept-language", "zh-Hans,en;q=0.8")
        .body(Body::from(
            json!({ "newEmail": "locale-new@cas.com", "reauthToken": reauth_token }).to_string(),
        ))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::INTERNAL_SERVER_ERROR);

    let code = crate::tests::helpers::otp_helpers::read_email_code_debug_echo(
        &ctx._app_state,
        &realm_id,
        "change_email",
        "locale-new@cas.com",
    )
    .await
    .expect("issued change-email code must exist in debug echo");

    let cache_key = format!(
        "change_email_locale:{}",
        herald_api_base::application::http::auth::util::hash_otp_code(&code)
    );
    let cached: Option<String> = ctx._app_state.cache.get(&cache_key).await.unwrap();
    assert_eq!(
        cached.as_deref(),
        Some("zh-CN"),
        "normalized locale from request Accept-Language must be cached before confirm"
    );

    delete_email_config_direct(&ctx._app_state.pool, &realm_id).await;
    let confirm_req = Request::builder()
        .method("GET")
        .uri(format!(
            "/api/auth/{}/change_email/confirm/{}",
            realm_id, code
        ))
        .header("authorization", format!("Bearer {}", token))
        .header("accept-language", "en-US")
        .body(Body::empty())
        .unwrap();
    let confirm_resp = app.clone().oneshot(confirm_req).await.unwrap();
    assert_eq!(confirm_resp.status(), StatusCode::OK);
    assert_eq!(
        account_email(&ctx._app_state.pool, user_id).await,
        "locale-new@cas.com"
    );

    let cached_after: Option<String> = ctx._app_state.cache.get(&cache_key).await.unwrap();
    assert!(
        cached_after.is_none(),
        "confirm must clean up the change_email_locale cache key"
    );
}
