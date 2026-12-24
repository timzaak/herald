use crate::tests::helpers::passkey_flow_helpers::setup_realm_passkey_config;
use crate::tests::helpers::*;
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use serde_json::json;
use test_context::test_context;
use tower::ServiceExt;

/// Cloudflare Turnstile always-pass test secret — the production verifier short-circuits it without any network call.
const TURNSTILE_TEST_SECRET: &str = "1x0000000000000000000000000000000AA";

async fn admin_token(ctx: &mut TestContext, email: &str) -> String {
    let (token, user_id) = create_admin_session_with_user(ctx, email, 1800).await;
    grant_realm_admin_role(ctx, &user_id).await;
    token
}

async fn create_client_app_with_turnstile(
    ctx: &mut TestContext,
    admin_token: &str,
    client_id: &str,
    turnstile_enabled: bool,
    site_key: Option<&str>,
    secret_key: Option<&str>,
) -> String {
    let mut payload = json!({
        "clientId": client_id,
        "name": format!("Turnstile app {client_id}"),
        "redirectUris": ["https://example.com/callback"],
        "enabled": true,
    });
    payload["turnstileEnabled"] = json!(turnstile_enabled);
    if let Some(site_key) = site_key {
        payload["turnstileSiteKey"] = json!(site_key);
    }
    if let Some(secret_key) = secret_key {
        payload["turnstileSecretKey"] = json!(secret_key);
    }

    let request = Request::builder()
        .method("POST")
        .uri("/api/client".to_string())
        .header("content-type", "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
        .body(Body::from(payload.to_string()))
        .unwrap();

    let resp = ctx
        .create_unified_test_router()
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::CREATED,
        "client app create should succeed"
    );
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    body["id"]
        .as_str()
        .expect("created client app must return id")
        .to_string()
}

/// Enable registration so the register endpoint reaches the Turnstile check instead of a registration-disabled rejection.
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

