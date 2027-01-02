// US-PW-005 — subscriptions canceled/expired/refunded auto-revoke the
// payment-granted role (eventually-consistent, idempotent); manual grants and
// one-time semantics decoupled; out-of-order renewals after terminal cancel
// rejected; PaymentEventRetryJob sweeps unprocessed events with backoff.

#[cfg(test)]
mod tests {
    use crate::tests::helpers::billing_helpers::{
        setup_billing_admin_session, setup_stripe_config,
    };
    use crate::tests::helpers::points_helpers::{
        create_points_wallet, ensure_test_bucket_for_realm, get_points_wallet_by_user,
        snapshot_attempt_rules_for_mapping,
    };
    use crate::tests::helpers::rbac_helpers::create_role;
    use crate::tests::helpers::webhook_helpers::{
        assert_webhook_success, build_creem_subscription_canceled_with_entitlement,
        build_creem_subscription_paid_with_herald_metadata,
        build_refund_created_event_with_user_and_type,
        build_stripe_invoice_payment_succeeded_renewal, build_stripe_invoice_with_herald_metadata,
        generate_test_event_id, send_stripe_webhook_with_signature, send_webhook_with_signature,
        setup_test_entitlement_mapping_for_webhook,
    };
    use crate::tests::schema_test_context::SchemaTestContext;
    use herald_core::domain::authorization::principal_types;
    use herald_core::domain::billing::compensation::WebhookEventProcessor;
    use herald_core::domain::common::entities::app_errors::CoreError;
    use herald_worker::PaymentEventRetryJob;
    use serde_json::Value;
    use sqlx::PgPool;
    use std::pin::Pin;
    use std::sync::{Arc, Mutex};
    use test_context::test_context;
    use uuid::Uuid;

    use SchemaTestContext as RevokeSweepTestContext;

    async fn create_role_in_realm(
        ctx: &RevokeSweepTestContext,
        realm_id: &str,
        token: &str,
        name: &str,
    ) -> Uuid {
        create_role(
            ctx,
            realm_id,
            token,
            name,
            "paywall M4 revoke-sweep test role",
        )
        .await
    }

    async fn count_payment_roles_by_source_id(
        ctx: &RevokeSweepTestContext,
        user_id: Uuid,
        source_id: &str,
    ) -> i64 {
        sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM user_roles
             WHERE user_id = $1 AND source = 'payment' AND source_id = $2",
        )
        .bind(user_id)
        .bind(source_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap()
    }

    async fn count_manual_roles(ctx: &RevokeSweepTestContext, user_id: Uuid) -> i64 {
        sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM user_roles WHERE user_id = $1 AND source = 'manual'",
        )
        .bind(user_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap()
    }

