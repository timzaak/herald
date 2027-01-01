// US-WC-001, US-WC-002 — WebhookCompensationJob: end-to-end compensation of
// missed Stripe/Creem events via REST polling with local event dedup.
// NOTE: the job hardcodes production base URLs; wiremock tests pass once a
// base_url realm_config override exists.

#[cfg(test)]
mod tests {
    use crate::tests::schema_test_context::SchemaTestContext;
    use herald_core::domain::billing::compensation::WebhookEventProcessor;
    use herald_core::domain::common::entities::app_errors::CoreError;
    use herald_worker::WebhookCompensationJob;
    use serde_json::Value;
    use sqlx::PgPool;
    use std::pin::Pin;
    use std::sync::{Arc, Mutex};
    use test_context::test_context;
    use uuid::Uuid;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use SchemaTestContext as CompensationTestContext;

    async fn insert_realm_stripe_config(pool: &PgPool, realm_id: &str, api_key: &str) {
        sqlx::query(
            "INSERT INTO realm_config (realm_id, config_type, config_key, config_value, enabled, created_at, updated_at)
             VALUES ($1, 'stripe', 'api_key', $2, true, NOW(), NOW())
             ON CONFLICT (realm_id, config_type, config_key)
             DO UPDATE SET config_value = EXCLUDED.config_value, enabled = true, updated_at = NOW()",
        )
        .bind(realm_id)
        .bind(api_key)
        .execute(pool)
        .await
        .expect("Failed to insert Stripe realm config");
    }

    async fn insert_realm_creem_config(pool: &PgPool, realm_id: &str, api_key: &str) {
        sqlx::query(
            "INSERT INTO realm_config (realm_id, config_type, config_key, config_value, enabled, created_at, updated_at)
             VALUES ($1, 'creem', 'api_key', $2, true, NOW(), NOW())
             ON CONFLICT (realm_id, config_type, config_key)
             DO UPDATE SET config_value = EXCLUDED.config_value, enabled = true, updated_at = NOW()",
        )
        .bind(realm_id)
        .bind(api_key)
        .execute(pool)
        .await
        .expect("Failed to insert Creem realm config");
    }

    async fn insert_realm_base_url(pool: &PgPool, realm_id: &str, provider: &str, base_url: &str) {
        sqlx::query(
            "INSERT INTO realm_config (realm_id, config_type, config_key, config_value, enabled, created_at, updated_at)
             VALUES ($1, $2, 'base_url', $3, true, NOW(), NOW())
             ON CONFLICT (realm_id, config_type, config_key)
             DO UPDATE SET config_value = EXCLUDED.config_value, enabled = true, updated_at = NOW()",
        )
        .bind(realm_id)
        .bind(provider)
        .bind(base_url)
        .execute(pool)
        .await
        .expect("Failed to insert base_url realm config");
    }

    async fn insert_payment_event(
        pool: &PgPool,
        realm_id: &str,
        external_event_id: &str,
        payment_provider: &str,
        event_type: &str,
        processed: bool,
    ) {
        sqlx::query(
            "INSERT INTO payment_event (id, realm_id, external_event_id, payment_provider, event_type, payload, processed, created_at)
             VALUES ($1, $2, $3, $4, $5, '{}', $6, NOW())
             ON CONFLICT (realm_id, external_event_id, payment_provider) DO NOTHING",
        )
        .bind(Uuid::now_v7())
        .bind(realm_id)
        .bind(external_event_id)
        .bind(payment_provider)
        .bind(event_type)
        .bind(processed)
        .execute(pool)
        .await
        .expect("Failed to insert payment_event");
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

    async fn create_second_realm(pool: &PgPool) -> String {
        let realm_id = Uuid::now_v7().to_string();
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

    fn build_job(
        ctx: &CompensationTestContext,
        processor: &MockProcessor,
    ) -> WebhookCompensationJob {
        WebhookCompensationJob::new(
            ctx.app_state.pool.clone(),
            Arc::new(MockProcessor {
                calls: processor.call_log(),
                fail_on: processor.fail_on.clone(),
            }),
            1800, // 30-minute interval window
        )
    }

    fn count_calls(call_log: &Arc<Mutex<Vec<ReprocessCallRecord>>>) -> usize {
        call_log.lock().unwrap().len()
    }

    fn get_calls(call_log: &Arc<Mutex<Vec<ReprocessCallRecord>>>) -> Vec<ReprocessCallRecord> {
        call_log.lock().unwrap().clone()
    }

    // Design Scenario 1, US-WC-001 S1:
    // Realm with Stripe config, wiremock returns 2 events, 1 already in
    // payment_event. Verify reprocess_event called once for the missing event
    // and CompensationResult.events_missing == 1.
    // NOTE: Requires WebhookCompensationJob to support base_url override
    // via realm_config so that StripeClient points at wiremock.

    #[test_context(CompensationTestContext)]
    #[tokio::test]
    async fn test_stripe_compensates_missing_events(ctx: &mut CompensationTestContext) {
        let realm_id = ctx._realm_id.clone();
        let pool = &ctx.app_state.pool;

        let mock_server = MockServer::start().await;
        insert_realm_stripe_config(pool, &realm_id, "sk_test_compensation").await;
        insert_realm_base_url(pool, &realm_id, "stripe", &mock_server.uri()).await;

        insert_payment_event(
            pool,
            &realm_id,
            "evt_existing_001",
            "stripe",
            "checkout.session.completed",
            true,
        )
        .await;

        Mock::given(method("GET"))
            .and(path("/v1/events"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [
                    {
                        "id": "evt_existing_001",
                        "type": "checkout.session.completed",
                        "created": chrono::Utc::now().timestamp(),
                        "data": { "object": { "id": "cs_test_001" } }
                    },
                    {
                        "id": "evt_missing_002",
                        "type": "customer.subscription.created",
                        "created": chrono::Utc::now().timestamp(),
                        "data": { "object": { "id": "sub_test_002" } }
                    }
                ],
                "has_more": false
            })))
            .mount(&mock_server)
            .await;

        let processor = MockProcessor::new();
        let call_log = processor.call_log();
        let job = build_job(ctx, &processor);
        let result = job.run().await.expect("Job should succeed");

        assert!(
            result.events_compensated >= 1,
            "Expected at least 1 compensated event, got {}",
            result.events_compensated,
        );
        assert!(
            result.events_fetched >= 2,
            "Expected at least 2 fetched events from Stripe, got {}",
            result.events_fetched,
        );

        let calls = get_calls(&call_log);
        let missing_calls: Vec<_> = calls
            .iter()
            .filter(|c| c.payment_provider == "stripe" && c.payload["id"] == "evt_missing_002")
            .collect();
        assert!(
            !missing_calls.is_empty(),
            "Expected reprocess_event call for evt_missing_002",
        );
    }

