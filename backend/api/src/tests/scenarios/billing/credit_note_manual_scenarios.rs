// US-IF-010, US-IF-008 — manual credit notes + void guard: an active credit
// note blocks invoice voiding (409); voided ones do not.

#[cfg(test)]
mod tests {
    use crate::tests::helpers::*;
    use crate::tests::schema_test_context::SchemaTestContext;
    use axum::{
        body::Body,
        http::{Request, StatusCode},
    };
    use chrono::Datelike;
    use serde_json::json;
    use test_context::test_context;
    use tower::ServiceExt;
    use uuid::Uuid;

    use SchemaTestContext as CreditNoteTestContext;

    async fn parse_body(body: axum::body::Body) -> serde_json::Value {
        let bytes = axum::body::to_bytes(body, usize::MAX).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    async fn ensure_test_account(ctx: &CreditNoteTestContext, realm_id: &str) -> Uuid {
        let account_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO account (id, realm_id, email, password, status)
             VALUES ($1, $2, $3, $4, 1)
             ON CONFLICT (id) DO NOTHING",
        )
        .bind(account_id)
        .bind(realm_id)
        .bind(format!("credit-note-test-{}@example.com", account_id))
        .bind("$2a$12$dummy_hash")
        .execute(&ctx.app_state.pool)
        .await
        .unwrap();
        account_id
    }

