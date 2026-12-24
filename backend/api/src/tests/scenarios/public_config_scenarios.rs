use crate::application::http::public_config::PublicConfigResponse;
use crate::tests::helpers::email_config_helpers::{
    delete_email_config_direct, insert_resend_email_config_direct,
};
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use axum::{
    body::Body,
    http::{Method, Request, StatusCode},
};
use serde_json::json;
use test_context::test_context;
use tower::ServiceExt;

async fn upsert_public_realm_config(
    ctx: &TestContext,
    realm_id: &str,
    config_type: &str,
    config_key: &str,
    config_value: &str,
) {
    sqlx::query(
        "INSERT INTO realm_config (realm_id, config_type, config_key, config_value, enabled)
         VALUES ($1, $2, $3, $4, true)
         ON CONFLICT (realm_id, config_type, config_key) DO UPDATE
         SET config_value = EXCLUDED.config_value, enabled = EXCLUDED.enabled",
    )
    .bind(realm_id)
    .bind(config_type)
    .bind(config_key)
    .bind(config_value)
    .execute(&ctx._app_state.pool)
    .await
    .unwrap();
}

async fn get_public_config(
    ctx: &TestContext,
    realm_id: &str,
) -> (StatusCode, serde_json::Value, PublicConfigResponse) {
    let app = ctx.create_unified_test_router();
    let request = Request::builder()
        .uri(format!("/api/public-config/{}", realm_id))
        .method(Method::GET)
        .body(Body::empty())
        .unwrap();

    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let response_value: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let response_json: PublicConfigResponse =
        serde_json::from_value(response_value.clone()).unwrap();

    (status, response_value, response_json)
}

fn assert_empty_white_label(response: &PublicConfigResponse) {
    assert!(response.white_label.logo_url.is_none());
    assert!(response.white_label.accent_color.is_none());
    assert!(response.white_label.background.is_none());
    assert!(response.white_label.footer_text.is_none());
    assert!(response.white_label.login_title.is_none());
    assert!(response.white_label.login_subtitle.is_none());
    assert!(response.white_label.register_title.is_none());
    assert!(response.white_label.register_subtitle.is_none());
}

#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_public_config_registration_enabled_no_oauth(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();

    sqlx::query(
        "INSERT INTO realm_config (realm_id, config_type, config_key, config_value, enabled)
         VALUES ($1, 'registration', 'enabled', 'true', true)
         ON CONFLICT (realm_id, config_type, config_key) DO UPDATE
         SET config_value = EXCLUDED.config_value, enabled = EXCLUDED.enabled",
    )
    .bind(&realm_id)
    .execute(&ctx._app_state.pool)
    .await
    .unwrap();

    let app = ctx.create_unified_test_router();

    let request = Request::builder()
        .uri(format!("/api/public-config/{}", realm_id))
        .method(Method::GET)
        .body(Body::empty())
        .unwrap();

    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let response_value: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let response_json: PublicConfigResponse =
        serde_json::from_value(response_value.clone()).unwrap();

    assert!(response_json.registration.enabled);
    assert!(!response_json.registration.require_email_verification);
    assert!(response_json.oauth_providers.is_empty());

    println!("✅ Test passed: registration enabled, no OAuth providers");
}

