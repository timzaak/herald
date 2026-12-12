// MCP user-attribute scenario tests (US-UA-006): query_users carries the
// declared attributes ONLY on the single-user detail branch (the list
// branch keeps the field-minimal shape); get_my_profile carries the
// self-editable ones; a caller without users.view is denied.
//
// User Story: US-UA-006 (agent queries user attributes).
//
// WHY these tests exist: MCP output may be carried into third-party
// models, so the field-minimization contract is explicit (tools.rs
// header) — the list branch must not swell with per-user attribute data,
// and the single-query branch is a permission-granted face (every
// declared attribute regardless of the visibility flag, DEC-006).

use crate::tests::helpers::mcp_oauth_helpers::{MCP_ALL_SCOPES, obtain_mcp_tokens};
use crate::tests::helpers::rbac_helpers::grant_mcp_user_permission;
use crate::tests::helpers::test_setup_helpers::create_test_user;
use crate::tests::helpers::user_attribute_helpers::{
    declare_user_attribute, seed_user_attribute_value,
};
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use rmcp::model::{CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock};
use rmcp::service::{ClientInitializeError, RoleClient, RunningService, ServiceExt as _};
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use serde_json::json;
use test_context::test_context;

type McpClient = RunningService<RoleClient, ()>;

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
    assert!(
        !result.is_error.unwrap_or(false),
        "tool call failed: {}",
        result_text(result)
    );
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

// User Story: US-UA-006 场景 1
// Covers: query_users single-user branch returns the user's attributes
// (including thirdPartyVisible ✗ ones — permission face); the list branch
// keeps NO attribute field; get_my_profile returns only self-editable ones.
//
// WHY: the two query shapes have deliberately different field surfaces —
// list minimization is the data-minimization contract for third-party
// models; the detail branch is where an agent needs the values.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_mcp_query_users_detail_carries_attributes(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();

    // Target user with attribute values.
    let target_email = "ua-mcp-target@test.com";
    let target_id = create_test_user(ctx, target_email, "password123").await;
    declare_user_attribute(
        ctx,
        "plan",
        "Plan",
        "string",
        false,
        None,
        Some(vec!["free".into(), "pro".into()]),
        None,
        false,
        false,
        false,
    )
    .await;
    declare_user_attribute(
        ctx,
        "self_note",
        "Self Note",
        "string",
        false,
        None,
        None,
        None,
        false,
        true,
        false,
    )
    .await;
    seed_user_attribute_value(ctx, target_id, "plan", &["pro"]).await;
    seed_user_attribute_value(ctx, target_id, "self_note", &["mine"]).await;

    // Authorized caller with users.view.
    let caller_email = "ua-mcp-caller@test.com";
    let caller_id = create_test_user(ctx, caller_email, "password123").await;
    seed_user_attribute_value(ctx, caller_id, "self_note", &["caller-note"]).await;
    grant_mcp_user_permission(ctx, caller_id, "users", "view").await;
    let tokens = obtain_mcp_tokens(
        ctx,
        &realm_id,
        caller_email,
        "password123",
        Some(MCP_ALL_SCOPES),
    )
    .await;

    let url = format!("{}/{}", spawn_mcp_server(ctx).await, realm_id);
    let mut client = connect_mcp(&url, &tokens.access_token)
        .await
        .expect("connect with a valid MCP OAuth token must succeed");

    // Single-user branch: attributes ride along (permission face: 'plan'
    // is thirdPartyVisible ✗ and still present).
    let result = call_tool(
        &client,
        "query_users",
        json!({ "userId": target_id.to_string() }),
    )
    .await;
    let page = result_json(&result);
    let users = page["users"].as_array().unwrap();
    assert_eq!(users.len(), 1);
    let attrs = users[0]["attributes"]
        .as_array()
        .expect("detail branch carries attributes");
    let find = |name: &str| {
        attrs
            .iter()
            .find(|a| a["name"] == name)
            .unwrap_or_else(|| panic!("attribute {name} missing: {page}"))
    };
    assert_eq!(find("plan")["values"][0], "pro");
    assert_eq!(
        find("self_note")["values"][0],
        "mine",
        "detail page: {page}"
    );

    // List branch: no attribute field at all (field minimization).
    let result = call_tool(&client, "query_users", json!({ "page": 1, "pageSize": 50 })).await;
    let page = result_json(&result);
    for user in page["users"].as_array().unwrap() {
        assert!(
            user.get("attributes").is_none(),
            "list branch must stay attribute-free: {user}"
        );
    }

    // get_my_profile: only the self-editable attribute.
    let result = call_tool(&client, "get_my_profile", json!({})).await;
    let profile = result_json(&result);
    let attrs = profile["attributes"]
        .as_array()
        .expect("profile carries attributes");
    assert_eq!(attrs.len(), 1, "only selfEditable: {profile}");
    assert_eq!(attrs[0]["name"], "self_note");
    assert_eq!(attrs[0]["values"][0], "caller-note");

    let _ = client.close().await;
}

// User Story: US-UA-006 场景 2
// Covers: an authorized MCP user WITHOUT users.view is denied by
// query_users (tool-level permission error, no data).
//
// WHY: the tool layer is the only RBAC defense on the MCP face — without
// it, any OAuth-authorized user could enumerate every realm user's
// attributes.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_mcp_query_users_requires_users_view(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();
    let target_email = "ua-mcp-denied-target@test.com";
    let target_id = create_test_user(ctx, target_email, "password123").await;
    declare_user_attribute(
        ctx, "plan", "Plan", "string", false, None, None, None, false, false, false,
    )
    .await;
    seed_user_attribute_value(ctx, target_id, "plan", &["pro"]).await;

    // Caller WITHOUT any role (no users.view).
    let caller_email = "ua-mcp-denied-caller@test.com";
    let _caller_id = create_test_user(ctx, caller_email, "password123").await;
    let tokens = obtain_mcp_tokens(
        ctx,
        &realm_id,
        caller_email,
        "password123",
        Some(MCP_ALL_SCOPES),
    )
    .await;

    let url = format!("{}/{}", spawn_mcp_server(ctx).await, realm_id);
    let mut client = connect_mcp(&url, &tokens.access_token)
        .await
        .expect("connect must succeed; the denial is tool-level");

    let result = call_tool(
        &client,
        "query_users",
        json!({ "userId": target_id.to_string() }),
    )
    .await;
    assert_tool_error(&result, "permission_denied");

    let _ = client.close().await;
}