/// D-PROTECT-01
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_client_app_create_with_turnstile_fields(ctx: &mut TestContext) {
    let admin_token = admin_token(ctx, "ca-turn-create@test.com").await;
    let client_id = uuid::Uuid::now_v7().simple().to_string();

    let app_id = create_client_app_with_turnstile(
        ctx,
        &admin_token,
        &client_id,
        true,
        Some("site-key-abc"),
        Some(TURNSTILE_TEST_SECRET),
    )
    .await;

    let row: (bool, Option<String>, Option<String>) = sqlx::query_as(
        "SELECT turnstile_enabled, turnstile_site_key, turnstile_secret_key
         FROM client_app WHERE id::text = $1",
    )
    .bind(&app_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .unwrap();
    assert!(row.0, "turnstile_enabled must persist");
    assert_eq!(row.1.as_deref(), Some("site-key-abc"));
    assert_eq!(row.2.as_deref(), Some(TURNSTILE_TEST_SECRET));

    let update = json!({
        "turnstileEnabled": false,
        "turnstileSiteKey": "updated-key",
        "turnstileSecretKey": "updated-secret",
    });
    let request = Request::builder()
        .method("PUT")
        .uri(format!("/api/client/{}", app_id))
        .header("content-type", "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
        .body(Body::from(update.to_string()))
        .unwrap();
    let resp = ctx
        .create_unified_test_router()
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let row: (bool, Option<String>) = sqlx::query_as(
        "SELECT turnstile_enabled, turnstile_site_key FROM client_app WHERE id::text = $1",
    )
    .bind(&app_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .unwrap();
    assert!(!row.0, "turnstile_enabled must update");
    assert_eq!(row.1.as_deref(), Some("updated-key"));
}

/// D-PROTECT-01
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_client_app_item_does_not_echo_secret(ctx: &mut TestContext) {
    let admin_token = admin_token(ctx, "ca-turn-secret@test.com").await;
    let client_id = uuid::Uuid::now_v7().simple().to_string();

    let app_id = create_client_app_with_turnstile(
        ctx,
        &admin_token,
        &client_id,
        true,
        Some("site-key-xyz"),
        Some(TURNSTILE_TEST_SECRET),
    )
    .await;

    let update = json!({ "name": "renamed" });
    let request = Request::builder()
        .method("PUT")
        .uri(format!("/api/client/{}", app_id))
        .header("content-type", "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
        .body(Body::from(update.to_string()))
        .unwrap();
    let resp = ctx
        .create_unified_test_router()
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    assert_eq!(body["turnstileEnabled"], true);
    assert_eq!(body["turnstileSiteKey"], "site-key-xyz");
    assert!(
        body.get("turnstileSecretKey").is_none() || body["turnstileSecretKey"].is_null(),
        "ClientAppItem must NEVER echo turnstile_secret_key; got {body}"
    );

    let request = Request::builder()
        .method("GET")
        .uri("/api/client".to_string())
        .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
        .body(Body::empty())
        .unwrap();
    let resp = ctx
        .create_unified_test_router()
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    // List shape is { items: [...] } (or { data: { items } }); fall back to treating the body itself as a single item.
    let items_arr = body["items"]
        .as_array()
        .or_else(|| body["data"]["items"].as_array());
    let target = if let Some(items) = items_arr {
        items
            .iter()
            .find(|item| item["id"].as_str() == Some(app_id.as_str()))
            .expect("created client app must appear in list")
    } else {
        &body
    };
    assert!(
        target.get("turnstileSecretKey").is_none() || target["turnstileSecretKey"].is_null(),
        "list/get ClientAppItem must NEVER echo turnstile_secret_key"
    );
}

// Regression contract per migrated endpoint: not configured → skipped (proceeds); enabled+missing token → 400; enabled+token (always-pass secret) → proceeds.
// Default admin-web-console app has turnstile_enabled=false; the enabled-case toggles it on and restores off (shared across tests in the schema).
// `verify_turnstile_for_client_app`. The regression contract:

/// /login honours Client App Turnstile (D-PROTECT-01).
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_login_uses_client_app_turnstile(ctx: &mut TestContext) {
    // Non-existent user login still passes the gate; the assertion is only that it is NOT a Turnstile 400.
    let payload = json!({
        "clientId": ctx._client_id,
        "email": "nope-turn-login@test.com",
        "password": "password123",
    });
    let request = Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/login", ctx._realm_id))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "6.6.6.6")
        .body(Body::from(payload.to_string()))
        .unwrap();
    let resp = ctx
        .create_unified_test_router()
        .oneshot(request)
        .await
        .unwrap();
    assert_ne!(
        resp.status(),
        StatusCode::BAD_REQUEST,
        "login with Turnstile not configured must not be a 400 turnstile-token-required"
    );
    let _: serde_json::Value = crate::tests::response_json(resp).await;

    set_turnstile(ctx, true, Some(TURNSTILE_TEST_SECRET), None).await;

    let payload = json!({
        "clientId": ctx._client_id,
        "email": "nope-turn-login2@test.com",
        "password": "password123",
    });
    let request = Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/login", ctx._realm_id))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "6.6.6.6")
        .body(Body::from(payload.to_string()))
        .unwrap();
    let resp = ctx
        .create_unified_test_router()
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::BAD_REQUEST,
        "login with Turnstile enabled + missing token must be 400"
    );
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    let msg = body["message"].as_str().unwrap_or("").to_lowercase();
    assert!(
        msg.contains("turnstile"),
        "rejection should reference turnstile; got {body}"
    );

    set_turnstile(ctx, false, None, None).await;
}

/// 回归：匿名三态中"存在但禁用"与"不存在"的 401 响应体必须完全一致（否则构成 client-app 存在性/禁用态枚举预言），且端点必须有 per-IP 限流。
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_turnstile_status_uniform_401_and_rate_limited(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let probe_ip = format!("10.77.{}.{}", uuid::Uuid::now_v7().as_u128() % 200, 7);

    let disabled_client_id = uuid::Uuid::now_v7().simple().to_string();
    sqlx::query(
        "INSERT INTO client_app (id, realm_id, client_id, name, enabled, turnstile_enabled, created_at, updated_at)
         VALUES ($1, $2, $3, 'uniform-401-disabled', false, false, NOW(), NOW())",
    )
    .bind(uuid::Uuid::now_v7())
    .bind(&ctx._realm_id)
    .bind(&disabled_client_id)
    .execute(&ctx._app_state.pool)
    .await
    .unwrap();

    let status_uri = |client_id: &str| {
        format!(
            "/api/auth/{}/turnstile/status?clientId={}",
            ctx._realm_id, client_id
        )
    };

    // Disabled app vs unknown app: identical 401 bodies（旧代码文案不同）。
    let resp_disabled = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(status_uri(&disabled_client_id))
                .header("x-forwarded-for", &probe_ip)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_disabled.status(), StatusCode::UNAUTHORIZED);
    let disabled_body: serde_json::Value = crate::tests::response_json(resp_disabled).await;

    let resp_unknown = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(status_uri("no-such-client-id-xyz"))
                .header("x-forwarded-for", &probe_ip)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_unknown.status(), StatusCode::UNAUTHORIZED);
    let unknown_body: serde_json::Value = crate::tests::response_json(resp_unknown).await;

    assert_eq!(
        disabled_body, unknown_body,
        "the two 401 bodies must be indistinguishable"
    );

    // Throttle only enforces outside dev/test (same as discovery/JWKS siblings) — hammer through a production-env state clone.
    let hammer_ip = format!("10.88.{}.{}", uuid::Uuid::now_v7().as_u128() % 200, 9);
    let prod_app = ctx.create_unified_test_router_with_state(|s| {
        s.app_env = "production".to_string();
    });
    let mut last_status = StatusCode::OK;
    for _ in 0..31 {
        let resp = prod_app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri(status_uri(&disabled_client_id))
                    .header("x-forwarded-for", &hammer_ip)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        last_status = resp.status();
    }
    assert_eq!(
        last_status,
        StatusCode::TOO_MANY_REQUESTS,
        "the 31st request from one IP must be throttled"
    );
}

/// /register honours Client App Turnstile (D-PROTECT-01).
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_register_uses_client_app_turnstile(ctx: &mut TestContext) {
    enable_registration(ctx).await;

    let payload = json!({
        "clientId": ctx._client_id,
        "email": format!("reg-turn-{}@test.com", uuid::Uuid::now_v7().simple()),
        "password": "password123",
    });
    let request = Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/register", ctx._realm_id))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "6.6.6.6")
        .body(Body::from(payload.to_string()))
        .unwrap();
    let resp = ctx
        .create_unified_test_router()
        .oneshot(request)
        .await
        .unwrap();
    assert_ne!(
        resp.status(),
        StatusCode::BAD_REQUEST,
        "register with Turnstile not configured must not be a 400 turnstile-token-required"
    );
    let _: serde_json::Value = crate::tests::response_json(resp).await;

    set_turnstile(ctx, true, Some(TURNSTILE_TEST_SECRET), None).await;
    let payload = json!({
        "clientId": ctx._client_id,
        "email": format!("reg-turn2-{}@test.com", uuid::Uuid::now_v7().simple()),
        "password": "password123",
    });
    let request = Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/register", ctx._realm_id))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "6.6.6.6")
        .body(Body::from(payload.to_string()))
        .unwrap();
    let resp = ctx
        .create_unified_test_router()
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::BAD_REQUEST,
        "register with Turnstile enabled + missing token must be 400"
    );

    set_turnstile(ctx, false, None, None).await;
}

