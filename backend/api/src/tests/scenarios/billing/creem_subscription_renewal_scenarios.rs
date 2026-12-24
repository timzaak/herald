// US-PM-001, US-PM-002 — Creem subscription.paid renewal branch: one Succeeded
// attempt keyed by provider_reference=creem_renewal:{ext_sub}:{last_transaction_id}
// plus one attributed Paid invoice per transaction.

#[cfg(test)]
mod tests {
    use crate::tests::helpers::billing_helpers::setup_test_entitlement_mapping_full;
    use crate::tests::helpers::webhook_helpers::{
        assert_webhook_success, generate_test_event_id, send_webhook_with_signature,
    };
    use crate::tests::schema_test_context::SchemaTestContext;
    use test_context::test_context;
    use uuid::Uuid;

    use SchemaTestContext as RenewalTestContext;

    async fn set_creem_webhook_secret(ctx: &RenewalTestContext, webhook_secret: &str) {
        ctx.with_creem_config(
            &ctx._realm_id,
            Some("test_api_key"),
            Some(webhook_secret),
            Some(30),
        )
        .await;
    }

    async fn create_test_user(ctx: &RenewalTestContext, realm_id: &str, email: &str) -> Uuid {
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
        user_id
    }

    async fn create_points_wallet(ctx: &RenewalTestContext, user_id: Uuid, realm_id: &str) {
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
    }

    // The renewal-branch resolver matches mappings with external_price_id IS NULL.
    async fn create_recurring_mapping(
        ctx: &mut RenewalTestContext,
        realm_id: &str,
        entitlement_key: &str,
        external_product_id: &str,
    ) {
        setup_test_entitlement_mapping_full(
            ctx,
            realm_id,
            "creem",
            external_product_id,
            None,
            entitlement_key,
            Some("recurring"),
            Some("every_month"),
            Some(500),
            None,
            None,
            true,
            None,
            true,
            None,
        )
        .await;
    }

    async fn find_renewal_attempt_by_reference(
        ctx: &RenewalTestContext,
        realm_id: &str,
        provider_reference: &str,
    ) -> Option<(Uuid, String, String)> {
        sqlx::query_as(
            "SELECT id, status, provider_reference
             FROM payment_attempts
             WHERE realm_id = $1
               AND payment_provider = 'creem'
               AND provider_reference = $2",
        )
        .bind(realm_id)
        .bind(provider_reference)
        .fetch_optional(&ctx.app_state.pool)
        .await
        .unwrap()
    }

    async fn count_renewal_attempts_by_sub(
        ctx: &RenewalTestContext,
        realm_id: &str,
        ext_sub_id: &str,
    ) -> i64 {
        let pattern = format!("creem_renewal:{}:%", ext_sub_id);
        sqlx::query_scalar(
            "SELECT COUNT(*) FROM payment_attempts
             WHERE realm_id = $1
               AND payment_provider = 'creem'
               AND provider_reference LIKE $2",
        )
        .bind(realm_id)
        .bind(&pattern)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap()
    }

    async fn find_invoice_by_external_id(
        ctx: &RenewalTestContext,
        realm_id: &str,
        external_invoice_id: &str,
    ) -> Option<(Uuid, String, String, Option<Uuid>, Option<Uuid>)> {
        sqlx::query_as(
            "SELECT id, provider, status, subscription_id, payment_attempt_id
             FROM invoice
             WHERE realm_id = $1 AND external_invoice_id = $2",
        )
        .bind(realm_id)
        .bind(external_invoice_id)
        .fetch_optional(&ctx.app_state.pool)
        .await
        .unwrap()
    }

