use herald_sdk::{Client, SubscriptionStatus};
use herald_test_support::SchemaTestContext;
use test_context::test_context;
use uuid::Uuid;

/// US-EM-005
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_sdk_get_subscription_success(ctx: &mut SchemaTestContext) {
    let email = "billing_admin@example.com";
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

    let (api_key, api_key_entity) =
        herald_test_support::helpers::create_test_api_key(ctx, "SDK Test Key", true, None).await;
    herald_test_support::helpers::grant_api_key_permissions(
        &ctx.app_state.pool,
        &ctx._realm_id,
        &ctx._client_id,
        &api_key_entity.id,
        &[("billing", "view")],
    )
    .await;

    let realm_id = ctx._realm_id.clone();
    let sub_id = herald_test_support::helpers::create_test_subscription_with_entitlement(
        ctx,
        &realm_id,
        "test-entitlement",
        "price_test_123",
    )
    .await;

    let client = Client::new(base_url, api_key, None);

    let owner: Uuid = sqlx::query_scalar("SELECT user_id FROM subscription WHERE id = $1")
        .bind(sub_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();
    let page = client
        .list_user_subscriptions(&realm_id, &owner.to_string(), 1, 20)
        .await
        .unwrap();
    assert_eq!(page.total, 1);
    assert_eq!(page.items[0].id, sub_id.to_string());

    let result = client
        .get_subscription(&ctx._realm_id, &sub_id.to_string())
        .await;

    if let Err(e) = &result {
        eprintln!("SDK Error: {:?}", e);
    }
    assert!(
        result.is_ok(),
        "Get subscription should succeed: {:?}",
        result.err()
    );
    let subscription = result.unwrap();
    assert_eq!(
        subscription.status,
        SubscriptionStatus::Active,
        "Subscription should be active"
    );
    assert_eq!(
        subscription.entitlement_key, "test-entitlement",
        "Subscription should have correct entitlement_key"
    );
    assert_eq!(
        subscription.payment_provider, "creem",
        "Subscription should have correct payment_provider"
    );

    handle.abort();
}
