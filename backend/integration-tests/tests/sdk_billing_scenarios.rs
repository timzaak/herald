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

/// Creem REST refund compensation (refund-clawback): the sweep's synthetic
/// `refund.created` carries only the transaction's CUMULATIVE refundedAmount.
/// It must resolve the reference fulfillment actually stored (one-time
/// checkouts via the invoice order→checkout mapping) and revoke only the
/// not-yet-recorded remainder — a refund the live webhook already processed
/// must never be revoked a second time by the sweep.
mod creem_compensation_refund_scenarios {
    use herald_api_billing::WebhookEventProcessorImpl;
    use herald_core::domain::billing::compensation::WebhookEventProcessor;
    use herald_core::domain::points::ports::TopupRefundRevokeRequest;
    use herald_test_support::SchemaTestContext;
    use test_context::test_context;
    use uuid::Uuid;

    struct CreemTopupFixture {
        user_id: Uuid,
        attempt_id: Uuid,
        order_id: String,
        tx_id: String,
    }

    /// Seeds a fulfilled Creem one-time topup: pending attempt → compensated
    /// `checkout.completed` (the same reprocess route the sweep uses) →
    /// succeeded attempt keyed by the checkout id + 10000 topup credits.
    async fn seed_fulfilled_creem_topup(
        ctx: &mut SchemaTestContext,
        tag: &str,
    ) -> CreemTopupFixture {
        let realm_id = ctx._realm_id.clone();
        let pool = &ctx.app_state.pool;
        let user_id = herald_test_support::helpers::create_test_user(
            ctx,
            &format!("creem-comp-{tag}@test.com"),
        )
        .await;

        let bucket_key = format!("creem-comp-{tag}");
        sqlx::query(
            "INSERT INTO credit_buckets \
                 (id, realm_id, bucket_key, name, display_order, enabled, created_at, updated_at) \
             VALUES ($1, $2, $3, 'Creem Compensation Bucket', 0, true, NOW(), NOW()) \
             ON CONFLICT (realm_id, bucket_key) DO NOTHING",
        )
        .bind(Uuid::now_v7())
        .bind(&realm_id)
        .bind(&bucket_key)
        .execute(pool)
        .await
        .expect("seed credit bucket");
        let bucket_id: Uuid = sqlx::query_scalar(
            "SELECT id FROM credit_buckets WHERE realm_id = $1 AND bucket_key = $2",
        )
        .bind(&realm_id)
        .bind(&bucket_key)
        .fetch_one(pool)
        .await
        .expect("fetch seeded credit bucket");

        let mapping_id = Uuid::now_v7();
        let product_id = format!("prod_comp_{tag}");
        let entitlement_key = format!("comp-{tag}");
        sqlx::query(
            "INSERT INTO provider_entitlement_mappings \
                 (id, realm_id, payment_provider, external_product_id, entitlement_key, \
                  billing_type, enabled, created_at, updated_at) \
             VALUES ($1, $2, 'creem', $3, $4, 'one_time', true, NOW(), NOW())",
        )
        .bind(mapping_id)
        .bind(&realm_id)
        .bind(&product_id)
        .bind(&entitlement_key)
        .execute(pool)
        .await
        .expect("seed one-time entitlement mapping");

        sqlx::query(
            "INSERT INTO points_distribution_rules \
                 (id, realm_id, owner_type, entitlement_mapping_id, bucket_id, \
                  trigger_sources, grant_mode, points_amount, validity_days, \
                  enabled, display_order) \
             VALUES ($1, $2, 'entitlement_mapping', $3, $4, $5, 'fixed', 10000, 0, true, 0)",
        )
        .bind(Uuid::now_v7())
        .bind(&realm_id)
        .bind(mapping_id)
        .bind(bucket_id)
        .bind(&["topup"][..])
        .execute(pool)
        .await
        .expect("seed topup distribution rule");

        sqlx::query(
            "INSERT INTO points_wallets \
                 (id, user_id, realm_id, bucket_id, total_topup_granted, \
                  total_subscription_granted, total_recharged, total_consumed, \
                  status, created_at, updated_at) \
             VALUES ($1, $2, $3, $4, 0, 0, 0, 0, 'active', NOW(), NOW()) \
             ON CONFLICT (realm_id, user_id, bucket_id) DO NOTHING",
        )
        .bind(Uuid::now_v7())
        .bind(user_id)
        .bind(&realm_id)
        .bind(bucket_id)
        .execute(pool)
        .await
        .expect("seed points wallet");

        let attempt_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO payment_attempts \
                 (id, realm_id, user_id, payment_provider, target_type, target_id, \
                  amount, currency, status, expires_at, created_at, updated_at) \
             VALUES ($1, $2, $3, 'creem', 'entitlement_mapping', $4, \
                     1000, 'usd', 'Pending', NOW() + INTERVAL '1 hour', NOW(), NOW())",
        )
        .bind(attempt_id)
        .bind(&realm_id)
        .bind(user_id)
        .bind(mapping_id)
        .execute(pool)
        .await
        .expect("seed pending payment attempt");

