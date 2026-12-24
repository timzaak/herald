// US-PA-003, US-PU-006 — checkout.session.completed dispatches on
// data.object.mode (payment+attemptId fulfills; no attemptId logs only;
// subscription uses existing logic); duplicates and late
// payment_intent.succeeded must not double-grant.

#[cfg(test)]
mod tests {
    use crate::tests::helpers::billing_helpers::{
        setup_stripe_config, setup_test_entitlement_mapping_full,
    };
    use crate::tests::helpers::webhook_helpers::{
        generate_test_event_id, send_stripe_webhook_with_signature,
    };
    use crate::tests::schema_test_context::SchemaTestContext;
    use axum::http::StatusCode;
    use serde_json::json;
    use test_context::test_context;
    use uuid::Uuid;

    use SchemaTestContext as StripeWebhookModeTestContext;

    async fn create_one_time_mapping_with_points(
        ctx: &mut SchemaTestContext,
        realm_id: &str,
        entitlement_key: &str,
        points_per_period: i64,
    ) -> Uuid {
        setup_test_entitlement_mapping_full(
            ctx,
            realm_id,
            "stripe",
            &format!("prod_stripe_{entitlement_key}"),
            None, // external_price_id
            entitlement_key,
            Some("one_time"), // billing_type
            None,             // billing_period
            Some(points_per_period),
            None,  // grant_period_type
            None,  // validity_days
            false, // grant_on_subscribe
            None,  // max_periods
            true,  // enabled
            Some(json!({
                "price": 1000,
                "currency": "usd",
                "name": format!("Points Pack {}", points_per_period)
            })),
        )
        .await
    }

    async fn create_test_user_and_wallet(
        ctx: &SchemaTestContext,
        realm_id: &str,
        email: &str,
    ) -> Uuid {
        let user_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO account (id, realm_id, email, password, status)
             VALUES ($1, $2, $3, $4, 1)
             ON CONFLICT (realm_id, email) DO NOTHING",
        )
        .bind(user_id)
        .bind(realm_id)
        .bind(email)
        .bind("$2a$12$dummy_password_hash")
        .execute(&ctx.app_state.pool)
        .await
        .expect("Failed to create test user");

        let bucket_id = crate::tests::helpers::points_helpers::ensure_test_bucket_for_realm(
            &ctx.app_state.pool,
            realm_id,
        )
        .await;

        sqlx::query(
            "INSERT INTO points_wallets (id, user_id, realm_id, bucket_id, total_topup_granted, total_subscription_granted, total_recharged, total_consumed, status, created_at, updated_at)
             VALUES ($1, $2, $3, $4, 0, 0, 0, 0, 'active', NOW(), NOW())
             ON CONFLICT (realm_id, user_id, bucket_id) DO NOTHING",
        )
        .bind(Uuid::now_v7())
        .bind(user_id)
        .bind(realm_id)
        .bind(bucket_id)
        .execute(&ctx.app_state.pool)
        .await
        .expect("Failed to create points wallet");

