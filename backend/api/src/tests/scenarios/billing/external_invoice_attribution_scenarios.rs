// US-PM-003 — external invoice attribution: one-time checkout invoices carry
// payment_attempt_id (subscription_id NULL); upsert COALESCE must not clobber
// existing attribution or buyer snapshot; sync flows unregressed.

#[cfg(test)]
#[allow(dead_code)]
mod tests {
    use crate::tests::helpers::billing_helpers::{
        setup_stripe_config, setup_test_entitlement_mapping_full,
    };
    use crate::tests::helpers::webhook_helpers::{
        generate_test_event_id, send_stripe_webhook_with_signature, send_webhook_with_signature,
    };
    use crate::tests::schema_test_context::SchemaTestContext;
    use axum::http::StatusCode;
    use herald_core::domain::billing::InvoiceRepository;
    use herald_core::domain::billing::invoice::{
        ExternalInvoiceData, InvoiceProvider, InvoiceStatus,
    };
    use serde_json::json;
    use test_context::test_context;
    use uuid::Uuid;

    use SchemaTestContext as AttributionTestContext;

    async fn find_invoice_attribution(
        ctx: &AttributionTestContext,
        realm_id: &str,
        external_invoice_id: &str,
    ) -> Option<(Uuid, Option<Uuid>, Option<Uuid>)> {
        sqlx::query_as(
            "SELECT id, subscription_id, payment_attempt_id
             FROM invoice
             WHERE realm_id = $1 AND external_invoice_id = $2",
        )
        .bind(realm_id)
        .bind(external_invoice_id)
        .fetch_optional(&ctx.app_state.pool)
        .await
        .unwrap()
    }

    async fn find_invoice_attribution_by_order(
        ctx: &AttributionTestContext,
        realm_id: &str,
        external_order_id: &str,
    ) -> Option<(Uuid, Option<Uuid>, Option<Uuid>)> {
        sqlx::query_as(
            "SELECT id, subscription_id, payment_attempt_id
             FROM invoice
             WHERE realm_id = $1 AND external_order_id = $2",
        )
        .bind(realm_id)
        .bind(external_order_id)
        .fetch_optional(&ctx.app_state.pool)
        .await
        .unwrap()
    }

    async fn find_invoice_buyer(
        ctx: &AttributionTestContext,
        realm_id: &str,
        external_invoice_id: &str,
    ) -> Option<(Option<Uuid>, Option<Uuid>, Option<String>, Option<String>)> {
        sqlx::query_as(
            "SELECT account_id, applicant_user_id, billing_name, billing_email
             FROM invoice
             WHERE realm_id = $1 AND external_invoice_id = $2",
        )
        .bind(realm_id)
        .bind(external_invoice_id)
        .fetch_optional(&ctx.app_state.pool)
        .await
        .unwrap()
    }

    async fn set_creem_webhook_secret(ctx: &AttributionTestContext, webhook_secret: &str) {
        ctx.with_creem_config(
            &ctx._realm_id,
            Some("test_api_key"),
            Some(webhook_secret),
            Some(30),
        )
        .await;
    }

    async fn create_one_time_mapping(
        ctx: &mut AttributionTestContext,
        realm_id: &str,
        provider: &str,
        entitlement_key: &str,
    ) -> Uuid {
        setup_test_entitlement_mapping_full(
            ctx,
            realm_id,
            provider,
            &format!("prod_{provider}_{entitlement_key}"),
            None, // external_price_id
            entitlement_key,
            Some("one_time"), // billing_type
            None,             // billing_period
            Some(1000),       // points_per_period
            None,             // grant_period_type
            None,             // validity_days
            false,            // grant_on_subscribe
            None,             // max_periods
            true,             // enabled
            Some(json!({
                "price": 1000,
                "currency": "usd",
                "name": format!("One-time {}", entitlement_key)
            })),
        )
        .await
    }

