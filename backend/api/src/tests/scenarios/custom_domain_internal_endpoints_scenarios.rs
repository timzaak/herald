// Caddy On-Demand TLS ask endpoint GET /api/internal/custom-domain/authorize (BE-T02-A, US-CD-005): shared-key X-Herald-Ask-Key gate; 200/404/401; no realm leak.
// ask_key technique: default context has an empty ask key (401 paths free); 200/no-leak tests use a cloned AppState with TEST_ASK_KEY. Public-resolve scenarios at bottom; internal resolve endpoint removed.

use crate::application::http::server::create_api_routes;
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use serde_json::Value;
use std::sync::Arc;
use test_context::test_context;
use tower::ServiceExt;

const AUTHORIZE_PATH: &str = "/api/internal/custom-domain/authorize";
const RESOLVE_PATH: &str = "/api/public-config/custom-domain/resolve";
/// Shared ask key configured on a cloned AppState and presented via X-Herald-Ask-Key in the 200-path tests.
const TEST_ASK_KEY: &str = "test-ask-shared-secret";

/// Inserts a published custom_domain_mapping row (enabled=true is the effectiveness predicate; cname_verified/tls_ready display-only); ask endpoint filters enabled=true.
async fn insert_custom_domain_mapping(
    ctx: &TestContext,
    realm_id: &str,
    hostname: &str,
    enabled: bool,
) {
    sqlx::query(
        "INSERT INTO custom_domain_mapping (realm_id, hostname, enabled, cname_verified, tls_ready, created_at, updated_at)
         VALUES ($1, $2, $3, false, false, NOW(), NOW())
         ON CONFLICT (hostname)
         DO UPDATE SET realm_id = EXCLUDED.realm_id, enabled = EXCLUDED.enabled, updated_at = NOW()",
    )
    .bind(realm_id)
    .bind(hostname)
    .bind(enabled)
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to upsert custom-domain mapping");
}

/// Router over a CLONED AppState with TEST_ASK_KEY so the shared-key gate can be satisfied; 401 tests use the default empty-key router.
fn router_with_ask_key(ctx: &TestContext) -> axum::Router {
    let mut state = (*ctx._app_state).clone();
    state.custom_domain_ask_key = TEST_ASK_KEY.to_string();
    let api_routes = create_api_routes(Arc::new(state.clone()));
    api_routes.with_state(state)
}

fn host_get_request(path: &str, host: &str, ask_key: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder()
        .method("GET")
        .uri(format!("{path}?host={host}"));
    if let Some(key) = ask_key {
        builder = builder.header("x-herald-ask-key", key);
    }
    builder.body(Body::empty()).unwrap()
}

/// Router variant carrying trusted-proxy real-IP config + loopback peer extensions (production server shape) — for the resolve endpoint's TLS-status observation on its TRUSTED path.
fn router_with_trusted_loopback_proxy(ctx: &TestContext) -> axum::Router {
    use axum::extract::ConnectInfo;
    use herald_api_base::application::http::real_ip::RealIpConfig;

    let real_ip = RealIpConfig::new(&["127.0.0.1/32".to_string()], "X-Forwarded-For")
        .expect("loopback CIDR parses");
    ctx.create_unified_test_router()
        .layer(axum::middleware::from_fn(
            move |mut req: axum::extract::Request, next: axum::middleware::Next| {
                let real_ip = real_ip.clone();
                async move {
                    req.extensions_mut().insert(ConnectInfo(
                        "127.0.0.1:54321".parse::<std::net::SocketAddr>().unwrap(),
                    ));
                    req.extensions_mut().insert(real_ip);
                    Ok::<_, std::convert::Infallible>(next.run(req).await)
                }
            },
        ))
}

fn resolve_request(host: &str) -> Request<Body> {
    Request::builder()
        .method("GET")
        .uri(RESOLVE_PATH)
        .header("host", host)
        .header("x-forwarded-proto", "https")
        .body(Body::empty())
        .unwrap()
}

