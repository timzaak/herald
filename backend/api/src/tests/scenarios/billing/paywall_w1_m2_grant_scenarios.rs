// US-PW-002, US-PW-003 — payment-driven role grants: one-time grants are
// permanent (source_id=attempt_id), subscription grants expire at period end
// (source_id=subscription_id), duplicates are idempotent, manual grants and
// pure-points mappings are untouched.

#[cfg(test)]
mod tests {
    use crate::tests::helpers::billing_helpers::setup_stripe_config;
    use crate::tests::helpers::points_helpers::{
        create_points_wallet, ensure_test_bucket_for_realm, get_points_wallet_by_user,
        snapshot_attempt_rules_for_mapping,
    };
    use crate::tests::helpers::rbac_helpers::create_role;
    use crate::tests::helpers::webhook_helpers::{
        assert_webhook_success, build_stripe_invoice_with_herald_metadata, generate_test_event_id,
        send_stripe_webhook_with_signature, setup_test_entitlement_mapping_for_webhook,
    };
    use crate::tests::schema_test_context::SchemaTestContext as TestContext;
    use herald_core::domain::authorization::principal_types;
    use serde_json::json;
    use test_context::test_context;
    use uuid::Uuid;

    async fn create_role_in_realm(
        ctx: &TestContext,
        realm_id: &str,
        token: &str,
        name: &str,
    ) -> Uuid {
        create_role(ctx, realm_id, token, name, "paywall role-grant test role").await
    }

    /// Creates a one-time mapping granting `role_ids`. points=None seeds no
    /// rule (W1 pure-entitlement); Some(n) seeds a fixed topup rule.
    async fn create_one_time_mapping_with_role(
        ctx: &TestContext,
        realm_id: &str,
        points: Option<i64>,
        role_ids: &[Uuid],
        enabled: bool,
    ) -> Uuid {
        let mapping_id = Uuid::now_v7();
        let provider_product_info = json!({
            "name": format!("Test Package {}-{}", mapping_id, role_ids.len()),
            "price": 999,
            "currency": "usd"
        });

        sqlx::query(
            "INSERT INTO provider_entitlement_mappings
                (id, realm_id, payment_provider, external_product_id, entitlement_key,
                 billing_type, enabled, provider_product_info, granted_role_ids,
                 created_at, updated_at)
             VALUES ($1, $2, 'stripe', $3, $4, 'one_time', $5, $6, $7, NOW(), NOW())",
        )
        .bind(mapping_id)
        .bind(realm_id)
        .bind(format!("prod_{}", mapping_id))
        .bind(format!("one-time-role-{}", mapping_id))
        .bind(enabled)
        .bind(provider_product_info)
        .bind(role_ids) // Vec<Uuid> → Postgres uuid[]
        .execute(&ctx.app_state.pool)
        .await
        .expect("Failed to create one-time mapping with granted_role_ids");

        if let Some(points_amount) = points {
            let bucket_id = ensure_test_bucket_for_realm(&ctx.app_state.pool, realm_id).await;
            let rule_id = Uuid::now_v7();
            sqlx::query(
                "INSERT INTO points_distribution_rules
                    (id, realm_id, owner_type, entitlement_mapping_id, bucket_id,
                     trigger_sources, grant_mode, points_amount, validity_days,
                     enabled, display_order)
                 VALUES ($1, $2, 'entitlement_mapping', $3, $4, $5, 'fixed', $6, 0, true, 0)",
            )
            .bind(rule_id)
            .bind(realm_id)
            .bind(mapping_id)
            .bind(bucket_id)
            .bind(&["topup"][..])
            .bind(points_amount)
            .execute(&ctx.app_state.pool)
            .await
            .expect("Failed to seed mapping-owned topup distribution rule");
        }
        mapping_id
    }

    async fn create_pending_attempt(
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
        // (valid zero-result event).
        snapshot_attempt_rules_for_mapping(
            &ctx.app_state.pool,
            attempt_id,
            realm_id,
            mapping_id,
            "topup",
        )
        .await;
        attempt_id
    }

    /// Fulfill via the internal fulfill_payment handler (exercises the 4-arg
    /// PostgresFulfillmentService ctor with the user_role repository).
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

    async fn count_payment_role_grants(ctx: &TestContext, user_id: Uuid, role_id: Uuid) -> i64 {
        sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM user_roles
             WHERE user_id = $1 AND role_id = $2 AND source = 'payment'",
        )
        .bind(user_id)
        .bind(role_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap()
    }

