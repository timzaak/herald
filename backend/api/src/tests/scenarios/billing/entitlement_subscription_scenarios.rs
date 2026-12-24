// US-EM-006

#[cfg(test)]
mod tests {
    use crate::tests::helpers::billing_helpers::setup_billing_admin_session;
    use crate::tests::helpers::subscription_test_helpers::{
        create_test_subscription_full, create_test_subscription_with_entitlement_key,
    };
    use crate::tests::schema_test_context::SchemaTestContext;
    use axum::{
        body::{Body, to_bytes},
        http::{Request, StatusCode, header},
    };
    use herald_core::domain::authentication::BrowserTokenService;
    use herald_core::domain::client::ports::ClientService;
    use herald_core::domain::user::UserRepository;

    use serde_json::json;
    use test_context::test_context;
    use tower::ServiceExt;
    use uuid::Uuid;

    use SchemaTestContext as SubTestContext;

    fn auth_request(method: &str, uri: String, token: &str, body: Option<Body>) -> Request<Body> {
        let mut builder = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::AUTHORIZATION, format!("Bearer {}", token));
        if let Some(b) = body {
            builder = builder.header("Content-Type", "application/json");
            builder.body(b).unwrap()
        } else {
            builder.body(Body::empty()).unwrap()
        }
    }

    #[test_context(SubTestContext)]
    #[tokio::test]
    async fn test_list_subscriptions_returns_entitlement_key(ctx: &mut SubTestContext) {
        let app = ctx.create_unified_test_router();
        let token = setup_billing_admin_session(ctx, "sub-list-ek@test.com").await;
        let realm_id = ctx._realm_id.clone();

        let sub_id = create_test_subscription_with_entitlement_key(
            ctx,
            &realm_id,
            "pro-plan",
            "price_abc123",
            "stripe",
            "active",
        )
        .await;

        let response = app
            .clone()
            .oneshot(auth_request(
                "GET",
                "/api/bill/subscriptions".to_string(),
                &token,
                None,
            ))
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);

        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();

        let items = json["items"].as_array().expect("items should be an array");
        assert!(!items.is_empty(), "Should have at least one subscription");

        let sub = items
            .iter()
            .find(|item| item["id"] == sub_id.to_string())
            .expect("Created subscription should appear in list");

        assert_eq!(sub["entitlementKey"], "pro-plan");
        assert_eq!(sub["paymentProvider"], "stripe");

        assert!(
            sub.get("planId").is_none(),
            "planId should not be in response"
        );
        assert!(sub.get("tier").is_none(), "tier should not be in response");
        assert!(
            sub.get("billingPeriod").is_none(),
            "billingPeriod should not be in response"
        );
    }

    #[test_context(SubTestContext)]
    #[tokio::test]
    async fn test_list_subscriptions_filter_by_entitlement_key(ctx: &mut SubTestContext) {
        let app = ctx.create_unified_test_router();
        let token = setup_billing_admin_session(ctx, "sub-filter-ek@test.com").await;
        let realm_id = ctx._realm_id.clone();

        create_test_subscription_with_entitlement_key(
            ctx,
            &realm_id,
            "basic-plan",
            "price_basic",
            "creem",
            "active",
        )
        .await;

        create_test_subscription_with_entitlement_key(
            ctx,
            &realm_id,
            "premium-plan",
            "price_premium",
            "stripe",
            "active",
        )
        .await;

        let response = app
            .clone()
            .oneshot(auth_request(
                "GET",
                "/api/bill/subscriptions?entitlementKey=basic-plan".to_string(),
                &token,
                None,
            ))
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);

        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();

        let items = json["items"].as_array().expect("items should be an array");
        assert_eq!(items.len(), 1, "Should return exactly 1 subscription");
        assert_eq!(items[0]["entitlementKey"], "basic-plan");
    }

    #[test_context(SubTestContext)]
    #[tokio::test]
    async fn test_list_subscriptions_filter_by_status(ctx: &mut SubTestContext) {
        let app = ctx.create_unified_test_router();
        let token = setup_billing_admin_session(ctx, "sub-filter-status@test.com").await;
        let realm_id = ctx._realm_id.clone();

        create_test_subscription_with_entitlement_key(
            ctx,
            &realm_id,
            "active-plan",
            "price_active",
            "creem",
            "active",
        )
        .await;

        create_test_subscription_with_entitlement_key(
            ctx,
            &realm_id,
            "canceled-plan",
            "price_canceled",
            "creem",
            "canceled",
        )
        .await;

        let response = app
            .clone()
            .oneshot(auth_request(
                "GET",
                "/api/bill/subscriptions?status=active".to_string(),
                &token,
                None,
            ))
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);

        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();

        let items = json["items"].as_array().expect("items should be an array");
        for item in items {
            assert_eq!(item["status"], "active");
        }
    }

    #[test_context(SubTestContext)]
    #[tokio::test]
    async fn test_get_subscription_detail_new_fields(ctx: &mut SubTestContext) {
        let app = ctx.create_unified_test_router();
        let token = setup_billing_admin_session(ctx, "sub-detail-new@test.com").await;
        let realm_id = ctx._realm_id.clone();

        let metadata = json!({
            "stripe_product_name": "Pro Plan",
            "interval": "month"
        });

        let sub_id = create_test_subscription_full(
            ctx,
            &realm_id,
            "detail-plan",
            "price_detail_123",
            "stripe",
            "active",
            Some(metadata.clone()),
        )
        .await;

        let response = app
            .clone()
            .oneshot(auth_request(
                "GET",
                format!("/api/bill/subscriptions/{}", sub_id),
                &token,
                None,
            ))
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);

        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();

        assert_eq!(json["entitlementKey"], "detail-plan");
        assert_eq!(json["externalPriceId"], "price_detail_123");
        assert_eq!(json["paymentProvider"], "stripe");
        assert_eq!(json["status"], "active");

        assert!(json.get("providerMetadata").is_some());

        assert!(
            json.get("syncedAt").is_some(),
            "syncedAt should be present in response"
        );

        assert!(
            json.get("planId").is_none(),
            "planId should not be in response"
        );
        assert!(json.get("tier").is_none(), "tier should not be in response");
        assert!(
            json.get("billingPeriod").is_none(),
            "billingPeriod should not be in response"
        );
    }

    #[test_context(SubTestContext)]
    #[tokio::test]
    async fn test_get_subscription_detail_not_found(ctx: &mut SubTestContext) {
        let app = ctx.create_unified_test_router();
        let token = setup_billing_admin_session(ctx, "sub-notfound@test.com").await;
        let _realm_id = ctx._realm_id.clone();
        let fake_id = Uuid::now_v7();

        let response = app
            .clone()
            .oneshot(auth_request(
                "GET",
                format!("/api/bill/subscriptions/{}", fake_id),
                &token,
                None,
            ))
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    // Self-service cancel calls the provider API and deliberately does NOT
    // mutate the local row — local status is updated by the provider webhook.

    /// Mint a FirstParty browser-token family for `user_id` bound to the test client app.
    async fn create_user_browser_token(ctx: &SubTestContext, user_id: Uuid) -> String {
        let user = ctx
            .app_state
            .user_repository
            .get_user_by_id(user_id)
            .await
            .expect("Failed to load test user");
        let client_app = ctx
            .app_state
            .service
            .client_service()
            .get_client_app_by_client_id(&ctx._realm_id, &ctx._client_id)
            .await
            .expect("Failed to load test client app");
        ctx.app_state
            .browser_token_service
            .create_first_party_token_family(&user, &client_app, None, None)
            .await
            .expect("Failed to create user browser token family")
            .access_token
    }

    async fn create_subscription_for_user(
        ctx: &SubTestContext,
        user_id: Uuid,
        payment_provider: &str,
    ) -> Uuid {
        let subscription_id = Uuid::now_v7();
        let external_subscription_id = format!("sub_test_{}", subscription_id);
        sqlx::query(
            "INSERT INTO subscription
                (id, realm_id, user_id, status, entitlement_key, external_price_id,
                 external_subscription_id, external_product_id, payment_provider,
                 current_period_start, current_period_end,
                 provider_metadata, synced_at,
                 cancel_at_period_end, created_at, updated_at, billing_type)
             VALUES ($1, $2, $3, 'active', $4, $5,
                     $6, $7, $8, NOW(), NOW() + INTERVAL '30 days',
                     NULL, NOW(),
                     false, NOW(), NOW(), 'recurring')",
        )
        .bind(subscription_id)
        .bind(&ctx._realm_id)
        .bind(user_id)
        .bind(format!("cancel-plan-{}", subscription_id))
        .bind(format!("price_{}", subscription_id))
        .bind(&external_subscription_id)
        .bind(format!("prod_{}", subscription_id))
        .bind(payment_provider)
        .execute(&ctx.app_state.pool)
        .await
        .expect("Failed to insert test subscription");
        subscription_id
    }

    // Apple/Google subscriptions cannot be canceled via a developer API → 400, local row untouched.
    #[test_context(SubTestContext)]
    #[tokio::test]
    async fn test_cancel_subscription_apple_rejects_with_400(ctx: &mut SubTestContext) {
        let app = ctx.create_unified_test_router();
        let realm_id = ctx._realm_id.clone();

        let user_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO account (id, realm_id, email, password, status)
             VALUES ($1, $2, $3, '$2a$12$dummy_password_hash', 1)",
        )
        .bind(user_id)
        .bind(&realm_id)
        .bind(format!("apple-cancel-owner-{}@test.com", user_id))
        .execute(&ctx.app_state.pool)
        .await
        .unwrap();
        let token = create_user_browser_token(ctx, user_id).await;
        let sub_id = create_subscription_for_user(ctx, user_id, "apple").await;

        // A second owner in the same realm must neither see nor cancel this purchase.
        let other = Uuid::now_v7();
        sqlx::query("INSERT INTO account (id, realm_id, email, password, status) VALUES ($1,$2,$3,'dummy',1)")
            .bind(other).bind(&realm_id).bind(format!("{other}@test.com")).execute(&ctx.app_state.pool).await.unwrap();
        let other_sub = create_subscription_for_user(ctx, other, "apple").await;
        let response = app
            .clone()
            .oneshot(auth_request(
                "GET",
                "/api/bill/my/subscriptions".into(),
                &token,
                None,
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let page: serde_json::Value =
            serde_json::from_slice(&to_bytes(response.into_body(), usize::MAX).await.unwrap())
                .unwrap();
        assert_eq!(page["total"], 1);
        assert_eq!(page["items"][0]["id"], sub_id.to_string());
        let denied = app
            .clone()
            .oneshot(auth_request(
                "POST",
                format!("/api/bill/my/subscriptions/{other_sub}/cancel"),
                &token,
                Some(Body::from(r#"{"cancelAtPeriodEnd":false}"#)),
            ))
            .await
            .unwrap();
        assert_eq!(denied.status(), StatusCode::NOT_FOUND);

        let response = app
            .clone()
            .oneshot(auth_request(
                "POST",
                format!("/api/bill/my/subscriptions/{}/cancel", sub_id),
                &token,
                Some(Body::from(
                    serde_json::to_vec(&json!({"cancelAtPeriodEnd": false})).unwrap(),
                )),
            ))
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);

        let status: String =
            sqlx::query_scalar("SELECT status::text FROM subscription WHERE id = $1")
                .bind(sub_id)
                .fetch_one(&ctx.app_state.pool)
                .await
                .unwrap();
        assert_eq!(status, "active");
    }

    // Provider call failure (Stripe unconfigured) must leave the local row unchanged.
    #[test_context(SubTestContext)]
    #[tokio::test]
    async fn test_cancel_subscription_stripe_failure_leaves_status_unchanged(
        ctx: &mut SubTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let realm_id = ctx._realm_id.clone();

        let user_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO account (id, realm_id, email, password, status)
             VALUES ($1, $2, $3, '$2a$12$dummy_password_hash', 1)",
        )
        .bind(user_id)
        .bind(&realm_id)
        .bind(format!("stripe-cancel-owner-{}@test.com", user_id))
        .execute(&ctx.app_state.pool)
        .await
        .unwrap();
        let token = create_user_browser_token(ctx, user_id).await;
        let sub_id = create_subscription_for_user(ctx, user_id, "stripe").await;

        let response = app
            .clone()
            .oneshot(auth_request(
                "POST",
                format!("/api/bill/my/subscriptions/{}/cancel", sub_id),
                &token,
                Some(Body::from(
                    serde_json::to_vec(&json!({"cancelAtPeriodEnd": false})).unwrap(),
                )),
            ))
            .await
            .unwrap();

        // Stripe is not configured in the test realm → CoreError → 5xx.
        assert!(
            response.status().is_server_error(),
            "expected 5xx when Stripe is unconfigured, got {}",
            response.status()
        );

        let status: String =
            sqlx::query_scalar("SELECT status::text FROM subscription WHERE id = $1")
                .bind(sub_id)
                .fetch_one(&ctx.app_state.pool)
                .await
                .unwrap();
        assert_eq!(
            status, "active",
            "local status must stay active when the provider call fails"
        );
    }
}
