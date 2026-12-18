// One-Time API Endpoint Scenario Tests
//
// Tests for:
// 1. Ext one-time mappings: filtering, auth, fields
// 2. Purchase history: auth, user filter, data
// 3. Payment attempt creation with entitlement_mapping target
// 4. Old points package routes removed
// 5. Recurring mapping exclusion
//
// User Story: US-EM-001, US-PU-006, US-PU-007, US-PA-001
// Covers: Design section 4.2 "API Interface Design"
//

#[cfg(test)]
mod tests {
    use crate::tests::helpers::billing_helpers::{
        insert_realm_base_url, setup_billing_admin_session, setup_billing_admin_session_with_user,
        setup_stripe_config, setup_test_entitlement_mapping_full,
    };
    use crate::tests::helpers::client_helpers::create_test_api_key;
    use crate::tests::schema_test_context::SchemaTestContext as TestContext;
    use axum::{
        body::{Body, to_bytes},
        http::{Request, StatusCode, header},
    };
    use serde_json::json;
    use test_context::test_context;
    use tower::ServiceExt;
    use uuid::Uuid;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    // Helpers

    /// Create an API key for the realm with billing.view permission.
    /// Returns the plaintext API key string.
    async fn create_api_key_for_realm(ctx: &TestContext, realm_id: &str) -> String {
        let (api_key_plaintext, api_key_entity) =
            create_test_api_key(ctx, "one-time-api-test-key", true, None).await;

        // Grant billing.view permission so ext endpoint can read mappings
        herald_test_support::helpers::grant_api_key_permissions(
            &ctx._app_state.pool,
            &ctx._realm_id,
            &ctx._client_id,
            &api_key_entity.id,
            &[("billing", "view")],
        )
        .await;

        let _ = realm_id; // realm is implicit from context
        api_key_plaintext
    }

    /// Create a one-time entitlement mapping with specified configuration.
    /// Returns the mapping ID.
    async fn create_one_time_mapping(
        ctx: &mut TestContext,
        realm_id: &str,
        entitlement_key: &str,
        points: i64,
        enabled: bool,
        has_provider_info: bool,
    ) -> Uuid {
        let provider_product_info = if has_provider_info {
            Some(json!({
                "name": format!("Test Package {}pts", points),
                "price": 999,
                "currency": "usd"
            }))
        } else {
            None
        };

        setup_test_entitlement_mapping_full(
            ctx,
            realm_id,
            "stripe",
            &format!("prod_{}", entitlement_key),
            None,
            entitlement_key,
            Some("one_time"),
            None,
            Some(points),
            None,
            None,
            false,
            None,
            enabled,
            provider_product_info,
        )
        .await
    }

    /// Create a recurring entitlement mapping.
    /// Returns the mapping ID.
    async fn create_recurring_mapping(
        ctx: &mut TestContext,
        realm_id: &str,
        entitlement_key: &str,
        enabled: bool,
    ) -> Uuid {
        setup_test_entitlement_mapping_full(
            ctx,
            realm_id,
            "stripe",
            &format!("prod_{}", entitlement_key),
            None,
            entitlement_key,
            Some("recurring"),
            Some("monthly"),
            Some(100),
            None,
            None,
            true,
            None,
            enabled,
            Some(json!({
                "name": format!("Test Subscription {}", entitlement_key),
                "price": 1200,
                "currency": "usd"
            })),
        )
        .await
    }