    async fn count_manual_role_grants(ctx: &TestContext, user_id: Uuid, role_id: Uuid) -> i64 {
        sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM user_roles
             WHERE user_id = $1 AND role_id = $2 AND source = 'manual'",
        )
        .bind(user_id)
        .bind(role_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap()
    }

    /// Fetches (source, source_id, expires_at) of the payment grant row.
    async fn get_payment_role_grant(
        ctx: &TestContext,
        user_id: Uuid,
        role_id: Uuid,
    ) -> Option<(
        String,
        Option<String>,
        Option<chrono::DateTime<chrono::Utc>>,
    )> {
        let row = sqlx::query(
            "SELECT source, source_id, expires_at FROM user_roles
             WHERE user_id = $1 AND role_id = $2 AND source = 'payment'",
        )
        .bind(user_id)
        .bind(role_id)
        .fetch_optional(&ctx.app_state.pool)
        .await
        .unwrap()?;

        use sqlx::Row;
        let source: String = row.get("source");
        let source_id: Option<String> = row.get("source_id");
        let expires_at: Option<chrono::DateTime<chrono::Utc>> = row.get("expires_at");
        Some((source, source_id, expires_at))
    }

    /// Inserts a source='manual' grant; used to prove manual grants survive the payment-grant path.
    async fn seed_manual_role_grant(
        ctx: &TestContext,
        realm_id: &str,
        user_id: Uuid,
        role_id: Uuid,
    ) {
        let user_role_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO user_roles
                (id, user_id, role_id, realm_id, client_id, principal_type, principal_id,
                 source, source_id, expires_at)
             VALUES ($1, $2, $3, $4, $5, $6, $2::text, 'manual', NULL, NULL)",
        )
        .bind(user_role_id)
        .bind(user_id)
        .bind(role_id)
        .bind(realm_id)
        .bind(&ctx._client_id)
        .bind(principal_types::USER)
        .execute(&ctx.app_state.pool)
        .await
        .expect("Failed to seed manual role grant");
    }

    /// Looks up (subscription_id, current_period_end) by external subscription id.
    async fn get_subscription_by_external_id(
        ctx: &TestContext,
        external_subscription_id: &str,
    ) -> Option<(Uuid, Option<chrono::DateTime<chrono::Utc>>)> {
        let row = sqlx::query(
            "SELECT id, current_period_end FROM subscription
             WHERE external_subscription_id = $1 AND payment_provider = 'stripe'",
        )
        .bind(external_subscription_id)
        .fetch_optional(&ctx.app_state.pool)
        .await
        .unwrap()?;

        use sqlx::Row;
        let id: Uuid = row.get("id");
        let period_end: Option<chrono::DateTime<chrono::Utc>> = row.get("current_period_end");
        Some((id, period_end))
    }

    // US-PW-002 — one-time no-points fulfillment does not error and grants the role permanently.
    #[test_context(TestContext)]
    #[tokio::test]
    async fn test_one_time_no_points_fulfillment_does_not_error_and_grants_role(
        ctx: &mut TestContext,
    ) {
        let realm_id = ctx._realm_id.clone();
        let user_id = Uuid::now_v7();

        let token = crate::tests::helpers::billing_helpers::setup_billing_admin_session(
            ctx,
            "pw2-w1-nopts@test.com",
        )
        .await;
        let role_id = create_role_in_realm(ctx, &realm_id, &token, "pw2-w1-role").await;

        let mapping_id =
            create_one_time_mapping_with_role(ctx, &realm_id, None, &[role_id], true).await;

        create_points_wallet(ctx, user_id, &realm_id).await;

        let attempt_id =
            create_pending_attempt(ctx, &realm_id, user_id, mapping_id, 999, "USD").await;

        let provider_tx_id = format!("pi_test_{}", attempt_id);
        let result = fulfill_attempt(ctx, attempt_id, &provider_tx_id).await;

        assert!(
            result.is_ok(),
            "W1: one-time no-points fulfillment must NOT error: {:?}",
            result
        );

        let status = get_attempt_status(ctx, attempt_id).await;
        assert_eq!(status.as_deref(), Some("Succeeded"));

        assert_eq!(
            count_payment_role_grants(ctx, user_id, role_id).await,
            1,
            "expected exactly 1 payment role grant"
        );

        let (source, source_id, expires_at) = get_payment_role_grant(ctx, user_id, role_id)
            .await
            .expect("payment role grant row must exist after a successful one-time fulfillment");
        assert_eq!(source, "payment");
        assert_eq!(
            source_id.as_deref(),
            Some(attempt_id.to_string()).as_deref()
        );
        assert!(
            expires_at.is_none(),
            "one-time grant must be permanent (expires_at NULL), got {:?}",
            expires_at
        );

        assert_eq!(
            count_ledger_entries_for_user(ctx, user_id, "topup_credit").await,
            0,
            "W1 no-points mapping must not write any topup_credit ledger entry"
        );
    }

    // US-PW-003 — role + points granted orthogonally; grant is traceable (source/payment, attempt_id, no expiry).
    #[test_context(TestContext)]
    #[tokio::test]
    async fn test_one_time_fulfillment_grants_role_with_payment_source(ctx: &mut TestContext) {
        let realm_id = ctx._realm_id.clone();
        let user_id = Uuid::now_v7();

        let token = crate::tests::helpers::billing_helpers::setup_billing_admin_session(
            ctx,
            "pw2-src-pay@test.com",
        )
        .await;
        let role_id = create_role_in_realm(ctx, &realm_id, &token, "pw2-src-role").await;

        let mapping_id =
            create_one_time_mapping_with_role(ctx, &realm_id, Some(500), &[role_id], true).await;

        create_points_wallet(ctx, user_id, &realm_id).await;

        let attempt_id =
            create_pending_attempt(ctx, &realm_id, user_id, mapping_id, 999, "USD").await;

        let provider_tx_id = format!("pi_test_{}", attempt_id);
        let result = fulfill_attempt(ctx, attempt_id, &provider_tx_id).await;
        assert!(result.is_ok(), "Fulfillment should succeed: {:?}", result);

        let status = get_attempt_status(ctx, attempt_id).await;
        assert_eq!(status.as_deref(), Some("Succeeded"));

        assert_eq!(count_payment_role_grants(ctx, user_id, role_id).await, 1);
        let (source, source_id, expires_at) =
            get_payment_role_grant(ctx, user_id, role_id).await.unwrap();
        assert_eq!(source, "payment");
        assert_eq!(
            source_id.as_deref(),
            Some(attempt_id.to_string()).as_deref()
        );
        assert!(expires_at.is_none(), "one-time grant must be permanent");

        assert_eq!(
            count_ledger_entries_for_user(ctx, user_id, "topup_credit").await,
            1,
            "points must still be granted alongside the role"
        );
        let account = get_points_wallet_by_user(ctx, user_id).await;
        assert!(account.is_some(), "user should have a points wallet");
        let (_wallet_id, _total, topup_balance, _subscription_balance) = account.unwrap();
        assert_eq!(topup_balance, 500, "topup balance must be 500");
    }

    // US-PW-003 — subscription grant expires at period end, source_id=subscription_id.
    #[test_context(TestContext)]
    #[tokio::test]
    async fn test_subscription_fulfillment_grants_role_with_period_expiry(ctx: &mut TestContext) {
        let realm_id = ctx._realm_id.clone();
        let user_id = crate::tests::scenarios::points::fixtures::create_test_user_with_auth(
            &ctx.app_state.pool,
            &realm_id,
            "pw2-sub-period@test.com",
            "password123",
        )
        .await;

        let token = crate::tests::helpers::billing_helpers::setup_billing_admin_session(
            ctx,
            "pw2-sub-role-admin@test.com",
        )
        .await;
        let role_id = create_role_in_realm(ctx, &realm_id, &token, "pw2-sub-role").await;

        let webhook_secret = "test_stripe_wh_secret";
        setup_stripe_config(ctx, &realm_id, "sk_test_key", webhook_secret).await;

        let entitlement_key = "pw2-sub-plan";
        let external_product_id = "prod_pw2_sub";
        let mapping_id = setup_test_entitlement_mapping_for_webhook(
            ctx,
            &realm_id,
            "stripe",
            external_product_id,
            entitlement_key,
            1000,
            true, // grant_on_subscribe
            true, // enabled
        )
        .await;

        sqlx::query(
            "UPDATE provider_entitlement_mappings
             SET billing_type = 'recurring', billing_period = 'monthly',
                 granted_role_ids = $1
             WHERE id = $2",
        )
        .bind(vec![role_id]) // Vec<Uuid> → uuid[]
        .bind(mapping_id)
        .execute(&ctx.app_state.pool)
        .await
        .expect("Failed to set billing_type + granted_role_ids");

        create_points_wallet(ctx, user_id, &realm_id).await;

        let event_id = generate_test_event_id();
        let stripe_subscription_id = format!("sub_pw2_{}", event_id);
        let event = build_stripe_invoice_with_herald_metadata(
            &event_id,
            &stripe_subscription_id,
            &realm_id,
            user_id,
            entitlement_key,
            2500,
        );

        let app = ctx.create_unified_test_router();
        let response =
            send_stripe_webhook_with_signature(&app, &realm_id, event, webhook_secret).await;
        assert_webhook_success(&response);

        let (subscription_id, period_end) =
            get_subscription_by_external_id(ctx, &stripe_subscription_id)
                .await
                .expect("subscription must be created by the webhook");

        assert_eq!(
            count_payment_role_grants(ctx, user_id, role_id).await,
            1,
            "expected exactly 1 payment role grant from the subscription webhook"
        );

        let (source, source_id, expires_at) =
            get_payment_role_grant(ctx, user_id, role_id).await.unwrap();
        assert_eq!(source, "payment");
        assert_eq!(
            source_id.as_deref(),
            Some(subscription_id.to_string()).as_deref(),
            "subscription grant source_id must be the subscription id"
        );
        let expires_at = expires_at.expect("subscription grant must have an expires_at");
        let now = chrono::Utc::now();
        assert!(
            expires_at > now,
            "subscription role expires_at must be in the future, got {:?}",
            expires_at
        );
        if let Some(pe) = period_end {
            let diff = (expires_at - pe).num_days().abs();
            assert!(
                diff <= 2,
                "expires_at must be within ±2 days of the subscription period end, got {} days",
                diff
            );
        }
    }

    // US-PW-003 — duplicate fulfillment creates no second role grant.
    #[test_context(TestContext)]
    #[tokio::test]
    async fn test_duplicate_fulfillment_is_idempotent_for_role_grant(ctx: &mut TestContext) {
        let realm_id = ctx._realm_id.clone();
        let user_id = Uuid::now_v7();

        let token = crate::tests::helpers::billing_helpers::setup_billing_admin_session(
            ctx,
            "pw2-idem-fulfill@test.com",
        )
        .await;
        let role_id = create_role_in_realm(ctx, &realm_id, &token, "pw2-idem-role").await;

        let mapping_id =
            create_one_time_mapping_with_role(ctx, &realm_id, Some(750), &[role_id], true).await;

        create_points_wallet(ctx, user_id, &realm_id).await;

        let attempt_id =
            create_pending_attempt(ctx, &realm_id, user_id, mapping_id, 999, "USD").await;
        let provider_tx_id = format!("pi_test_{}", attempt_id);

        let result1 = fulfill_attempt(ctx, attempt_id, &provider_tx_id).await;
        assert!(
            result1.is_ok(),
            "first fulfillment should succeed: {:?}",
            result1
        );
        assert_eq!(count_payment_role_grants(ctx, user_id, role_id).await, 1);

        let result2 = fulfill_attempt(ctx, attempt_id, &provider_tx_id).await;
        assert!(
            result2.is_ok(),
            "duplicate fulfillment must return Ok (idempotent), not an error: {:?}",
            result2
        );

        assert_eq!(
            count_payment_role_grants(ctx, user_id, role_id).await,
            1,
            "duplicate fulfillment must NOT create a second role grant"
        );
    }

    // US-PW-003 — duplicate webhook (same event_id) creates no second role grant.
    #[test_context(TestContext)]
    #[tokio::test]
    async fn test_duplicate_subscription_webhook_is_idempotent_for_role_grant(
        ctx: &mut TestContext,
    ) {
        let realm_id = ctx._realm_id.clone();
        let user_id = crate::tests::scenarios::points::fixtures::create_test_user_with_auth(
            &ctx.app_state.pool,
            &realm_id,
            "pw2-idem-webhook@test.com",
            "password123",
        )
        .await;

        let token = crate::tests::helpers::billing_helpers::setup_billing_admin_session(
            ctx,
            "pw2-idem-wh-admin@test.com",
        )
        .await;
        let role_id = create_role_in_realm(ctx, &realm_id, &token, "pw2-idem-wh-role").await;

        let webhook_secret = "test_stripe_wh_secret";
        setup_stripe_config(ctx, &realm_id, "sk_test_key", webhook_secret).await;

        let entitlement_key = "pw2-idem-plan";
        let external_product_id = "prod_pw2_idem";
        let mapping_id = setup_test_entitlement_mapping_for_webhook(
            ctx,
            &realm_id,
            "stripe",
            external_product_id,
            entitlement_key,
            1000,
            true,
            true,
        )
        .await;
        sqlx::query(
            "UPDATE provider_entitlement_mappings
             SET billing_type = 'recurring', billing_period = 'monthly',
                 granted_role_ids = $1
             WHERE id = $2",
        )
        .bind(vec![role_id])
        .bind(mapping_id)
        .execute(&ctx.app_state.pool)
        .await
        .expect("Failed to set billing_type + granted_role_ids");

        create_points_wallet(ctx, user_id, &realm_id).await;

        let event_id = generate_test_event_id();
        let stripe_subscription_id = format!("sub_pw2_idem_{}", event_id);
        let event = build_stripe_invoice_with_herald_metadata(
            &event_id,
            &stripe_subscription_id,
            &realm_id,
            user_id,
            entitlement_key,
            2500,
        );

        let app = ctx.create_unified_test_router();
        let response1 =
            send_stripe_webhook_with_signature(&app, &realm_id, event.clone(), webhook_secret)
                .await;
        assert_webhook_success(&response1);
        let response2 =
            send_stripe_webhook_with_signature(&app, &realm_id, event, webhook_secret).await;
        assert_webhook_success(&response2);

        assert_eq!(
            count_payment_role_grants(ctx, user_id, role_id).await,
            1,
            "duplicate webhook must NOT create a second role grant"
        );
    }

    // US-PW-003 — payment grant coexists with a pre-existing manual grant (disjoint partial unique indexes).
    #[test_context(TestContext)]
    #[tokio::test]
    async fn test_payment_grant_does_not_touch_manual_role_grants(ctx: &mut TestContext) {
        let realm_id = ctx._realm_id.clone();
        let user_id = Uuid::now_v7();

        let token = crate::tests::helpers::billing_helpers::setup_billing_admin_session(
            ctx,
            "pw2-manual-coexist@test.com",
        )
        .await;
        let role_id = create_role_in_realm(ctx, &realm_id, &token, "pw2-manual-role").await;

        seed_manual_role_grant(ctx, &realm_id, user_id, role_id).await;
        assert_eq!(
            count_manual_role_grants(ctx, user_id, role_id).await,
            1,
            "manual grant must be seeded"
        );

        let mapping_id =
            create_one_time_mapping_with_role(ctx, &realm_id, Some(500), &[role_id], true).await;

        create_points_wallet(ctx, user_id, &realm_id).await;

        let attempt_id =
            create_pending_attempt(ctx, &realm_id, user_id, mapping_id, 999, "USD").await;

        let provider_tx_id = format!("pi_test_{}", attempt_id);
        let result = fulfill_attempt(ctx, attempt_id, &provider_tx_id).await;
        assert!(result.is_ok(), "fulfillment should succeed: {:?}", result);

        assert_eq!(
            count_payment_role_grants(ctx, user_id, role_id).await,
            1,
            "new payment grant must coexist with the manual grant"
        );

        assert_eq!(
            count_manual_role_grants(ctx, user_id, role_id).await,
            1,
            "manual grant must remain untouched by the payment-grant path (§6.3)"
        );
    }

    // US-PW-002 — empty granted_role_ids is a pure-points package; role loop no-op.
    #[test_context(TestContext)]
    #[tokio::test]
    async fn test_one_time_no_role_mapping_fulfillment_succeeds_without_grant(
        ctx: &mut TestContext,
    ) {
        let realm_id = ctx._realm_id.clone();
        let user_id = Uuid::now_v7();

        let token = crate::tests::helpers::billing_helpers::setup_billing_admin_session(
            ctx,
            "pw2-norole@test.com",
        )
        .await;
        let role_id = create_role_in_realm(ctx, &realm_id, &token, "pw2-norole-role").await;

        let mapping_id =
            create_one_time_mapping_with_role(ctx, &realm_id, Some(300), &[], true).await;

        create_points_wallet(ctx, user_id, &realm_id).await;

        let attempt_id =
            create_pending_attempt(ctx, &realm_id, user_id, mapping_id, 999, "USD").await;

        let provider_tx_id = format!("pi_test_{}", attempt_id);
        let result = fulfill_attempt(ctx, attempt_id, &provider_tx_id).await;
        assert!(result.is_ok(), "fulfillment should succeed: {:?}", result);

        let status = get_attempt_status(ctx, attempt_id).await;
        assert_eq!(status.as_deref(), Some("Succeeded"));

        assert_eq!(
            count_payment_role_grants(ctx, user_id, role_id).await,
            0,
            "no role should be granted when granted_role_ids is empty"
        );

        assert_eq!(
            count_ledger_entries_for_user(ctx, user_id, "topup_credit").await,
            1,
            "points must still be granted"
        );
        let account = get_points_wallet_by_user(ctx, user_id).await.unwrap();
        assert_eq!(account.2, 300, "topup balance must be 300");
    }
}
