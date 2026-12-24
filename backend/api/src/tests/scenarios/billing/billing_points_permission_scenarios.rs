// US-RA-009

use crate::tests::helpers::auth_helpers::create_admin_session_with_user;
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use herald_core::domain::authorization::permission_service::PermissionService;
use test_context::test_context;
use tower::ServiceExt;

async fn grant_single_permission(ctx: &TestContext, user_id: &str, resource: &str, action: &str) {
    let role_uuid = uuid::Uuid::now_v7();
    sqlx::query(
        "INSERT INTO roles (id, name, description, realm_id, client_id, is_builtin)
         VALUES ($1, $2, $3, $4, $5, false)",
    )
    .bind(role_uuid)
    .bind(format!("test-role-{}-{}", resource, action))
    .bind(format!("Test role for {}.{} only", resource, action))
    .bind(&ctx._realm_id)
    .bind(&ctx._client_id)
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to create single-permission role");

    let policy_id = uuid::Uuid::now_v7();
    sqlx::query(
        "INSERT INTO role_policies (id, role_id, realm_id, resource, action)
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(policy_id)
    .bind(role_uuid)
    .bind(&ctx._realm_id)
    .bind(resource)
    .bind(action)
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to add single permission to role");

    let user_role_id = uuid::Uuid::now_v7();
    let user_uuid = uuid::Uuid::parse_str(user_id).expect("Failed to parse user_id as UUID");
    sqlx::query(
        "INSERT INTO user_roles (id, user_id, role_id, realm_id, client_id, principal_type, principal_id)
         VALUES ($1, $2, $3, $4, $5, $6, $2::text)
         ON CONFLICT DO NOTHING",
    )
    .bind(user_role_id)
    .bind(user_uuid)
    .bind(role_uuid)
    .bind(&ctx._realm_id)
    .bind(&ctx._client_id)
    .bind(herald_core::domain::authorization::principal_types::USER)
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to assign single-permission role to user");

    let _ = ctx
        ._app_state
        .permission_checker
        .invalidate_user_role_cache(&ctx._realm_id, user_id)
        .await;
}

#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_billing_view_grants_history_access(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    let (user_token, user_id) =
        create_admin_session_with_user(ctx, "billing-view-history@test.com", 1800).await;
    grant_single_permission(ctx, &user_id, "billing", "view").await;

    let req = Request::builder()
        .method("GET")
        .uri("/api/bill/subscriptions/history?page=1&pageSize=20".to_string())
        .header(header::AUTHORIZATION, format!("Bearer {}", user_token))
        .body(Body::empty())
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();

    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "User with billing.view should get 200 OK for subscription history"
    );
}

// US-PA-001, US-PV-002 — only the Stripe publishable key is exposed; the secret key must never appear.
#[test_context(TestContext)]
#[tokio::test]
async fn test_list_payment_providers_stripe_publishable_key(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let (user_token, user_id) =
        create_admin_session_with_user(ctx, "billing-view-pk-stripe@test.com", 1800).await;
    grant_single_permission(ctx, &user_id, "billing", "view").await;

    for (key, value) in [
        ("publishable_key", "pk_test_wallet_4321"),
        ("api_key", "sk_test_secret"),
    ] {
        sqlx::query(
            "INSERT INTO realm_config (realm_id, config_type, config_key, config_value, enabled, created_at, updated_at)
             VALUES ($1, 'stripe', $2, $3, true, NOW(), NOW())
             ON CONFLICT (realm_id, config_type, config_key) DO UPDATE SET config_value = $3, enabled = true, updated_at = NOW()",
        )
        .bind(&ctx._realm_id)
        .bind(key)
        .bind(value)
        .execute(&ctx._app_state.pool)
        .await
        .expect("Failed to seed stripe realm_config row");
    }

    let req = Request::builder()
        .method("GET")
        .uri("/api/bill/providers".to_string())
        .header(header::AUTHORIZATION, format!("Bearer {}", user_token))
        .body(Body::empty())
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();

    let stripe = json["providers"]
        .as_array()
        .expect("providers array")
        .iter()
        .find(|p| p["platform"] == "stripe")
        .expect("stripe entry present");
    assert_eq!(
        stripe["publishableKey"], "pk_test_wallet_4321",
        "stripe entry must expose the stored publishable key: {stripe}"
    );
    let text = stripe.to_string();
    assert!(
        !text.contains("sk_test_secret"),
        "secret key must never appear in the provider list: {text}"
    );
}

// US-PV-002 — publishableKey must be absent (not null): a placeholder would suggest Creem supports the PaymentIntent flow.
#[test_context(TestContext)]
#[tokio::test]
async fn test_list_payment_providers_creem_omits_publishable_key(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let (user_token, user_id) =
        create_admin_session_with_user(ctx, "billing-view-pk-creem@test.com", 1800).await;
    grant_single_permission(ctx, &user_id, "billing", "view").await;

    sqlx::query(
        "INSERT INTO realm_config (realm_id, config_type, config_key, config_value, enabled, created_at, updated_at)
         VALUES ($1, 'creem', 'api_key', $2, true, NOW(), NOW())
         ON CONFLICT (realm_id, config_type, config_key) DO UPDATE SET config_value = $2, enabled = true, updated_at = NOW()",
    )
    .bind(&ctx._realm_id)
    .bind("creem_test_key")
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to seed creem realm_config row");

    let req = Request::builder()
        .method("GET")
        .uri("/api/bill/providers".to_string())
        .header(header::AUTHORIZATION, format!("Bearer {}", user_token))
        .body(Body::empty())
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();

    let creem = json["providers"]
        .as_array()
        .expect("providers array")
        .iter()
        .find(|p| p["platform"] == "creem")
        .expect("creem entry present");
    assert!(
        creem.get("publishableKey").is_none(),
        "creem entry must omit publishableKey entirely: {creem}"
    );
}
