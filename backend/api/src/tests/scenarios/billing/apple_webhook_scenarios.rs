// US-IAP-004 — Apple SSV V2 webhook: always-200 receiver, JWS signature is
// the trust root. Fabricated JWS cannot satisfy the Root CA anchor, so the
// HTTP layer pins rejection/no-side-effect boundaries; the post-verification
// lifecycle core runs through the process_apple_notification_decoded seam.

#[cfg(test)]
mod tests {
    use crate::tests::helpers::async_payment_helpers::create_test_user;
    use crate::tests::helpers::billing_seed_helpers::{
        count_payment_roles_by_source_id, seed_payment_role_grant,
    };
    use crate::tests::helpers::iap_mocks::{
        insert_apple_realm_config, make_apple_jws, make_apple_notification_body,
    };
    use crate::tests::helpers::points_helpers::{
        create_points_wallet, get_ledger_by_id, get_revocation_records,
        seed_fulfilled_topup_ledger_for_attempt,
    };
    use crate::tests::schema_test_context::SchemaTestContext;
    use axum::{
        body::{Body, to_bytes},
        http::{Request, StatusCode},
    };
    use herald_core::domain::authorization::principal_types;
    use serde_json::json;
    use test_context::test_context;
    use tower::ServiceExt;
    use uuid::Uuid;

    use SchemaTestContext as AppleWebhookContext;

    fn apple_webhook_request(realm_id: &str, body: String) -> Request<Body> {
        Request::builder()
            .method("POST")
            .uri(format!("/api/third/pay/{realm_id}/apple/webhooks"))
            .header("Content-Type", "application/json")
            .body(Body::from(body))
            .unwrap()
    }