    async fn create_test_user_and_wallet(
        ctx: &AttributionTestContext,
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
            "INSERT INTO points_wallets
                (id, user_id, realm_id, bucket_id,
                 total_topup_granted, total_subscription_granted,
                 total_recharged, total_consumed, status, created_at, updated_at)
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

    async fn create_pending_payment_attempt(
        ctx: &AttributionTestContext,
        realm_id: &str,
        user_id: Uuid,
        mapping_id: Uuid,
        provider: &str,
    ) -> Uuid {
        let attempt_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO payment_attempts
                (id, realm_id, user_id, payment_provider, target_type, target_id,
                 amount, currency, status, expires_at, created_at, updated_at)
             VALUES ($1, $2, $3, $4, 'entitlement_mapping', $5,
                 1000, 'usd', 'Pending', NOW() + INTERVAL '1 hour', NOW(), NOW())",
        )
        .bind(attempt_id)
        .bind(realm_id)
        .bind(user_id)
        .bind(provider)
        .bind(mapping_id)
        .execute(&ctx.app_state.pool)
        .await
        .expect("Failed to create pending payment attempt");
        attempt_id
    }

    fn build_creem_one_time_checkout_completed(
        event_id: &str,
        realm_id: &str,
        user_id: Uuid,
        client_app_id: Uuid,
        entitlement_key: &str,
        external_product_id: &str,
        attempt_id: Uuid,
    ) -> serde_json::Value {
        json!({
            "id": event_id,
            "eventType": "checkout.completed",
            "object": {
                "id": format!("ch_creem_{}", Uuid::now_v7()),
                "status": "completed",
                "amount": 2500,
                "currency": "USD",
                "product": {
                    "id": external_product_id,
                    "name": "One-time Pack"
                },
                "customer": {
                    "email": "creem-attribution@test.com"
                },
                "metadata": {
                    "realmId": realm_id,
                    "clientAppId": client_app_id.to_string(),
                    "userId": user_id.to_string(),
                    "entitlementKey": entitlement_key,
                    "herald_entitlement_key": entitlement_key,
                    "herald_realm_id": realm_id,
                    "herald_user_id": user_id.to_string(),
                    "herald_client_app_id": client_app_id.to_string(),
                    "herald_billing_kind": "one_time",
                    "billingPeriod": "monthly",
                    "attemptId": attempt_id.to_string()
                }
            }
        })
    }

