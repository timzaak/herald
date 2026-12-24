// US-IV-009

#[cfg(test)]
mod tests {
    use crate::tests::helpers::*;
    use crate::tests::schema_test_context::SchemaTestContext;
    use axum::{
        body::Body,
        http::{Request, StatusCode, header},
    };
    use chrono::Datelike;
    use serde_json::json;
    use test_context::test_context;
    use tower::ServiceExt;
    use uuid::Uuid;

    use SchemaTestContext as InvoiceTestContext;

    async fn parse_body(body: axum::body::Body) -> serde_json::Value {
        let bytes = axum::body::to_bytes(body, usize::MAX).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    // Invoice rows need an account row as FK target.
    async fn ensure_test_account(ctx: &InvoiceTestContext, realm_id: &str) -> Uuid {
        let account_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO account (id, realm_id, email, password, status)
             VALUES ($1, $2, $3, $4, 1)
             ON CONFLICT (id) DO NOTHING",
        )
        .bind(account_id)
        .bind(realm_id)
        .bind(format!("invoice-pdf-test-{}@example.com", account_id))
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
        line_items: Vec<serde_json::Value>,
        billing_name: &str,
    ) -> serde_json::Value {
        let payload = json!({
            "accountId": account_id.to_string(),
            "currency": "USD",
            "lineItems": line_items,
            "billingName": billing_name,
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

    async fn create_regular_user_session(ctx: &InvoiceTestContext, email: &str) -> (String, Uuid) {
        let (token, user_id_str) =
            crate::tests::helpers::create_admin_session_with_user(ctx, email, 1800).await;
        let user_id = Uuid::parse_str(&user_id_str).expect("Invalid user_id format");
        (token, user_id)
    }

    async fn create_issued_invoice_for_user(
        ctx: &InvoiceTestContext,
        realm_id: &str,
        applicant_user_id: Uuid,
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
                id, realm_id, invoice_number, source, account_id, applicant_user_id,
                status, currency, subtotal, discount_amount, tax_amount, shipping_amount, total,
                billing_name, billing_address, billing_tax_id,
                seller_name, seller_address, seller_tax_id,
                issued_at, issue_date, due_date, created_at, updated_at
            ) VALUES (
                $1, $2, $3, 'user_application', $4, $5,
                'issued', 'USD', 10000, 0, 0, 0, 10000,
                'PDF Test Client', '123 User St', 'TAX-PDF-001',
                'Seller Inc', '456 Seller Ave', 'SELLER-TAX-001',
                NOW(), CURRENT_DATE, CURRENT_DATE + INTERVAL '30 days', NOW(), NOW()
            )",
        )
        .bind(invoice_id)
        .bind(realm_id)
        .bind(&invoice_number)
        .bind(Uuid::nil())
        .bind(applicant_user_id)
        .execute(&ctx.app_state.pool)
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO invoice_line_item (id, invoice_id, sort_order, name, quantity, unit_price, subtotal)
             VALUES ($1, $2, 1, 'Service Fee', '1', 10000, 10000)",
        )
        .bind(Uuid::now_v7())
        .bind(invoice_id)
        .execute(&ctx.app_state.pool)
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO invoice_history (id, invoice_id, event_type, actor_user_id, actor_type, changes, created_at)
             VALUES ($1, $2, 'issued', $3, 'user', '{\"field\":\"status\",\"from\":\"draft\",\"to\":\"issued\"}', NOW())",
        )
        .bind(Uuid::now_v7())
        .bind(invoice_id)
        .bind(applicant_user_id)
        .execute(&ctx.app_state.pool)
        .await
        .unwrap();

