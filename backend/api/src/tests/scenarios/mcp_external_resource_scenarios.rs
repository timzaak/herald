// User Stories: US-MSA-001 ~ US-MSA-004
// Tests are independent: each seeds its own entries/users under its own
// schema-isolated context.

use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use rmcp::model::{CallToolRequestParams, CallToolResponse, CallToolResult};
use rmcp::service::{RoleClient, RunningService, ServiceExt as _};
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use serde_json::{Value, json};
use test_context::test_context;
use tower::ServiceExt;

use crate::tests::helpers::auth_helpers::{create_admin_session_with_user, grant_realm_admin_role};
use crate::tests::helpers::mcp_external_helpers::{
    EXTERNAL_REDIRECT_URI, HttpBackedCimdFetcher, MapCimdFetcher, calendar_resource,
    cimd_authorize_external, cimd_document, consent_decision_on, consent_probe_on,
    count_audit_actions, entry_generation, exchange_external_code, jwt_parts,
    mcp_resources_admin_request, notes_resource, obtain_external_cimd_tokens,
    obtain_external_tokens_for_registered_client, router_with_cimd, seed_external_resource,
    set_entry_enabled, set_entry_scopes, spawn_document_server,
};
use crate::tests::helpers::mcp_oauth_helpers::{mcp_canonical_resource, mcp_refresh_request};
use crate::tests::helpers::oauth_pkce_helpers::{
    compute_code_challenge, ensure_mcp_client_enabled, extract_auth_code_from_redirect,
    generate_code_verifier, generate_state, login_with_oauth, oauth_authorize,
    oauth_authorize_with_mcp, oauth_token_exchange, redirect_query_param,
};
use crate::tests::helpers::oauth_pkce_helpers::{
    fetch_mcp_as_metadata, fetch_mcp_protected_resource_metadata, fetch_oidc_discovery_document,
};
use crate::tests::helpers::rbac_helpers::grant_single_permission;
use crate::tests::helpers::test_setup_helpers::{create_test_user, record_test_user_consent};
use crate::tests::response_json;
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use herald_core::domain::authentication::BrowserTokenService;
use herald_core::infrastructure::authentication::RedisBrowserTokenService;

type McpClient = RunningService<RoleClient, ()>;

/// Scenario-unique CIMD identity: the positive/negative cache and
/// rate-limit keys are Redis-global (not schema-scoped), so scenarios stay
/// isolated under parallel nextest.
fn unique_client_id(label: &str) -> String {
    format!(
        "https://{label}-{}.example.com",
        uuid::Uuid::now_v7().simple()
    )
}

fn unique_ip(seed: u8) -> String {
    format!("11.{seed}.0.1")
}

/// Session user with the legal consent gate already satisfied — the shared
/// precondition of the consent-driven chains.
async fn setup_session_user(ctx: &mut TestContext, email: &str) -> (String, String) {
    let password = "password123";
    create_test_user(ctx, email, password).await;
    let (token, user_id) = create_admin_session_with_user(ctx, email, 1800).await;
    record_test_user_consent(
        &ctx._app_state.pool,
        uuid::Uuid::parse_str(&user_id).expect("valid user id"),
        &ctx._realm_id,
    )
    .await;
    (token, user_id)
}

/// Spawn the full production router on real TCP (the rmcp transport needs a
/// live endpoint); returns the realm-scoped /mcp endpoint URL.
async fn spawn_mcp_server(ctx: &TestContext, realm_id: &str) -> String {
    let router = ctx.create_unified_test_router();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("Failed to bind ephemeral listener");
    let addr = listener.local_addr().expect("Failed to read local addr");
    tokio::spawn(async move {
        axum::serve(listener, router)
            .await
            .expect("MCP test server failed");
    });
    format!("http://{addr}/mcp/{realm_id}")
}

async fn connect_mcp(
    url: &str,
    access_token: &str,
) -> Result<McpClient, rmcp::service::ClientInitializeError> {
    let transport = StreamableHttpClientTransport::with_client(
        rmcp_test_reqwest::Client::new(),
        StreamableHttpClientTransportConfig::with_uri(url.to_string())
            .auth_header(access_token.to_string()),
    );
    ().serve(transport).await
}

async fn call_tool(client: &McpClient, name: &str, args: serde_json::Value) -> CallToolResult {
    let mut params = CallToolRequestParams::new(name.to_string());
    if let serde_json::Value::Object(map) = args {
        params.arguments = Some(map);
    }
    match client
        .call_tool_once(params)
        .await
        .expect("tools/call transport-level failure")
    {
        CallToolResponse::Complete(result) => result,
        other => panic!("expected a completed tool result, got {other:?}"),
    }
}

fn assert_external_jwt_claims(
    token_json: &Value,
    realm_id: &str,
    client_id: &str,
    resource: &str,
    user_id: &str,
    expected_scope: &str,
    origin: &str,
    kid: &str,
) {
    let access_token = token_json["access_token"].as_str().expect("access_token");
    let (jwt_header, claims) = jwt_parts(access_token);
    assert_eq!(jwt_header["alg"].as_str(), Some("RS256"));
    assert_eq!(
        jwt_header["kid"].as_str(),
        Some(kid),
        "the JWT header must carry the signing key's kid"
    );
    let expected_iss = format!("{origin}/api/oauth/{realm_id}");
    assert_eq!(claims["iss"].as_str(), Some(expected_iss.as_str()));
    assert_eq!(claims["sub"].as_str(), Some(user_id));
    // The audience is the exact resource string — the structural half of the
    // bidirectional isolation (an external JWT can never name a Herald face).
    assert_eq!(claims["aud"].as_str(), Some(resource));
    assert_eq!(claims["client_id"].as_str(), Some(client_id));
    assert_eq!(claims["scope"].as_str(), Some(expected_scope));
    let (iat, exp) = (
        claims["iat"].as_i64().expect("iat"),
        claims["exp"].as_i64().expect("exp"),
    );
    assert_eq!(
        exp - iat,
        900,
        "the revocation window is the pinned 900s (DEC-mcp-server-auth-001)"
    );
}

async fn signing_kid(ctx: &TestContext) -> String {
    ctx.app_state
        .oidc_signing_key_store
        .active_signing_key()
        .await
        .expect("active signing key")
        .kid
}

/// Lazily bootstrap the schema's OIDC signing key (idempotent) — see
/// oidc_scenarios::ensure_signing_key for the rationale.
async fn ensure_signing_key(ctx: &TestContext) {
    ctx.app_state
        .oidc_signing_key_store
        .ensure_active_key()
        .await
        .expect("Failed to bootstrap OIDC signing key for test schema");
}

// User Story: US-MSA-003 场景 1（零注册首次授权成功）
#[test_context(TestContext)]
#[tokio::test]
async fn external_whitelist_hit_full_cimd_chain(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let resource = notes_resource();
    seed_external_resource(
        ctx,
        &resource,
        "Notes MCP",
        &["notes:read", "notes:write"],
        true,
    )
    .await;

    let client_id = unique_client_id("notes-chain");
    let (session_token, user_id) = setup_session_user(ctx, "ext-chain@test.com").await;

    let fetcher = std::sync::Arc::new(MapCimdFetcher::new().with_document(
        &client_id,
        cimd_document(&client_id, &[EXTERNAL_REDIRECT_URI], Some("Notes Client")),
    ));
    ensure_signing_key(ctx).await;
    let token_json = obtain_external_cimd_tokens(
        ctx,
        fetcher,
        &realm_id,
        &client_id,
        EXTERNAL_REDIRECT_URI,
        &resource,
        Some("notes:read notes:write"),
        &session_token,
    )
    .await;

    let scope = token_json["scope"].as_str().expect("scope");
    assert_eq!(
        scope, "notes:read notes:write",
        "granted scope echoes the request subset"
    );
    assert!(
        !token_json["refresh_token"]
            .as_str()
            .unwrap_or("")
            .is_empty()
    );
    assert_eq!(token_json["expires_in"].as_i64(), Some(900));
    assert_external_jwt_claims(
        &token_json,
        &realm_id,
        &client_id,
        &resource,
        &user_id,
        scope,
        ctx._app_state.public_base_url.trim_end_matches('/'),
        &signing_kid(ctx).await,
    );
}

