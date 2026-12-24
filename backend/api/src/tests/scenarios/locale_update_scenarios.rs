use crate::tests::helpers::auth_helpers::obtain_reauth_token;
use crate::tests::helpers::email_config_helpers::{
    delete_email_config_direct, insert_unreachable_smtp_email_config_direct,
};
use crate::tests::helpers::test_setup_helpers::*;
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::json;
use test_context::test_context;
use tower::ServiceExt;

// US-I18N-004：已登录用户自服务更新 account.locale（邮件语言）。
// 缺口：US-EE-001 的 IS-NULL 守卫只在注册时刻固化一次 locale，之后无更新路径。

async fn account_locale(pool: &sqlx::PgPool, user_id: uuid::Uuid) -> Option<String> {
    sqlx::query_scalar::<_, Option<String>>("SELECT locale FROM account WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool)
        .await
        .unwrap()
        .flatten()
}

async fn put_my_locale(
    app: &axum::Router,
    token: Option<&str>,
    locale: &str,
) -> axum::response::Response {
    let mut builder = Request::builder()
        .method("PUT")
        .uri("/api/user/profile/locale")
        .header("content-type", "application/json");
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {}", token));
    }
    let req = builder
        .body(Body::from(json!({ "locale": locale }).to_string()))
        .unwrap();
    app.clone().oneshot(req).await.unwrap()
}

// US-I18N-004 场景1：写入持久化，且不是 write-once —— 显式更新覆盖旧值。
#[test_context(TestContext)]
#[tokio::test]
async fn test_us_i18n_004_scenario_1_update_my_locale_persists_and_overwrites(
    ctx: &mut TestContext,
) {
    let app = ctx.create_unified_test_router();

    // 密码登录签 CustomUserUi family：账号中心（第三方应用内）的普通用户走的
    // 就是这张脸，scope 集必须含 ProfileWriteLocale，否则终端用户没有任何
    // 途径更新自己的邮件语言。
    let (user_id, token) = create_user_and_login(ctx, "locale-self@cas.com", "password123").await;

    let resp = put_my_locale(&app, Some(&token), "zh-CN").await;
    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "self-service locale write must succeed on a password-login (CustomUserUi) session"
    );
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    assert_eq!(
        body["locale"], "zh-CN",
        "response must mirror the post-write locale"
    );
    assert_eq!(
        account_locale(&ctx._app_state.pool, user_id).await,
        Some("zh-CN".to_string()),
        "PUT must persist to account.locale"
    );

    let resp = put_my_locale(&app, Some(&token), "en").await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        account_locale(&ctx._app_state.pool, user_id).await,
        Some("en".to_string()),
        "an explicit update must overwrite the previously stored locale"
    );

    // 前端在每次登录/会话恢复都会重放当前界面语言（US-I18N-004 收敛语义）。
    // 同值重放必须幂等：仍 200 且响应镜像存储值，但不再写库、不再记审计——
    // 否则 audit_events 按页面加载数增长，而非按真实偏好变更次数增长。
    use crate::tests::helpers::user_attribute_helpers::count_audit_actions;
    let audits_before = count_audit_actions(ctx, "user.update").await;
    let resp = put_my_locale(&app, Some(&token), "en").await;
    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "re-syncing the already-stored locale must stay a success"
    );
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    assert_eq!(
        body["locale"], "en",
        "response must mirror the stored locale"
    );
    assert_eq!(
        count_audit_actions(ctx, "user.update").await,
        audits_before,
        "a same-value locale write must not append an audit row"
    );
    assert_eq!(
        account_locale(&ctx._app_state.pool, user_id).await,
        Some("en".to_string()),
        "same-value re-sync must leave the stored locale untouched"
    );
}

