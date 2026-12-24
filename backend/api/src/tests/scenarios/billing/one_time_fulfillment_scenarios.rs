// US-PU-006, US-PA-001, US-PA-003

#[cfg(test)]
mod tests {
    use crate::tests::helpers::points_helpers::{create_points_wallet, get_points_wallet_by_user};
    use crate::tests::schema_test_context::SchemaTestContext as TestContext;
    use serde_json::json;
    use test_context::test_context;
    use uuid::Uuid;

    // Mapping rows carry no grant columns; the grant is a fixed topup rule owned by the mapping.
    async fn create_one_time_mapping_with_points(
        ctx: &TestContext,
        realm_id: &str,
        points: i64,
        validity_days: Option<i64>,
        enabled: bool,
    ) -> Uuid {
        let mapping_id = Uuid::now_v7();
        let provider_product_info = json!({
            "name": format!("Test Package {}pts", points),
            "price": 999,
            "currency": "usd"
        });

        // Distribution-rules model: the mapping row carries no grant columns;
        // the points grant is a fixed `topup` rule owned by this mapping.
        let bucket_id = crate::tests::helpers::points_helpers::ensure_test_bucket_for_realm(
            &ctx.app_state.pool,
            realm_id,
        )
        .await;

        sqlx::query(
            "INSERT INTO provider_entitlement_mappings
                (id, realm_id, payment_provider, external_product_id, entitlement_key,
                 billing_type, enabled, provider_product_info, created_at, updated_at)
             VALUES ($1, $2, 'stripe', $3, $4, 'one_time', $5, $6, NOW(), NOW())",
        )
        .bind(mapping_id)
        .bind(realm_id)
        .bind(format!("prod_{}", mapping_id))
        .bind(format!("one-time-test-{}", mapping_id))
        .bind(enabled)
        .bind(provider_product_info)
        .execute(&ctx.app_state.pool)
        .await
        .expect("Failed to create one-time mapping");

        let rule_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO points_distribution_rules
                (id, realm_id, owner_type, entitlement_mapping_id, bucket_id,
                 trigger_sources, grant_mode, points_amount, validity_days,
                 enabled, display_order)
             VALUES ($1, $2, 'entitlement_mapping', $3, $4, $5, 'fixed', $6, $7, $8, 0)",
        )
        .bind(rule_id)
        .bind(realm_id)
        .bind(mapping_id)
        .bind(bucket_id)
        .bind(&["topup"][..])
        .bind(points)
        .bind(validity_days.unwrap_or(0))
        .bind(enabled)
        .execute(&ctx.app_state.pool)
        .await
        .expect("Failed to seed mapping-owned topup distribution rule");
        mapping_id
    }

    async fn create_pending_attempt_for_mapping(
        ctx: &TestContext,
        realm_id: &str,
        user_id: Uuid,
        mapping_id: Uuid,
        amount: i64,
        currency: &str,
    ) -> Uuid {
        let attempt_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO payment_attempts
                (id, realm_id, user_id, payment_provider, target_type, target_id,
                 amount, currency, status, expires_at, created_at, updated_at)
             VALUES ($1, $2, $3, 'stripe', 'entitlement_mapping', $4,
                     $5, $6, 'Pending', NOW() + INTERVAL '2 hours', NOW(), NOW())",
        )
        .bind(attempt_id)
        .bind(realm_id)
        .bind(user_id)
        .bind(mapping_id)
        .bind(amount)
        .bind(currency)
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

    async fn fulfill_attempt(
        ctx: &TestContext,
        attempt_id: Uuid,
        provider_tx_id: &str,
    ) -> Result<serde_json::Value, String> {
        let payload = json!({
            "realmId": ctx._realm_id,
            "providerStatus": "success",
            "providerTransactionId": provider_tx_id,
            "completedAt": chrono::Utc::now().to_rfc3339(),
        });

        let response = crate::application::http::billing::purchase_handlers::fulfill_payment(
            axum::extract::State((*ctx.app_state).clone()),
            axum::extract::Path(attempt_id),
            axum::Json(serde_json::from_value(payload).unwrap()),
        )
        .await;

        match response {
            Ok(axum::Json(result)) => Ok(serde_json::to_value(result).unwrap()),
            Err(e) => Err(format!("{:?}", e)),
        }
    }

    async fn get_attempt_status(ctx: &TestContext, attempt_id: Uuid) -> Option<String> {
        sqlx::query_scalar::<_, String>("SELECT status FROM payment_attempts WHERE id = $1")
            .bind(attempt_id)
            .fetch_optional(&ctx.app_state.pool)
            .await
            .unwrap()
    }

    async fn count_ledger_entries_for_user(
        ctx: &TestContext,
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
        .unwrap()
    }

    async fn get_latest_topup_expiry(
        ctx: &TestContext,
        user_id: Uuid,
    ) -> Option<chrono::DateTime<chrono::Utc>> {
        sqlx::query_scalar::<_, Option<chrono::DateTime<chrono::Utc>>>(
            "SELECT expires_at FROM points_credit_ledger
             WHERE user_id = $1 AND credit_type = 'topup_credit'
             ORDER BY created_at DESC LIMIT 1",
        )
        .bind(user_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap()
    }

    // US-PU-006, US-PA-003 — fulfillment grants topup_credit from the mapping config.
    #[test_context(TestContext)]
    #[tokio::test]
    async fn test_one_time_fulfillment_grants_topup_credit(ctx: &mut TestContext) {
        let realm_id = ctx._realm_id.clone();
        let user_id = Uuid::now_v7();
        let mapping_id =
            create_one_time_mapping_with_points(ctx, &realm_id, 1000, Some(30), true).await;
        create_points_wallet(ctx, user_id, &realm_id).await;
        let attempt_id =
            create_pending_attempt_for_mapping(ctx, &realm_id, user_id, mapping_id, 999, "USD")
                .await;
        let provider_tx_id = format!("pi_test_{}", attempt_id);
        let result = fulfill_attempt(ctx, attempt_id, &provider_tx_id).await;
        assert!(result.is_ok(), "Fulfillment should succeed: {:?}", result);
        let status = get_attempt_status(ctx, attempt_id).await;
        assert_eq!(status.as_deref(), Some("Succeeded"));
        let account = get_points_wallet_by_user(ctx, user_id).await;
        assert!(account.is_some(), "User should have a points wallet");
        let (_wallet_id, _total_balance, topup_balance, subscription_balance) = account.unwrap();
        assert_eq!(topup_balance, 1000, "User should have 1000 topup_credit");
        assert_eq!(
            subscription_balance, 0,
            "subscription_balance should remain 0"
        );
        let ledger_count = count_ledger_entries_for_user(ctx, user_id, "topup_credit").await;
        assert_eq!(
            ledger_count, 1,
            "Should have exactly 1 topup_credit ledger entry"
        );
    }

    #[test_context(TestContext)]
    #[tokio::test]
    async fn test_one_time_fulfillment_with_validity_days(ctx: &mut TestContext) {
        let realm_id = ctx._realm_id.clone();
        let user_id = Uuid::now_v7();
        let mapping_id =
            create_one_time_mapping_with_points(ctx, &realm_id, 500, Some(90), true).await;
        create_points_wallet(ctx, user_id, &realm_id).await;
        let attempt_id =
            create_pending_attempt_for_mapping(ctx, &realm_id, user_id, mapping_id, 999, "USD")
                .await;
        let provider_tx_id = format!("pi_test_{}", attempt_id);
        let result = fulfill_attempt(ctx, attempt_id, &provider_tx_id).await;
        assert!(result.is_ok(), "Fulfillment should succeed: {:?}", result);
        let expires_at = get_latest_topup_expiry(ctx, user_id).await;
        assert!(
            expires_at.is_some(),
            "Ledger entry should have an expires_at"
        );

        let now = chrono::Utc::now();
        let expires = expires_at.unwrap();
        let diff = expires - now;
        let diff_days = diff.num_days();
        assert!(
            (89..=91).contains(&diff_days),
            "Expiration should be ~90 days from now, got {} days",
            diff_days
        );
    }

    #[test_context(TestContext)]
    #[tokio::test]
    async fn test_one_time_fulfillment_without_validity_days_permanent(ctx: &mut TestContext) {
        let realm_id = ctx._realm_id.clone();
        let user_id = Uuid::now_v7();
        let mapping_id = create_one_time_mapping_with_points(ctx, &realm_id, 300, None, true).await;
        create_points_wallet(ctx, user_id, &realm_id).await;
        let attempt_id =
            create_pending_attempt_for_mapping(ctx, &realm_id, user_id, mapping_id, 999, "USD")
                .await;
        let provider_tx_id = format!("pi_test_{}", attempt_id);
        let result = fulfill_attempt(ctx, attempt_id, &provider_tx_id).await;
        assert!(result.is_ok(), "Fulfillment should succeed: {:?}", result);
        let expires_at = get_latest_topup_expiry(ctx, user_id).await;
        assert!(
            expires_at.is_none(),
            "Permanent points should have NULL expires_at, got {:?}",
            expires_at
        );
        let account = get_points_wallet_by_user(ctx, user_id).await.unwrap();
        assert_eq!(account.2, 300, "User should have 300 topup_credit");
    }

    #[test_context(TestContext)]
    #[tokio::test]
    async fn test_idempotent_one_time_fulfillment_prevents_double_grants(ctx: &mut TestContext) {
        let realm_id = ctx._realm_id.clone();
        let user_id = Uuid::now_v7();
        let mapping_id = create_one_time_mapping_with_points(ctx, &realm_id, 750, None, true).await;
        create_points_wallet(ctx, user_id, &realm_id).await;
        let attempt_id =
            create_pending_attempt_for_mapping(ctx, &realm_id, user_id, mapping_id, 999, "USD")
                .await;

        let provider_tx_id = format!("pi_test_{}", attempt_id);
        let result1 = fulfill_attempt(ctx, attempt_id, &provider_tx_id).await;
        assert!(
            result1.is_ok(),
            "First fulfillment should succeed: {:?}",
            result1
        );
        let account = get_points_wallet_by_user(ctx, user_id).await.unwrap();
        assert_eq!(
            account.2, 750,
            "User should have 750 topup_credit after first fulfillment"
        );
        assert_eq!(account.3, 0, "subscription_balance should be 0");
        let result2 = fulfill_attempt(ctx, attempt_id, &provider_tx_id).await;
        assert!(
            result2.is_ok(),
            "Second fulfillment should succeed (idempotent): {:?}",
            result2
        );
        let account = get_points_wallet_by_user(ctx, user_id).await.unwrap();
        assert_eq!(
            account.2, 750,
            "User should still have 750 topup_credit after second fulfillment (idempotency)"
        );
        assert_eq!(account.3, 0, "subscription_balance should still be 0");
        let ledger_count = count_ledger_entries_for_user(ctx, user_id, "topup_credit").await;
        assert_eq!(
            ledger_count, 1,
            "Should have exactly 1 ledger entry (not doubled)"
        );
    }

    #[test_context(TestContext)]
    #[tokio::test]
    async fn test_resolve_target_mapping_not_found_returns_error(ctx: &mut TestContext) {
        use crate::tests::helpers::billing_helpers::setup_billing_admin_session;
        use axum::body::{Body, to_bytes};
        use axum::http::{Request, StatusCode};
        use tower::ServiceExt;

        let _realm_id = ctx._realm_id.clone();
        let app = ctx.create_unified_test_router();
        let nonexistent_mapping_id = Uuid::now_v7();
        let token = setup_billing_admin_session(ctx, "resolve-notfound@test.com").await;
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/bill/purchase/payment-attempts".to_string())
                    .header("Content-Type", "application/json")
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::from(
                        json!({
                            "targetType": "entitlement_mapping",
                            "targetId": nonexistent_mapping_id.to_string(),
                            "paymentProvider": "stripe"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let body_text = String::from_utf8(body.to_vec()).unwrap();

        assert!(
            status == StatusCode::CONFLICT
                || status == StatusCode::NOT_FOUND
                || status == StatusCode::BAD_REQUEST,
            "Expected error status (400/404/409) for non-existent mapping, got {}: {}",
            status,
            body_text
        );
    }

    #[test_context(TestContext)]
    #[tokio::test]
    async fn test_resolve_target_mapping_disabled_returns_error(ctx: &mut TestContext) {
        use crate::tests::helpers::billing_helpers::setup_billing_admin_session;
        use axum::body::{Body, to_bytes};
        use axum::http::{Request, StatusCode};
        use tower::ServiceExt;

        let realm_id = ctx._realm_id.clone();
        let app = ctx.create_unified_test_router();
        let mapping_id =
            create_one_time_mapping_with_points(ctx, &realm_id, 500, None, false).await;
        let token = setup_billing_admin_session(ctx, "resolve-disabled@test.com").await;
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/bill/purchase/payment-attempts".to_string())
                    .header("Content-Type", "application/json")
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::from(
                        json!({
                            "targetType": "entitlement_mapping",
                            "targetId": mapping_id.to_string(),
                            "paymentProvider": "stripe"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let body_text = String::from_utf8(body.to_vec()).unwrap();

        assert_eq!(
            status,
            StatusCode::CONFLICT,
            "Expected 409 Conflict for disabled mapping, got {}: {}",
            status,
            body_text
        );

        assert!(
            body_text.to_lowercase().contains("disabled"),
            "Error should mention 'disabled', got: {}",
            body_text
        );
    }

    // US-PA-001 — no provider_product_info → 422 fail-loud (old silent amount-0
    // fallback removed; store-priced providers apple/google/wechat/creem exempt).
    #[test_context(TestContext)]
    #[tokio::test]
    async fn test_resolve_target_mapping_no_provider_info_returns_error(ctx: &mut TestContext) {
        use crate::tests::helpers::billing_helpers::setup_billing_admin_session;
        use axum::body::{Body, to_bytes};
        use axum::http::{Request, StatusCode};
        use tower::ServiceExt;

        let realm_id = ctx._realm_id.clone();
        let app = ctx.create_unified_test_router();
        let mapping_id =
            crate::tests::helpers::billing_helpers::setup_test_entitlement_mapping_with_points(
                ctx,
                &realm_id,
                "stripe",
                &format!("prod_no_info_{}", Uuid::now_v7()),
                &format!("one-time-no-info-{}", Uuid::now_v7()),
                500,
                false, // grant_on_subscribe
                true,  // enabled
            )
            .await;

        sqlx::query(
            "UPDATE provider_entitlement_mappings SET billing_type = 'one_time' WHERE id = $1",
        )
        .bind(mapping_id)
        .execute(&ctx.app_state.pool)
        .await
        .expect("Failed to set billing_type");
        let token = setup_billing_admin_session(ctx, "resolve-noinfo@test.com").await;
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/bill/purchase/payment-attempts".to_string())
                    .header("Content-Type", "application/json")
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::from(
                        json!({
                            "targetType": "entitlement_mapping",
                            "targetId": mapping_id.to_string(),
                            "paymentProvider": "stripe"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();

        let status = response.status();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let body_text = String::from_utf8(body.to_vec()).unwrap();

        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "stripe + no price info must fail 422, got {}: {}",
            status,
            body_text
        );
        assert!(
            body_text.contains("Price info missing"),
            "error should name the missing price info, got: {body_text}"
        );
    }

    #[test_context(TestContext)]
    #[tokio::test]
    async fn test_disabled_mapping_withholds_grants_on_fulfillment(ctx: &mut TestContext) {
        let realm_id = ctx._realm_id.clone();
        let user_id = Uuid::now_v7();
        let mapping_id =
            create_one_time_mapping_with_points(ctx, &realm_id, 600, Some(30), true).await;
        create_points_wallet(ctx, user_id, &realm_id).await;
        let attempt_id =
            create_pending_attempt_for_mapping(ctx, &realm_id, user_id, mapping_id, 999, "USD")
                .await;
        sqlx::query("UPDATE provider_entitlement_mappings SET enabled = false WHERE id = $1")
            .bind(mapping_id)
            .execute(&ctx.app_state.pool)
            .await
            .expect("Failed to disable mapping");
        let provider_tx_id = format!("pi_test_{}", attempt_id);
        let result = fulfill_attempt(ctx, attempt_id, &provider_tx_id).await;

        assert!(
            result.is_ok(),
            "Fulfillment should complete even with disabled mapping: {:?}",
            result
        );

        let account = get_points_wallet_by_user(ctx, user_id).await;
        assert!(account.is_some(), "User should have a points wallet");
        let (_wallet_id, _total_balance, topup_balance, subscription_balance) = account.unwrap();
        assert_eq!(
            topup_balance, 0,
            "disabled mapping must not grant topup_credit (PRD §4: 禁用后不触发积分发放)"
        );
        assert_eq!(subscription_balance, 0, "subscription_balance should be 0");
    }
}

/// A top-up is one business event, so both target wallets must commit together.
#[test_context::test_context(crate::tests::schema_test_context::SchemaTestContext)]
#[tokio::test]
async fn test_multi_wallet_grant_rule_topup_two_accounts_atomically(
    ctx: &mut crate::tests::schema_test_context::SchemaTestContext,
) {
    crate::tests::scenarios::points::multi_wallet_grant_rule_scenarios::
        assert_two_account_fixed_event(
            ctx,
            herald_core::domain::points::DistributionTrigger::Topup,
        )
        .await;
}

/// Purchase-time rule capture prevents configuration races from rerouting paid attempts.
#[test_context::test_context(crate::tests::schema_test_context::SchemaTestContext)]
#[tokio::test]
async fn test_multi_wallet_grant_rule_payment_snapshot_survives_rule_disable(
    ctx: &mut crate::tests::schema_test_context::SchemaTestContext,
) {
    crate::tests::scenarios::points::multi_wallet_grant_rule_scenarios::
        assert_snapshot_survives_disable(ctx)
        .await;
}