// User Story: US-MSA-003 场景 7 + US-MSA-002 场景 1
#[test_context(TestContext)]
#[tokio::test]
async fn external_whitelist_miss_and_disabled_reject(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    ensure_signing_key(ctx).await;
    let origin = ctx._app_state.public_base_url.trim_end_matches('/');
    let issuer = format!("{origin}/api/oauth/{realm_id}");

    let client_id = unique_client_id("notes-miss");
    let fetcher = std::sync::Arc::new(MapCimdFetcher::new().with_document(
        &client_id,
        cimd_document(&client_id, &[EXTERNAL_REDIRECT_URI], None),
    ));
    let app = router_with_cimd(ctx, fetcher);

    let code_verifier = generate_code_verifier();
    let code_challenge = compute_code_challenge(&code_verifier);
    let state = generate_state();

    let authorize_response = cimd_authorize_external(
        &app,
        &realm_id,
        &client_id,
        EXTERNAL_REDIRECT_URI,
        &state,
        &code_challenge,
        &notes_resource(),
        None,
        &unique_ip(21),
    )
    .await;
    assert_eq!(authorize_response.status(), StatusCode::FOUND);
    let location = authorize_response
        .headers()
        .get(header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .expect("error redirect location")
        .to_string();
    assert!(
        location.starts_with(EXTERNAL_REDIRECT_URI),
        "the error redirect targets the validated callback"
    );
    assert_eq!(
        redirect_query_param(&location, "error").as_deref(),
        Some("invalid_target")
    );
    assert_eq!(
        redirect_query_param(&location, "state").as_deref(),
        Some(state.as_str())
    );
    assert_eq!(
        redirect_query_param(&location, "iss").as_deref(),
        Some(issuer.as_str()),
        "RFC 9207 iss rides the authorize error redirect too"
    );

    let resource = notes_resource();
    let entry = seed_external_resource(ctx, &resource, "Notes MCP", &["notes:read"], true).await;
    let (session_token, _user_id) = setup_session_user(ctx, "ext-miss@test.com").await;
    let new_state = generate_state();
    let authorize_response = cimd_authorize_external(
        &app,
        &realm_id,
        &client_id,
        EXTERNAL_REDIRECT_URI,
        &new_state,
        &code_challenge,
        &resource,
        Some("notes:read"),
        &unique_ip(22),
    )
    .await;
    assert_eq!(authorize_response.status(), StatusCode::FOUND);
    let decision = consent_decision_on(
        &app,
        &realm_id,
        &session_token,
        &client_id,
        EXTERNAL_REDIRECT_URI,
        &new_state,
        true,
    )
    .await;
    assert_eq!(decision.status(), StatusCode::OK);
    let decision_body: Value = response_json(decision).await;
    let code = extract_auth_code_from_redirect(decision_body["redirect_to"].as_str().expect("rt"))
        .expect("code");

    set_entry_enabled(ctx, entry, false).await;
    let token_response = exchange_external_code(
        &app,
        &realm_id,
        &code,
        EXTERNAL_REDIRECT_URI,
        &client_id,
        &code_verifier,
        &resource,
    )
    .await;
    assert_eq!(token_response.status(), StatusCode::BAD_REQUEST);
    let body: Value = response_json(token_response).await;
    assert_eq!(
        body["error"], "invalid_target",
        "an entry disabled between authorize and exchange refuses the exchange"
    );
}

// User Story: US-MSA-001 场景 2/5 + US-MSA-003 场景 3
#[test_context(TestContext)]
#[tokio::test]
async fn external_scope_subset_matrix(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let client_id = unique_client_id("notes-scope");
    let (session_token, _user_id) = setup_session_user(ctx, "ext-scope@test.com").await;
    let fetcher = std::sync::Arc::new(MapCimdFetcher::new().with_document(
        &client_id,
        cimd_document(&client_id, &[EXTERNAL_REDIRECT_URI], None),
    ));
    let app = router_with_cimd(ctx, fetcher);

    let code_challenge = compute_code_challenge(&generate_code_verifier());

    // The entry carries read+write so the subset/intersection hops below can
    // request both.
    let resource = notes_resource();
    seed_external_resource(
        ctx,
        &resource,
        "Notes MCP",
        &["notes:read", "notes:write"],
        true,
    )
    .await;
    let state = generate_state();
    let response = cimd_authorize_external(
        &app,
        &realm_id,
        &client_id,
        EXTERNAL_REDIRECT_URI,
        &state,
        &code_challenge,
        &resource,
        Some("notes:read notes:admin"),
        &unique_ip(31),
    )
    .await;
    assert_eq!(response.status(), StatusCode::FOUND);
    let location = response
        .headers()
        .get(header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .expect("location")
        .to_string();
    assert_eq!(
        redirect_query_param(&location, "error").as_deref(),
        Some("invalid_scope")
    );

    // openid is refused outright — the identity layer never couples to an
    // external resource.
    let state = generate_state();
    let response = cimd_authorize_external(
        &app,
        &realm_id,
        &client_id,
        EXTERNAL_REDIRECT_URI,
        &state,
        &code_challenge,
        &resource,
        Some("notes:read openid"),
        &unique_ip(32),
    )
    .await;
    let location = response
        .headers()
        .get(header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .expect("location")
        .to_string();
    assert_eq!(
        redirect_query_param(&location, "error").as_deref(),
        Some("invalid_scope")
    );

    let empty_resource = calendar_resource();
    seed_external_resource(ctx, &empty_resource, "Calendar MCP", &[], true).await;
    let state = generate_state();
    let response = cimd_authorize_external(
        &app,
        &realm_id,
        &client_id,
        EXTERNAL_REDIRECT_URI,
        &state,
        &code_challenge,
        &empty_resource,
        Some("anything:read"),
        &unique_ip(33),
    )
    .await;
    let location = response
        .headers()
        .get(header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .expect("location")
        .to_string();
    assert_eq!(
        redirect_query_param(&location, "error").as_deref(),
        Some("invalid_scope"),
        "an empty scope list is the strictest: every token is over-ask"
    );

    ensure_signing_key(ctx).await;
    let tokens = obtain_external_cimd_tokens(
        ctx,
        std::sync::Arc::new(MapCimdFetcher::new().with_document(
            &client_id,
            cimd_document(&client_id, &[EXTERNAL_REDIRECT_URI], None),
        )),
        &realm_id,
        &client_id,
        EXTERNAL_REDIRECT_URI,
        &resource,
        Some("notes:read notes:write"),
        &session_token,
    )
    .await;
    assert_eq!(tokens["scope"].as_str(), Some("notes:read notes:write"));

    let entry_id: uuid::Uuid = sqlx::query_scalar(
        "SELECT id FROM external_mcp_resource WHERE realm_id = $1 AND resource_uri = $2",
    )
    .bind(&realm_id)
    .bind(&resource)
    .fetch_one(&ctx._app_state.pool)
    .await
    .expect("entry exists");
    set_entry_scopes(ctx, entry_id, &["notes:read"]).await;

    let refreshed_response = mcp_refresh_request(
        ctx,
        &realm_id,
        tokens["refresh_token"].as_str().expect("refresh"),
        &client_id,
        &resource,
        None,
    )
    .await;
    assert_eq!(refreshed_response.status(), StatusCode::OK);
    let refreshed: Value = response_json(refreshed_response).await;
    assert_eq!(
        refreshed["scope"].as_str(),
        Some("notes:read"),
        "narrowing takes effect at the latest on the next renewal (US-MSA-001 scenario 5)"
    );
}

// User Story: US-MSA-004 场景 1/2
#[test_context(TestContext)]
#[tokio::test]
async fn external_jwt_verifies_via_jwks_and_survives_rotation(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let resource = notes_resource();
    seed_external_resource(ctx, &resource, "Notes MCP", &["notes:read"], true).await;
    let client_id = unique_client_id("notes-jwks");
    let (session_token, user_id) = setup_session_user(ctx, "ext-jwks@test.com").await;

    ensure_signing_key(ctx).await;
    let old_kid = signing_kid(ctx).await;
    let tokens = obtain_external_cimd_tokens(
        ctx,
        std::sync::Arc::new(MapCimdFetcher::new().with_document(
            &client_id,
            cimd_document(&client_id, &[EXTERNAL_REDIRECT_URI], None),
        )),
        &realm_id,
        &client_id,
        EXTERNAL_REDIRECT_URI,
        &resource,
        Some("notes:read"),
        &session_token,
    )
    .await;

    let access_token = tokens["access_token"].as_str().expect("access");
    let (jwt_header, _claims) = jwt_parts(access_token);
    assert_eq!(jwt_header["kid"].as_str(), Some(old_kid.as_str()));

    let jwks_response = ctx
        .create_unified_test_router()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!("/api/oauth/{realm_id}/.well-known/jwks.json"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(jwks_response.status(), StatusCode::OK);
    let jwks: Value = response_json(jwks_response).await;
    let key = jwks["keys"]
        .as_array()
        .expect("jwks keys")
        .iter()
        .find(|key| key["kid"].as_str() == Some(old_kid.as_str()))
        .expect("JWKS must publish the signing kid")
        .clone();
    assert_eq!(key["kty"].as_str(), Some("RSA"));
    assert_eq!(key["alg"].as_str(), Some("RS256"));

    // Verify from the JWKS-published components only — exactly what an
    // external server can do.
    {
        use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode};
        let decoding_key = DecodingKey::from_rsa_components(
            key["n"].as_str().expect("n"),
            key["e"].as_str().expect("e"),
        )
        .expect("JWKS components build a decoding key");
        let mut validation = Validation::new(Algorithm::RS256);
        validation.validate_aud = false;
        validation.set_issuer(&[format!(
            "{}/api/oauth/{realm_id}",
            ctx._app_state.public_base_url.trim_end_matches('/')
        )]);
        let decoded = decode::<Value>(access_token, &decoding_key, &validation)
            .expect("the external JWT must verify against the JWKS-published key");
        assert_eq!(decoded.claims["aud"].as_str(), Some(resource.as_str()));
    }

    let rotate_response = ctx
        .create_unified_test_router_with_state(|state| {
            state.custom_domain_ask_key = "test-ask-key".to_string();
        })
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/internal/oidc/signing-key/rotate")
                .header("x-herald-ask-key", "test-ask-key")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        rotate_response.status(),
        StatusCode::OK,
        "rotation must succeed"
    );
    let new_kid = signing_kid(ctx).await;
    assert_ne!(new_kid, old_kid, "rotation promotes a different kid");

    let jwks_response = ctx
        .create_unified_test_router()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!("/api/oauth/{realm_id}/.well-known/jwks.json"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let jwks: Value = response_json(jwks_response).await;
    let kids: Vec<&str> = jwks["keys"]
        .as_array()
        .expect("keys")
        .iter()
        .filter_map(|key| key["kid"].as_str())
        .collect();
    assert!(
        kids.contains(&old_kid.as_str()) && kids.contains(&new_kid.as_str()),
        "the overlap window must publish both kids, got {kids:?}"
    );

    let second_tokens = obtain_external_cimd_tokens(
        ctx,
        std::sync::Arc::new(MapCimdFetcher::new().with_document(
            &client_id,
            cimd_document(&client_id, &[EXTERNAL_REDIRECT_URI], None),
        )),
        &realm_id,
        &client_id,
        EXTERNAL_REDIRECT_URI,
        &resource,
        Some("notes:read"),
        &session_token,
    )
    .await;
    let (second_header, second_claims) =
        jwt_parts(second_tokens["access_token"].as_str().expect("access"));
    assert_eq!(
        second_header["kid"].as_str(),
        Some(new_kid.as_str()),
        "post-rotation issuance signs with the new kid"
    );
    assert_eq!(second_claims["aud"].as_str(), Some(resource.as_str()));
    assert_eq!(second_claims["sub"].as_str(), Some(user_id.as_str()));
    let old_entry = jwks["keys"]
        .as_array()
        .expect("keys")
        .iter()
        .find(|key| key["kid"].as_str() == Some(old_kid.as_str()))
        .expect("the old kid stays in JWKS during overlap")
        .clone();
    {
        use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode};
        let decoding_key = DecodingKey::from_rsa_components(
            old_entry["n"].as_str().expect("n"),
            old_entry["e"].as_str().expect("e"),
        )
        .expect("JWKS components build a decoding key");
        let mut validation = Validation::new(Algorithm::RS256);
        validation.validate_aud = false;
        decode::<Value>(access_token, &decoding_key, &validation)
            .expect("the pre-rotation JWT must stay verifiable during overlap");
    }
}

// User Story: US-MSA-002 场景 1/2 + US-MSA-003 场景 5
#[test_context(TestContext)]
#[tokio::test]
async fn external_refresh_family_kill_switches(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let resource = notes_resource();
    let entry = seed_external_resource(ctx, &resource, "Notes MCP", &["notes:read"], true).await;
    let client_id = unique_client_id("notes-refresh");
    let (session_token, _user_id) = setup_session_user(ctx, "ext-refresh@test.com").await;
    ensure_signing_key(ctx).await;

    let tokens = obtain_external_cimd_tokens(
        ctx,
        std::sync::Arc::new(MapCimdFetcher::new().with_document(
            &client_id,
            cimd_document(&client_id, &[EXTERNAL_REDIRECT_URI], None),
        )),
        &realm_id,
        &client_id,
        EXTERNAL_REDIRECT_URI,
        &resource,
        Some("notes:read"),
        &session_token,
    )
    .await;
    let refresh = tokens["refresh_token"]
        .as_str()
        .expect("refresh")
        .to_string();

    let wrong_resource = calendar_resource();
    let response =
        mcp_refresh_request(ctx, &realm_id, &refresh, &client_id, &wrong_resource, None).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body: Value = response_json(response).await;
    assert_eq!(body["error"], "invalid_target");

    let response = mcp_refresh_request(ctx, &realm_id, &refresh, &client_id, &resource, None).await;
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "first refresh must rotate"
    );
    let rotated: Value = response_json(response).await;
    let refresh2 = rotated["refresh_token"]
        .as_str()
        .expect("refresh2")
        .to_string();
    let (_, claims) = jwt_parts(rotated["access_token"].as_str().expect("access"));
    assert_eq!(claims["aud"].as_str(), Some(resource.as_str()));

    let response = mcp_refresh_request(ctx, &realm_id, &refresh, &client_id, &resource, None).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body: Value = response_json(response).await;
    assert_eq!(body["error"], "invalid_grant", "reuse revokes the family");
    let response =
        mcp_refresh_request(ctx, &realm_id, &refresh2, &client_id, &resource, None).await;
    assert_eq!(
        response.status(),
        StatusCode::BAD_REQUEST,
        "the successor dies with the family"
    );

    let tokens = obtain_external_cimd_tokens(
        ctx,
        std::sync::Arc::new(MapCimdFetcher::new().with_document(
            &client_id,
            cimd_document(&client_id, &[EXTERNAL_REDIRECT_URI], None),
        )),
        &realm_id,
        &client_id,
        EXTERNAL_REDIRECT_URI,
        &resource,
        Some("notes:read"),
        &session_token,
    )
    .await;
    let refresh = tokens["refresh_token"]
        .as_str()
        .expect("refresh")
        .to_string();

    set_entry_enabled(ctx, entry, false).await;
    let response = mcp_refresh_request(ctx, &realm_id, &refresh, &client_id, &resource, None).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body: Value = response_json(response).await;
    assert_eq!(
        body["error"], "invalid_target",
        "disabled entry cuts refresh off"
    );

    // Re-enabling does not restore the family (US-MSA-002 scenario 2).
    set_entry_enabled(ctx, entry, true).await;
    let response = mcp_refresh_request(ctx, &realm_id, &refresh, &client_id, &resource, None).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body: Value = response_json(response).await;
    assert_eq!(
        body["error"], "invalid_grant",
        "a re-enabled entry never revives pre-disable families"
    );
}

// Absolute family expiry: rotation refuses once absolute_expires_at_ts has
// passed; direct Redis surgery rewinds the clock (no API surface for it).
#[test_context(TestContext)]
#[tokio::test]
async fn external_refresh_absolute_expiry_refuses(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let resource = notes_resource();
    seed_external_resource(ctx, &resource, "Notes MCP", &["notes:read"], true).await;
    let client_id = unique_client_id("notes-abs");
    let (session_token, _user_id) = setup_session_user(ctx, "ext-abs@test.com").await;
    ensure_signing_key(ctx).await;

    let tokens = obtain_external_cimd_tokens(
        ctx,
        std::sync::Arc::new(MapCimdFetcher::new().with_document(
            &client_id,
            cimd_document(&client_id, &[EXTERNAL_REDIRECT_URI], None),
        )),
        &realm_id,
        &client_id,
        EXTERNAL_REDIRECT_URI,
        &resource,
        Some("notes:read"),
        &session_token,
    )
    .await;
    let refresh = tokens["refresh_token"]
        .as_str()
        .expect("refresh")
        .to_string();

    use sha2::{Digest, Sha256};
    let digest: String = Sha256::digest(refresh.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let mut conn = ctx._app_state.redis_manager.get().await.unwrap();
    let raw: Option<String> = redis::cmd("GET")
        .arg(format!("bt:rt:{digest}"))
        .query_async(&mut conn)
        .await
        .unwrap();
    let record: Value = serde_json::from_str(raw.as_deref().expect("refresh record")).unwrap();
    let family_id = record["family_id"].as_str().expect("family_id");
    let family_key = format!("bt:fam:{family_id}");
    let family_raw: Option<String> = redis::cmd("GET")
        .arg(&family_key)
        .query_async(&mut conn)
        .await
        .unwrap();
    let family_raw = family_raw.expect("family record");
    let mut family: Value = serde_json::from_str(&family_raw).unwrap();
    family["absolute_expires_at_ts"] = json!(chrono::Utc::now().timestamp() - 10);
    let _: () = redis::cmd("SET")
        .arg(&family_key)
        .arg(family.to_string())
        .arg("KEEPTTL")
        .query_async(&mut conn)
        .await
        .unwrap();

    let response = mcp_refresh_request(ctx, &realm_id, &refresh, &client_id, &resource, None).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body: Value = response_json(response).await;
    assert_eq!(
        body["error"], "invalid_grant",
        "absolute expiry refuses the rotation"
    );
}

#[test_context(TestContext)]
#[tokio::test]
async fn cimd_matrix_rejections_caching_and_limits(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let resource = notes_resource();
    seed_external_resource(ctx, &resource, "Notes MCP", &["notes:read"], true).await;

    use herald_core::domain::client::cimd::CimdMetadataFetcher as _;
    let real = herald_core::infrastructure::client::cimd_fetcher::ReqwestCimdMetadataFetcher::new();
    let result = real.fetch("https://127.0.0.1:8443").await;
    assert!(
        matches!(
            result,
            Err(herald_core::domain::client::cimd::CimdFetchError::NonPublicAddress)
        ),
        "the real adapter must refuse loopback identities, got {result:?}"
    );

    let client_id = unique_client_id("broken-client");
    let fetcher = std::sync::Arc::new(MapCimdFetcher::new().with_failure(
        &client_id,
        herald_core::domain::client::cimd::CimdFetchError::InvalidDocument(
            "document client_id does not match the fetch URL",
        ),
    ));
    let app = router_with_cimd(ctx, fetcher.clone());

    let code_challenge = compute_code_challenge(&generate_code_verifier());
    let state = generate_state();
    let response = cimd_authorize_external(
        &app,
        &realm_id,
        &client_id,
        EXTERNAL_REDIRECT_URI,
        &state,
        &code_challenge,
        &resource,
        None,
        &unique_ip(60),
    )
    .await;
    assert_eq!(
        response.status(),
        StatusCode::BAD_REQUEST,
        "a CIMD identity that fails validation is a plain 400 — the callback is not yet trusted"
    );
    assert_eq!(fetcher.call_count(), 1);

    let state = generate_state();
    let response = cimd_authorize_external(
        &app,
        &realm_id,
        &client_id,
        EXTERNAL_REDIRECT_URI,
        &state,
        &code_challenge,
        &resource,
        None,
        &unique_ip(61),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        fetcher.call_count(),
        1,
        "the negative cache must absorb the retry (no fetch amplification)"
    );

    // A different client_id fetches independently (negative cache is
    // per-identity).
    let other_id = unique_client_id("also-broken");
    let fetcher2 = std::sync::Arc::new(MapCimdFetcher::new().with_failure(
        &other_id,
        herald_core::domain::client::cimd::CimdFetchError::Network,
    ));
    let app2 = router_with_cimd(ctx, fetcher2.clone());
    let state = generate_state();
    let response = cimd_authorize_external(
        &app2,
        &realm_id,
        &other_id,
        EXTERNAL_REDIRECT_URI,
        &state,
        &code_challenge,
        &resource,
        None,
        &unique_ip(62),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(fetcher2.call_count(), 1);

    // Success path via the one-shot document server: the first authorize
    // pulls wire bytes, the repeat is served from the positive cache (a
    // fixed identity would hit the leftover cache on reruns and hang).
    let wire_client_id = unique_client_id("wire-client");
    let document = json!({
        "client_id": wire_client_id,
        "client_name": "Wire Client",
        "redirect_uris": [EXTERNAL_REDIRECT_URI],
        "token_endpoint_auth_method": "none",
    });
    let (base_url, server) =
        spawn_document_server(document.to_string(), 200, "application/json").await;
    let wire_fetcher = std::sync::Arc::new(HttpBackedCimdFetcher::new(base_url));
    let wire_app = router_with_cimd(ctx, wire_fetcher);
    let state = generate_state();
    let response = cimd_authorize_external(
        &wire_app,
        &realm_id,
        &wire_client_id,
        EXTERNAL_REDIRECT_URI,
        &state,
        &code_challenge,
        &resource,
        None,
        &unique_ip(63),
    )
    .await;
    assert_eq!(
        response.status(),
        StatusCode::FOUND,
        "a conforming wire document authorizes"
    );
    server.await.expect("document server task");

    // Any re-fetch would fail outright — the one-shot server above is
    // already shut down.
    let state = generate_state();
    let response = cimd_authorize_external(
        &wire_app,
        &realm_id,
        &wire_client_id,
        EXTERNAL_REDIRECT_URI,
        &state,
        &code_challenge,
        &resource,
        None,
        &unique_ip(64),
    )
    .await;
    assert_eq!(
        response.status(),
        StatusCode::FOUND,
        "the positive cache must serve the repeat authorize without refetching"
    );
}

// Per-IP fetch budget: rate limits are skipped in the test env
// (enforce_in_dev=false), so the 11th same-window identity authorizes rather
// than 429ing; the production 429 rides the shared rate-limit machinery.
#[test_context(TestContext)]
#[tokio::test]
async fn cimd_fetch_per_ip_limit(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let resource = notes_resource();
    seed_external_resource(ctx, &resource, "Notes MCP", &["notes:read"], true).await;

    let mut fetcher = MapCimdFetcher::new();
    let mut identities = Vec::new();
    for index in 0..10 {
        let client_id = format!("https://client-{index}.example.com");
        fetcher = fetcher.with_failure(
            &client_id,
            herald_core::domain::client::cimd::CimdFetchError::Network,
        );
        identities.push(client_id);
    }
    let over_limit = "https://client-over.example.com";
    fetcher = fetcher.with_document(
        over_limit,
        cimd_document(over_limit, &[EXTERNAL_REDIRECT_URI], None),
    );
    let fetcher = std::sync::Arc::new(fetcher);
    let app = router_with_cimd(ctx, fetcher);
    let code_challenge = compute_code_challenge(&generate_code_verifier());

    for client_id in &identities {
        let state = generate_state();
        let response = cimd_authorize_external(
            &app,
            &realm_id,
            client_id,
            EXTERNAL_REDIRECT_URI,
            &state,
            &code_challenge,
            &resource,
            None,
            "12.9.0.7",
        )
        .await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
    let state = generate_state();
    let response = cimd_authorize_external(
        &app,
        &realm_id,
        over_limit,
        EXTERNAL_REDIRECT_URI,
        &state,
        &code_challenge,
        &resource,
        None,
        "12.9.0.7",
    )
    .await;
    assert_eq!(
        response.status(),
        StatusCode::FOUND,
        "the per-IP CIMD budget is skipped in the test context (enforce_in_dev=false)"
    );
}

#[test_context(TestContext)]
#[tokio::test]
async fn iss_attaches_to_all_redirect_tracks(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let origin = ctx._app_state.public_base_url.trim_end_matches('/');
    let issuer = format!("{origin}/api/oauth/{realm_id}");
    let resource = notes_resource();
    seed_external_resource(ctx, &resource, "Notes MCP", &["notes:read"], true).await;
    let client_id = "https://notes-client.example.com";
    let (session_token, _user_id) = setup_session_user(ctx, "ext-iss@test.com").await;
    let fetcher = std::sync::Arc::new(MapCimdFetcher::new().with_document(
        client_id,
        cimd_document(client_id, &[EXTERNAL_REDIRECT_URI], None),
    ));
    let app = router_with_cimd(ctx, fetcher);
    let code_challenge = compute_code_challenge(&generate_code_verifier());

    let state = generate_state();
    cimd_authorize_external(
        &app,
        &realm_id,
        client_id,
        EXTERNAL_REDIRECT_URI,
        &state,
        &code_challenge,
        &resource,
        Some("notes:read"),
        &unique_ip(67),
    )
    .await;
    let decision = consent_decision_on(
        &app,
        &realm_id,
        &session_token,
        client_id,
        EXTERNAL_REDIRECT_URI,
        &state,
        false,
    )
    .await;
    let body: Value = response_json(decision).await;
    let redirect_to = body["redirect_to"].as_str().expect("deny redirect");
    assert_eq!(
        redirect_query_param(redirect_to, "iss").as_deref(),
        Some(issuer.as_str()),
        "the deny redirect carries the issuer"
    );
    assert_eq!(
        redirect_query_param(redirect_to, "error").as_deref(),
        Some("access_denied")
    );

    // The login entrance completes the flow itself, so its own redirect is
    // the asserted surface.
    let state = generate_state();
    cimd_authorize_external(
        &app,
        &realm_id,
        client_id,
        EXTERNAL_REDIRECT_URI,
        &state,
        &code_challenge,
        &resource,
        Some("notes:read"),
        &unique_ip(68),
    )
    .await;
    let login_response = login_with_oauth(
        ctx,
        &realm_id,
        "ext-iss@test.com",
        "password123",
        client_id,
        EXTERNAL_REDIRECT_URI,
        &state,
    )
    .await;
    assert_eq!(login_response.status(), StatusCode::OK);
    let login_body: Value = response_json(login_response).await;
    let login_redirect = login_body["redirectTo"].as_str().expect("login redirect");
    assert_eq!(
        redirect_query_param(login_redirect, "iss").as_deref(),
        Some(issuer.as_str()),
        "the password login completion redirect carries the issuer"
    );
    assert!(
        extract_auth_code_from_redirect(login_redirect).is_some(),
        "the login completion redirect carries the code"
    );

    let state = generate_state();
    cimd_authorize_external(
        &app,
        &realm_id,
        client_id,
        EXTERNAL_REDIRECT_URI,
        &state,
        &code_challenge,
        &resource,
        Some("notes:read"),
        &unique_ip(73),
    )
    .await;
    let decision = consent_decision_on(
        &app,
        &realm_id,
        &session_token,
        client_id,
        EXTERNAL_REDIRECT_URI,
        &state,
        true,
    )
    .await;
    let body: Value = response_json(decision).await;
    let redirect_to = body["redirect_to"].as_str().expect("approve redirect");
    assert_eq!(
        redirect_query_param(redirect_to, "iss").as_deref(),
        Some(issuer.as_str()),
        "the approve redirect carries the issuer"
    );

    // Browser flow (no resource): the login redirect still attaches iss; the
    // social-downstream data source is unit-covered in helper.rs.
    let (admin_token, admin_user) =
        create_admin_session_with_user(ctx, "ext-iss-admin@test.com", 1800).await;
    grant_realm_admin_role(ctx, &admin_user).await;
    let create_response =
        crate::tests::helpers::oauth_pkce_helpers::create_client_app_with_redirect_uris(
            ctx,
            &realm_id,
            &admin_token,
            "browser-iss-app",
            "Browser Iss App",
            &["https://browser.example/callback"],
        )
        .await;
    assert_eq!(create_response.status(), 201);
    let (_, browser_session) = setup_session_user(ctx, "ext-iss-browser@test.com").await;
    let _ = browser_session;
    let state = generate_state();
    let verifier = generate_code_verifier();
    let response = oauth_authorize_with_mcp(
        ctx,
        &realm_id,
        "browser-iss-app",
        "https://browser.example/callback",
        &state,
        &compute_code_challenge(&verifier),
        "S256",
        None,
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::FOUND);
    let login_response = login_with_oauth(
        ctx,
        &realm_id,
        "ext-iss-browser@test.com",
        "password123",
        "browser-iss-app",
        "https://browser.example/callback",
        &state,
    )
    .await;
    let login_body: Value = response_json(login_response).await;
    let redirect_to = login_body["redirectTo"].as_str().expect("browser redirect");
    assert_eq!(
        redirect_query_param(redirect_to, "iss").as_deref(),
        Some(issuer.as_str()),
        "the browser (no-resource) flow's login redirect carries iss too"
    );
}

#[test_context(TestContext)]
#[tokio::test]
async fn metadata_union_tracks_enabled_entries(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let entry_a = seed_external_resource(
        ctx,
        &notes_resource(),
        "Notes MCP",
        &["notes:read", "common:read"],
        true,
    )
    .await;
    seed_external_resource(
        ctx,
        &calendar_resource(),
        "Calendar MCP",
        &["calendar:read", "common:read"],
        true,
    )
    .await;

    let as_response = fetch_mcp_as_metadata(ctx, &realm_id).await;
    assert_eq!(as_response.status(), StatusCode::OK);
    let as_meta: Value = response_json(as_response).await;
    assert_eq!(
        as_meta["scopes_supported"],
        json!([
            "calendar:read",
            "common:read",
            "mcp:points:read",
            "mcp:profile:read",
            "mcp:subscriptions:read",
            "mcp:transactions:read",
            "notes:read",
            "openid"
        ]),
        "the union is deduped and stable-sorted across openid, self scopes and entries"
    );

    let discovery_response = fetch_oidc_discovery_document(ctx, &realm_id).await;
    assert_eq!(discovery_response.status(), StatusCode::OK);
    let discovery: Value = response_json(discovery_response).await;
    assert_eq!(
        discovery["scopes_supported"], as_meta["scopes_supported"],
        "AS metadata and OIDC discovery advertise the same union (single source function)"
    );

    // The PRM describes the OWN resource only (RFC 9728 semantics) — no
    // entry scopes.
    let prm_response = fetch_mcp_protected_resource_metadata(ctx, &realm_id).await;
    assert_eq!(prm_response.status(), StatusCode::OK);
    let prm: Value = response_json(prm_response).await;
    assert_eq!(
        prm["scopes_supported"],
        json!([
            "mcp:profile:read",
            "mcp:points:read",
            "mcp:transactions:read",
            "mcp:subscriptions:read"
        ]),
        "the PRM stays on the own resource's fixed scope set"
    );

    set_entry_enabled(ctx, entry_a, false).await;
    let as_response = fetch_mcp_as_metadata(ctx, &realm_id).await;
    let as_meta: Value = response_json(as_response).await;
    let scopes: Vec<&str> = as_meta["scopes_supported"]
        .as_array()
        .expect("scopes array")
        .iter()
        .filter_map(|value| value.as_str())
        .collect();
    assert!(
        !scopes.contains(&"notes:read"),
        "disabled entry scopes leave the union"
    );
    assert!(
        scopes.contains(&"common:read"),
        "the still-enabled entry keeps its scopes"
    );
}

// 受众隔离 (PRD §5.2) three ways: (a) an external JWT is structurally
// unusable on Herald faces, (b) an own opaque credential is never a JWT,
// (c) a resource-B JWT names B and refresh retargeting is refused.
#[test_context(TestContext)]
#[tokio::test]
async fn audience_isolation_three_ways(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let resource_a = notes_resource();
    let resource_b = calendar_resource();
    seed_external_resource(ctx, &resource_a, "Notes MCP", &["notes:read"], true).await;
    seed_external_resource(ctx, &resource_b, "Calendar MCP", &["calendar:read"], true).await;
    let client_id = unique_client_id("notes-iso");
    let (session_token, _user_id) = setup_session_user(ctx, "ext-iso@test.com").await;
    ensure_signing_key(ctx).await;

    let tokens_a = obtain_external_cimd_tokens(
        ctx,
        std::sync::Arc::new(MapCimdFetcher::new().with_document(
            &client_id,
            cimd_document(&client_id, &[EXTERNAL_REDIRECT_URI], None),
        )),
        &realm_id,
        &client_id,
        EXTERNAL_REDIRECT_URI,
        &resource_a,
        Some("notes:read"),
        &session_token,
    )
    .await;
    let jwt_a = tokens_a["access_token"]
        .as_str()
        .expect("jwt a")
        .to_string();

    // (a) Isolation by construction: the external JWT has no opaque record
    // for Herald faces to resolve.
    let token_service = RedisBrowserTokenService::new(ctx._app_state.redis_manager.clone());
    let resolved = token_service
        .lookup_access_token(&jwt_a)
        .await
        .expect("opaque lookup succeeds");
    assert!(
        resolved.is_none(),
        "an external JWT must have no bt:at record — its presence would break audience isolation"
    );
    let url = spawn_mcp_server(ctx, &realm_id).await;
    assert!(
        connect_mcp(&url, &jwt_a).await.is_err(),
        "the MCP transport face must reject an external-resource JWT"
    );

    let tokens_b = obtain_external_cimd_tokens(
        ctx,
        std::sync::Arc::new(MapCimdFetcher::new().with_document(
            &client_id,
            cimd_document(&client_id, &[EXTERNAL_REDIRECT_URI], None),
        )),
        &realm_id,
        &client_id,
        EXTERNAL_REDIRECT_URI,
        &resource_b,
        Some("calendar:read"),
        &session_token,
    )
    .await;
    let (_, claims_b) = jwt_parts(tokens_b["access_token"].as_str().expect("jwt b"));
    assert_eq!(
        claims_b["aud"].as_str(),
        Some(resource_b.as_str()),
        "the audience names the exact resource it was issued for"
    );
    assert_ne!(claims_b["aud"].as_str(), Some(resource_a.as_str()));

    let refresh_b = tokens_b["refresh_token"].as_str().expect("refresh b");
    let response =
        mcp_refresh_request(ctx, &realm_id, refresh_b, &client_id, &resource_a, None).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body: Value = response_json(response).await;
    assert_eq!(body["error"], "invalid_target");
}

// User Story: US-MSA-003 场景 1/2/3/4
#[test_context(TestContext)]
#[tokio::test]
async fn external_consent_memory_dimensions(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    ensure_signing_key(ctx).await;
    let resource = notes_resource();
    seed_external_resource(
        ctx,
        &resource,
        "Notes MCP",
        &["notes:read", "notes:write"],
        true,
    )
    .await;
    let client_id = unique_client_id("notes-memory");
    let (session_token, user_id) = setup_session_user(ctx, "ext-memory@test.com").await;
    let fetcher = std::sync::Arc::new(MapCimdFetcher::new().with_document(
        &client_id,
        cimd_document(&client_id, &[EXTERNAL_REDIRECT_URI], None),
    ));
    let app = router_with_cimd(ctx, fetcher);
    let code_verifier = generate_code_verifier();
    let code_challenge = compute_code_challenge(&code_verifier);

    async fn grant_count(ctx: &TestContext, user_id: &str, client_id: &str) -> i64 {
        sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM external_resource_grant WHERE user_id = $1 AND client_id = $2",
        )
        .bind(uuid::Uuid::parse_str(user_id).unwrap())
        .bind(client_id)
        .fetch_one(&ctx._app_state.pool)
        .await
        .unwrap()
    }
    assert_eq!(
        grant_count(ctx, &user_id, &client_id).await,
        0,
        "no memory before the first authorization"
    );

    let state = generate_state();
    cimd_authorize_external(
        &app,
        &realm_id,
        &client_id,
        EXTERNAL_REDIRECT_URI,
        &state,
        &code_challenge,
        &resource,
        Some("notes:read"),
        &unique_ip(69),
    )
    .await;
    let probe = consent_probe_on(
        &app,
        &realm_id,
        &session_token,
        &client_id,
        EXTERNAL_REDIRECT_URI,
        &state,
    )
    .await;
    let probe_body: Value = response_json(probe).await;
    assert_eq!(probe_body["consent_required"].as_bool(), Some(true));
    assert_eq!(probe_body["clientKind"].as_str(), Some("cimd"));
    assert_eq!(probe_body["resourceUri"].as_str(), Some(resource.as_str()));
    assert_eq!(
        probe_body["requestedScopes"],
        json!(["notes:read"]),
        "the probe names the normalized requested scope set"
    );
    assert_eq!(probe_body["grantedScopes"], Value::Null);

    let decision = consent_decision_on(
        &app,
        &realm_id,
        &session_token,
        &client_id,
        EXTERNAL_REDIRECT_URI,
        &state,
        true,
    )
    .await;
    assert_eq!(decision.status(), StatusCode::OK);
    // The grant row is persisted by the exchange, not the decision —
    // complete the chain before counting.
    let decision_body: Value = response_json(decision).await;
    let code = extract_auth_code_from_redirect(decision_body["redirect_to"].as_str().expect("rt"))
        .expect("code");
    let token_response = exchange_external_code(
        &app,
        &realm_id,
        &code,
        EXTERNAL_REDIRECT_URI,
        &client_id,
        &code_verifier,
        &resource,
    )
    .await;
    assert_eq!(
        token_response.status(),
        StatusCode::OK,
        "the first external exchange must succeed"
    );
    assert_eq!(
        grant_count(ctx, &user_id, &client_id).await,
        1,
        "the exchange recorded the resource-scoped grant"
    );

    let state = generate_state();
    cimd_authorize_external(
        &app,
        &realm_id,
        &client_id,
        EXTERNAL_REDIRECT_URI,
        &state,
        &code_challenge,
        &resource,
        Some("notes:read"),
        &unique_ip(70),
    )
    .await;
    let probe = consent_probe_on(
        &app,
        &realm_id,
        &session_token,
        &client_id,
        EXTERNAL_REDIRECT_URI,
        &state,
    )
    .await;
    let probe_body: Value = response_json(probe).await;
    assert_eq!(
        probe_body["consent_required"].as_bool(),
        Some(false),
        "a scope subset of the remembered grant is silent (US-MSA-003 scenario 2)"
    );
    assert_eq!(probe_body["grantedScopes"], json!(["notes:read"]));

    let state = generate_state();
    cimd_authorize_external(
        &app,
        &realm_id,
        &client_id,
        EXTERNAL_REDIRECT_URI,
        &state,
        &code_challenge,
        &resource,
        Some("notes:read notes:write"),
        &unique_ip(71),
    )
    .await;
    let probe = consent_probe_on(
        &app,
        &realm_id,
        &session_token,
        &client_id,
        EXTERNAL_REDIRECT_URI,
        &state,
    )
    .await;
    let probe_body: Value = response_json(probe).await;
    assert_eq!(
        probe_body["consent_required"].as_bool(),
        Some(true),
        "a larger scope must re-confirm (US-MSA-003 scenario 3)"
    );
    assert_eq!(probe_body["grantedScopes"], json!(["notes:read"]));
    let decision = consent_decision_on(
        &app,
        &realm_id,
        &session_token,
        &client_id,
        EXTERNAL_REDIRECT_URI,
        &state,
        true,
    )
    .await;
    assert_eq!(decision.status(), StatusCode::OK);
    let decision_body: Value = response_json(decision).await;
    let code = extract_auth_code_from_redirect(decision_body["redirect_to"].as_str().expect("rt"))
        .expect("code");
    let token_response = exchange_external_code(
        &app,
        &realm_id,
        &code,
        EXTERNAL_REDIRECT_URI,
        &client_id,
        &code_verifier,
        &resource,
    )
    .await;
    assert_eq!(
        token_response.status(),
        StatusCode::OK,
        "the expansion exchange must succeed"
    );
    let scopes: Vec<String> = sqlx::query_scalar::<_, serde_json::Value>(
        "SELECT granted_scopes FROM external_resource_grant WHERE user_id = $1 AND client_id = $2 AND resource_uri = $3",
    )
    .bind(uuid::Uuid::parse_str(&user_id).unwrap())
    .bind(client_id)
    .bind(&resource)
    .fetch_one(&ctx._app_state.pool)
    .await
    .unwrap()
    .as_array()
    .expect("scope array")
    .iter()
    .filter_map(|value| value.as_str().map(str::to_string))
    .collect();
    assert_eq!(
        scopes,
        vec!["notes:read", "notes:write"],
        "the memory grows monotonically to the union"
    );
}

// A prior browser-flow approval never transfers across resources: the first
// authorization on a new external resource re-confirms (user_client_grant is
// boolean; PRD §4.1, US-MSA-003 scenario 3).
#[test_context(TestContext)]
#[tokio::test]
async fn external_consent_registered_client_reconfirms_new_resource(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    ensure_signing_key(ctx).await;

    let (admin_token, admin_user) =
        create_admin_session_with_user(ctx, "ext-remember-admin@test.com", 1800).await;
    grant_realm_admin_role(ctx, &admin_user).await;
    let create_response =
        crate::tests::helpers::oauth_pkce_helpers::create_client_app_with_redirect_uris(
            ctx,
            &realm_id,
            &admin_token,
            "remember-app",
            "Remember App",
            &[EXTERNAL_REDIRECT_URI],
        )
        .await;
    assert_eq!(create_response.status(), 201);

    let (session_token, _user_id) = setup_session_user(ctx, "ext-remember@test.com").await;
    let verifier = generate_code_verifier();
    let challenge = compute_code_challenge(&verifier);
    let state = generate_state();
    let response = oauth_authorize(
        ctx,
        &realm_id,
        "remember-app",
        EXTERNAL_REDIRECT_URI,
        &state,
        &challenge,
        "S256",
    )
    .await;
    assert_eq!(response.status(), StatusCode::FOUND);
    let login_response = login_with_oauth(
        ctx,
        &realm_id,
        "ext-remember@test.com",
        "password123",
        "remember-app",
        EXTERNAL_REDIRECT_URI,
        &state,
    )
    .await;
    assert_eq!(login_response.status(), StatusCode::OK);
    let login_body: Value = response_json(login_response).await;
    let code =
        extract_auth_code_from_redirect(login_body["redirectTo"].as_str().expect("redirect"))
            .expect("code");
    let exchange = oauth_token_exchange(
        ctx,
        &realm_id,
        "authorization_code",
        &code,
        EXTERNAL_REDIRECT_URI,
        "remember-app",
        &verifier,
    )
    .await;
    assert_eq!(exchange.status(), StatusCode::OK);

    let resource = notes_resource();
    seed_external_resource(ctx, &resource, "Notes MCP", &["notes:read"], true).await;
    let app = ctx.create_unified_test_router();
    let state = generate_state();
    let challenge = compute_code_challenge(&generate_code_verifier());
    let response = cimd_authorize_external(
        &app,
        &realm_id,
        "remember-app",
        EXTERNAL_REDIRECT_URI,
        &state,
        &challenge,
        &resource,
        Some("notes:read"),
        &unique_ip(74),
    )
    .await;
    assert_eq!(response.status(), StatusCode::FOUND);
    let probe = consent_probe_on(
        &app,
        &realm_id,
        &session_token,
        "remember-app",
        EXTERNAL_REDIRECT_URI,
        &state,
    )
    .await;
    assert_eq!(probe.status(), StatusCode::OK);
    let probe_body: Value = response_json(probe).await;
    assert_eq!(
        probe_body["consent_required"].as_bool(),
        Some(true),
        "a new external resource re-confirms even with a boolean browser-flow grant (PRD §4.1); got {probe_body}"
    );
    assert_eq!(probe_body["clientKind"].as_str(), Some("registered"));
    assert_eq!(probe_body["grantedScopes"], Value::Null);
}

// User Story: US-MSA-003 场景 1 + PRD §5.2 统一资格
#[test_context(TestContext)]
#[tokio::test]
async fn unified_eligibility_cimd_own_resource_and_manual_client(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let canonical = mcp_canonical_resource(ctx, &realm_id);
    let client_id = unique_client_id("own-client");
    let (session_token, _user_id) = setup_session_user(ctx, "ext-own@test.com").await;
    ensure_mcp_client_enabled(ctx).await;
    ensure_signing_key(ctx).await;

    let fetcher = std::sync::Arc::new(MapCimdFetcher::new().with_document(
        &client_id,
        cimd_document(&client_id, &["http://localhost/callback"], None),
    ));
    let app = router_with_cimd(ctx, fetcher);
    let redirect_uri = "http://localhost:44555/callback";
    let code_verifier = generate_code_verifier();
    let code_challenge = compute_code_challenge(&code_verifier);
    let state = generate_state();

    let authorize_response = cimd_authorize_external(
        &app,
        &realm_id,
        &client_id,
        redirect_uri,
        &state,
        &code_challenge,
        &canonical,
        Some("mcp:profile:read"),
        &unique_ip(72),
    )
    .await;
    assert_eq!(
        authorize_response.status(),
        StatusCode::FOUND,
        "the own canonical resource accepts a CIMD client (DEC-005)"
    );
    let decision = consent_decision_on(
        &app,
        &realm_id,
        &session_token,
        &client_id,
        redirect_uri,
        &state,
        true,
    )
    .await;
    assert_eq!(decision.status(), StatusCode::OK);
    let decision_body: Value = response_json(decision).await;
    let code = extract_auth_code_from_redirect(decision_body["redirect_to"].as_str().expect("rt"))
        .expect("code");

    let token_response = exchange_external_code(
        &app,
        &realm_id,
        &code,
        redirect_uri,
        &client_id,
        &code_verifier,
        &canonical,
    )
    .await;
    assert_eq!(
        token_response.status(),
        StatusCode::OK,
        "the own-canonical CIMD exchange succeeds"
    );
    let tokens: Value = response_json(token_response).await;
    assert_eq!(
        tokens["scope"].as_str(),
        Some("mcp:profile:read"),
        "own-canonical grants ride the fixed self-face scope contract"
    );
    let opaque_token = tokens["access_token"]
        .as_str()
        .expect("opaque access")
        .to_string();

    let token_service = RedisBrowserTokenService::new(ctx._app_state.redis_manager.clone());
    let resolved = token_service
        .lookup_access_token(&opaque_token)
        .await
        .expect("opaque lookup")
        .expect("own-canonical CIMD credentials are opaque and lookup-able");
    assert_eq!(
        resolved.cimd_client_id.as_deref(),
        Some(client_id.as_str()),
        "the middleware branch resolves the client from cimd_client_id"
    );

    let url = spawn_mcp_server(ctx, &realm_id).await;
    let mut client = connect_mcp(&url, &opaque_token)
        .await
        .expect("the CIMD own-canonical credential must open the MCP transport");
    let result = call_tool(&client, "get_my_profile", json!({})).await;
    assert_eq!(
        result.is_error,
        Some(false),
        "the self tool must answer under the CIMD-issued credential"
    );
    client
        .close()
        .await
        .expect("rmcp client close is best-effort");

    let (admin_token, manual_admin_user) =
        create_admin_session_with_user(ctx, "ext-manual-admin@test.com", 1800).await;
    grant_realm_admin_role(ctx, &manual_admin_user).await;
    let create_response =
        crate::tests::helpers::oauth_pkce_helpers::create_client_app_with_redirect_uris(
            ctx,
            &realm_id,
            &admin_token,
            "manual-external-app",
            "Manual External App",
            &[EXTERNAL_REDIRECT_URI],
        )
        .await;
    assert_eq!(create_response.status(), 201);

    let resource = notes_resource();
    seed_external_resource(ctx, &resource, "Notes MCP", &["notes:read"], true).await;
    let (manual_session, _manual_user) = setup_session_user(ctx, "ext-manual@test.com").await;
    let manual_tokens = obtain_external_tokens_for_registered_client(
        ctx,
        &realm_id,
        "manual-external-app",
        EXTERNAL_REDIRECT_URI,
        &resource,
        Some("notes:read"),
        &manual_session,
    )
    .await;
    let (_, claims) = jwt_parts(manual_tokens["access_token"].as_str().expect("manual jwt"));
    assert_eq!(
        claims["client_id"].as_str(),
        Some("manual-external-app"),
        "the registered client_id rides the JWT claims verbatim"
    );
}

// User Story: US-MSA-001 场景 1/3/4 + US-MSA-002 场景 1/2/4
#[test_context(TestContext)]
#[tokio::test]
async fn management_endpoints_crud_permissions_and_generation(ctx: &mut TestContext) {
    let (admin_token, admin_user) =
        create_admin_session_with_user(ctx, "ext-admin@test.com", 1800).await;
    grant_realm_admin_role(ctx, &admin_user).await;

    let (view_token, view_user) =
        create_admin_session_with_user(ctx, "ext-view@test.com", 1800).await;
    grant_single_permission(ctx, &view_user, "settings", "view").await;
    let (none_token, none_user) =
        create_admin_session_with_user(ctx, "ext-none@test.com", 1800).await;
    let _ = none_user;

    let create_response = mcp_resources_admin_request(
        ctx,
        &admin_token,
        "POST",
        "/api/mcp-resources",
        Some(
            json!({
                "resourceUri": notes_resource(),
                "displayName": "Notes MCP",
                "scopes": ["notes:read", "notes:read"],
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(create_response.status(), StatusCode::CREATED);
    let created: Value = response_json(create_response).await;
    assert_eq!(
        created["resourceUri"].as_str(),
        Some(notes_resource().as_str())
    );
    assert_eq!(created["enabled"].as_bool(), Some(true));
    assert_eq!(
        created["scopes"],
        json!(["notes:read"]),
        "duplicate scope tokens dedupe on the write path"
    );
    let entry_id: uuid::Uuid = created["id"].as_str().expect("id").parse().unwrap();
    assert_eq!(entry_generation(ctx, entry_id).await, 0);

    let duplicate_response = mcp_resources_admin_request(
        ctx,
        &admin_token,
        "POST",
        "/api/mcp-resources",
        Some(
            json!({
                "resourceUri": notes_resource(),
                "displayName": "Duplicate",
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(
        duplicate_response.status(),
        StatusCode::BAD_REQUEST,
        "a duplicate resourceUri is a 400 per the C1 contract"
    );

    let non_https = mcp_resources_admin_request(
        ctx,
        &admin_token,
        "POST",
        "/api/mcp-resources",
        Some(
            json!({
                "resourceUri": "http://insecure.example.com/mcp",
                "displayName": "Insecure",
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(non_https.status(), StatusCode::BAD_REQUEST);

    // deny_unknown_fields refuses resourceUri at the DTO layer (422, not 400).
    let immutable_response = mcp_resources_admin_request(
        ctx,
        &admin_token,
        "PUT",
        &format!("/api/mcp-resources/{entry_id}"),
        Some(
            json!({
                "resourceUri": "https://moved.example.com/mcp",
            })
            .to_string(),
        ),
    )
    .await;
    assert_eq!(
        immutable_response.status(),
        StatusCode::UNPROCESSABLE_ENTITY,
        "resourceUri is immutable after creation (unknown field on the PUT DTO)"
    );

    let list =
        mcp_resources_admin_request(ctx, &view_token, "GET", "/api/mcp-resources", None).await;
    assert_eq!(list.status(), StatusCode::OK);
    let write = mcp_resources_admin_request(
        ctx,
        &view_token,
        "POST",
        "/api/mcp-resources",
        Some(json!({"resourceUri": calendar_resource(), "displayName": "C"}).to_string()),
    )
    .await;
    assert_eq!(write.status(), StatusCode::FORBIDDEN);
    let no_list =
        mcp_resources_admin_request(ctx, &none_token, "GET", "/api/mcp-resources", None).await;
    assert_eq!(no_list.status(), StatusCode::FORBIDDEN);

    let disable = mcp_resources_admin_request(
        ctx,
        &admin_token,
        "PUT",
        &format!("/api/mcp-resources/{entry_id}"),
        Some(json!({"enabled": false}).to_string()),
    )
    .await;
    assert_eq!(disable.status(), StatusCode::OK);
    let disabled: Value = response_json(disable).await;
    assert_eq!(disabled["enabled"].as_bool(), Some(false));
    let generation_after_disable = entry_generation(ctx, entry_id).await;
    assert_eq!(generation_after_disable, 1, "disable bumps the generation");

    let reenable = mcp_resources_admin_request(
        ctx,
        &admin_token,
        "PUT",
        &format!("/api/mcp-resources/{entry_id}"),
        Some(json!({"enabled": true}).to_string()),
    )
    .await;
    assert_eq!(reenable.status(), StatusCode::OK);
    assert_eq!(
        entry_generation(ctx, entry_id).await,
        1,
        "re-enable never bumps the generation — pre-disable families stay dead"
    );

    assert!(count_audit_actions(ctx, "mcp_resource.create").await >= 1);
    assert!(count_audit_actions(ctx, "mcp_resource.update").await >= 1);

    let delete = mcp_resources_admin_request(
        ctx,
        &admin_token,
        "DELETE",
        &format!("/api/mcp-resources/{entry_id}"),
        None,
    )
    .await;
    assert_eq!(delete.status(), StatusCode::NO_CONTENT);
    let remaining: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM external_mcp_resource WHERE id = $1")
            .bind(entry_id)
            .fetch_one(&ctx._app_state.pool)
            .await
            .unwrap();
    assert_eq!(remaining, 0);
    assert!(count_audit_actions(ctx, "mcp_resource.delete").await >= 1);

    let unknown = mcp_resources_admin_request(
        ctx,
        &admin_token,
        "DELETE",
        &format!("/api/mcp-resources/{}", uuid::Uuid::now_v7()),
        None,
    )
    .await;
    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
}

// Flow branching: ① a browser-class client with a whitelisted resource
// authorizes (unified eligibility), ② herald-mcp without a resource still
// reads invalid_target via the redirect.
#[test_context(TestContext)]
#[tokio::test]
async fn flow_branching_regression_faces(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    ensure_mcp_client_enabled(ctx).await;
    ensure_signing_key(ctx).await;

    // ② herald-mcp without resource → invalid_target redirect.
    let verifier = generate_code_verifier();
    let state = generate_state();
    let response = oauth_authorize_with_mcp(
        ctx,
        &realm_id,
        "herald-mcp",
        "http://localhost:45665/callback",
        &state,
        &compute_code_challenge(&verifier),
        "S256",
        None,
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::FOUND);
    let location = response
        .headers()
        .get(header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .expect("location")
        .to_string();
    assert_eq!(
        redirect_query_param(&location, "error").as_deref(),
        Some("invalid_target")
    );

    // ① A browser-class client carrying its own whitelisted resource enters
    // the resource flow (unified eligibility, not a 400).
    let (admin_token, branch_admin_user) =
        create_admin_session_with_user(ctx, "ext-branch-admin@test.com", 1800).await;
    grant_realm_admin_role(ctx, &branch_admin_user).await;
    let create_response =
        crate::tests::helpers::oauth_pkce_helpers::create_client_app_with_redirect_uris(
            ctx,
            &realm_id,
            &admin_token,
            "branch-app",
            "Branch App",
            &[EXTERNAL_REDIRECT_URI],
        )
        .await;
    assert_eq!(create_response.status(), 201);
    let resource = notes_resource();
    seed_external_resource(ctx, &resource, "Notes MCP", &["notes:read"], true).await;
    let (session_token, _user) = setup_session_user(ctx, "ext-branch@test.com").await;
    let tokens = obtain_external_tokens_for_registered_client(
        ctx,
        &realm_id,
        "branch-app",
        EXTERNAL_REDIRECT_URI,
        &resource,
        Some("notes:read"),
        &session_token,
    )
    .await;
    let (_, claims) = jwt_parts(tokens["access_token"].as_str().expect("jwt"));
    assert_eq!(claims["aud"].as_str(), Some(resource.as_str()));
}
