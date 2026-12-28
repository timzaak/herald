// /mcp/{realmId} end-to-end after the API-Key→OAuth migration: real rmcp client (Streamable HTTP) over an ephemeral TCP listener for success paths;
// raw HTTP POSTs pin transport-side contracts before rmcp (RFC 9728 challenges, strict envelope preflight, per-user rate limit, body ceiling).
// Coverage map: docs/user-stories/integration/mcp-server.md. Tests are independent (schema-isolated contexts).

use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use rmcp::model::{CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock};
use rmcp::service::{ClientInitializeError, RoleClient, RunningService, ServiceExt as _};
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use serde_json::{Value, json};
use test_context::test_context;
use tower::ServiceExt;

use crate::tests::helpers::auth_helpers::{create_admin_session_with_user, grant_realm_admin_role};
use crate::tests::helpers::client_helpers::create_test_api_key;
use crate::tests::helpers::mcp_oauth_helpers::{
    MCP_ALL_SCOPES, MCP_PROFILE_SCOPE, browser_refresh_request, mcp_canonical_resource,
    mcp_prm_url, mcp_refresh_request, obtain_mcp_tokens,
};
use crate::tests::helpers::oauth_pkce_helpers::{
    compute_code_challenge, extract_auth_code_from_redirect, generate_code_verifier,
    generate_state, login_with_oauth, oauth_authorize, oauth_token_exchange,
};
use crate::tests::helpers::rbac_helpers::grant_mcp_user_permission;
use crate::tests::helpers::subscription_test_helpers::create_test_subscription_for_user;
use crate::tests::helpers::test_setup_helpers::{create_test_user, login_user};
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use herald_core::domain::authentication::BrowserTokenService;

type McpClient = RunningService<RoleClient, ()>;

/// Spawns the full production router on an ephemeral loopback port and returns the MCP base URL; the rmcp transport needs a real URL (oneshot cannot host it).
async fn spawn_mcp_server(ctx: &TestContext) -> String {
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
    format!("http://{addr}/mcp")
}

/// Connects an rmcp client authenticated with an MCP OAuth access token; auth_header takes the bare token (transport renders Authorization: Bearer on every request).
#[allow(clippy::result_large_err)]
async fn connect_mcp(url: &str, access_token: &str) -> Result<McpClient, ClientInitializeError> {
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

fn result_text(result: &CallToolResult) -> String {
    match result.content.first() {
        Some(ContentBlock::Text(text)) => text.text.clone(),
        other => panic!("expected text content block, got {other:?}"),
    }
}

fn result_json(result: &CallToolResult) -> serde_json::Value {
    serde_json::from_str(&result_text(result)).expect("tool output is valid JSON")
}

fn assert_tool_error(result: &CallToolResult, code: &str) {
    assert_eq!(
        result.is_error,
        Some(true),
        "expected isError=true, content: {}",
        result_text(result)
    );
    let text = result_text(result);
    assert!(
        text.starts_with(&format!("{code}: ")),
        "expected '{code}: ' prefix, got: {text}"
    );
}

fn tool_call_envelope(name: &str, arguments: serde_json::Value) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": name, "arguments": arguments },
    })
    .to_string()
}

/// Raw POST against the spawned MCP server; pins status/headers/body of transport-side contracts. The Accept header satisfies streamable-HTTP content negotiation —
/// without it rmcp answers 406 before any tool runs, masking the contract under test.
async fn raw_mcp_post(
    url: &str,
    authorization: Option<&str>,
    api_key: Option<&str>,
    body: String,
) -> rmcp_test_reqwest::Response {
    let mut request = rmcp_test_reqwest::Client::new()
        .post(url)
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream");
    if let Some(token) = authorization {
        request = request.header("authorization", format!("Bearer {token}"));
    }
    if let Some(key) = api_key {
        request = request.header("x-api-key", key);
    }
    request
        .body(body)
        .send()
        .await
        .expect("request must complete")
}

async fn response_body(response: rmcp_test_reqwest::Response) -> Value {
    let text = response.text().await.expect("body must be readable");
    serde_json::from_str(&text).unwrap_or_else(|error| {
        panic!("expected a JSON body, got '{text}' ({error})");
    })
}

/// Proves a token is live on the MCP face via a full rmcp round-trip (initialize → get_my_profile); a bare tools/call is refused 422 (initialize must be first), so raw POST cannot make this claim.
async fn mcp_token_works(url: &str, token: &str) -> bool {
    let Ok(mut client) = connect_mcp(url, token).await else {
        return false;
    };
    let result = call_tool(&client, "get_my_profile", json!({})).await;
    let works = result.is_error == Some(false);
    let _ = client.close().await;
    works
}

/// Dead-credential counterpart: the middleware 401 challenge surfaces as a client-initialize transport error.
async fn mcp_token_is_dead(url: &str, token: &str) -> bool {
    connect_mcp(url, token).await.is_err()
}

fn www_authenticate(response: &rmcp_test_reqwest::Response) -> String {
    response
        .headers()
        .get("www-authenticate")
        .and_then(|value| value.to_str().ok())
        .expect("challenge responses must carry WWW-Authenticate")
        .to_string()
}

async fn seed_audit_event(ctx: &TestContext, category: &str, action: &str, actor_id: &str) {
    sqlx::query(
        "INSERT INTO audit_events (id, realm_id, category, action, actor_id, target_type, target_id, result, created_at)
         VALUES ($1, $2, $3, $4, $5, 'user', $6, 'success', NOW())",
    )
    .bind(uuid::Uuid::now_v7())
    .bind(&ctx._realm_id)
    .bind(category)
    .bind(action)
    .bind(actor_id)
    .bind(uuid::Uuid::now_v7().to_string())
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to seed audit event");
}

async fn seed_user_subscription(
    ctx: &mut TestContext,
    realm_id: &str,
    user_id: uuid::Uuid,
    entitlement_key: &str,
    status: &str,
    age_hours: i32,
) -> uuid::Uuid {
    let subscription_id = create_test_subscription_for_user(
        ctx,
        realm_id,
        user_id,
        entitlement_key,
        &format!("price_{entitlement_key}"),
        "creem",
        status,
    )
    .await;

    sqlx::query(
        "UPDATE subscription SET created_at = NOW() - make_interval(hours => $1) WHERE id = $2",
    )
    .bind(age_hours)
    .bind(subscription_id)
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to backdate subscription");
    subscription_id
}

async fn herald_mcp_client_app_id(ctx: &TestContext, realm_id: &str) -> uuid::Uuid {
    sqlx::query_scalar("SELECT id FROM client_app WHERE realm_id = $1 AND client_id = 'herald-mcp'")
        .bind(realm_id)
        .fetch_one(&ctx._app_state.pool)
        .await
        .expect("the per-realm built-in herald-mcp client must exist")
}