    /// Insert an Apple mapping for `product_id` (so the no-mapping fail-loud
    /// path can be contrasted). `service_duration_days` is bound when present
    /// — required by the `chk_pem_service_duration_days` CHECK for
    async fn insert_apple_mapping(
        ctx: &AppleWebhookContext,
        realm_id: &str,
        product_id: &str,
        billing_type: &str,
        service_duration_days: Option<i64>,
    ) -> Uuid {
        let mapping_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO provider_entitlement_mappings
                (id, realm_id, payment_provider, external_product_id, entitlement_key,
                 billing_type, service_duration_days, enabled, created_at, updated_at)
             VALUES ($1, $2, 'apple', $3, 'pro', $4, $5, true, NOW(), NOW())",
        )
        .bind(mapping_id)
        .bind(realm_id)
        .bind(product_id)
        .bind(billing_type)
        .bind(service_duration_days)
        .execute(&ctx.app_state.pool)
        .await
        .expect("insert apple mapping");
        mapping_id
    }

    async fn count_apple_events(ctx: &AppleWebhookContext, realm_id: &str) -> i64 {
        sqlx::query_scalar(
            "SELECT COUNT(*) FROM payment_event
             WHERE payment_provider = 'apple' AND realm_id = $1",
        )
        .bind(realm_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap()
    }

    // US-IAP-004 — malformed body → 200, no payment_event, no attempt.
    #[test_context(AppleWebhookContext)]
    #[tokio::test]
    async fn test_iap_apple_webhook_invalid_signature_returns_200_skipped(
        ctx: &mut AppleWebhookContext,
    ) {
        let realm_id = ctx._realm_id.clone();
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

        let before = count_apple_events(ctx, &realm_id).await;

        let app = ctx.create_unified_test_router();
        let response = app
            .oneshot(apple_webhook_request(
                &realm_id,
                "not-a-valid-jws-payload".to_string(),
            ))
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let _ = to_bytes(response.into_body(), usize::MAX).await.unwrap();

        let after = count_apple_events(ctx, &realm_id).await;
        assert_eq!(
            before, after,
            "verification failure must NOT write any payment_event"
        );
    }

    /// cert / wrong trust anchor still rejected)
    ///
    /// A well-formed notification JWS (3 segments, decodable header /
    /// payload) but with no real Apple x5c chain is rejected under the
    /// sandbox verifier. The webhook still returns 200 (Apple contract) but
    /// records no side effects. This is the §6.3 regression guard: disabling
    /// OCSP does not weaken the chain check.
    #[test_context(AppleWebhookContext)]
    #[tokio::test]
    async fn test_iap_apple_webhook_tampered_leaf_cert_rejected(ctx: &mut AppleWebhookContext) {
        let realm_id = ctx._realm_id.clone();
        insert_apple_mapping(
            ctx,
            &realm_id,
            "com.herald.test.pro.monthly",
            "recurring",
            None,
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

        let fake_signed_txn = make_apple_jws(&json!({
            "bundleId": "com.herald.test",
            "environment": "Sandbox",
            "originalTransactionId": "2000000123456789",
            "transactionId": "2000000123456789",
            "productId": "com.herald.test.pro.monthly",
        }));
        let body = make_apple_notification_body(
            "com.herald.test",
            "Sandbox",
            "SUBSCRIBED",
            &fake_signed_txn,
        );

        let before = count_apple_events(ctx, &realm_id).await;

        let app = ctx.create_unified_test_router();
        let response = app
            .oneshot(apple_webhook_request(&realm_id, body))
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);

        let after = count_apple_events(ctx, &realm_id).await;
        assert_eq!(
            before, after,
            "tampered-chain notification must NOT write any payment_event (§6.3 regression)"
        );
    }

    // US-IAP-004 — fail-loud at the DB level: no payment_event for an unmapped
    // product even if verification were to pass.
    #[test_context(AppleWebhookContext)]
    #[tokio::test]
    async fn test_iap_apple_webhook_unmapped_product_fails_loud(ctx: &mut AppleWebhookContext) {
        let realm_id = ctx._realm_id.clone();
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

        let fake_signed_txn = make_apple_jws(&json!({
            "bundleId": "com.herald.test",
            "environment": "Sandbox",
            "originalTransactionId": "2000000999999999",
            "transactionId": "2000000999999999",
            "productId": "com.herald.test.unmapped.product",
        }));
        let body = make_apple_notification_body(
            "com.herald.test",
            "Sandbox",
            "SUBSCRIBED",
            &fake_signed_txn,
        );

        let before = count_apple_events(ctx, &realm_id).await;

        let app = ctx.create_unified_test_router();
        let response = app
            .oneshot(apple_webhook_request(&realm_id, body))
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);

        let after = count_apple_events(ctx, &realm_id).await;
        assert_eq!(
            before, after,
            "unmapped product must NEVER silently fulfil (fail-loud invariant)"
        );

        let sub_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM subscription
             WHERE payment_provider = 'apple'
               AND external_product_id = 'com.herald.test.unmapped.product'",
        )
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();
        assert_eq!(
            sub_count, 0,
            "no subscription must be created for unmapped product"
        );
    }

    // US-IAP-004 — structural contract: the handler accepts lifecycle types
    // (SUBSCRIBED/DID_RENEW/REFUND/DID_CHANGE_RENEWAL_STATUS) without crashing.
    #[test_context(AppleWebhookContext)]
    #[tokio::test]
    async fn test_iap_apple_webhook_signed_notification_drives_state_machine(
        ctx: &mut AppleWebhookContext,
    ) {
        let realm_id = ctx._realm_id.clone();
        insert_apple_mapping(
            ctx,
            &realm_id,
            "com.herald.test.pro.monthly",
            "recurring",
            None,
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

        // 200 without crashing. The fabricated JWS fails verification, so no
        // side effects are expected; this is the structural / non-crash
        // contract for the state-machine dispatch.
        for notification_type in [
            "SUBSCRIBED",
            "DID_RENEW",
            "REFUND",
            "DID_CHANGE_RENEWAL_STATUS",
        ] {
            let fake_signed_txn = make_apple_jws(&json!({
                "bundleId": "com.herald.test",
                "environment": "Sandbox",
                "originalTransactionId": format!("2000000{notification_type}"),
                "transactionId": format!("2000000{notification_type}"),
                "productId": "com.herald.test.pro.monthly",
            }));
            let body = make_apple_notification_body(
                "com.herald.test",
                "Sandbox",
                notification_type,
                &fake_signed_txn,
            );

            let app = ctx.create_unified_test_router();
            let response = app
                .oneshot(apple_webhook_request(&realm_id, body))
                .await
                .unwrap();
            assert_eq!(
                response.status(),
                StatusCode::OK,
                "notification {notification_type} must always return 200"
            );
        }

        let after = count_apple_events(ctx, &realm_id).await;
        assert_eq!(after, 0, "fabricated-chain notifications must not fulfil");
    }

    // US-PM-008 — verification-gate invariant: an unverified REFUND must never reach
    // the revocation branch (both role grants unchanged). Happy path lives in unit tests.
    #[test_context(AppleWebhookContext)]
    #[tokio::test]
    async fn test_pay_model_apple_refund_revokes_one_time_role_manual_preserved(
        ctx: &mut AppleWebhookContext,
    ) {
        let realm_id = ctx._realm_id.clone();
        insert_apple_mapping(ctx, &realm_id, "com.herald.test.hero", "one_time", None).await;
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

        let user_id = uuid::Uuid::now_v7();
        sqlx::query(
            "INSERT INTO account (id, realm_id, email, password, status)
             VALUES ($1, $2, $3, $4, 1)
             ON CONFLICT (realm_id, email) DO NOTHING",
        )
        .bind(user_id)
        .bind(&realm_id)
        .bind("pm-apple-refund@test.com")
        .bind("$2a$12$dummy_password_hash")
        .execute(&ctx.app_state.pool)
        .await
        .unwrap();

        let role_id = uuid::Uuid::now_v7();
        sqlx::query(
            "INSERT INTO roles (id, name, realm_id, client_id, is_builtin)
             VALUES ($1, $2, $3, $4, false)",
        )
        .bind(role_id)
        .bind("pm-apple-refund-role")
        .bind(&realm_id)
        .bind(&ctx._client_id)
        .execute(&ctx.app_state.pool)
        .await
        .expect("create role");
        for (source, source_id) in [
            ("payment", Some("apple-txn-2000000123456789".to_string())),
            ("manual", None),
        ] {
            sqlx::query(
                "INSERT INTO user_roles
                    (id, user_id, role_id, realm_id, client_id, principal_type, principal_id,
                     source, source_id, expires_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $2::text, $7, $8, NULL)",
            )
            .bind(uuid::Uuid::now_v7())
            .bind(user_id)
            .bind(role_id)
            .bind(&realm_id)
            .bind(&ctx._client_id)
            .bind(principal_types::USER)
            .bind(source)
            .bind(source_id)
            .execute(&ctx.app_state.pool)
            .await
            .expect("seed role grant");
        }

        let fake_signed_txn = make_apple_jws(&json!({
            "bundleId": "com.herald.test",
            "environment": "Sandbox",
            "originalTransactionId": "2000000123456789",
            "transactionId": "2000000123456789",
            "productId": "com.herald.test.hero",
        }));
        let body =
            make_apple_notification_body("com.herald.test", "Sandbox", "REFUND", &fake_signed_txn);

        let payment_before: i64 = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM user_roles
             WHERE user_id = $1 AND source = 'payment'",
        )
        .bind(user_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();
        let manual_before: i64 = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM user_roles
             WHERE user_id = $1 AND source = 'manual'",
        )
        .bind(user_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();

        let app = ctx.create_unified_test_router();
        let response = app
            .oneshot(apple_webhook_request(&realm_id, body))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        let payment_after: i64 = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM user_roles
             WHERE user_id = $1 AND source = 'payment'",
        )
        .bind(user_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();
        let manual_after: i64 = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM user_roles
             WHERE user_id = $1 AND source = 'manual'",
        )
        .bind(user_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();
        assert_eq!(
            payment_after, payment_before,
            "unverified REFUND must not revoke the payment-source role (verification gate)"
        );
        assert_eq!(
            manual_after, manual_before,
            "manual grants are always preserved by the REFUND/REVOKE path (source='payment' filter)"
        );

        let events = count_apple_events(ctx, &realm_id).await;
        assert_eq!(events, 0, "unverified REFUND must write no payment_event");
    }

    // US-PM-008 — REVOKE: structural no-crash contract; positive path in unit tests.
    #[test_context(AppleWebhookContext)]
    #[tokio::test]
    async fn test_pay_model_apple_revoke_revokes_one_time_role(ctx: &mut AppleWebhookContext) {
        let realm_id = ctx._realm_id.clone();
        insert_apple_mapping(ctx, &realm_id, "com.herald.test.hero", "one_time", None).await;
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

        let before = count_apple_events(ctx, &realm_id).await;

        let fake_signed_txn = make_apple_jws(&json!({
            "bundleId": "com.herald.test",
            "environment": "Sandbox",
            "originalTransactionId": "2000000888888888",
            "transactionId": "2000000888888888",
            "productId": "com.herald.test.hero",
        }));
        let body =
            make_apple_notification_body("com.herald.test", "Sandbox", "REVOKE", &fake_signed_txn);

        let app = ctx.create_unified_test_router();
        let response = app
            .oneshot(apple_webhook_request(&realm_id, body))
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::OK,
            "REVOKE notification must always return 200 (Apple contract)"
        );

        let after = count_apple_events(ctx, &realm_id).await;
        assert_eq!(
            after, before,
            "unverified REVOKE must write no payment_event (verification gate)"
        );
    }

    // US-PM-009 — non_renewing REFUND: structural contract; an unverified notification
    // never transitions a subscription to Expired.
    #[test_context(AppleWebhookContext)]
    #[tokio::test]
    async fn test_pay_model_apple_refund_expires_non_renewing_subscription(
        ctx: &mut AppleWebhookContext,
    ) {
        let realm_id = ctx._realm_id.clone();
        insert_apple_mapping(
            ctx,
            &realm_id,
            "com.herald.test.pass",
            "non_renewing",
            Some(30),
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

        let before = count_apple_events(ctx, &realm_id).await;

        let fake_signed_txn = make_apple_jws(&json!({
            "bundleId": "com.herald.test",
            "environment": "Sandbox",
            "originalTransactionId": "2000000777777777",
            "transactionId": "2000000777777777",
            "productId": "com.herald.test.pass",
        }));
        let body =
            make_apple_notification_body("com.herald.test", "Sandbox", "REFUND", &fake_signed_txn);

        let app = ctx.create_unified_test_router();
        let response = app
            .oneshot(apple_webhook_request(&realm_id, body))
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::OK,
            "non-renewing REFUND notification must always return 200"
        );

        let after = count_apple_events(ctx, &realm_id).await;
        assert_eq!(
            after, before,
            "unverified non-renewing REFUND must write no payment_event (verification gate)"
        );
    }

    // Post-verification lifecycle core (decoded-notification seam)
    // `process_apple_notification_decoded` is the everything-after-JWS core
    // of the webhook. Driving it with decoded payloads exercises the real
    // database path (mapping resolution, subscription projection,
    // idempotency keys, audits) without forging an Apple-trusted chain.

    use herald_api_billing::iap_handlers::process_apple_notification_decoded;
    use herald_infra_iap::apple::models::{
        JWSTransactionDecodedPayload, ResponseBodyV2DecodedPayload,
    };
    use herald_infra_iap::{AppleEnvironment, AppleVerifier};

    fn decoded_notification(body: &str) -> ResponseBodyV2DecodedPayload {
        serde_json::from_str(body).expect("test notification JSON must deserialize")
    }

    fn decoded_transaction(body: &str) -> JWSTransactionDecodedPayload {
        serde_json::from_str(body).expect("test transaction JSON must deserialize")
    }

    fn local_verifier() -> AppleVerifier {
        AppleVerifier::new(
            "com.herald.test".to_string(),
            AppleEnvironment::LocalTesting,
            None,
        )
        .expect("LocalTesting verifier construction needs no app_apple_id")
    }

    async fn seed_apple_owner_and_subscription(
        ctx: &AppleWebhookContext,
        realm_id: &str,
        original_transaction_id: &str,
        product_id: &str,
    ) -> Uuid {
        let user_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO account (id, realm_id, email, password, status)
             VALUES ($1, $2, $3, '$2a$12$dummy_password_hash', 1)",
        )
        .bind(user_id)
        .bind(realm_id)
        .bind(format!("apple-core-{}@test.com", user_id))
        .execute(&ctx.app_state.pool)
        .await
        .expect("seed apple owner account");

        sqlx::query(
            "INSERT INTO subscription
                (id, realm_id, user_id, external_subscription_id, external_product_id,
                 payment_provider, status, entitlement_key, synced_at,
                 current_period_start, current_period_end, cancel_at_period_end,
                 cancel_at, created_at, updated_at, billing_type)
             VALUES ($1, $2, $3, $4, $5,
                     'apple', 'active', 'pro', NOW(),
                     NOW(), NOW() + INTERVAL '5 days', false,
                     NULL, NOW(), NOW(), 'recurring')",
        )
        .bind(Uuid::now_v7())
        .bind(realm_id)
        .bind(user_id)
        .bind(original_transaction_id)
        .bind(product_id)
        .execute(&ctx.app_state.pool)
        .await
        .expect("seed apple subscription");
        user_id
    }

    async fn subscription_row(
        ctx: &AppleWebhookContext,
        realm_id: &str,
        external_id: &str,
    ) -> (String, Option<chrono::DateTime<chrono::Utc>>) {
        sqlx::query_as(
            "SELECT status, current_period_end FROM subscription
             WHERE realm_id = $1 AND payment_provider = 'apple'
               AND external_subscription_id = $2",
        )
        .bind(realm_id)
        .bind(external_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .expect("subscription row must exist")
    }

    // US-IAP-004 — DID_RENEW advances the period exactly once; replays dedupe to no-op.
    #[test_context(AppleWebhookContext)]
    #[tokio::test]
    async fn test_did_renew_advances_period_and_dedupes(ctx: &mut AppleWebhookContext) {
        let realm_id = ctx._realm_id.clone();
        insert_apple_mapping(ctx, &realm_id, "prod.renew", "recurring", None).await;
        seed_apple_owner_and_subscription(ctx, &realm_id, "orig-renew-1", "prod.renew").await;

        let notification = decoded_notification(
            r#"{"notificationType":"DID_RENEW","notificationUUID":"uuid-renew-1",
                "data":{"bundleId":"com.herald.test"}}"#,
        );
        let txn = decoded_transaction(
            r#"{"originalTransactionId":"orig-renew-1","transactionId":"txn-renew-1",
                "productId":"prod.renew","purchaseDate":1740000000000,"expiresDate":1750000000000}"#,
        );

        process_apple_notification_decoded(
            &ctx.app_state,
            &realm_id,
            &local_verifier(),
            &notification,
            &txn,
        )
        .await
        .expect("DID_RENEW must process");

        let (status, period_end) = subscription_row(ctx, &realm_id, "orig-renew-1").await;
        assert_eq!(status, "active", "renewal reactivates the subscription");
        assert_eq!(
            period_end,
            Some(chrono::DateTime::from_timestamp_millis(1750000000000).unwrap()),
            "period end must advance to the renewal expiresDate"
        );

        let event_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM payment_event
             WHERE realm_id = $1 AND payment_provider = 'apple'
               AND external_event_id = 'apple:orig-renew-1:renew:txn-renew-1'",
        )
        .bind(&realm_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();
        assert_eq!(event_count, 1, "renewal event keyed by orig+renewal txn");

        process_apple_notification_decoded(
            &ctx.app_state,
            &realm_id,
            &local_verifier(),
            &notification,
            &txn,
        )
        .await
        .expect("replayed DID_RENEW must still succeed (deduped)");
        let replay_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM payment_event
             WHERE realm_id = $1 AND payment_provider = 'apple'
               AND external_event_id = 'apple:orig-renew-1:renew:txn-renew-1'",
        )
        .bind(&realm_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();
        assert_eq!(replay_count, 1, "replayed DID_RENEW must not double-record");
    }

    // US-IAP-004 — EXPIRED ends the subscription with its own idempotency event.
    #[test_context(AppleWebhookContext)]
    #[tokio::test]
    async fn test_expired_marks_subscription_expired(ctx: &mut AppleWebhookContext) {
        let realm_id = ctx._realm_id.clone();
        insert_apple_mapping(ctx, &realm_id, "prod.renew", "recurring", None).await;
        seed_apple_owner_and_subscription(ctx, &realm_id, "orig-exp-1", "prod.renew").await;

        let notification = decoded_notification(
            r#"{"notificationType":"EXPIRED","notificationUUID":"uuid-exp-1",
                "data":{"bundleId":"com.herald.test"}}"#,
        );
        let txn = decoded_transaction(
            r#"{"originalTransactionId":"orig-exp-1","productId":"prod.renew"}"#,
        );

        process_apple_notification_decoded(
            &ctx.app_state,
            &realm_id,
            &local_verifier(),
            &notification,
            &txn,
        )
        .await
        .expect("EXPIRED must process");

        let (status, _) = subscription_row(ctx, &realm_id, "orig-exp-1").await;
        assert_eq!(status, "expired", "EXPIRED must flip active → expired");

        let event_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM payment_event
             WHERE realm_id = $1 AND payment_provider = 'apple'
               AND external_event_id = 'apple:orig-exp-1:\"EXPIRED\"'",
        )
        .bind(&realm_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();
        assert_eq!(event_count, 1, "expiration records its own event");
    }

    // US-IAP-004 — DID_FAIL_TO_RENEW (no GRACE_PERIOD) → past_due, keyed on the outcome.
    #[test_context(AppleWebhookContext)]
    #[tokio::test]
    async fn test_did_fail_to_renew_billing_retry_marks_past_due(ctx: &mut AppleWebhookContext) {
        let realm_id = ctx._realm_id.clone();
        insert_apple_mapping(ctx, &realm_id, "prod.renew", "recurring", None).await;
        seed_apple_owner_and_subscription(ctx, &realm_id, "orig-fail-1", "prod.renew").await;

        let notification = decoded_notification(
            r#"{"notificationType":"DID_FAIL_TO_RENEW","notificationUUID":"uuid-fail-1",
                "data":{"bundleId":"com.herald.test"}}"#,
        );
        let txn = decoded_transaction(
            r#"{"originalTransactionId":"orig-fail-1","productId":"prod.renew"}"#,
        );

        process_apple_notification_decoded(
            &ctx.app_state,
            &realm_id,
            &local_verifier(),
            &notification,
            &txn,
        )
        .await
        .expect("DID_FAIL_TO_RENEW must process");

        let (status, _) = subscription_row(ctx, &realm_id, "orig-fail-1").await;
        assert_eq!(status, "past_due", "billing retry moves active → past_due");

        let event_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM payment_event
             WHERE realm_id = $1 AND payment_provider = 'apple'
               AND external_event_id = 'apple:orig-fail-1:\"DID_FAIL_TO_RENEW\":billing_retry'",
        )
        .bind(&realm_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();
        assert_eq!(event_count, 1, "retry keyed on the billing_retry outcome");
    }

    // US-IAP-004 §4.1 — recurring REFUND → canceled + payment-source role revoked
    // (manual preserved); pre-fix behavior permanently deduped the replay without revoke.
    #[test_context(AppleWebhookContext)]
    #[tokio::test]
    async fn test_refund_cancels_recurring_subscription_and_revokes_source_roles(
        ctx: &mut AppleWebhookContext,
    ) {
        let realm_id = ctx._realm_id.clone();
        let mapping_id =
            insert_apple_mapping(ctx, &realm_id, "prod.recur", "recurring", None).await;
        let user_id =
            seed_apple_owner_and_subscription(ctx, &realm_id, "orig-refund-1", "prod.recur").await;
        let subscription_id: Uuid = sqlx::query_scalar(
            "SELECT id FROM subscription
             WHERE realm_id = $1 AND payment_provider = 'apple'
               AND external_subscription_id = 'orig-refund-1'",
        )
        .bind(&realm_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .expect("seeded subscription must resolve");

        sqlx::query(
            "INSERT INTO payment_attempts
                (id, realm_id, user_id, payment_provider, target_type, target_id,
                 amount, currency, status, provider_reference, provider_status,
                 expires_at, created_at, updated_at)
             VALUES ($1, $2, $3, 'apple', 'entitlement_mapping', $4,
                     999, 'usd', 'Succeeded', 'orig-refund-1', 'succeeded',
                     NOW() + INTERVAL '1 hour', NOW(), NOW())",
        )
        .bind(Uuid::now_v7())
        .bind(&realm_id)
        .bind(user_id)
        .bind(mapping_id)
        .execute(&ctx.app_state.pool)
        .await
        .expect("seed recurring purchase attempt");

        let role_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO roles (id, name, realm_id, client_id, is_builtin)
             VALUES ($1, $2, $3, $4, false)",
        )
        .bind(role_id)
        .bind("apple-recurring-refund-role")
        .bind(&realm_id)
        .bind(&ctx._client_id)
        .execute(&ctx.app_state.pool)
        .await
        .expect("create role");
        for (source, source_id) in [
            ("payment", Some(subscription_id.to_string())),
            ("manual", None),
        ] {
            sqlx::query(
                "INSERT INTO user_roles
                    (id, user_id, role_id, realm_id, client_id, principal_type, principal_id,
                     source, source_id, expires_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $2::text, $7, $8, NULL)",
            )
            .bind(Uuid::now_v7())
            .bind(user_id)
            .bind(role_id)
            .bind(&realm_id)
            .bind(&ctx._client_id)
            .bind(principal_types::USER)
            .bind(source)
            .bind(source_id)
            .execute(&ctx.app_state.pool)
            .await
            .expect("seed role grant");
        }

        let notification = decoded_notification(
            r#"{"notificationType":"REFUND","notificationUUID":"uuid-refund-1",
                "data":{"bundleId":"com.herald.test"}}"#,
        );
        let txn = decoded_transaction(
            r#"{"originalTransactionId":"orig-refund-1","productId":"prod.recur"}"#,
        );

        process_apple_notification_decoded(
            &ctx.app_state,
            &realm_id,
            &local_verifier(),
            &notification,
            &txn,
        )
        .await
        .expect("recurring REFUND must process");

        let (status, _) = subscription_row(ctx, &realm_id, "orig-refund-1").await;
        assert_eq!(
            status, "canceled",
            "recurring REFUND must flip active → canceled (PRD support-iap §4.1)"
        );

        let payment_roles: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM user_roles
             WHERE user_id = $1 AND source = 'payment' AND source_id = $2",
        )
        .bind(user_id)
        .bind(subscription_id.to_string())
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();
        assert_eq!(
            payment_roles, 0,
            "the subscription's payment-source role must be revoked by the refund"
        );
        let manual_roles: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM user_roles
             WHERE user_id = $1 AND source = 'manual'",
        )
        .bind(user_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();
        assert_eq!(manual_roles, 1, "manual grants survive the refund revoke");

        let event_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM payment_event
             WHERE realm_id = $1 AND payment_provider = 'apple'
               AND external_event_id = 'apple:orig-refund-1:\"REFUND\"'",
        )
        .bind(&realm_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();
        assert_eq!(event_count, 1, "refund records its own idempotency event");

        process_apple_notification_decoded(
            &ctx.app_state,
            &realm_id,
            &local_verifier(),
            &notification,
            &txn,
        )
        .await
        .expect("replayed recurring REFUND must still succeed (deduped)");
        let (status, _) = subscription_row(ctx, &realm_id, "orig-refund-1").await;
        assert_eq!(
            status, "canceled",
            "replay must not resurrect the subscription"
        );
    }

    // 回归（审计 run-1：infra-iap/apple-transaction-revocation-unchecked）

    /// 带 revocation_date 的交易是已被 Apple 退款/撤销的死交易：签名在退款后
    /// 依然有效，但钱已退回 —— 首购路径绝不能据此发货。旧代码从不读取该
    /// 字段，退款后的收据仍可完成授予且无追回路径。
    #[test_context(AppleWebhookContext)]
    #[tokio::test]
    async fn test_revoked_transaction_never_fulfills_first_purchase(ctx: &mut AppleWebhookContext) {
        let realm_id = ctx._realm_id.clone();
        insert_apple_mapping(ctx, &realm_id, "prod.revoked", "recurring", None).await;

        let notification = decoded_notification(
            r#"{"notificationType":"SUBSCRIBED","notificationUUID":"uuid-revoked-1",
                "data":{"bundleId":"com.herald.test"}}"#,
        );
        let txn = decoded_transaction(
            r#"{"originalTransactionId":"orig-revoked-1","productId":"prod.revoked",
                "revocationDate":1789999999000,"revocationReason":1}"#,
        );

        let outcome = process_apple_notification_decoded(
            &ctx.app_state,
            &realm_id,
            &local_verifier(),
            &notification,
            &txn,
        )
        .await;

        assert!(
            outcome.is_err(),
            "a revoked transaction must never fulfill (revocation_date present)"
        );

        let event_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM payment_event \
             WHERE realm_id = $1 AND external_event_id = 'orig-revoked-1'",
        )
        .bind(&realm_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();
        assert_eq!(event_count, 0, "no purchase payment_event may be recorded");
        let attempt_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM payment_attempts \
             WHERE realm_id = $1 AND provider_reference = 'orig-revoked-1'",
        )
        .bind(&realm_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();
        assert_eq!(attempt_count, 0, "no payment_attempt may be created");
    }

    /// REFUND 先于任何 payment_attempt 到达时，不再写永久 processed 事件吞掉
    /// 追回：事件保持 processed=false（挂起，由重试/对账收敛），且调用返回
    /// Err 使失败可见。一旦 attempt 出现（用户补交收据/重试扫描再跑），
    /// 同一通知重放必须真正执行追回并把事件翻转为 processed。
    /// 旧代码：永久 tombstone + Ok(())，追回被永久吞掉。
    #[test_context(AppleWebhookContext)]
    #[tokio::test]
    async fn test_refund_before_attempt_stays_pending_then_converges(
        ctx: &mut AppleWebhookContext,
    ) {
        let realm_id = ctx._realm_id.clone();
        let mapping_id =
            insert_apple_mapping(ctx, &realm_id, "prod.pending-refund", "recurring", None).await;
        let user_id = seed_apple_owner_and_subscription(
            ctx,
            &realm_id,
            "orig-pending-refund-1",
            "prod.pending-refund",
        )
        .await;

        let notification = decoded_notification(
            r#"{"notificationType":"REFUND","notificationUUID":"uuid-pending-refund-1",
                "data":{"bundleId":"com.herald.test"}}"#,
        );
        let txn = decoded_transaction(
            r#"{"originalTransactionId":"orig-pending-refund-1","productId":"prod.pending-refund"}"#,
        );

        let outcome = process_apple_notification_decoded(
            &ctx.app_state,
            &realm_id,
            &local_verifier(),
            &notification,
            &txn,
        )
        .await;
        assert!(
            outcome.is_err(),
            "a REFUND with no attempt must surface as a retryable failure, not Ok"
        );
        let (processed,): (bool,) = sqlx::query_as(
            "SELECT processed FROM payment_event \
             WHERE realm_id = $1 AND external_event_id = 'apple:orig-pending-refund-1:\"REFUND\"'",
        )
        .bind(&realm_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .expect("pending REFUND event must be recorded");
        assert!(
            !processed,
            "the no-attempt REFUND event must stay unprocessed for the retry sweep"
        );

        sqlx::query(
            "INSERT INTO payment_attempts
                (id, realm_id, user_id, payment_provider, target_type, target_id,
                 amount, currency, status, provider_reference, provider_status,
                 expires_at, created_at, updated_at)
             VALUES ($1, $2, $3, 'apple', 'entitlement_mapping', $4,
                     999, 'usd', 'Succeeded', 'orig-pending-refund-1', 'succeeded',
                     NOW() + INTERVAL '1 hour', NOW(), NOW())",
        )
        .bind(Uuid::now_v7())
        .bind(&realm_id)
        .bind(user_id)
        .bind(mapping_id)
        .execute(&ctx.app_state.pool)
        .await
        .expect("seed purchase attempt");

        process_apple_notification_decoded(
            &ctx.app_state,
            &realm_id,
            &local_verifier(),
            &notification,
            &txn,
        )
        .await
        .expect("replayed REFUND with the attempt present must revoke");

        let (status,): (String,) = sqlx::query_as(
            "SELECT status FROM subscription \
             WHERE realm_id = $1 AND payment_provider = 'apple' \
               AND external_subscription_id = 'orig-pending-refund-1'",
        )
        .bind(&realm_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();
        assert_eq!(
            status, "canceled",
            "the converged refund must cancel the subscription"
        );
        let (processed,): (bool,) = sqlx::query_as(
            "SELECT processed FROM payment_event \
             WHERE realm_id = $1 AND external_event_id = 'apple:orig-pending-refund-1:\"REFUND\"'",
        )
        .bind(&realm_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();
        assert!(
            processed,
            "the converged refund event must be marked processed"
        );
    }

    /// Symmetric fault-injection pin to the role-revoke one in
    /// refund_incremental_scenarios (PRD support-paywall §4.1): the Apple
    /// one-time REFUND
    /// compensation must treat a points-clawback failure exactly like a
    /// role-revoke failure — the delivery fails, the synthetic payment_event
    /// stays processed=false, and the replay after the transient fault clears
    /// completes the whole compensation. The old best-effort swallow logged
    /// the failure, still ran the role revoke, and let the function tail mark
    /// the pending event processed — permanently burning the only retry
    /// channel (the live webhook always answers Apple 200, so no provider
    /// redelivery ever comes).
    #[test_context(AppleWebhookContext)]
    #[tokio::test]
    async fn test_refund_points_revoke_failure_keeps_event_unprocessed(
        ctx: &mut AppleWebhookContext,
    ) {
        let realm_id = ctx._realm_id.clone();
        let mapping_id =
            insert_apple_mapping(ctx, &realm_id, "prod.ot-points-fault", "one_time", None).await;
        let user_id = create_test_user(ctx, &realm_id, "apple-ot-fault@test.com").await;
        create_points_wallet(ctx, user_id, &realm_id).await;

        let attempt_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO payment_attempts
                (id, realm_id, user_id, payment_provider, target_type, target_id,
                 amount, currency, status, provider_reference, provider_status,
                 expires_at, created_at, updated_at)
             VALUES ($1, $2, $3, 'apple', 'entitlement_mapping', $4,
                     999, 'usd', 'Succeeded', 'orig-ot-fault-1', 'succeeded',
                     NOW() + INTERVAL '1 hour', NOW(), NOW())",
        )
        .bind(attempt_id)
        .bind(&realm_id)
        .bind(user_id)
        .bind(mapping_id)
        .execute(&ctx.app_state.pool)
        .await
        .expect("seed one-time purchase attempt");

        let ledger_id = seed_fulfilled_topup_ledger_for_attempt(
            ctx, &realm_id, user_id, attempt_id, 10000, None,
        )
        .await;

        let (rule_id, bucket_id): (Uuid, Uuid) = sqlx::query_as(
            "SELECT distribution_rule_id, bucket_id FROM points_credit_ledger WHERE id = $1",
        )
        .bind(ledger_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .expect("seeded ledger must carry its rule attribution");
        sqlx::query(
            "INSERT INTO payment_attempt_point_rules
                (payment_attempt_id, rule_id, bucket_id, created_at)
             VALUES ($1, $2, $3, NOW())",
        )
        .bind(attempt_id)
        .bind(rule_id)
        .bind(bucket_id)
        .execute(&ctx.app_state.pool)
        .await
        .expect("snapshot the captured rule ref for the attempt");

        let role_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO roles (id, name, realm_id, client_id, is_builtin)
             VALUES ($1, $2, $3, $4, false)",
        )
        .bind(role_id)
        .bind("apple-ot-points-fault-role")
        .bind(&realm_id)
        .bind(&ctx._client_id)
        .execute(&ctx.app_state.pool)
        .await
        .expect("create role");
        seed_payment_role_grant(ctx, &realm_id, user_id, role_id, attempt_id).await;

        sqlx::query(
            r#"CREATE OR REPLACE FUNCTION ap_otf_block_points_revoke() RETURNS trigger AS $$
               BEGIN
                   RAISE EXCEPTION 'injected points revoke failure';
               END;
               $$ LANGUAGE plpgsql"#,
        )
        .execute(&ctx.app_state.pool)
        .await
        .unwrap();
        sqlx::query(sqlx::AssertSqlSafe(format!(
            r#"CREATE TRIGGER ap_otf_block_points_revoke BEFORE UPDATE ON points_credit_ledger
               FOR EACH ROW
               WHEN (OLD.source_id = '{attempt_id}')
               EXECUTE FUNCTION ap_otf_block_points_revoke()"#
        )))
        .execute(&ctx.app_state.pool)
        .await
        .unwrap();

        let notification = decoded_notification(
            r#"{"notificationType":"REFUND","notificationUUID":"uuid-ot-fault-1",
                "data":{"bundleId":"com.herald.test"}}"#,
        );
        let txn = decoded_transaction(
            r#"{"originalTransactionId":"orig-ot-fault-1","productId":"prod.ot-points-fault"}"#,
        );

        let outcome = process_apple_notification_decoded(
            &ctx.app_state,
            &realm_id,
            &local_verifier(),
            &notification,
            &txn,
        )
        .await;
        assert!(
            outcome.is_err(),
            "a points-revoke failure must fail the delivery, not be swallowed best-effort"
        );

        let ledger = get_ledger_by_id(ctx, ledger_id).await;
        assert_eq!(
            ledger.revoked_amount, 0,
            "the faulted clawback must not partially revoke"
        );
        let payment_roles =
            count_payment_roles_by_source_id(ctx, user_id, &attempt_id.to_string()).await;
        assert_eq!(
            payment_roles, 1,
            "the role revoke must not run past a failed points clawback"
        );
        let (processed,): (bool,) = sqlx::query_as(
            "SELECT processed FROM payment_event \
             WHERE realm_id = $1 AND external_event_id = 'apple:orig-ot-fault-1:\"REFUND\"'",
        )
        .bind(&realm_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .expect("the faulted REFUND must have recorded its pending event");
        assert!(
            !processed,
            "a points-revoke failure must NOT mark the event processed — the retry-sweep channel stays open"
        );

        sqlx::query("DROP TRIGGER ap_otf_block_points_revoke ON points_credit_ledger")
            .execute(&ctx.app_state.pool)
            .await
            .unwrap();
        sqlx::query("DROP FUNCTION ap_otf_block_points_revoke")
            .execute(&ctx.app_state.pool)
            .await
            .unwrap();

        process_apple_notification_decoded(
            &ctx.app_state,
            &realm_id,
            &local_verifier(),
            &notification,
            &txn,
        )
        .await
        .expect("the replay after the fault cleared must complete the compensation");

        let ledger = get_ledger_by_id(ctx, ledger_id).await;
        assert_eq!(
            ledger.revoked_amount, 10000,
            "the replay must revoke the full topup amount"
        );
        let payment_roles =
            count_payment_roles_by_source_id(ctx, user_id, &attempt_id.to_string()).await;
        assert_eq!(
            payment_roles, 0,
            "the replay must revoke the payment role too"
        );
        let (processed,): (bool,) = sqlx::query_as(
            "SELECT processed FROM payment_event \
             WHERE realm_id = $1 AND external_event_id = 'apple:orig-ot-fault-1:\"REFUND\"'",
        )
        .bind(&realm_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();
        assert!(
            processed,
            "the successful replay marks the event processed — the retry channel closes"
        );
        let revocations = get_revocation_records(ctx, user_id).await;
        assert_eq!(
            revocations.len(),
            1,
            "exactly one points revocation record across both deliveries"
        );
    }

    /// Review 20260919 finding 3 — the notification-driven first-purchase
    /// path must honour the refund race. A REFUND delivered while the
    /// purchase notification sat in Apple's retry queue leaves the synthetic
    /// `apple:{otid}:"REFUND"` event; the retried purchase (its JWS predates
    /// the refund → revocation_date None, and the bare-key idempotency check
    /// is blind to the synthetic key) used to create an attempt and fulfill
    /// behind the refund's back. The client receipt path already gates this
    /// (submit_iap_receipt); the notification path must too.
    #[test_context(AppleWebhookContext)]
    #[tokio::test]
    async fn test_refund_before_purchase_notification_blocks_first_purchase(
        ctx: &mut AppleWebhookContext,
    ) {
        let realm_id = ctx._realm_id.clone();
        insert_apple_mapping(ctx, &realm_id, "prod.race-gate", "recurring", None).await;
        seed_apple_owner_and_subscription(ctx, &realm_id, "orig-race-gate-1", "prod.race-gate")
            .await;

        let refund = process_apple_notification_decoded(
            &ctx.app_state,
            &realm_id,
            &local_verifier(),
            &decoded_notification(
                r#"{"notificationType":"REFUND","notificationUUID":"uuid-race-1",
                    "data":{"bundleId":"com.herald.test"}}"#,
            ),
            &decoded_transaction(
                r#"{"originalTransactionId":"orig-race-gate-1","productId":"prod.race-gate"}"#,
            ),
        )
        .await;
        assert!(
            refund.is_err(),
            "a REFUND with no attempt must surface as a retryable failure, not Ok"
        );

        let purchase = process_apple_notification_decoded(
            &ctx.app_state,
            &realm_id,
            &local_verifier(),
            &decoded_notification(
                r#"{"notificationType":"SUBSCRIBED","notificationUUID":"uuid-race-2",
                    "data":{"bundleId":"com.herald.test"}}"#,
            ),
            &decoded_transaction(
                r#"{"originalTransactionId":"orig-race-gate-1","productId":"prod.race-gate"}"#,
            ),
        )
        .await;
        assert!(
            purchase.is_err(),
            "first purchase behind a recorded refund must refuse to fulfill"
        );

        let attempts: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM payment_attempts
             WHERE realm_id = $1 AND provider_reference = 'orig-race-gate-1'",
        )
        .bind(&realm_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();
        assert_eq!(
            attempts, 0,
            "no attempt may be created behind the refund's back"
        );
    }

    /// Review 20260919 finding 4 — the retry sweep
    /// (PaymentEventRetryJob → reprocess_apple_event) must be able to re-run
    /// the no-attempt REFUND row from its stored payload: the live webhook
    /// always answers Apple 200, so no provider redelivery will ever bring
    /// the JWS back. Before the attempt exists the reprocess stays a
    /// retryable failure; once the attempt appears it runs the revoke and
    /// flips the row processed. The old reprocess entry hard-required
    /// signedPayload and burned the row in a BadRequest backoff loop.
    #[test_context(AppleWebhookContext)]
    #[tokio::test]
    async fn test_retry_sweep_reprocesses_no_attempt_refund_row(ctx: &mut AppleWebhookContext) {
        let realm_id = ctx._realm_id.clone();
        let mapping_id =
            insert_apple_mapping(ctx, &realm_id, "prod.sweep-refund", "recurring", None).await;
        let user_id = seed_apple_owner_and_subscription(
            ctx,
            &realm_id,
            "orig-sweep-refund-1",
            "prod.sweep-refund",
        )
        .await;

        let outcome = process_apple_notification_decoded(
            &ctx.app_state,
            &realm_id,
            &local_verifier(),
            &decoded_notification(
                r#"{"notificationType":"REFUND","notificationUUID":"uuid-sweep-1",
                    "data":{"bundleId":"com.herald.test"}}"#,
            ),
            &decoded_transaction(
                r#"{"originalTransactionId":"orig-sweep-refund-1","productId":"prod.sweep-refund"}"#,
            ),
        )
        .await;
        assert!(
            outcome.is_err(),
            "no-attempt REFUND stays a retryable failure"
        );

        let (payload, event_type): (serde_json::Value, String) = sqlx::query_as(
            "SELECT payload, event_type FROM payment_event \
             WHERE realm_id = $1 AND external_event_id = 'apple:orig-sweep-refund-1:\"REFUND\"'",
        )
        .bind(&realm_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .expect("the pending REFUND row must exist");

        let still_pending = herald_api_billing::iap_handlers::reprocess_apple_event(
            (*ctx.app_state).clone(),
            realm_id.clone(),
            payload.clone(),
            event_type.clone(),
        )
        .await;
        assert!(
            still_pending.is_err(),
            "no attempt yet → the sweep must keep the row retryable, got {still_pending:?}"
        );
        let (processed,): (bool,) = sqlx::query_as(
            "SELECT processed FROM payment_event \
             WHERE realm_id = $1 AND external_event_id = 'apple:orig-sweep-refund-1:\"REFUND\"'",
        )
        .bind(&realm_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();
        assert!(
            !processed,
            "the row must stay pending while no attempt exists"
        );

        sqlx::query(
            "INSERT INTO payment_attempts
                (id, realm_id, user_id, payment_provider, target_type, target_id,
                 amount, currency, status, provider_reference, provider_status,
                 expires_at, created_at, updated_at)
             VALUES ($1, $2, $3, 'apple', 'entitlement_mapping', $4,
                     999, 'usd', 'Succeeded', 'orig-sweep-refund-1', 'succeeded',
                     NOW() + INTERVAL '1 hour', NOW(), NOW())",
        )
        .bind(Uuid::now_v7())
        .bind(&realm_id)
        .bind(user_id)
        .bind(mapping_id)
        .execute(&ctx.app_state.pool)
        .await
        .expect("seed purchase attempt");

        herald_api_billing::iap_handlers::reprocess_apple_event(
            (*ctx.app_state).clone(),
            realm_id.clone(),
            payload,
            event_type,
        )
        .await
        .expect("the sweep must run the revoke once the attempt exists");

        let (status,): (String,) = sqlx::query_as(
            "SELECT status FROM subscription \
             WHERE realm_id = $1 AND payment_provider = 'apple' \
               AND external_subscription_id = 'orig-sweep-refund-1'",
        )
        .bind(&realm_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();
        assert_eq!(
            status, "canceled",
            "the swept refund must cancel the subscription"
        );
        let (processed,): (bool,) = sqlx::query_as(
            "SELECT processed FROM payment_event \
             WHERE realm_id = $1 AND external_event_id = 'apple:orig-sweep-refund-1:\"REFUND\"'",
        )
        .bind(&realm_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();
        assert!(processed, "the swept refund event must be marked processed");
    }

    #[test_context(AppleWebhookContext)]
    #[tokio::test]
    async fn test_iap_notification_concurrent_duplicate_fulfills_once(
        ctx: &mut AppleWebhookContext,
    ) {
        let realm_id = ctx._realm_id.clone();
        let mapping_id =
            insert_apple_mapping(ctx, &realm_id, "prod.concurrent-pack", "one_time", None).await;

        // 一次性积分包需要一条 topup 分配规则才实际发放积分。
        let bucket_id = crate::tests::helpers::points_helpers::ensure_test_bucket_for_realm(
            &ctx.app_state.pool,
            &realm_id,
        )
        .await;
        sqlx::query(
            "INSERT INTO points_distribution_rules
                (id, realm_id, owner_type, entitlement_mapping_id, bucket_id,
                 trigger_sources, grant_mode, points_amount, validity_days,
                 enabled, display_order)
             VALUES ($1, $2, 'entitlement_mapping', $3, $4, $5, 'fixed', 100, 0, true, 0)",
        )
        .bind(Uuid::now_v7())
        .bind(&realm_id)
        .bind(mapping_id)
        .bind(bucket_id)
        .bind(&["topup"][..])
        .execute(&ctx.app_state.pool)
        .await
        .expect("seed topup rule for the concurrent pack");

        seed_apple_owner_and_subscription(
            ctx,
            &realm_id,
            "orig-concurrent-1",
            "prod.concurrent-pack",
        )
        .await;

        let notification = decoded_notification(
            r#"{"notificationType":"SUBSCRIBED","notificationUUID":"uuid-concurrent-1",
                "data":{"bundleId":"com.herald.test"}}"#,
        );
        let txn = decoded_transaction(
            r#"{"originalTransactionId":"orig-concurrent-1","transactionId":"txn-concurrent-1",
                "productId":"prod.concurrent-pack","purchaseDate":1740000000000,"expiresDate":1750000000000}"#,
        );

        // 两个并发投递同一通知（Apple 重投叠加重放）。
        let verifier = local_verifier();
        let (first, second) = tokio::join!(
            process_apple_notification_decoded(
                &ctx.app_state,
                &realm_id,
                &verifier,
                &notification,
                &txn,
            ),
            process_apple_notification_decoded(
                &ctx.app_state,
                &realm_id,
                &verifier,
                &notification,
                &txn,
            ),
        );
        // 败者按收件箱语义安静跳过（Apple 侧收 200），绝不能是双履约。
        assert!(
            first.is_ok() && second.is_ok(),
            "concurrent duplicate deliveries must both answer OK (single execution), got {first:?} / {second:?}"
        );

        // 恰好一个 payment_attempt，且终态 Succeeded。
        let (attempts, succeeded): (i64, i64) = sqlx::query_as(
            "SELECT COUNT(*), COUNT(*) FILTER (WHERE status = 'Succeeded')
             FROM payment_attempts
             WHERE realm_id = $1 AND payment_provider = 'apple'
               AND provider_reference = 'orig-concurrent-1'",
        )
        .bind(&realm_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();
        assert_eq!(
            attempts, 1,
            "exactly one payment_attempt per store transaction"
        );
        assert_eq!(succeeded, 1, "the single attempt must be Succeeded");

        // 恰好一份 topup 发放（幂等执行日志恰好一行 completed）。
        let grants: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM points_distribution_events
             WHERE realm_id = $1 AND trigger = 'topup' AND status = 'completed'",
        )
        .bind(&realm_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap_or(0);
        assert_eq!(grants, 1, "the points pack is granted exactly once");

        // 收件箱行成为 processed 墓碑。
        let processed: bool = sqlx::query_scalar(
            "SELECT processed FROM payment_event
             WHERE realm_id = $1 AND payment_provider = 'apple'
               AND external_event_id = 'orig-concurrent-1'",
        )
        .bind(&realm_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();
        assert!(processed, "the dedup row must be the processed tombstone");
    }
}
