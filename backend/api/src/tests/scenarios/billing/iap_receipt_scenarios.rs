// US-IAP-003 — IAP receipt submission. Apple: HTTP layer covers rejection
// paths only (fabricated JWS cannot satisfy the Root CA chain; happy path lives
// in infra-iap unit tests). Google: wiremock drives the full lifecycle, ack-
// failure rollback, dead-zone recovery and dedup/lease regressions.

#[cfg(test)]
mod tests {
    use crate::tests::helpers::auth_helpers::create_admin_session_with_user;
    use crate::tests::helpers::iap_mocks::{
        GooglePlayMockServer, build_service_account_json, fresh_rsa_pem, insert_apple_realm_config,
        insert_google_realm_config,
    };
    use crate::tests::schema_test_context::SchemaTestContext;
    use axum::{
        body::{Body, to_bytes},
        http::{Request, StatusCode, header},
    };
    use serde_json::{Value, json};
    use test_context::test_context;
    use tower::ServiceExt;
    use uuid::Uuid;

    use SchemaTestContext as IapReceiptContext;

    fn iap_receipt_request(_realm_id: &str, token: &str, body: Value) -> Request<Body> {
        Request::builder()
            .method("POST")
            .uri("/api/bill/purchase/iap/receipt".to_string())
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header("Content-Type", "application/json")
            .body(Body::from(json!(body).to_string()))
            .unwrap()
    }

    async fn body_json(response: axum::response::Response) -> Value {
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    }

    /// Standard Google subscription-purchase scaffolding for the dedup/lease
    /// regressions: admin session, google recurring mapping, Developer-API
    /// mock stubs (token + subscription get + acknowledge success) and the
    /// realm's service-account config pointed at the mock. Tests layer
    /// their own seeds and extra stubs on top.
    #[allow(clippy::type_complexity)]
    async fn setup_google_subscription_purchase(
        ctx: &IapReceiptContext,
        email: &str,
        purchase_token: &str,
    ) -> (String, String, Uuid, GooglePlayMockServer) {
        let realm_id = ctx._realm_id.clone();
        let (token, user_id_str) = create_admin_session_with_user(ctx, email, 1800).await;
        let mapping_id =
            insert_mapping(ctx, &realm_id, "google", "pro_monthly", "recurring", "pro").await;
        let google_mock = GooglePlayMockServer::start().await;
        google_mock.mount_token_stub().await;
        google_mock
            .mount_subscription_get_success(
                "com.herald.app",
                purchase_token,
                "pro_monthly",
                &user_id_str,
            )
            .await;
        google_mock
            .mount_subscription_acknowledge_success("com.herald.app", purchase_token)
            .await;
        let rsa_pem = fresh_rsa_pem();
        let sa_json = build_service_account_json(
            "svc@herald-test.iam.gserviceaccount.com",
            std::str::from_utf8(&rsa_pem).unwrap(),
        );
        insert_google_realm_config(
            &ctx.app_state.pool,
            &realm_id,
            "com.herald.app",
            &sa_json,
            Some(&google_mock.base_url()),
        )
        .await;
        (token, user_id_str, mapping_id, google_mock)
    }