        invoice_id
    }

    // US-IV-009 — admin downloads an issued invoice → 200 application/pdf.
    #[test_context(InvoiceTestContext)]
    #[tokio::test]
    async fn test_admin_download_issued_invoice_pdf(ctx: &mut InvoiceTestContext) {
        let app = ctx.create_unified_test_router();
        let realm_id = ctx._realm_id.clone();
        let admin_token =
            setup_billing_admin_session(ctx, "invoice-pdf-admin-issued@test.com").await;
        let account_id = ensure_test_account(ctx, &realm_id).await;

        let line_items = vec![json!({
            "name": "Service Fee",
            "quantity": "1",
            "unitPrice": 9900,
        })];

        let inv = create_draft_invoice(
            &app,
            &admin_token,
            &realm_id,
            account_id,
            line_items,
            "PDF Test Client",
        )
        .await;

        let invoice_id = inv["id"].as_str().unwrap();

        let issue_response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/bill/invoices/{}/issue", invoice_id))
                    .header("content-type", "application/json")
                    .header("authorization", format!("Bearer {}", admin_token))
                    .body(Body::from(json!({}).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(issue_response.status(), StatusCode::OK);

        let pdf_response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri(format!("/api/bill/invoices/{}/pdf", invoice_id))
                    .header("authorization", format!("Bearer {}", admin_token))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(pdf_response.status(), StatusCode::OK);

        let content_type = pdf_response
            .headers()
            .get(header::CONTENT_TYPE)
            .expect("Missing Content-Type header")
            .to_str()
            .unwrap();
        assert!(
            content_type.contains("application/pdf"),
            "Expected Content-Type to contain 'application/pdf', got: {}",
            content_type
        );

        let body_bytes = axum::body::to_bytes(pdf_response.into_body(), usize::MAX)
            .await
            .unwrap();
        assert!(body_bytes.len() > 100, "PDF body should have content");
        assert_eq!(&body_bytes[0..4], b"%PDF", "PDF body must start with %PDF");
    }

    // US-IV-009 — draft invoice → 409.
    #[test_context(InvoiceTestContext)]
    #[tokio::test]
    async fn test_admin_download_draft_invoice_pdf_rejected(ctx: &mut InvoiceTestContext) {
        let app = ctx.create_unified_test_router();
        let realm_id = ctx._realm_id.clone();
        let admin_token =
            setup_billing_admin_session(ctx, "invoice-pdf-admin-draft@test.com").await;
        let account_id = ensure_test_account(ctx, &realm_id).await;

        let line_items = vec![json!({
            "name": "Draft Item",
            "quantity": "1",
            "unitPrice": 5000,
        })];

        let inv = create_draft_invoice(
            &app,
            &admin_token,
            &realm_id,
            account_id,
            line_items,
            "Draft PDF Client",
        )
        .await;

        let invoice_id = inv["id"].as_str().unwrap();
        assert_eq!(inv["status"], "draft");

        let pdf_response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri(format!("/api/bill/invoices/{}/pdf", invoice_id))
                    .header("authorization", format!("Bearer {}", admin_token))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(
            pdf_response.status(),
            StatusCode::CONFLICT,
            "Expected 409 Conflict when downloading PDF for a draft invoice"
        );
    }

    // US-IV-009 — Content-Disposition must be `attachment; filename="INV-YYYY-NNNN.pdf"`.
    #[test_context(InvoiceTestContext)]
    #[tokio::test]
    async fn test_pdf_content_disposition_filename(ctx: &mut InvoiceTestContext) {
        let app = ctx.create_unified_test_router();
        let realm_id = ctx._realm_id.clone();
        let admin_token =
            setup_billing_admin_session(ctx, "invoice-pdf-disposition@test.com").await;
        let account_id = ensure_test_account(ctx, &realm_id).await;

        let line_items = vec![json!({
            "name": "Service",
            "quantity": "1",
            "unitPrice": 10000,
        })];

        let inv = create_draft_invoice(
            &app,
            &admin_token,
            &realm_id,
            account_id,
            line_items,
            "Disposition Test Client",
        )
        .await;

        let invoice_id = inv["id"].as_str().unwrap();
        let invoice_number = inv["invoiceNumber"].as_str().unwrap();

        let issue_response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/bill/invoices/{}/issue", invoice_id))
                    .header("content-type", "application/json")
                    .header("authorization", format!("Bearer {}", admin_token))
                    .body(Body::from(json!({}).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(issue_response.status(), StatusCode::OK);

        let pdf_response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri(format!("/api/bill/invoices/{}/pdf", invoice_id))
                    .header("authorization", format!("Bearer {}", admin_token))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(pdf_response.status(), StatusCode::OK);

        let content_disposition = pdf_response
            .headers()
            .get(header::CONTENT_DISPOSITION)
            .expect("Missing Content-Disposition header")
            .to_str()
            .unwrap();

        let expected_filename = format!("attachment; filename=\"{}.pdf\"", invoice_number);
        assert_eq!(
            content_disposition, expected_filename,
            "Content-Disposition should match expected filename format"
        );
    }

    #[test_context(InvoiceTestContext)]
    #[tokio::test]
    async fn test_user_download_own_invoice_pdf(ctx: &mut InvoiceTestContext) {
        let app = ctx.create_unified_test_router();
        let realm_id = ctx._realm_id.clone();

        let (user_token, user_id) =
            create_regular_user_session(ctx, "invoice-pdf-user-own@test.com").await;

        let invoice_id = create_issued_invoice_for_user(ctx, &realm_id, user_id).await;

        let pdf_response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri(format!("/api/user/bill/invoices/{}/pdf", invoice_id))
                    .header("authorization", format!("Bearer {}", user_token))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(pdf_response.status(), StatusCode::OK);

        let content_type = pdf_response
            .headers()
            .get(header::CONTENT_TYPE)
            .expect("Missing Content-Type header")
            .to_str()
            .unwrap();
        assert!(
            content_type.contains("application/pdf"),
            "Expected Content-Type to contain 'application/pdf', got: {}",
            content_type
        );

        let body_bytes = axum::body::to_bytes(pdf_response.into_body(), usize::MAX)
            .await
            .unwrap();
        assert!(body_bytes.len() > 100, "PDF body should have content");
        assert_eq!(&body_bytes[0..4], b"%PDF", "PDF body must start with %PDF");
    }

    #[test_context(InvoiceTestContext)]
    #[tokio::test]
    async fn test_user_download_others_invoice_pdf_rejected(ctx: &mut InvoiceTestContext) {
        let app = ctx.create_unified_test_router();
        let realm_id = ctx._realm_id.clone();

        let (user_a_token, _user_a_id) =
            create_regular_user_session(ctx, "invoice-pdf-user-a@test.com").await;
        let (_user_b_token, user_b_id) =
            create_regular_user_session(ctx, "invoice-pdf-user-b@test.com").await;

        let invoice_id = create_issued_invoice_for_user(ctx, &realm_id, user_b_id).await;

        let pdf_response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri(format!("/api/user/bill/invoices/{}/pdf", invoice_id))
                    .header("authorization", format!("Bearer {}", user_a_token))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(
            pdf_response.status(),
            StatusCode::FORBIDDEN,
            "Expected 403 when user tries to download another user's invoice PDF"
        );
    }

    #[test_context(InvoiceTestContext)]
    #[tokio::test]
    async fn test_user_download_own_draft_invoice_pdf_rejected(ctx: &mut InvoiceTestContext) {
        let app = ctx.create_unified_test_router();
        let realm_id = ctx._realm_id.clone();

        let (user_token, user_id) =
            create_regular_user_session(ctx, "invoice-pdf-user-draft@test.com").await;

        let invoice_id = Uuid::now_v7();
        let year = chrono::Utc::now().year();
        let seq: i64 = sqlx::query_scalar(
            "INSERT INTO invoice_number_counter (realm_id, year, next_seq, updated_at)
             VALUES ($1, $2, 2, NOW())
             ON CONFLICT (realm_id, year) DO UPDATE SET next_seq = invoice_number_counter.next_seq + 1, updated_at = NOW()
             RETURNING next_seq - 1",
        )
        .bind(realm_id.as_str())
        .bind(year)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();

        let invoice_number = format!("INV-{}-{:04}", year, seq);

        sqlx::query(
            "INSERT INTO invoice (
                id, realm_id, invoice_number, source, account_id, applicant_user_id,
                status, currency, subtotal, discount_amount, tax_amount, shipping_amount, total,
                billing_name, billing_address, billing_tax_id,
                seller_name, seller_address, seller_tax_id,
                due_date, created_at, updated_at
            ) VALUES (
                $1, $2, $3, 'user_application', $4, $5,
                'draft', 'USD', 5000, 0, 0, 0, 5000,
                'Draft User Client', '123 User St', 'TAX-DRAFT-001',
                'Seller Inc', '456 Seller Ave', 'SELLER-TAX-001',
                CURRENT_DATE + INTERVAL '30 days', NOW(), NOW()
            )",
        )
        .bind(invoice_id)
        .bind(realm_id.as_str())
        .bind(&invoice_number)
        .bind(Uuid::nil())
        .bind(user_id)
        .execute(&ctx.app_state.pool)
        .await
        .unwrap();

        let pdf_response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri(format!("/api/user/bill/invoices/{}/pdf", invoice_id))
                    .header("authorization", format!("Bearer {}", user_token))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(
            pdf_response.status(),
            StatusCode::CONFLICT,
            "Expected 409 when user tries to download PDF for their own draft invoice"
        );
    }
}