        user_id
    }

    /// Manual INSERT bypasses production create_payment_attempt, which writes
    /// the point-rule snapshot fulfillment reads; capture the topup rule here
    /// or the webhook fulfillment grants 0 points.
    async fn create_pending_payment_attempt(
        ctx: &SchemaTestContext,
        realm_id: &str,
        user_id: Uuid,
        mapping_id: Uuid,
    ) -> Uuid {
        let attempt_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO payment_attempts
                (id, realm_id, user_id, payment_provider, target_type, target_id,
                 amount, currency, status, expires_at, created_at, updated_at)
             VALUES ($1, $2, $3, 'stripe', 'entitlement_mapping', $4,
                 1000, 'usd', 'Pending', NOW() + INTERVAL '1 hour', NOW(), NOW())",
        )
        .bind(attempt_id)
        .bind(realm_id)
        .bind(user_id)
        .bind(mapping_id)
        .execute(&ctx.app_state.pool)
        .await
        .expect("Failed to create pending payment attempt");

        crate::tests::helpers::points_helpers::snapshot_attempt_rules_for_mapping(
            &ctx.app_state.pool,
            attempt_id,
            realm_id,
            mapping_id,
            "topup",
        )
        .await;

        attempt_id
    }

    async fn get_topup_balance(ctx: &SchemaTestContext, user_id: Uuid, realm_id: &str) -> i64 {
        sqlx::query_scalar::<_, i64>(
            "SELECT COALESCE(SUM(l.remaining_amount) FILTER (
                        WHERE l.status = 'active' AND l.remaining_amount > 0
                          AND l.credit_type IN ('topup_credit','registration_credit','free_periodic_credit')
                          AND (l.effective_at IS NULL OR l.effective_at <= NOW())
                          AND (l.expires_at  IS NULL OR l.expires_at  >  NOW())
                    ), 0)::BIGINT
             FROM points_wallets w
             LEFT JOIN points_credit_ledger l
               ON l.realm_id = w.realm_id AND l.user_id = w.user_id AND l.bucket_id = w.bucket_id
             WHERE w.user_id = $1 AND w.realm_id = $2",
        )
        .bind(user_id)
        .bind(realm_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap_or(0)
    }

    async fn get_subscription_balance(
        ctx: &SchemaTestContext,
        user_id: Uuid,
        realm_id: &str,
    ) -> i64 {
        sqlx::query_scalar::<_, i64>(
            "SELECT COALESCE(SUM(l.remaining_amount) FILTER (
                        WHERE l.status = 'active' AND l.remaining_amount > 0
                          AND l.credit_type = 'subscription_credit'
                          AND (l.effective_at IS NULL OR l.effective_at <= NOW())
                          AND (l.expires_at  IS NULL OR l.expires_at  >  NOW())
                    ), 0)::BIGINT
             FROM points_wallets w
             LEFT JOIN points_credit_ledger l
               ON l.realm_id = w.realm_id AND l.user_id = w.user_id AND l.bucket_id = w.bucket_id
             WHERE w.user_id = $1 AND w.realm_id = $2",
        )
        .bind(user_id)
        .bind(realm_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap_or(0)
    }

    async fn count_ledger_entries(
        ctx: &SchemaTestContext,
        user_id: Uuid,
        credit_type: &str,
    ) -> i64 {
        sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM points_credit_ledger WHERE user_id = $1 AND credit_type = $2",
        )
        .bind(user_id)
        .bind(credit_type)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap_or(0)
    }

    fn build_stripe_checkout_completed_payment_mode(
        event_id: &str,
        realm_id: &str,
        user_id: Uuid,
        client_app_id: Uuid,
        attempt_id: Uuid,
        entitlement_key: &str,
    ) -> serde_json::Value {
        json!({
            "id": event_id,
            "object": "event",
            "type": "checkout.session.completed",
            "api_version": "2020-08-27",
            "created": chrono::Utc::now().timestamp(),
            "data": {
                "object": {
                    "id": format!("cs_test_{}", Uuid::now_v7()),
                    "object": "checkout.session",
                    "status": "complete",
                    "payment_status": "paid",
                    "mode": "payment",
                    "customer": format!("cus_test_{}", Uuid::now_v7()),
                    "payment_intent": format!("pi_test_{}", Uuid::now_v7()),
                    "metadata": {
                        "herald_realm_id": realm_id,
                        "herald_user_id": user_id.to_string(),
                        "herald_client_app_id": client_app_id.to_string(),
                        "herald_entitlement_key": entitlement_key,
                        "clientAppId": client_app_id.to_string(),
                        "userId": user_id.to_string(),
                        "attemptId": attempt_id.to_string(),
                    },
                    "display_items": [{
                        "price": {
                            "product": format!("prod_stripe_{}", entitlement_key)
                        }
                    }]
                }
            }
        })
    }

    fn build_stripe_checkout_completed_payment_no_attempt(
        event_id: &str,
        realm_id: &str,
        user_id: Uuid,
        client_app_id: Uuid,
        entitlement_key: &str,
    ) -> serde_json::Value {
        json!({
            "id": event_id,
            "object": "event",
            "type": "checkout.session.completed",
            "api_version": "2020-08-27",
            "created": chrono::Utc::now().timestamp(),
            "data": {
                "object": {
                    "id": format!("cs_test_{}", Uuid::now_v7()),
                    "object": "checkout.session",
                    "status": "complete",
                    "payment_status": "paid",
                    "mode": "payment",
                    "customer": format!("cus_test_{}", Uuid::now_v7()),
                    "payment_intent": format!("pi_test_{}", Uuid::now_v7()),
                    "metadata": {
                        "herald_realm_id": realm_id,
                        "herald_user_id": user_id.to_string(),
                        "herald_client_app_id": client_app_id.to_string(),
                        "herald_entitlement_key": entitlement_key,
                        "clientAppId": client_app_id.to_string(),
                        "userId": user_id.to_string(),
                    },
                    "display_items": [{
                        "price": {
                            "product": format!("prod_stripe_{}", entitlement_key)
                        }
                    }]
                }
            }
        })
    }

    fn build_stripe_checkout_completed_subscription_mode(
        event_id: &str,
        realm_id: &str,
        user_id: Uuid,
        client_app_id: Uuid,
        entitlement_key: &str,
        subscription_id: &str,
    ) -> serde_json::Value {
        json!({
            "id": event_id,
            "object": "event",
            "type": "checkout.session.completed",
            "api_version": "2020-08-27",
            "created": chrono::Utc::now().timestamp(),
            "data": {
                "object": {
                    "id": format!("cs_test_{}", Uuid::now_v7()),
                    "object": "checkout.session",
                    "status": "complete",
                    "payment_status": "paid",
                    "mode": "subscription",
                    "customer": format!("cus_test_{}", Uuid::now_v7()),
                    "subscription": subscription_id,
                    "metadata": {
                        "herald_realm_id": realm_id,
                        "herald_user_id": user_id.to_string(),
                        "herald_client_app_id": client_app_id.to_string(),
                        "herald_entitlement_key": entitlement_key,
                        "clientAppId": client_app_id.to_string(),
                        "userId": user_id.to_string(),
                    },
                    "display_items": [{
                        "price": {
                            "product": format!("prod_stripe_{}", entitlement_key)
                        }
                    }]
                }
            }
        })
    }

    fn build_stripe_payment_intent_succeeded(
        event_id: &str,
        attempt_id: Uuid,
    ) -> serde_json::Value {
        json!({
            "id": event_id,
            "object": "event",
            "type": "payment_intent.succeeded",
            "api_version": "2020-08-27",
            "created": chrono::Utc::now().timestamp(),
            "data": {
                "object": {
                    "id": format!("pi_test_{}", Uuid::now_v7()),
                    "object": "payment_intent",
                    "status": "succeeded",
                    "metadata": {
                        "attemptId": attempt_id.to_string(),
                    },
                    "created": chrono::Utc::now().timestamp(),
                }
            }
        })
    }

    async fn get_payment_attempt_status(
        ctx: &SchemaTestContext,
        attempt_id: Uuid,
    ) -> Option<String> {
        sqlx::query_scalar::<_, String>("SELECT status FROM payment_attempts WHERE id = $1")
            .bind(attempt_id)
            .fetch_optional(&ctx.app_state.pool)
            .await
            .unwrap_or(None)
    }

    /// User Story: US-PA-003, US-PU-006
    /// Covers: Design 5.1 "checkout.session.completed(mode=payment) + attemptId -> fulfill"
    ///
    /// Given: A one-time entitlement mapping with points_per_period=1000
    /// And: A user with a points wallet
    /// And: A pending payment attempt targeting the mapping
    /// And: Stripe webhook secret configured
    /// When: Receiving checkout.session.completed with mode=payment and the attempt's ID in metadata
    /// Then: Payment attempt status becomes Succeeded
    /// And: User's topup_balance increases by 1000
    /// And: subscription_balance remains 0
    /// And: Points credit ledger has 1 entry with topup_credit type
    // US-PA-003, US-PU-006 — mode=payment + attemptId fulfills the one-time attempt.
    #[test_context(StripeWebhookModeTestContext)]
    #[tokio::test]
    async fn test_stripe_webhook_payment_mode_with_attempt_fulfills_one_time(
        ctx: &mut StripeWebhookModeTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "whsec_test_mode_fulfill";
        let realm_id = ctx._realm_id.clone();
        let client_app_id = Uuid::parse_str(&ctx._client_app_id).unwrap();
        let entitlement_key = "mode-fulfill-onetime";

        setup_stripe_config(ctx, &realm_id, "sk_test_mode", webhook_secret).await;

        let mapping_id =
            create_one_time_mapping_with_points(ctx, &realm_id, entitlement_key, 1000).await;

        let user_id = create_test_user_and_wallet(ctx, &realm_id, "mode-fulfill@test.com").await;

        let attempt_id = create_pending_payment_attempt(ctx, &realm_id, user_id, mapping_id).await;

        let event_id = generate_test_event_id();
        let payload = build_stripe_checkout_completed_payment_mode(
            &event_id,
            &realm_id,
            user_id,
            client_app_id,
            attempt_id,
            entitlement_key,
        );

        let response =
            send_stripe_webhook_with_signature(&app, &realm_id, payload, webhook_secret).await;
        assert_eq!(
            response.status(),
            StatusCode::OK,
            "Expected 200 OK for payment mode with attemptId, got {}",
            response.status()
        );

        let attempt_status = get_payment_attempt_status(ctx, attempt_id)
            .await
            .expect("Payment attempt should exist");
        assert_eq!(
            attempt_status, "Succeeded",
            "Payment attempt should be Succeeded"
        );

        let topup = get_topup_balance(ctx, user_id, &realm_id).await;
        assert_eq!(topup, 1000, "topup_balance should be 1000, got {}", topup);

        let sub_balance = get_subscription_balance(ctx, user_id, &realm_id).await;
        assert_eq!(
            sub_balance, 0,
            "subscription_balance should remain 0, got {}",
            sub_balance
        );

        let ledger_count = count_ledger_entries(ctx, user_id, "topup_credit").await;
        assert_eq!(
            ledger_count, 1,
            "Expected exactly 1 topup_credit ledger entry, got {}",
            ledger_count
        );
    }

    /// User Story: US-PA-003
    /// Covers: Design 5.1 "no attemptId -> log only, no fulfillment"
    ///
    /// Given: Stripe webhook secret configured
    /// And: A user with a points wallet exists
    /// When: Receiving checkout.session.completed with mode=payment and no attemptId in metadata
    /// Then: Response is OK (200)
    /// And: No payment attempt is modified
    /// And: No points are granted to any user
    /// And: Payment event is recorded (audit)
    // US-PA-003 — mode=payment without attemptId logs only; no fulfillment, no grants.
    #[test_context(StripeWebhookModeTestContext)]
    #[tokio::test]
    async fn test_stripe_webhook_payment_mode_without_attempt_logs_only(
        ctx: &mut StripeWebhookModeTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "whsec_test_mode_no_attempt";
        let realm_id = ctx._realm_id.clone();
        let client_app_id = Uuid::parse_str(&ctx._client_app_id).unwrap();
        let entitlement_key = "mode-no-attempt";

        setup_stripe_config(ctx, &realm_id, "sk_test_no_att", webhook_secret).await;

        let user_id = create_test_user_and_wallet(ctx, &realm_id, "mode-no-attempt@test.com").await;

        let event_id = generate_test_event_id();
        let payload = build_stripe_checkout_completed_payment_no_attempt(
            &event_id,
            &realm_id,
            user_id,
            client_app_id,
            entitlement_key,
        );

        let response =
            send_stripe_webhook_with_signature(&app, &realm_id, payload, webhook_secret).await;
        assert_eq!(
            response.status(),
            StatusCode::OK,
            "Expected 200 OK for payment mode without attemptId, got {}",
            response.status()
        );

        let topup = get_topup_balance(ctx, user_id, &realm_id).await;
        assert_eq!(topup, 0, "topup_balance should remain 0, got {}", topup);

        let ledger_count = count_ledger_entries(ctx, user_id, "topup_credit").await;
        assert_eq!(
            ledger_count, 0,
            "Expected 0 topup_credit ledger entries, got {}",
            ledger_count
        );

        let event_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM payment_event WHERE external_event_id = $1 AND payment_provider = 'stripe'",
        )
        .bind(&event_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();
        assert_eq!(
            event_count, 1,
            "Expected 1 payment event for audit, got {}",
            event_count
        );
    }

    /// User Story: US-PA-003
    /// Covers: Design 5.1 "mode=subscription -> existing subscription logic"
    ///
    /// Given: A recurring entitlement mapping exists
    /// And: A user exists
    /// When: Receiving checkout.session.completed with mode=subscription
    /// Then: Response is OK
    /// And: Existing subscription creation logic runs (no crash, no one-time fulfillment)
    // US-PA-003 — mode=subscription keeps existing subscription logic.
    #[test_context(StripeWebhookModeTestContext)]
    #[tokio::test]
    async fn test_stripe_webhook_subscription_mode_unchanged(
        ctx: &mut StripeWebhookModeTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "whsec_test_mode_sub";
        let realm_id = ctx._realm_id.clone();
        let client_app_id = Uuid::parse_str(&ctx._client_app_id).unwrap();
        let entitlement_key = "mode-sub-unchanged";

        setup_stripe_config(ctx, &realm_id, "sk_test_sub", webhook_secret).await;

        setup_test_entitlement_mapping_full(
            ctx,
            &realm_id,
            "stripe",
            &format!("prod_stripe_{entitlement_key}"),
            None,
            entitlement_key,
            Some("recurring"),
            Some("monthly"),
            Some(500),
            None,
            None,
            true,
            None,
            true,
            Some(json!({
                "price": 1200,
                "currency": "usd"
            })),
        )
        .await;

        let user_id = create_test_user_and_wallet(ctx, &realm_id, "mode-sub@test.com").await;

        let event_id = generate_test_event_id();
        let stripe_sub_id = format!("sub_test_{}", Uuid::now_v7());
        let payload = build_stripe_checkout_completed_subscription_mode(
            &event_id,
            &realm_id,
            user_id,
            client_app_id,
            entitlement_key,
            &stripe_sub_id,
        );

        let response =
            send_stripe_webhook_with_signature(&app, &realm_id, payload, webhook_secret).await;
        assert_eq!(
            response.status(),
            StatusCode::OK,
            "Expected 200 OK for subscription mode, got {}",
            response.status()
        );

        let topup = get_topup_balance(ctx, user_id, &realm_id).await;
        assert_eq!(
            topup, 0,
            "topup_balance should remain 0 for subscription mode, got {}",
            topup
        );

        // Old checkout metadata reused one app/mapping UUID across purchasers;
        // a second sale must leave the first buyer's subscription intact.
        let second = create_test_user_and_wallet(ctx, &realm_id, "second-owner@test.com").await;
        let second_id = format!("sub_test_{}", Uuid::now_v7());
        let payload = build_stripe_checkout_completed_subscription_mode(
            &generate_test_event_id(),
            &realm_id,
            second,
            client_app_id,
            entitlement_key,
            &second_id,
        );
        let response =
            send_stripe_webhook_with_signature(&app, &realm_id, payload, webhook_secret).await;
        assert_eq!(response.status(), StatusCode::OK);
        for (external, owner) in [(&stripe_sub_id, user_id), (&second_id, second)] {
            let owners: Vec<Uuid> = sqlx::query_scalar(
                "SELECT user_id FROM subscription WHERE payment_provider = 'stripe' AND external_subscription_id = $1",
            ).bind(external).fetch_all(&ctx.app_state.pool).await.unwrap();
            assert_eq!(owners, vec![owner]);
        }

        // Two writers for the same external identity must converge even if both observed an absent row.
        use herald_core::domain::billing::BillingRepository;
        let repo = &ctx.app_state.billing_repository;
        let mut first = repo
            .find_by_external_subscription_id(&stripe_sub_id, "stripe")
            .await
            .unwrap()
            .unwrap();
        first.external_subscription_id = format!("race_{}", Uuid::now_v7());
        first.id = Uuid::now_v7();
        let mut competing = first.clone();
        competing.id = Uuid::now_v7();
        let (a, b) = tokio::join!(
            repo.create_subscription(first.clone()),
            repo.create_subscription(competing)
        );
        let winner = a.unwrap();
        assert_eq!(winner.id, b.unwrap().id);
        first.id = Uuid::now_v7();
        first.user_id = second;
        assert!(repo.create_subscription(first.clone()).await.is_err());
        first.user_id = user_id;
        first.realm_id = "other-realm".to_owned();
        assert!(repo.create_subscription(first).await.is_err());
        let stored = repo
            .find_subscription_by_id(winner.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!((stored.realm_id, stored.user_id), (realm_id, user_id));
    }

    /// Builds an invoice.payment_succeeded payload for a one-time payment invoice (no subscription field).
    fn build_stripe_one_time_invoice_payment_succeeded(
        event_id: &str,
        stripe_invoice_id: &str,
        realm_id: &str,
        user_id: Uuid,
        amount: i64,
    ) -> serde_json::Value {
        json!({
            "id": event_id,
            "object": "event",
            "type": "invoice.payment_succeeded",
            "api_version": "2020-08-27",
            "created": chrono::Utc::now().timestamp(),
            "data": {
                "object": {
                    "id": stripe_invoice_id,
                    "object": "invoice",
                    "status": "paid",
                    "total": amount,
                    "currency": "usd",
                    // No "subscription" field — this is a one-time payment invoice
                    "hosted_invoice_url": format!("https://invoice.stripe.com/hosted/{}", stripe_invoice_id),
                    "invoice_pdf": format!("https://invoice.stripe.com/pdf/{}", stripe_invoice_id),
                    "metadata": {
                        "herald_realm_id": realm_id,
                        "herald_client_app_id": "test-client-app-id",
                        "herald_mapping_id": "00000000-0000-0000-0000-000000000000",
                        "herald_user_id": user_id.to_string(),
                        "userId": user_id.to_string(),
                    }
                }
            }
        })
    }

    /// User Story: US-PA-003, US-PU-006
    /// Covers: one-time Stripe payment produces an invoice record
    ///
    /// Why this test matters: Stripe one-time checkout sessions (mode=payment)
    /// with invoice_creation[enabled]=true produce `invoice.*` webhook events.
    /// The handler must not crash when `subscription` is absent, and must
    /// persist an invoice row that downstream queries can find.
    ///
    /// Given: Stripe webhook secret configured
    /// When: Receiving invoice.payment_succeeded for a one-time payment (no subscription)
    /// Then: Response is OK (200)
    /// And: An invoice record exists with provider=stripe, external_invoice_id
    ///      matching ^in_, status=paid, total > 0
    /// And: external_hosted_url and external_pdf_url are truthy
    // US-PA-003, US-PU-006 — one-time invoice.payment_succeeded (no subscription field) persists an invoice row.
    #[test_context(StripeWebhookModeTestContext)]
    #[tokio::test]
    async fn test_stripe_webhook_one_time_invoice_payment_succeeded_creates_invoice(
        ctx: &mut StripeWebhookModeTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "whsec_test_one_time_invoice";
        let realm_id = ctx._realm_id.clone();

        setup_stripe_config(ctx, &realm_id, "sk_test_inv", webhook_secret).await;

        let user_id = create_test_user_and_wallet(ctx, &realm_id, "one-time-inv@test.com").await;

        let event_id = generate_test_event_id();
        let stripe_invoice_id = format!("in_onetime_{}", Uuid::now_v7());
        let payload = build_stripe_one_time_invoice_payment_succeeded(
            &event_id,
            &stripe_invoice_id,
            &realm_id,
            user_id,
            1000, // $10.00 in cents
        );

        let response =
            send_stripe_webhook_with_signature(&app, &realm_id, payload, webhook_secret).await;
        assert_eq!(
            response.status(),
            StatusCode::OK,
            "Expected 200 OK for one-time invoice.payment_succeeded, got {}",
            response.status()
        );

        type InvoiceRow = (String, String, i64, Option<String>, Option<String>);
        let invoice: Option<InvoiceRow> = sqlx::query_as(
            "SELECT provider, status, total, external_hosted_url, external_pdf_url
             FROM invoice
             WHERE realm_id = $1 AND external_invoice_id = $2",
        )
        .bind(&realm_id)
        .bind(&stripe_invoice_id)
        .fetch_optional(&ctx.app_state.pool)
        .await
        .expect("Failed to query invoice");

        let invoice = invoice.expect("Expected invoice record to exist for one-time payment");
        assert_eq!(invoice.0, "stripe", "provider should be stripe");
        assert_eq!(invoice.1, "paid", "status should be paid");
        assert_eq!(invoice.2, 1000, "total should be 1000 cents");
        assert!(
            invoice.3.is_some() && !invoice.3.as_ref().unwrap().is_empty(),
            "external_hosted_url should be truthy"
        );
        assert!(
            invoice.4.is_some() && !invoice.4.as_ref().unwrap().is_empty(),
            "external_pdf_url should be truthy"
        );
    }

    /// User Story: US-PA-003
    /// Covers: Design 5.1 "payment_intent.succeeded after checkout.session.completed
    ///         -> no double-grant"
    ///
    /// Given: A one-time mapping with points_per_period=750
    /// And: A user with a wallet and a pending payment attempt
    /// When: First sending checkout.session.completed(mode=payment) and it succeeds
    /// And: Then sending payment_intent.succeeded for the same payment attempt
    /// Then: User has exactly 750 topup points (not 1500)
    /// And: Only 1 ledger entry exists
    // US-PA-003 — payment_intent.succeeded after checkout must not double-grant.
    #[test_context(StripeWebhookModeTestContext)]
    #[tokio::test]
    async fn test_stripe_webhook_payment_intent_after_checkout_no_double_grant(
        ctx: &mut StripeWebhookModeTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "whsec_test_mode_pi";
        let realm_id = ctx._realm_id.clone();
        let client_app_id = Uuid::parse_str(&ctx._client_app_id).unwrap();
        let entitlement_key = "mode-pi-onetime";

        setup_stripe_config(ctx, &realm_id, "sk_test_pi", webhook_secret).await;

        let mapping_id =
            create_one_time_mapping_with_points(ctx, &realm_id, entitlement_key, 750).await;

        let user_id = create_test_user_and_wallet(ctx, &realm_id, "mode-pi@test.com").await;

        let attempt_id = create_pending_payment_attempt(ctx, &realm_id, user_id, mapping_id).await;

        let checkout_event_id = generate_test_event_id();
        let checkout_payload = build_stripe_checkout_completed_payment_mode(
            &checkout_event_id,
            &realm_id,
            user_id,
            client_app_id,
            attempt_id,
            entitlement_key,
        );

        let checkout_response =
            send_stripe_webhook_with_signature(&app, &realm_id, checkout_payload, webhook_secret)
                .await;
        assert_eq!(
            checkout_response.status(),
            StatusCode::OK,
            "checkout.session.completed should return OK, got {}",
            checkout_response.status()
        );

        let pi_event_id = generate_test_event_id();
        let pi_payload = build_stripe_payment_intent_succeeded(&pi_event_id, attempt_id);

        let pi_response =
            send_stripe_webhook_with_signature(&app, &realm_id, pi_payload, webhook_secret).await;
        // Attempt already Succeeded: fulfillment is ledger-idempotent, response stays OK.
        assert_eq!(
            pi_response.status(),
            StatusCode::OK,
            "payment_intent.succeeded should return OK, got {}",
            pi_response.status()
        );

        let topup = get_topup_balance(ctx, user_id, &realm_id).await;
        assert_eq!(
            topup, 750,
            "topup_balance should be exactly 750 (not doubled), got {}",
            topup
        );

        let ledger_count = count_ledger_entries(ctx, user_id, "topup_credit").await;
        assert_eq!(
            ledger_count, 1,
            "Expected exactly 1 topup_credit ledger entry, got {}",
            ledger_count
        );
    }
}