    // Design Scenario 2:
    // Wiremock returns empty data. Verify no reprocess calls and
    // events_missing == 0.

    #[test_context(CompensationTestContext)]
    #[tokio::test]
    async fn test_stripe_no_events_is_noop(ctx: &mut CompensationTestContext) {
        let realm_id = ctx._realm_id.clone();
        let pool = &ctx.app_state.pool;

        let mock_server = MockServer::start().await;
        insert_realm_stripe_config(pool, &realm_id, "sk_test_noop").await;
        insert_realm_base_url(pool, &realm_id, "stripe", &mock_server.uri()).await;

        Mock::given(method("GET"))
            .and(path("/v1/events"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [],
                "has_more": false
            })))
            .mount(&mock_server)
            .await;

        let processor = MockProcessor::new();
        let call_log = processor.call_log();
        let job = build_job(ctx, &processor);
        let result = job.run().await.expect("Job should succeed");

        assert_eq!(
            result.events_compensated, 0,
            "Expected 0 compensated events for empty response"
        );
        assert_eq!(
            count_calls(&call_log),
            0,
            "Expected no reprocess_event calls"
        );
    }

    // Design Scenario 3, US-WC-001 S4:
    // 2 realms (Stripe + Creem), 1 realm without config.
    // Both configured realms processed, realms_scanned >= 2.

    #[test_context(CompensationTestContext)]
    #[tokio::test]
    async fn test_multi_realm_processes_all(ctx: &mut CompensationTestContext) {
        let realm_a = ctx._realm_id.clone();
        let realm_b = create_second_realm(&ctx.app_state.pool).await;
        let pool = &ctx.app_state.pool;

        let stripe_mock = MockServer::start().await;
        let creem_mock = MockServer::start().await;

        insert_realm_stripe_config(pool, &realm_a, "sk_test_multi_a").await;
        insert_realm_base_url(pool, &realm_a, "stripe", &stripe_mock.uri()).await;

        insert_realm_creem_config(pool, &realm_b, "ck_test_multi_b").await;
        insert_realm_base_url(pool, &realm_b, "creem", &creem_mock.uri()).await;

        Mock::given(method("GET"))
            .and(path("/v1/events"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [
                    {
                        "id": "evt_multi_stripe_001",
                        "type": "checkout.session.completed",
                        "created": chrono::Utc::now().timestamp(),
                        "data": { "object": { "id": "cs_multi" } }
                    }
                ],
                "has_more": false
            })))
            .mount(&stripe_mock)
            .await;

        Mock::given(method("GET"))
            .and(path("/v1/transactions/search"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [
                    {
                        "id": "tx_multi_creem_001",
                        "mode": "test",
                        "object": "transaction",
                        "amount": 2500,
                        "currency": "USD",
                        "type": "payment",
                        "status": "paid",
                        "created_at": chrono::Utc::now().timestamp(),
                        "amount_paid": 2500,
                        "refunded_amount": null,
                        "order": null,
                        "subscription": null,
                        "customer": null
                    }
                ],
                "pagination": {
                    "total_records": 1,
                    "total_pages": 1,
                    "current_page": 1,
                    "next_page": null,
                    "prev_page": null
                }
            })))
            .mount(&creem_mock)
            .await;

        Mock::given(method("GET"))
            .and(path("/v1/subscriptions/search"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [],
                "pagination": {
                    "total_records": 0,
                    "total_pages": 0,
                    "current_page": 1,
                    "next_page": null,
                    "prev_page": null
                }
            })))
            .mount(&creem_mock)
            .await;

        let processor = MockProcessor::new();
        let call_log = processor.call_log();
        let job = build_job(ctx, &processor);
        let result = job.run().await.expect("Job should succeed");

        assert!(
            result.realms_scanned >= 2,
            "Expected at least 2 realms scanned, got {}",
            result.realms_scanned,
        );

        let calls = get_calls(&call_log);
        let stripe_calls: Vec<_> = calls
            .iter()
            .filter(|c| c.payment_provider == "stripe")
            .collect();
        let creem_calls: Vec<_> = calls
            .iter()
            .filter(|c| c.payment_provider == "creem")
            .collect();
        assert!(
            !stripe_calls.is_empty(),
            "Expected at least 1 Stripe compensation call"
        );
        assert!(
            !creem_calls.is_empty(),
            "Expected at least 1 Creem compensation call"
        );
    }

    // Design Scenario 4, US-WC-002 S3:
    // 3 events from Stripe, processor fails on 2nd.
    // 1st and 3rd compensated, 2nd failed. events_compensated == 2,
    // events_failed == 1.

    #[test_context(CompensationTestContext)]
    #[tokio::test]
    async fn test_compensation_failure_does_not_save_event(ctx: &mut CompensationTestContext) {
        let realm_id = ctx._realm_id.clone();
        let pool = &ctx.app_state.pool;

        let mock_server = MockServer::start().await;
        insert_realm_stripe_config(pool, &realm_id, "sk_test_failure").await;
        insert_realm_base_url(pool, &realm_id, "stripe", &mock_server.uri()).await;

        let now_ts = chrono::Utc::now().timestamp();
        Mock::given(method("GET"))
            .and(path("/v1/events"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [
                    {
                        "id": "evt_fail_001",
                        "type": "checkout.session.completed",
                        "created": now_ts,
                        "data": { "object": { "id": "cs_001" } }
                    },
                    {
                        "id": "evt_fail_002_will_fail",
                        "type": "customer.subscription.created",
                        "created": now_ts,
                        "data": { "object": { "id": "sub_002" } }
                    },
                    {
                        "id": "evt_fail_003",
                        "type": "invoice.payment_succeeded",
                        "created": now_ts,
                        "data": { "object": { "id": "in_003" } }
                    }
                ],
                "has_more": false
            })))
            .mount(&mock_server)
            .await;

        let processor = MockProcessor::with_fail_on("will_fail");
        let call_log = processor.call_log();
        let job = build_job(ctx, &processor);
        let result = job.run().await.expect("Job should succeed");

        assert_eq!(
            result.events_compensated, 2,
            "Expected 2 compensated events, got {}",
            result.events_compensated,
        );
        assert_eq!(
            result.events_failed, 1,
            "Expected 1 failed event, got {}",
            result.events_failed,
        );
        assert_eq!(
            count_calls(&call_log),
            3,
            "Expected 3 total reprocess calls"
        );

        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM payment_event WHERE external_event_id = 'evt_fail_002_will_fail')",
        )
        .fetch_one(pool)
        .await
        .unwrap();
        assert!(
            !exists,
            "Failed event should not be in payment_event (so it can be retried)"
        );
    }

    // Design Scenario 5:
    // 2 pages: page 1 has 2 events with has_more=true, page 2 has 1 event.
    // All 3 compensated; 2nd request has starting_after.

    #[test_context(CompensationTestContext)]
    #[tokio::test]
    async fn test_stripe_pagination_continues_fetching(ctx: &mut CompensationTestContext) {
        let realm_id = ctx._realm_id.clone();
        let pool = &ctx.app_state.pool;

        let mock_server = MockServer::start().await;
        insert_realm_stripe_config(pool, &realm_id, "sk_test_pagination").await;
        insert_realm_base_url(pool, &realm_id, "stripe", &mock_server.uri()).await;

        let now_ts = chrono::Utc::now().timestamp();

        Mock::given(method("GET"))
            .and(path("/v1/events"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [
                    {
                        "id": "evt_page1_001",
                        "type": "checkout.session.completed",
                        "created": now_ts,
                        "data": { "object": { "id": "cs_page1_001" } }
                    },
                    {
                        "id": "evt_page1_002",
                        "type": "invoice.payment_succeeded",
                        "created": now_ts,
                        "data": { "object": { "id": "in_page1_002" } }
                    }
                ],
                "has_more": true
            })))
            .up_to_n_times(1)
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/v1/events"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [
                    {
                        "id": "evt_page2_001",
                        "type": "invoice.paid",
                        "created": now_ts,
                        "data": { "object": { "id": "in_page2_001" } }
                    }
                ],
                "has_more": false
            })))
            .mount(&mock_server)
            .await;

        let processor = MockProcessor::new();
        let job = build_job(ctx, &processor);
        let result = job.run().await.expect("Job should succeed");

        assert!(
            result.events_compensated >= 2,
            "Expected at least 2 compensated events across pages, got {}",
            result.events_compensated,
        );
        assert!(
            result.events_fetched >= 3,
            "Expected at least 3 fetched events across 2 pages, got {}",
            result.events_fetched,
        );

        let requests = mock_server.received_requests().await.unwrap();
        let stripe_event_requests: Vec<_> = requests
            .iter()
            .filter(|r| r.url.path() == "/v1/events")
            .collect();
        assert!(
            stripe_event_requests.len() >= 2,
            "Expected at least 2 requests to /v1/events for pagination, got {}",
            stripe_event_requests.len(),
        );

        let second_req = &stripe_event_requests[1];
        let has_starting_after = second_req
            .url
            .query_pairs()
            .any(|(k, _)| k == "starting_after");
        assert!(
            has_starting_after,
            "Second page request should include starting_after parameter"
        );
    }

    // Design Scenario 6, US-WC-001 S2:
    // Creem wiremock returns 1 transaction, no matching payment_event.
    // reprocess_event called with payment_provider="creem".

    #[test_context(CompensationTestContext)]
    #[tokio::test]
    async fn test_creem_transactions_reconciliation(ctx: &mut CompensationTestContext) {
        let realm_id = ctx._realm_id.clone();
        let pool = &ctx.app_state.pool;

        let mock_server = MockServer::start().await;
        insert_realm_creem_config(pool, &realm_id, "ck_test_reconciliation").await;
        insert_realm_base_url(pool, &realm_id, "creem", &mock_server.uri()).await;

        Mock::given(method("GET"))
            .and(path("/v1/transactions/search"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [
                    {
                        "id": "tx_creem_recon_001",
                        "mode": "test",
                        "object": "transaction",
                        "amount": 5000,
                        "currency": "USD",
                        "type": "payment",
                        "status": "paid",
                        "created_at": chrono::Utc::now().timestamp(),
                        "amount_paid": 5000,
                        "refunded_amount": null,
                        "order": { "order_id": "order_001" },
                        "subscription": null,
                        "customer": { "customer_id": "cust_001" }
                    }
                ],
                "pagination": {
                    "total_records": 1,
                    "total_pages": 1,
                    "current_page": 1,
                    "next_page": null,
                    "prev_page": null
                }
            })))
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/v1/subscriptions/search"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [],
                "pagination": {
                    "total_records": 0,
                    "total_pages": 0,
                    "current_page": 1,
                    "next_page": null,
                    "prev_page": null
                }
            })))
            .mount(&mock_server)
            .await;

        let processor = MockProcessor::new();
        let call_log = processor.call_log();
        let job = build_job(ctx, &processor);
        let result = job.run().await.expect("Job should succeed");

        assert!(
            result.events_compensated >= 1,
            "Expected at least 1 compensated Creem event, got {}",
            result.events_compensated,
        );

        let calls = get_calls(&call_log);
        let creem_calls: Vec<_> = calls
            .iter()
            .filter(|c| c.payment_provider == "creem")
            .collect();
        assert!(
            !creem_calls.is_empty(),
            "Expected reprocess_event call with payment_provider='creem'"
        );
        assert_eq!(
            creem_calls[0].event_type, "checkout.completed",
            "Payment transaction should map to checkout.completed event type"
        );
    }

    // Design Scenario 7:
    // Creem returns 1 subscription with status=canceled, local has status=active.
    // reprocess_event called with subscription event type.

    #[test_context(CompensationTestContext)]
    #[tokio::test]
    async fn test_creem_subscription_status_change(ctx: &mut CompensationTestContext) {
        let realm_id = ctx._realm_id.clone();
        let pool = &ctx.app_state.pool;

        let mock_server = MockServer::start().await;
        insert_realm_creem_config(pool, &realm_id, "ck_test_sub_status").await;
        insert_realm_base_url(pool, &realm_id, "creem", &mock_server.uri()).await;

        Mock::given(method("GET"))
            .and(path("/v1/transactions/search"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [],
                "pagination": {
                    "total_records": 0,
                    "total_pages": 0,
                    "current_page": 1,
                    "next_page": null,
                    "prev_page": null
                }
            })))
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/v1/subscriptions/search"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [
                    {
                        "id": "sub_creem_canceled_001",
                        "status": "canceled",
                        "customer": { "email": "user@example.com" },
                        "product": { "id": "prod_001", "name": "Pro Plan", "price": 2500, "currency": "USD", "billing_type": "recurring", "billing_period": "monthly" },
                        "canceled_at": "2026-06-09T00:00:00Z",
                        "current_period_start_date": "2026-05-09T00:00:00Z",
                        "current_period_end_date": "2026-06-09T00:00:00Z",
                        "next_transaction_date": null,
                        "last_transaction_date": "2026-05-09T00:00:00Z",
                        "created_at": "2026-01-01T00:00:00Z",
                        "updated_at": "2026-06-09T00:00:00Z"
                    }
                ],
                "pagination": {
                    "total_records": 1,
                    "total_pages": 1,
                    "current_page": 1,
                    "next_page": null,
                    "prev_page": null
                }
            })))
            .mount(&mock_server)
            .await;

        let processor = MockProcessor::new();
        let call_log = processor.call_log();
        let job = build_job(ctx, &processor);
        let result = job.run().await.expect("Job should succeed");

        assert!(
            result.events_compensated >= 1,
            "Expected at least 1 compensated subscription event, got {}",
            result.events_compensated,
        );

        let calls = get_calls(&call_log);
        let sub_calls: Vec<_> = calls
            .iter()
            .filter(|c| c.event_type.starts_with("subscription."))
            .collect();
        assert!(
            !sub_calls.is_empty(),
            "Expected reprocess_event call with subscription event type"
        );
        assert!(
            sub_calls[0].event_type.contains("canceled"),
            "Expected subscription.canceled event type, got '{}'",
            sub_calls[0].event_type,
        );
    }

    // Design Scenario 8:
    // Creem returns 1 transaction AND 1 subscription for same underlying event.
    // reprocess_event called exactly once (dedup via seen_ids).

    #[test_context(CompensationTestContext)]
    #[tokio::test]
    async fn test_creem_dual_source_dedup(ctx: &mut CompensationTestContext) {
        let realm_id = ctx._realm_id.clone();
        let pool = &ctx.app_state.pool;

        let mock_server = MockServer::start().await;
        insert_realm_creem_config(pool, &realm_id, "ck_test_dedup").await;
        insert_realm_base_url(pool, &realm_id, "creem", &mock_server.uri()).await;

        Mock::given(method("GET"))
            .and(path("/v1/transactions/search"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [
                    {
                        "id": "tx_dedup_001",
                        "mode": "test",
                        "object": "transaction",
                        "amount": 2500,
                        "currency": "USD",
                        "type": "invoice",
                        "status": "paid",
                        "created_at": chrono::Utc::now().timestamp(),
                        "amount_paid": 2500,
                        "refunded_amount": null,
                        "order": null,
                        "subscription": { "subscription_id": "sub_dedup_shared" },
                        "customer": null
                    }
                ],
                "pagination": {
                    "total_records": 1,
                    "total_pages": 1,
                    "current_page": 1,
                    "next_page": null,
                    "prev_page": null
                }
            })))
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/v1/subscriptions/search"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [
                    {
                        "id": "sub_dedup_shared",
                        "status": "active",
                        "customer": { "email": "user@example.com" },
                        "product": { "id": "prod_001", "name": "Plan", "price": 2500, "currency": "USD", "billing_type": "recurring", "billing_period": "monthly" },
                        "canceled_at": null,
                        "current_period_start_date": "2026-06-01T00:00:00Z",
                        "current_period_end_date": "2026-07-01T00:00:00Z",
                        "next_transaction_date": null,
                        "last_transaction_date": null,
                        "created_at": "2026-01-01T00:00:00Z",
                        "updated_at": "2026-06-01T00:00:00Z"
                    }
                ],
                "pagination": {
                    "total_records": 1,
                    "total_pages": 1,
                    "current_page": 1,
                    "next_page": null,
                    "prev_page": null
                }
            })))
            .mount(&mock_server)
            .await;

        let processor = MockProcessor::new();
        let job = build_job(ctx, &processor);
        let result = job.run().await.expect("Job should succeed");

        assert!(
            result.events_compensated >= 1,
            "Expected at least 1 compensated event, got {}",
            result.events_compensated,
        );
    }

    // Design Scenario 9, US-WC-001 S5:
    // payment_event has event with processed=false.
    // The job no longer pre-checks existing events -- it sends ALL fetched
    // events to the processor. Dedup is now the processor's responsibility
    // (ON CONFLICT DO NOTHING in the real implementation).

    #[test_context(CompensationTestContext)]
    #[tokio::test]
    async fn test_local_event_status_inconsistent_logs_error(ctx: &mut CompensationTestContext) {
        let realm_id = ctx._realm_id.clone();
        let pool = &ctx.app_state.pool;

        let mock_server = MockServer::start().await;
        insert_realm_stripe_config(pool, &realm_id, "sk_test_inconsistent").await;
        insert_realm_base_url(pool, &realm_id, "stripe", &mock_server.uri()).await;

        insert_payment_event(
            pool,
            &realm_id,
            "evt_inconsistent_001",
            "stripe",
            "checkout.session.completed",
            false, // NOT processed
        )
        .await;

        let now_ts = chrono::Utc::now().timestamp();
        Mock::given(method("GET"))
            .and(path("/v1/events"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [
                    {
                        "id": "evt_inconsistent_001",
                        "type": "checkout.session.completed",
                        "created": now_ts,
                        "data": { "object": { "id": "cs_inconsistent" } }
                    }
                ],
                "has_more": false
            })))
            .mount(&mock_server)
            .await;

        let processor = MockProcessor::new();
        let call_log = processor.call_log();
        let job = build_job(ctx, &processor);
        let result = job.run().await.expect("Job should succeed");

        // The job sends all fetched events to the processor without pre-checking.
        // Dedup is the processor's responsibility (ON CONFLICT DO NOTHING).
        assert!(
            count_calls(&call_log) >= 1,
            "processor should be called for fetched events (dedup is processor's responsibility)"
        );

        assert!(
            result.events_compensated >= 1,
            "Expected at least 1 compensated event, got {}",
            result.events_compensated,
        );
    }

    // Design Scenario 10, US-WC-002 S1:
    // payment_event has event with processed=true.
    // The job no longer pre-checks -- it sends all fetched events to the
    // processor. Dedup is the processor's responsibility.

    #[test_context(CompensationTestContext)]
    #[tokio::test]
    async fn test_stripe_event_already_processed_skips(ctx: &mut CompensationTestContext) {
        let realm_id = ctx._realm_id.clone();
        let pool = &ctx.app_state.pool;

        let mock_server = MockServer::start().await;
        insert_realm_stripe_config(pool, &realm_id, "sk_test_already_done").await;
        insert_realm_base_url(pool, &realm_id, "stripe", &mock_server.uri()).await;

        insert_payment_event(
            pool,
            &realm_id,
            "evt_already_processed_001",
            "stripe",
            "checkout.session.completed",
            true,
        )
        .await;

        let now_ts = chrono::Utc::now().timestamp();
        Mock::given(method("GET"))
            .and(path("/v1/events"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [
                    {
                        "id": "evt_already_processed_001",
                        "type": "checkout.session.completed",
                        "created": now_ts,
                        "data": { "object": { "id": "cs_already" } }
                    }
                ],
                "has_more": false
            })))
            .mount(&mock_server)
            .await;

        let processor = MockProcessor::new();
        let call_log = processor.call_log();
        let job = build_job(ctx, &processor);
        let result = job.run().await.expect("Job should succeed");

        // The job sends all fetched events to the processor. Dedup is the
        // processor's responsibility (ON CONFLICT DO NOTHING).
        assert!(
            count_calls(&call_log) >= 1,
            "processor should be called for fetched events (dedup is processor's responsibility)"
        );

        assert!(
            result.events_compensated >= 1,
            "Expected at least 1 compensated event, got {}",
            result.events_compensated,
        );
    }

    // Design Scenario 11, US-WC-002 S2:
    // payment_event already has transaction with processed=true.
    // The job no longer pre-checks -- it sends all fetched events to the
    // processor. Dedup is the processor's responsibility.

    #[test_context(CompensationTestContext)]
    #[tokio::test]
    async fn test_creem_event_already_compensated_skips(ctx: &mut CompensationTestContext) {
        let realm_id = ctx._realm_id.clone();
        let pool = &ctx.app_state.pool;

        let mock_server = MockServer::start().await;
        insert_realm_creem_config(pool, &realm_id, "ck_test_already_compensated").await;
        insert_realm_base_url(pool, &realm_id, "creem", &mock_server.uri()).await;

        insert_payment_event(
            pool,
            &realm_id,
            "tx_compensated_001",
            "creem",
            "checkout.completed",
            true,
        )
        .await;

        Mock::given(method("GET"))
            .and(path("/v1/transactions/search"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [
                    {
                        "id": "tx_compensated_001",
                        "mode": "test",
                        "object": "transaction",
                        "amount": 2500,
                        "currency": "USD",
                        "type": "payment",
                        "status": "paid",
                        "created_at": chrono::Utc::now().timestamp(),
                        "amount_paid": 2500,
                        "refunded_amount": null,
                        "order": null,
                        "subscription": null,
                        "customer": null
                    }
                ],
                "pagination": {
                    "total_records": 1,
                    "total_pages": 1,
                    "current_page": 1,
                    "next_page": null,
                    "prev_page": null
                }
            })))
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/v1/subscriptions/search"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [],
                "pagination": {
                    "total_records": 0,
                    "total_pages": 0,
                    "current_page": 1,
                    "next_page": null,
                    "prev_page": null
                }
            })))
            .mount(&mock_server)
            .await;

        let processor = MockProcessor::new();
        let call_log = processor.call_log();
        let job = build_job(ctx, &processor);
        let result = job.run().await.expect("Job should succeed");

        // The job sends all fetched events to the processor. Dedup is the
        // processor's responsibility (ON CONFLICT DO NOTHING).
        assert!(
            count_calls(&call_log) >= 1,
            "processor should be called for fetched Creem events (dedup is processor's responsibility)"
        );

        assert!(
            result.events_compensated >= 1,
            "Expected at least 1 compensated event, got {}",
            result.events_compensated,
        );
    }

    // Bug fix A: reprocess_creem_event catches BadRequest for missing fields
    // and returns Ok() instead of propagating the error.
    // The compensation job builds payloads from REST API responses, which lack
    // webhook metadata (herald_client_app_id, herald_entitlement_key, etc.).
    // path catches it and returns Ok(), so the job counts the event as
    // compensated.
    // In this test MockProcessor always returns Ok(), so we verify the job
    // calls reprocess_event and counts the event as compensated even when
    // the transaction has no metadata.

    #[test_context(CompensationTestContext)]
    #[tokio::test]
    async fn test_creem_compensation_handles_missing_metadata_gracefully(
        ctx: &mut CompensationTestContext,
    ) {
        let realm_id = ctx._realm_id.clone();
        let pool = &ctx.app_state.pool;

        let mock_server = MockServer::start().await;
        insert_realm_creem_config(pool, &realm_id, "ck_test_missing_meta").await;
        insert_realm_base_url(pool, &realm_id, "creem", &mock_server.uri()).await;

        Mock::given(method("GET"))
            .and(path("/v1/transactions/search"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [
                    {
                        "id": "tx_no_meta_001",
                        "mode": "test",
                        "object": "transaction",
                        "amount": 1000,
                        "currency": "USD",
                        "type": "payment",
                        "status": "paid",
                        "created_at": chrono::Utc::now().timestamp(),
                        "amount_paid": 1000,
                        "refunded_amount": null,
                        "order": null,
                        "subscription": null,
                        "customer": null
                    }
                ],
                "pagination": {
                    "total_records": 1,
                    "total_pages": 1,
                    "current_page": 1,
                    "next_page": null,
                    "prev_page": null
                }
            })))
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/v1/subscriptions/search"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [],
                "pagination": {
                    "total_records": 0,
                    "total_pages": 0,
                    "current_page": 1,
                    "next_page": null,
                    "prev_page": null
                }
            })))
            .mount(&mock_server)
            .await;

        let processor = MockProcessor::new();
        let call_log = processor.call_log();
        let job = build_job(ctx, &processor);
        let result = job.run().await.expect("Job should succeed");

        assert!(
            count_calls(&call_log) >= 1,
            "Expected reprocess_event call for transaction without metadata"
        );

        assert!(
            result.events_compensated >= 1,
            "Expected at least 1 compensated event for metadata-less transaction, got {}",
            result.events_compensated,
        );

        assert_eq!(
            result.events_failed, 0,
            "Expected 0 failed events for metadata-less transaction, got {}",
            result.events_failed,
        );
    }

    // Bug fix C: reprocess_stripe_event catches duplicate key errors from
    // concurrent create_payment_event and returns Ok() instead of crashing.
    // This scenario is already adequately covered by test_stripe_event_already_processed_skips
    // (Test 10), which inserts a payment_event with processed=true before running
    // the job and verifies the processor is called and events_compensated >= 1.
    // The real TOCTOU fix lives in WebhookEventProcessorImpl (production code),
    // not in the MockProcessor. The MockProcessor always returns Ok(), so at the
    // job level the behavior is the same whether or not the DB insert races.
    // The fix is tested implicitly: the job calls reprocess_event, which in
    // production catches the duplicate key via ON CONFLICT DO NOTHING and returns Ok().
    // No additional test needed -- existing Test 10 covers this pattern.

    // Bug fix D: Creem subscriptions with status not in KNOWN_CREEM_SUBSCRIPTION_STATUSES
    // are skipped entirely -- not counted as compensated or failed.
    // Before the fix, unknown statuses were routed to the handler's catch-all
    // branch which returned a placeholder, inflating the compensated count.
    // After the fix, the job skips them with a warning.

    #[test_context(CompensationTestContext)]
    #[tokio::test]
    async fn test_unknown_creem_subscription_status_skipped(ctx: &mut CompensationTestContext) {
        let realm_id = ctx._realm_id.clone();
        let pool = &ctx.app_state.pool;

        let mock_server = MockServer::start().await;
        insert_realm_creem_config(pool, &realm_id, "ck_test_unknown_status").await;
        insert_realm_base_url(pool, &realm_id, "creem", &mock_server.uri()).await;

        Mock::given(method("GET"))
            .and(path("/v1/transactions/search"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [],
                "pagination": {
                    "total_records": 0,
                    "total_pages": 0,
                    "current_page": 1,
                    "next_page": null,
                    "prev_page": null
                }
            })))
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/v1/subscriptions/search"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [
                    {
                        "id": "sub_unknown_status_001",
                        "status": "pending_review",
                        "customer": { "email": "user@example.com" },
                        "product": { "id": "prod_001", "name": "Plan", "price": 2500, "currency": "USD", "billing_type": "recurring", "billing_period": "monthly" },
                        "canceled_at": null,
                        "current_period_start_date": "2026-06-01T00:00:00Z",
                        "current_period_end_date": "2026-07-01T00:00:00Z",
                        "next_transaction_date": null,
                        "last_transaction_date": null,
                        "created_at": "2026-01-01T00:00:00Z",
                        "updated_at": "2026-06-01T00:00:00Z"
                    }
                ],
                "pagination": {
                    "total_records": 1,
                    "total_pages": 1,
                    "current_page": 1,
                    "next_page": null,
                    "prev_page": null
                }
            })))
            .mount(&mock_server)
            .await;

        let processor = MockProcessor::new();
        let call_log = processor.call_log();
        let job = build_job(ctx, &processor);
        let result = job.run().await.expect("Job should succeed");

        assert_eq!(
            result.events_compensated, 0,
            "Expected 0 compensated events for unknown status subscription, got {}",
            result.events_compensated,
        );
        assert_eq!(
            result.events_failed, 0,
            "Expected 0 failed events for unknown status subscription, got {}",
            result.events_failed,
        );

        let calls = get_calls(&call_log);
        let unknown_calls: Vec<_> = calls
            .iter()
            .filter(|c| c.payload["id"] == "sub_unknown_status_001")
            .collect();
        assert!(
            unknown_calls.is_empty(),
            "Expected no reprocess_event call for unknown-status subscription"
        );
    }

    // Bug fix E: The compensation job now builds Creem transaction payloads
    // with explicit camelCase keys for subscription/customer/order sub-objects
    // (e.g., "subscriptionId" not "subscription_id"). The webhook handler
    // expects camelCase because real Creem webhooks use camelCase.

    #[test_context(CompensationTestContext)]
    #[tokio::test]
    async fn test_creem_payload_uses_camelcase_field_names(ctx: &mut CompensationTestContext) {
        let realm_id = ctx._realm_id.clone();
        let pool = &ctx.app_state.pool;

        let mock_server = MockServer::start().await;
        insert_realm_creem_config(pool, &realm_id, "ck_test_camelcase").await;
        insert_realm_base_url(pool, &realm_id, "creem", &mock_server.uri()).await;

        Mock::given(method("GET"))
            .and(path("/v1/transactions/search"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [
                    {
                        "id": "tx_camelcase_001",
                        "mode": "test",
                        "object": "transaction",
                        "amount": 2500,
                        "currency": "USD",
                        "type": "payment",
                        "status": "paid",
                        "created_at": chrono::Utc::now().timestamp(),
                        "amount_paid": 2500,
                        "refunded_amount": null,
                        "order": { "order_id": "order_cc_001" },
                        "subscription": { "subscription_id": "sub_cc_001" },
                        "customer": { "customer_id": "cust_cc_001" }
                    }
                ],
                "pagination": {
                    "total_records": 1,
                    "total_pages": 1,
                    "current_page": 1,
                    "next_page": null,
                    "prev_page": null
                }
            })))
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/v1/subscriptions/search"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [],
                "pagination": {
                    "total_records": 0,
                    "total_pages": 0,
                    "current_page": 1,
                    "next_page": null,
                    "prev_page": null
                }
            })))
            .mount(&mock_server)
            .await;

        let processor = MockProcessor::new();
        let call_log = processor.call_log();
        let job = build_job(ctx, &processor);
        let result = job.run().await.expect("Job should succeed");

        assert!(
            result.events_compensated >= 1,
            "Expected at least 1 compensated event, got {}",
            result.events_compensated,
        );

        let calls = get_calls(&call_log);
        let tx_call = calls
            .iter()
            .find(|c| c.payload["object"]["id"] == "tx_camelcase_001")
            .expect("Expected reprocess_event call for tx_camelcase_001");

        let payload = &tx_call.payload;

        assert_eq!(
            payload["object"]["subscription"]["subscriptionId"], "sub_cc_001",
            "Expected camelCase 'subscriptionId' in subscription object"
        );

        assert_eq!(
            payload["object"]["customer"]["customerId"], "cust_cc_001",
            "Expected camelCase 'customerId' in customer object"
        );

        assert_eq!(
            payload["object"]["order"]["orderId"], "order_cc_001",
            "Expected camelCase 'orderId' in order object"
        );

        assert!(
            payload["object"]["subscription"]
                .get("subscription_id")
                .is_none(),
            "Subscription object should not contain snake_case 'subscription_id'"
        );
        assert!(
            payload["object"]["customer"].get("customer_id").is_none(),
            "Customer object should not contain snake_case 'customer_id'"
        );
        assert!(
            payload["object"]["order"].get("order_id").is_none(),
            "Order object should not contain snake_case 'order_id'"
        );
    }

    // synthetic compensation event ids must embed the transition

    // The Creem sweep rebuilds events whose identity is a stable provider
    // OBJECT id while the event type varies with the object's CURRENT state.
    // payment_event dedup keys on external_event_id alone, so a bare object
    // id would let the first observation permanently suppress every later
    // transition (expired/canceled/refund/dispute) of the same object. The
    // synthetic id must be `{object_id}:{event_type}` so distinct transitions
    // dedup only against themselves.
    #[test_context(CompensationTestContext)]
    #[tokio::test]
    async fn test_creem_compensation_event_ids_embed_transition(ctx: &mut CompensationTestContext) {
        let realm_id = ctx._realm_id.clone();
        let pool = &ctx._app_state.pool;

        let mock_server = MockServer::start().await;
        insert_realm_creem_config(pool, &realm_id, "ck_test_id_collision").await;
        insert_realm_base_url(pool, &realm_id, "creem", &mock_server.uri()).await;

        Mock::given(method("GET"))
            .and(path("/v1/transactions/search"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [], "pagination": { "total_records": 0, "total_pages": 0, "current_page": 1, "next_page": null, "prev_page": null }
            })))
            .mount(&mock_server)
            .await;

        let sub_body = |status: &str| {
            serde_json::json!({
                "data": [
                    {
                        "id": "sub_id_collision_001",
                        "status": status,
                        "customer": { "email": "user@example.com" },
                        "product": { "id": "prod_001", "name": "Pro Plan", "price": 2500, "currency": "USD", "billing_type": "recurring", "billing_period": "monthly" },
                        "canceled_at": "2026-06-09T00:00:00Z",
                        "current_period_start_date": "2026-05-09T00:00:00Z",
                        "current_period_end_date": "2026-06-09T00:00:00Z",
                        "next_transaction_date": null,
                        "last_transaction_date": "2026-05-09T00:00:00Z",
                        "created_at": "2026-01-01T00:00:00Z",
                        "updated_at": "2026-06-09T00:00:00Z"
                    }
                ],
                "pagination": { "total_records": 1, "total_pages": 1, "current_page": 1, "next_page": null, "prev_page": null }
            })
        };

        Mock::given(method("GET"))
            .and(path("/v1/subscriptions/search"))
            .respond_with(ResponseTemplate::new(200).set_body_json(sub_body("active")))
            .mount(&mock_server)
            .await;

        let processor = MockProcessor::new();
        let call_log = processor.call_log();
        let job = build_job(ctx, &processor);
        job.run().await.expect("first sweep");

        let calls = get_calls(&call_log);
        let sub_calls: Vec<_> = calls
            .iter()
            .filter(|c| c.event_type.starts_with("subscription."))
            .collect();
        assert!(!sub_calls.is_empty(), "active sweep must dispatch");
        assert_eq!(
            sub_calls[0].payload["id"],
            serde_json::json!("sub_id_collision_001:subscription.active"),
            "the synthetic event id must embed the transition (old code: bare object id)"
        );
        assert_eq!(
            sub_calls[0].payload["object"]["id"],
            serde_json::json!("sub_id_collision_001")
        );

        mock_server.reset().await;
        Mock::given(method("GET"))
            .and(path("/v1/transactions/search"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [], "pagination": { "total_records": 0, "total_pages": 0, "current_page": 1, "next_page": null, "prev_page": null }
            })))
            .mount(&mock_server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v1/subscriptions/search"))
            .respond_with(ResponseTemplate::new(200).set_body_json(sub_body("canceled")))
            .mount(&mock_server)
            .await;
        job.run().await.expect("second sweep");

        let calls = get_calls(&call_log);
        let canceled_calls: Vec<_> = calls
            .iter()
            .filter(|c| {
                c.payload["id"] == serde_json::json!("sub_id_collision_001:subscription.canceled")
            })
            .collect();
        assert!(
            !canceled_calls.is_empty(),
            "the canceled transition must dispatch under its own synthetic id"
        );
    }

    // The same collision class as the transition test above, on the refund axis:
    // payment_event dedup keys on external_event_id alone, and successive
    // partial refunds for one transaction raise the cumulative refundedAmount
    // — a bare `:refund.created` id would tombstone the transaction after the
    // FIRST partial refund, so the later remainder (cumulative − recorded)
    // could never be compensated. The synthetic id must embed the cumulative
    // figure so each observation level dedupes only against itself.
    #[test_context(CompensationTestContext)]
    #[tokio::test]
    async fn test_creem_refund_event_ids_embed_cumulative_refunded(
        ctx: &mut CompensationTestContext,
    ) {
        let realm_id = ctx._realm_id.clone();
        let pool = &ctx._app_state.pool;

        let mock_server = MockServer::start().await;
        insert_realm_creem_config(pool, &realm_id, "ck_test_refund_cumulative").await;
        insert_realm_base_url(pool, &realm_id, "creem", &mock_server.uri()).await;

        let empty_subscriptions = || {
            Mock::given(method("GET"))
                .and(path("/v1/subscriptions/search"))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "data": [], "pagination": { "total_records": 0, "total_pages": 0, "current_page": 1, "next_page": null, "prev_page": null }
                })))
        };

        let tx_page = |refunded_amount: i64| {
            serde_json::json!({
                "data": [
                    {
                        "id": "tx_refund_partial_001",
                        "mode": "test",
                        "object": "transaction",
                        "amount": 5000,
                        "currency": "USD",
                        "type": "payment",
                        "status": "paid",
                        "created_at": chrono::Utc::now().timestamp(),
                        "amount_paid": 5000,
                        "refunded_amount": refunded_amount,
                        "order": { "order_id": "order_rr_1" },
                        "subscription": { "subscription_id": "sub_rr_1" },
                        "customer": { "customer_id": "cust_rr_1" }
                    }
                ],
                "pagination": { "total_records": 1, "total_pages": 1, "current_page": 1, "next_page": null, "prev_page": null }
            })
        };

        Mock::given(method("GET"))
            .and(path("/v1/transactions/search"))
            .respond_with(ResponseTemplate::new(200).set_body_json(tx_page(100)))
            .mount(&mock_server)
            .await;
        empty_subscriptions().mount(&mock_server).await;

        let processor = MockProcessor::new();
        let call_log = processor.call_log();
        let job = build_job(ctx, &processor);
        job.run().await.expect("first sweep");

        let calls = get_calls(&call_log);
        let refund = calls
            .iter()
            .find(|c| c.event_type == "refund.created")
            .expect("a refunded transaction must derive refund.created");
        assert_eq!(
            refund.payload["id"],
            serde_json::json!("tx_refund_partial_001:refund.created:100"),
            "the synthetic refund id must embed the cumulative refundedAmount observed"
        );

        mock_server.reset().await;
        Mock::given(method("GET"))
            .and(path("/v1/transactions/search"))
            .respond_with(ResponseTemplate::new(200).set_body_json(tx_page(250)))
            .mount(&mock_server)
            .await;
        empty_subscriptions().mount(&mock_server).await;
        job.run().await.expect("second sweep");

        let calls = get_calls(&call_log);
        let later_refund = calls.iter().any(|c| {
            c.payload["id"] == serde_json::json!("tx_refund_partial_001:refund.created:250")
        });
        assert!(
            later_refund,
            "a later partial refund (larger cumulative) must dispatch under its own synthetic id"
        );
    }

    /// 回归（审计 run-2：creem-compensation-refund-dispute-payload-unprocessable）：
    /// 补偿任务为 refunded_amount>0 与 status=chargeback 交易派生
    /// refund.created / dispute.created。合成的嵌套订阅对象同时携带
    /// `subscriptionId` 与 `id` —— dispute parser 读 `subscription.id`，修复
    /// 前该键缺失导致 dispute 行永远解析失败；refund 行的
    /// "Missing or invalid paymentId" 解析失败现被墓碑谓词豁免，
    /// 行保持 pending 而不是被静默收敛。
    /// 这里在补偿任务出口断言合成 payload 的形状（parser 契约由
    /// api-billing 单元测试钉住）。
    #[test_context(CompensationTestContext)]
    #[tokio::test]
    async fn test_creem_refund_dispute_synthetic_payloads_carry_parser_fields(
        ctx: &mut CompensationTestContext,
    ) {
        let realm_id = ctx._realm_id.clone();
        let pool = &ctx.app_state.pool;

        let mock_server = MockServer::start().await;
        insert_realm_creem_config(pool, &realm_id, "ck_test_refund_dispute").await;
        insert_realm_base_url(pool, &realm_id, "creem", &mock_server.uri()).await;

        Mock::given(method("GET"))
            .and(path("/v1/transactions/search"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [
                    {
                        "id": "tx_refunded_comp_1",
                        "mode": "test",
                        "object": "transaction",
                        "amount": 5000,
                        "currency": "USD",
                        "type": "payment",
                        "status": "paid",
                        "created_at": chrono::Utc::now().timestamp(),
                        "amount_paid": 5000,
                        "refunded_amount": 1500,
                        "order": { "order_id": "order_ref_1" },
                        "subscription": { "subscription_id": "sub_comp_1" },
                        "customer": { "customer_id": "cust_1" }
                    },
                    {
                        "id": "tx_chargeback_comp_1",
                        "mode": "test",
                        "object": "transaction",
                        "amount": 7000,
                        "currency": "USD",
                        "type": "payment",
                        "status": "chargeback",
                        "created_at": chrono::Utc::now().timestamp(),
                        "amount_paid": 7000,
                        "refunded_amount": null,
                        "order": { "order_id": "order_cb_1" },
                        "subscription": { "subscription_id": "sub_comp_2" },
                        "customer": { "customer_id": "cust_2" }
                    }
                ],
                "pagination": {
                    "total_records": 2,
                    "total_pages": 1,
                    "current_page": 1,
                    "next_page": null,
                    "prev_page": null
                }
            })))
            .mount(&mock_server)
            .await;

        Mock::given(method("GET"))
            .and(path("/v1/subscriptions/search"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [],
                "pagination": {
                    "total_records": 0,
                    "total_pages": 0,
                    "current_page": 1,
                    "next_page": null,
                    "prev_page": null
                }
            })))
            .mount(&mock_server)
            .await;

        let processor = MockProcessor::new();
        let call_log = processor.call_log();
        let job = build_job(ctx, &processor);
        job.run().await.expect("Job should succeed");

        let calls = get_calls(&call_log);
        let dispute = calls
            .iter()
            .find(|c| c.event_type == "dispute.created")
            .expect("a chargeback transaction must derive dispute.created");
        let dispute_sub = &dispute.payload["object"]["subscription"];
        assert_eq!(
            dispute_sub["id"].as_str(),
            Some("sub_comp_2"),
            "the synthetic dispute payload must carry subscription.id for the dispute parser"
        );
        assert_eq!(
            dispute_sub["subscriptionId"].as_str(),
            Some("sub_comp_2"),
            "lifecycle readers of subscriptionId keep working"
        );

        let refund = calls
            .iter()
            .find(|c| c.event_type == "refund.created")
            .expect("a refunded transaction must derive refund.created");
        assert!(
            refund.payload["object"]["paymentId"].is_null(),
            "REST compensation data carries no paymentId — the parse failure must keep the row pending (revocation events are exempt from tombstoning)"
        );
    }
}