#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_public_config_registration_disabled_with_oauth(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();

    sqlx::query(
        "INSERT INTO realm_config (realm_id, config_type, config_key, config_value, enabled)
         VALUES ($1, 'registration', 'enabled', 'false', true)
         ON CONFLICT (realm_id, config_type, config_key) DO UPDATE
         SET config_value = EXCLUDED.config_value, enabled = EXCLUDED.enabled",
    )
    .bind(&realm_id)
    .execute(&ctx._app_state.pool)
    .await
    .unwrap();

    let google_provider_id = uuid::Uuid::now_v7();
    sqlx::query(
        "INSERT INTO oauth_provider_config (id, realm_id, provider_type, client_id, client_secret, scopes, enabled)
         VALUES ($1, $2, 'google', 'test-google-client-id', 'test-google-secret', ARRAY['openid', 'email'], true)",
    )
    .bind(google_provider_id)
    .bind(&realm_id)
    .execute(&ctx._app_state.pool)
    .await
    .unwrap();

    let app = ctx.create_unified_test_router();

    let request = Request::builder()
        .uri(format!("/api/public-config/{}", realm_id))
        .method(Method::GET)
        .body(Body::empty())
        .unwrap();

    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let response_value: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let response_json: PublicConfigResponse =
        serde_json::from_value(response_value.clone()).unwrap();

    assert!(!response_json.registration.enabled);
    assert!(!response_json.registration.require_email_verification);
    assert_eq!(response_json.oauth_providers.len(), 1);
    assert_eq!(response_json.oauth_providers[0].name, "google");
    assert_eq!(response_json.oauth_providers[0].display_name, "Google");
    assert!(response_json.oauth_providers[0].enabled);

    println!("✅ Test passed: registration disabled, OAuth providers present");
}
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_public_config_non_existent_realm(ctx: &mut TestContext) {
    let non_existent_realm_id = "non-existent-realm-12345";

    let app = ctx.create_unified_test_router();

    let request = Request::builder()
        .uri(format!("/api/public-config/{}", non_existent_realm_id))
        .method(Method::GET)
        .body(Body::empty())
        .unwrap();

    let response = app.clone().oneshot(request).await.unwrap();

    // 当前实现返回 200 即使 realm 不存在（查询返回空结果，使用默认值）。
    assert_eq!(response.status(), StatusCode::OK);

    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let response_value: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let response_json: PublicConfigResponse =
        serde_json::from_value(response_value.clone()).unwrap();

    assert!(!response_json.registration.enabled);
    assert!(!response_json.registration.require_email_verification);
    assert!(response_json.oauth_providers.is_empty());

    println!("✅ Test passed: non-existent realm returns default config");
}

/// US-WL-002
#[test_context(TestContext)]
#[tokio::test]
async fn public_config_white_label_empty_when_unconfigured(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();

    upsert_public_realm_config(ctx, &realm_id, "registration", "enabled", "true").await;

    let google_provider_id = uuid::Uuid::now_v7();
    sqlx::query(
        "INSERT INTO oauth_provider_config (id, realm_id, provider_type, client_id, client_secret, scopes, enabled)
         VALUES ($1, $2, 'google', 'test-google-client-id', 'test-google-secret', ARRAY['openid', 'email'], true)",
    )
    .bind(google_provider_id)
    .bind(&realm_id)
    .execute(&ctx._app_state.pool)
    .await
    .unwrap();

    let (status, response_value, response_json) = get_public_config(ctx, &realm_id).await;

    assert_eq!(status, StatusCode::OK);
    assert!(response_value.get("whiteLabel").is_some());
    assert_empty_white_label(&response_json);
    assert!(response_json.registration.enabled);
    assert_eq!(response_json.oauth_providers.len(), 1);
}

#[test_context(TestContext)]
#[tokio::test]
async fn public_config_white_label_returns_published_camel_case_fields(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let config_value = json!({
        "logoUrl": "https://cdn.example.com/acme-logo.svg",
        "accentColor": "#2563eb",
        "background": {
            "type": "image",
            "value": "https://cdn.example.com/auth-bg.jpg"
        },
        "footerText": "Acme Inc.",
        "loginTitle": "Sign in to Acme",
        "loginSubtitle": "Use your Acme account",
        "registerTitle": "Create your Acme account",
        "registerSubtitle": "Start with Acme"
    })
    .to_string();

    upsert_public_realm_config(ctx, &realm_id, "white_label", "settings", &config_value).await;

    let (status, response_value, response_json) = get_public_config(ctx, &realm_id).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        response_value["whiteLabel"]["logoUrl"],
        "https://cdn.example.com/acme-logo.svg"
    );
    assert_eq!(response_value["whiteLabel"]["accentColor"], "#2563eb");
    assert_eq!(response_value["whiteLabel"]["background"]["type"], "image");
    assert_eq!(
        response_value["whiteLabel"]["background"]["value"],
        "https://cdn.example.com/auth-bg.jpg"
    );
    assert_eq!(response_value["whiteLabel"]["footerText"], "Acme Inc.");
    assert_eq!(
        response_value["whiteLabel"]["loginTitle"],
        "Sign in to Acme"
    );
    assert_eq!(
        response_value["whiteLabel"]["loginSubtitle"],
        "Use your Acme account"
    );
    assert_eq!(
        response_value["whiteLabel"]["registerTitle"],
        "Create your Acme account"
    );
    assert_eq!(
        response_value["whiteLabel"]["registerSubtitle"],
        "Start with Acme"
    );
    assert_eq!(
        response_json.white_label.logo_url.as_deref(),
        Some("https://cdn.example.com/acme-logo.svg")
    );
    assert_eq!(
        response_json.white_label.accent_color.as_deref(),
        Some("#2563eb")
    );
}