        // Mirror production attempt creation: snapshot the enabled topup rule
        // or fulfillment grants 0 points.
        sqlx::query(
            "INSERT INTO payment_attempt_point_rules \
                 (payment_attempt_id, rule_id, bucket_id, created_at) \
             SELECT $1, r.id, r.bucket_id, NOW() \
             FROM points_distribution_rules r \
             WHERE r.realm_id = $2 AND r.entitlement_mapping_id = $3 \
               AND r.enabled = TRUE AND $4 = ANY(r.trigger_sources) \
             ORDER BY r.display_order, r.id",
        )
        .bind(attempt_id)
        .bind(&realm_id)
        .bind(mapping_id)
        .bind("topup")
        .execute(pool)
        .await
        .expect("snapshot attempt rules");

        let suffix = Uuid::now_v7().simple();
        let checkout_id = format!("ch_comp_{suffix}");
        let order_id = format!("ord_comp_{suffix}");
        let tx_id = format!("tx_comp_{suffix}");

        let checkout_event = serde_json::json!({
            "id": format!("evt_checkout_{suffix}"),
            "eventType": "checkout.completed",
            "object": {
                "id": checkout_id,
                "status": "completed",
                "amount": 1000,
                "currency": "usd",
                "order": { "id": order_id, "amount": 1000, "currency": "usd", "status": "paid" },
                "product": { "id": product_id },
                "metadata": {
                    "herald_entitlement_key": entitlement_key,
                    "herald_user_id": user_id.to_string(),
                    "herald_billing_kind": "one_time",
                    "attemptId": attempt_id.to_string()
                }
            }
        });
        WebhookEventProcessorImpl::new((*ctx.app_state).clone())
            .reprocess_event(&realm_id, "creem", "checkout.completed", &checkout_event)
            .await
            .expect("compensated checkout.completed must fulfill the attempt");

        let (status, reference): (String, Option<String>) =
            sqlx::query_as("SELECT status, provider_reference FROM payment_attempts WHERE id = $1")
                .bind(attempt_id)
                .fetch_one(pool)
                .await
                .expect("fetch attempt after fulfillment");
        assert_eq!(status, "Succeeded");
        assert_eq!(
            reference.as_deref(),
            Some(checkout_id.as_str()),
            "one-time fulfillment stores the CHECKOUT id — the reference the refund sweep must resolve"
        );