    async fn create_draft_invoice(
        app: &axum::Router,
        token: &str,
        _realm_id: &str,
        account_id: Uuid,
        unit_price: i64,
    ) -> serde_json::Value {
        let payload = json!({
            "accountId": account_id.to_string(),
            "currency": "USD",
            "lineItems": [
                {
                    "name": "Refundable Service",
                    "quantity": "1",
                    "unitPrice": unit_price,
                }
            ],
            "billingName": "Credit Note Client",
            "billingAddress": "123 Test St",
            "billingEmail": "billing@test.com",
            "billingTaxId": "TAX-001",
            "sellerName": "Test Seller Inc.",
            "sellerAddress": "456 Seller Ave",
            "sellerTaxId": "SELLER-TAX-001",
            "dueDate": "2099-12-31",
        });

        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/bill/invoices".to_string())
                    .header("content-type", "application/json")
                    .header("authorization", format!("Bearer {}", token))
                    .body(Body::from(payload.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::CREATED);
        parse_body(response.into_body()).await
    }

    async fn create_paid_manual_invoice(
        app: &axum::Router,
        token: &str,
        realm_id: &str,
        account_id: Uuid,
        total_amount: i64,
    ) -> serde_json::Value {
        let draft = create_draft_invoice(app, token, realm_id, account_id, total_amount).await;
        let invoice_id = draft["id"].as_str().unwrap();

        let issue_response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/bill/invoices/{}/issue", invoice_id))
                    .header("content-type", "application/json")
                    .header("authorization", format!("Bearer {}", token))
                    .body(Body::from(json!({}).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(issue_response.status(), StatusCode::OK);

        let paid_response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/bill/invoices/{}/mark-paid", invoice_id))
                    .header("content-type", "application/json")
                    .header("authorization", format!("Bearer {}", token))
                    .body(Body::from(json!({}).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(paid_response.status(), StatusCode::OK);
        parse_body(paid_response.into_body()).await
    }

    async fn create_credit_note(
        app: &axum::Router,
        token: &str,
        _realm_id: &str,
        invoice_id: &str,
        amount: i64,
        memo: &str,
    ) -> axum::response::Response {
        let payload = json!({
            "amount": amount,
            "memo": memo,
        });

        app.clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/bill/invoices/{}/credit-notes", invoice_id))
                    .header("content-type", "application/json")
                    .header("authorization", format!("Bearer {}", token))
                    .body(Body::from(payload.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap()
    }

    async fn void_invoice(
        app: &axum::Router,
        token: &str,
        _realm_id: &str,
        invoice_id: &str,
    ) -> axum::response::Response {
        app.clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/bill/invoices/{}/void", invoice_id))
                    .header("content-type", "application/json")
                    .header("authorization", format!("Bearer {}", token))
                    .body(Body::from(json!({}).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap()
    }

    async fn get_invoice_status_and_refund_fields(
        ctx: &CreditNoteTestContext,
        invoice_id: &str,
    ) -> (String, i64, i64) {
        let row: (String, i64, i64) = sqlx::query_as(
            "SELECT status, amount_refunded, amount_remaining FROM invoice WHERE id = $1",
        )
        .bind(Uuid::parse_str(invoice_id).unwrap())
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();
        row
    }

    // API-created invoices are always provider=manual; insert Stripe rows directly for mismatch scenarios.
    async fn insert_stripe_paid_invoice_via_sql(
        ctx: &CreditNoteTestContext,
        realm_id: &str,
        account_id: Uuid,
        total: i64,
    ) -> Uuid {
        let invoice_id = Uuid::now_v7();
        let year = chrono::Utc::now().year();
        let seq: i64 = sqlx::query_scalar(
            "INSERT INTO invoice_number_counter (realm_id, year, next_seq, updated_at)
             VALUES ($1, $2, 2, NOW())
             ON CONFLICT (realm_id, year) DO UPDATE SET next_seq = invoice_number_counter.next_seq + 1, updated_at = NOW()
             RETURNING next_seq - 1",
        )
        .bind(realm_id)
        .bind(year)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();

        let invoice_number = format!("INV-{}-{:04}", year, seq);

        sqlx::query(
            "INSERT INTO invoice (
                id, realm_id, invoice_number, source, account_id,
                status, currency, subtotal, discount_amount, tax_amount, shipping_amount, total,
                amount_refunded, amount_remaining,
                provider, payment_provider, external_invoice_id,
                billing_name, billing_address, billing_tax_id,
                seller_name, seller_address, seller_tax_id,
                due_date, paid_at, created_at, updated_at
            ) VALUES (
                $1, $2, $3, 'external_sync', $4,
                'paid', 'USD', $5, 0, 0, 0, $5,
                0, $5,
                'stripe', 'stripe', $6,
                'Stripe Client', '123 Stripe St', 'TAX-STRIPE-001',
                'Seller Inc', '456 Seller Ave', 'SELLER-TAX-001',
                CURRENT_DATE + INTERVAL '30 days', NOW(), NOW(), NOW()
            )",
        )
        .bind(invoice_id)
        .bind(realm_id)
        .bind(&invoice_number)
        .bind(account_id)
        .bind(total)
        .bind(format!("in_stripe_{}", invoice_id))
        .execute(&ctx.app_state.pool)
        .await
        .unwrap();

        invoice_id
    }

    // US-IF-010 s1, US-IF-008 s1 — 201 with source=manual + refund fields updated.
    #[test_context(CreditNoteTestContext)]
    #[tokio::test]
    async fn test_manual_credit_note_normal_creation(ctx: &mut CreditNoteTestContext) {
        let app = ctx.create_unified_test_router();
        let realm_id = ctx._realm_id.clone();
        let (admin_token, admin_user_id) =
            setup_billing_admin_session_with_user(ctx, "cn-normal@test.com").await;
        let account_id = ensure_test_account(ctx, &realm_id).await;

        let paid_invoice =
            create_paid_manual_invoice(&app, &admin_token, &realm_id, account_id, 10000).await;
        assert_eq!(paid_invoice["status"], "paid");
        assert_eq!(paid_invoice["total"], 10000);
        let invoice_id = paid_invoice["id"].as_str().unwrap();

        let response = create_credit_note(
            &app,
            &admin_token,
            &realm_id,
            invoice_id,
            3000,
            "Partial refund",
        )
        .await;

        assert_eq!(response.status(), StatusCode::CREATED);
        let body = parse_body(response.into_body()).await;

        assert_eq!(body["amount"], 3000);
        assert_eq!(body["source"], "manual");
        assert_eq!(body["memo"], "Partial refund");
        assert_eq!(body["currency"], "USD");
        assert_eq!(body["createdByUserId"], admin_user_id.to_string());
        assert!(
            body["id"].is_string(),
            "credit note id should be a string UUID"
        );

        let detail_response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri(format!("/api/bill/invoices/{}", invoice_id))
                    .header("authorization", format!("Bearer {}", admin_token))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(detail_response.status(), StatusCode::OK);
        let detail = parse_body(detail_response.into_body()).await;

        assert_eq!(detail["amountRefunded"], 3000);
        assert_eq!(detail["amountRemaining"], 7000);

        let credit_notes = detail["creditNotes"].as_array().unwrap();
        assert_eq!(credit_notes.len(), 1);
        assert_eq!(credit_notes[0]["amount"], 3000);
        assert_eq!(credit_notes[0]["source"], "manual");
    }

    #[test_context(CreditNoteTestContext)]
    #[tokio::test]
    async fn test_manual_credit_note_amount_overflow_rejected(ctx: &mut CreditNoteTestContext) {
        let app = ctx.create_unified_test_router();
        let realm_id = ctx._realm_id.clone();
        let admin_token = setup_billing_admin_session(ctx, "cn-overflow@test.com").await;
        let account_id = ensure_test_account(ctx, &realm_id).await;

        let paid_invoice =
            create_paid_manual_invoice(&app, &admin_token, &realm_id, account_id, 10000).await;
        let invoice_id = paid_invoice["id"].as_str().unwrap();

        let first = create_credit_note(
            &app,
            &admin_token,
            &realm_id,
            invoice_id,
            8000,
            "First partial refund",
        )
        .await;
        assert_eq!(first.status(), StatusCode::CREATED);

        let response = create_credit_note(
            &app,
            &admin_token,
            &realm_id,
            invoice_id,
            3000,
            "Overflow attempt",
        )
        .await;

        assert_eq!(
            response.status(),
            StatusCode::BAD_REQUEST,
            "Expected 400 when refund amount exceeds remaining payable"
        );

        let body = parse_body(response.into_body()).await;
        let message = body["message"]
            .as_str()
            .unwrap_or_else(|| body["error"].as_str().unwrap_or(""));
        assert!(
            message.contains("exceeds")
                || message.contains("remaining")
                || message.contains("payable"),
            "Expected error message about exceeding remaining payable, got: {}",
            message
        );
    }

    #[test_context(CreditNoteTestContext)]
    #[tokio::test]
    async fn test_manual_credit_note_provider_mismatch_rejected(ctx: &mut CreditNoteTestContext) {
        let app = ctx.create_unified_test_router();
        let realm_id = ctx._realm_id.clone();
        let admin_token = setup_billing_admin_session(ctx, "cn-mismatch@test.com").await;
        let account_id = ensure_test_account(ctx, &realm_id).await;

        let stripe_invoice_id =
            insert_stripe_paid_invoice_via_sql(ctx, &realm_id, account_id, 10000).await;

        let response = create_credit_note(
            &app,
            &admin_token,
            &realm_id,
            &stripe_invoice_id.to_string(),
            1000,
            "Attempt on Stripe invoice",
        )
        .await;

        assert_eq!(
            response.status(),
            StatusCode::FORBIDDEN,
            "Expected 403 when recording manual credit note on a non-manual provider invoice"
        );

        let body = parse_body(response.into_body()).await;
        let message = body["message"]
            .as_str()
            .unwrap_or_else(|| body["error"].as_str().unwrap_or(""));
        assert!(
            message.contains("externally") || message.contains("provider"),
            "Expected error message about external refund management, got: {}",
            message
        );
    }

    #[test_context(CreditNoteTestContext)]
    #[tokio::test]
    async fn test_manual_credit_note_non_paid_rejected(ctx: &mut CreditNoteTestContext) {
        let app = ctx.create_unified_test_router();
        let realm_id = ctx._realm_id.clone();
        let admin_token = setup_billing_admin_session(ctx, "cn-nonpaid@test.com").await;
        let account_id = ensure_test_account(ctx, &realm_id).await;

        let draft_invoice =
            create_draft_invoice(&app, &admin_token, &realm_id, account_id, 10000).await;
        assert_eq!(draft_invoice["status"], "draft");
        let invoice_id = draft_invoice["id"].as_str().unwrap();

        let response = create_credit_note(
            &app,
            &admin_token,
            &realm_id,
            invoice_id,
            1000,
            "Attempt on draft",
        )
        .await;

        assert_eq!(
            response.status(),
            StatusCode::BAD_REQUEST,
            "Expected 400 when recording credit note on a non-paid invoice"
        );

        let body = parse_body(response.into_body()).await;
        let message = body["message"]
            .as_str()
            .unwrap_or_else(|| body["error"].as_str().unwrap_or(""));
        assert!(
            message.contains("paid") || message.contains("refund"),
            "Expected error message about paid-only refund recording, got: {}",
            message
        );
    }

    #[test_context(CreditNoteTestContext)]
    #[tokio::test]
    async fn test_manual_credit_note_partial_refund_accumulation(ctx: &mut CreditNoteTestContext) {
        let app = ctx.create_unified_test_router();
        let realm_id = ctx._realm_id.clone();
        let admin_token = setup_billing_admin_session(ctx, "cn-accumulation@test.com").await;
        let account_id = ensure_test_account(ctx, &realm_id).await;

        let paid_invoice =
            create_paid_manual_invoice(&app, &admin_token, &realm_id, account_id, 10000).await;
        let invoice_id = paid_invoice["id"].as_str().unwrap();

        let first_response = create_credit_note(
            &app,
            &admin_token,
            &realm_id,
            invoice_id,
            3000,
            "First partial",
        )
        .await;
        assert_eq!(first_response.status(), StatusCode::CREATED);

        let second_response = create_credit_note(
            &app,
            &admin_token,
            &realm_id,
            invoice_id,
            2000,
            "Second partial",
        )
        .await;
        assert_eq!(second_response.status(), StatusCode::CREATED);

        let detail_response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri(format!("/api/bill/invoices/{}", invoice_id))
                    .header("authorization", format!("Bearer {}", admin_token))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(detail_response.status(), StatusCode::OK);
        let detail = parse_body(detail_response.into_body()).await;

        assert_eq!(detail["amountRefunded"], 5000);
        assert_eq!(detail["amountRemaining"], 5000);

        let credit_notes = detail["creditNotes"].as_array().unwrap();
        assert_eq!(credit_notes.len(), 2);
    }

    #[test_context(CreditNoteTestContext)]
    #[tokio::test]
    async fn test_manual_credit_note_invoice_not_found(ctx: &mut CreditNoteTestContext) {
        let app = ctx.create_unified_test_router();
        let realm_id = ctx._realm_id.clone();
        let admin_token = setup_billing_admin_session(ctx, "cn-notfound@test.com").await;

        let nonexistent_invoice_id = Uuid::now_v7();

        let response = create_credit_note(
            &app,
            &admin_token,
            &realm_id,
            &nonexistent_invoice_id.to_string(),
            1000,
            "Attempt on missing invoice",
        )
        .await;

        assert_eq!(
            response.status(),
            StatusCode::NOT_FOUND,
            "Expected 404 when posting a credit note to a nonexistent invoice"
        );
    }

    #[test_context(CreditNoteTestContext)]
    #[tokio::test]
    async fn test_void_invoice_blocked_when_active_credit_note_exists(
        ctx: &mut CreditNoteTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let realm_id = ctx._realm_id.clone();
        let (admin_token, _admin_user_id) =
            setup_billing_admin_session_with_user(ctx, "cn-void-block@test.com").await;
        let account_id = ensure_test_account(ctx, &realm_id).await;

        let paid_invoice =
            create_paid_manual_invoice(&app, &admin_token, &realm_id, account_id, 10000).await;
        assert_eq!(paid_invoice["status"], "paid");
        let invoice_id = paid_invoice["id"].as_str().unwrap().to_string();

        let credit_note_response = create_credit_note(
            &app,
            &admin_token,
            &realm_id,
            &invoice_id,
            3000,
            "Refund that should block void",
        )
        .await;
        assert_eq!(
            credit_note_response.status(),
            StatusCode::CREATED,
            "credit note creation must succeed for the setup to be valid"
        );

        let (status_before, refunded_before, remaining_before) =
            get_invoice_status_and_refund_fields(ctx, &invoice_id).await;
        assert_eq!(status_before, "paid");
        assert_eq!(refunded_before, 3000);
        assert_eq!(remaining_before, 7000);

        let response = void_invoice(&app, &admin_token, &realm_id, &invoice_id).await;

        assert_eq!(
            response.status(),
            StatusCode::CONFLICT,
            "Voiding an invoice with an active credit note must be rejected with 409"
        );

        let body = parse_body(response.into_body()).await;
        let message = body["message"]
            .as_str()
            .unwrap_or_else(|| body["error"].as_str().unwrap_or(""));
        assert!(
            message.contains("active refund credit notes"),
            "Expected 409 message to mention active refund credit notes, got: {}",
            message
        );

        let (status_after, refunded_after, remaining_after) =
            get_invoice_status_and_refund_fields(ctx, &invoice_id).await;
        assert_eq!(
            status_after, "paid",
            "Invoice status must remain 'paid' when the void is blocked"
        );
        assert_eq!(
            refunded_after, refunded_before,
            "amount_refunded must be unchanged when the void is blocked"
        );
        assert_eq!(
            remaining_after, remaining_before,
            "amount_remaining must be unchanged when the void is blocked"
        );
    }

    #[test_context(CreditNoteTestContext)]
    #[tokio::test]
    async fn test_void_invoice_allowed_when_only_voided_credit_notes(
        ctx: &mut CreditNoteTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let realm_id = ctx._realm_id.clone();
        let (admin_token, admin_user_id) =
            setup_billing_admin_session_with_user(ctx, "cn-void-ok@test.com").await;
        let account_id = ensure_test_account(ctx, &realm_id).await;

        let paid_invoice =
            create_paid_manual_invoice(&app, &admin_token, &realm_id, account_id, 10000).await;
        assert_eq!(paid_invoice["status"], "paid");
        let invoice_id = paid_invoice["id"].as_str().unwrap().to_string();

        sqlx::query(
            "INSERT INTO credit_note (
                id, invoice_id, realm_id, amount, currency, source, status,
                created_by_user_id
            ) VALUES ($1, $2, $3, 3000, 'USD', 'manual', 'voided', $4)",
        )
        .bind(Uuid::now_v7())
        .bind(Uuid::parse_str(&invoice_id).unwrap())
        .bind(&realm_id)
        .bind(admin_user_id)
        .execute(&ctx.app_state.pool)
        .await
        .unwrap();

        let (status_before, refunded_before, remaining_before) =
            get_invoice_status_and_refund_fields(ctx, &invoice_id).await;
        assert_eq!(status_before, "paid");
        assert_eq!(refunded_before, 0);
        assert_eq!(remaining_before, 10000);

        let response = void_invoice(&app, &admin_token, &realm_id, &invoice_id).await;

        assert_eq!(
            response.status(),
            StatusCode::OK,
            "Voiding an invoice whose only credit note is voided must succeed"
        );

        let (status_after, _refunded_after, _remaining_after) =
            get_invoice_status_and_refund_fields(ctx, &invoice_id).await;
        assert_eq!(
            status_after, "void",
            "Invoice status must transition to 'void' after a successful void"
        );
    }
}
