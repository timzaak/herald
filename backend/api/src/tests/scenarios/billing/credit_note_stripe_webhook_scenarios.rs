// US-IF-007, US-IF-008, US-IF-011 — Stripe credit_note.created/voided
// sync, idempotency, provider mismatch, refund-total reversal; transiently
// missing local rows must 5xx so Stripe redelivers instead of losing the note.

#[cfg(test)]
#[allow(dead_code)]
mod tests {
    use crate::tests::helpers::billing_helpers::setup_stripe_config;
    use crate::tests::schema_test_context::SchemaTestContext;
    use axum::http::StatusCode;
    use serde_json::json;
    use test_context::test_context;
    use uuid::Uuid;

    use SchemaTestContext as CreditNoteWebhookTestContext;

    fn build_stripe_credit_note_event(
        stripe_credit_note_id: &str,
        stripe_invoice_id: &str,
        realm_id: &str,
        amount: i64,
        currency: &str,
    ) -> serde_json::Value {
        json!({
            "id": format!("evt_{}", Uuid::now_v7()),
            "object": "event",
            "type": "credit_note.created",
            "api_version": "2020-08-27",
            "created": chrono::Utc::now().timestamp(),
            "data": {
                "object": {
                    "id": stripe_credit_note_id,
                    "object": "credit_note",
                    "invoice": stripe_invoice_id,
                    "total": amount,
                    "currency": currency,
                    "metadata": {
                        "realmId": realm_id
                    }
                }
            }
        })
    }

    fn build_stripe_credit_note_voided_event(
        stripe_credit_note_id: &str,
        stripe_invoice_id: &str,
        realm_id: &str,
        amount: i64,
        currency: &str,
    ) -> serde_json::Value {
        json!({
            "id": format!("evt_{}", Uuid::now_v7()),
            "object": "event",
            "type": "credit_note.voided",
            "api_version": "2020-08-27",
            "created": chrono::Utc::now().timestamp(),
            "data": {
                "object": {
                    "id": stripe_credit_note_id,
                    "object": "credit_note",
                    "invoice": stripe_invoice_id,
                    "total": amount,
                    "currency": currency,
                    "metadata": {
                        "realmId": realm_id
                    }
                }
            }
        })
    }

    async fn insert_stripe_paid_invoice(
        ctx: &CreditNoteWebhookTestContext,
        realm_id: &str,
        external_invoice_id: &str,
        total: i64,
    ) -> Uuid {
        let invoice_id = Uuid::new_v4();
        let invoice_number = format!("STR-{}", Uuid::now_v7().simple());
        let account_id = Uuid::new_v4();

        sqlx::query(
            "INSERT INTO invoice (
                id, realm_id, invoice_number, source, account_id,
                status, currency, subtotal, total,
                amount_refunded, amount_remaining,
                billing_name, seller_name,
                billing_address, seller_address,
                provider, payment_provider, external_invoice_id,
                due_date, paid_at, issued_at
            ) VALUES (
                $1, $2, $3, 'external_sync', $4,
                'paid', 'usd', $5, $5,
                0, $5,
                'Test Billing', 'Test Seller',
                NULL, NULL,
                'stripe', 'stripe', $6,
                NULL, NOW(), NOW()
            )",
        )
        .bind(invoice_id)
        .bind(realm_id)
        .bind(&invoice_number)
        .bind(account_id)
        .bind(total)
        .bind(external_invoice_id)
        .execute(&ctx.app_state.pool)
        .await
        .expect("Failed to insert Stripe paid invoice");