    async fn count_invoices_by_external_id(
        ctx: &RenewalTestContext,
        realm_id: &str,
        external_invoice_id: &str,
    ) -> i64 {
        sqlx::query_scalar(
            "SELECT COUNT(*) FROM invoice
             WHERE realm_id = $1 AND external_invoice_id = $2",
        )
        .bind(realm_id)
        .bind(external_invoice_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap()
    }

    // `tran_` prefixes mark renewal invoices; `ch_`/`checkout_` mark checkout invoices.
    async fn count_invoices_by_external_id_prefix(
        ctx: &RenewalTestContext,
        realm_id: &str,
        prefix: &str,
    ) -> i64 {
        let pattern = format!("{}%", prefix);
        sqlx::query_scalar(
            "SELECT COUNT(*) FROM invoice
             WHERE realm_id = $1 AND external_invoice_id LIKE $2",
        )
        .bind(realm_id)
        .bind(&pattern)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap()
    }

    // US-PM-001, US-PM-002 — renewal → exactly 1 Succeeded attempt + 1 attributed Paid invoice (GAP1+GAP2).
    #[test_context(RenewalTestContext)]
    #[tokio::test]
    async fn test_creem_renewal_creates_succeeded_attempt_and_paid_invoice(
        ctx: &mut RenewalTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "test_renewal_invoice_secret";
        let realm_id = ctx._realm_id.clone();
        let user_id = create_test_user(ctx, &realm_id, "renewal-inv@test.com").await;
        let client_app_id = Uuid::parse_str(&ctx._client_app_id).unwrap();
        let entitlement_key = "renewal-invoice";
        let external_product_id = format!("prod_creem_{}", entitlement_key);
        let ext_sub_id = format!("sub_renewal_inv_{}", generate_test_event_id());

        set_creem_webhook_secret(ctx, webhook_secret).await;
        create_recurring_mapping(ctx, &realm_id, entitlement_key, &external_product_id).await;
        create_points_wallet(ctx, user_id, &realm_id).await;

        let event_id = generate_test_event_id();
        let payload = crate::tests::helpers::webhook_helpers::build_creem_subscription_paid_renewal_with_invoice(
            &event_id,
            entitlement_key,
            &realm_id,
            user_id,
            Some(client_app_id),
            &ext_sub_id,
            &external_product_id,
            Some("tran_A"),
            Some(2500),
            Some("usd"),
        );

        let response = send_webhook_with_signature(&app, &realm_id, payload, webhook_secret).await;
        assert_webhook_success(&response);

        let expected_reference = format!("creem_renewal:{}:{}", ext_sub_id, "tran_A");
        let attempt = find_renewal_attempt_by_reference(ctx, &realm_id, &expected_reference)
            .await
            .expect("renewal payment_attempt should exist after paid renewal");
        assert_eq!(
            attempt.1, "Succeeded",
            "renewal attempt status must be Succeeded (US-PM-001)"
        );
        assert_eq!(
            attempt.2, expected_reference,
            "renewal attempt provider_reference must encode ext_sub + tran_"
        );
        assert_eq!(
            count_renewal_attempts_by_sub(ctx, &realm_id, &ext_sub_id).await,
            1,
            "exactly one renewal attempt per distinct transaction"
        );

        let invoice = find_invoice_by_external_id(ctx, &realm_id, "tran_A")
            .await
            .expect("renewal invoice should exist with external_invoice_id=tran_A");
        assert_eq!(invoice.1, "creem", "renewal invoice provider must be creem");
        assert_eq!(
            invoice.2, "paid",
            "renewal invoice status must be paid (US-PM-002)"
        );
        assert!(
            invoice.3.is_some(),
            "renewal invoice MUST carry subscription_id attribution (GAP2/G3)"
        );
        assert_eq!(
            invoice.4,
            Some(attempt.0),
            "renewal invoice payment_attempt_id must reference the renewal attempt"
        );
        assert_eq!(
            count_invoices_by_external_id(ctx, &realm_id, "tran_A").await,
            1,
            "exactly one invoice per renewal transaction"
        );
    }

    // US-PM-001, US-PM-002 — duplicate same-transaction delivery is idempotent.
    #[test_context(RenewalTestContext)]
    #[tokio::test]
    async fn test_creem_renewal_duplicate_same_transaction_is_idempotent(
        ctx: &mut RenewalTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "test_renewal_idem_secret";
        let realm_id = ctx._realm_id.clone();
        let user_id = create_test_user(ctx, &realm_id, "renewal-idem@test.com").await;
        let client_app_id = Uuid::parse_str(&ctx._client_app_id).unwrap();
        let entitlement_key = "renewal-idem";
        let external_product_id = format!("prod_creem_{}", entitlement_key);
        let ext_sub_id = format!("sub_renewal_idem_{}", generate_test_event_id());

        set_creem_webhook_secret(ctx, webhook_secret).await;
        create_recurring_mapping(ctx, &realm_id, entitlement_key, &external_product_id).await;
        create_points_wallet(ctx, user_id, &realm_id).await;

        let build_payload = |event_id: String| {
            crate::tests::helpers::webhook_helpers::build_creem_subscription_paid_renewal_with_invoice(
                &event_id,
                entitlement_key,
                &realm_id,
                user_id,
                Some(client_app_id),
                &ext_sub_id,
                &external_product_id,
                Some("tran_A"),
                Some(2500),
                Some("usd"),
            )
        };

        let first_event = generate_test_event_id();
        let response = send_webhook_with_signature(
            &app,
            &realm_id,
            build_payload(first_event.clone()),
            webhook_secret,
        )
        .await;
        assert_webhook_success(&response);

        let attempt_after_first = find_renewal_attempt_by_reference(
            ctx,
            &realm_id,
            &format!("creem_renewal:{}:{}", ext_sub_id, "tran_A"),
        )
        .await
        .expect("attempt must exist after first delivery");
        let invoice_count_after_first =
            count_invoices_by_external_id(ctx, &realm_id, "tran_A").await;
        assert_eq!(invoice_count_after_first, 1);

        // Re-delivery: NEW event_id, SAME last_transaction_id.
        let second_event = generate_test_event_id();
        let response = send_webhook_with_signature(
            &app,
            &realm_id,
            build_payload(second_event),
            webhook_secret,
        )
        .await;
        assert_webhook_success(&response);

        let attempt_after_second = find_renewal_attempt_by_reference(
            ctx,
            &realm_id,
            &format!("creem_renewal:{}:{}", ext_sub_id, "tran_A"),
        )
        .await
        .expect("attempt must still exist after re-delivery");
        assert_eq!(
            attempt_after_second.0, attempt_after_first.0,
            "duplicate delivery must resolve to the SAME attempt id (find-or-create)"
        );
        assert_eq!(
            count_renewal_attempts_by_sub(ctx, &realm_id, &ext_sub_id).await,
            1,
            "duplicate delivery must NOT create a second renewal attempt"
        );
        assert_eq!(
            count_invoices_by_external_id(ctx, &realm_id, "tran_A").await,
            invoice_count_after_first,
            "duplicate delivery must NOT create a second invoice (upsert idempotency)"
        );
    }

    // US-PM-001, US-PM-002 — distinct transactions each produce exactly one attempt + invoice.
    #[test_context(RenewalTestContext)]
    #[tokio::test]
    async fn test_creem_renewal_different_transactions_each_one_row(ctx: &mut RenewalTestContext) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "test_renewal_multi_secret";
        let realm_id = ctx._realm_id.clone();
        let user_id = create_test_user(ctx, &realm_id, "renewal-multi@test.com").await;
        let client_app_id = Uuid::parse_str(&ctx._client_app_id).unwrap();
        let entitlement_key = "renewal-multi";
        let external_product_id = format!("prod_creem_{}", entitlement_key);
        let ext_sub_id = format!("sub_renewal_multi_{}", generate_test_event_id());

        set_creem_webhook_secret(ctx, webhook_secret).await;
        create_recurring_mapping(ctx, &realm_id, entitlement_key, &external_product_id).await;
        create_points_wallet(ctx, user_id, &realm_id).await;

        let send_renewal = |tx_id: &str| {
            let event_id = generate_test_event_id();
            crate::tests::helpers::webhook_helpers::build_creem_subscription_paid_renewal_with_invoice(
                &event_id,
                entitlement_key,
                &realm_id,
                user_id,
                Some(client_app_id),
                &ext_sub_id,
                &external_product_id,
                Some(tx_id),
                Some(2500),
                Some("usd"),
            )
        };

        let response =
            send_webhook_with_signature(&app, &realm_id, send_renewal("tran_A"), webhook_secret)
                .await;
        assert_webhook_success(&response);

        let response =
            send_webhook_with_signature(&app, &realm_id, send_renewal("tran_B"), webhook_secret)
                .await;
        assert_webhook_success(&response);

        let attempt_a = find_renewal_attempt_by_reference(
            ctx,
            &realm_id,
            &format!("creem_renewal:{}:{}", ext_sub_id, "tran_A"),
        )
        .await
        .expect("attempt for tran_A must exist");
        let attempt_b = find_renewal_attempt_by_reference(
            ctx,
            &realm_id,
            &format!("creem_renewal:{}:{}", ext_sub_id, "tran_B"),
        )
        .await
        .expect("attempt for tran_B must exist");
        assert_ne!(
            attempt_a.0, attempt_b.0,
            "distinct transactions must produce distinct attempt ids"
        );
        assert_eq!(attempt_a.1, "Succeeded");
        assert_eq!(attempt_b.1, "Succeeded");
        assert_eq!(
            count_renewal_attempts_by_sub(ctx, &realm_id, &ext_sub_id).await,
            2,
            "two distinct renewal cycles => two renewal attempts"
        );

        assert_eq!(
            count_invoices_by_external_id(ctx, &realm_id, "tran_A").await,
            1
        );
        assert_eq!(
            count_invoices_by_external_id(ctx, &realm_id, "tran_B").await,
            1
        );
        let inv_a = find_invoice_by_external_id(ctx, &realm_id, "tran_A")
            .await
            .expect("invoice tran_A must exist");
        let inv_b = find_invoice_by_external_id(ctx, &realm_id, "tran_B")
            .await
            .expect("invoice tran_B must exist");
        assert_eq!(inv_a.4, Some(attempt_a.0));
        assert_eq!(inv_b.4, Some(attempt_b.0));
    }