/// US-CD-005
#[test_context(TestContext)]
#[tokio::test]
async fn custom_domain_authorize_returns_200_when_published_and_enabled(ctx: &mut TestContext) {
    let hostname = "login.authorize-200-example.com";
    insert_custom_domain_mapping(ctx, &ctx._realm_id, hostname, true).await;

    let app = router_with_ask_key(ctx);
    let request = host_get_request(AUTHORIZE_PATH, hostname, Some(TEST_ASK_KEY));

    let response = app.oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let body: Value = crate::tests::response_json(response).await;
    assert_eq!(body["authorized"], true);

    let status: (bool, bool, Option<chrono::DateTime<chrono::Utc>>) = sqlx::query_as(
        "SELECT cname_verified, tls_ready, status_checked_at
         FROM custom_domain_mapping WHERE hostname = $1",
    )
    .bind(hostname)
    .fetch_one(&ctx._app_state.pool)
    .await
    .expect("Failed to read custom-domain status");
    assert!(
        status.0,
        "a successful Caddy ask proves DNS routing reached Herald"
    );
    assert!(
        !status.1,
        "TLS is not ready until an HTTPS request reaches the app"
    );
    assert!(status.2.is_some());
}

/// US-CD-005
/// Mapping column is stored normalized (lowercase, dot-stripped); the authorize READ path must apply the same normalization or legit published domains 404 (declining TLS).
#[test_context(TestContext)]
#[tokio::test]
async fn custom_domain_authorize_normalizes_host_case_and_trailing_dot(ctx: &mut TestContext) {
    let canonical = "login.authorize-normalize-example.com";
    insert_custom_domain_mapping(ctx, &ctx._realm_id, canonical, true).await;

    let app = router_with_ask_key(ctx);

    let upper_req = host_get_request(
        AUTHORIZE_PATH,
        "Login.Authorize-Normalize-Example.COM",
        Some(TEST_ASK_KEY),
    );
    let upper_resp = app.clone().oneshot(upper_req).await.unwrap();
    assert_eq!(upper_resp.status(), StatusCode::OK);
    let upper_body: Value = crate::tests::response_json(upper_resp).await;
    assert_eq!(
        upper_body["authorized"], true,
        "mixed-case host must authorize after read-path normalization"
    );

    let fqdn_req = host_get_request(
        AUTHORIZE_PATH,
        "login.authorize-normalize-example.com.",
        Some(TEST_ASK_KEY),
    );
    let fqdn_resp = app.oneshot(fqdn_req).await.unwrap();
    assert_eq!(fqdn_resp.status(), StatusCode::OK);
    let fqdn_body: Value = crate::tests::response_json(fqdn_resp).await;
    assert_eq!(
        fqdn_body["authorized"], true,
        "trailing-dot host must authorize after read-path normalization"
    );
}