        CreemTopupFixture {
            user_id,
            attempt_id,
            order_id,
            tx_id,
        }
    }

    /// Byte-for-byte the shape webhook_compensation_job builds from the Creem
    /// transactions/search listing (camelCase keys, cumulative refundedAmount).
    fn sweep_refund_created(
        tx_id: &str,
        order_id: &str,
        refunded_amount: i64,
    ) -> serde_json::Value {
        serde_json::json!({
            "id": format!("{tx_id}:refund.created"),
            "eventType": "refund.created",
            "object": {
                "id": tx_id,
                "type": "payment",
                "status": "refunded",
                "amount": 1000,
                "amountPaid": 1000,
                "refundedAmount": refunded_amount,
                "currency": "USD",
                "subscriptionId": null,
                "order": { "orderId": order_id },
                "subscription": null,
                "customer": { "customerId": "cust_comp_refund" }
            }
        })
    }

    /// (revoked, remaining) topup credits granted by the given attempt.
    async fn topup_ledger_totals(
        ctx: &SchemaTestContext,
        realm_id: &str,
        user_id: Uuid,
        attempt_id: Uuid,
    ) -> (i64, i64) {
        // SUM(bigint) is NUMERIC in Postgres; the ledger amounts are whole
        // credits, so cast the totals back to the ledger's BIGINT domain.
        sqlx::query_as::<_, (i64, i64)>(
            "SELECT COALESCE(SUM(l.revoked_amount), 0)::bigint, COALESCE(SUM(l.remaining_amount), 0)::bigint \
             FROM points_credit_ledger l \
             JOIN points_distribution_events e ON e.id = l.distribution_event_id \
             WHERE e.realm_id = $1 AND e.user_id = $2 AND e.source_id = $3 \
               AND l.credit_type = 'topup_credit'",
        )
        .bind(realm_id)
        .bind(user_id)
        .bind(attempt_id.to_string())
        .fetch_one(&ctx.app_state.pool)
        .await
        .expect("topup ledger totals")
    }

    async fn refund_rows(ctx: &SchemaTestContext, attempt_id: Uuid) -> Vec<(String, i64)> {
        sqlx::query_as::<_, (String, i64)>(
            "SELECT refund_id, amount FROM payment_refunds \
             WHERE payment_attempt_id = $1 ORDER BY created_at, id",
        )
        .bind(attempt_id)
        .fetch_all(&ctx.app_state.pool)
        .await
        .expect("payment_refunds rows")
    }

    /// Seeds the payment-granted role a fulfilled purchase attaches to the
    /// attempt (source='payment', source_id=attempt id).
    async fn seed_payment_role(
        ctx: &SchemaTestContext,
        realm_id: &str,
        user_id: Uuid,
        source_id: &str,
    ) {
        let pool = &ctx.app_state.pool;
        let role_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO roles (id, name, realm_id, client_id, is_builtin) \
             VALUES ($1, $2, $3, $4, false)",
        )
        .bind(role_id)
        .bind(format!("comp-role-{}", Uuid::now_v7().simple()))
        .bind(realm_id)
        .bind(&ctx._client_id)
        .execute(pool)
        .await
        .expect("seed role");

        sqlx::query(
            "INSERT INTO user_roles \
                 (id, user_id, role_id, realm_id, client_id, \
                  principal_type, principal_id, source, source_id) \
             VALUES ($1, $2, $3, $4, $5, 'user', $6, 'payment', $7)",
        )
        .bind(Uuid::now_v7())
        .bind(user_id)
        .bind(role_id)
        .bind(realm_id)
        .bind(&ctx._client_id)
        .bind(user_id.to_string())
        .bind(source_id)
        .execute(pool)
        .await
        .expect("seed payment-granted role");
    }

    /// Payment-granted roles still attached to the given attempt source.
    async fn payment_role_count(
        ctx: &SchemaTestContext,
        realm_id: &str,
        user_id: Uuid,
        source_id: &str,
    ) -> i64 {
        sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM user_roles \
             WHERE realm_id = $1 AND user_id = $2 AND source = 'payment' AND source_id = $3",
        )
        .bind(realm_id)
        .bind(user_id)
        .bind(source_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .expect("payment role count")
    }

    async fn payment_event_processed(
        ctx: &SchemaTestContext,
        realm_id: &str,
        external_event_id: &str,
    ) -> bool {
        sqlx::query_scalar::<_, bool>(
            "SELECT processed FROM payment_event \
             WHERE realm_id = $1 AND external_event_id = $2 AND payment_provider = 'creem'",
        )
        .bind(realm_id)
        .bind(external_event_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .expect("payment_event row")
    }

    /// The sweep must resolve the stored checkout reference via the order id
    /// and revoke the refunded share of the granted topup credits (PRD
    /// refund-clawback 规则 1: 单笔增量按比例回收).
    #[test_context(SchemaTestContext)]
    #[tokio::test]
    async fn test_creem_compensation_refund_revokes_topup_credits_end_to_end(
        ctx: &mut SchemaTestContext,
    ) {
        let realm_id = ctx._realm_id.clone();
        // bucket_key allows only [a-z0-9-]; keep the tag separator a hyphen.
        let tag = format!("pos-{}", Uuid::now_v7().simple());
        let fixture = seed_fulfilled_creem_topup(ctx, &tag).await;

        let sweep_event = sweep_refund_created(&fixture.tx_id, &fixture.order_id, 500);
        WebhookEventProcessorImpl::new((*ctx.app_state).clone())
            .reprocess_event(&realm_id, "creem", "refund.created", &sweep_event)
            .await
            .expect("the compensated refund must resolve the checkout reference and revoke");

        assert!(
            payment_event_processed(ctx, &realm_id, &format!("{}:refund.created", fixture.tx_id))
                .await
        );

        let (revoked, remaining) =
            topup_ledger_totals(ctx, &realm_id, fixture.user_id, fixture.attempt_id).await;
        assert_eq!(
            (revoked, remaining),
            (5000, 5000),
            "a 500/1000 partial refund must revoke its proportional 50% topup share"
        );

        let rows = refund_rows(ctx, fixture.attempt_id).await;
        assert_eq!(rows.len(), 1, "exactly one synthetic refund row");
        assert_eq!(
            rows[0].0,
            format!("{}:refund:500", fixture.tx_id),
            "the synthetic refund id must not be the transaction id (payment_refunds dedupes on refund id)"
        );
        assert_eq!(rows[0].1, 500);
    }

    /// A refund the live webhook already recorded must reconcile to
    /// nothing-to-do: the sweep's cumulative figure minus recorded refunds is
    /// zero, so no second revocation and no full-refund gate flip
    /// (over-revocation regression: 50% + sweep would have become 100%).
    #[test_context(SchemaTestContext)]
    #[tokio::test]
    async fn test_creem_compensation_does_not_double_revoke_live_webhook_refund(
        ctx: &mut SchemaTestContext,
    ) {
        let realm_id = ctx._realm_id.clone();
        // bucket_key allows only [a-z0-9-]; keep the tag separator a hyphen.
        let tag = format!("neg-{}", Uuid::now_v7().simple());
        let fixture = seed_fulfilled_creem_topup(ctx, &tag).await;

        // What the live refund.created webhook does: record the refund row and
        // revoke its share through the same primitive the handler calls.
        ctx.app_state
            .points_service
            .revoke_topup_refund(TopupRefundRevokeRequest {
                realm_id: &realm_id,
                user_id: fixture.user_id,
                payment_attempt_id: fixture.attempt_id,
                payment_provider: "creem",
                refund_id: "re_live_partial",
                refund_amount: 500,
                original_payment_amount: 1000,
                provider_cumulative_refunded: None,
            })
            .await
            .expect("live-webhook refund revocation must succeed");
        let (revoked, remaining) =
            topup_ledger_totals(ctx, &realm_id, fixture.user_id, fixture.attempt_id).await;
        assert_eq!((revoked, remaining), (5000, 5000));

        // The sweep later sees the SAME cumulative refundedAmount.
        let sweep_event = sweep_refund_created(&fixture.tx_id, &fixture.order_id, 500);
        WebhookEventProcessorImpl::new((*ctx.app_state).clone())
            .reprocess_event(&realm_id, "creem", "refund.created", &sweep_event)
            .await
            .expect("an already-recorded cumulative refund reconciles to nothing-to-do");

        assert!(
            payment_event_processed(ctx, &realm_id, &format!("{}:refund.created", fixture.tx_id))
                .await,
            "the reconciled sweep event must be tombstoned, not retried forever"
        );
        let (revoked, remaining) =
            topup_ledger_totals(ctx, &realm_id, fixture.user_id, fixture.attempt_id).await;
        assert_eq!(
            (revoked, remaining),
            (5000, 5000),
            "the sweep must not turn the live 50% refund into a full refund (over-revocation)"
        );
        let rows = refund_rows(ctx, fixture.attempt_id).await;
        assert_eq!(
            rows.len(),
            1,
            "no second synthetic refund row may be recorded for the same refund"
        );
        assert_eq!(rows[0].0, "re_live_partial");
    }

    /// FIX #6 (role-revoke replay): a full refund commits its refund row and
    /// CREDIT revocation, then the role revoke fails — the event stays pending.
    /// The retry sweep must NOT tombstone it as "already reconciled": it
    /// replays the recorded refund row through the primitive's duplicate path
    /// (no credit re-revoke, no second row) and retries the role revoke.
    #[test_context(SchemaTestContext)]
    #[tokio::test]
    async fn test_creem_compensation_replays_recorded_full_refund_to_retry_role_revoke(
        ctx: &mut SchemaTestContext,
    ) {
        let realm_id = ctx._realm_id.clone();
        // bucket_key allows only [a-z0-9-]; keep the tag separator a hyphen.
        let tag = format!("replay-{}", Uuid::now_v7().simple());
        let fixture = seed_fulfilled_creem_topup(ctx, &tag).await;

        // Role granted by the purchase; the live full refund recorded its row
        // and revoked the credits, but the role revoke never committed.
        let attempt_source = fixture.attempt_id.to_string();
        seed_payment_role(ctx, &realm_id, fixture.user_id, &attempt_source).await;
        ctx.app_state
            .points_service
            .revoke_topup_refund(TopupRefundRevokeRequest {
                realm_id: &realm_id,
                user_id: fixture.user_id,
                payment_attempt_id: fixture.attempt_id,
                payment_provider: "creem",
                refund_id: "re_live_full",
                refund_amount: 1000,
                original_payment_amount: 1000,
                provider_cumulative_refunded: None,
            })
            .await
            .expect("live full refund must record its row and revoke credits");
        assert_eq!(
            payment_role_count(ctx, &realm_id, fixture.user_id, &attempt_source).await,
            1,
            "precondition: the role revoke was missed"
        );

        // The retry sweep sees the same cumulative figure — already recorded.
        let sweep_event = sweep_refund_created(&fixture.tx_id, &fixture.order_id, 1000);
        WebhookEventProcessorImpl::new((*ctx.app_state).clone())
            .reprocess_event(&realm_id, "creem", "refund.created", &sweep_event)
            .await
            .expect("the replay must succeed so the missed role revoke is retried");

        assert!(
            payment_event_processed(ctx, &realm_id, &format!("{}:refund.created", fixture.tx_id))
                .await,
            "the event settles as processed only after the role revoke ran"
        );
        assert_eq!(
            payment_role_count(ctx, &realm_id, fixture.user_id, &attempt_source).await,
            0,
            "a fully-refunded topup must not keep payment-granted roles (FIX #6)"
        );
        let (revoked, remaining) =
            topup_ledger_totals(ctx, &realm_id, fixture.user_id, fixture.attempt_id).await;
        assert_eq!(
            (revoked, remaining),
            (10000, 0),
            "the replay rides the duplicate path — already-revoked credits are never re-revoked"
        );
        let rows = refund_rows(ctx, fixture.attempt_id).await;
        assert_eq!(
            rows.len(),
            1,
            "the replay must not record a second refund row"
        );
        assert_eq!(rows[0].0, "re_live_full");
    }

    /// Divergence pin (FIX #7 accepted race): when the recorded refund total
    /// EXCEEDS the sweep's cumulative figure — the aftermath of a live commit
    /// landing between the sweep's read and its insert — the increment is
    /// unknowable: the event must stay pending for review/alerting, never
    /// tombstone, and never revoke a fuzzy corrective amount.
    #[test_context(SchemaTestContext)]
    #[tokio::test]
    async fn test_creem_compensation_recorded_total_above_cumulative_stays_pending(
        ctx: &mut SchemaTestContext,
    ) {
        let realm_id = ctx._realm_id.clone();
        // bucket_key allows only [a-z0-9-]; keep the tag separator a hyphen.
        let tag = format!("div-{}", Uuid::now_v7().simple());
        let fixture = seed_fulfilled_creem_topup(ctx, &tag).await;

        // The race aftermath: rows the live path recorded sum to 1000 while the
        // (stale) sweep payload still carries a 500 cumulative figure.
        ctx.app_state
            .points_service
            .revoke_topup_refund(TopupRefundRevokeRequest {
                realm_id: &realm_id,
                user_id: fixture.user_id,
                payment_attempt_id: fixture.attempt_id,
                payment_provider: "creem",
                refund_id: "re_race_live",
                refund_amount: 1000,
                original_payment_amount: 1000,
                provider_cumulative_refunded: None,
            })
            .await
            .expect("live full refund must record its row");

        let sweep_event = sweep_refund_created(&fixture.tx_id, &fixture.order_id, 500);
        let result = WebhookEventProcessorImpl::new((*ctx.app_state).clone())
            .reprocess_event(&realm_id, "creem", "refund.created", &sweep_event)
            .await;
        assert!(
            result.is_err(),
            "a negative remainder must fail loudly instead of guessing an increment"
        );
        assert!(
            !payment_event_processed(ctx, &realm_id, &format!("{}:refund.created", fixture.tx_id))
                .await,
            "divergence stays pending for manual review (revocation events alert after 24h)"
        );
        let (revoked, remaining) =
            topup_ledger_totals(ctx, &realm_id, fixture.user_id, fixture.attempt_id).await;
        assert_eq!(
            (revoked, remaining),
            (10000, 0),
            "divergence must not trigger a corrective (fuzzy) revoke or a re-grant"
        );
        let rows = refund_rows(ctx, fixture.attempt_id).await;
        assert_eq!(rows.len(), 1, "no additional refund row on divergence");
        assert_eq!(rows[0].0, "re_race_live");
    }
}
