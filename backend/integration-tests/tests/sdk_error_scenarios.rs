// US-TP-006

use herald_sdk::{Client, PermissionCheckRequest, Rule};
use herald_test_support::SchemaTestContext;
use test_context::test_context;

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_sdk_unauthorized_error(ctx: &mut SchemaTestContext) {
    let invalid_token = "invalid_token_12345";

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base_url = format!("http://{}", addr);

    let router = ctx.create_unified_test_router();
    let handle = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });

    let client = Client::new(base_url, "test-api-key".to_string(), None);

    let request = PermissionCheckRequest {
        access_token: invalid_token.to_string(),
        rules: vec![Rule {
            resource: "article".to_string(),
            action: "read".to_string(),
        }],
    };

    let result = client.check_permission(request).await;

    assert!(
        result.is_err(),
        "Permission check with invalid token should fail"
    );

    handle.abort();
}

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_sdk_not_found_error(ctx: &mut SchemaTestContext) {
    let email = "notfound_admin@example.com";
    let (_session_token, user_id) =
        herald_test_support::helpers::create_admin_session_with_user(ctx, email, 1800).await;
    herald_test_support::helpers::grant_realm_admin_role(ctx, &user_id).await;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base_url = format!("http://{}", addr);

    let router = ctx.create_unified_test_router();
    let handle = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });

    let client = Client::new(base_url, "test-api-key".to_string(), None);

    let result = client
        .get_subscription(&ctx._realm_id, "non-existent-client")
        .await;

    assert!(
        result.is_err(),
        "Get subscription for non-existent client should fail"
    );

    handle.abort();
}

// NOTE: despite the name, this only exercises a connection error, not
// malformed JSON — that would need a server returning invalid bodies.
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_sdk_invalid_json_error(_ctx: &mut SchemaTestContext) {
    let client = Client::new(
        "http://127.0.0.1:54321".to_string(),
        "test-api-key".to_string(),
        None,
    ); // Non-existent port

    let request = PermissionCheckRequest {
        access_token: "test_token".to_string(),
        rules: vec![Rule {
            resource: "article".to_string(),
            action: "read".to_string(),
        }],
    };

    let result = client.check_permission(request).await;

    assert!(
        result.is_err(),
        "Permission check to non-existent server should fail"
    );
}

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_sdk_network_error(_ctx: &mut SchemaTestContext) {
    let client = Client::new(
        "http://127.0.0.1:54322".to_string(),
        "test-api-key".to_string(),
        None,
    ); // Non-existent port

    let request = PermissionCheckRequest {
        access_token: "test_token".to_string(),
        rules: vec![Rule {
            resource: "article".to_string(),
            action: "read".to_string(),
        }],
    };

    let result = client.check_permission(request).await;

    assert!(
        result.is_err(),
        "Permission check should fail with network error"
    );
}