    // US-PM-002 — first-period paid (attemptId) must not produce a tran_* renewal invoice (P0 dedup).
    #[test_context(RenewalTestContext)]
    #[tokio::test]
    async fn test_creem_first_period_paid_with_attempt_id_skips_renewal_invoice(
        ctx: &mut RenewalTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "test_renewal_first_secret";
        let realm_id = ctx._realm_id.clone();
        let user_id = create_test_user(ctx, &realm_id, "renewal-first@test.com").await;
        let client_app_id = Uuid::parse_str(&ctx._client_app_id).unwrap();
        let entitlement_key = "renewal-first";
        let external_product_id = format!("prod_creem_{}", entitlement_key);
        let ext_sub_id = format!("sub_renewal_first_{}", generate_test_event_id());

        set_creem_webhook_secret(ctx, webhook_secret).await;
        create_recurring_mapping(ctx, &realm_id, entitlement_key, &external_product_id).await;
        create_points_wallet(ctx, user_id, &realm_id).await;

        // First-period payload: attemptId in metadata routes to the first-period branch.
        let event_id = generate_test_event_id();
        let attempt_id = Uuid::now_v7();
        let period_start = chrono::Utc::now();
        let period_end = period_start + chrono::Duration::days(30);
        let payload = serde_json::json!({
            "id": event_id,
            "eventType": "subscription.paid",
            "data": {
                "object": {
                    "subscriptionId": ext_sub_id,
                    "productId": external_product_id,
                    "userId": user_id.to_string(),
                    "isRenewal": false,
                    "currentPeriodStart": period_start.to_rfc3339(),
                    "currentPeriodEnd": period_end.to_rfc3339(),
                    "status": "active",
                    "cancelAtPeriodEnd": false,
                    "metadata": {
                        "herald_entitlement_key": entitlement_key,
                        "herald_realm_id": realm_id,
                        "herald_user_id": user_id.to_string(),
                        "herald_client_app_id": client_app_id.to_string(),
                        "clientAppId": client_app_id.to_string(),
                        "attemptId": attempt_id.to_string(),
                    },
                }
            },
            "herald_entitlement_key": entitlement_key,
        });

        let response = send_webhook_with_signature(&app, &realm_id, payload, webhook_secret).await;
        // Outcome is irrelevant here (the unseeded attempt may error); only the
        // P0 dedup invariants below matter.
        let _ = response.status();

        assert_eq!(
            count_renewal_attempts_by_sub(ctx, &realm_id, &ext_sub_id).await,
            0,
            "first-period subscription.paid must NOT create a renewal payment_attempt (P0 dedup)"
        );

        assert_eq!(
            count_invoices_by_external_id_prefix(ctx, &realm_id, "tran_").await,
            0,
            "first-period subscription.paid must NOT produce a tran_* renewal invoice (P0 dedup)"
        );
    }