async fn set_herald_mcp_enabled(
    ctx: &TestContext,
    admin_token: &str,
    client_app_id: uuid::Uuid,
    enabled: bool,
) {
    let request = Request::builder()
        .method("PUT")
        .uri(format!("/api/client/{client_app_id}"))
        .header("content-type", "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
        .body(Body::from(json!({ "enabled": enabled }).to_string()))
        .unwrap();
    let response = ctx
        .create_unified_test_router()
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "admin {enabled} update on the built-in MCP client must succeed"
    );
}

// Discovery is never filtered by the caller's permissions; the agent can see (and be told it lacks) management tools.
// US-MCP-001
#[test_context(TestContext)]
#[tokio::test]
async fn mcp_connect_lists_all_nine_tools(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let email = "mcp-connect@test.com";
    let password = "password123";
    let _user_id = create_test_user(ctx, email, password).await;
    let tokens = obtain_mcp_tokens(ctx, &realm_id, email, password, Some(MCP_ALL_SCOPES)).await;

    let url = format!("{}/{}", spawn_mcp_server(ctx).await, realm_id);
    let mut client = connect_mcp(&url, &tokens.access_token)
        .await
        .expect("connect with a valid MCP OAuth token must succeed");

    let tools = client
        .list_tools(None)
        .await
        .expect("tools/list must succeed after initialize");

    let mut names: Vec<&str> = tools.tools.iter().map(|t| t.name.as_ref()).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        vec![
            "get_my_points_balance",
            "get_my_profile",
            "get_points_balance",
            "get_realm_config_status",
            "list_audit_logs",
            "list_my_points_transactions",
            "list_my_subscriptions",
            "list_points_transactions",
            "query_users",
        ],
        "the tool list must be exactly the nine read-only tools"
    );

    let _ = client.close().await;
}

