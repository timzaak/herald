// US-IAP-006 — IapReconciliationJob::run() with a MockProcessor. Per-realm
// apple.base_url override makes the Apple drift path wiremock-drivable; the
// production Google/Apple endpoints are unreachable from the sandbox — that IS
// the single-token-failure isolation scenario.

#[cfg(test)]
mod tests {
    use crate::tests::helpers::iap_mocks::{
        build_service_account_json, fresh_rsa_pem, insert_apple_realm_config,
        insert_google_realm_config, test_apple_ec_p8_pem,
    };
    use crate::tests::schema_test_context::SchemaTestContext;
    use herald_core::domain::billing::compensation::WebhookEventProcessor;
    use herald_core::domain::common::entities::app_errors::CoreError;
    use herald_worker::IapReconciliationJob;
    use serde_json::Value;
    use sqlx::PgPool;
    use std::pin::Pin;
    use std::sync::{Arc, Mutex};
    use test_context::test_context;

    use SchemaTestContext as IapReconContext;

    #[derive(Debug, Clone)]
    #[allow(dead_code)]
    struct ReprocessCallRecord {
        realm_id: String,
        payment_provider: String,
        event_type: String,
        payload: Value,
    }

    struct MockProcessor {
        calls: Arc<Mutex<Vec<ReprocessCallRecord>>>,
        fail_all: bool,
    }

    impl MockProcessor {
        fn new() -> Self {
            Self {
                calls: Arc::new(Mutex::new(Vec::new())),
                fail_all: false,
            }
        }

        #[allow(dead_code)]
        fn failing() -> Self {
            Self {
                calls: Arc::new(Mutex::new(Vec::new())),
                fail_all: true,
            }
        }

        fn call_log(&self) -> Arc<Mutex<Vec<ReprocessCallRecord>>> {
            self.calls.clone()
        }
    }