/// /reset_password/request honours Client App Turnstile (D-PROTECT-01).
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_reset_password_uses_client_app_turnstile(ctx: &mut TestContext) {
    // Not configured → skipped: reset request always returns 200 (anti-enumeration).
    let payload = json!({
        "clientId": ctx._client_id,
        "email": "reset-turn@test.com",
    });
    let request = Request::builder()
        .method("POST")
        .uri(format!(
            "/api/auth/{}/reset_password/request",
            ctx._realm_id
        ))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "6.6.6.6")
        .body(Body::from(payload.to_string()))
        .unwrap();
    let resp = ctx
        .create_unified_test_router()
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "reset_password/request with Turnstile not configured must succeed (200)"
    );
    let _: serde_json::Value = crate::tests::response_json(resp).await;

    set_turnstile(ctx, true, Some(TURNSTILE_TEST_SECRET), None).await;
    let request = Request::builder()
        .method("POST")
        .uri(format!(
            "/api/auth/{}/reset_password/request",
            ctx._realm_id
        ))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "6.6.6.6")
        .body(Body::from(payload.to_string()))
        .unwrap();
    let resp = ctx
        .create_unified_test_router()
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::BAD_REQUEST,
        "reset_password/request with Turnstile enabled + missing token must be 400"
    );

    set_turnstile(ctx, false, None, None).await;
}

/// /verify_email/trigger honours Client App Turnstile (D-PROTECT-01).
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_verify_email_uses_client_app_turnstile(ctx: &mut TestContext) {
    let payload = json!({
        "clientId": ctx._client_id,
        "email": "verify-turn@test.com",
    });
    let request = Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/verify_email/trigger", ctx._realm_id))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "6.6.6.6")
        .body(Body::from(payload.to_string()))
        .unwrap();
    let resp = ctx
        .create_unified_test_router()
        .oneshot(request)
        .await
        .unwrap();
    assert_ne!(
        resp.status(),
        StatusCode::BAD_REQUEST,
        "verify_email/trigger with Turnstile not configured must not be a 400 turnstile-token-required"
    );
    let _: serde_json::Value = crate::tests::response_json(resp).await;

    set_turnstile(ctx, true, Some(TURNSTILE_TEST_SECRET), None).await;
    let request = Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/verify_email/trigger", ctx._realm_id))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "6.6.6.6")
        .body(Body::from(payload.to_string()))
        .unwrap();
    let resp = ctx
        .create_unified_test_router()
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::BAD_REQUEST,
        "verify_email/trigger with Turnstile enabled + missing token must be 400"
    );

    set_turnstile(ctx, false, None, None).await;
}