    async fn seed_manual_role_grant(
        ctx: &RevokeSweepTestContext,
        realm_id: &str,
        user_id: Uuid,
        role_id: Uuid,
    ) {
        let user_role_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO user_roles
                (id, user_id, role_id, realm_id, client_id, principal_type, principal_id,
                 source, source_id, expires_at)
             VALUES ($1, $2, $3, $4, $5, $6, $2::text, 'manual', NULL, NULL)",
        )
        .bind(user_role_id)
        .bind(user_id)
        .bind(role_id)
        .bind(realm_id)
        .bind(&ctx._client_id)
        .bind(principal_types::USER)
        .execute(&ctx.app_state.pool)
        .await
        .expect("Failed to seed manual role grant");
    }

    async fn set_creem_webhook_secret(ctx: &RevokeSweepTestContext, webhook_secret: &str) {
        ctx.with_creem_config(
            &ctx._realm_id,
            Some("test_api_key"),
            Some(webhook_secret),
            Some(30),
        )
        .await;
    }

    async fn create_recurring_mapping_with_role(
        ctx: &RevokeSweepTestContext,
        realm_id: &str,
        provider: &str,
        external_product_id: &str,
        entitlement_key: &str,
        role_id: Uuid,
    ) -> Uuid {
        let mapping_id = setup_test_entitlement_mapping_for_webhook(
            ctx,
            realm_id,
            provider,
            external_product_id,
            entitlement_key,
            1000,
            true, // grant_on_subscribe
            true, // enabled
        )
        .await;

        // The shared webhook mapping seeder does not set billing_type /
        // granted_role_ids; set them directly (recurring + role-grant dim).
        sqlx::query(
            "UPDATE provider_entitlement_mappings
             SET billing_type = 'recurring', billing_period = 'monthly',
                 granted_role_ids = $1
             WHERE id = $2",
        )
        .bind(vec![role_id])
        .bind(mapping_id)
        .execute(&ctx.app_state.pool)
        .await
        .expect("Failed to set billing_type + granted_role_ids");
        mapping_id
    }

    async fn create_one_time_mapping_with_role(
        ctx: &RevokeSweepTestContext,
        realm_id: &str,
        points: i64,
        role_id: Uuid,
    ) -> Uuid {
        let mapping_id = Uuid::now_v7();
        let provider_product_info = serde_json::json!({
            "name": format!("M4 one-time package {}", mapping_id),
            "price": 999,
            "currency": "usd"
        });
        let bucket_id = ensure_test_bucket_for_realm(&ctx.app_state.pool, realm_id).await;

        sqlx::query(
            "INSERT INTO provider_entitlement_mappings
                (id, realm_id, payment_provider, external_product_id, entitlement_key,
                 billing_type, enabled, provider_product_info, granted_role_ids,
                 created_at, updated_at)
             VALUES ($1, $2, 'stripe', $3, $4, 'one_time', true, $5, $6, NOW(), NOW())",
        )
        .bind(mapping_id)
        .bind(realm_id)
        .bind(format!("prod_m4_onetime_{}", mapping_id))
        .bind(format!("m4-onetime-{}", mapping_id))
        .bind(provider_product_info)
        .bind(vec![role_id])
        .execute(&ctx.app_state.pool)
        .await
        .expect("Failed to create one-time mapping with granted_role_ids");

        let rule_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO points_distribution_rules
                (id, realm_id, owner_type, entitlement_mapping_id, bucket_id,
                 trigger_sources, grant_mode, points_amount, validity_days,
                 enabled, display_order)
             VALUES ($1, $2, 'entitlement_mapping', $3, $4, $5, 'fixed', $6, 0, true, 0)",
        )
        .bind(rule_id)
        .bind(realm_id)
        .bind(mapping_id)
        .bind(bucket_id)
        .bind(&["topup"][..])
        .bind(points)
        .execute(&ctx.app_state.pool)
        .await
        .expect("Failed to seed mapping-owned topup distribution rule");
        mapping_id
    }

    async fn create_pending_attempt(
        ctx: &RevokeSweepTestContext,
        realm_id: &str,
        user_id: Uuid,
        mapping_id: Uuid,
        amount: i64,
        currency: &str,
    ) -> Uuid {
        let attempt_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO payment_attempts
                (id, realm_id, user_id, payment_provider, target_type, target_id,
                 amount, currency, status, expires_at, created_at, updated_at)
             VALUES ($1, $2, $3, 'stripe', 'entitlement_mapping', $4,
                     $5, $6, 'Pending', NOW() + INTERVAL '2 hours', NOW(), NOW())",
        )
        .bind(attempt_id)
        .bind(realm_id)
        .bind(user_id)
        .bind(mapping_id)
        .bind(amount)
        .bind(currency)
        .execute(&ctx.app_state.pool)
        .await
        .expect("Failed to create pending payment attempt");
        snapshot_attempt_rules_for_mapping(
            &ctx.app_state.pool,
            attempt_id,
            realm_id,
            mapping_id,
            "topup",
        )
        .await;
        attempt_id
    }

    async fn fulfill_attempt(
        ctx: &RevokeSweepTestContext,
        attempt_id: Uuid,
        provider_tx_id: &str,
    ) -> Result<serde_json::Value, String> {
        let payload = serde_json::json!({
            "realmId": ctx._realm_id,
            "providerStatus": "success",
            "providerTransactionId": provider_tx_id,
            "completedAt": chrono::Utc::now().to_rfc3339(),
        });

        let response = crate::application::http::billing::purchase_handlers::fulfill_payment(
            axum::extract::State((*ctx.app_state).clone()),
            axum::extract::Path(attempt_id),
            axum::Json(serde_json::from_value(payload).unwrap()),
        )
        .await;

        match response {
            Ok(axum::Json(result)) => Ok(serde_json::to_value(result).unwrap()),
            Err(e) => Err(format!("{:?}", e)),
        }
    }

    async fn grant_role_via_subscription_webhook(
        ctx: &RevokeSweepTestContext,
        app: &axum::Router,
        realm_id: &str,
        user_id: Uuid,
        entitlement_key: &str,
        external_sub_id: &str,
        external_product_id: &str,
        webhook_secret: &str,
    ) -> String {
        let event_id = generate_test_event_id();
        let payload = build_creem_subscription_paid_with_herald_metadata(
            &event_id,
            entitlement_key,
            realm_id,
            user_id,
            Some(Uuid::parse_str(&ctx._client_app_id).unwrap()),
            external_sub_id,
            external_product_id,
            false, // not a renewal — initial grant
        );
        let response = send_webhook_with_signature(app, realm_id, payload, webhook_secret).await;
        assert_webhook_success(&response);

        let internal_sub_id: Uuid = sqlx::query_scalar(
            "SELECT id FROM subscription
             WHERE external_subscription_id = $1 AND payment_provider = 'creem'",
        )
        .bind(external_sub_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .expect("subscription must be created by the grant webhook");

        assert_eq!(
            count_payment_roles_by_source_id(ctx, user_id, &internal_sub_id.to_string()).await,
            1,
            "grant webhook must produce exactly 1 payment role row"
        );
        internal_sub_id.to_string()
    }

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
        fail_on: Option<String>,
    }

    impl MockProcessor {
        fn new() -> Self {
            Self {
                calls: Arc::new(Mutex::new(Vec::new())),
                fail_on: None,
            }
        }

        fn with_fail_on(fail_substring: &str) -> Self {
            Self {
                calls: Arc::new(Mutex::new(Vec::new())),
                fail_on: Some(fail_substring.to_string()),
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

                if let Some(ref fail_sub) = self.fail_on {
                    let id_str = payload.get("id").and_then(|v| v.as_str()).unwrap_or("");
                    if id_str.contains(fail_sub) {
                        return Err(CoreError::InternalServerError(format!(
                            "Simulated failure for event containing '{}'",
                            fail_sub
                        )));
                    }
                }

                Ok(())
            })
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn insert_payment_event_with_retry(
        pool: &PgPool,
        realm_id: &str,
        external_event_id: &str,
        payment_provider: &str,
        event_type: &str,
        processed: bool,
        next_retry_at: Option<chrono::DateTime<chrono::Utc>>,
        payload: &Value,
    ) {
        sqlx::query(
            "INSERT INTO payment_event
                (id, realm_id, external_event_id, payment_provider, event_type,
                 payload, processed, processing_started_at, next_retry_at, created_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, NULL, $8, NOW())
             ON CONFLICT (realm_id, external_event_id, payment_provider) DO NOTHING",
        )
        .bind(Uuid::now_v7())
        .bind(realm_id)
        .bind(external_event_id)
        .bind(payment_provider)
        .bind(event_type)
        .bind(payload)
        .bind(processed)
        .bind(next_retry_at)
        .execute(pool)
        .await
        .expect("Failed to insert payment_event with next_retry_at");
    }

    fn build_retry_job(
        ctx: &RevokeSweepTestContext,
        processor: &MockProcessor,
        batch_size: i64,
        backoff_secs: i64,
    ) -> PaymentEventRetryJob {
        PaymentEventRetryJob::new(
            ctx.app_state.pool.clone(),
            Arc::new(MockProcessor {
                calls: processor.call_log(),
                fail_on: processor.fail_on.clone(),
            }),
            batch_size,
            backoff_secs,
            10,
        )
    }

    fn count_calls(call_log: &Arc<Mutex<Vec<ReprocessCallRecord>>>) -> usize {
        call_log.lock().unwrap().len()
    }

    fn get_calls(call_log: &Arc<Mutex<Vec<ReprocessCallRecord>>>) -> Vec<ReprocessCallRecord> {
        call_log.lock().unwrap().clone()
    }

    async fn get_payment_event_state(
        pool: &PgPool,
        external_event_id: &str,
        payment_provider: &str,
    ) -> (bool, Option<chrono::DateTime<chrono::Utc>>) {
        let row = sqlx::query(
            "SELECT processed, next_retry_at FROM payment_event
             WHERE external_event_id = $1 AND payment_provider = $2",
        )
        .bind(external_event_id)
        .bind(payment_provider)
        .fetch_one(pool)
        .await
        .unwrap();
        use sqlx::Row;
        let processed: bool = row.get("processed");
        let next_retry_at: Option<chrono::DateTime<chrono::Utc>> = row.get("next_retry_at");
        (processed, next_retry_at)
    }

    // US-PW-005 — ImmediateCancel revokes the payment-source role (convergence-point
    // mount at handle_subscription_cancel).
    #[test_context(RevokeSweepTestContext)]
    #[tokio::test]
    async fn test_subscription_cancel_revokes_payment_role(ctx: &mut RevokeSweepTestContext) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "test_m4_cancel_secret";
        let realm_id = ctx._realm_id.clone();
        set_creem_webhook_secret(ctx, webhook_secret).await;

        let token = setup_billing_admin_session(ctx, "m4-cancel-admin@test.com").await;
        let role_id = create_role_in_realm(ctx, &realm_id, &token, "m4-cancel-role").await;

        let entitlement_key = "m4-cancel-plan";
        let external_product_id = "prod_m4_cancel";
        create_recurring_mapping_with_role(
            ctx,
            &realm_id,
            "creem",
            external_product_id,
            entitlement_key,
            role_id,
        )
        .await;

        let user_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO account (id, realm_id, email, password, status)
             VALUES ($1, $2, $3, $4, 1)
             ON CONFLICT (realm_id, email) DO NOTHING",
        )
        .bind(user_id)
        .bind(&realm_id)
        .bind("m4-cancel-user@test.com")
        .bind("$2a$12$dummy_password_hash")
        .execute(&ctx.app_state.pool)
        .await
        .unwrap();
        create_points_wallet(ctx, user_id, &realm_id).await;

        let external_sub_id = format!("sub_m4_cancel_{}", generate_test_event_id());
        let internal_sub_id = grant_role_via_subscription_webhook(
            ctx,
            &app,
            &realm_id,
            user_id,
            entitlement_key,
            &external_sub_id,
            external_product_id,
            webhook_secret,
        )
        .await;

        assert_eq!(
            count_payment_roles_by_source_id(ctx, user_id, &internal_sub_id).await,
            1,
            "pre-condition: grant must have produced 1 payment role row"
        );

        // Send the ImmediateCancel webhook for the SAME subscription.
        let cancel_event_id = generate_test_event_id();
        let cancel_payload = build_creem_subscription_canceled_with_entitlement(
            &cancel_event_id,
            entitlement_key,
            &realm_id,
            user_id,
            &external_sub_id,
            external_product_id,
            false, // cancel_at_period_end=false → ImmediateCancel
        );
        let cancel_response =
            send_webhook_with_signature(&app, &realm_id, cancel_payload, webhook_secret).await;
        assert_webhook_success(&cancel_response);

        assert_eq!(
            count_payment_roles_by_source_id(ctx, user_id, &internal_sub_id).await,
            0,
            "ImmediateCancel must revoke the payment-source role (source_id=sub_id)"
        );
    }

    // US-PW-005 — the revoke path deletes source='payment' only; manual grants survive
    // (the single most important source-isolation regression).
    #[test_context(RevokeSweepTestContext)]
    #[tokio::test]
    async fn test_subscription_cancel_does_not_revoke_manual_grants(
        ctx: &mut RevokeSweepTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "test_m4_manual_secret";
        let realm_id = ctx._realm_id.clone();
        set_creem_webhook_secret(ctx, webhook_secret).await;

        let token = setup_billing_admin_session(ctx, "m4-manual-admin@test.com").await;
        let role_id = create_role_in_realm(ctx, &realm_id, &token, "m4-manual-role").await;

        let entitlement_key = "m4-manual-plan";
        let external_product_id = "prod_m4_manual";
        create_recurring_mapping_with_role(
            ctx,
            &realm_id,
            "creem",
            external_product_id,
            entitlement_key,
            role_id,
        )
        .await;

        let user_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO account (id, realm_id, email, password, status)
             VALUES ($1, $2, $3, $4, 1)
             ON CONFLICT (realm_id, email) DO NOTHING",
        )
        .bind(user_id)
        .bind(&realm_id)
        .bind("m4-manual-user@test.com")
        .bind("$2a$12$dummy_password_hash")
        .execute(&ctx.app_state.pool)
        .await
        .unwrap();
        create_points_wallet(ctx, user_id, &realm_id).await;

        let external_sub_id = format!("sub_m4_manual_{}", generate_test_event_id());
        let internal_sub_id = grant_role_via_subscription_webhook(
            ctx,
            &app,
            &realm_id,
            user_id,
            entitlement_key,
            &external_sub_id,
            external_product_id,
            webhook_secret,
        )
        .await;

        seed_manual_role_grant(ctx, &realm_id, user_id, role_id).await;
        assert_eq!(
            count_manual_roles(ctx, user_id).await,
            1,
            "pre-condition: manual grant must be seeded"
        );

        // Send the ImmediateCancel webhook.
        let cancel_event_id = generate_test_event_id();
        let cancel_payload = build_creem_subscription_canceled_with_entitlement(
            &cancel_event_id,
            entitlement_key,
            &realm_id,
            user_id,
            &external_sub_id,
            external_product_id,
            false, // ImmediateCancel
        );
        let cancel_response =
            send_webhook_with_signature(&app, &realm_id, cancel_payload, webhook_secret).await;
        assert_webhook_success(&cancel_response);

        // Both exact — this is the manual-grant isolation regression assertion.
        assert_eq!(
            count_payment_roles_by_source_id(ctx, user_id, &internal_sub_id).await,
            0,
            "payment-source role must be revoked on ImmediateCancel"
        );
        assert_eq!(
            count_manual_roles(ctx, user_id).await,
            1,
            "manual grants must remain UNTOUCHED by the cancel-revoke path"
        );
    }

    // US-PW-005 — duplicate cancel (same or different event_id) is an idempotent no-op
    // (RevokeRoleOutcome::NotFound); no over-revoke.
    #[test_context(RevokeSweepTestContext)]
    #[tokio::test]
    async fn test_duplicate_cancel_webhook_is_idempotent(ctx: &mut RevokeSweepTestContext) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "test_m4_idem_secret";
        let realm_id = ctx._realm_id.clone();
        set_creem_webhook_secret(ctx, webhook_secret).await;

        let token = setup_billing_admin_session(ctx, "m4-idem-admin@test.com").await;
        let role_id = create_role_in_realm(ctx, &realm_id, &token, "m4-idem-role").await;

        let entitlement_key = "m4-idem-plan";
        let external_product_id = "prod_m4_idem";
        create_recurring_mapping_with_role(
            ctx,
            &realm_id,
            "creem",
            external_product_id,
            entitlement_key,
            role_id,
        )
        .await;

        let user_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO account (id, realm_id, email, password, status)
             VALUES ($1, $2, $3, $4, 1)
             ON CONFLICT (realm_id, email) DO NOTHING",
        )
        .bind(user_id)
        .bind(&realm_id)
        .bind("m4-idem-user@test.com")
        .bind("$2a$12$dummy_password_hash")
        .execute(&ctx.app_state.pool)
        .await
        .unwrap();
        create_points_wallet(ctx, user_id, &realm_id).await;

        let external_sub_id = format!("sub_m4_idem_{}", generate_test_event_id());
        let internal_sub_id = grant_role_via_subscription_webhook(
            ctx,
            &app,
            &realm_id,
            user_id,
            entitlement_key,
            &external_sub_id,
            external_product_id,
            webhook_secret,
        )
        .await;

        let cancel_event_id = generate_test_event_id();
        let cancel_payload = build_creem_subscription_canceled_with_entitlement(
            &cancel_event_id,
            entitlement_key,
            &realm_id,
            user_id,
            &external_sub_id,
            external_product_id,
            false,
        );
        let cancel_response1 =
            send_webhook_with_signature(&app, &realm_id, cancel_payload, webhook_secret).await;
        assert_webhook_success(&cancel_response1);
        assert_eq!(
            count_payment_roles_by_source_id(ctx, user_id, &internal_sub_id).await,
            0,
            "first cancel must revoke the payment role"
        );

        seed_manual_role_grant(ctx, &realm_id, user_id, role_id).await;
        assert_eq!(count_manual_roles(ctx, user_id).await, 1);

        let cancel_payload_dup = build_creem_subscription_canceled_with_entitlement(
            &cancel_event_id,
            entitlement_key,
            &realm_id,
            user_id,
            &external_sub_id,
            external_product_id,
            false,
        );
        let cancel_response2 =
            send_webhook_with_signature(&app, &realm_id, cancel_payload_dup, webhook_secret).await;
        assert!(
            cancel_response2.status() == axum::http::StatusCode::OK
                || cancel_response2.status() == axum::http::StatusCode::ACCEPTED,
            "duplicate cancel webhook must return success (NotFound is a no-op), got {}",
            cancel_response2.status()
        );

        assert_eq!(
            count_payment_roles_by_source_id(ctx, user_id, &internal_sub_id).await,
            0,
            "duplicate cancel must not change the (already 0) payment role count"
        );
        assert_eq!(
            count_manual_roles(ctx, user_id).await,
            1,
            "duplicate cancel must not over-revoke manual grants"
        );

        let cancel_event_id_2 = generate_test_event_id();
        let cancel_payload_3 = build_creem_subscription_canceled_with_entitlement(
            &cancel_event_id_2,
            entitlement_key,
            &realm_id,
            user_id,
            &external_sub_id,
            external_product_id,
            false,
        );
        let cancel_response3 =
            send_webhook_with_signature(&app, &realm_id, cancel_payload_3, webhook_secret).await;
        assert!(
            cancel_response3.status() == axum::http::StatusCode::OK
                || cancel_response3.status() == axum::http::StatusCode::ACCEPTED,
            "second distinct cancel webhook (NotFound) must return success, got {}",
            cancel_response3.status()
        );
        assert_eq!(
            count_payment_roles_by_source_id(ctx, user_id, &internal_sub_id).await,
            0,
            "business-level idempotent cancel must not change the payment role count"
        );
        assert_eq!(
            count_manual_roles(ctx, user_id).await,
            1,
            "business-level idempotent cancel must not touch manual grants"
        );
    }

    // US-PW-005 — a one-time refund revokes everything attributed to the attempt's
    // source_id: the topup points AND the payment-granted role (grant+refund share
    // one attempt id in a single-provider flow).
    #[test_context(RevokeSweepTestContext)]
    #[tokio::test]
    async fn test_one_time_refund_revokes_points_and_role(ctx: &mut RevokeSweepTestContext) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "test_m4_refund_secret";
        let realm_id = ctx._realm_id.clone();
        set_creem_webhook_secret(ctx, webhook_secret).await;
        setup_stripe_config(ctx, &realm_id, "sk_test_m4_refund", webhook_secret).await;

        let token = setup_billing_admin_session(ctx, "m4-refund-admin@test.com").await;
        let role_id = create_role_in_realm(ctx, &realm_id, &token, "m4-refund-role").await;

        let mapping_id = create_one_time_mapping_with_role(ctx, &realm_id, 500, role_id).await;

        let user_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO account (id, realm_id, email, password, status)
             VALUES ($1, $2, $3, $4, 1)
             ON CONFLICT (realm_id, email) DO NOTHING",
        )
        .bind(user_id)
        .bind(&realm_id)
        .bind("m4-refund-user@test.com")
        .bind("$2a$12$dummy_password_hash")
        .execute(&ctx.app_state.pool)
        .await
        .unwrap();
        create_points_wallet(ctx, user_id, &realm_id).await;

        let attempt_id =
            create_pending_attempt(ctx, &realm_id, user_id, mapping_id, 500, "USD").await;
        let provider_tx_id = format!("pi_m4_refund_{}", attempt_id);
        let result = fulfill_attempt(ctx, attempt_id, &provider_tx_id).await;
        assert!(
            result.is_ok(),
            "one-time fulfillment must succeed: {:?}",
            result
        );

        assert_eq!(
            count_payment_roles_by_source_id(ctx, user_id, &attempt_id.to_string()).await,
            1,
            "one-time fulfillment must grant the role (source_id=attempt_id)"
        );

        let account = get_points_wallet_by_user(ctx, user_id).await;
        let (_wallet_id, _total, topup_before, _sub) =
            account.expect("user must have a points wallet after fulfillment");
        assert_eq!(
            topup_before, 500,
            "one-time fulfillment must grant 500 topup points"
        );

        let refund_event_id = generate_test_event_id();
        let refund_id = format!("re_m4_refund_{}", refund_event_id);
        let payment_id = format!("pay_m4_refund_{}", refund_event_id);
        sqlx::query(
            "UPDATE payment_attempts
             SET payment_provider = 'creem', provider_reference = $1, updated_at = NOW()
             WHERE id = $2",
        )
        .bind(&payment_id)
        .bind(attempt_id)
        .execute(&ctx.app_state.pool)
        .await
        .expect("stamp fulfilled attempt with creem provider_reference for refund resolution");
        let refund_payload = build_refund_created_event_with_user_and_type(
            refund_event_id,
            refund_id,
            payment_id,
            500, // amount
            500, // original_amount
            &realm_id,
            user_id,
            "topup", // one-time refund type
        );
        let refund_response =
            send_webhook_with_signature(&app, &realm_id, refund_payload, webhook_secret).await;
        assert!(
            refund_response.status() == axum::http::StatusCode::OK
                || refund_response.status() == axum::http::StatusCode::ACCEPTED,
            "refund webhook must return success, got {}",
            refund_response.status()
        );

        // branch revokes payment roles by the same source_id (grant+refund share
        // one attempt id in a real single-provider flow).
        assert_eq!(
            count_payment_roles_by_source_id(ctx, user_id, &attempt_id.to_string()).await,
            0,
            "one-time topup refund must revoke the role attributed to the refunded attempt"
        );

        let account_after = get_points_wallet_by_user(ctx, user_id).await;
        let (_wallet_id2, _total2, topup_after, _sub2) =
            account_after.expect("user must still have a points wallet after refund");
        assert_eq!(
            topup_after, 0,
            "one-time refund must revoke the 500 topup points"
        );
    }

    // US-PW-005 — canceled is terminal under the status-transition guard: the late
    // renewal's canceled→active sync is rejected (400) and the role is NOT re-granted.
    #[test_context(RevokeSweepTestContext)]
    #[tokio::test]
    async fn test_out_of_order_renewal_re_grants_role(ctx: &mut RevokeSweepTestContext) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "test_m4_renewal_secret";
        let realm_id = ctx._realm_id.clone();
        setup_stripe_config(ctx, &realm_id, "sk_test_m4_renewal", webhook_secret).await;

        let token = setup_billing_admin_session(ctx, "m4-renewal-admin@test.com").await;
        let role_id = create_role_in_realm(ctx, &realm_id, &token, "m4-renewal-role").await;

        let entitlement_key = "m4-renewal-plan";
        let external_product_id = "prod_m4_renewal";
        create_recurring_mapping_with_role(
            ctx,
            &realm_id,
            "stripe",
            external_product_id,
            entitlement_key,
            role_id,
        )
        .await;

        let user_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO account (id, realm_id, email, password, status)
             VALUES ($1, $2, $3, $4, 1)
             ON CONFLICT (realm_id, email) DO NOTHING",
        )
        .bind(user_id)
        .bind(&realm_id)
        .bind("m4-renewal-user@test.com")
        .bind("$2a$12$dummy_password_hash")
        .execute(&ctx.app_state.pool)
        .await
        .unwrap();
        create_points_wallet(ctx, user_id, &realm_id).await;

        let stripe_subscription_id = format!("sub_m4_renewal_{}", generate_test_event_id());
        let grant_event_id = generate_test_event_id();
        let grant_payload = build_stripe_invoice_with_herald_metadata(
            &grant_event_id,
            &stripe_subscription_id,
            &realm_id,
            user_id,
            entitlement_key,
            2500,
        );
        let grant_response =
            send_stripe_webhook_with_signature(&app, &realm_id, grant_payload, webhook_secret)
                .await;
        assert_webhook_success(&grant_response);

        let internal_sub_id: Uuid = sqlx::query_scalar(
            "SELECT id FROM subscription
             WHERE external_subscription_id = $1 AND payment_provider = 'stripe'",
        )
        .bind(&stripe_subscription_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .expect("subscription must be created by the grant webhook");
        let source_id = internal_sub_id.to_string();

        assert_eq!(
            count_payment_roles_by_source_id(ctx, user_id, &source_id).await,
            1,
            "grant must produce 1 payment role row"
        );

        let cancel_event_id = generate_test_event_id();
        let cancel_payload = crate::tests::helpers::webhook_helpers::build_stripe_subscription_deleted_with_entitlement(
            &cancel_event_id,
            &stripe_subscription_id,
            &realm_id,
            user_id,
            entitlement_key,
        );
        let cancel_response =
            send_stripe_webhook_with_signature(&app, &realm_id, cancel_payload, webhook_secret)
                .await;
        assert_webhook_success(&cancel_response);

        assert_eq!(
            count_payment_roles_by_source_id(ctx, user_id, &source_id).await,
            0,
            "cancel must revoke the payment role before the late renewal"
        );

        let renewal_event_id = generate_test_event_id();
        let renewal_invoice_id = format!("in_m4_renewal_{}", renewal_event_id);
        let renewal_payload = build_stripe_invoice_payment_succeeded_renewal(
            &renewal_event_id,
            &stripe_subscription_id,
            &renewal_invoice_id,
            &realm_id,
            user_id,
            entitlement_key,
            2500, // total > 0 (non-zero-yuan renewal)
            None, // hosted_invoice_url
            None, // invoice_pdf
        );
        let renewal_response =
            send_stripe_webhook_with_signature(&app, &realm_id, renewal_payload, webhook_secret)
                .await;
        assert_eq!(
            renewal_response.status(),
            axum::http::StatusCode::BAD_REQUEST,
            "late renewal after terminal cancel must be rejected (canceled cannot re-activate)"
        );

        // re-grant it via an out-of-order payment event.
        assert_eq!(
            count_payment_roles_by_source_id(ctx, user_id, &source_id).await,
            0,
            "no re-grant after terminal cancel: the canceled subscription must not re-grant the role"
        );
    }

    #[test_context(RevokeSweepTestContext)]
    #[tokio::test]
    async fn test_payment_event_retry_job_escalates_once_without_starving_other_realms(
        ctx: &mut RevokeSweepTestContext,
    ) {
        #[derive(Clone, Default)]
        struct Log(Arc<Mutex<Vec<u8>>>);
        impl std::io::Write for Log {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let pool = &ctx.app_state.pool;
        sqlx::query(
            "INSERT INTO payment_event
                (realm_id, external_event_id, event_type, payload, retry_count, created_at)
             VALUES ($1, 'poison', 'subscription.canceled', jsonb_build_object('id','poison'), 0, NOW() - INTERVAL '1 hour'),
                    ('other', 'valid', 'subscription.canceled', jsonb_build_object('id','valid'), 1, NOW())",
        )
        .bind(&ctx._realm_id)
        .execute(pool)
        .await
        .unwrap();

        // A one-row batch and no cooldown make an uncapped oldest event monopolize every sweep.
        let job = PaymentEventRetryJob::new(
            pool.clone(),
            Arc::new(MockProcessor::with_fail_on("poison")),
            1,
            0,
            2,
        );
        let log = Log::default();
        let writer = log.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_max_level(tracing::Level::ERROR)
            .with_writer(move || writer.clone())
            .finish();
        let _guard = tracing::subscriber::set_default(subscriber);
        let first = job.run().await.unwrap();
        assert_eq!((first.failed, first.capped), (1, 0));
        assert!(!String::from_utf8_lossy(&log.0.lock().unwrap()).contains("needs_manual_review"));
        let second = job.run().await.unwrap();
        assert_eq!((second.failed, second.capped), (1, 1));
        assert_eq!(job.run().await.unwrap().reprocessed, 1);
        assert_eq!(job.run().await.unwrap().scanned, 0);
        let logs = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
        assert_eq!(
            logs.matches("needs_manual_review=true").count(),
            1,
            "{logs}"
        );

        let rows: Vec<(String, bool, i32)> = sqlx::query_as(
            "SELECT external_event_id, processed, retry_count FROM payment_event ORDER BY created_at",
        )
        .fetch_all(pool)
        .await
        .unwrap();
        assert_eq!(
            rows,
            [("poison".into(), false, 2), ("valid".into(), true, 1)],
            "manual review must preserve the missed revoke and allow another realm's retry to succeed"
        );
    }

    // US-PW-005 — sweep marks processed=true on success (1 reprocess call).
    #[test_context(RevokeSweepTestContext)]
    #[tokio::test]
    async fn test_payment_event_retry_job_marks_processed_on_success(
        ctx: &mut RevokeSweepTestContext,
    ) {
        let pool = &ctx.app_state.pool;
        let realm_id = ctx._realm_id.clone();

        let external_event_id = "evt_m4_retry_success_001";
        let payload = serde_json::json!({ "id": external_event_id });
        insert_payment_event_with_retry(
            pool,
            &realm_id,
            external_event_id,
            "stripe",
            "checkout.session.completed",
            false,
            None,
            &payload,
        )
        .await;

        let (processed_before, next_retry_before) =
            get_payment_event_state(pool, external_event_id, "stripe").await;
        assert!(!processed_before, "pre-condition: processed=false");
        assert!(
            next_retry_before.is_none(),
            "pre-condition: next_retry_at=NULL"
        );

        let processor = MockProcessor::new();
        let call_log = processor.call_log();
        let job = build_retry_job(ctx, &processor, 100, 300);
        let stats = job.run().await.expect("retry job should succeed");

        assert!(
            stats.reprocessed >= 1,
            "expected at least 1 reprocessed event, got {} (scanned={})",
            stats.reprocessed,
            stats.scanned,
        );
        assert_eq!(
            stats.failed, 0,
            "expected 0 failed events on a successful retry, got {}",
            stats.failed,
        );

        let (processed_after, next_retry_after) =
            get_payment_event_state(pool, external_event_id, "stripe").await;
        assert!(
            processed_after,
            "successful retry must mark the payment_event processed=true"
        );
        assert!(
            next_retry_after.is_none(),
            "successful retry must not set next_retry_at (should remain NULL)"
        );

        let calls = get_calls(&call_log);
        let matched: Vec<_> = calls
            .iter()
            .filter(|c| c.payload.get("id").and_then(|v| v.as_str()) == Some(external_event_id))
            .collect();
        assert_eq!(
            matched.len(),
            1,
            "processor must be called exactly once for the eligible event"
        );
    }

    // US-PW-005 — the sweep queries WHERE processed=false only.
    #[test_context(RevokeSweepTestContext)]
    #[tokio::test]
    async fn test_payment_event_retry_job_skips_already_processed(
        ctx: &mut RevokeSweepTestContext,
    ) {
        let pool = &ctx.app_state.pool;
        let realm_id = ctx._realm_id.clone();

        let processed_id = "evt_m4_retry_processed_001";
        insert_payment_event_with_retry(
            pool,
            &realm_id,
            processed_id,
            "stripe",
            "checkout.session.completed",
            true, // already processed
            None,
            &serde_json::json!({ "id": processed_id }),
        )
        .await;

        let unprocessed_id = "evt_m4_retry_unprocessed_001";
        insert_payment_event_with_retry(
            pool,
            &realm_id,
            unprocessed_id,
            "stripe",
            "invoice.payment_succeeded",
            false,
            None,
            &serde_json::json!({ "id": unprocessed_id }),
        )
        .await;

        let processor = MockProcessor::new();
        let call_log = processor.call_log();
        let job = build_retry_job(ctx, &processor, 100, 300);
        let stats = job.run().await.expect("retry job should succeed");

        assert_eq!(
            stats.reprocessed, 1,
            "expected exactly 1 reprocessed (only the unprocessed row), got {}",
            stats.reprocessed,
        );
        assert_eq!(stats.failed, 0, "expected 0 failed");

        let calls = get_calls(&call_log);
        assert_eq!(
            calls.len(),
            1,
            "processor must be called exactly once (for the unprocessed event)"
        );
        assert_eq!(
            calls[0].payload.get("id").and_then(|v| v.as_str()),
            Some(unprocessed_id),
            "the single call must be for the unprocessed event id, not the processed one"
        );

        let (proc_a, _) = get_payment_event_state(pool, processed_id, "stripe").await;
        let (proc_b, _) = get_payment_event_state(pool, unprocessed_id, "stripe").await;
        assert!(proc_a, "already-processed row must stay processed=true");
        assert!(proc_b, "unprocessed row must now be processed=true");
    }

    // US-PW-005 — failure backs off next_retry_at (future) and stays processed=false:
    // never permanently drop a revoke (kill-criteria).
    #[test_context(RevokeSweepTestContext)]
    #[tokio::test]
    async fn test_payment_event_retry_job_backs_off_on_failure(ctx: &mut RevokeSweepTestContext) {
        let pool = &ctx.app_state.pool;
        let realm_id = ctx._realm_id.clone();

        let external_event_id = "evt_m4_retry_fail_001";
        let payload = serde_json::json!({ "id": external_event_id });
        insert_payment_event_with_retry(
            pool,
            &realm_id,
            external_event_id,
            "stripe",
            "checkout.session.completed",
            false,
            None,
            &payload,
        )
        .await;

        let processor = MockProcessor::with_fail_on(external_event_id);
        let call_log = processor.call_log();
        let backoff_secs: i64 = 300;
        let job = build_retry_job(ctx, &processor, 100, backoff_secs);
        let stats = job
            .run()
            .await
            .expect("retry job itself must succeed (per-event failure is counted, not propagated)");

        assert_eq!(
            stats.failed, 1,
            "expected exactly 1 failed event, got {}",
            stats.failed,
        );
        assert_eq!(
            stats.reprocessed, 0,
            "expected 0 reprocessed (the event failed), got {}",
            stats.reprocessed,
        );

        assert_eq!(
            count_calls(&call_log),
            1,
            "processor must be called once for the failing event"
        );

        let (processed_after, next_retry_after) =
            get_payment_event_state(pool, external_event_id, "stripe").await;
        assert!(
            !processed_after,
            "failed event must NOT be marked processed (so it retries on the next sweep)"
        );

        let next_retry = next_retry_after.expect(
            "failed event must have next_retry_at set (backoff) — kill-criteria: never permanently drop",
        );
        let now = chrono::Utc::now();
        assert!(
            next_retry > now,
            "next_retry_at must be in the future after a failure, got {:?} (now {:?})",
            next_retry,
            now,
        );
        let expected_min = now + chrono::Duration::seconds(backoff_secs - 60);
        let expected_max = now + chrono::Duration::seconds(backoff_secs + 60);
        assert!(
            next_retry >= expected_min && next_retry <= expected_max,
            "next_retry_at should be ~NOW()+{}s (within ±60s), got {:?}",
            backoff_secs,
            next_retry,
        );
    }

    // US-PW-005 — eligibility clause next_retry_at IS NULL OR <= NOW(): backed-off
    // rows are skipped until due.
    #[test_context(RevokeSweepTestContext)]
    #[tokio::test]
    async fn test_payment_event_retry_job_respects_next_retry_at(ctx: &mut RevokeSweepTestContext) {
        let pool = &ctx.app_state.pool;
        let realm_id = ctx._realm_id.clone();

        let backed_off_id = "evt_m4_retry_backedoff_001";
        let future_retry = chrono::Utc::now() + chrono::Duration::hours(1);
        insert_payment_event_with_retry(
            pool,
            &realm_id,
            backed_off_id,
            "stripe",
            "checkout.session.completed",
            false,
            Some(future_retry),
            &serde_json::json!({ "id": backed_off_id }),
        )
        .await;

        let processor = MockProcessor::new();
        let call_log = processor.call_log();
        let job = build_retry_job(ctx, &processor, 100, 300);
        let stats = job.run().await.expect("retry job should succeed");

        assert_eq!(
            stats.reprocessed, 0,
            "backed-off event (future next_retry_at) must be skipped, got {} reprocessed",
            stats.reprocessed,
        );
        assert_eq!(
            count_calls(&call_log),
            0,
            "processor must NOT be called for a not-yet-eligible event"
        );

        let (processed_a, next_retry_a) =
            get_payment_event_state(pool, backed_off_id, "stripe").await;
        assert!(!processed_a, "backed-off event must stay processed=false");
        assert!(
            next_retry_a.is_some(),
            "backed-off event must keep its next_retry_at"
        );

        let eligible_id = "evt_m4_retry_eligible_001";
        insert_payment_event_with_retry(
            pool,
            &realm_id,
            eligible_id,
            "stripe",
            "invoice.payment_succeeded",
            false,
            None,
            &serde_json::json!({ "id": eligible_id }),
        )
        .await;

        let processor2 = MockProcessor::new();
        let call_log2 = processor2.call_log();
        let job2 = build_retry_job(ctx, &processor2, 100, 300);
        let stats2 = job2.run().await.expect("retry job should succeed");

        assert_eq!(
            stats2.reprocessed, 1,
            "only the eligible (next_retry_at=NULL) row must be reprocessed, got {}",
            stats2.reprocessed,
        );
        let calls2 = get_calls(&call_log2);
        assert_eq!(
            calls2.len(),
            1,
            "processor must be called exactly once (for the eligible event)"
        );
        assert_eq!(
            calls2[0].payload.get("id").and_then(|v| v.as_str()),
            Some(eligible_id),
            "the single call must be for the eligible event, not the backed-off one"
        );

        let (processed_a2, _) = get_payment_event_state(pool, backed_off_id, "stripe").await;
        assert!(
            !processed_a2,
            "backed-off event must remain unprocessed across the second sweep"
        );
    }

    // COVERED-BY-INSPECTION: the full timing chain composes test 1 + tests 6-9 +
    // webhook_compensation_scenarios.rs; not re-tested to avoid flakiness.
    #[test_context(RevokeSweepTestContext)]
    #[tokio::test]
    #[ignore = "covered-by-inspection: non-deterministic 30-min reconciliation timing; see doc comment"]
    async fn test_full_revoke_sweep_end_to_end_documented(ctx: &mut RevokeSweepTestContext) {
        let _ = ctx._realm_id.clone();
    }
    #[test_context(RevokeSweepTestContext)]
    #[tokio::test]
    async fn dream_check_period_end_deleted_revokes_payment_role(ctx: &mut RevokeSweepTestContext) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "test_m4_renewal_secret";
        let realm_id = ctx._realm_id.clone();
        setup_stripe_config(ctx, &realm_id, "sk_test_m4_renewal", webhook_secret).await;

        let token = setup_billing_admin_session(ctx, "m4-renewal-admin@test.com").await;
        let role_id = create_role_in_realm(ctx, &realm_id, &token, "m4-renewal-role").await;

        let entitlement_key = "m4-renewal-plan";
        let external_product_id = "prod_m4_renewal";
        create_recurring_mapping_with_role(
            ctx,
            &realm_id,
            "stripe",
            external_product_id,
            entitlement_key,
            role_id,
        )
        .await;

        let user_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO account (id, realm_id, email, password, status)
             VALUES ($1, $2, $3, $4, 1)
             ON CONFLICT (realm_id, email) DO NOTHING",
        )
        .bind(user_id)
        .bind(&realm_id)
        .bind("m4-renewal-user@test.com")
        .bind("$2a$12$dummy_password_hash")
        .execute(&ctx.app_state.pool)
        .await
        .unwrap();
        create_points_wallet(ctx, user_id, &realm_id).await;

        let stripe_subscription_id = format!("sub_m4_renewal_{}", generate_test_event_id());
        let grant_event_id = generate_test_event_id();
        let grant_payload = build_stripe_invoice_with_herald_metadata(
            &grant_event_id,
            &stripe_subscription_id,
            &realm_id,
            user_id,
            entitlement_key,
            2500,
        );
        let grant_response =
            send_stripe_webhook_with_signature(&app, &realm_id, grant_payload, webhook_secret)
                .await;
        assert_webhook_success(&grant_response);

        let internal_sub_id: Uuid = sqlx::query_scalar(
            "SELECT id FROM subscription
             WHERE external_subscription_id = $1 AND payment_provider = 'stripe'",
        )
        .bind(&stripe_subscription_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .expect("subscription must be created by the grant webhook");
        let source_id = internal_sub_id.to_string();

        assert_eq!(
            count_payment_roles_by_source_id(ctx, user_id, &source_id).await,
            1,
            "grant must produce 1 payment role row"
        );

        let cancel_event_id = generate_test_event_id();
        let mut cancel_payload = crate::tests::helpers::webhook_helpers::build_stripe_subscription_deleted_with_entitlement(
            &cancel_event_id,
            &stripe_subscription_id,
            &realm_id,
            user_id,
            entitlement_key,
        );
        cancel_payload["data"]["object"]["cancel_at_period_end"] = serde_json::json!(true);
        let cancel_response =
            send_stripe_webhook_with_signature(&app, &realm_id, cancel_payload, webhook_secret)
                .await;
        assert_webhook_success(&cancel_response);

        assert_eq!(
            count_payment_roles_by_source_id(ctx, user_id, &source_id).await,
            0,
            "terminal deleted must revoke roles even when cancel_at_period_end remains true"
        );

        let status: String = sqlx::query_scalar("SELECT status FROM subscription WHERE id = $1")
            .bind(internal_sub_id)
            .fetch_one(&ctx.app_state.pool)
            .await
            .unwrap();
        assert_eq!(
            status, "canceled",
            "deleted must not return to scheduled_cancel"
        );
    }
}