    fn build_stripe_one_time_checkout_completed(
        event_id: &str,
        realm_id: &str,
        user_id: Uuid,
        client_app_id: Uuid,
        entitlement_key: &str,
        attempt_id: Uuid,
        payment_intent: &str,
        stripe_invoice_id: &str,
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
                    "amount_total": 2500,
                    "currency": "usd",
                    "customer": format!("cus_test_{}", Uuid::now_v7()),
                    "payment_intent": payment_intent,
                    "invoice": stripe_invoice_id,
                    "metadata": {
                        "herald_realm_id": realm_id,
                        "herald_user_id": user_id.to_string(),
                        "herald_client_app_id": client_app_id.to_string(),
                        "herald_entitlement_key": entitlement_key,
                        "clientAppId": client_app_id.to_string(),
                        "userId": user_id.to_string(),
                        "attemptId": attempt_id.to_string()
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

    // Test: Creem one-time checkout invoice attributed to the one-time attempt
    // User Story: US-PM-003 (one-time invoice → payment_attempt_id)
    // Covers: Design §5.4 attribution table ("Creem checkout 一次性"),
    //         §6.1 (`external_invoice_attribution_scenarios`: one-time checkout
    //         invoice → payment_attempt_id hits the one-time attempt)
    //        mapping, a user with a wallet, and a pending one-time payment
    //        attempt for that mapping
    //       attempt id, and `subscription_id` is None (one-time has no
    //       subscription). The invoice is keyed by the checkout id
    //       (`external_invoice_id`).

    #[test_context(AttributionTestContext)]
    #[tokio::test]
    async fn test_creem_one_time_checkout_invoice_attributed_to_attempt(
        ctx: &mut AttributionTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "whsec_creem_onetime_attr";
        let realm_id = ctx._realm_id.clone();
        let client_app_id = Uuid::parse_str(&ctx._client_app_id).unwrap();
        let entitlement_key = "creem-onetime-attr";

        set_creem_webhook_secret(ctx, webhook_secret).await;
        let mapping_id = create_one_time_mapping(ctx, &realm_id, "creem", entitlement_key).await;
        let user_id =
            create_test_user_and_wallet(ctx, &realm_id, "creem-onetime-attr@test.com").await;
        let attempt_id =
            create_pending_payment_attempt(ctx, &realm_id, user_id, mapping_id, "creem").await;

        let event_id = generate_test_event_id();
        let payload = build_creem_one_time_checkout_completed(
            &event_id,
            &realm_id,
            user_id,
            client_app_id,
            entitlement_key,
            &format!("prod_creem_{entitlement_key}"),
            attempt_id,
        );

        let checkout_id = payload["object"]["id"].as_str().unwrap().to_string();

        let response = send_webhook_with_signature(&app, &realm_id, payload, webhook_secret).await;
        assert_eq!(
            response.status(),
            StatusCode::OK,
            "Creem one-time checkout.completed should be accepted"
        );

        let attribution = find_invoice_attribution(ctx, &realm_id, &checkout_id)
            .await
            .unwrap_or_else(|| {
                panic!("Expected invoice row keyed by external_invoice_id={checkout_id}")
            });

        assert_eq!(
            attribution.2,
            Some(attempt_id),
            "Creem one-time checkout invoice must be attributed to the one-time payment_attempt (Design §5.4)"
        );
        assert_eq!(
            attribution.1, None,
            "Creem one-time checkout invoice must NOT carry a subscription_id (no subscription for one-time)"
        );
    }

    // Test: Stripe one-time checkout invoice attributed to the one-time attempt
    // User Story: US-PM-003 (one-time invoice → payment_attempt_id)
    // Covers: Design §5.4 attribution table ("Stripe checkout 一次性"),
    //         §6.1 (one-time checkout invoice → payment_attempt_id)
    //        mapping, a user with a wallet, and a pending one-time payment
    //        attempt for that mapping
    //       attemptId in metadata, and both `payment_intent` + `invoice` on
    //       the session (so `link_one_time_payment_intent_to_invoice` fires)
    //       attempt id and `subscription_id` is None.

    #[test_context(AttributionTestContext)]
    #[tokio::test]
    async fn test_stripe_one_time_checkout_invoice_attributed_to_attempt(
        ctx: &mut AttributionTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "whsec_stripe_onetime_attr";
        let realm_id = ctx._realm_id.clone();
        let client_app_id = Uuid::parse_str(&ctx._client_app_id).unwrap();
        let entitlement_key = "stripe-onetime-attr";

        setup_stripe_config(ctx, &realm_id, "sk_test_onetime", webhook_secret).await;
        let mapping_id = create_one_time_mapping(ctx, &realm_id, "stripe", entitlement_key).await;
        let user_id =
            create_test_user_and_wallet(ctx, &realm_id, "stripe-onetime-attr@test.com").await;
        let attempt_id =
            create_pending_payment_attempt(ctx, &realm_id, user_id, mapping_id, "stripe").await;

        let stripe_invoice_id = format!("in_onetime_attr_{}", Uuid::now_v7());
        let payment_intent = format!("pi_onetime_attr_{}", Uuid::now_v7());

        let payload = build_stripe_one_time_checkout_completed(
            &generate_test_event_id(),
            &realm_id,
            user_id,
            client_app_id,
            entitlement_key,
            attempt_id,
            &payment_intent,
            &stripe_invoice_id,
        );

        let response =
            send_stripe_webhook_with_signature(&app, &realm_id, payload, webhook_secret).await;
        assert_eq!(
            response.status(),
            StatusCode::OK,
            "Stripe one-time checkout.session.completed should be accepted"
        );

        let attribution = find_invoice_attribution(ctx, &realm_id, &stripe_invoice_id)
            .await
            .unwrap_or_else(|| {
                panic!("Expected invoice row keyed by external_invoice_id={stripe_invoice_id}")
            });

        assert_eq!(
            attribution.2,
            Some(attempt_id),
            "Stripe one-time checkout invoice must be attributed to the one-time payment_attempt via link_one_time_payment_intent_to_invoice (Design §5.4)"
        );
        assert_eq!(
            attribution.1, None,
            "Stripe one-time checkout invoice must NOT carry a subscription_id (no subscription for one-time)"
        );
    }

    #[test_context(AttributionTestContext)]
    #[tokio::test]
    async fn test_upsert_update_path_coalesces_subscription_id(ctx: &mut AttributionTestContext) {
        let realm_id = ctx._realm_id.clone();
        let external_invoice_id = format!("in_coal_sub_{}", Uuid::now_v7());
        let subscription_id = Uuid::now_v7();
        let payment_attempt_id = Uuid::now_v7();

        let seed = ExternalInvoiceData {
            realm_id: realm_id.clone(),
            provider: InvoiceProvider::Stripe,
            payment_provider: Some("stripe".to_string()),
            external_invoice_id: Some(external_invoice_id.clone()),
            external_order_id: None,
            external_status: None,
            external_hosted_url: None,
            external_pdf_url: None,
            external_payload: None,
            tax_details: None,
            account_id: None,
            applicant_user_id: None,
            billing_name: None,
            billing_email: None,
            billing_phone: None,
            billing_address: None,
            currency: "usd".to_string(),
            total: 2500,
            status: InvoiceStatus::Issued,
            subscription_id: Some(subscription_id),
            payment_attempt_id: None,
        };
        ctx.app_state
            .invoice_repository
            .upsert_external_invoice(seed)
            .await
            .expect("seed upsert must succeed");

        let re_upsert = ExternalInvoiceData {
            realm_id: realm_id.clone(),
            provider: InvoiceProvider::Stripe,
            payment_provider: Some("stripe".to_string()),
            external_invoice_id: Some(external_invoice_id.clone()),
            external_order_id: None,
            external_status: None,
            external_hosted_url: None,
            external_pdf_url: None,
            external_payload: None,
            tax_details: None,
            account_id: None,
            applicant_user_id: None,
            billing_name: None,
            billing_email: None,
            billing_phone: None,
            billing_address: None,
            currency: "usd".to_string(),
            total: 2500,
            status: InvoiceStatus::Paid,
            subscription_id: None, // <-- must NOT clobber the existing s1
            payment_attempt_id: Some(payment_attempt_id),
        };
        ctx.app_state
            .invoice_repository
            .upsert_external_invoice(re_upsert)
            .await
            .expect("re-upsert must succeed");

        let attribution = find_invoice_attribution(ctx, &realm_id, &external_invoice_id)
            .await
            .expect("row must exist");

        assert_eq!(
            attribution.1,
            Some(subscription_id),
            "COALESCE must preserve the existing subscription_id when the re-upsert passes None (Design §6.3)"
        );
        assert_eq!(
            attribution.2,
            Some(payment_attempt_id),
            "COALESCE must fill the previously-empty payment_attempt_id slot"
        );
    }

    #[test_context(AttributionTestContext)]
    #[tokio::test]
    async fn test_upsert_update_path_coalesces_payment_attempt_id(
        ctx: &mut AttributionTestContext,
    ) {
        let realm_id = ctx._realm_id.clone();
        let external_invoice_id = format!("in_coal_pa_{}", Uuid::now_v7());
        let payment_attempt_id = Uuid::now_v7();

        let seed = ExternalInvoiceData {
            realm_id: realm_id.clone(),
            provider: InvoiceProvider::Stripe,
            payment_provider: Some("stripe".to_string()),
            external_invoice_id: Some(external_invoice_id.clone()),
            external_order_id: None,
            external_status: None,
            external_hosted_url: None,
            external_pdf_url: None,
            external_payload: None,
            tax_details: None,
            account_id: None,
            applicant_user_id: None,
            billing_name: None,
            billing_email: None,
            billing_phone: None,
            billing_address: None,
            currency: "usd".to_string(),
            total: 2500,
            status: InvoiceStatus::Paid,
            subscription_id: None,
            payment_attempt_id: Some(payment_attempt_id),
        };
        ctx.app_state
            .invoice_repository
            .upsert_external_invoice(seed)
            .await
            .expect("seed upsert must succeed");

        let re_upsert = ExternalInvoiceData {
            realm_id: realm_id.clone(),
            provider: InvoiceProvider::Stripe,
            payment_provider: Some("stripe".to_string()),
            external_invoice_id: Some(external_invoice_id.clone()),
            external_order_id: None,
            external_status: None,
            external_hosted_url: None,
            external_pdf_url: None,
            external_payload: None,
            tax_details: None,
            account_id: None,
            applicant_user_id: None,
            billing_name: None,
            billing_email: None,
            billing_phone: None,
            billing_address: None,
            currency: "usd".to_string(),
            total: 2500,
            status: InvoiceStatus::Paid,
            subscription_id: None,
            payment_attempt_id: None, // <-- must NOT clobber the existing a1
        };
        ctx.app_state
            .invoice_repository
            .upsert_external_invoice(re_upsert)
            .await
            .expect("re-upsert must succeed");

        let attribution = find_invoice_attribution(ctx, &realm_id, &external_invoice_id)
            .await
            .expect("row must exist");

        assert_eq!(
            attribution.2,
            Some(payment_attempt_id),
            "COALESCE must preserve the existing payment_attempt_id when the re-upsert passes None (Design §6.3)"
        );
    }

    #[test_context(AttributionTestContext)]
    #[tokio::test]
    async fn test_creem_first_period_checkout_invoice_synced_unchanged(
        ctx: &mut AttributionTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "whsec_creem_first_period_attr";
        let realm_id = ctx._realm_id.clone();
        let plan_id = Uuid::now_v7();
        let client_app_id = Uuid::now_v7();
        let event_id = format!("evt_creem_first_period_{}", Uuid::now_v7());

        set_creem_webhook_secret(ctx, webhook_secret).await;
        crate::tests::helpers::webhook_helpers::setup_test_plan_config(ctx, &realm_id, plan_id)
            .await;

        let payload = json!({
            "id": event_id,
            "eventType": "checkout.completed",
            "object": {
                "id": format!("ch_first_period_{}", Uuid::now_v7()),
                "status": "completed",
                "amount": 2500,
                "currency": "USD",
                "product": {
                    "id": format!("prod_test_{}", plan_id),
                    "name": "Test Plan"
                },
                "customer": {
                    "email": "creem-first-period@test.com"
                },
                "metadata": {
                    "realmId": realm_id,
                    "clientAppId": client_app_id.to_string(),
                    "planId": plan_id.to_string(),
                    "billingPeriod": "monthly",
                    "entitlementKey": plan_id.to_string()
                }
            }
        });

        let response = send_webhook_with_signature(&app, &realm_id, payload, webhook_secret).await;
        assert_eq!(
            response.status(),
            StatusCode::OK,
            "Creem first-period checkout.completed should still be accepted (no regression)"
        );

        let attribution = find_invoice_attribution_by_order(ctx, &realm_id, &event_id)
            .await
            .expect("Creem first-period checkout invoice must still be synced (regression)");
        let _ = attribution; // row presence is the regression assertion
    }

    #[test_context(AttributionTestContext)]
    #[tokio::test]
    async fn test_stripe_invoice_status_mapping_unchanged(ctx: &mut AttributionTestContext) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "whsec_stripe_status_attr";
        let realm_id = ctx._realm_id.clone();
        let stripe_invoice_id = format!("in_status_attr_{}", Uuid::now_v7());

        setup_stripe_config(ctx, &realm_id, "sk_test_status", webhook_secret).await;

        let payload = json!({
            "id": format!("evt_{}", Uuid::now_v7()),
            "object": "event",
            "type": "invoice.created",
            "api_version": "2020-08-27",
            "created": chrono::Utc::now().timestamp(),
            "data": {
                "object": {
                    "id": stripe_invoice_id,
                    "object": "invoice",
                    "status": "draft",
                    "total": 3000,
                    "currency": "usd",
                    "metadata": { "realmId": realm_id }
                }
            }
        });

        let response =
            send_stripe_webhook_with_signature(&app, &realm_id, payload, webhook_secret).await;
        assert_eq!(
            response.status(),
            StatusCode::OK,
            "Stripe invoice.created should still be accepted (no regression)"
        );

        let attribution = find_invoice_attribution(ctx, &realm_id, &stripe_invoice_id)
            .await
            .expect("Stripe invoice row must still be created from invoice.created (regression)");
        let _ = attribution; // row presence is the regression assertion
    }

    #[test_context(AttributionTestContext)]
    #[tokio::test]
    async fn test_manual_invoice_flow_unaffected(ctx: &mut AttributionTestContext) {
        let realm_id = ctx._realm_id.clone();
        let invoice_id = Uuid::now_v7();

        sqlx::query(
            "INSERT INTO invoice
                (id, realm_id, invoice_number, source, provider, status, currency,
                 subtotal, discount_amount, tax_amount, shipping_amount, total,
                 amount_refunded, amount_remaining, created_at, updated_at)
             VALUES ($1, $2, $3, 'admin_manual', 'manual', 'draft', 'USD',
                     10000, 0, 0, 0, 10000, 0, 10000, NOW(), NOW())",
        )
        .bind(invoice_id)
        .bind(&realm_id)
        .bind(format!("INV-MANUAL-{}", Uuid::now_v7()))
        .execute(&ctx.app_state.pool)
        .await
        .expect("manual invoice insert must succeed (attribution extension must not constrain manual flow)");

        let row: (String, Option<String>, Option<Uuid>, Option<Uuid>) = sqlx::query_as(
            "SELECT provider, external_invoice_id, subscription_id, payment_attempt_id
             FROM invoice WHERE id = $1",
        )
        .bind(invoice_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();

        assert_eq!(row.0, "manual", "manual invoice provider must be 'manual'");
        assert!(
            row.1.is_none(),
            "manual invoice must have no external_invoice_id"
        );
        assert!(
            row.2.is_none() && row.3.is_none(),
            "manual invoice attribution columns must be nullable (Design §1.3: manual invoices may have no corresponding payment)"
        );
    }

    #[test_context(AttributionTestContext)]
    #[tokio::test]
    async fn test_upsert_backfills_buyer_snapshot(ctx: &mut AttributionTestContext) {
        let realm_id = ctx._realm_id.clone();
        let external_invoice_id = format!("in_buyer_{}", Uuid::now_v7());
        let user_id = Uuid::now_v7();

        let seed = ExternalInvoiceData {
            realm_id: realm_id.clone(),
            provider: InvoiceProvider::Stripe,
            payment_provider: Some("stripe".to_string()),
            external_invoice_id: Some(external_invoice_id.clone()),
            external_order_id: None,
            external_status: None,
            external_hosted_url: None,
            external_pdf_url: None,
            external_payload: None,
            tax_details: None,
            account_id: Some(user_id),
            applicant_user_id: None,
            billing_name: None,
            billing_email: None,
            billing_phone: None,
            billing_address: None,
            currency: "usd".to_string(),
            total: 5000,
            status: InvoiceStatus::Paid,
            subscription_id: None,
            payment_attempt_id: None,
        };
        ctx.app_state
            .invoice_repository
            .upsert_external_invoice(seed)
            .await
            .expect("seed upsert must succeed");

        let re_upsert = ExternalInvoiceData {
            realm_id: realm_id.clone(),
            provider: InvoiceProvider::Stripe,
            payment_provider: Some("stripe".to_string()),
            external_invoice_id: Some(external_invoice_id.clone()),
            external_order_id: None,
            external_status: None,
            external_hosted_url: None,
            external_pdf_url: None,
            external_payload: None,
            tax_details: None,
            account_id: None, // must NOT clobber the seeded user_id
            applicant_user_id: None,
            billing_name: Some("Alice".to_string()),
            billing_email: Some("alice@example.com".to_string()),
            billing_phone: None,
            billing_address: None,
            currency: "usd".to_string(),
            total: 5000,
            status: InvoiceStatus::Paid,
            subscription_id: None,
            payment_attempt_id: None,
        };
        ctx.app_state
            .invoice_repository
            .upsert_external_invoice(re_upsert)
            .await
            .expect("re-upsert must succeed");

        let buyer = find_invoice_buyer(ctx, &realm_id, &external_invoice_id)
            .await
            .expect("row must exist");

        assert_eq!(
            buyer.0,
            Some(user_id),
            "account_id must be preserved by COALESCE when the re-upsert carrier is None"
        );
        assert_eq!(
            buyer.2.as_deref(),
            Some("Alice"),
            "billing_name must be backfilled from the re-upsert (previously-NULL slot)"
        );
        assert_eq!(
            buyer.3.as_deref(),
            Some("alice@example.com"),
            "billing_email must be backfilled from the re-upsert (previously-NULL slot)"
        );
    }

    #[test_context(AttributionTestContext)]
    #[tokio::test]
    async fn test_upsert_preserves_existing_buyer_snapshot(ctx: &mut AttributionTestContext) {
        let realm_id = ctx._realm_id.clone();
        let external_invoice_id = format!("in_buyer_keep_{}", Uuid::now_v7());

        let seed = ExternalInvoiceData {
            realm_id: realm_id.clone(),
            provider: InvoiceProvider::Stripe,
            payment_provider: Some("stripe".to_string()),
            external_invoice_id: Some(external_invoice_id.clone()),
            external_order_id: None,
            external_status: None,
            external_hosted_url: None,
            external_pdf_url: None,
            external_payload: None,
            tax_details: None,
            account_id: None,
            applicant_user_id: None,
            billing_name: Some("Bob".to_string()),
            billing_email: Some("bob@example.com".to_string()),
            billing_phone: None,
            billing_address: None,
            currency: "usd".to_string(),
            total: 5000,
            status: InvoiceStatus::Paid,
            subscription_id: None,
            payment_attempt_id: None,
        };
        ctx.app_state
            .invoice_repository
            .upsert_external_invoice(seed)
            .await
            .expect("seed upsert must succeed");

        let re_upsert = ExternalInvoiceData {
            realm_id: realm_id.clone(),
            provider: InvoiceProvider::Stripe,
            payment_provider: Some("stripe".to_string()),
            external_invoice_id: Some(external_invoice_id.clone()),
            external_order_id: None,
            external_status: None,
            external_hosted_url: None,
            external_pdf_url: None,
            external_payload: None,
            tax_details: None,
            account_id: None,
            applicant_user_id: None,
            billing_name: None,
            billing_email: None,
            billing_phone: None,
            billing_address: None,
            currency: "usd".to_string(),
            total: 5000,
            status: InvoiceStatus::Paid,
            subscription_id: None,
            payment_attempt_id: None,
        };
        ctx.app_state
            .invoice_repository
            .upsert_external_invoice(re_upsert)
            .await
            .expect("re-upsert must succeed");

        let buyer = find_invoice_buyer(ctx, &realm_id, &external_invoice_id)
            .await
            .expect("row must exist");

        assert_eq!(
            buyer.2.as_deref(),
            Some("Bob"),
            "billing_name must survive a None re-upsert (COALESCE preserves it)"
        );
        assert_eq!(
            buyer.3.as_deref(),
            Some("bob@example.com"),
            "billing_email must survive a None re-upsert (COALESCE preserves it)"
        );
    }
}
