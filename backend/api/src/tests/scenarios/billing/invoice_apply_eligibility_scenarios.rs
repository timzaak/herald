// External-if-synced decision: ownership → provider → policy → seller config →
// external-invoice, then the pure determine_invoice_apply_route.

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

    use SchemaTestContext as ApplyEligibilityTestContext;

    async fn parse_body(body: axum::body::Body) -> serde_json::Value {
        let bytes = axum::body::to_bytes(body, usize::MAX).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    async fn create_regular_user_session(
        ctx: &ApplyEligibilityTestContext,
        email: &str,
    ) -> (String, Uuid) {
        let (token, user_id_str) =
            crate::tests::helpers::create_admin_session_with_user(ctx, email, 1800).await;
        let user_id = Uuid::parse_str(&user_id_str).expect("Invalid user_id format");
        // Deliberately no realm-admin role — this must stay a regular user.
        (token, user_id)
    }

    async fn set_invoice_policy(
        ctx: &ApplyEligibilityTestContext,
        realm_id: &str,
        policy: &str,
        provider_capabilities: &str,
    ) {
        let config_value = json!({
            "policy": policy,
            "provider_capabilities": serde_json::from_str::<serde_json::Value>(provider_capabilities).unwrap(),
        })
        .to_string();

        sqlx::query(
            "INSERT INTO realm_config (realm_id, config_type, config_key, config_value, enabled, created_at, updated_at)
             VALUES ($1, 'invoice_policy', 'policy', $2, true, NOW(), NOW())
             ON CONFLICT (realm_id, config_type, config_key) DO UPDATE SET config_value = $2, enabled = true, updated_at = NOW()",
        )
        .bind(realm_id)
        .bind(&config_value)
        .execute(&ctx.app_state.pool)
        .await
        .unwrap();
    }

    async fn setup_seller_config(app: &axum::Router, admin_token: &str, _realm_id: &str) {
        let put_payload = json!({
            "sellerName": "Apply Eligibility Seller",
            "sellerAddress": "1 Seller Way",
            "sellerEmail": "seller@apply-elig.com",
            "sellerPhone": "+1-555-0400",
            "sellerTaxId": "TAX-AE-001",
        });

        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/bill/invoice-seller-config".to_string())
                    .header("content-type", "application/json")
                    .header("authorization", format!("Bearer {}", admin_token))
                    .body(Body::from(put_payload.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::OK,
            "Seller config setup failed"
        );
    }

    async fn create_payment_attempt_with_provider(
        ctx: &ApplyEligibilityTestContext,
        realm_id: &str,
        user_id: Uuid,
        provider: &str,
    ) -> Uuid {
        let pa_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO payment_attempts (id, realm_id, user_id, payment_provider, target_type, target_id, amount, currency, status, expires_at)
             VALUES ($1, $2, $3, $4, 'entitlement_mapping', $5, 5000, 'USD', 'Succeeded', NOW() + interval '1 hour')"
        )
        .bind(pa_id)
        .bind(realm_id)
        .bind(user_id)
        .bind(provider)
        .bind(Uuid::now_v7())
        .execute(&ctx.app_state.pool)
        .await
        .unwrap();
        pa_id
    }

    async fn create_subscription_with_provider(
        ctx: &ApplyEligibilityTestContext,
        realm_id: &str,
        user_id: Uuid,
        provider: &str,
    ) -> Uuid {
        let sub_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO subscription (id, realm_id, external_subscription_id, external_product_id, payment_provider, status, entitlement_key, user_id, created_at, updated_at, billing_type)
             VALUES ($1, $2, $3, $4, $5, 'active', 'pro', $6, NOW(), NOW(), 'recurring')"
        )
        .bind(sub_id)
        .bind(realm_id)
        .bind(format!("sub_ext_{}", sub_id))
        .bind(format!("prod_ext_{}", sub_id))
        .bind(provider)
        .bind(user_id)
        .execute(&ctx.app_state.pool)
        .await
        .unwrap();
        sub_id
    }

    async fn seed_external_sync_invoice_for_payment_attempt(
        ctx: &ApplyEligibilityTestContext,
        realm_id: &str,
        payment_attempt_id: Uuid,
        provider: &str,
    ) {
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
                id, realm_id, invoice_number, source, provider, payment_provider,
                payment_attempt_id, status, currency,
                subtotal, discount_amount, tax_amount, shipping_amount, total,
                created_at, updated_at
            ) VALUES (
                $1, $2, $3, 'external_sync', $4, $4,
                $5, 'issued', 'USD',
                5000, 0, 0, 0, 5000,
                NOW(), NOW()
            )",
        )
        .bind(Uuid::now_v7())
        .bind(realm_id)
        .bind(&invoice_number)
        .bind(provider)
        .bind(payment_attempt_id)
        .execute(&ctx.app_state.pool)
        .await
        .unwrap();
    }

    async fn fetch_apply_eligibility(
        app: &axum::Router,
        token: &str,
        _realm_id: &str,
        reference_type: &str,
        reference_id: Uuid,
    ) -> axum::response::Response {
        app.clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri(format!(
                        "/api/user/bill/invoices/apply-eligibility?referenceType={}&referenceId={}",
                        reference_type, reference_id
                    ))
                    .header("authorization", format!("Bearer {}", token))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
    }

    // policy=none → disabled.
    #[test_context(ApplyEligibilityTestContext)]
    #[tokio::test]
    async fn test_apply_eligibility_policy_none_is_disabled(ctx: &mut ApplyEligibilityTestContext) {
        let app = ctx.create_unified_test_router();
        let realm_id = ctx._realm_id.clone();

        let admin_token =
            setup_billing_admin_session(ctx, "apply-elig-policy-none-admin@test.com").await;
        setup_seller_config(&app, &admin_token, &realm_id).await;

        let (user_token, user_id) =
            create_regular_user_session(ctx, "apply-elig-policy-none@test.com").await;

        let pa_id = create_payment_attempt_with_provider(ctx, &realm_id, user_id, "stripe").await;

        set_invoice_policy(
            ctx,
            &realm_id,
            "none",
            r#"{"stripe":{"external_invoice_enabled":false}}"#,
        )
        .await;

        let response =
            fetch_apply_eligibility(&app, &user_token, &realm_id, "payment_attempt", pa_id).await;
        assert_eq!(response.status(), StatusCode::OK);
        let body = parse_body(response.into_body()).await;

        assert_eq!(body["route"], "disabled");
        assert_eq!(body["canApply"], false);
        assert_eq!(body["referenceType"], "payment_attempt");
        assert_eq!(body["referenceId"], pa_id.to_string());
        let reason = body["reason"].as_str().unwrap_or("");
        assert!(reason.contains("disabled by policy"), "got: {}", reason);
    }

    // Creem is Merchant-of-Record → disabled regardless of policy/seller.
    #[test_context(ApplyEligibilityTestContext)]
    #[tokio::test]
    async fn test_apply_eligibility_creem_is_disabled(ctx: &mut ApplyEligibilityTestContext) {
        let app = ctx.create_unified_test_router();
        let realm_id = ctx._realm_id.clone();

        let admin_token = setup_billing_admin_session(ctx, "apply-elig-creem-admin@test.com").await;
        setup_seller_config(&app, &admin_token, &realm_id).await;

        let (user_token, user_id) =
            create_regular_user_session(ctx, "apply-elig-creem@test.com").await;

        let pa_id = create_payment_attempt_with_provider(ctx, &realm_id, user_id, "creem").await;

        let response =
            fetch_apply_eligibility(&app, &user_token, &realm_id, "payment_attempt", pa_id).await;
        assert_eq!(response.status(), StatusCode::OK);
        let body = parse_body(response.into_body()).await;

        assert_eq!(body["route"], "disabled");
        assert_eq!(body["canApply"], false);
        assert_eq!(body["provider"], "creem");
        let reason = body["reason"].as_str().unwrap_or("");
        assert!(reason.contains("Merchant of Record"), "got: {}", reason);
    }

    // Missing seller config → disabled.
    #[test_context(ApplyEligibilityTestContext)]
    #[tokio::test]
    async fn test_apply_eligibility_no_seller_config_is_disabled(
        ctx: &mut ApplyEligibilityTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let realm_id = ctx._realm_id.clone();

        // No admin setup → no seller config; policy stays default provider_first.
        let (user_token, user_id) =
            create_regular_user_session(ctx, "apply-elig-no-seller@test.com").await;

        let pa_id = create_payment_attempt_with_provider(ctx, &realm_id, user_id, "stripe").await;

        let response =
            fetch_apply_eligibility(&app, &user_token, &realm_id, "payment_attempt", pa_id).await;
        assert_eq!(response.status(), StatusCode::OK);
        let body = parse_body(response.into_body()).await;

        assert_eq!(body["route"], "disabled");
        assert_eq!(body["canApply"], false);
        let reason = body["reason"].as_str().unwrap_or("");
        assert!(
            reason.contains("seller"),
            "expected reason to mention seller, got: {}",
            reason
        );
    }

    // manual_only + non-Creem provider + seller + no external → manual_fallback.
    // (Provider columns are NOT NULL, so the real "no provider" case is unreachable;
    // the realistic equivalent is a non-Creem provider like stripe.)
    #[test_context(ApplyEligibilityTestContext)]
    #[tokio::test]
    async fn test_apply_eligibility_manual_only_non_creem_is_manual_fallback(
        ctx: &mut ApplyEligibilityTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let realm_id = ctx._realm_id.clone();

        let admin_token =
            setup_billing_admin_session(ctx, "apply-elig-manual-admin@test.com").await;
        setup_seller_config(&app, &admin_token, &realm_id).await;
        set_invoice_policy(
            ctx,
            &realm_id,
            "manual_only",
            r#"{"stripe":{"external_invoice_enabled":false}}"#,
        )
        .await;

        let (user_token, user_id) =
            create_regular_user_session(ctx, "apply-elig-manual@test.com").await;

        let sub_id = create_subscription_with_provider(ctx, &realm_id, user_id, "stripe").await;

        let response =
            fetch_apply_eligibility(&app, &user_token, &realm_id, "subscription", sub_id).await;
        assert_eq!(response.status(), StatusCode::OK);
        let body = parse_body(response.into_body()).await;

        assert_eq!(body["route"], "manual_fallback");
        assert_eq!(body["canApply"], true);
        assert!(body["reason"].is_null(), "expected null reason");
        assert_eq!(body["provider"], "stripe");
    }

    // Stripe always routes external_provider (webhook-pushed invoices; users never apply manually).
    #[test_context(ApplyEligibilityTestContext)]
    #[tokio::test]
    async fn test_apply_eligibility_stripe_with_external_is_external_provider(
        ctx: &mut ApplyEligibilityTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let realm_id = ctx._realm_id.clone();

        let admin_token = setup_billing_admin_session(ctx, "apply-elig-ext-admin@test.com").await;
        setup_seller_config(&app, &admin_token, &realm_id).await;

        let (user_token, user_id) =
            create_regular_user_session(ctx, "apply-elig-ext@test.com").await;

        let pa_id = create_payment_attempt_with_provider(ctx, &realm_id, user_id, "stripe").await;
        seed_external_sync_invoice_for_payment_attempt(ctx, &realm_id, pa_id, "stripe").await;

        let response =
            fetch_apply_eligibility(&app, &user_token, &realm_id, "payment_attempt", pa_id).await;
        assert_eq!(response.status(), StatusCode::OK);
        let body = parse_body(response.into_body()).await;

        assert_eq!(body["route"], "external_provider");
        assert_eq!(body["canApply"], false);
        // Reason is null here; the frontend renders the "Managed by Stripe" text from the route.
        assert!(body["reason"].is_null());
    }

    // Ownership boundary: another user's resource → 403.
    #[test_context(ApplyEligibilityTestContext)]
    #[tokio::test]
    async fn test_apply_eligibility_other_users_resource_is_forbidden(
        ctx: &mut ApplyEligibilityTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let realm_id = ctx._realm_id.clone();

        let admin_token = setup_billing_admin_session(ctx, "apply-elig-403-admin@test.com").await;
        setup_seller_config(&app, &admin_token, &realm_id).await;

        let (_user_a_token, user_a_id) =
            create_regular_user_session(ctx, "apply-elig-owner-a@test.com").await;
        let (user_b_token, _user_b_id) =
            create_regular_user_session(ctx, "apply-elig-caller-b@test.com").await;

        let pa_id = create_payment_attempt_with_provider(ctx, &realm_id, user_a_id, "stripe").await;

        let response =
            fetch_apply_eligibility(&app, &user_b_token, &realm_id, "payment_attempt", pa_id).await;
        assert_eq!(
            response.status(),
            StatusCode::FORBIDDEN,
            "Expected 403 when querying another user's payment_attempt"
        );
    }

    // subscription.user_id is NOT NULL; soft-deleted owners keep the FK → 403, not a decode error.
    #[test_context(ApplyEligibilityTestContext)]
    #[tokio::test]
    async fn test_apply_eligibility_soft_deleted_owner_subscription_is_forbidden(
        ctx: &mut ApplyEligibilityTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let realm_id = ctx._realm_id.clone();

        let (user_token, _user_id) =
            create_regular_user_session(ctx, "apply-elig-null-owner@test.com").await;
        let deleted_owner_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO account (id, realm_id, email, password, status)
             VALUES ($1, $2, $3, '$2a$12$dummy_password_hash', 3)",
        )
        .bind(deleted_owner_id)
        .bind(&realm_id)
        .bind(format!("soft-deleted-owner-{}@test.com", deleted_owner_id))
        .execute(&ctx.app_state.pool)
        .await
        .unwrap();

        let sub_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO subscription (id, realm_id, external_subscription_id, external_product_id, payment_provider, status, entitlement_key, user_id, created_at, updated_at, billing_type)
             VALUES ($1, $2, $3, $4, 'stripe', 'active', 'pro', $5, NOW(), NOW(), 'recurring')",
        )
        .bind(sub_id)
        .bind(&realm_id)
        .bind(format!("sub_ext_{}", sub_id))
        .bind(format!("prod_ext_{}", sub_id))
        .bind(deleted_owner_id)
        .execute(&ctx.app_state.pool)
        .await
        .unwrap();

        let response =
            fetch_apply_eligibility(&app, &user_token, &realm_id, "subscription", sub_id).await;
        assert_eq!(
            response.status(),
            StatusCode::FORBIDDEN,
            "Expected 403 for subscription owned by another soft-deleted user"
        );
    }

    // Missing resource → 404 (not 400): distinguishes "not in realm" from "owned by someone else".
    #[test_context(ApplyEligibilityTestContext)]
    #[tokio::test]
    async fn test_apply_eligibility_nonexistent_resource_is_not_found(
        ctx: &mut ApplyEligibilityTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let realm_id = ctx._realm_id.clone();

        let admin_token = setup_billing_admin_session(ctx, "apply-elig-404-admin@test.com").await;
        setup_seller_config(&app, &admin_token, &realm_id).await;

        let (user_token, _user_id) =
            create_regular_user_session(ctx, "apply-elig-404@test.com").await;

        let bogus_pa_id = Uuid::now_v7();
        let response =
            fetch_apply_eligibility(&app, &user_token, &realm_id, "payment_attempt", bogus_pa_id)
                .await;
        assert_eq!(
            response.status(),
            StatusCode::NOT_FOUND,
            "Expected 404 for nonexistent resource"
        );
    }
}