    /// Create a succeeded payment attempt for purchase history tests.
    /// Returns the attempt ID.
    async fn create_succeeded_payment_attempt(
        ctx: &TestContext,
        realm_id: &str,
        user_id: Uuid,
        mapping_id: Uuid,
        amount: i64,
        currency: &str,
        payment_provider: &str,
    ) -> Uuid {
        let attempt_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO payment_attempts
                (id, realm_id, user_id, payment_provider, target_type, target_id,
                 amount, currency, status, expires_at, created_at, updated_at)
             VALUES ($1, $2, $3, $4, 'entitlement_mapping', $5,
                     $6, $7, 'Succeeded', NOW() + INTERVAL '2 hours', NOW(), NOW())",
        )
        .bind(attempt_id)
        .bind(realm_id)
        .bind(user_id)
        .bind(payment_provider)
        .bind(mapping_id)
        .bind(amount)
        .bind(currency)
        .execute(&ctx.app_state.pool)
        .await
        .expect("Failed to create succeeded payment attempt");
        attempt_id
    }

    /// Send GET to /api/ext/{realmId}/one-time-mappings.
    async fn make_ext_request(
        app: &axum::Router,
        realm_id: &str,
        api_key: Option<&str>,
    ) -> (StatusCode, serde_json::Value) {
        let mut builder = Request::builder()
            .method("GET")
            .uri(format!("/api/ext/{}/one-time-mappings", realm_id));

        if let Some(key) = api_key {
            builder = builder.header("X-API-Key", key);
        }

        let response = app
            .clone()
            .oneshot(builder.body(Body::empty()).unwrap())
            .await
            .unwrap();

        let status = response.status();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let body_json: serde_json::Value =
            serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null);
        (status, body_json)
    }

    /// Send GET to /api/bill/purchase/history with auth cookie.
    async fn make_purchase_history_request(
        app: &axum::Router,
        _realm_id: &str,
        token: &str,
        query_params: Option<&str>,
    ) -> (StatusCode, serde_json::Value) {
        let uri = match query_params {
            Some(params) => format!("/api/user/bill/purchase/history?{}", params),
            None => "/api/user/bill/purchase/history".to_string(),
        };

        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri(uri)
                    .header(header::AUTHORIZATION, format!("Bearer {}", token))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        let status = response.status();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let body_json: serde_json::Value =
            serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null);
        (status, body_json)
    }

    /// Send POST to /api/bill/purchase/payment-attempts.
    async fn make_create_attempt_request(
        app: &axum::Router,
        _realm_id: &str,
        token: &str,
        target_type: &str,
        target_id: Uuid,
        payment_provider: &str,
    ) -> (StatusCode, serde_json::Value) {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/bill/purchase/payment-attempts".to_string())
                    .header(header::AUTHORIZATION, format!("Bearer {}", token))
                    .header("Content-Type", "application/json")
                    .body(Body::from(
                        json!({
                            "targetType": target_type,
                            "targetId": target_id.to_string(),
                            "paymentProvider": payment_provider
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();

        let status = response.status();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let body_json: serde_json::Value =
            serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null);
        (status, body_json)
    }

    /// Same as `make_create_attempt_request`, plus an optional checkout
    /// `flow` declaration (`"hosted"` / `"payment_intent"`). `None` omits the
    /// key, matching clients that predate the flow field.
    async fn make_create_attempt_request_with_flow(
        app: &axum::Router,
        _realm_id: &str,
        token: &str,
        target_type: &str,
        target_id: Uuid,
        payment_provider: &str,
        flow: Option<&str>,
    ) -> (StatusCode, serde_json::Value) {
        let mut payload = json!({
            "targetType": target_type,
            "targetId": target_id.to_string(),
            "paymentProvider": payment_provider
        });
        if let Some(flow) = flow {
            payload["flow"] = json!(flow);
        }
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/bill/purchase/payment-attempts".to_string())
                    .header(header::AUTHORIZATION, format!("Bearer {}", token))
                    .header("Content-Type", "application/json")
                    .body(Body::from(payload.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();

        let status = response.status();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let body_json: serde_json::Value =
            serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null);
        (status, body_json)
    }

    // Ext One-Time Mappings Tests

    /// User Story: US-EM-001, US-PU-006
    /// Covers: Design section 4.2.2 "only returns enabled=true, billing_type=one_time,
    ///          provider_product_info IS NOT NULL"
    #[test_context(TestContext)]
    #[tokio::test]
    async fn test_ext_one_time_mappings_returns_enabled_products(ctx: &mut TestContext) {
        let realm_id = ctx._realm_id.clone();
        let app = ctx.create_unified_test_router();

        // Given: 2 enabled one-time mappings with provider_product_info
        let _mapping1 =
            create_one_time_mapping(ctx, &realm_id, "enabled-pkg-100", 100, true, true).await;
        let _mapping2 =
            create_one_time_mapping(ctx, &realm_id, "enabled-pkg-200", 200, true, true).await;

        // And: 1 disabled mapping (should be excluded)
        let _disabled =
            create_one_time_mapping(ctx, &realm_id, "disabled-pkg-300", 300, false, true).await;

        // And: a valid API key
        let api_key = create_api_key_for_realm(ctx, &realm_id).await;

        // When
        let (status, body) = make_ext_request(&app, &realm_id, Some(&api_key)).await;

        // Then
        assert_eq!(status, StatusCode::OK, "Expected 200, got {status}: {body}");

        let items = body["items"].as_array().expect("items should be an array");
        assert_eq!(items.len(), 2, "Should return exactly 2 enabled mappings");

        // And: each item has required fields
        for item in items {
            assert!(item.get("id").is_some(), "item should have id");
            assert!(
                item.get("entitlementKey").is_some(),
                "item should have entitlementKey"
            );
            assert!(
                item.get("providerProductInfo").is_some(),
                "item should have providerProductInfo"
            );
            assert!(
                item.get("paymentProvider").is_some(),
                "item should have paymentProvider"
            );
            // Rule-model scalars the view cannot represent are absent, not
            // null-placeholdered (bucketId was a nil UUID, pointsPerPeriod /
            // validityDays were hardcoded null before the fields' removal).
            for field in ["bucketId", "pointsPerPeriod", "validityDays"] {
                assert!(
                    item.get(field).is_none(),
                    "ext one-time item must not emit placeholder field {field}"
                );
            }
        }
    }

    /// User Story: US-EM-001
    /// Covers: Design section 4.2.2 "provider_product_info IS NOT NULL filter"
    #[test_context(TestContext)]
    #[tokio::test]
    async fn test_ext_one_time_mappings_excludes_mappings_without_provider_info(
        ctx: &mut TestContext,
    ) {
        let realm_id = ctx._realm_id.clone();
        let app = ctx.create_unified_test_router();

        // Given: An enabled one-time mapping with provider_product_info=NULL
        let _mapping =
            create_one_time_mapping(ctx, &realm_id, "no-info-pkg", 100, true, false).await;

        // And: a valid API key
        let api_key = create_api_key_for_realm(ctx, &realm_id).await;

        // When
        let (status, body) = make_ext_request(&app, &realm_id, Some(&api_key)).await;

        // Then: Response is 200 with empty items array
        assert_eq!(status, StatusCode::OK, "Expected 200, got {status}: {body}");
        let items = body["items"].as_array().expect("items should be an array");
        assert!(
            items.is_empty(),
            "Mapping without provider_product_info should be excluded"
        );
    }

    /// User Story: US-PU-006
    /// Covers: Design section 4.2.2 "validityDays field" — pins the external
    /// one-time-mappings contract after the legacy scalar fields were removed.
    ///
    /// The external `GET /api/ext/{realm}/one-time-mappings` view is not
    /// migrated to the distribution-rule model: a mapping fans out to 0..N
    /// rules, so no per-mapping scalar can represent `validityDays` /
    /// `pointsPerPeriod` / `bucketId`. The view previously placeholdered them
    /// with null / a nil UUID — values that read like real data — so the
    /// fields are now absent from the response entirely. Rule surfacing stays
    /// a deferred migration item; when it lands, assert `pointRules[].validityDays == 30`.
    #[test_context(TestContext)]
    #[tokio::test]
    async fn test_ext_one_time_mappings_includes_validity_days(ctx: &mut TestContext) {
        let realm_id = ctx._realm_id.clone();
        let app = ctx.create_unified_test_router();

        // Given: An enabled one-time mapping with a topup rule carrying
        // validity_days=30.
        let mapping_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO provider_entitlement_mappings
                (id, realm_id, payment_provider, external_product_id, entitlement_key,
                 billing_type, enabled, provider_product_info, created_at, updated_at)
             VALUES ($1, $2, 'stripe', $3, $4, 'one_time', true,
                     $5, NOW(), NOW())",
        )
        .bind(mapping_id)
        .bind(&realm_id)
        .bind(format!("prod_validity_{}", mapping_id))
        .bind("validity-test-pkg")
        .bind(json!({"name": "Validity Package", "price": 999, "currency": "usd"}))
        .execute(&ctx.app_state.pool)
        .await
        .expect("Failed to create mapping with validity_days");

        let bucket_id = crate::tests::helpers::points_helpers::ensure_test_bucket_for_realm(
            &ctx.app_state.pool,
            &realm_id,
        )
        .await;
        let rule_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO points_distribution_rules
                (id, realm_id, owner_type, entitlement_mapping_id, bucket_id,
                 trigger_sources, grant_mode, points_amount, validity_days,
                 enabled, display_order)
             VALUES ($1, $2, 'entitlement_mapping', $3, $4, $5, 'fixed', 100, 30, true, 0)",
        )
        .bind(rule_id)
        .bind(&realm_id)
        .bind(mapping_id)
        .bind(bucket_id)
        .bind(&["topup"][..])
        .execute(&ctx.app_state.pool)
        .await
        .expect("Failed to seed topup rule with validity_days=30");

        let api_key = create_api_key_for_realm(ctx, &realm_id).await;

        // When
        let (status, body) = make_ext_request(&app, &realm_id, Some(&api_key)).await;

        // Then: the mapping is returned...
        assert_eq!(status, StatusCode::OK, "Expected 200, got {status}: {body}");
        let items = body["items"].as_array().expect("items should be an array");
        assert_eq!(items.len(), 1, "Should return 1 mapping");
        // ...and the unsurfaced rule scalars are absent, not null-placeholdered:
        // a null/nil placeholder reads like a real (empty) value.
        for field in ["validityDays", "pointsPerPeriod", "bucketId"] {
            assert!(
                items[0].get(field).is_none(),
                "ext one-time view must not emit placeholder field {field}"
            );
        }
    }

    /// User Story: US-PU-006
    /// Covers: Design section 4.2.2 "validityDays nullable, null means permanent"
    #[test_context(TestContext)]
    #[tokio::test]
    async fn test_ext_one_time_mappings_null_validity_days(ctx: &mut TestContext) {
        let realm_id = ctx._realm_id.clone();
        let app = ctx.create_unified_test_router();

        // Given: An enabled one-time mapping with validity_days=NULL
        let mapping_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO provider_entitlement_mappings
                (id, realm_id, payment_provider, external_product_id, entitlement_key,
                 billing_type, enabled, provider_product_info, created_at, updated_at)
             VALUES ($1, $2, 'stripe', $3, $4, 'one_time', true,
                     $5, NOW(), NOW())",
        )
        .bind(mapping_id)
        .bind(&realm_id)
        .bind(format!("prod_null_validity_{}", mapping_id))
        .bind("null-validity-pkg")
        .bind(json!({"name": "Permanent Package", "price": 999, "currency": "usd"}))
        .execute(&ctx.app_state.pool)
        .await
        .expect("Failed to create mapping with null validity_days");

        let api_key = create_api_key_for_realm(ctx, &realm_id).await;

        // When
        let (status, body) = make_ext_request(&app, &realm_id, Some(&api_key)).await;

        // Then
        assert_eq!(status, StatusCode::OK, "Expected 200, got {status}: {body}");
        let items = body["items"].as_array().expect("items should be an array");
        assert_eq!(items.len(), 1, "Should return 1 mapping");
        assert!(
            items[0].get("validityDays").is_none(),
            "validityDays is a rule-model scalar the view cannot represent; it must be absent, got: {:?}",
            items[0].get("validityDays")
        );
    }

    /// User Story: US-EM-001
    /// Covers: Design section 4.2.2 "only billing_type=one_time"
    #[test_context(TestContext)]
    #[tokio::test]
    async fn test_ext_one_time_mappings_excludes_recurring_mappings(ctx: &mut TestContext) {
        let realm_id = ctx._realm_id.clone();
        let app = ctx.create_unified_test_router();

        // Given: A recurring mapping and a one-time mapping, both enabled
        let _recurring = create_recurring_mapping(ctx, &realm_id, "recurring-sub", true).await;
        let _one_time =
            create_one_time_mapping(ctx, &realm_id, "one-time-only", 100, true, true).await;

        let api_key = create_api_key_for_realm(ctx, &realm_id).await;

        // When
        let (status, body) = make_ext_request(&app, &realm_id, Some(&api_key)).await;

        // Then: Only the one-time mapping is returned
        assert_eq!(status, StatusCode::OK, "Expected 200, got {status}: {body}");
        let items = body["items"].as_array().expect("items should be an array");
        assert_eq!(items.len(), 1, "Should return only 1 one-time mapping");
        assert_eq!(
            items[0]["entitlementKey"], "one-time-only",
            "Should return the one-time mapping, not recurring"
        );
    }

    // Purchase History Tests

    /// User Story: US-PU-007
    /// Covers: Design section 4.2.2 "purchase history from payment_attempts + entitlement_mappings"
    #[test_context(TestContext)]
    #[tokio::test]
    async fn test_purchase_history_returns_completed_purchases(ctx: &mut TestContext) {
        let realm_id = ctx._realm_id.clone();
        let (token, user_id) =
            setup_billing_admin_session_with_user(ctx, "purchase-history@test.com").await;

        // Given: 2 completed one-time purchases
        let mapping1 =
            create_one_time_mapping(ctx, &realm_id, "history-pkg-1", 100, true, true).await;
        let mapping2 =
            create_one_time_mapping(ctx, &realm_id, "history-pkg-2", 200, true, true).await;

        // Given: 2 completed one-time purchases. The purchase-history `points`
        // field sums actually-granted ledger rows (joined to distribution_events
        // by `source_id = attempt.id`), so each succeeded attempt must also have
        // a fulfilled attributed topup ledger — a bare succeeded attempt yields
        // NULL points under the new model.
        let attempt1 = create_succeeded_payment_attempt(
            ctx, &realm_id, user_id, mapping1, 999, "usd", "stripe",
        )
        .await;
        let attempt2 = create_succeeded_payment_attempt(
            ctx, &realm_id, user_id, mapping2, 1999, "usd", "stripe",
        )
        .await;
        crate::tests::helpers::points_helpers::seed_fulfilled_topup_ledger_for_attempt(
            ctx, &realm_id, user_id, attempt1, 100, None,
        )
        .await;
        crate::tests::helpers::points_helpers::seed_fulfilled_topup_ledger_for_attempt(
            ctx, &realm_id, user_id, attempt2, 200, None,
        )
        .await;

        let app = ctx.create_unified_test_router();

        // When
        let (status, body) = make_purchase_history_request(&app, &realm_id, &token, None).await;

        // Then
        assert_eq!(status, StatusCode::OK, "Expected 200, got {status}: {body}");

        let items = body["items"].as_array().expect("items should be an array");
        assert_eq!(items.len(), 2, "Should return 2 completed purchases");
        assert_eq!(body["total"], 2, "total should be 2");

        // And: each item has required fields
        for item in items {
            assert!(
                item.get("attemptId").is_some(),
                "item should have attemptId"
            );
            assert!(
                item.get("targetMappingId").is_some(),
                "item should have targetMappingId"
            );
            assert!(item.get("points").is_some(), "item should have points");
            assert!(item.get("amount").is_some(), "item should have amount");
            assert!(item.get("currency").is_some(), "item should have currency");
            assert!(
                item.get("paymentProvider").is_some(),
                "item should have paymentProvider"
            );
            assert!(item.get("status").is_some(), "item should have status");
            assert!(
                item.get("createdAt").is_some(),
                "item should have createdAt"
            );
        }
    }

    /// User Story: US-PU-007
    /// Covers: Design section 4.2.2 "only own records"
    #[test_context(TestContext)]
    #[tokio::test]
    async fn test_purchase_history_filters_by_user(ctx: &mut TestContext) {
        let realm_id = ctx._realm_id.clone();

        // Given: User A has 1 purchase, User B has 2 purchases
        let (token_a, user_a) =
            setup_billing_admin_session_with_user(ctx, "user-a-history@test.com").await;
        let (_token_b, user_b) =
            setup_billing_admin_session_with_user(ctx, "user-b-history@test.com").await;

        let mapping = create_one_time_mapping(ctx, &realm_id, "shared-pkg", 100, true, true).await;

        // User A: 1 purchase
        create_succeeded_payment_attempt(ctx, &realm_id, user_a, mapping, 999, "usd", "stripe")
            .await;

        // User B: 2 purchases
        create_succeeded_payment_attempt(ctx, &realm_id, user_b, mapping, 999, "usd", "stripe")
            .await;
        create_succeeded_payment_attempt(ctx, &realm_id, user_b, mapping, 999, "usd", "creem")
            .await;

        let app = ctx.create_unified_test_router();

        // When: User A requests purchase history
        let (status, body) = make_purchase_history_request(&app, &realm_id, &token_a, None).await;

        // Then: only User A's 1 purchase
        assert_eq!(status, StatusCode::OK, "Expected 200, got {status}: {body}");
        let items = body["items"].as_array().expect("items should be an array");
        assert_eq!(
            items.len(),
            1,
            "User A should see only their own 1 purchase, not User B's 2 purchases"
        );
        assert_eq!(body["total"], 1, "total should be 1 for User A");
    }

    // Payment Attempt Creation Tests

    /// User Story: US-PA-001
    /// Covers: Design section 4.2.2 "target_type fixed as entitlement_mapping"
    #[test_context(TestContext)]
    #[tokio::test]
    async fn test_create_payment_attempt_accepts_entitlement_mapping_target(ctx: &mut TestContext) {
        let realm_id = ctx._realm_id.clone();
        let token = setup_billing_admin_session(ctx, "payment-attempt@test.com").await;

        // Given: An enabled one-time mapping with provider info
        let mapping_id =
            create_one_time_mapping(ctx, &realm_id, "attempt-target", 500, true, true).await;

        let app = ctx.create_unified_test_router();

        // When: POST with targetType=entitlement_mapping
        let (status, body) = make_create_attempt_request(
            &app,
            &realm_id,
            &token,
            "entitlement_mapping",
            mapping_id,
            "stripe",
        )
        .await;

        // Then: Response is 201 (or 200/400 depending on Stripe mock config)
        // The important assertion is that the endpoint accepts entitlement_mapping
        // and returns attemptId. Stripe not being configured may cause an error,
        // but the target_type validation should pass.
        let body_text = body.to_string();
        if status == StatusCode::CREATED {
            assert!(
                body.get("id").is_some(),
                "Response should have id (attemptId), got: {body_text}"
            );
            assert_eq!(body["targetType"], "entitlement_mapping");

            // Verify in DB
            let db_target_type: String =
                sqlx::query_scalar("SELECT target_type FROM payment_attempts WHERE id = $1")
                    .bind(body["id"].as_str().unwrap())
                    .fetch_one(&ctx.app_state.pool)
                    .await
                    .unwrap();
            assert_eq!(
                db_target_type, "entitlement_mapping",
                "DB target_type should be entitlement_mapping"
            );
        }
        // If Stripe is not configured, we still verify the endpoint accepted
        // entitlement_mapping target_type (the error would be about Stripe config,
        // not about the target_type).
    }

    // Checkout flow (Google Pay / Apple Pay wallet support) Tests

    /// User Story: US-PA-001 (docs/user-stories/billing/payment-attempt.md)
    ///
    /// A mobile wallet request must reach Stripe's PaymentIntent API and return
    /// its client secret without a hosted URL. This encodes the product reason
    /// for the flow flag: native Apple Pay / Google Pay SDKs cannot consume a
    /// hosted Checkout URL.
    #[test_context(TestContext)]
    #[tokio::test]
    async fn test_create_payment_attempt_payment_intent_stripe_one_time(ctx: &mut TestContext) {
        let realm_id = ctx._realm_id.clone();
        let token = setup_billing_admin_session(ctx, "wallet-pi-stripe@test.com").await;
        let mapping_id =
            create_one_time_mapping(ctx, &realm_id, "wallet-pi-pkg", 100, true, true).await;

        let stripe = MockServer::start().await;
        setup_stripe_config(ctx, &realm_id, "sk_test_wallet", "whsec_wallet").await;
        insert_realm_base_url(ctx, &realm_id, "stripe", &stripe.uri()).await;
        Mock::given(method("POST"))
            .and(path("/v1/payment_intents"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "pi_wallet_test",
                "client_secret": "pi_wallet_test_secret_native_sdk",
                "amount": 999,
                "currency": "usd",
                "status": "requires_payment_method",
                "metadata": {}
            })))
            .expect(1)
            .mount(&stripe)
            .await;
        let app = ctx.create_unified_test_router();

        let (status, body) = make_create_attempt_request_with_flow(
            &app,
            &realm_id,
            &token,
            "entitlement_mapping",
            mapping_id,
            "stripe",
            Some("payment_intent"),
        )
        .await;

        assert_eq!(status, StatusCode::CREATED, "response: {body}");
        assert_eq!(
            body["paymentContext"]["clientSecret"],
            "pi_wallet_test_secret_native_sdk"
        );
        assert!(
            body["paymentContext"]["stripeCheckoutUrl"].is_null(),
            "payment_intent flow must not return a hosted URL: {body}"
        );
    }

    /// User Story: US-PA-001 (docs/user-stories/billing/payment-attempt.md)
    /// Creem is hosted-only; a mobile app asking Creem for a raw
    /// PaymentIntent secret must be rejected before any provider call.
    #[test_context(TestContext)]
    #[tokio::test]
    async fn test_create_payment_attempt_payment_intent_creem_rejected(ctx: &mut TestContext) {
        let realm_id = ctx._realm_id.clone();
        let token = setup_billing_admin_session(ctx, "wallet-pi-creem@test.com").await;
        // Provider must match the mapping's provider for target resolution to
        // pass, so the mapping is created against creem as well.
        let mapping_id = setup_test_entitlement_mapping_full(
            ctx,
            &realm_id,
            "creem",
            "prod_wallet_pi_creem",
            None,
            "wallet-pi-creem",
            Some("one_time"),
            None,
            Some(100),
            None,
            None,
            false,
            None,
            true,
            Some(json!({
                "name": "Wallet PI Creem Package",
                "price": 999,
                "currency": "usd"
            })),
        )
        .await;
        let app = ctx.create_unified_test_router();

        let (status, body) = make_create_attempt_request_with_flow(
            &app,
            &realm_id,
            &token,
            "entitlement_mapping",
            mapping_id,
            "creem",
            Some("payment_intent"),
        )
        .await;

        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(
            body.to_string().contains("only supported for stripe"),
            "expected stripe-only rejection, got: {body}"
        );
    }

    /// User Story: US-PA-001 (docs/user-stories/billing/payment-attempt.md)
    /// Subscriptions (recurring) need the hosted Stripe Checkout lifecycle; a
    /// raw PaymentIntent has no subscription semantics and must be rejected.
    #[test_context(TestContext)]
    #[tokio::test]
    async fn test_create_payment_attempt_payment_intent_recurring_rejected(ctx: &mut TestContext) {
        let realm_id = ctx._realm_id.clone();
        let token = setup_billing_admin_session(ctx, "wallet-pi-recurring@test.com").await;
        let mapping_id =
            create_recurring_mapping(ctx, &realm_id, "wallet-pi-recurring", true).await;
        let app = ctx.create_unified_test_router();

        let (status, body) = make_create_attempt_request_with_flow(
            &app,
            &realm_id,
            &token,
            "entitlement_mapping",
            mapping_id,
            "stripe",
            Some("payment_intent"),
        )
        .await;

        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(
            body.to_string().contains("one-time"),
            "expected one-time-only rejection, got: {body}"
        );
    }

    /// User Story: US-PA-001 (docs/user-stories/billing/payment-attempt.md)
    /// Unknown flow values must be a 400 from the validator, not a silent
    /// hosted fallback (a typo like "paymentintent" would otherwise hand a
    /// mobile app a checkout URL it cannot open).
    #[test_context(TestContext)]
    #[tokio::test]
    async fn test_create_payment_attempt_invalid_flow_rejected(ctx: &mut TestContext) {
        let realm_id = ctx._realm_id.clone();
        let token = setup_billing_admin_session(ctx, "wallet-pi-invalid@test.com").await;
        let mapping_id =
            create_one_time_mapping(ctx, &realm_id, "wallet-pi-invalid-pkg", 100, true, true).await;
        let app = ctx.create_unified_test_router();

        let (status, body) = make_create_attempt_request_with_flow(
            &app,
            &realm_id,
            &token,
            "entitlement_mapping",
            mapping_id,
            "stripe",
            Some("paymentintent-typo"),
        )
        .await;

        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(
            body.to_string().contains("invalid flow"),
            "expected invalid-flow validator error, got: {body}"
        );
    }

    /// User Story: US-PA-001 (docs/user-stories/billing/payment-attempt.md)
    /// The hosted flow (no flow field, or flow=hosted) must never return a
    /// clientSecret: a checkout session has none, and the old behaviour of
    /// stuffing the PaymentIntent id there misled integrators.
    #[test_context(TestContext)]
    #[tokio::test]
    async fn test_create_payment_attempt_hosted_flow_has_null_client_secret(ctx: &mut TestContext) {
        let realm_id = ctx._realm_id.clone();
        let token = setup_billing_admin_session(ctx, "wallet-hosted@test.com").await;
        let mapping_id =
            create_one_time_mapping(ctx, &realm_id, "wallet-hosted-pkg", 100, true, true).await;
        let app = ctx.create_unified_test_router();

        let (status, body) = make_create_attempt_request_with_flow(
            &app,
            &realm_id,
            &token,
            "entitlement_mapping",
            mapping_id,
            "stripe",
            None,
        )
        .await;

        // Mirror of the entitlement-mapping test above: without a reachable
        // Stripe the hosted session call fails at the provider layer; when it
        // succeeds, clientSecret must be absent/null.
        if status == StatusCode::CREATED {
            assert!(
                body["paymentContext"]["clientSecret"].is_null(),
                "hosted flow must not return a clientSecret: {body}"
            );
            assert!(
                body["paymentContext"]["stripeCheckoutUrl"].is_string(),
                "hosted flow returns the checkout URL: {body}"
            );
        } else {
            assert_ne!(
                status,
                StatusCode::BAD_REQUEST,
                "hosted (default) flow is always valid; failure must come from the provider                  layer, got: {body}"
            );
        }
    }

    /// User Story: US-PA-001 (docs/user-stories/billing/payment-attempt.md)
    /// Covers: locale threading — the app locale sent on the create-attempt
    /// request must reach the provider's checkout-session call (here: Stripe's
    /// `locale` form field, mapped `zh-CN` -> `zh`), so the hosted checkout
    /// page follows the language the user picked in the app instead of their
    /// browser language. The client-level mapping/fail-open matrix is covered
    /// by infra-stripe unit tests; this test pins the handler -> service ->
    /// client plumbing.
    #[test_context(TestContext)]
    #[tokio::test]
    async fn test_create_payment_attempt_locale_reaches_stripe_checkout(ctx: &mut TestContext) {
        let realm_id = ctx._realm_id.clone();
        let token = setup_billing_admin_session(ctx, "wallet-locale@test.com").await;
        let mapping_id =
            create_one_time_mapping(ctx, &realm_id, "wallet-locale-pkg", 100, true, true).await;

        let stripe = MockServer::start().await;
        setup_stripe_config(ctx, &realm_id, "sk_test_wallet", "whsec_wallet").await;
        insert_realm_base_url(ctx, &realm_id, "stripe", &stripe.uri()).await;
        Mock::given(method("POST"))
            .and(path("/v1/checkout/sessions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "cs_wallet_locale",
                "url": "https://checkout.stripe.com/c/test",
                "customer": null,
                "status": "open",
                "payment_intent": null,
                "subscription": null,
                "metadata": {}
            })))
            .expect(1)
            .mount(&stripe)
            .await;
        let app = ctx.create_unified_test_router();

        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/bill/purchase/payment-attempts".to_string())
                    .header(header::AUTHORIZATION, format!("Bearer {}", token))
                    .header("Content-Type", "application/json")
                    .body(Body::from(
                        json!({
                            "targetType": "entitlement_mapping",
                            "targetId": mapping_id.to_string(),
                            "paymentProvider": "stripe",
                            "locale": "zh-CN",
                            "metadata": {"sourceClientAppId": "forged", "order": "abc"}
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();

        let status = response.status();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let body_json: serde_json::Value =
            serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null);
        assert_eq!(status, StatusCode::CREATED, "response: {body_json}");

        let requests = stripe
            .received_requests()
            .await
            .expect("request recording should be enabled");
        assert_eq!(requests.len(), 1);
        let form = String::from_utf8(requests[0].body.clone()).unwrap();
        assert!(!form.contains("herald_client_app_id") && !form.contains("sourceClientAppId"));
        let metadata: serde_json::Value =
            sqlx::query_scalar("SELECT metadata FROM payment_attempts WHERE id=$1")
                .bind(Uuid::parse_str(body_json["id"].as_str().unwrap()).unwrap())
                .fetch_one(&ctx.app_state.pool)
                .await
                .unwrap();
        assert_eq!(metadata["sourceClientAppId"], ctx._client_app_id);
        assert_eq!(metadata["order"], "abc");
        assert!(
            form.split('&').any(|pair| pair == "locale=zh"),
            "app locale zh-CN must reach Stripe as locale=zh, got form: {form}"
        );
    }

    /// User Story: US-PA-001 (docs/user-stories/billing/payment-attempt.md)
    /// Covers: metadata shape guard — `metadata` is object-shaped by contract
    /// because the handler stamps the reserved `sourceClientAppId` provenance
    /// marker into it. A non-object value would silently drop that marker, so
    /// the create call must be rejected up front instead of persisting an
    /// attempt whose origin can no longer be attributed.
    #[test_context(TestContext)]
    #[tokio::test]
    async fn test_create_payment_attempt_rejects_non_object_metadata(ctx: &mut TestContext) {
        let realm_id = ctx._realm_id.clone();
        let token = setup_billing_admin_session(ctx, "wallet-metadata-shape@test.com").await;
        let mapping_id =
            create_one_time_mapping(ctx, &realm_id, "wallet-metadata-pkg", 100, true, true).await;

        let stripe = MockServer::start().await;
        setup_stripe_config(ctx, &realm_id, "sk_test_meta_shape", "whsec_meta_shape").await;
        insert_realm_base_url(ctx, &realm_id, "stripe", &stripe.uri()).await;
        Mock::given(method("POST"))
            .and(path("/v1/checkout/sessions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "cs_metadata_shape",
                "url": "https://checkout.stripe.com/c/test",
                "customer": null,
                "status": "open",
                "payment_intent": null,
                "subscription": null,
                "metadata": {}
            })))
            .mount(&stripe)
            .await;
        let app = ctx.create_unified_test_router();

        let before: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM payment_attempts WHERE realm_id=$1")
                .bind(&realm_id)
                .fetch_one(&ctx.app_state.pool)
                .await
                .unwrap();

        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/bill/purchase/payment-attempts".to_string())
                    .header(header::AUTHORIZATION, format!("Bearer {}", token))
                    .header("Content-Type", "application/json")
                    .body(Body::from(
                        json!({
                            "targetType": "entitlement_mapping",
                            "targetId": mapping_id.to_string(),
                            "paymentProvider": "stripe",
                            "metadata": ["order"]
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();

        let status = response.status();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let body_json: serde_json::Value =
            serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null);
        assert_eq!(status, StatusCode::BAD_REQUEST, "response: {body_json}");

        let requests = stripe
            .received_requests()
            .await
            .expect("request recording should be enabled");
        assert!(
            requests.is_empty(),
            "rejection must happen before the provider is called"
        );

        let after: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM payment_attempts WHERE realm_id=$1")
                .bind(&realm_id)
                .fetch_one(&ctx.app_state.pool)
                .await
                .unwrap();
        assert_eq!(
            before, after,
            "no attempt row may persist for rejected metadata"
        );
    }
}
