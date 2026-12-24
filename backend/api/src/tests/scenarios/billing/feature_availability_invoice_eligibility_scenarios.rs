// US-IF (invoice-fallback P0-2 Phase A) — realm-level invoice eligibility
// block on feature-availability: users consume the backend eligibility result,
// never admin config APIs directly.

#[cfg(test)]
mod tests {
    use crate::tests::helpers::*;
    use crate::tests::schema_test_context::SchemaTestContext;
    use axum::{
        body::Body,
        http::{Request, StatusCode},
    };
    use serde_json::json;
    use test_context::test_context;
    use tower::ServiceExt;

    use SchemaTestContext as FeatureEligibilityTestContext;

    async fn parse_body(body: axum::body::Body) -> serde_json::Value {
        let bytes = axum::body::to_bytes(body, usize::MAX).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    async fn fetch_feature_availability(
        app: &axum::Router,
        token: &str,
        _realm_id: &str,
    ) -> serde_json::Value {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/bill/feature-availability".to_string())
                    .header("authorization", format!("Bearer {}", token))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::OK,
            "feature-availability should return 200"
        );
        parse_body(response.into_body()).await
    }

    async fn set_invoice_policy(
        ctx: &FeatureEligibilityTestContext,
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

    // Test: Default unconfigured realm reports provider_first + missing seller
    // User Story: docs/user-stories/billing/invoice-fallback.md
    // Covers: P0-2 Phase A -- default eligibility for an unconfigured realm.

    #[test_context(FeatureEligibilityTestContext)]
    #[tokio::test]
    async fn test_feature_availability_default_unconfigured_realm(
        ctx: &mut FeatureEligibilityTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let realm_id = ctx._realm_id.clone();
        let admin_token = setup_billing_admin_session(ctx, "feature-elig-default@test.com").await;

        let body = fetch_feature_availability(&app, &admin_token, &realm_id).await;
        let eligibility = &body["invoiceEligibility"];

        assert_eq!(
            eligibility["policy"], "provider_first",
            "Default policy should be provider_first when unconfigured"
        );
        assert_eq!(
            eligibility["hasSellerConfig"], false,
            "hasSellerConfig should be false when no seller config saved"
        );
        assert_eq!(
            eligibility["canCreateManualInvoice"], true,
            "Default policy allows manual invoice creation"
        );
        assert_eq!(
            eligibility["canApplyInvoice"], true,
            "Default policy allows applying for an invoice at realm level"
        );
        let reason = eligibility["reason"].as_str().unwrap_or("");
        assert!(
            reason.contains("Seller information"),
            "Reason should mention seller information, got: {}",
            reason
        );
    }

    // Test: policy=none disables creation and apply
    // User Story: docs/user-stories/billing/invoice-fallback.md
    // Covers: P0-2 Phase A -- policy=none is surfaced as disabled eligibility.

    #[test_context(FeatureEligibilityTestContext)]
    #[tokio::test]
    async fn test_feature_availability_policy_none_disables_invoices(
        ctx: &mut FeatureEligibilityTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let realm_id = ctx._realm_id.clone();
        let admin_token = setup_billing_admin_session(ctx, "feature-elig-none@test.com").await;

        set_invoice_policy(
            ctx,
            &realm_id,
            "none",
            r#"{"stripe":{"external_invoice_enabled":false}}"#,
        )
        .await;

        let body = fetch_feature_availability(&app, &admin_token, &realm_id).await;
        let eligibility = &body["invoiceEligibility"];

        assert_eq!(eligibility["policy"], "none");
        assert_eq!(
            eligibility["canCreateManualInvoice"], false,
            "policy=none must disable manual invoice creation"
        );
        assert_eq!(
            eligibility["canApplyInvoice"], false,
            "policy=none must disable applying for an invoice"
        );
        let reason = eligibility["reason"].as_str().unwrap_or("");
        assert!(
            reason.contains("Herald invoices"),
            "Reason should mention Herald invoices, got: {}",
            reason
        );
    }

    // Test: realm with seller config saved clears the seller-config reason
    // User Story: docs/user-stories/billing/invoice-fallback.md
    // Covers: P0-2 Phase A -- seller config present means reason is null.

    #[test_context(FeatureEligibilityTestContext)]
    #[tokio::test]
    async fn test_feature_availability_with_seller_config_no_reason(
        ctx: &mut FeatureEligibilityTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let realm_id = ctx._realm_id.clone();
        let admin_token = setup_billing_admin_session(ctx, "feature-elig-seller@test.com").await;

        let put_payload = json!({
            "sellerName": "Acme Corp",
            "sellerAddress": "123 Main St, Springfield",
            "sellerEmail": "billing@acme.com",
            "sellerPhone": "+1-555-0100",
            "sellerTaxId": "TAX-ACME-001",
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
        assert_eq!(response.status(), StatusCode::OK);

        let body = fetch_feature_availability(&app, &admin_token, &realm_id).await;
        let eligibility = &body["invoiceEligibility"];

        assert_eq!(
            eligibility["hasSellerConfig"], true,
            "hasSellerConfig should be true after saving seller config"
        );
        assert_eq!(
            eligibility["policy"], "provider_first",
            "Policy remains provider_first when not explicitly configured"
        );
        assert_eq!(eligibility["canCreateManualInvoice"], true);
        assert_eq!(eligibility["canApplyInvoice"], true);
        assert!(
            eligibility["reason"].is_null(),
            "Reason should be null when seller config is present and policy allows creation, got: {:?}",
            eligibility["reason"]
        );
    }
}