    // US-PM-002 — missing last_transaction_id falls back to the {ext_sub}:{period_start} key.
    #[test_context(RenewalTestContext)]
    #[tokio::test]
    async fn test_creem_renewal_missing_last_transaction_id_uses_fallback_key(
        ctx: &mut RenewalTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "test_renewal_fallback_secret";
        let realm_id = ctx._realm_id.clone();
        let user_id = create_test_user(ctx, &realm_id, "renewal-fallback@test.com").await;
        let client_app_id = Uuid::parse_str(&ctx._client_app_id).unwrap();
        let entitlement_key = "renewal-fallback";
        let external_product_id = format!("prod_creem_{}", entitlement_key);
        let ext_sub_id = format!("sub_renewal_fallback_{}", generate_test_event_id());

        set_creem_webhook_secret(ctx, webhook_secret).await;
        create_recurring_mapping(ctx, &realm_id, entitlement_key, &external_product_id).await;
        create_points_wallet(ctx, user_id, &realm_id).await;

        let event_id = generate_test_event_id();
        let payload = crate::tests::helpers::webhook_helpers::build_creem_subscription_paid_renewal_with_invoice(
            &event_id,
            entitlement_key,
            &realm_id,
            user_id,
            Some(client_app_id),
            &ext_sub_id,
            &external_product_id,
            None, // last_transaction_id absent -> fallback path
            Some(2500),
            Some("usd"),
        );

        // Production parses the same emitted period_start into the fallback key.
        let emitted_period_start = payload["data"]["object"]["currentPeriodStart"]
            .as_str()
            .expect("helper must emit currentPeriodStart")
            .to_string();

        let response = send_webhook_with_signature(&app, &realm_id, payload, webhook_secret).await;
        assert_webhook_success(&response);

        let fallback_reference = format!("creem_renewal:{}:{}", ext_sub_id, emitted_period_start);
        let attempt = find_renewal_attempt_by_reference(ctx, &realm_id, &fallback_reference)
            .await
            .expect("fallback renewal attempt should exist");
        assert_eq!(attempt.1, "Succeeded");

        let fallback_invoice_id = format!("{}:{}", ext_sub_id, emitted_period_start);
        let invoice = find_invoice_by_external_id(ctx, &realm_id, &fallback_invoice_id)
            .await
            .expect("fallback renewal invoice should exist");
        assert_eq!(invoice.1, "creem");
        assert_eq!(invoice.2, "paid");
        assert!(
            invoice.3.is_some(),
            "fallback invoice must attribute subscription_id"
        );
        assert_eq!(invoice.4, Some(attempt.0));
    }
}