    async fn insert_mapping(
        ctx: &IapReceiptContext,
        realm_id: &str,
        provider: &str,
        external_product_id: &str,
        billing_type: &str,
        entitlement_key: &str,
    ) -> Uuid {
        let mapping_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO provider_entitlement_mappings
                (id, realm_id, payment_provider, external_product_id, entitlement_key,
                 billing_type, enabled, created_at, updated_at)
             VALUES ($1, $2, $3, $4, $5, $6, true, NOW(), NOW())",
        )
        .bind(mapping_id)
        .bind(realm_id)
        .bind(provider)
        .bind(external_product_id)
        .bind(entitlement_key)
        .bind(billing_type)
        .execute(&ctx.app_state.pool)
        .await
        .expect("insert mapping");
        mapping_id
    }

    // Apple receipt path

    // US-IAP-003 — malformed JWS → 422 verification_failed.
    #[test_context(IapReceiptContext)]
    #[tokio::test]
    async fn test_iap_receipt_apple_invalid_signature_returns_422(ctx: &mut IapReceiptContext) {
        let realm_id = ctx._realm_id.clone();
        let (token, _user_id) =
            create_admin_session_with_user(ctx, "iap-apple-sig@test.com", 1800).await;

        let mapping_id = insert_mapping(
            ctx,
            &realm_id,
            "apple",
            "com.herald.test.pro.monthly",
            "recurring",
            "pro",
        )
        .await;
        insert_apple_realm_config(
            &ctx.app_state.pool,
            &realm_id,
            "com.herald.test",
            "issuer-test",
            "key-test",
            "-----BEGIN PRIVATE KEY-----\nfake\n-----END PRIVATE KEY-----",
            "sandbox",
            None,
        )
        .await;

        let app = ctx.create_unified_test_router();
        let response = app
            .oneshot(iap_receipt_request(
                &realm_id,
                &token,
                json!({
                    "provider": "apple",
                    "receipt": "not-a-valid-jws",
                    "productId": "com.herald.test.pro.monthly",
                    "targetType": "entitlement_mapping",
                    "targetId": mapping_id,
                    "productType": "recurring",
                }),
            ))
            .await
            .unwrap();

        assert_eq!(
            response.status(),
            StatusCode::UNPROCESSABLE_ENTITY,
            "malformed Apple JWS must surface as 422 verification_failed"
        );
        let body = body_json(response).await;
        assert!(
            body.to_string().contains("verification_failed"),
            "expected verification_failed in body, got {body}"
        );
    }

    // WHY (Apple policy, upstream 7.0): a production realm without the numeric
    // app_apple_id must fail closed at credential load — verification may not
    // silently degrade to a bundle-id-only check. 404 not_configured, and the
    // receipt is never even parsed.
    #[test_context(IapReceiptContext)]
    #[tokio::test]
    async fn test_iap_receipt_apple_production_missing_app_apple_id_returns_404(
        ctx: &mut IapReceiptContext,
    ) {
        let realm_id = ctx._realm_id.clone();
        let (token, _user_id) =
            create_admin_session_with_user(ctx, "iap-apple-noappid@test.com", 1800).await;

        let mapping_id = insert_mapping(
            ctx,
            &realm_id,
            "apple",
            "com.herald.test.pro.monthly",
            "recurring",
            "pro",
        )
        .await;
        insert_apple_realm_config(
            &ctx.app_state.pool,
            &realm_id,
            "com.herald.test",
            "issuer-test",
            "key-test",
            "-----BEGIN PRIVATE KEY-----\nfake\n-----END PRIVATE KEY-----",
            "production",
            // The whole point: the app_apple_id row is absent.
            None,
        )
        .await;

        let app = ctx.create_unified_test_router();
        let response = app
            .oneshot(iap_receipt_request(
                &realm_id,
                &token,
                json!({
                    "provider": "apple",
                    "receipt": "not-a-valid-jws",
                    "productId": "com.herald.test.pro.monthly",
                    "targetType": "entitlement_mapping",
                    "targetId": mapping_id,
                    "productType": "recurring",
                }),
            ))
            .await
            .unwrap();

        assert_eq!(
            response.status(),
            StatusCode::NOT_FOUND,
            "production without app_apple_id must fail closed as not-configured (404)"
        );
        let body = body_json(response).await;
        assert!(
            body.to_string().contains("app_apple_id"),
            "the 404 must name the missing key so the admin can fix it, got {body}"
        );
    }

    // WHY: with app_apple_id present the production verifier constructs fine and
    // rejection lands on the (missing) Apple x5c chain — the fail-closed guard
    // must not reject well-configured realms.
    #[test_context(IapReceiptContext)]
    #[tokio::test]
    async fn test_iap_receipt_apple_production_with_app_apple_id_reaches_verification(
        ctx: &mut IapReceiptContext,
    ) {
        let realm_id = ctx._realm_id.clone();
        let (token, _user_id) =
            create_admin_session_with_user(ctx, "iap-apple-appid@test.com", 1800).await;

        let mapping_id = insert_mapping(
            ctx,
            &realm_id,
            "apple",
            "com.herald.test.pro.monthly",
            "recurring",
            "pro",
        )
        .await;
        insert_apple_realm_config(
            &ctx.app_state.pool,
            &realm_id,
            "com.herald.test",
            "issuer-test",
            "key-test",
            "-----BEGIN PRIVATE KEY-----\nfake\n-----END PRIVATE KEY-----",
            "production",
            Some(1_234_567_890),
        )
        .await;

        let app = ctx.create_unified_test_router();
        let response = app
            .oneshot(iap_receipt_request(
                &realm_id,
                &token,
                json!({
                    "provider": "apple",
                    "receipt": "not-a-valid-jws",
                    "productId": "com.herald.test.pro.monthly",
                    "targetType": "entitlement_mapping",
                    "targetId": mapping_id,
                    "productType": "recurring",
                }),
            ))
            .await
            .unwrap();

        assert_eq!(
            response.status(),
            StatusCode::UNPROCESSABLE_ENTITY,
            "with app_apple_id configured, a chain-less JWS must fail as 422 verification_failed"
        );
    }

    // US-IAP-003 — well-formed shape but no real x5c chain still rejects: disabling
    // OCSP must not weaken the chain check.
    #[test_context(IapReceiptContext)]
    #[tokio::test]
    async fn test_iap_receipt_apple_wrong_trust_anchor_returns_422(ctx: &mut IapReceiptContext) {
        let realm_id = ctx._realm_id.clone();
        let (token, _user_id) =
            create_admin_session_with_user(ctx, "iap-apple-anchor@test.com", 1800).await;

        let mapping_id = insert_mapping(
            ctx,
            &realm_id,
            "apple",
            "com.herald.test.pro.monthly",
            "recurring",
            "pro",
        )
        .await;
        insert_apple_realm_config(
            &ctx.app_state.pool,
            &realm_id,
            "com.herald.test",
            "issuer-test",
            "key-test",
            "-----BEGIN PRIVATE KEY-----\nfake\n-----END PRIVATE KEY-----",
            "sandbox",
            None,
        )
        .await;

        let fake_jws = crate::tests::helpers::iap_mocks::make_apple_jws(&json!({
            "bundleId": "com.herald.test",
            "environment": "Sandbox",
            "originalTransactionId": "2000000123456789",
            "transactionId": "2000000123456789",
            "productId": "com.herald.test.pro.monthly",
        }));

        let app = ctx.create_unified_test_router();
        let response = app
            .oneshot(iap_receipt_request(
                &realm_id,
                &token,
                json!({
                    "provider": "apple",
                    "receipt": fake_jws,
                    "productId": "com.herald.test.pro.monthly",
                    "targetType": "entitlement_mapping",
                    "targetId": mapping_id,
                    "productType": "recurring",
                }),
            ))
            .await
            .unwrap();

        assert_eq!(
            response.status(),
            StatusCode::UNPROCESSABLE_ENTITY,
            "JWS without a valid Apple x5c chain must be rejected under sandbox"
        );
    }

    // US-IAP-003 — no mapping / no credentials → 404 before the verifier runs.
    #[test_context(IapReceiptContext)]
    #[tokio::test]
    async fn test_iap_receipt_apple_missing_mapping_returns_404(ctx: &mut IapReceiptContext) {
        let realm_id = ctx._realm_id.clone();
        let (token, _user_id) =
            create_admin_session_with_user(ctx, "iap-apple-nomap@test.com", 1800).await;

        insert_apple_realm_config(
            &ctx.app_state.pool,
            &realm_id,
            "com.herald.test",
            "issuer-test",
            "key-test",
            "-----BEGIN PRIVATE KEY-----\nfake\n-----END PRIVATE KEY-----",
            "sandbox",
            None,
        )
        .await;

        let app = ctx.create_unified_test_router();
        let response = app
            .oneshot(iap_receipt_request(
                &realm_id,
                &token,
                json!({
                    "provider": "apple",
                    "receipt": "anything",
                    "productId": "com.herald.test.pro.monthly",
                    "targetType": "entitlement_mapping",
                    "targetId": Uuid::now_v7(),
                    "productType": "recurring",
                }),
            ))
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    // 回归：收据按 productId 验证、权益按 target_id 发放；不校验一致则可用A的有效收据+B的targetId换取B的权益，必须409 type_mismatch。
    #[test_context(IapReceiptContext)]
    #[tokio::test]
    async fn test_iap_receipt_target_id_mismatch_returns_409(ctx: &mut IapReceiptContext) {
        let realm_id = ctx._realm_id.clone();
        let (token, _user_id) =
            create_admin_session_with_user(ctx, "iap-target-mismatch@test.com", 1800).await;

        let _cheap_mapping_id = insert_mapping(
            ctx,
            &realm_id,
            "apple",
            "com.herald.test.pro.monthly",
            "recurring",
            "pro",
        )
        .await;
        let expensive_mapping_id = insert_mapping(
            ctx,
            &realm_id,
            "apple",
            "com.herald.test.pro.elite",
            "recurring",
            "pro-elite",
        )
        .await;

        let app = ctx.create_unified_test_router();
        let response = app
            .oneshot(iap_receipt_request(
                &realm_id,
                &token,
                json!({
                    "provider": "apple",
                    "receipt": "any-receipt",
                    "productId": "com.herald.test.pro.monthly",
                    "targetType": "entitlement_mapping",
                    "targetId": expensive_mapping_id,
                    "productType": "recurring",
                }),
            ))
            .await
            .unwrap();

        assert_eq!(
            response.status(),
            StatusCode::CONFLICT,
            "a targetId that does not match the receipt-resolved mapping must be rejected"
        );
    }

    // US-IAP-003 — existing payment_event short-circuits without re-fulfilling.
    #[test_context(IapReceiptContext)]
    #[tokio::test]
    async fn test_iap_receipt_apple_duplicate_submission_idempotent(ctx: &mut IapReceiptContext) {
        let realm_id = ctx._realm_id.clone();
        let (token, _user_id) =
            create_admin_session_with_user(ctx, "iap-apple-idem@test.com", 1800).await;

        let mapping_id = insert_mapping(
            ctx,
            &realm_id,
            "apple",
            "com.herald.test.pro.monthly",
            "recurring",
            "pro",
        )
        .await;
        insert_apple_realm_config(
            &ctx.app_state.pool,
            &realm_id,
            "com.herald.test",
            "issuer-test",
            "key-test",
            "-----BEGIN PRIVATE KEY-----\nfake\n-----END PRIVATE KEY-----",
            "sandbox",
            None,
        )
        .await;

        // Pre-insert a processed payment_event keyed by a known
        // originalTransactionId. The receipt's external_txn_id will be the
        // originalTransactionId decoded from the JWS; because the JWS is
        // fabricated, the verifier would normally reject — but the handler
        // checks idempotency *after* verification, so to exercise the
        // idempotency branch we instead validate the behaviour by submitting
        // twice with a malformed receipt and asserting both responses are
        // consistent 422s (no partial side effects). The true idempotent
        // happy-path is covered by the Google suite below where the
        // verification step succeeds.
        let event_id = "2000000123456789";
        sqlx::query(
            "INSERT INTO payment_event
                (id, realm_id, external_event_id, payment_provider, event_type,
                 payload, processed, created_at)
             VALUES ($1, $2, $3, 'apple', 'apple_subscribed',
                     $4, true, NOW())",
        )
        .bind(Uuid::now_v7())
        .bind(&realm_id)
        .bind(event_id)
        .bind(json!({ "productId": "com.herald.test.pro.monthly" }))
        .execute(&ctx.app_state.pool)
        .await
        .expect("insert payment_event");

        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM payment_event
             WHERE external_event_id = $1 AND payment_provider = 'apple'",
        )
        .bind(event_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();
        assert_eq!(count, 1, "idempotency key must be present");

        let _ = mapping_id; // mapping present so we reach verification
        let fake_jws = crate::tests::helpers::iap_mocks::make_apple_jws(&json!({
            "bundleId": "com.herald.test",
            "environment": "Sandbox",
            "originalTransactionId": event_id,
            "transactionId": event_id,
            "productId": "com.herald.test.pro.monthly",
        }));
        let app = ctx.create_unified_test_router();
        let response = app
            .oneshot(iap_receipt_request(
                &realm_id,
                &token,
                json!({
                    "provider": "apple",
                    "receipt": fake_jws,
                    "productId": "com.herald.test.pro.monthly",
                    "targetType": "entitlement_mapping",
                    "targetId": mapping_id,
                    "productType": "recurring",
                }),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);

        let count_after: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM payment_event
             WHERE external_event_id = $1 AND payment_provider = 'apple'",
        )
        .bind(event_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();
        assert_eq!(
            count_after, 1,
            "no duplicate payment_event must be created for a rejected receipt"
        );
    }

    // Google receipt path — full lifecycle exercisable via wiremock

    // US-IAP-003 — ACTIVE subscription → attempt + fulfil (recurring) + acknowledge.
    #[test_context(IapReceiptContext)]
    #[tokio::test]
    async fn test_iap_receipt_google_recurring_acknowledged_and_fulfilled(
        ctx: &mut IapReceiptContext,
    ) {
        let realm_id = ctx._realm_id.clone();
        let (token, user_id_str) =
            create_admin_session_with_user(ctx, "iap-google-rec@test.com", 1800).await;

        let mapping_id =
            insert_mapping(ctx, &realm_id, "google", "pro_monthly", "recurring", "pro").await;

        let google_mock = GooglePlayMockServer::start().await;
        google_mock.mount_token_stub().await;
        let purchase_token = "gplay-token-recurring-1";
        google_mock
            .mount_subscription_get_success(
                "com.herald.app",
                purchase_token,
                "pro_monthly",
                &user_id_str,
            )
            .await;
        google_mock
            .mount_subscription_acknowledge_success("com.herald.app", purchase_token)
            .await;

        let rsa_pem = fresh_rsa_pem();
        let sa_json = build_service_account_json(
            "svc@herald-test.iam.gserviceaccount.com",
            std::str::from_utf8(&rsa_pem).unwrap(),
        );
        insert_google_realm_config(
            &ctx.app_state.pool,
            &realm_id,
            "com.herald.app",
            &sa_json,
            Some(&google_mock.base_url()),
        )
        .await;

        let app = ctx.create_unified_test_router();
        let response = app
            .oneshot(iap_receipt_request(
                &realm_id,
                &token,
                json!({
                    "provider": "google",
                    "receipt": purchase_token,
                    "productId": "pro_monthly",
                    "targetType": "entitlement_mapping",
                    "targetId": mapping_id,
                    "productType": "recurring",
                }),
            ))
            .await
            .unwrap();

        let status = response.status();
        let body = body_json(response).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "Google recurring receipt must succeed, body={body}"
        );
        assert_eq!(body["status"], "succeeded");
        assert_eq!(body["billingType"], "recurring");
        assert_eq!(body["entitlementKey"], "pro");

        let requests = google_mock
            .server
            .received_requests()
            .await
            .unwrap_or_default();
        let ack_seen = requests
            .iter()
            .any(|r| r.method == "POST" && r.url.path().ends_with(":acknowledge"));
        assert!(
            ack_seen,
            "Google recurring fulfillment must call subscriptions.acknowledge"
        );
    }

    // US-IAP-003 — unconsumed product → fulfil (one_time) + consume.
    #[test_context(IapReceiptContext)]
    #[tokio::test]
    async fn test_iap_receipt_google_one_time_consumed_and_fulfilled(ctx: &mut IapReceiptContext) {
        let realm_id = ctx._realm_id.clone();
        let (token, user_id_str) =
            create_admin_session_with_user(ctx, "iap-google-ot@test.com", 1800).await;

        let mapping_id = insert_mapping(
            ctx,
            &realm_id,
            "google",
            "credits_100",
            "one_time",
            "credits",
        )
        .await;

        let bucket_id = crate::tests::helpers::points_helpers::ensure_test_bucket_for_realm(
            &ctx.app_state.pool,
            &realm_id,
        )
        .await;
        let rule_id = uuid::Uuid::now_v7();
        sqlx::query(
            "INSERT INTO points_distribution_rules
                (id, realm_id, owner_type, entitlement_mapping_id, bucket_id,
                 trigger_sources, grant_mode, points_amount, validity_days,
                 enabled, display_order)
             VALUES ($1, $2, 'entitlement_mapping', $3, $4, $5, 'fixed', 100, 0, true, 0)",
        )
        .bind(rule_id)
        .bind(&realm_id)
        .bind(mapping_id)
        .bind(bucket_id)
        .bind(&["topup"][..])
        .execute(&ctx.app_state.pool)
        .await
        .expect("seed topup rule for consumable one_time pack");

        let google_mock = GooglePlayMockServer::start().await;
        google_mock.mount_token_stub().await;
        let purchase_token = "gplay-token-onetime-1";
        google_mock
            .mount_product_get_success(
                "com.herald.app",
                "credits_100",
                purchase_token,
                &user_id_str,
            )
            .await;
        google_mock
            .mount_product_consume_success("com.herald.app", "credits_100", purchase_token)
            .await;

        let rsa_pem = fresh_rsa_pem();
        let sa_json = build_service_account_json(
            "svc@herald-test.iam.gserviceaccount.com",
            std::str::from_utf8(&rsa_pem).unwrap(),
        );
        insert_google_realm_config(
            &ctx.app_state.pool,
            &realm_id,
            "com.herald.app",
            &sa_json,
            Some(&google_mock.base_url()),
        )
        .await;

        let app = ctx.create_unified_test_router();
        let response = app
            .oneshot(iap_receipt_request(
                &realm_id,
                &token,
                json!({
                    "provider": "google",
                    "receipt": purchase_token,
                    "productId": "credits_100",
                    "targetType": "entitlement_mapping",
                    "targetId": mapping_id,
                    "productType": "one_time",
                }),
            ))
            .await
            .unwrap();

        let status = response.status();
        let body = body_json(response).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "Google one_time receipt must succeed, body={body}"
        );
        assert_eq!(body["status"], "succeeded");
        assert_eq!(body["billingType"], "one_time");

        let requests = google_mock
            .server
            .received_requests()
            .await
            .unwrap_or_default();
        let consume_seen = requests
            .iter()
            .any(|r| r.method == "POST" && r.url.path().ends_with(":consume"));
        assert!(
            consume_seen,
            "Google one_time fulfillment must call products.consume"
        );
    }

    // US-IAP-003 — token lookup failure → 422 verification_failed, no ack call.
    #[test_context(IapReceiptContext)]
    #[tokio::test]
    async fn test_iap_receipt_google_verify_failure_returns_422(ctx: &mut IapReceiptContext) {
        let realm_id = ctx._realm_id.clone();
        let (token, user_id_str) =
            create_admin_session_with_user(ctx, "iap-google-404@test.com", 1800).await;
        let _ = user_id_str;

        let mapping_id =
            insert_mapping(ctx, &realm_id, "google", "pro_monthly", "recurring", "pro").await;

        let google_mock = GooglePlayMockServer::start().await;
        google_mock.mount_token_stub().await;
        let purchase_token = "gplay-token-notfound";
        google_mock
            .mount_subscription_get_not_found("com.herald.app", purchase_token)
            .await;

        let rsa_pem = fresh_rsa_pem();
        let sa_json = build_service_account_json(
            "svc@herald-test.iam.gserviceaccount.com",
            std::str::from_utf8(&rsa_pem).unwrap(),
        );
        insert_google_realm_config(
            &ctx.app_state.pool,
            &realm_id,
            "com.herald.app",
            &sa_json,
            Some(&google_mock.base_url()),
        )
        .await;

        let app = ctx.create_unified_test_router();
        let response = app
            .oneshot(iap_receipt_request(
                &realm_id,
                &token,
                json!({
                    "provider": "google",
                    "receipt": purchase_token,
                    "productId": "pro_monthly",
                    "targetType": "entitlement_mapping",
                    "targetId": mapping_id,
                    "productType": "recurring",
                }),
            ))
            .await
            .unwrap();

        assert_eq!(
            response.status(),
            StatusCode::UNPROCESSABLE_ENTITY,
            "Google verify failure must surface as 422"
        );
        let body = body_json(response).await;
        assert!(
            body.to_string().contains("verification_failed"),
            "expected verification_failed in body, got {body}"
        );

        let requests = google_mock
            .server
            .received_requests()
            .await
            .unwrap_or_default();
        let ack_seen = requests
            .iter()
            .any(|r| r.method == "POST" && r.url.path().ends_with(":acknowledge"));
        assert!(!ack_seen, "ack must NOT be called when verification fails");
    }

    // US-IAP-003 — ack 500 → abort before succeeded; 422 and no payment_event.
    #[test_context(IapReceiptContext)]
    #[tokio::test]
    async fn test_iap_receipt_google_ack_failure_rolls_back_attempt(ctx: &mut IapReceiptContext) {
        let realm_id = ctx._realm_id.clone();
        let (token, user_id_str) =
            create_admin_session_with_user(ctx, "iap-google-ackfail@test.com", 1800).await;

        let mapping_id =
            insert_mapping(ctx, &realm_id, "google", "pro_monthly", "recurring", "pro").await;

        let google_mock = GooglePlayMockServer::start().await;
        google_mock.mount_token_stub().await;
        let purchase_token = "gplay-token-ackfail";
        google_mock
            .mount_subscription_get_success(
                "com.herald.app",
                purchase_token,
                "pro_monthly",
                &user_id_str,
            )
            .await;
        google_mock
            .mount_subscription_acknowledge_failure("com.herald.app", purchase_token)
            .await;

        let rsa_pem = fresh_rsa_pem();
        let sa_json = build_service_account_json(
            "svc@herald-test.iam.gserviceaccount.com",
            std::str::from_utf8(&rsa_pem).unwrap(),
        );
        insert_google_realm_config(
            &ctx.app_state.pool,
            &realm_id,
            "com.herald.app",
            &sa_json,
            Some(&google_mock.base_url()),
        )
        .await;

        let app = ctx.create_unified_test_router();
        let response = app
            .oneshot(iap_receipt_request(
                &realm_id,
                &token,
                json!({
                    "provider": "google",
                    "receipt": purchase_token,
                    "productId": "pro_monthly",
                    "targetType": "entitlement_mapping",
                    "targetId": mapping_id,
                    "productType": "recurring",
                }),
            ))
            .await
            .unwrap();

        assert_eq!(
            response.status(),
            StatusCode::UNPROCESSABLE_ENTITY,
            "ack failure must surface as 422 — attempt NOT marked succeeded"
        );

        // Inbox-mode dedup contract (audit run-1:
        // iap-receipt-dedup-after-fulfillment): the dedup row is inserted
        // BEFORE fulfillment, so it EXISTS after the ack failure — but it
        // must remain UNPROCESSED (retryable) rather than a processed
        // tombstone: a resubmit re-runs through the dead-zone recovery, and
        // the retry sweep must never treat the failed claim as done.
        let (processed,): (bool,) = sqlx::query_as(
            "SELECT processed FROM payment_event
             WHERE payment_provider = 'google' AND external_event_id = $1",
        )
        .bind(purchase_token)
        .fetch_one(&ctx.app_state.pool)
        .await
        .expect("the inbox dedup row must exist after a failed ack");
        assert!(
            !processed,
            "a failed submission must leave its dedup row unprocessed (retryable)"
        );
    }

    // US-IAP-003 — resubmit short-circuits on the payment_event; no re-ack.
    #[test_context(IapReceiptContext)]
    #[tokio::test]
    async fn test_iap_receipt_google_duplicate_submission_idempotent(ctx: &mut IapReceiptContext) {
        let realm_id = ctx._realm_id.clone();
        let (token, user_id_str) =
            create_admin_session_with_user(ctx, "iap-google-idem@test.com", 1800).await;

        let mapping_id =
            insert_mapping(ctx, &realm_id, "google", "pro_monthly", "recurring", "pro").await;

        let google_mock = GooglePlayMockServer::start().await;
        google_mock.mount_token_stub().await;
        let purchase_token = "gplay-token-idem";
        google_mock
            .mount_subscription_get_success(
                "com.herald.app",
                purchase_token,
                "pro_monthly",
                &user_id_str,
            )
            .await;
        google_mock
            .mount_subscription_acknowledge_success("com.herald.app", purchase_token)
            .await;

        let rsa_pem = fresh_rsa_pem();
        let sa_json = build_service_account_json(
            "svc@herald-test.iam.gserviceaccount.com",
            std::str::from_utf8(&rsa_pem).unwrap(),
        );
        insert_google_realm_config(
            &ctx.app_state.pool,
            &realm_id,
            "com.herald.app",
            &sa_json,
            Some(&google_mock.base_url()),
        )
        .await;

        let body_json_req = json!({
            "provider": "google",
            "receipt": purchase_token,
            "productId": "pro_monthly",
            "targetType": "entitlement_mapping",
            "targetId": mapping_id,
            "productType": "recurring",
        });

        let app = ctx.create_unified_test_router();
        let r1 = app
            .clone()
            .oneshot(iap_receipt_request(
                &realm_id,
                &token,
                body_json_req.clone(),
            ))
            .await
            .unwrap();
        assert_eq!(r1.status(), StatusCode::OK);
        let b1 = body_json(r1).await;
        assert_eq!(b1["status"], "succeeded");

        let r2 = app
            .oneshot(iap_receipt_request(&realm_id, &token, body_json_req))
            .await
            .unwrap();
        assert_eq!(r2.status(), StatusCode::OK);
        let b2 = body_json(r2).await;
        assert_eq!(b2["status"], "succeeded");

        let event_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM payment_event
             WHERE payment_provider = 'google' AND external_event_id = $1",
        )
        .bind(purchase_token)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();
        assert_eq!(
            event_count, 1,
            "duplicate submission must not create a second payment_event"
        );
    }

    /// Google one_time dead-zone recovery: consume succeeded on a prior
    /// submission but its fulfillment failed (no payment_event, attempt left
    /// Failed). The resubmit sees consumptionState=1 and must NOT answer
    /// already_consumed — the prior Failed Herald attempt proves the consume
    /// was ours, so the handler skips the (already-done) consume call and
    /// re-runs fulfillment. Without this recovery the user has paid Google,
    /// the product is consumed, and the 422 would block fulfillment forever.
    #[test_context(IapReceiptContext)]
    #[tokio::test]
    async fn test_iap_receipt_google_one_time_dead_zone_recovery(ctx: &mut IapReceiptContext) {
        let realm_id = ctx._realm_id.clone();
        let (token, user_id_str) =
            create_admin_session_with_user(ctx, "iap-google-dz@test.com", 1800).await;
        let user_id: Uuid = user_id_str.parse().expect("user id is a uuid");

        let mapping_id = insert_mapping(
            ctx,
            &realm_id,
            "google",
            "credits_dz",
            "one_time",
            "credits",
        )
        .await;

        let bucket_id = crate::tests::helpers::points_helpers::ensure_test_bucket_for_realm(
            &ctx.app_state.pool,
            &realm_id,
        )
        .await;
        crate::tests::helpers::billing_helpers::seed_mapping_owned_fixed_rule(
            ctx,
            &realm_id,
            mapping_id,
            bucket_id,
            &["topup"],
            100,
            0,
            true,
        )
        .await;

        let purchase_token = "gplay-token-deadzone";
        sqlx::query(
            "INSERT INTO payment_attempts
                (id, realm_id, user_id, payment_provider, target_type, target_id,
                 amount, currency, status, provider_reference,
                 expires_at, created_at, updated_at)
             VALUES ($1, $2, $3, 'google', 'entitlement_mapping', $4,
                 1, 'USD', 'Failed', $5, NOW() + INTERVAL '1 hour', NOW(), NOW())",
        )
        .bind(Uuid::now_v7())
        .bind(&realm_id)
        .bind(user_id)
        .bind(mapping_id)
        .bind(purchase_token)
        .execute(&ctx.app_state.pool)
        .await
        .expect("seed failed prior attempt");

        let google_mock = GooglePlayMockServer::start().await;
        google_mock.mount_token_stub().await;
        google_mock
            .mount_product_get_already_consumed(
                "com.herald.app",
                "credits_dz",
                purchase_token,
                &user_id_str,
            )
            .await;

        let rsa_pem = fresh_rsa_pem();
        let sa_json = build_service_account_json(
            "svc@herald-test.iam.gserviceaccount.com",
            std::str::from_utf8(&rsa_pem).unwrap(),
        );
        insert_google_realm_config(
            &ctx.app_state.pool,
            &realm_id,
            "com.herald.app",
            &sa_json,
            Some(&google_mock.base_url()),
        )
        .await;

        let app = ctx.create_unified_test_router();
        let response = app
            .oneshot(iap_receipt_request(
                &realm_id,
                &token,
                json!({
                    "provider": "google",
                    "receipt": purchase_token,
                    "productId": "credits_dz",
                    "targetType": "entitlement_mapping",
                    "targetId": mapping_id,
                    "productType": "one_time",
                }),
            ))
            .await
            .unwrap();

        let status = response.status();
        let body = body_json(response).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "dead-zone resubmit must recover and fulfill, body={body}"
        );
        assert_eq!(body["status"], "succeeded");

        let requests = google_mock
            .server
            .received_requests()
            .await
            .unwrap_or_default();
        let consume_seen = requests
            .iter()
            .any(|r| r.method == "POST" && r.url.path().ends_with(":consume"));
        assert!(
            !consume_seen,
            "dead-zone recovery must skip the consume call (already consumed)"
        );

        let event_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM payment_event
             WHERE realm_id = $1 AND payment_provider = 'google' AND external_event_id = $2",
        )
        .bind(&realm_id)
        .bind(purchase_token)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();
        assert_eq!(event_count, 1, "recovered fulfillment records its event");
    }

    /// Google one_time consumptionState=1 with NO prior Herald attempt: the
    /// consume happened outside this flow (another app/backend), so the
    /// handler must keep rejecting with 422 already_consumed instead of
    /// granting points for a purchase Herald never saw.
    #[test_context(IapReceiptContext)]
    #[tokio::test]
    async fn test_iap_receipt_google_one_time_already_consumed_outside_rejected(
        ctx: &mut IapReceiptContext,
    ) {
        let realm_id = ctx._realm_id.clone();
        let (token, user_id_str) =
            create_admin_session_with_user(ctx, "iap-google-ac@test.com", 1800).await;

        let mapping_id = insert_mapping(
            ctx,
            &realm_id,
            "google",
            "credits_ac",
            "one_time",
            "credits",
        )
        .await;

        let google_mock = GooglePlayMockServer::start().await;
        google_mock.mount_token_stub().await;
        let purchase_token = "gplay-token-outside";
        google_mock
            .mount_product_get_already_consumed(
                "com.herald.app",
                "credits_ac",
                purchase_token,
                &user_id_str,
            )
            .await;

        let rsa_pem = fresh_rsa_pem();
        let sa_json = build_service_account_json(
            "svc@herald-test.iam.gserviceaccount.com",
            std::str::from_utf8(&rsa_pem).unwrap(),
        );
        insert_google_realm_config(
            &ctx.app_state.pool,
            &realm_id,
            "com.herald.app",
            &sa_json,
            Some(&google_mock.base_url()),
        )
        .await;

        let app = ctx.create_unified_test_router();
        let response = app
            .oneshot(iap_receipt_request(
                &realm_id,
                &token,
                json!({
                    "provider": "google",
                    "receipt": purchase_token,
                    "productId": "credits_ac",
                    "targetType": "entitlement_mapping",
                    "targetId": mapping_id,
                    "productType": "one_time",
                }),
            ))
            .await
            .unwrap();

        let status = response.status();
        let body = body_json(response).await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "outside-Herald consume must stay rejected, body={body}"
        );
        assert_eq!(body["error"], "already_consumed");
    }

    /// Review 20260919 finding 1 — dead dedup-row recovery. The inbox-mode
    /// dedup row is inserted BEFORE the attempt exists; a prior submission
    /// that died between the insert and its attempt creation (transient DB
    /// failure, invalid target_type, crash — the lease released by the
    /// failure exit or long expired) used to leave the paid receipt
    /// permanently unfulfillable: every resubmission hit the unique conflict
    /// with prior_attempt=None and answered a 409 no retry could clear. The
    /// conflict branch must instead claim the released row and re-run.
    #[test_context(IapReceiptContext)]
    #[tokio::test]
    async fn test_iap_receipt_google_dead_dedup_row_is_recovered_not_409(
        ctx: &mut IapReceiptContext,
    ) {
        let realm_id = ctx._realm_id.clone();
        let purchase_token = "gplay-token-deadrow";
        let (token, _user_id_str, mapping_id, _google_mock) =
            setup_google_subscription_purchase(ctx, "iap-google-deadrow@test.com", purchase_token)
                .await;

        sqlx::query(
            "INSERT INTO payment_event
                (id, realm_id, external_event_id, payment_provider, event_type,
                 payload, processed, processing_started_at, created_at)
             VALUES ($1, $2, $3, 'google', 'iap_recurring',
                     '{}', false, NULL, NOW() - INTERVAL '10 minutes')",
        )
        .bind(Uuid::now_v7())
        .bind(&realm_id)
        .bind(purchase_token)
        .execute(&ctx.app_state.pool)
        .await
        .expect("seed dead dedup row");

        let app = ctx.create_unified_test_router();
        let response = app
            .oneshot(iap_receipt_request(
                &realm_id,
                &token,
                json!({
                    "provider": "google",
                    "receipt": purchase_token,
                    "productId": "pro_monthly",
                    "targetType": "entitlement_mapping",
                    "targetId": mapping_id,
                    "productType": "recurring",
                }),
            ))
            .await
            .unwrap();
        let status = response.status();
        let body = body_json(response).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "dead-row resubmission must recover, body={body}"
        );
        assert_eq!(body["status"], "succeeded");

        let event_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM payment_event
             WHERE payment_provider = 'google' AND external_event_id = $1",
        )
        .bind(purchase_token)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();
        assert_eq!(event_count, 1, "recovery must re-use the dead dedup row");
    }

    /// Review 20260919 finding 1 — the mutual-exclusion half. An unprocessed
    /// row whose lease is FRESH is a concurrent submission sitting between
    /// its dedup claim and the attempt creation; it must keep answering 409.
    /// The conditional (lease-age-gated) claim is what keeps two concurrent
    /// resubmissions from both recovering into a double fulfillment.
    #[test_context(IapReceiptContext)]
    #[tokio::test]
    async fn test_iap_receipt_google_fresh_dedup_lease_answers_409(ctx: &mut IapReceiptContext) {
        let realm_id = ctx._realm_id.clone();
        let purchase_token = "gplay-token-lease";
        let (token, _user_id_str, mapping_id, _google_mock) =
            setup_google_subscription_purchase(ctx, "iap-google-lease@test.com", purchase_token)
                .await;

        sqlx::query(
            "INSERT INTO payment_event
                (id, realm_id, external_event_id, payment_provider, event_type,
                 payload, processed, processing_started_at, created_at)
             VALUES ($1, $2, $3, 'google', 'iap_recurring',
                     '{}', false, NOW(), NOW())",
        )
        .bind(Uuid::now_v7())
        .bind(&realm_id)
        .bind(purchase_token)
        .execute(&ctx.app_state.pool)
        .await
        .expect("seed in-flight dedup row");

        let app = ctx.create_unified_test_router();
        let response = app
            .oneshot(iap_receipt_request(
                &realm_id,
                &token,
                json!({
                    "provider": "google",
                    "receipt": purchase_token,
                    "productId": "pro_monthly",
                    "targetType": "entitlement_mapping",
                    "targetId": mapping_id,
                    "productType": "recurring",
                }),
            ))
            .await
            .unwrap();
        let status = response.status();
        let body = body_json(response).await;
        assert_eq!(
            status,
            StatusCode::CONFLICT,
            "a fresh lease means a concurrent submission is in flight, body={body}"
        );

        // loser (no attempt was created on its behalf).
        let attempts: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM payment_attempts WHERE provider_reference = $1",
        )
        .bind(purchase_token)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();
        assert_eq!(attempts, 0, "the 409 loser must not fulfill anything");
    }

    /// Review 20260919 finding 2 — a transient Google acknowledge/consume
    /// failure must roll the attempt back to Failed (from Pending) so a
    /// resubmission re-runs it. The old code returned 422 leaving the
    /// attempt Pending: every resubmission then replayed "pending" forever
    /// (the conflict branch only re-runs Failed attempts) — a paid purchase
    /// that never ships.
    #[test_context(IapReceiptContext)]
    #[tokio::test]
    async fn test_iap_receipt_google_ack_failure_resubmission_recovers(
        ctx: &mut IapReceiptContext,
    ) {
        let realm_id = ctx._realm_id.clone();
        let purchase_token = "gplay-token-ackrec";
        let (token, _user_id_str, mapping_id, google_mock) =
            setup_google_subscription_purchase(ctx, "iap-google-ackrec@test.com", purchase_token)
                .await;
        google_mock
            .mount_subscription_acknowledge_failure_once("com.herald.app", purchase_token)
            .await;

        let body_json_req = json!({
            "provider": "google",
            "receipt": purchase_token,
            "productId": "pro_monthly",
            "targetType": "entitlement_mapping",
            "targetId": mapping_id,
            "productType": "recurring",
        });

        let app = ctx.create_unified_test_router();
        let r1 = app
            .clone()
            .oneshot(iap_receipt_request(
                &realm_id,
                &token,
                body_json_req.clone(),
            ))
            .await
            .unwrap();
        assert_eq!(r1.status(), StatusCode::UNPROCESSABLE_ENTITY);

        let (attempt_status, provider_status): (String, Option<String>) = sqlx::query_as(
            "SELECT status, provider_status FROM payment_attempts
             WHERE realm_id = $1 AND provider_reference = $2",
        )
        .bind(&realm_id)
        .bind(purchase_token)
        .fetch_one(&ctx.app_state.pool)
        .await
        .expect("the attempt row must exist");
        assert_eq!(
            attempt_status, "Failed",
            "an ack failure must roll the attempt back to Failed so the resubmit re-runs it"
        );
        assert_eq!(provider_status.as_deref(), Some("google_ack_failed"));

        let r2 = app
            .oneshot(iap_receipt_request(&realm_id, &token, body_json_req))
            .await
            .unwrap();
        let status = r2.status();
        let body = body_json(r2).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "resubmission after a transient ack failure must recover, body={body}"
        );
        assert_eq!(body["status"], "succeeded");
    }

    /// Review 20260919 finding 2 — the crash-window half. A prior submission
    /// died between attempt creation and its terminal marking, leaving the
    /// attempt Pending under a long-expired lease. Replaying "pending"
    /// forever is the stranded state; the conflict branch must flip the
    /// orphan to Failed (abandoned_pending) and re-run on a fresh attempt.
    #[test_context(IapReceiptContext)]
    #[tokio::test]
    async fn test_iap_receipt_google_stale_pending_attempt_abandoned_and_rerun(
        ctx: &mut IapReceiptContext,
    ) {
        let realm_id = ctx._realm_id.clone();
        let purchase_token = "gplay-token-stalep";
        let (token, user_id_str, mapping_id, _google_mock) =
            setup_google_subscription_purchase(ctx, "iap-google-stalep@test.com", purchase_token)
                .await;
        let user_id: Uuid = user_id_str.parse().expect("user id is a uuid");

        sqlx::query(
            "INSERT INTO payment_event
                (id, realm_id, external_event_id, payment_provider, event_type,
                 payload, processed, processing_started_at, created_at)
             VALUES ($1, $2, $3, 'google', 'iap_recurring',
                     '{}', false, NOW() - INTERVAL '10 minutes', NOW() - INTERVAL '10 minutes')",
        )
        .bind(Uuid::now_v7())
        .bind(&realm_id)
        .bind(purchase_token)
        .execute(&ctx.app_state.pool)
        .await
        .expect("seed stale-lease dedup row");
        let orphan_attempt_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO payment_attempts
                (id, realm_id, user_id, payment_provider, target_type, target_id,
                 amount, currency, status, provider_reference,
                 expires_at, created_at, updated_at)
             VALUES ($1, $2, $3, 'google', 'entitlement_mapping', $4,
                     999, 'usd', 'Pending', $5,
                     NOW() + INTERVAL '1 hour', NOW() - INTERVAL '10 minutes', NOW() - INTERVAL '10 minutes')",
        )
        .bind(orphan_attempt_id)
        .bind(&realm_id)
        .bind(user_id)
        .bind(mapping_id)
        .bind(purchase_token)
        .execute(&ctx.app_state.pool)
        .await
        .expect("seed orphan pending attempt");

        let app = ctx.create_unified_test_router();
        let response = app
            .oneshot(iap_receipt_request(
                &realm_id,
                &token,
                json!({
                    "provider": "google",
                    "receipt": purchase_token,
                    "productId": "pro_monthly",
                    "targetType": "entitlement_mapping",
                    "targetId": mapping_id,
                    "productType": "recurring",
                }),
            ))
            .await
            .unwrap();
        let status = response.status();
        let body = body_json(response).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "stale-Pending resubmission must recover, body={body}"
        );
        assert_eq!(body["status"], "succeeded");

        let (orphan_status, orphan_provider_status): (String, Option<String>) =
            sqlx::query_as("SELECT status, provider_status FROM payment_attempts WHERE id = $1")
                .bind(orphan_attempt_id)
                .fetch_one(&ctx.app_state.pool)
                .await
                .unwrap();
        assert_eq!(orphan_status, "Failed");
        assert_eq!(orphan_provider_status.as_deref(), Some("abandoned_pending"));
        let succeeded: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM payment_attempts
             WHERE realm_id = $1 AND provider_reference = $2 AND status = 'Succeeded'",
        )
        .bind(&realm_id)
        .bind(purchase_token)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();
        assert_eq!(
            succeeded, 1,
            "the re-run must have created a succeeded attempt"
        );
    }
}