// US-I18N-004 场景2：鉴权与输入校验双闸 —— 垃圾 tag 会原样进入
// "{邮件类型}:{locale}" 模板/缓存键，必须在入口拒绝而非渲染时兜底。
#[test_context(TestContext)]
#[tokio::test]
async fn test_us_i18n_004_scenario_2_rejects_anonymous_and_malformed_locale(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let (user_id, token) = create_user_and_login(ctx, "locale-guard@cas.com", "password123").await;

    let resp = put_my_locale(&app, None, "zh-CN").await;
    assert_eq!(
        resp.status(),
        StatusCode::UNAUTHORIZED,
        "anonymous write must not pass"
    );

    // 空白串长度 3 骗过 wire 长度校验，trim 后为空 → 手动门 400。
    let resp = put_my_locale(&app, Some(&token), "   ").await;
    assert_eq!(
        resp.status(),
        StatusCode::BAD_REQUEST,
        "blank-after-trim must be rejected by the manual gate"
    );
    let resp = put_my_locale(&app, Some(&token), "x1!").await;
    assert_eq!(
        resp.status(),
        StatusCode::BAD_REQUEST,
        "non-tag characters must be rejected"
    );
    // 过短/过长由 wire validator 拦截（axum_valid 在本 crate 配置下同样答 400）。
    let resp = put_my_locale(&app, Some(&token), "x").await;
    assert_eq!(
        resp.status(),
        StatusCode::BAD_REQUEST,
        "1-char tag fails the wire length validator"
    );
    let resp = put_my_locale(&app, Some(&token), &"z".repeat(40)).await;
    assert_eq!(
        resp.status(),
        StatusCode::BAD_REQUEST,
        "40-char tag fails the wire length validator"
    );

    assert_eq!(
        account_locale(&ctx._app_state.pool, user_id).await,
        None,
        "rejected writes must leave the column NULL"
    );
}

// US-I18N-004 场景3：存储值优先于请求头 —— 自服务写入后，邮件语言跟随账户值
// 而非当前请求的 Accept-Language。这是本端点存在的 WHY：若邮件永远跟随
// 请求头，存列就没有意义（Firebase 式不持久化根本不需要这列）。
#[test_context(TestContext)]
#[tokio::test]
async fn test_us_i18n_004_scenario_3_stored_locale_overrides_request_header_for_email(
    ctx: &mut TestContext,
) {
    let app = ctx.create_unified_test_router();
    let realm_id = ctx._realm_id.clone();

    let (user_id, _pw_token) =
        create_user_and_login(ctx, "locale-wins@cas.com", "password123").await;
    let token = crate::tests::helpers::auth_helpers::mint_first_party_session(ctx, user_id).await;

    let resp = put_my_locale(&app, Some(&token), "zh-CN").await;
    assert_eq!(resp.status(), StatusCode::OK);

    insert_unreachable_smtp_email_config_direct(&ctx._app_state.pool, &realm_id).await;
    let reauth_token = obtain_reauth_token(ctx, &token, "change_email", "password123").await;
    let req = Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/change_email/request", realm_id))
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {}", token))
        .header("accept-language", "en-US")
        .body(Body::from(
            json!({ "newEmail": "locale-header@cas.com", "reauthToken": reauth_token }).to_string(),
        ))
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::INTERNAL_SERVER_ERROR,
        "unreachable SMTP relay fails the send after the code is persisted"
    );

    let code = crate::tests::helpers::otp_helpers::read_email_code_debug_echo(
        &ctx._app_state,
        &realm_id,
        "change_email",
        "locale-header@cas.com",
    )
    .await
    .expect("issued change-email code must be mirrored in the non-production debug echo");

    let cache_key = format!(
        "change_email_locale:{}",
        herald_api_base::application::http::auth::util::hash_otp_code(&code)
    );
    let cached: Option<String> = ctx._app_state.cache.get(&cache_key).await.unwrap();
    assert_eq!(
        cached.as_deref(),
        Some("zh-CN"),
        "stored account.locale must win over the en-US request header — otherwise \
         the self-service write would have no observable effect on emails"
    );

    delete_email_config_direct(&ctx._app_state.pool, &realm_id).await;
}