// (c) genuine browser token from the normal PKCE flow, (d) Client API Key in X-API-Key form, (e) in Bearer form:
// the API-Key parsing path is gone and a browser credential is just another wrong-audience token (RFC 9728 protected-resource metadata).
// US-MCP-001
#[test_context(TestContext)]
#[tokio::test]
async fn mcp_unauthorized_challenges_for_non_mcp_credentials(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let origin = ctx
        ._app_state
        .public_base_url
        .trim_end_matches('/')
        .to_string();
    let prm = mcp_prm_url(ctx, &realm_id);
    let url = format!("{}/{}", spawn_mcp_server(ctx).await, realm_id);
    let envelope = tool_call_envelope("get_my_profile", json!({}));

    let response = raw_mcp_post(&url, None, None, envelope.clone()).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        www_authenticate(&response),
        format!(r#"Bearer resource_metadata="{prm}", scope="mcp:profile:read""#),
        "the missing-token challenge must carry the PRM and the minimal scope hint"
    );

    let response = raw_mcp_post(&url, Some("not-a-real-token"), None, envelope.clone()).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        www_authenticate(&response),
        format!(r#"Bearer resource_metadata="{prm}", error="invalid_token""#),
        "a presented-but-invalid token must be challenged with invalid_token"
    );

    let email = "mcp-browser-token@test.com";
    let password = "password123";
    let _user_id = create_test_user(ctx, email, password).await;
    let browser_redirect_uri = format!("{origin}/callback");
    let code_verifier = generate_code_verifier();
    let code_challenge = compute_code_challenge(&code_verifier);
    let state = generate_state();
    let authorize_response = oauth_authorize(
        ctx,
        &realm_id,
        "admin-web-console",
        &browser_redirect_uri,
        &state,
        &code_challenge,
        "S256",
    )
    .await;
    assert_eq!(authorize_response.status(), StatusCode::FOUND);
    let login_response = login_with_oauth(
        ctx,
        &realm_id,
        email,
        password,
        "admin-web-console",
        &browser_redirect_uri,
        &state,
    )
    .await;
    assert_eq!(login_response.status(), StatusCode::OK);
    let login_json: Value = crate::tests::response_json(login_response).await;
    let redirect_to = login_json["redirectTo"].as_str().expect("redirectTo");
    let code = extract_auth_code_from_redirect(redirect_to).expect("auth code");
    let token_response = oauth_token_exchange(
        ctx,
        &realm_id,
        "authorization_code",
        &code,
        &browser_redirect_uri,
        "admin-web-console",
        &code_verifier,
    )
    .await;
    assert_eq!(token_response.status(), StatusCode::OK);
    let token_json: Value = crate::tests::response_json(token_response).await;
    let browser_token = token_json["access_token"].as_str().expect("browser token");

    let response = raw_mcp_post(&url, Some(browser_token), None, envelope.clone()).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        www_authenticate(&response),
        format!(r#"Bearer resource_metadata="{prm}", error="invalid_token""#),
        "a browser credential must read as invalid on the MCP face"
    );

    let (api_key, _entity) = create_test_api_key(ctx, "mcp-legacy-key", true, None).await;

    let response = raw_mcp_post(&url, None, Some(&api_key), envelope.clone()).await;
    assert_eq!(
        response.status(),
        StatusCode::UNAUTHORIZED,
        "X-API-Key must not authenticate on the MCP face"
    );
    assert_eq!(
        www_authenticate(&response),
        format!(r#"Bearer resource_metadata="{prm}", scope="mcp:profile:read""#),
        "a key-only request is the missing-credential bootstrap case"
    );

    let response = raw_mcp_post(&url, Some(&api_key), None, envelope).await;
    assert_eq!(
        response.status(),
        StatusCode::UNAUTHORIZED,
        "a Bearer sk-... API key must not authenticate on the MCP face"
    );
    assert_eq!(
        www_authenticate(&response),
        format!(r#"Bearer resource_metadata="{prm}", error="invalid_token""#)
    );
}

// A nonexistent tenant bootstraps an authorization flow — 404 can never be mistaken for an authentication verdict.
// US-MCP-001
#[test_context(TestContext)]
#[tokio::test]
async fn mcp_unknown_realm_returns_404(ctx: &mut TestContext) {
    let url = format!(
        "{}/no-such-realm-{}",
        spawn_mcp_server(ctx).await,
        uuid::Uuid::now_v7().simple()
    );
    let response = raw_mcp_post(&url, None, None, tool_call_envelope("ping", json!({}))).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let body = response_body(response).await;
    assert_eq!(body["error"], "not_found");
}

// Scope preflight fires BEFORE any business read (403 challenge, never a 200 tool message) while the same token calling get_my_profile succeeds;
// batch/duplicate-key/non-JSON envelopes are rejected whole with 400 invalid_request — the strict preflight closes interpretation gaps with rmcp's typed parse.
// US-MCP-008
#[test_context(TestContext)]
#[tokio::test]
async fn mcp_scope_preflight_challenges_and_envelope_rejections(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let prm = mcp_prm_url(ctx, &realm_id);
    let email = "mcp-preflight@test.com";
    let password = "password123";
    let _user_id = create_test_user(ctx, email, password).await;
    let tokens = obtain_mcp_tokens(ctx, &realm_id, email, password, Some(MCP_PROFILE_SCOPE)).await;

    let url = format!("{}/{}", spawn_mcp_server(ctx).await, realm_id);

    let response = raw_mcp_post(
        &url,
        Some(&tokens.access_token),
        None,
        tool_call_envelope("get_my_points_balance", json!({})),
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        www_authenticate(&response),
        format!(
            r#"Bearer resource_metadata="{prm}", error="insufficient_scope", scope="mcp:points:read""#
        ),
        "the challenge must name the exact missing scope and the PRM"
    );
    let body = response_body(response).await;
    assert_eq!(body["error"], "insufficient_scope");
    let keys: Vec<&str> = body
        .as_object()
        .expect("challenge body is a JSON object")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        vec!["error", "error_description"],
        "a scope challenge must carry no business payload: {body}"
    );

    let mut client = connect_mcp(&url, &tokens.access_token)
        .await
        .expect("profile-only token must connect");
    let profile = call_tool(&client, "get_my_profile", json!({})).await;
    assert_eq!(profile.is_error, Some(false));
    assert_eq!(result_json(&profile)["email"], email);

    let batch = json!([
        { "jsonrpc": "2.0", "id": 1, "method": "tools/list" },
        { "jsonrpc": "2.0", "id": 2, "method": "ping" }
    ])
    .to_string();
    let response = raw_mcp_post(&url, Some(&tokens.access_token), None, batch).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = response_body(response).await;
    assert_eq!(body["error"], "invalid_request");

    let duplicated_envelope =
        r#"{"jsonrpc":"2.0","jsonrpc":"2.0","id":1,"method":"ping"}"#.to_string();
    let response = raw_mcp_post(&url, Some(&tokens.access_token), None, duplicated_envelope).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(response_body(response).await["error"], "invalid_request");

    let duplicated_params = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"get_my_profile","name":"query_users","arguments":{}}}"#.to_string();
    let response = raw_mcp_post(&url, Some(&tokens.access_token), None, duplicated_params).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(response_body(response).await["error"], "invalid_request");

    let response = raw_mcp_post(
        &url,
        Some(&tokens.access_token),
        None,
        "not json".to_string(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(response_body(response).await["error"], "invalid_request");

    let _ = client.close().await;
}

// Admin-face RBAC: users.view alone (least-privilege console viewer).
// US-MCP-002
#[test_context(TestContext)]
#[tokio::test]
async fn mcp_query_users_succeeds_with_view_only_permission(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let email = "mcp-users-viewer@test.com";
    let password = "password123";
    let actor_id = create_test_user(ctx, email, password).await;
    grant_mcp_user_permission(ctx, actor_id, "users", "view").await;

    let target_email = "mcp-users-target@test.com";
    let target_id = create_test_user(ctx, target_email, "password123").await;

    let tokens = obtain_mcp_tokens(ctx, &realm_id, email, password, Some(MCP_ALL_SCOPES)).await;
    let url = format!("{}/{}", spawn_mcp_server(ctx).await, realm_id);
    let mut client = connect_mcp(&url, &tokens.access_token)
        .await
        .expect("connect");

    let list = call_tool(
        &client,
        "query_users",
        json!({ "page": 1, "pageSize": 100 }),
    )
    .await;
    assert_eq!(list.is_error, Some(false), "list must succeed");
    let list_body = result_json(&list);
    let users = list_body["users"].as_array().expect("users array");
    assert!(
        users
            .iter()
            .any(|u| u["id"].as_str() == Some(target_id.to_string().as_str())),
        "the seeded target must appear: {list_body}"
    );

    let detail = call_tool(
        &client,
        "query_users",
        json!({ "userId": target_id.to_string() }),
    )
    .await;
    assert_eq!(detail.is_error, Some(false), "detail must succeed");
    let user = &result_json(&detail)["users"][0];
    assert_eq!(user["id"].as_str(), Some(target_id.to_string().as_str()));
    assert_eq!(user["email"].as_str(), Some(target_email));
    for field in ["nickname", "status", "createdAt"] {
        assert!(
            user.get(field).is_some(),
            "detail must include {field}: {user}"
        );
    }

    let _ = client.close().await;
}

// Denial guidance points at the missing permission and the realm administrator — the agent can relay the remedy instead of retrying login or widening scopes.
// US-MCP-002/003/004/005/006
#[test_context(TestContext)]
#[tokio::test]
async fn mcp_admin_tool_denial_guides_to_realm_administrator(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let email = "mcp-no-roles@test.com";
    let password = "password123";
    let _user_id = create_test_user(ctx, email, password).await;

    let tokens = obtain_mcp_tokens(ctx, &realm_id, email, password, Some(MCP_ALL_SCOPES)).await;
    let url = format!("{}/{}", spawn_mcp_server(ctx).await, realm_id);
    let mut client = connect_mcp(&url, &tokens.access_token)
        .await
        .expect("connect");

    let denied = call_tool(&client, "query_users", json!({})).await;
    assert_tool_error(&denied, "permission_denied");
    assert_eq!(
        result_text(&denied),
        "permission_denied: Your user does not have the 'users.view' permission. \
Ask your realm administrator to grant a role with this permission.",
        "the denial text is the agent-facing contract"
    );

    let target_id = create_test_user(ctx, "mcp-denial-target@test.com", "password123").await;
    let denied = call_tool(
        &client,
        "get_points_balance",
        json!({ "userId": target_id.to_string() }),
    )
    .await;
    assert_tool_error(&denied, "permission_denied");
    let text = result_text(&denied);
    assert!(
        text.contains("'points.view'"),
        "names the permission: {text}"
    );
    assert!(
        text.contains("Ask your realm administrator"),
        "points at the remedy: {text}"
    );
    assert!(
        !text.contains("topupBalance"),
        "a denial must not carry balance data: {text}"
    );

    let _ = client.close().await;
}

// Cross-realm read is structurally inexpressible; a missing user never misreports as zero balance (get_balance synthesizes zeros — the existence pre-check keeps that honest).
// US-MCP-002
#[test_context(TestContext)]
#[tokio::test]
async fn mcp_cross_realm_and_missing_targets_read_as_not_found(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let email = "mcp-targets@test.com";
    let password = "password123";
    let actor_id = create_test_user(ctx, email, password).await;
    grant_mcp_user_permission(ctx, actor_id, "users", "view").await;
    grant_mcp_user_permission(ctx, actor_id, "points", "view").await;

    let foreign_user_id = uuid::Uuid::now_v7();
    sqlx::query(
        "INSERT INTO account (id, realm_id, email, password, status)
         VALUES ($1, $2, 'mcp-foreign@other-realm.test', NULL, 1)",
    )
    .bind(foreign_user_id)
    .bind(uuid::Uuid::now_v7().to_string())
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to seed foreign-realm user");

    let tokens = obtain_mcp_tokens(ctx, &realm_id, email, password, Some(MCP_ALL_SCOPES)).await;
    let url = format!("{}/{}", spawn_mcp_server(ctx).await, realm_id);
    let mut client = connect_mcp(&url, &tokens.access_token)
        .await
        .expect("connect");

    let result = call_tool(
        &client,
        "query_users",
        json!({ "userId": foreign_user_id.to_string() }),
    )
    .await;
    assert_tool_error(&result, "not_found");
    assert!(
        result_text(&result).contains("was not found in this realm"),
        "a foreign-realm target reads as realm-local not_found: {}",
        result_text(&result)
    );

    let random_user = uuid::Uuid::now_v7().to_string();
    let result = call_tool(
        &client,
        "get_points_balance",
        json!({ "userId": random_user }),
    )
    .await;
    assert_tool_error(&result, "not_found");

    let result = call_tool(
        &client,
        "list_points_transactions",
        json!({ "userId": random_user }),
    )
    .await;
    assert_tool_error(&result, "not_found");

    let _ = client.close().await;
}

// Invalid arguments self-correct (the agent fixes the id instead of reading an opaque protocol failure); a lenient-parse regression fails here.
// US-MCP-002
#[test_context(TestContext)]
#[tokio::test]
async fn mcp_invalid_argument_on_malformed_uuid(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let email = "mcp-badarg@test.com";
    let password = "password123";
    let actor_id = create_test_user(ctx, email, password).await;
    grant_mcp_user_permission(ctx, actor_id, "users", "view").await;
    grant_mcp_user_permission(ctx, actor_id, "points", "view").await;

    let tokens = obtain_mcp_tokens(ctx, &realm_id, email, password, Some(MCP_ALL_SCOPES)).await;
    let url = format!("{}/{}", spawn_mcp_server(ctx).await, realm_id);
    let mut client = connect_mcp(&url, &tokens.access_token)
        .await
        .expect("connect");

    for tool in [
        "query_users",
        "get_points_balance",
        "list_points_transactions",
    ] {
        let result = call_tool(&client, tool, json!({ "userId": "not-a-uuid" })).await;
        assert_tool_error(&result, "invalid_argument");
        assert!(
            result_text(&result).contains("'userId'"),
            "the rejection must name the offending field for {tool}: {}",
            result_text(&result)
        );
    }

    let swapped = call_tool(
        &client,
        "list_my_points_transactions",
        json!({ "startTime": "2026-10-06", "endTime": "2026-10-01" }),
    )
    .await;
    assert_tool_error(&swapped, "invalid_argument");
    assert!(
        result_text(&swapped).contains("startTime"),
        "the swapped-bounds rejection must name the fields: {}",
        result_text(&swapped)
    );

    let _ = client.close().await;
}

// Self-face outputs pinned to the verified identity: balance summary belongs to the caller; a userId argument is structurally rejected (deny_unknown_fields).
// US-MCP-007/008/009
#[test_context(TestContext)]
#[tokio::test]
async fn mcp_self_tools_are_scope_gated_and_reject_user_id_arguments(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let email = "mcp-self@test.com";
    let password = "password123";
    let user_id = create_test_user(ctx, email, password).await;

    let tokens = obtain_mcp_tokens(ctx, &realm_id, email, password, Some(MCP_ALL_SCOPES)).await;
    let url = format!("{}/{}", spawn_mcp_server(ctx).await, realm_id);
    let mut client = connect_mcp(&url, &tokens.access_token)
        .await
        .expect("connect");

    let profile = call_tool(&client, "get_my_profile", json!({})).await;
    assert_eq!(profile.is_error, Some(false));
    let profile_body = result_json(&profile);
    assert_eq!(
        profile_body["id"].as_str(),
        Some(user_id.to_string().as_str())
    );
    assert_eq!(profile_body["email"].as_str(), Some(email));

    let balance = call_tool(&client, "get_my_points_balance", json!({})).await;
    assert_eq!(
        balance.is_error,
        Some(false),
        "self tools must not require any RBAC role: {}",
        result_text(&balance)
    );
    let balance_body = result_json(&balance);
    assert_eq!(
        balance_body["userId"].as_str(),
        Some(user_id.to_string().as_str()),
        "self outputs are pinned to the verified identity"
    );
    assert_eq!(balance_body["scope"].as_str(), Some("realm"));
    for field in [
        "balance",
        "topupBalance",
        "subscriptionBalance",
        "grantedBalance",
        "registrationBalance",
        "freePeriodicBalance",
        "updatedAt",
    ] {
        assert!(
            balance_body.get(field).is_some(),
            "realm balance summary must expose {field}: {balance_body}"
        );
    }

    let transactions = call_tool(&client, "list_my_points_transactions", json!({})).await;
    assert_eq!(transactions.is_error, Some(false));
    let transactions_body = result_json(&transactions);
    assert_eq!(
        transactions_body["transactions"].as_array().map(Vec::len),
        Some(0)
    );
    assert_eq!(transactions_body["total"], 0);

    let rejected = call_tool(
        &client,
        "list_my_points_transactions",
        json!({ "userId": user_id.to_string() }),
    )
    .await;
    assert_eq!(
        rejected.is_error,
        Some(true),
        "a userId argument on a self tool must be rejected: {}",
        result_text(&rejected)
    );
    assert!(
        result_text(&rejected).contains("unknown field `userId`"),
        "the rejection must name the structurally-absent field: {}",
        result_text(&rejected)
    );

    let rejected_profile = call_tool(
        &client,
        "get_my_profile",
        json!({ "userId": user_id.to_string() }),
    )
    .await;
    assert_eq!(
        rejected_profile.is_error,
        Some(true),
        "an argument-less self tool must not silently swallow a userId: {}",
        result_text(&rejected_profile)
    );

    let _ = client.close().await;
}

// V6 output minimization: transaction rows belong to the target (repository read must NOT narrow a non-manage viewer), amounts signed, ledger attribution fields never appear —
// agents may carry tool output into third-party models.
// US-MCP-003/004
#[test_context(TestContext)]
#[tokio::test]
async fn mcp_admin_balance_summary_and_cross_user_transactions(ctx: &mut TestContext) {
    use crate::tests::scenarios::points::fixtures::{
        create_test_points_wallet, create_test_transaction,
    };

    let realm_id = ctx._realm_id.clone();
    let email = "mcp-points-viewer@test.com";
    let password = "password123";
    let actor_id = create_test_user(ctx, email, password).await;
    grant_mcp_user_permission(ctx, actor_id, "points", "view").await;

    let target_id = create_test_user(ctx, "mcp-points-target@test.com", "password123").await;
    let wallet_id = create_test_points_wallet(&ctx._app_state.pool, target_id, 500).await;
    create_test_transaction(
        &ctx._app_state.pool,
        wallet_id,
        target_id,
        "recharge",
        1000,
        1000,
        Some("top up"),
        None,
    )
    .await;
    create_test_transaction(
        &ctx._app_state.pool,
        wallet_id,
        target_id,
        "consume",
        -200,
        800,
        Some("spend"),
        None,
    )
    .await;

    let tokens = obtain_mcp_tokens(ctx, &realm_id, email, password, Some(MCP_ALL_SCOPES)).await;
    let url = format!("{}/{}", spawn_mcp_server(ctx).await, realm_id);
    let mut client = connect_mcp(&url, &tokens.access_token)
        .await
        .expect("connect");

    let balance = call_tool(
        &client,
        "get_points_balance",
        json!({ "userId": target_id.to_string() }),
    )
    .await;
    assert_eq!(
        balance.is_error,
        Some(false),
        "a points.view viewer must read another user's balance: {}",
        result_text(&balance)
    );
    let balance_body = result_json(&balance);
    assert_eq!(
        balance_body["userId"].as_str(),
        Some(target_id.to_string().as_str())
    );
    assert_eq!(
        balance_body["balance"].as_i64(),
        Some(500),
        "{balance_body}"
    );
    assert_eq!(balance_body["scope"].as_str(), Some("realm"));
    assert!(balance_body.get("updatedAt").is_some());

    let filtered = call_tool(
        &client,
        "list_points_transactions",
        json!({
            "userId": target_id.to_string(),
            "transactionType": "consume",
        }),
    )
    .await;
    assert_eq!(filtered.is_error, Some(false));
    let filtered_body = result_json(&filtered);
    let rows = filtered_body["transactions"].as_array().expect("rows");
    assert_eq!(
        rows.len(),
        1,
        "only the consume row matches: {filtered_body}"
    );
    assert_eq!(rows[0]["amount"].as_i64(), Some(-200), "amounts are signed");

    let full = call_tool(
        &client,
        "list_points_transactions",
        json!({ "userId": target_id.to_string() }),
    )
    .await;
    let full_body = result_json(&full);
    assert_eq!(
        full_body["total"], 2,
        "the target's rows are visible cross-user"
    );

    for row in full_body["transactions"]
        .as_array()
        .expect("transactions array")
    {
        for field in [
            "walletId",
            "bucketId",
            "correlationId",
            "externalRefId",
            "subscriptionId",
            "clientAppId",
        ] {
            assert!(
                row.get(field).is_none(),
                "minimized ledger field '{field}' must not appear: {row}"
            );
        }
    }

    let _ = client.close().await;
}

// Audit/config surfaces minimized: id/details (the most sensitive read) present; config status reports per-entry enablement without any configValue — values never leave.
// US-MCP-005/006
#[test_context(TestContext)]
#[tokio::test]
async fn mcp_admin_audit_and_config_status_minimized_output(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let email = "mcp-audit-settings@test.com";
    let password = "password123";
    let actor_id = create_test_user(ctx, email, password).await;
    grant_mcp_user_permission(ctx, actor_id, "audit", "view").await;
    grant_mcp_user_permission(ctx, actor_id, "settings", "view").await;

    let actor_id_str = uuid::Uuid::now_v7().to_string();
    seed_audit_event(ctx, "user_management", "user.create", &actor_id_str).await;
    seed_audit_event(ctx, "auth", "auth.login", &actor_id_str).await;

    let tokens = obtain_mcp_tokens(ctx, &realm_id, email, password, Some(MCP_ALL_SCOPES)).await;
    let url = format!("{}/{}", spawn_mcp_server(ctx).await, realm_id);
    let mut client = connect_mcp(&url, &tokens.access_token)
        .await
        .expect("connect");

    let audit = call_tool(
        &client,
        "list_audit_logs",
        json!({ "category": "user_management" }),
    )
    .await;
    assert_eq!(audit.is_error, Some(false));
    let audit_body = result_json(&audit);
    let events = audit_body["events"].as_array().expect("events array");
    assert!(
        !events.is_empty(),
        "the seeded user_management event must be returned: {audit_body}"
    );
    for event in events {
        assert_eq!(
            event["category"].as_str(),
            Some("user_management"),
            "the category filter must hold: {event}"
        );
        for field in ["ip", "ipAddress", "userAgent", "traceId", "details"] {
            assert!(
                event.get(field).is_none(),
                "sensitive audit field '{field}' must not appear: {event}"
            );
        }
    }

    let config = call_tool(&client, "get_realm_config_status", json!({})).await;
    assert_eq!(
        config.is_error,
        Some(false),
        "the connectivity self-check must succeed: {}",
        result_text(&config)
    );
    let config_body = result_json(&config);
    assert_eq!(config_body["realmId"].as_str(), Some(realm_id.as_str()));
    assert!(
        config_body["configs"].is_array(),
        "configs must be an array: {config_body}"
    );
    for entry in config_body["configs"].as_array().expect("configs array") {
        assert!(
            entry.get("configValue").is_none(),
            "config values must never leave: {entry}"
        );
    }

    let _ = client.close().await;
}

// Subscription summary: expired rows visible with hasAccess=false, active row hasAccess=true + its entitlement key, hasActiveSubscription computed over ALL rows (page 2 expired-only still true); external ids never surface.
// US-MCP-010
#[test_context(TestContext)]
#[tokio::test]
async fn mcp_my_subscriptions_lifecycle_and_page_independent_summary(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let url = format!("{}/{}", spawn_mcp_server(ctx).await, realm_id);

    let empty_email = "mcp-subs-empty@test.com";
    let empty_password = "password123";
    let _empty_user = create_test_user(ctx, empty_email, empty_password).await;
    let empty_tokens = obtain_mcp_tokens(
        ctx,
        &realm_id,
        empty_email,
        empty_password,
        Some(MCP_ALL_SCOPES),
    )
    .await;
    let mut empty_client = connect_mcp(&url, &empty_tokens.access_token)
        .await
        .expect("connect");
    let result = call_tool(&empty_client, "list_my_subscriptions", json!({})).await;
    assert_eq!(result.is_error, Some(false));
    let body = result_json(&result);
    assert_eq!(body["hasSubscription"], false, "{body}");
    assert_eq!(body["hasActiveSubscription"], false, "{body}");
    assert_eq!(
        body["subscriptions"].as_array().map(Vec::len),
        Some(0),
        "{body}"
    );
    assert_eq!(body["total"], 0);
    let _ = empty_client.close().await;

    let email = "mcp-subs-populated@test.com";
    let password = "password123";
    let user_id = create_test_user(ctx, email, password).await;
    seed_user_subscription(ctx, &realm_id, user_id, "mcp-pro-plan", "active", 3).await;
    seed_user_subscription(ctx, &realm_id, user_id, "mcp-old-plan", "expired", 2).await;
    seed_user_subscription(ctx, &realm_id, user_id, "mcp-older-plan", "expired", 1).await;

    let tokens = obtain_mcp_tokens(ctx, &realm_id, email, password, Some(MCP_ALL_SCOPES)).await;
    let mut client = connect_mcp(&url, &tokens.access_token)
        .await
        .expect("connect");

    let page1 = call_tool(
        &client,
        "list_my_subscriptions",
        json!({ "page": 1, "pageSize": 2 }),
    )
    .await;
    assert_eq!(page1.is_error, Some(false));
    let page1_body = result_json(&page1);
    assert_eq!(page1_body["total"], 3, "{page1_body}");
    assert_eq!(page1_body["hasSubscription"], true);
    let page1_rows = page1_body["subscriptions"].as_array().expect("rows");
    assert_eq!(page1_rows.len(), 2);
    for row in page1_rows {
        assert_eq!(
            row["status"].as_str(),
            Some("expired"),
            "newest rows are the expired ones: {row}"
        );
        assert_eq!(row["hasAccess"], false, "expired grants nothing: {row}");
        assert_eq!(
            row["activeEntitlements"].as_array().map(Vec::len),
            Some(0),
            "no entitlement while access is false: {row}"
        );
    }

    assert_eq!(
        page1_body["hasActiveSubscription"], true,
        "the summary must not depend on which rows the page shows: {page1_body}"
    );

    let page2 = call_tool(
        &client,
        "list_my_subscriptions",
        json!({ "page": 2, "pageSize": 2 }),
    )
    .await;
    assert_eq!(page2.is_error, Some(false));
    let page2_body = result_json(&page2);
    assert_eq!(
        page2_body["hasActiveSubscription"], true,
        "page 2 shows only an expired row, the user still holds an active subscription: {page2_body}"
    );
    let page2_rows = page2_body["subscriptions"].as_array().expect("rows");
    assert_eq!(page2_rows.len(), 1);
    let active_row = &page2_rows[0];
    assert_eq!(active_row["status"].as_str(), Some("active"));
    assert_eq!(active_row["entitlementKey"].as_str(), Some("mcp-pro-plan"));
    assert_eq!(active_row["hasAccess"], true);
    assert_eq!(
        active_row["activeEntitlements"],
        json!(["mcp-pro-plan"]),
        "an accessing row lists exactly its own entitlement key: {active_row}"
    );

    for row in page1_rows.iter().chain(page2_rows.iter()) {
        for field in [
            "externalSubscriptionId",
            "externalProductId",
            "providerMetadata",
            "clientAppId",
        ] {
            assert!(
                row.get(field).is_none(),
                "payment/external field '{field}' must not appear: {row}"
            );
        }
    }

    let _ = client.close().await;
}

// Refresh: absent scope inherited verbatim; explicit equal accepted; a DIFFERENT explicit scope is invalid_scope consuming nothing; reusing a rotated refresh token is invalid_grant revoking the whole family —
// the successor access token dies with it (reuse detection must not leave a live branch).
// US-MCP-001
#[test_context(TestContext)]
#[tokio::test]
async fn mcp_refresh_rotates_inherits_scope_and_reuse_kills_family(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let resource = mcp_canonical_resource(ctx, &realm_id);
    let email = "mcp-refresh@test.com";
    let password = "password123";
    let _user_id = create_test_user(ctx, email, password).await;
    let tokens = obtain_mcp_tokens(ctx, &realm_id, email, password, Some(MCP_ALL_SCOPES)).await;

    let url = format!("{}/{}", spawn_mcp_server(ctx).await, realm_id);

    let response = mcp_refresh_request(
        ctx,
        &realm_id,
        &tokens.refresh_token,
        "herald-mcp",
        &resource,
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let rotated: Value = crate::tests::response_json(response).await;
    assert_eq!(rotated["scope"].as_str(), Some(MCP_ALL_SCOPES));
    let access2 = rotated["access_token"].as_str().unwrap().to_string();
    let refresh2 = rotated["refresh_token"].as_str().unwrap().to_string();

    assert!(
        mcp_token_works(&url, &access2).await,
        "the rotated access token must work"
    );

    let response = mcp_refresh_request(
        ctx,
        &realm_id,
        &refresh2,
        "herald-mcp",
        &resource,
        Some(MCP_ALL_SCOPES),
    )
    .await;
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "an explicit scope equal to the granted set must be accepted"
    );
    let rotated: Value = crate::tests::response_json(response).await;
    let refresh3 = rotated["refresh_token"].as_str().unwrap().to_string();

    let response = mcp_refresh_request(
        ctx,
        &realm_id,
        &refresh3,
        "herald-mcp",
        &resource,
        Some(MCP_PROFILE_SCOPE),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body: Value = crate::tests::response_json(response).await;
    assert_eq!(
        body["error"], "invalid_scope",
        "the refresh grant can never change the granted scope set"
    );

    let response =
        mcp_refresh_request(ctx, &realm_id, &refresh3, "herald-mcp", &resource, None).await;
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "a rejected attempt must not consume the refresh token"
    );
    let rotated: Value = crate::tests::response_json(response).await;
    let refresh4 = rotated["refresh_token"].as_str().unwrap().to_string();

    let response =
        mcp_refresh_request(ctx, &realm_id, &refresh4, "herald-mcp", &resource, None).await;
    assert_eq!(response.status(), StatusCode::OK);
    let rotated: Value = crate::tests::response_json(response).await;
    let access5 = rotated["access_token"].as_str().unwrap().to_string();

    let response =
        mcp_refresh_request(ctx, &realm_id, &refresh4, "herald-mcp", &resource, None).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body: Value = crate::tests::response_json(response).await;
    assert_eq!(body["error"], "invalid_grant");

    let response = raw_mcp_post(
        &url,
        Some(&access5),
        None,
        tool_call_envelope("get_my_profile", json!({})),
    )
    .await;
    assert_eq!(
        response.status(),
        StatusCode::UNAUTHORIZED,
        "reuse detection must revoke the successor access token too"
    );
}

// Binding negative cases: refresh against a wrong resource/client_id or another realm's token path consumes nothing — bindings come from the family record and a request may only repeat them.
// US-MCP-001
#[test_context(TestContext)]
#[tokio::test]
async fn mcp_refresh_binding_rejections_leave_token_unconsumed(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let resource = mcp_canonical_resource(ctx, &realm_id);
    let email = "mcp-refresh-bindings@test.com";
    let password = "password123";
    let _user_id = create_test_user(ctx, email, password).await;
    let tokens = obtain_mcp_tokens(ctx, &realm_id, email, password, Some(MCP_ALL_SCOPES)).await;

    let wrong_resource = format!("{resource}-attacker");
    let response = mcp_refresh_request(
        ctx,
        &realm_id,
        &tokens.refresh_token,
        "herald-mcp",
        &wrong_resource,
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body: Value = crate::tests::response_json(response).await;
    assert_eq!(body["error"], "invalid_target");

    let response = mcp_refresh_request(
        ctx,
        &realm_id,
        &tokens.refresh_token,
        "admin-web-console",
        &resource,
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body: Value = crate::tests::response_json(response).await;
    assert_eq!(body["error"], "invalid_grant");

    let other_realm = format!("other-realm-{}", uuid::Uuid::now_v7().simple());
    let response = mcp_refresh_request(
        ctx,
        &other_realm,
        &tokens.refresh_token,
        "herald-mcp",
        &resource,
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body: Value = crate::tests::response_json(response).await;
    assert_eq!(body["error"], "invalid_grant");
    assert_eq!(
        body["error_description"].as_str(),
        Some("realm mismatch"),
        "a cross-realm refresh attempt is named for what it is: {body}"
    );

    let response = mcp_refresh_request(
        ctx,
        &realm_id,
        &tokens.refresh_token,
        "herald-mcp",
        &resource,
        None,
    )
    .await;
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "rejected binding attempts must leave the refresh token unconsumed"
    );
}

// Disable → immediate refresh failure (invalid_grant); RE-ENABLE does not revive old families — the persisted generation was bumped, so they stay dead by construction.
// US-MCP-011
#[test_context(TestContext)]
#[tokio::test]
async fn mcp_client_disable_then_reenable_never_revives_credentials(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let resource = mcp_canonical_resource(ctx, &realm_id);

    let (admin_token, admin_user_id) =
        create_admin_session_with_user(ctx, "mcp-toggle-admin@test.com", 1800).await;
    grant_realm_admin_role(ctx, &admin_user_id).await;
    let mcp_app_id = herald_mcp_client_app_id(ctx, &realm_id).await;

    let email = "mcp-toggle-user@test.com";
    let password = "password123";
    let _user_id = create_test_user(ctx, email, password).await;
    let tokens = obtain_mcp_tokens(ctx, &realm_id, email, password, Some(MCP_ALL_SCOPES)).await;

    let url = format!("{}/{}", spawn_mcp_server(ctx).await, realm_id);

    assert!(
        mcp_token_works(&url, &tokens.access_token).await,
        "the issued access token must work before the toggle"
    );

    set_herald_mcp_enabled(ctx, &admin_token, mcp_app_id, false).await;

    assert!(
        mcp_token_is_dead(&url, &tokens.access_token).await,
        "a disabled MCP client kills issued access tokens immediately"
    );

    let response = mcp_refresh_request(
        ctx,
        &realm_id,
        &tokens.refresh_token,
        "herald-mcp",
        &resource,
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body: Value = crate::tests::response_json(response).await;
    assert_eq!(
        body["error"], "invalid_grant",
        "the refresh path re-checks the live client row"
    );

    set_herald_mcp_enabled(ctx, &admin_token, mcp_app_id, true).await;

    assert!(
        mcp_token_is_dead(&url, &tokens.access_token).await,
        "re-enabling must not revive credentials issued before the disable"
    );

    let response = mcp_refresh_request(
        ctx,
        &realm_id,
        &tokens.refresh_token,
        "herald-mcp",
        &resource,
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body: Value = crate::tests::response_json(response).await;
    assert_eq!(body["error"], "invalid_grant");
}

// Concurrent refresh: serialization allows one winner (loser told invalid_grant) — two winners would mean two live families from one token (replay).
// US-MCP-001
#[test_context(TestContext)]
#[tokio::test]
async fn mcp_concurrent_refresh_has_exactly_one_winner(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let resource = mcp_canonical_resource(ctx, &realm_id);
    let email = "mcp-concurrent-refresh@test.com";
    let password = "password123";
    let _user_id = create_test_user(ctx, email, password).await;
    let tokens = obtain_mcp_tokens(ctx, &realm_id, email, password, Some(MCP_ALL_SCOPES)).await;

    let (first, second) = tokio::join!(
        mcp_refresh_request(
            ctx,
            &realm_id,
            &tokens.refresh_token,
            "herald-mcp",
            &resource,
            None
        ),
        mcp_refresh_request(
            ctx,
            &realm_id,
            &tokens.refresh_token,
            "herald-mcp",
            &resource,
            None
        )
    );

    let mut statuses = [first.status(), second.status()];
    statuses.sort_unstable();
    assert_eq!(
        statuses,
        [StatusCode::OK, StatusCode::BAD_REQUEST],
        "exactly one of the concurrent refreshes may succeed"
    );

    let (winner, loser) = if first.status() == StatusCode::OK {
        (first, second)
    } else {
        (second, first)
    };
    let winner_body: Value = crate::tests::response_json(winner).await;
    let rotated_access = winner_body["access_token"].as_str().unwrap().to_string();
    let loser_body: Value = crate::tests::response_json(loser).await;
    assert_eq!(loser_body["error"], "invalid_grant");

    // The loser's failed attempt is a REPLAY of the consumed refresh token: reuse detection revokes the whole family, so the winner's fresh tokens die with it —
    // two live families from one refresh token must never coexist, even at the cost of forcing re-authorization.
    let url = format!("{}/{}", spawn_mcp_server(ctx).await, realm_id);
    assert!(
        mcp_token_is_dead(&url, &rotated_access).await,
        "reuse detection must revoke the family: the winner's rotated token cannot outlive the loser's replay"
    );
}

// User disable/force-logout revokes the MCP family through the shared service — user-status enforcement covers the MCP face, not just browser sessions.
// US-MCP-001
#[test_context(TestContext)]
#[tokio::test]
async fn mcp_user_family_revocation_kills_credentials(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let resource = mcp_canonical_resource(ctx, &realm_id);
    let email = "mcp-revoked-user@test.com";
    let password = "password123";
    let user_id = create_test_user(ctx, email, password).await;
    let tokens = obtain_mcp_tokens(ctx, &realm_id, email, password, Some(MCP_ALL_SCOPES)).await;

    let url = format!("{}/{}", spawn_mcp_server(ctx).await, realm_id);

    assert!(
        mcp_token_works(&url, &tokens.access_token).await,
        "the access token must work before the revocation"
    );

    ctx._app_state
        .browser_token_service
        .clone()
        .revoke_user_families(&user_id.to_string())
        .await
        .expect("user family revocation must succeed");

    assert!(mcp_token_is_dead(&url, &tokens.access_token).await);

    let response = mcp_refresh_request(
        ctx,
        &realm_id,
        &tokens.refresh_token,
        "herald-mcp",
        &resource,
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body: Value = crate::tests::response_json(response).await;
    assert_eq!(body["error"], "invalid_grant");
}

// V3 isolation: MCP credentials rejected on every browser face (session status, points REST, change-email, OIDC userinfo, switch-client);
// an agent token can never be upgraded into a browser session or a first-party UI token (family bound to one resource).
// US-MCP-001
#[test_context(TestContext)]
#[tokio::test]
async fn mcp_tokens_rejected_on_browser_face(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let email = "mcp-isolation@test.com";
    let password = "password123";
    let _user_id = create_test_user(ctx, email, password).await;
    let tokens = obtain_mcp_tokens(ctx, &realm_id, email, password, Some(MCP_ALL_SCOPES)).await;
    let bearer = format!("Bearer {}", tokens.access_token);

    let app = ctx.create_unified_test_router();

    let cases: Vec<(&str, Request<Body>)> = vec![
        (
            "session status",
            Request::builder()
                .uri("/api/auth/status")
                .header(header::AUTHORIZATION, &bearer)
                .body(Body::empty())
                .unwrap(),
        ),
        (
            "points REST",
            Request::builder()
                .uri("/api/points/wallets")
                .header(header::AUTHORIZATION, &bearer)
                .body(Body::empty())
                .unwrap(),
        ),
        (
            "change-email",
            Request::builder()
                .method("POST")
                .uri(format!("/api/auth/{realm_id}/change_email/request"))
                .header(header::AUTHORIZATION, &bearer)
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "newEmail": "next@mcp-isolation.test",
                        "reauthToken": "unused",
                    })
                    .to_string(),
                ))
                .unwrap(),
        ),
        (
            "OIDC userinfo",
            Request::builder()
                .uri(format!("/api/oauth/{realm_id}/userinfo"))
                .header(header::AUTHORIZATION, &bearer)
                .body(Body::empty())
                .unwrap(),
        ),
        (
            "switch-client",
            Request::builder()
                .method("POST")
                .uri("/api/auth/browser-token/switch-client")
                .header(header::AUTHORIZATION, &bearer)
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({ "targetClientId": "admin-web-console" }).to_string(),
                ))
                .unwrap(),
        ),
    ];

    for (name, request) in cases {
        let response = app.clone().oneshot(request).await.unwrap();
        assert_eq!(
            response.status(),
            StatusCode::UNAUTHORIZED,
            "an MCP token must be rejected by the browser face ({name})"
        );
    }
}