/// US-CD-005
#[test_context(TestContext)]
#[tokio::test]
async fn custom_domain_authorize_returns_404_for_unregistered_host(ctx: &mut TestContext) {
    let hostname = "unregistered.authorize-404-example.com";

    let app = router_with_ask_key(ctx);
    let request = host_get_request(AUTHORIZE_PATH, hostname, Some(TEST_ASK_KEY));

    let response = app.oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

/// US-CD-005
/// Missing OR mismatched X-Herald-Ask-Key → 401 regardless of registration; uses the default empty-key router.
#[test_context(TestContext)]
#[tokio::test]
async fn custom_domain_authorize_returns_401_without_or_with_wrong_shared_key(
    ctx: &mut TestContext,
) {
    let hostname = "login.authorize-401-example.com";
    insert_custom_domain_mapping(ctx, &ctx._realm_id, hostname, true).await;

    let app = ctx.create_unified_test_router();

    let missing_req = host_get_request(AUTHORIZE_PATH, hostname, None);
    let missing_resp = app.clone().oneshot(missing_req).await.unwrap();
    assert_eq!(missing_resp.status(), StatusCode::UNAUTHORIZED);

    let wrong_req = host_get_request(AUTHORIZE_PATH, hostname, Some("definitely-wrong-key"));
    let wrong_resp = app.oneshot(wrong_req).await.unwrap();
    assert_eq!(wrong_resp.status(), StatusCode::UNAUTHORIZED);
}

/// US-CD-005
/// 200 body must be ONLY {"authorized": true} — leaking realmId would let an attacker map host→realm (certificate-abuse gate).
#[test_context(TestContext)]
#[tokio::test]
async fn custom_domain_authorize_does_not_leak_realm(ctx: &mut TestContext) {
    let hostname = "login.authorize-noleak-example.com";
    insert_custom_domain_mapping(ctx, &ctx._realm_id, hostname, true).await;

    let app = router_with_ask_key(ctx);
    let request = host_get_request(AUTHORIZE_PATH, hostname, Some(TEST_ASK_KEY));

    let response = app.oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let body: Value = crate::tests::response_json(response).await;
    assert_eq!(body["authorized"], true);
    assert!(
        body.get("realmId").is_none(),
        "ask 200 body must not leak realmId; got: {body}"
    );
    assert!(
        body.get("realm_id").is_none(),
        "ask 200 body must not leak realm_id; got: {body}"
    );
    let leaked_keys: Vec<&str> = body
        .as_object()
        .map(|o| o.keys().map(String::as_str).collect())
        .unwrap_or_default();
    assert_eq!(
        leaked_keys,
        ["authorized"],
        "ask 200 body must contain only the authorized field; got: {leaked_keys:?}"
    );
}

/// Caddy native `on_demand_tls.ask` sends `?domain=<host>` with no custom headers, preserving
/// `?ask_key=<secret>` configured in the ask URL.
#[test_context(TestContext)]
#[tokio::test]
async fn custom_domain_authorize_supports_caddy_native_domain_and_ask_key_query_params(
    ctx: &mut TestContext,
) {
    let hostname = "login.caddy-native-ask-example.com";
    insert_custom_domain_mapping(ctx, &ctx._realm_id, hostname, true).await;

    let app = router_with_ask_key(ctx);

    let ok_req = Request::builder()
        .method("GET")
        .uri(format!(
            "{AUTHORIZE_PATH}?ask_key={TEST_ASK_KEY}&domain=Login.Caddy-Native-Ask-Example.COM."
        ))
        .body(Body::empty())
        .unwrap();
    let ok_resp = app.clone().oneshot(ok_req).await.unwrap();
    assert_eq!(ok_resp.status(), StatusCode::OK);
    let body: Value = crate::tests::response_json(ok_resp).await;
    assert_eq!(body, serde_json::json!({ "authorized": true }));

    let miss_req = Request::builder()
        .method("GET")
        .uri(format!(
            "{AUTHORIZE_PATH}?ask_key={TEST_ASK_KEY}&domain=unregistered.caddy-native.example.com"
        ))
        .body(Body::empty())
        .unwrap();
    let miss_resp = app.clone().oneshot(miss_req).await.unwrap();
    assert_eq!(miss_resp.status(), StatusCode::NOT_FOUND);

    let wrong_req = Request::builder()
        .method("GET")
        .uri(format!(
            "{AUTHORIZE_PATH}?ask_key=wrong-key&domain={hostname}"
        ))
        .body(Body::empty())
        .unwrap();
    let wrong_resp = app.clone().oneshot(wrong_req).await.unwrap();
    assert_eq!(wrong_resp.status(), StatusCode::UNAUTHORIZED);

    let precedence_req = Request::builder()
        .method("GET")
        .uri(format!(
            "{AUTHORIZE_PATH}?ask_key={TEST_ASK_KEY}&domain={hostname}"
        ))
        .header("x-herald-ask-key", "wrong-header-key")
        .body(Body::empty())
        .unwrap();
    let precedence_resp = app.clone().oneshot(precedence_req).await.unwrap();
    assert_eq!(
        precedence_resp.status(),
        StatusCode::UNAUTHORIZED,
        "a non-empty wrong X-Herald-Ask-Key header must not fall back to ?ask_key="
    );

    let missing_host_req = Request::builder()
        .method("GET")
        .uri(format!("{AUTHORIZE_PATH}?ask_key={TEST_ASK_KEY}"))
        .body(Body::empty())
        .unwrap();
    let missing_host_resp = app.oneshot(missing_host_req).await.unwrap();
    assert_eq!(missing_host_resp.status(), StatusCode::BAD_REQUEST);
}

#[test_context(TestContext)]
#[tokio::test]
async fn custom_domain_resolve_returns_realm_and_public_config_for_published_host(
    ctx: &mut TestContext,
) {
    let hostname = "login.resolve-200-example.com";
    insert_custom_domain_mapping(ctx, &ctx._realm_id, hostname, true).await;

    let app = ctx.create_unified_test_router();
    let response = app
        .oneshot(resolve_request("Login.Resolve-200-Example.COM."))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let body: Value = crate::tests::response_json(response).await;
    assert_eq!(body["realmId"], ctx._realm_id);
    assert!(
        body.get("publicConfig").is_some(),
        "resolve endpoint should include publicConfig; got: {body}"
    );

    // TLS-status observation only advances through a TRUSTED proxy hop, never the request's own forged headers — pinned below.
    let status: (bool, bool, Option<chrono::DateTime<chrono::Utc>>) = sqlx::query_as(
        "SELECT cname_verified, tls_ready, status_checked_at
         FROM custom_domain_mapping WHERE hostname = $1",
    )
    .bind(hostname)
    .fetch_one(&ctx._app_state.pool)
    .await
    .expect("Failed to read custom-domain status");
    assert!(
        !(status.0 && status.1),
        "an untrusted (extension-less) request must not advance TLS status"
    );
}

#[test_context(TestContext)]
#[tokio::test]
async fn custom_domain_resolve_returns_404_for_unregistered_host(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let response = app
        .oneshot(resolve_request("unregistered.resolve-404-example.com"))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

// ?host= query override turned resolve into an unauthenticated host→realm enumeration oracle. Regression: an unregistered real Host must 404 even when ?host= names a registered hostname.
#[test_context(TestContext)]
#[tokio::test]
async fn custom_domain_resolve_ignores_host_query_override(ctx: &mut TestContext) {
    let registered = "login.registered-override-example.com";
    insert_custom_domain_mapping(ctx, &ctx._realm_id, registered, true).await;

    let app = ctx.create_unified_test_router();
    let request = Request::builder()
        .method("GET")
        .uri(format!("{RESOLVE_PATH}?host={registered}"))
        .header("host", "unregistered.resolve-override-example.com")
        .header("x-forwarded-proto", "https")
        .body(Body::empty())
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(
        response.status(),
        StatusCode::NOT_FOUND,
        "?host= must not override the request Host: no arbitrary-host oracle"
    );

    let response = app.oneshot(resolve_request(registered)).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = crate::tests::response_json(response).await;
    assert_eq!(body["realmId"], ctx._realm_id);
}

/// 回归：TLS 状态写入曾由恒真条件 + 可伪造的 X-Forwarded-Proto 触发——匿名请求即可翻 cname_verified/tls_ready。修复后仅受信代理对端采信转发头，直连伪造 XFP 不生效。
#[test_context(TestContext)]
#[tokio::test]
async fn custom_domain_resolve_tls_status_requires_trusted_proxy(ctx: &mut TestContext) {
    let hostname_untrusted = "login.resolve-untrusted-example.com";
    let hostname_trusted = "login.resolve-trusted-example.com";
    insert_custom_domain_mapping(ctx, &ctx._realm_id, hostname_untrusted, true).await;
    insert_custom_domain_mapping(ctx, &ctx._realm_id, hostname_trusted, true).await;

    let app = ctx.create_unified_test_router();
    let response = app
        .oneshot(resolve_request(hostname_untrusted))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let status: (bool, bool) = sqlx::query_as(
        "SELECT cname_verified, tls_ready FROM custom_domain_mapping WHERE hostname = $1",
    )
    .bind(hostname_untrusted)
    .fetch_one(&ctx._app_state.pool)
    .await
    .unwrap();
    assert!(
        !(status.0 && status.1),
        "a forged X-Forwarded-Proto from an untrusted peer must not flip TLS status"
    );

    let trusted_app = router_with_trusted_loopback_proxy(ctx);
    let response = trusted_app
        .oneshot(resolve_request(hostname_trusted))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let status: (bool, bool) = sqlx::query_as(
        "SELECT cname_verified, tls_ready FROM custom_domain_mapping WHERE hostname = $1",
    )
    .bind(hostname_trusted)
    .fetch_one(&ctx._app_state.pool)
    .await
    .unwrap();
    assert!(
        status.0 && status.1,
        "an https request observed through a trusted proxy still records TLS readiness"
    );
}

/// 回归：响应体由 Host 头选择（租户维度），必须带 Cache-Control: no-store + Vary: Host，否则 URL 键控的共享缓存可跨 Host 回放。
#[test_context(TestContext)]
#[tokio::test]
async fn custom_domain_resolve_response_carries_no_store_and_vary_host(ctx: &mut TestContext) {
    let hostname = "login.resolve-cache-example.com";
    insert_custom_domain_mapping(ctx, &ctx._realm_id, hostname, true).await;

    let app = ctx.create_unified_test_router();
    let response = app.oneshot(resolve_request(hostname)).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get("cache-control")
            .and_then(|v| v.to_str().ok()),
        Some("no-store"),
        "the host-keyed response must not be storable by shared caches"
    );
    assert_eq!(
        response.headers().get("vary").and_then(|v| v.to_str().ok()),
        Some("Host"),
        "the response must declare its Host variance"
    );
}