#[test_context(TestContext)]
#[tokio::test]
async fn public_config_white_label_draft_does_not_leak(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let draft_value = json!({
        "logoUrl": "https://cdn.example.com/draft-logo.svg",
        "accentColor": "#dc2626",
        "footerText": "Draft brand"
    })
    .to_string();

    upsert_public_realm_config(ctx, &realm_id, "white_label", "draft", &draft_value).await;

    let (status, response_value, response_json) = get_public_config(ctx, &realm_id).await;

    assert_eq!(status, StatusCode::OK);
    assert_empty_white_label(&response_json);
    assert!(response_value["whiteLabel"]["logoUrl"].is_null());
    assert!(response_value["whiteLabel"]["footerText"].is_null());
}

#[test_context(TestContext)]
#[tokio::test]
async fn public_config_white_label_invalid_json_falls_back_to_empty(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();

    upsert_public_realm_config(ctx, &realm_id, "white_label", "settings", "{invalid json").await;

    let (status, response_value, response_json) = get_public_config(ctx, &realm_id).await;

    assert_eq!(status, StatusCode::OK);
    assert!(response_value.get("whiteLabel").is_some());
    assert_empty_white_label(&response_json);
}

/// US-CD-002, US-CD-005
/// Draft custom-domain hostname must never surface in public-config (mirrors the white-label draft non-leak, design §5.3).
#[test_context(TestContext)]
#[tokio::test]
async fn public_config_custom_domain_draft_does_not_leak(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let draft_value = json!({ "hostname": "draft.example.com" }).to_string();

    upsert_public_realm_config(ctx, &realm_id, "custom_domain", "draft", &draft_value).await;

    let (status, response_value, _response_json) = get_public_config(ctx, &realm_id).await;

    assert_eq!(status, StatusCode::OK);
    let body_str = response_value.to_string();
    assert!(
        !body_str.contains("draft.example.com"),
        "public-config must not leak the unpublished custom-domain draft hostname; got: {body_str}"
    );
    assert!(
        response_value.get("customDomain").is_none(),
        "public-config must not expose a customDomain field (draft or otherwise)"
    );
}

#[test_context(TestContext)]
#[tokio::test]
async fn public_config_white_label_remains_unauthenticated(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let config_value = json!({
        "logoUrl": "https://cdn.example.com/public-logo.svg",
        "accentColor": "#0f766e"
    })
    .to_string();

    upsert_public_realm_config(ctx, &realm_id, "white_label", "settings", &config_value).await;

    let (status, _, response_json) = get_public_config(ctx, &realm_id).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        response_json.white_label.logo_url.as_deref(),
        Some("https://cdn.example.com/public-logo.svg")
    );
}

// emailChannelConfigured 是前端"修改邮箱"入口的可见性来源：未配置 false、配置完整 Resend 后 true——
// 与 registration.requireEmailVerification 的门控口径对称：能力不存在时入口不应出现，而不是让用户走进必然死等的流程。
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_public_config_email_channel_flag(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();

    delete_email_config_direct(&ctx._app_state.pool, &realm_id).await;
    let (status, response_value, response_json) = get_public_config(ctx, &realm_id).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        response_value["emailChannelConfigured"],
        json!(false),
        "unconfigured realm must report emailChannelConfigured=false on the wire"
    );
    assert!(!response_json.email_channel_configured);

    insert_resend_email_config_direct(&ctx._app_state.pool, &realm_id).await;
    let (status, response_value, response_json) = get_public_config(ctx, &realm_id).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        response_value["emailChannelConfigured"],
        json!(true),
        "a complete Resend config must flip emailChannelConfigured to true"
    );
    assert!(response_json.email_channel_configured);
}