// MCP refresh token on the browser refresh face: 401 AND the browser endpoint neither rotates nor revokes the family it refused (the standard MCP grant still works afterwards).
// US-MCP-001
#[test_context(TestContext)]
#[tokio::test]
async fn mcp_refresh_token_rejected_by_browser_refresh_without_rotation(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let resource = mcp_canonical_resource(ctx, &realm_id);
    let email = "mcp-rt-isolation@test.com";
    let password = "password123";
    let _user_id = create_test_user(ctx, email, password).await;
    let tokens = obtain_mcp_tokens(ctx, &realm_id, email, password, Some(MCP_ALL_SCOPES)).await;

    let response = browser_refresh_request(ctx, &tokens.refresh_token).await;
    assert_eq!(
        response.status(),
        StatusCode::UNAUTHORIZED,
        "the browser refresh endpoint must refuse MCP refresh tokens"
    );

    let response = mcp_refresh_request(
        ctx,
        &realm_id,
        &tokens.refresh_token,
        "herald-mcp",
        &resource,
        None,
    )
    .await;
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "the browser endpoint must not have consumed the MCP refresh token"
    );
}

// Probes never introspect an agent credential into permissions or identity (browser probe with a genuine session + ext permission check with a valid API key, both invalid_token).
// US-MCP-001
#[test_context(TestContext)]
#[tokio::test]
async fn mcp_permission_probes_do_not_introspect_mcp_tokens(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let email = "mcp-probe-user@test.com";
    let password = "password123";
    let _user_id = create_test_user(ctx, email, password).await;
    let tokens = obtain_mcp_tokens(ctx, &realm_id, email, password, Some(MCP_ALL_SCOPES)).await;

    let browser_token = login_user(ctx, email, password).await;

    let request = Request::builder()
        .method("POST")
        .uri("/api/permission/check")
        .header(header::AUTHORIZATION, format!("Bearer {browser_token}"))
        .header("content-type", "application/json")
        .body(Body::from(
            json!({
                "token": tokens.access_token,
                "clientId": ctx._client_id,
                "rules": [{ "resource": "users", "action": "view" }],
            })
            .to_string(),
        ))
        .unwrap();
    let response = ctx
        .create_unified_test_router()
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = crate::tests::response_json(response).await;
    let probe = body.get("data").cloned().unwrap_or(body);
    assert_eq!(
        probe["allowed"], false,
        "an MCP token must not introspect as allowed"
    );
    assert!(
        probe.get("userId").is_none(),
        "the probe must not reveal who owns the MCP token: {probe}"
    );

    let (api_key, _entity) = create_test_api_key(ctx, "mcp-probe-ext", true, None).await;
    let request = Request::builder()
        .method("POST")
        .uri("/api/ext/permission/check")
        .header("x-api-key", &api_key)
        .header("content-type", "application/json")
        .body(Body::from(
            json!({
                "accessToken": tokens.access_token,
                "rules": [{ "resource": "users", "action": "view" }],
            })
            .to_string(),
        ))
        .unwrap();
    let response = ctx
        .create_unified_test_router()
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let probe: Value = crate::tests::response_json(response).await;
    assert_eq!(probe["allowed"], false);
    assert_eq!(
        probe["error"].as_str(),
        Some("invalid_token"),
        "the ext probe names the credential-face mismatch: {probe}"
    );
    assert!(
        probe.get("userId").is_none(),
        "the ext probe must not reveal who owns the MCP token: {probe}"
    );
}