        invoice_id
    }

    async fn insert_manual_paid_invoice(
        ctx: &CreditNoteWebhookTestContext,
        realm_id: &str,
        external_invoice_id: &str,
        total: i64,
    ) -> Uuid {
        let invoice_id = Uuid::new_v4();
        let invoice_number = format!("MAN-{}", Uuid::now_v7().simple());
        let account_id = Uuid::new_v4();

        sqlx::query(
            "INSERT INTO invoice (
                id, realm_id, invoice_number, source, account_id,
                status, currency, subtotal, total,
                amount_refunded, amount_remaining,
                billing_name, seller_name,
                billing_address, seller_address,
                provider, payment_provider, external_invoice_id,
                due_date, paid_at, issued_at
            ) VALUES (
                $1, $2, $3, 'admin_manual', $4,
                'paid', 'usd', $5, $5,
                0, $5,
                'Test Billing', 'Test Seller',
                NULL, NULL,
                'manual', NULL, $6,
                NULL, NOW(), NOW()
            )",
        )
        .bind(invoice_id)
        .bind(realm_id)
        .bind(&invoice_number)
        .bind(account_id)
        .bind(total)
        .bind(external_invoice_id)
        .execute(&ctx.app_state.pool)
        .await
        .expect("Failed to insert manual paid invoice");

        invoice_id
    }

    async fn get_invoice_refund_fields(
        ctx: &CreditNoteWebhookTestContext,
        invoice_id: Uuid,
    ) -> (i64, i64) {
        let row: (i64, i64) =
            sqlx::query_as("SELECT amount_refunded, amount_remaining FROM invoice WHERE id = $1")
                .bind(invoice_id)
                .fetch_one(&ctx.app_state.pool)
                .await
                .unwrap();
        row
    }

    async fn count_credit_notes_by_external_id(
        ctx: &CreditNoteWebhookTestContext,
        external_credit_note_id: &str,
    ) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM credit_note WHERE external_credit_note_id = $1")
            .bind(external_credit_note_id)
            .fetch_one(&ctx.app_state.pool)
            .await
            .unwrap()
    }

    async fn count_credit_notes_for_invoice(
        ctx: &CreditNoteWebhookTestContext,
        invoice_id: Uuid,
    ) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM credit_note WHERE invoice_id = $1")
            .bind(invoice_id)
            .fetch_one(&ctx.app_state.pool)
            .await
            .unwrap()
    }

    async fn count_charge_refunded_events(ctx: &CreditNoteWebhookTestContext) -> i64 {
        sqlx::query_scalar(
            "SELECT COUNT(*) FROM payment_event WHERE event_type = 'charge.refunded'",
        )
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap()
    }

    async fn get_invoice_status(ctx: &CreditNoteWebhookTestContext, invoice_id: Uuid) -> String {
        sqlx::query_scalar("SELECT status FROM invoice WHERE id = $1")
            .bind(invoice_id)
            .fetch_one(&ctx.app_state.pool)
            .await
            .unwrap()
    }

    // Test: Normal Sync (US-IF-007 scenario 1)
    // User Story: docs/user-stories/billing/invoice-fallback.md
    // Covers: US-IF-007 scenario 1, US-IF-008 scenario 1
    //      external_credit_note_id set

    #[test_context(CreditNoteWebhookTestContext)]
    #[tokio::test]
    async fn test_stripe_credit_note_created_syncs_to_herald(
        ctx: &mut CreditNoteWebhookTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "whsec_test_cn_sync";
        let realm_id = ctx._realm_id.clone();
        let stripe_invoice_id = format!("in_test_cn_sync_{}", Uuid::now_v7());
        let stripe_credit_note_id = format!("cn_test_sync_{}", Uuid::now_v7());

        setup_stripe_config(ctx, &realm_id, "sk_test_key", webhook_secret).await;

        let invoice_id =
            insert_stripe_paid_invoice(ctx, &realm_id, &stripe_invoice_id, 10000).await;

        let payload = build_stripe_credit_note_event(
            &stripe_credit_note_id,
            &stripe_invoice_id,
            &realm_id,
            3000,
            "usd",
        );

        let response = crate::tests::helpers::webhook_helpers::send_stripe_webhook_with_signature(
            &app,
            &realm_id,
            payload,
            webhook_secret,
        )
        .await;

        assert_eq!(response.status(), StatusCode::OK);

        assert_eq!(
            count_credit_notes_by_external_id(ctx, &stripe_credit_note_id).await,
            1,
            "Expected exactly one credit note for the external_credit_note_id"
        );

        let source: String =
            sqlx::query_scalar("SELECT source FROM credit_note WHERE external_credit_note_id = $1")
                .bind(&stripe_credit_note_id)
                .fetch_one(&ctx.app_state.pool)
                .await
                .unwrap();
        assert_eq!(source, "stripe", "credit note source should be stripe");

        let (amount_refunded, amount_remaining) = get_invoice_refund_fields(ctx, invoice_id).await;
        assert_eq!(
            amount_refunded, 3000,
            "amount_refunded should be 3000 after a 3000 refund"
        );
        assert_eq!(
            amount_remaining, 7000,
            "amount_remaining should be 7000 (= 10000 - 3000)"
        );
    }

    // Test: Idempotency (US-IF-007 scenario 5)
    // User Story: docs/user-stories/billing/invoice-fallback.md
    // Covers: US-IF-007 scenario 5

    #[test_context(CreditNoteWebhookTestContext)]
    #[tokio::test]
    async fn test_stripe_credit_note_idempotent(ctx: &mut CreditNoteWebhookTestContext) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "whsec_test_cn_idem";
        let realm_id = ctx._realm_id.clone();
        let stripe_invoice_id = format!("in_test_cn_idem_{}", Uuid::now_v7());
        let stripe_credit_note_id = format!("cn_test_idem_{}", Uuid::now_v7());

        setup_stripe_config(ctx, &realm_id, "sk_test_key", webhook_secret).await;

        let invoice_id =
            insert_stripe_paid_invoice(ctx, &realm_id, &stripe_invoice_id, 10000).await;

        let payload1 = build_stripe_credit_note_event(
            &stripe_credit_note_id,
            &stripe_invoice_id,
            &realm_id,
            3000,
            "usd",
        );

        let response1 = crate::tests::helpers::webhook_helpers::send_stripe_webhook_with_signature(
            &app,
            &realm_id,
            payload1,
            webhook_secret,
        )
        .await;
        assert_eq!(response1.status(), StatusCode::OK);

        assert_eq!(
            count_credit_notes_by_external_id(ctx, &stripe_credit_note_id).await,
            1
        );
        let (refunded_after_first, _) = get_invoice_refund_fields(ctx, invoice_id).await;
        assert_eq!(refunded_after_first, 3000);

        let payload2 = build_stripe_credit_note_event(
            &stripe_credit_note_id,
            &stripe_invoice_id,
            &realm_id,
            3000,
            "usd",
        );

        let response2 = crate::tests::helpers::webhook_helpers::send_stripe_webhook_with_signature(
            &app,
            &realm_id,
            payload2,
            webhook_secret,
        )
        .await;
        assert_eq!(response2.status(), StatusCode::OK);

        assert_eq!(
            count_credit_notes_by_external_id(ctx, &stripe_credit_note_id).await,
            1,
            "Idempotent send must not create a second credit note"
        );

        let (refunded_after_second, _) = get_invoice_refund_fields(ctx, invoice_id).await;
        assert_eq!(
            refunded_after_second, 3000,
            "amount_refunded must not be double-counted on idempotent send"
        );
    }

    // Test: Unsynced Invoice -> 5xx for Stripe Redelivery
    // A `credit_note.created` event can arrive before the `invoice.paid` event
    // that syncs the parent invoice (a transient ordering race). Returning 5xx
    // makes Stripe redeliver so the credit note is applied once the invoice
    // syncs. Acking with 200 (warn + skip) would mark the event delivered and
    // the credit note would be permanently lost. See commit aa06d53d.

    #[test_context(CreditNoteWebhookTestContext)]
    #[tokio::test]
    async fn test_stripe_credit_note_missing_invoice_triggers_retry(
        ctx: &mut CreditNoteWebhookTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "whsec_test_cn_missing";
        let realm_id = ctx._realm_id.clone();
        let stripe_invoice_id = format!("in_test_cn_missing_{}", Uuid::now_v7());
        let stripe_credit_note_id = format!("cn_test_missing_{}", Uuid::now_v7());

        setup_stripe_config(ctx, &realm_id, "sk_test_key", webhook_secret).await;

        let payload = build_stripe_credit_note_event(
            &stripe_credit_note_id,
            &stripe_invoice_id,
            &realm_id,
            3000,
            "usd",
        );

        let response = crate::tests::helpers::webhook_helpers::send_stripe_webhook_with_signature(
            &app,
            &realm_id,
            payload,
            webhook_secret,
        )
        .await;

        assert!(
            response.status().is_server_error(),
            "Unsynced invoice must return 5xx to trigger Stripe redelivery, got {}",
            response.status()
        );

        assert_eq!(
            count_credit_notes_by_external_id(ctx, &stripe_credit_note_id).await,
            0,
            "No credit note should be created while the invoice is not yet synced"
        );
    }

    // Test: Provider Mismatch Warn + Skip (US-IF-007 edge case)
    // User Story: docs/user-stories/billing/invoice-fallback.md
    // Covers: US-IF-007 edge case -- provider mismatch
    //        and external_invoice_id matching the value in the webhook

    #[test_context(CreditNoteWebhookTestContext)]
    #[tokio::test]
    async fn test_stripe_credit_note_provider_mismatch_warns_and_skips(
        ctx: &mut CreditNoteWebhookTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "whsec_test_cn_mismatch";
        let realm_id = ctx._realm_id.clone();
        let external_invoice_id = format!("in_test_cn_mismatch_{}", Uuid::now_v7());
        let stripe_credit_note_id = format!("cn_test_mismatch_{}", Uuid::now_v7());

        setup_stripe_config(ctx, &realm_id, "sk_test_key", webhook_secret).await;

        let invoice_id =
            insert_manual_paid_invoice(ctx, &realm_id, &external_invoice_id, 10000).await;

        let payload = build_stripe_credit_note_event(
            &stripe_credit_note_id,
            &external_invoice_id,
            &realm_id,
            3000,
            "usd",
        );

        let response = crate::tests::helpers::webhook_helpers::send_stripe_webhook_with_signature(
            &app,
            &realm_id,
            payload,
            webhook_secret,
        )
        .await;

        assert_eq!(
            response.status(),
            StatusCode::OK,
            "Provider mismatch must not fail the webhook (warn + skip)"
        );

        assert_eq!(
            count_credit_notes_for_invoice(ctx, invoice_id).await,
            0,
            "No credit note should be created when invoice provider is not stripe"
        );
        assert_eq!(
            count_credit_notes_by_external_id(ctx, &stripe_credit_note_id).await,
            0,
            "No credit note should be created for the external_credit_note_id"
        );
    }

    // Test: Partial Refunds Accumulate (US-IF-007 scenario 2)
    // User Story: docs/user-stories/billing/invoice-fallback.md
    // Covers: US-IF-007 scenario 2
    //       with amount = 2000 (different stripe_credit_note_id)

    #[test_context(CreditNoteWebhookTestContext)]
    #[tokio::test]
    async fn test_stripe_credit_note_partial_refunds_accumulate(
        ctx: &mut CreditNoteWebhookTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "whsec_test_cn_partial";
        let realm_id = ctx._realm_id.clone();
        let stripe_invoice_id = format!("in_test_cn_partial_{}", Uuid::now_v7());
        let stripe_credit_note_id_1 = format!("cn_test_partial_1_{}", Uuid::now_v7());
        let stripe_credit_note_id_2 = format!("cn_test_partial_2_{}", Uuid::now_v7());

        setup_stripe_config(ctx, &realm_id, "sk_test_key", webhook_secret).await;

        let invoice_id =
            insert_stripe_paid_invoice(ctx, &realm_id, &stripe_invoice_id, 10000).await;

        let payload1 = build_stripe_credit_note_event(
            &stripe_credit_note_id_1,
            &stripe_invoice_id,
            &realm_id,
            3000,
            "usd",
        );

        let response1 = crate::tests::helpers::webhook_helpers::send_stripe_webhook_with_signature(
            &app,
            &realm_id,
            payload1,
            webhook_secret,
        )
        .await;
        assert_eq!(response1.status(), StatusCode::OK);

        let payload2 = build_stripe_credit_note_event(
            &stripe_credit_note_id_2,
            &stripe_invoice_id,
            &realm_id,
            2000,
            "usd",
        );

        let response2 = crate::tests::helpers::webhook_helpers::send_stripe_webhook_with_signature(
            &app,
            &realm_id,
            payload2,
            webhook_secret,
        )
        .await;
        assert_eq!(response2.status(), StatusCode::OK);

        assert_eq!(
            count_credit_notes_for_invoice(ctx, invoice_id).await,
            2,
            "Expected two credit notes after two partial refund webhooks"
        );

        let (amount_refunded, amount_remaining) = get_invoice_refund_fields(ctx, invoice_id).await;
        assert_eq!(
            amount_refunded, 5000,
            "amount_refunded should accumulate to 5000"
        );
        assert_eq!(
            amount_remaining, 5000,
            "amount_remaining should be 5000 (= 10000 - 5000)"
        );
    }

    // Test: Invoice Status Unchanged (US-IF-007 scenario 3)
    // User Story: docs/user-stories/billing/invoice-fallback.md
    // Covers: US-IF-007 scenario 3

    #[test_context(CreditNoteWebhookTestContext)]
    #[tokio::test]
    async fn test_stripe_credit_note_does_not_change_invoice_status(
        ctx: &mut CreditNoteWebhookTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "whsec_test_cn_status";
        let realm_id = ctx._realm_id.clone();
        let stripe_invoice_id = format!("in_test_cn_status_{}", Uuid::now_v7());
        let stripe_credit_note_id = format!("cn_test_status_{}", Uuid::now_v7());

        setup_stripe_config(ctx, &realm_id, "sk_test_key", webhook_secret).await;

        let invoice_id =
            insert_stripe_paid_invoice(ctx, &realm_id, &stripe_invoice_id, 10000).await;

        assert_eq!(get_invoice_status(ctx, invoice_id).await, "paid");

        let payload = build_stripe_credit_note_event(
            &stripe_credit_note_id,
            &stripe_invoice_id,
            &realm_id,
            3000,
            "usd",
        );

        let response = crate::tests::helpers::webhook_helpers::send_stripe_webhook_with_signature(
            &app,
            &realm_id,
            payload,
            webhook_secret,
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);

        assert_eq!(
            get_invoice_status(ctx, invoice_id).await,
            "paid",
            "credit_note.created must not change invoice status"
        );
    }

    // Test: No Point Clawback Side Effect (US-IF-007 scenario 4)
    // User Story: docs/user-stories/billing/invoice-fallback.md
    // Covers: US-IF-007 scenario 4
    //      was created as a side effect of processing this credit_note.created
    //      event (the count before and after is identical).
    // This validates that credit_note.created processing is independent from
    // charge.refunded and does not duplicate point clawback.

    #[test_context(CreditNoteWebhookTestContext)]
    #[tokio::test]
    async fn test_stripe_credit_note_does_not_trigger_point_clawback(
        ctx: &mut CreditNoteWebhookTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "whsec_test_cn_no_clawback";
        let realm_id = ctx._realm_id.clone();
        let stripe_invoice_id = format!("in_test_cn_no_clawback_{}", Uuid::now_v7());
        let stripe_credit_note_id = format!("cn_test_no_clawback_{}", Uuid::now_v7());

        setup_stripe_config(ctx, &realm_id, "sk_test_key", webhook_secret).await;

        let _invoice_id =
            insert_stripe_paid_invoice(ctx, &realm_id, &stripe_invoice_id, 10000).await;

        let charge_refunded_before = count_charge_refunded_events(ctx).await;

        let payload = build_stripe_credit_note_event(
            &stripe_credit_note_id,
            &stripe_invoice_id,
            &realm_id,
            3000,
            "usd",
        );

        let response = crate::tests::helpers::webhook_helpers::send_stripe_webhook_with_signature(
            &app,
            &realm_id,
            payload,
            webhook_secret,
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);

        assert_eq!(
            count_credit_notes_by_external_id(ctx, &stripe_credit_note_id).await,
            1,
            "Credit note should be created successfully"
        );

        let charge_refunded_after = count_charge_refunded_events(ctx).await;
        assert_eq!(
            charge_refunded_after, charge_refunded_before,
            "credit_note.created must not trigger a charge.refunded payment_event side effect"
        );
    }

    // Test: credit_note.voided Reverses Invoice Refund Totals (US-IF-011 scenario 1)
    // User Story: docs/user-stories/billing/invoice-fallback.md (US-IF-007~011)
    // Covers: US-IF-011 scenario 1 -- voiding MUST restore remaining payable
    //        for amount = 3000, so amount_refunded = 3000 / amount_remaining = 7000

    #[test_context(CreditNoteWebhookTestContext)]
    #[tokio::test]
    async fn test_stripe_credit_note_voided_reverses_amounts(
        ctx: &mut CreditNoteWebhookTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "whsec_test_cn_void_reverses";
        let realm_id = ctx._realm_id.clone();
        let stripe_invoice_id = format!("in_test_cn_void_reverses_{}", Uuid::now_v7());
        let stripe_credit_note_id = format!("cn_test_void_reverses_{}", Uuid::now_v7());

        setup_stripe_config(ctx, &realm_id, "sk_test_key", webhook_secret).await;

        let invoice_id =
            insert_stripe_paid_invoice(ctx, &realm_id, &stripe_invoice_id, 10000).await;

        let created_payload = build_stripe_credit_note_event(
            &stripe_credit_note_id,
            &stripe_invoice_id,
            &realm_id,
            3000,
            "usd",
        );
        let created_response =
            crate::tests::helpers::webhook_helpers::send_stripe_webhook_with_signature(
                &app,
                &realm_id,
                created_payload,
                webhook_secret,
            )
            .await;
        assert_eq!(
            created_response.status(),
            StatusCode::OK,
            "credit_note.created must succeed before voided is applied"
        );

        let (refunded_after_created, remaining_after_created) =
            get_invoice_refund_fields(ctx, invoice_id).await;
        assert_eq!(refunded_after_created, 3000);
        assert_eq!(remaining_after_created, 7000);

        let voided_payload = build_stripe_credit_note_voided_event(
            &stripe_credit_note_id,
            &stripe_invoice_id,
            &realm_id,
            3000,
            "usd",
        );
        let voided_response =
            crate::tests::helpers::webhook_helpers::send_stripe_webhook_with_signature(
                &app,
                &realm_id,
                voided_payload,
                webhook_secret,
            )
            .await;

        assert_eq!(
            voided_response.status(),
            StatusCode::OK,
            "credit_note.voided for an existing active credit note must return 200"
        );

        let status: String =
            sqlx::query_scalar("SELECT status FROM credit_note WHERE external_credit_note_id = $1")
                .bind(&stripe_credit_note_id)
                .fetch_one(&ctx.app_state.pool)
                .await
                .unwrap();
        assert_eq!(
            status, "voided",
            "voided webhook must mark the credit note status as voided"
        );

        let (amount_refunded, amount_remaining) = get_invoice_refund_fields(ctx, invoice_id).await;
        assert_eq!(
            amount_refunded, 0,
            "amount_refunded must be restored to 0 after voiding the credit note"
        );
        assert_eq!(
            amount_remaining, 10000,
            "amount_remaining must be restored to 10000 (= original total) after voiding"
        );

        assert_eq!(
            get_invoice_status(ctx, invoice_id).await,
            "paid",
            "credit_note.voided must not change invoice main status"
        );
    }

    // Test: credit_note.voided Is Idempotent (US-IF-011 scenario 2)
    // User Story: docs/user-stories/billing/invoice-fallback.md (US-IF-007~011)
    // Covers: US-IF-011 scenario 2 -- duplicate voided events must not double-roll-back
    //      (not rolled back a second time)

    #[test_context(CreditNoteWebhookTestContext)]
    #[tokio::test]
    async fn test_stripe_credit_note_voided_is_idempotent(ctx: &mut CreditNoteWebhookTestContext) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "whsec_test_cn_void_idem";
        let realm_id = ctx._realm_id.clone();
        let stripe_invoice_id = format!("in_test_cn_void_idem_{}", Uuid::now_v7());
        let stripe_credit_note_id = format!("cn_test_void_idem_{}", Uuid::now_v7());

        setup_stripe_config(ctx, &realm_id, "sk_test_key", webhook_secret).await;

        let invoice_id =
            insert_stripe_paid_invoice(ctx, &realm_id, &stripe_invoice_id, 10000).await;

        let created_payload = build_stripe_credit_note_event(
            &stripe_credit_note_id,
            &stripe_invoice_id,
            &realm_id,
            3000,
            "usd",
        );
        let created_response =
            crate::tests::helpers::webhook_helpers::send_stripe_webhook_with_signature(
                &app,
                &realm_id,
                created_payload,
                webhook_secret,
            )
            .await;
        assert_eq!(created_response.status(), StatusCode::OK);

        let voided_payload_1 = build_stripe_credit_note_voided_event(
            &stripe_credit_note_id,
            &stripe_invoice_id,
            &realm_id,
            3000,
            "usd",
        );
        let voided_response_1 =
            crate::tests::helpers::webhook_helpers::send_stripe_webhook_with_signature(
                &app,
                &realm_id,
                voided_payload_1,
                webhook_secret,
            )
            .await;
        assert_eq!(
            voided_response_1.status(),
            StatusCode::OK,
            "first voided must succeed and roll back the refund totals"
        );

        let (refunded_after_first, remaining_after_first) =
            get_invoice_refund_fields(ctx, invoice_id).await;

        let voided_payload_2 = build_stripe_credit_note_voided_event(
            &stripe_credit_note_id,
            &stripe_invoice_id,
            &realm_id,
            3000,
            "usd",
        );
        let voided_response_2 =
            crate::tests::helpers::webhook_helpers::send_stripe_webhook_with_signature(
                &app,
                &realm_id,
                voided_payload_2,
                webhook_secret,
            )
            .await;
        assert_eq!(
            voided_response_2.status(),
            StatusCode::OK,
            "duplicate voided must not error (idempotent no-op)"
        );

        let (refunded_after_second, remaining_after_second) =
            get_invoice_refund_fields(ctx, invoice_id).await;
        assert_eq!(
            refunded_after_second, refunded_after_first,
            "duplicate voided must not roll back amount_refunded a second time"
        );
        assert_eq!(
            remaining_after_second, remaining_after_first,
            "duplicate voided must not increase amount_remaining a second time"
        );

        let status: String =
            sqlx::query_scalar("SELECT status FROM credit_note WHERE external_credit_note_id = $1")
                .bind(&stripe_credit_note_id)
                .fetch_one(&ctx.app_state.pool)
                .await
                .unwrap();
        assert_eq!(status, "voided");

        assert_eq!(
            count_credit_notes_by_external_id(ctx, &stripe_credit_note_id).await,
            1,
            "duplicate voided must not create a second credit note record"
        );
    }

    // Test: credit_note.voided Missing Local Credit Note -> 5xx for Redelivery
    //       (US-IF-011 scenario 3)
    // User Story: docs/user-stories/billing/invoice-fallback.md (US-IF-007~011)
    // Covers: US-IF-011 scenario 3 -- out-of-order (create arrives late) must
    //         error so Stripe redelivers the voided event rather than silently
    //         dropping the credit note.

    #[test_context(CreditNoteWebhookTestContext)]
    #[tokio::test]
    async fn test_stripe_credit_note_voided_missing_returns_error_for_redelivery(
        ctx: &mut CreditNoteWebhookTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "whsec_test_cn_void_missing";
        let realm_id = ctx._realm_id.clone();
        let stripe_invoice_id = format!("in_test_cn_void_missing_{}", Uuid::now_v7());
        let stripe_credit_note_id = format!("cn_test_void_missing_{}", Uuid::now_v7());

        setup_stripe_config(ctx, &realm_id, "sk_test_key", webhook_secret).await;

        let _invoice_id =
            insert_stripe_paid_invoice(ctx, &realm_id, &stripe_invoice_id, 10000).await;

        let voided_payload = build_stripe_credit_note_voided_event(
            &stripe_credit_note_id,
            &stripe_invoice_id,
            &realm_id,
            3000,
            "usd",
        );

        let response = crate::tests::helpers::webhook_helpers::send_stripe_webhook_with_signature(
            &app,
            &realm_id,
            voided_payload,
            webhook_secret,
        )
        .await;

        assert!(
            response.status().is_server_error(),
            "Missing local credit note must return 5xx to trigger Stripe redelivery, got {}",
            response.status()
        );

        assert_eq!(
            count_credit_notes_by_external_id(ctx, &stripe_credit_note_id).await,
            0,
            "voided for a missing credit note must not create a new credit note record"
        );
    }
    #[test_context(CreditNoteWebhookTestContext)]
    #[tokio::test]
    async fn dream_check_credit_note_update_does_not_double_refund(
        ctx: &mut CreditNoteWebhookTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let realm = ctx._realm_id.clone();
        let secret = "whsec_dream_update";
        setup_stripe_config(ctx, &realm, "sk_test_key", secret).await;
        let external_invoice = format!("in_{}", Uuid::now_v7());
        let external_note = format!("cn_{}", Uuid::now_v7());
        let invoice = insert_stripe_paid_invoice(ctx, &realm, &external_invoice, 10000).await;
        for event_type in [
            "credit_note.created",
            "credit_note.updated",
            "credit_note.updated",
        ] {
            let mut payload = build_stripe_credit_note_event(
                &external_note,
                &external_invoice,
                &realm,
                3000,
                "usd",
            );
            payload["type"] = json!(event_type);
            payload["data"]["object"]["memo"] = json!(event_type);
            let response =
                crate::tests::helpers::webhook_helpers::send_stripe_webhook_with_signature(
                    &app, &realm, payload, secret,
                )
                .await;
            assert_eq!(response.status(), StatusCode::OK);
        }
        let memo: Option<String> =
            sqlx::query_scalar("SELECT memo FROM credit_note WHERE external_credit_note_id = $1")
                .bind(&external_note)
                .fetch_one(&ctx.app_state.pool)
                .await
                .unwrap();
        assert_eq!(memo.as_deref(), Some("credit_note.updated"));
        assert_eq!(
            get_invoice_refund_fields(ctx, invoice).await,
            (3000, 7000),
            "updates must never apply the refund twice"
        );
    }
}