/// /login/passkey/options honours Client App Turnstile (D-PROTECT-01).
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_verify_passkey_uses_client_app_turnstile(ctx: &mut TestContext) {
    // Options endpoint hard-gates on the realm passkey toggle (404 before Turnstile); the passkey RP comes from env vars.
    unsafe {
        std::env::set_var("RP_ID", "localhost");
        std::env::set_var("RP_ORIGIN", "https://localhost");
    }
    setup_realm_passkey_config(ctx, &ctx._realm_id, true).await;

    // Assertion is only that it is NOT a turnstile 400 (the WebAuthn challenge may 4xx for other reasons).
    let payload = json!({ "clientId": ctx._client_id });
    let request = Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/login/passkey/options", ctx._realm_id))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "6.6.6.6")
        .body(Body::from(payload.to_string()))
        .unwrap();
    let resp = ctx
        .create_unified_test_router()
        .oneshot(request)
        .await
        .unwrap();
    let no_token_status = resp.status();
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    assert!(
        !is_turnstile_rejection(no_token_status, &body),
        "passkey/options with Turnstile not configured must not be a turnstile rejection (got {no_token_status})"
    );

    set_turnstile(ctx, true, Some(TURNSTILE_TEST_SECRET), None).await;
    let request = Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/login/passkey/options", ctx._realm_id))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "6.6.6.6")
        .body(Body::from(payload.to_string()))
        .unwrap();
    let resp = ctx
        .create_unified_test_router()
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::BAD_REQUEST,
        "passkey/options with Turnstile enabled + missing token must be 400"
    );

    set_turnstile(ctx, false, None, None).await;
}

/// D-PROTECT-01: turnstile/status reads the Client App by clientId, returns enabled+siteKey; a disabled app is rejected.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_turnstile_status_reads_client_app(ctx: &mut TestContext) {
    let request = Request::builder()
        .method("GET")
        .uri(format!(
            "/api/auth/{}/turnstile/status?clientId={}",
            ctx._realm_id, ctx._client_id
        ))
        .body(Body::empty())
        .unwrap();
    let resp = ctx
        .create_unified_test_router()
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    let data = body.get("data").cloned().unwrap_or(body);
    assert_eq!(data["enabled"], false);
    assert!(
        data["siteKey"].is_null(),
        "siteKey should be null when Turnstile is not configured"
    );

    set_turnstile(
        ctx,
        true,
        Some(TURNSTILE_TEST_SECRET),
        Some("status-site-key"),
    )
    .await;
    let request = Request::builder()
        .method("GET")
        .uri(format!(
            "/api/auth/{}/turnstile/status?clientId={}",
            ctx._realm_id, ctx._client_id
        ))
        .body(Body::empty())
        .unwrap();
    let resp = ctx
        .create_unified_test_router()
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    let data = body.get("data").cloned().unwrap_or(body);
    assert_eq!(data["enabled"], true);
    assert_eq!(data["siteKey"], "status-site-key");

    let disabled_client_id = uuid::Uuid::now_v7().simple().to_string();
    sqlx::query(
        "INSERT INTO client_app (id, realm_id, client_id, name, enabled, turnstile_enabled, created_at, updated_at)
         VALUES ($1, $2, $3, 'disabled', false, false, NOW(), NOW())",
    )
    .bind(uuid::Uuid::now_v7())
    .bind(&ctx._realm_id)
    .bind(&disabled_client_id)
    .execute(&ctx._app_state.pool)
    .await
    .unwrap();
    let request = Request::builder()
        .method("GET")
        .uri(format!(
            "/api/auth/{}/turnstile/status?clientId={}",
            ctx._realm_id, disabled_client_id
        ))
        .body(Body::empty())
        .unwrap();
    let resp = ctx
        .create_unified_test_router()
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::UNAUTHORIZED,
        "turnstile/status for a disabled client app must be 401"
    );

    set_turnstile(ctx, false, None, None).await;
}

/// Toggle the default admin-web-console Turnstile config; site_key defaults to a fixed marker when enabled.
async fn set_turnstile(
    ctx: &TestContext,
    enabled: bool,
    secret: Option<&str>,
    site_key: Option<&str>,
) {
    let site_key: Option<&str> = site_key.or(if enabled { Some("site-key-x") } else { None });
    sqlx::query(
        "UPDATE client_app SET turnstile_enabled = $1,
            turnstile_site_key = $2, turnstile_secret_key = $3
         WHERE realm_id = $4 AND client_id = $5",
    )
    .bind(enabled)
    .bind(site_key)
    .bind(secret)
    .bind(&ctx._realm_id)
    .bind(&ctx._client_id)
    .execute(&ctx._app_state.pool)
    .await
    .expect("failed to toggle turnstile on default client app");
}

fn is_turnstile_rejection(status: StatusCode, body: &serde_json::Value) -> bool {
    if status != StatusCode::BAD_REQUEST {
        return false;
    }
    body["message"]
        .as_str()
        .map(|m| m.to_lowercase().contains("turnstile"))
        .unwrap_or(false)
}