// Per-user rate limit (60/window, per AUTHENTICATED user) + 1 MiB body ceiling 413 (a pre-parse bound, not a rate decision).
// Raw POSTs pin the middleware quota boundary exactly (60 pass, 61st 429) without 60 full protocol handshakes.
// US-MCP-001
#[test_context(TestContext)]
#[tokio::test]
async fn mcp_rate_limit_per_user_and_body_ceiling(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let url = format!("{}/{}", spawn_mcp_server(ctx).await, realm_id);
    let envelope = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }).to_string();

    let email = "mcp-ratelimit-a@test.com";
    let password = "password123";
    let _user_id = create_test_user(ctx, email, password).await;
    let tokens = obtain_mcp_tokens(ctx, &realm_id, email, password, Some(MCP_PROFILE_SCOPE)).await;

    for i in 1..=60 {
        let response = raw_mcp_post(&url, Some(&tokens.access_token), None, envelope.clone()).await;
        assert_ne!(
            response.status().as_u16(),
            429,
            "request {i} within the 60/60s budget must not be rate limited"
        );
    }

    let response = raw_mcp_post(&url, Some(&tokens.access_token), None, envelope).await;
    assert_eq!(
        response.status().as_u16(),
        429,
        "the 61st request in the same window must be rejected with 429"
    );

    let other_email = "mcp-ratelimit-b@test.com";
    let _other_user = create_test_user(ctx, other_email, password).await;
    let other_tokens = obtain_mcp_tokens(
        ctx,
        &realm_id,
        other_email,
        password,
        Some(MCP_PROFILE_SCOPE),
    )
    .await;
    let response = raw_mcp_post(
        &url,
        Some(&other_tokens.access_token),
        None,
        json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }).to_string(),
    )
    .await;
    assert_ne!(
        response.status().as_u16(),
        429,
        "a different user must have an independent budget"
    );

    let oversized = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\",\"pad\":\"{}\"}}",
        "a".repeat(1024 * 1024)
    );
    let response = raw_mcp_post(&url, Some(&other_tokens.access_token), None, oversized).await;
    assert_eq!(
        response.status(),
        StatusCode::PAYLOAD_TOO_LARGE,
        "bodies over the 1 MiB transport buffer must be rejected"
    );
    assert_eq!(
        response_body(response).await["error"],
        "request_too_large",
        "the 413 body names the transport limit"
    );
}