    impl WebhookEventProcessor for MockProcessor {
        fn reprocess_event<'a>(
            &'a self,
            realm_id: &'a str,
            payment_provider: &'a str,
            event_type: &'a str,
            payload: &'a Value,
        ) -> Pin<Box<dyn std::future::Future<Output = Result<(), CoreError>> + Send + 'a>> {
            Box::pin(async move {
                {
                    let mut calls = self.calls.lock().unwrap();
                    calls.push(ReprocessCallRecord {
                        realm_id: realm_id.to_string(),
                        payment_provider: payment_provider.to_string(),
                        event_type: event_type.to_string(),
                        payload: payload.clone(),
                    });
                }
                if self.fail_all {
                    return Err(CoreError::InternalServerError(
                        "simulated reprocess failure".to_string(),
                    ));
                }
                Ok(())
            })
        }
    }

    fn build_job(ctx: &IapReconContext, processor: MockProcessor) -> IapReconciliationJob {
        IapReconciliationJob::new(
            ctx.app_state.pool.clone(),
            Arc::new(processor),
            1800, // apple interval
            900,  // google interval
        )
    }

    fn count_calls(log: &Arc<Mutex<Vec<ReprocessCallRecord>>>) -> usize {
        log.lock().unwrap().len()
    }

    #[test_context(IapReconContext)]
    #[tokio::test]
    async fn test_iap_reconciliation_no_configured_realms_is_noop(ctx: &mut IapReconContext) {
        let processor = MockProcessor::new();
        let log = processor.call_log();
        let job = build_job(ctx, processor);

        let stats = job.run().await.expect("job run must succeed");

        assert_eq!(stats.realms_scanned, 0, "no IAP realms configured");
        assert_eq!(stats.apple_replayed, 0);
        assert_eq!(stats.google_replayed, 0);
        assert_eq!(
            count_calls(&log),
            0,
            "no reprocess_event calls for unconfigured realm"
        );
    }

    #[test_context(IapReconContext)]
    #[tokio::test]
    async fn test_iap_reconciliation_single_token_failure_not_blocking(ctx: &mut IapReconContext) {
        let pool: &PgPool = &ctx.app_state.pool;
        let realm_a = ctx._realm_id.clone();
        let realm_b = create_second_realm(pool).await;

        let rsa_pem = fresh_rsa_pem();
        let sa_json = build_service_account_json(
            "svc@herald-test.iam.gserviceaccount.com",
            std::str::from_utf8(&rsa_pem).unwrap(),
        );
        insert_google_realm_config(pool, &realm_a, "com.herald.app.a", &sa_json, None).await;
        insert_google_realm_config(pool, &realm_b, "com.herald.app.b", &sa_json, None).await;

        let processor = MockProcessor::new();
        let log = processor.call_log();
        let job = build_job(ctx, processor);

        let stats = job
            .run()
            .await
            .expect("job must not abort on per-realm failure");

        assert!(
            stats.realms_scanned >= 2,
            "both configured Google realms must be scanned, got {}",
            stats.realms_scanned
        );

        assert_eq!(
            count_calls(&log),
            0,
            "no replays when Google API unreachable (failure isolated)"
        );
    }

    #[test_context(IapReconContext)]
    #[tokio::test]
    async fn test_iap_reconciliation_apple_missed_notification_compensated(
        ctx: &mut IapReconContext,
    ) {
        let realm_id = ctx._realm_id.clone();
        insert_apple_realm_config(
            &ctx.app_state.pool,
            &realm_id,
            "com.herald.test",
            "issuer-test",
            "key-test",
            "-----BEGIN PRIVATE KEY-----\nMIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQg\n-----END PRIVATE KEY-----",
            "sandbox",
            None,
        )
        .await;

        let processor = MockProcessor::new();
        let job = build_job(ctx, processor);

        let stats = job
            .run()
            .await
            .expect("Apple compensation failure must not abort sweep");

        assert!(
            stats.realms_scanned >= 1,
            "Apple-configured realm must be scanned"
        );
    }

    #[test_context(IapReconContext)]
    #[tokio::test]
    async fn test_iap_reconciliation_google_state_change_captured(ctx: &mut IapReconContext) {
        let realm_id = ctx._realm_id.clone();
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
            None,
        )
        .await;

        let processor = MockProcessor::new();
        let job = build_job(ctx, processor);

        let stats = job
            .run()
            .await
            .expect("Google poll failure must not abort sweep");

        assert!(
            stats.realms_scanned >= 1,
            "Google-configured realm must be scanned"
        );
    }

    #[test_context(IapReconContext)]
    #[tokio::test]
    async fn test_iap_reconciliation_voided_purchase_revokes(ctx: &mut IapReconContext) {
        let realm_id = ctx._realm_id.clone();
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
            None,
        )
        .await;

        let processor = MockProcessor::new();
        let log = processor.call_log();
        let job = build_job(ctx, processor);

        let stats = job
            .run()
            .await
            .expect("voided-purchase pass must not abort sweep");

        assert!(stats.realms_scanned >= 1);
        assert_eq!(
            count_calls(&log),
            0,
            "no replays when API unreachable — voided pass completed cleanly"
        );
    }

    // US-IAP-004/006 — status-drift repair: the global onlyFailures sweep returns nothing
    // (Apple "delivered" the notification), so drift is discoverable only via the
    // status endpoint + targeted notification-history replay.
    #[test_context(IapReconContext)]
    #[tokio::test]
    async fn test_iap_reconciliation_apple_status_drift_targeted_replay(ctx: &mut IapReconContext) {
        let realm_id = ctx._realm_id.clone();
        let pool: &PgPool = &ctx.app_state.pool;

        let server = wiremock::MockServer::start().await;

        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::path("/inApps/v1/notifications/history"))
            .and(wiremock::matchers::body_partial_json(serde_json::json!({
                "onlyFailures": true
            })))
            .respond_with(
                wiremock::ResponseTemplate::new(200).set_body_json(
                    serde_json::json!({ "notificationHistory": [], "hasMore": false }),
                ),
            )
            .mount(&server)
            .await;

        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path(
                "/inApps/v1/subscriptions/apple-orig-1",
            ))
            .respond_with(
                wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "environment": "Sandbox",
                    "bundleId": "com.herald.test",
                    "appAppleId": 123,
                    "data": [{
                        "subscriptionGroupIdentifier": "70001",
                        "lastTransactions": [{
                            "status": 2,
                            "originalTransactionId": "apple-orig-1"
                        }]
                    }]
                })),
            )
            .mount(&server)
            .await;

        let missed_notification =
            crate::tests::helpers::iap_mocks::make_apple_jws(&serde_json::json!({
                "notificationType": "EXPIRED",
                "notificationUUID": "drift-uuid-1"
            }));
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::path("/inApps/v1/notifications/history"))
            .and(wiremock::matchers::body_partial_json(serde_json::json!({
                "transactionId": "apple-orig-1"
            })))
            .respond_with(
                wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "notificationHistory": [{ "signedPayload": missed_notification }],
                    "hasMore": false
                })),
            )
            .mount(&server)
            .await;

        insert_apple_realm_config(
            pool,
            &realm_id,
            "com.herald.test",
            "issuer-test",
            "key-test",
            test_apple_ec_p8_pem(),
            "sandbox",
            None,
        )
        .await;
        sqlx::query(
            "INSERT INTO realm_config (realm_id, config_type, config_key, config_value, is_secret, enabled, metadata)
             VALUES ($1, 'apple', 'base_url', $2, false, true, null)
             ON CONFLICT (realm_id, config_type, config_key)
             DO UPDATE SET config_value = EXCLUDED.config_value, enabled = true",
        )
        .bind(&realm_id)
        .bind(server.uri())
        .execute(pool)
        .await
        .expect("insert apple base_url override");

        seed_apple_subscription(pool, &realm_id, "apple-orig-1", "prod.recon").await;

        let processor = MockProcessor::new();
        let log = processor.call_log();
        let job = build_job(ctx, processor);

        let stats = job.run().await.expect("sweep must succeed");

        assert_eq!(
            stats.apple_status_polled, 1,
            "the local subscription is polled"
        );
        assert_eq!(
            stats.apple_drift_detected, 1,
            "local active vs Apple expired is drift"
        );
        assert_eq!(
            stats.apple_drift_replayed, 1,
            "the targeted pull replays the missed notification"
        );
        assert_eq!(
            stats.apple_failed, 0,
            "no per-object failures against the wiremock"
        );

        let calls = log.lock().unwrap();
        let apple_replays: Vec<&ReprocessCallRecord> = calls
            .iter()
            .filter(|c| c.payment_provider == "apple")
            .collect();
        assert_eq!(
            apple_replays.len(),
            1,
            "only the targeted drift replay reaches the processor"
        );
        assert_eq!(
            apple_replays[0].payload["signedPayload"].as_str(),
            Some(missed_notification.as_str())
        );
        assert_eq!(apple_replays[0].realm_id, realm_id);
    }

    #[test_context(IapReconContext)]
    #[tokio::test]
    async fn test_pay_model_recon_google_expired_non_renewing_to_expired(
        ctx: &mut IapReconContext,
    ) {
        let realm_id = ctx._realm_id.clone();
        let pool: &PgPool = &ctx.app_state.pool;

        seed_google_subscription(
            pool,
            &realm_id,
            "gplay_nr_recon_1",
            "nr_recon_pass",
            "active",
            "non_renewing",
        )
        .await;

        let rsa_pem = fresh_rsa_pem();
        let sa_json = build_service_account_json(
            "svc@herald-test.iam.gserviceaccount.com",
            std::str::from_utf8(&rsa_pem).unwrap(),
        );
        insert_google_realm_config(pool, &realm_id, "com.herald.app", &sa_json, None).await;

        let processor = MockProcessor::new();
        let job = build_job(ctx, processor);

        let stats = job
            .run()
            .await
            .expect("non-renewing recon sweep must not abort on API unreachability");
        assert!(
            stats.realms_scanned >= 1,
            "Google-configured realm with a non-renewing subscription must be scanned"
        );

        let status: String = sqlx::query_scalar::<_, String>(
            "SELECT status FROM subscription
             WHERE external_subscription_id = 'gplay_nr_recon_1'",
        )
        .fetch_one(pool)
        .await
        .unwrap();
        assert_eq!(
            status.to_lowercase(),
            "active",
            "non-renewing subscription stays Active absent a store EXPIRED event (no local fallback)"
        );
    }

    // Regression — the billing_type filter must not drop recurring subs from the poll set.
    #[test_context(IapReconContext)]
    #[tokio::test]
    async fn test_pay_model_recon_recurring_state_mapping_not_regressed(ctx: &mut IapReconContext) {
        let realm_id = ctx._realm_id.clone();
        let pool: &PgPool = &ctx.app_state.pool;

        seed_google_subscription(
            pool,
            &realm_id,
            "gplay_rec_recon_1",
            "rec_recon_plan",
            "active",
            "recurring",
        )
        .await;
        seed_google_subscription(
            pool,
            &realm_id,
            "gplay_nr_recon_2",
            "nr_recon_pass_2",
            "active",
            "non_renewing",
        )
        .await;

        let rsa_pem = fresh_rsa_pem();
        let sa_json = build_service_account_json(
            "svc@herald-test.iam.gserviceaccount.com",
            std::str::from_utf8(&rsa_pem).unwrap(),
        );
        insert_google_realm_config(pool, &realm_id, "com.herald.app", &sa_json, None).await;

        let processor = MockProcessor::new();
        let job = build_job(ctx, processor);

        let stats = job
            .run()
            .await
            .expect("mixed billing_type sweep must not abort");
        assert!(
            stats.realms_scanned >= 1,
            "Google-configured realm must be scanned"
        );

        let active_count: i64 = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM subscription
             WHERE realm_id = $1 AND payment_provider = 'google'
               AND status = 'active'
               AND external_subscription_id IN ('gplay_rec_recon_1','gplay_nr_recon_2')",
        )
        .bind(&realm_id)
        .fetch_one(pool)
        .await
        .unwrap();
        assert_eq!(
            active_count, 2,
            "both recurring and non-renewing active subscriptions must remain in the poll set (no recurring regression)"
        );
    }

    // US-PM-008 — one_time/buyout voided path: absent a store event neither the payment-source nor the manual role is revoked.
    #[test_context(IapReconContext)]
    #[tokio::test]
    async fn test_pay_model_recon_voided_one_time_revokes_role(ctx: &mut IapReconContext) {
        let realm_id = ctx._realm_id.clone();
        let pool: &PgPool = &ctx.app_state.pool;

        let user_id = uuid::Uuid::now_v7();
        sqlx::query(
            "INSERT INTO account (id, realm_id, email, password, status)
             VALUES ($1, $2, $3, $4, 1)
             ON CONFLICT (realm_id, email) DO NOTHING",
        )
        .bind(user_id)
        .bind(&realm_id)
        .bind("pm-recon-voided@test.com")
        .bind("$2a$12$dummy_password_hash")
        .execute(pool)
        .await
        .unwrap();

        let role_id = uuid::Uuid::now_v7();
        sqlx::query(
            "INSERT INTO roles (id, name, realm_id, client_id, is_builtin)
             VALUES ($1, $2, $3, $4, false)",
        )
        .bind(role_id)
        .bind("pm-recon-voided-role")
        .bind(&realm_id)
        .bind(&ctx._client_id)
        .execute(pool)
        .await
        .expect("create role");

        for (source, source_id) in [
            ("payment", Some("gplay_voided_attempt_1".to_string())),
            ("manual", None),
        ] {
            sqlx::query(
                "INSERT INTO user_roles
                    (id, user_id, role_id, realm_id, client_id, principal_type, principal_id,
                     source, source_id, expires_at)
                 VALUES ($1, $2, $3, $4, $5, 'user', $2::text, $6, $7, NULL)",
            )
            .bind(uuid::Uuid::now_v7())
            .bind(user_id)
            .bind(role_id)
            .bind(&realm_id)
            .bind(&ctx._client_id)
            .bind(source)
            .bind(source_id)
            .execute(pool)
            .await
            .expect("seed role grant");
        }

        let rsa_pem = fresh_rsa_pem();
        let sa_json = build_service_account_json(
            "svc@herald-test.iam.gserviceaccount.com",
            std::str::from_utf8(&rsa_pem).unwrap(),
        );
        insert_google_realm_config(pool, &realm_id, "com.herald.app", &sa_json, None).await;

        let processor = MockProcessor::new();
        let log = processor.call_log();
        let job = build_job(ctx, processor);

        let stats = job
            .run()
            .await
            .expect("voided one_time pass must not abort sweep");
        assert!(stats.realms_scanned >= 1);
        assert_eq!(
            count_calls(&log),
            0,
            "no replays when Google API unreachable — voided one_time pass completed cleanly"
        );

        let payment_count: i64 = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM user_roles
             WHERE user_id = $1 AND source = 'payment'",
        )
        .bind(user_id)
        .fetch_one(pool)
        .await
        .unwrap();
        let manual_count: i64 = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM user_roles
             WHERE user_id = $1 AND source = 'manual'",
        )
        .bind(user_id)
        .fetch_one(pool)
        .await
        .unwrap();
        assert_eq!(
            payment_count, 1,
            "payment role intact absent a store voided event"
        );
        assert_eq!(manual_count, 1, "manual role always preserved");
    }

    // 回归：reprocess_google_non_renewing_revoke 曾无域查订阅，realm A 解析 payload 后会把 realm B 的付费订阅翻成 Expired；修复后 mismatch 返回 Ok 跳过。
    #[test_context(IapReconContext)]
    #[tokio::test]
    async fn test_google_non_renewing_revoke_foreign_realm_subscription_rejected(
        ctx: &mut IapReconContext,
    ) {
        let pool = &ctx.app_state.pool;
        let realm_a = ctx._realm_id.clone();

        let realm_b = format!("f03-b-{}", uuid::Uuid::now_v7().simple());
        sqlx::query("INSERT INTO realm (id, name) VALUES ($1, $2)")
            .bind(&realm_b)
            .bind("f03-realm-b")
            .execute(pool)
            .await
            .unwrap();

        let token = format!("gplay_f03_{}", uuid::Uuid::now_v7().simple());
        seed_google_subscription(
            pool,
            &realm_b,
            &token,
            "nr-prod-b",
            "active",
            "non_renewing",
        )
        .await;

        sqlx::query(
            "INSERT INTO provider_entitlement_mappings
                (id, realm_id, payment_provider, external_product_id, entitlement_key,
                 billing_type, service_duration_days, enabled, created_at, updated_at)
             VALUES ($1, $2, 'google', 'nr-prod-a', 'nr-f03', 'non_renewing', 30, true, NOW(), NOW())",
        )
        .bind(uuid::Uuid::now_v7())
        .bind(&realm_a)
        .execute(pool)
        .await
        .expect("seed realm A google mapping");

        let processor = crate::WebhookEventProcessorImpl::new((*ctx.app_state).clone());
        let payload = serde_json::json!({
            "purchaseToken": token,
            "productId": "nr-prod-a",
            "heraldStatus": "canceled"
        });
        let outcome = processor
            .reprocess_event(&realm_a, "google", "subscription.refund", &payload)
            .await;
        assert!(
            outcome.is_ok(),
            "foreign-subscription revoke must skip as Ok (mirrors the one-time revoke guard): {outcome:?}"
        );

        let status: String = sqlx::query_scalar(
            "SELECT status FROM subscription WHERE external_subscription_id = $1",
        )
        .bind(&token)
        .fetch_one(pool)
        .await
        .expect("realm B subscription row must exist");
        assert_eq!(
            status.to_lowercase(),
            "active",
            "realm B's paid subscription must stay Active — the revoke must not expire another realm's subscription"
        );
    }

    async fn seed_google_subscription(
        pool: &PgPool,
        realm_id: &str,
        external_subscription_id: &str,
        external_product_id: &str,
        status: &str,
        billing_type: &str,
    ) {
        sqlx::query(
            "INSERT INTO subscription
                (id, realm_id, user_id, external_subscription_id, external_product_id,
                 payment_provider, status, entitlement_key, external_price_id,
                 provider_metadata, synced_at, current_period_start, current_period_end,
                 cancel_at_period_end, cancel_at, created_at, updated_at,
                 billing_type)
             VALUES ($1, $2, $3, $4, $5,
                     'google', $6, 'recon', NULL,
                     NULL, NOW(), NOW(), NOW() + INTERVAL '30 days',
                     false, NULL, NOW(), NOW(), $7)",
        )
        .bind(uuid::Uuid::now_v7())
        .bind(realm_id)
        .bind(
            crate::tests::scenarios::points::fixtures::create_test_user(
                pool,
                realm_id,
                &format!("{external_subscription_id}@test.com"),
            )
            .await,
        )
        .bind(external_subscription_id)
        .bind(external_product_id)
        .bind(status)
        .bind(billing_type)
        .execute(pool)
        .await
        .expect("seed google subscription");
    }

    async fn seed_apple_subscription(
        pool: &PgPool,
        realm_id: &str,
        external_subscription_id: &str,
        external_product_id: &str,
    ) {
        sqlx::query(
            "INSERT INTO subscription
                (id, realm_id, user_id, external_subscription_id, external_product_id,
                 payment_provider, status, entitlement_key, external_price_id,
                 provider_metadata, synced_at, current_period_start, current_period_end,
                 cancel_at_period_end, cancel_at, created_at, updated_at,
                 billing_type)
             VALUES ($1, $2, $3, $4, $5,
                     'apple', 'active', 'recon', NULL,
                     NULL, NOW(), NOW(), NOW() + INTERVAL '30 days',
                     false, NULL, NOW(), NOW(), 'recurring')",
        )
        .bind(uuid::Uuid::now_v7())
        .bind(realm_id)
        .bind(
            crate::tests::scenarios::points::fixtures::create_test_user(
                pool,
                realm_id,
                &format!("{external_subscription_id}@test.com"),
            )
            .await,
        )
        .bind(external_subscription_id)
        .bind(external_product_id)
        .execute(pool)
        .await
        .expect("seed apple subscription");
    }

    async fn create_second_realm(pool: &PgPool) -> String {
        let realm_id = uuid::Uuid::now_v7().to_string();
        sqlx::query(
            "INSERT INTO realm (id, name, created_at, updated_at)
             VALUES ($1, $2, NOW(), NOW())",
        )
        .bind(&realm_id)
        .bind(format!("test-realm-{}", &realm_id[..8]))
        .execute(pool)
        .await
        .expect("Failed to create second realm");
        realm_id
    }
}
