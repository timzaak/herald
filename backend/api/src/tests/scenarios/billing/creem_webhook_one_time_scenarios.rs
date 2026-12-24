// US-PA-003, US-PU-006 — Creem checkout.completed one-time dispatch: immediate
// fulfillment vs recurring deferral, 3-tier billing_type resolution (metadata >
// product > mapping), "onetime" normalization, audit-only no-attemptId path.

#[cfg(test)]
mod tests {
    use crate::tests::helpers::webhook_helpers::{
        assert_webhook_success, generate_test_event_id, send_webhook_with_signature,
    };
    use crate::tests::schema_test_context::SchemaTestContext;
    use axum::http::StatusCode;
    use serde_json::json;
    use test_context::test_context;
    use uuid::Uuid;

    use SchemaTestContext as CreemOneTimeTestContext;

    async fn set_webhook_secret(ctx: &SchemaTestContext, webhook_secret: &str) {
        ctx.with_creem_config(
            &ctx._realm_id,
            Some("test_api_key"),
            Some(webhook_secret),
            Some(30),
        )
        .await;
    }

    async fn create_test_user(ctx: &SchemaTestContext, email: &str) -> Uuid {
        let user_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO account (id, realm_id, email, password, status)
             VALUES ($1, $2, $3, $4, 1)
             ON CONFLICT (realm_id, email) DO NOTHING",
        )
        .bind(user_id)
        .bind(&ctx._realm_id)
        .bind(email)
        .bind("$2a$12$dummy_password_hash")
        .execute(&ctx.app_state.pool)
        .await
        .expect("Failed to create test user");
        user_id
    }

    async fn create_points_wallet(ctx: &SchemaTestContext, user_id: Uuid, realm_id: &str) {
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

    async fn create_one_time_mapping(
        ctx: &SchemaTestContext,
        realm_id: &str,
        external_product_id: &str,
        entitlement_key: &str,
        points_per_period: i64,
        enabled: bool,
    ) -> Uuid {
        let mapping_id = Uuid::now_v7();
        let bucket_id = crate::tests::helpers::points_helpers::ensure_test_bucket_for_realm(
            &ctx.app_state.pool,
            realm_id,
        )
        .await;
        // Distribution-rules model: the grant is a fixed `topup` rule owned by
        // this mapping (the old `points_per_period` / `grant_on_subscribe`).
        sqlx::query(
            "INSERT INTO provider_entitlement_mappings
                (id, realm_id, payment_provider, external_product_id, entitlement_key,
                 billing_type, enabled, created_at, updated_at)
             VALUES ($1, $2, 'creem', $3, $4, 'one_time', $5, NOW(), NOW())",
        )
        .bind(mapping_id)
        .bind(realm_id)
        .bind(external_product_id)
        .bind(entitlement_key)
        .bind(enabled)
        .execute(&ctx.app_state.pool)
        .await
        .expect("Failed to create one-time entitlement mapping");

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
        .bind(points_per_period)
        .execute(&ctx.app_state.pool)
        .await
        .expect("Failed to seed mapping-owned topup distribution rule");
        mapping_id
    }

    async fn create_recurring_mapping(
        ctx: &SchemaTestContext,
        realm_id: &str,
        external_product_id: &str,
        entitlement_key: &str,
        _points_per_period: i64,
        enabled: bool,
    ) -> Uuid {
        let mapping_id = Uuid::now_v7();
        // Distribution-rules model: bare mapping row. These callers assert
        // billing-type resolution / deferred-grant behavior, not points balances,
        // so no distribution rule is seeded.
        sqlx::query(
            "INSERT INTO provider_entitlement_mappings
                (id, realm_id, payment_provider, external_product_id, entitlement_key,
                 billing_type, billing_period, enabled, created_at, updated_at)
             VALUES ($1, $2, 'creem', $3, $4, 'recurring', 'monthly', $5, NOW(), NOW())",
        )
        .bind(mapping_id)
        .bind(realm_id)
        .bind(external_product_id)
        .bind(entitlement_key)
        .bind(enabled)
        .execute(&ctx.app_state.pool)
        .await
        .expect("Failed to create recurring entitlement mapping");
        mapping_id
    }

    async fn create_pending_payment_attempt(
        ctx: &SchemaTestContext,
        realm_id: &str,
        user_id: Uuid,
        mapping_id: Uuid,
        amount: i64,
    ) -> Uuid {
        let attempt_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO payment_attempts
                (id, realm_id, user_id, payment_provider, target_type, target_id,
                 amount, currency, status, expires_at, created_at, updated_at)
             VALUES ($1, $2, $3, 'creem', 'entitlement_mapping', $4,
                     $5, 'USD', 'Pending', NOW() + INTERVAL '2 hours', NOW(), NOW())",
        )
        .bind(attempt_id)
        .bind(realm_id)
        .bind(user_id)
        .bind(mapping_id)
        .bind(amount)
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

    async fn get_payment_attempt_status(
        ctx: &SchemaTestContext,
        attempt_id: Uuid,
    ) -> Option<String> {
        sqlx::query_scalar::<_, String>("SELECT status FROM payment_attempts WHERE id = $1")
            .bind(attempt_id)
            .fetch_optional(&ctx.app_state.pool)
            .await
            .unwrap()
    }

    async fn get_wallet_balances(
        ctx: &SchemaTestContext,
        user_id: Uuid,
        realm_id: &str,
    ) -> (i64, i64) {
        let row: Option<(i64, i64)> = sqlx::query_as(
            "SELECT COALESCE(SUM(l.remaining_amount) FILTER (
                        WHERE l.status = 'active' AND l.remaining_amount > 0
                          AND l.credit_type IN ('topup_credit','registration_credit','free_periodic_credit')
                          AND (l.effective_at IS NULL OR l.effective_at <= NOW())
                          AND (l.expires_at  IS NULL OR l.expires_at  >  NOW())
                    ), 0)::BIGINT AS topup_balance,
                    COALESCE(SUM(l.remaining_amount) FILTER (
                        WHERE l.status = 'active' AND l.remaining_amount > 0
                          AND l.credit_type = 'subscription_credit'
                          AND (l.effective_at IS NULL OR l.effective_at <= NOW())
                          AND (l.expires_at  IS NULL OR l.expires_at  >  NOW())
                    ), 0)::BIGINT AS subscription_balance
             FROM points_wallets w
             LEFT JOIN points_credit_ledger l
               ON l.realm_id = w.realm_id AND l.user_id = w.user_id AND l.bucket_id = w.bucket_id
             WHERE w.user_id = $1 AND w.realm_id = $2
             GROUP BY w.id",
        )
        .bind(user_id)
        .bind(realm_id)
        .fetch_optional(&ctx.app_state.pool)
        .await
        .unwrap();
        row.unwrap_or((0, 0))
    }

    async fn count_ledger_entries(
        ctx: &SchemaTestContext,
        user_id: Uuid,
        realm_id: &str,
        credit_type: &str,
    ) -> i64 {
        sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM points_credit_ledger WHERE user_id = $1 AND realm_id = $2 AND credit_type = $3",
        )
        .bind(user_id)
        .bind(realm_id)
        .bind(credit_type)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap()
    }

    async fn count_payment_events(ctx: &SchemaTestContext, event_id: &str) -> i64 {
        sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM payment_event WHERE external_event_id = $1 AND payment_provider = 'creem'",
        )
        .bind(event_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap()
    }

    fn build_checkout_completed_with_billing_kind(
        event_id: &str,
        entitlement_key: &str,
        realm_id: &str,
        user_id: Uuid,
        client_app_id: Uuid,
        external_product_id: &str,
        billing_kind: &str,
        attempt_id: Option<Uuid>,
        product_billing_type: Option<&str>,
    ) -> serde_json::Value {
        let mut metadata = json!({
            "herald_entitlement_key": entitlement_key,
            "herald_realm_id": realm_id,
            "herald_user_id": user_id.to_string(),
            "herald_client_app_id": client_app_id.to_string(),
            "clientAppId": client_app_id.to_string(),
            "herald_billing_kind": billing_kind,
        });
        if let Some(aid) = attempt_id {
            metadata["attemptId"] = json!(aid.to_string());
        }

        let mut product = json!({
            "id": external_product_id,
        });
        if let Some(bt) = product_billing_type {
            product["billing_type"] = json!(bt);
        }

        json!({
            "id": event_id,
            "eventType": "checkout.completed",
            "object": {
                "id": format!("checkout_{}", event_id),
                "status": "completed",
                "product": product,
                "metadata": metadata,
            }
        })
    }

    fn build_checkout_completed_no_metadata_billing_kind(
        event_id: &str,
        entitlement_key: &str,
        realm_id: &str,
        user_id: Uuid,
        client_app_id: Uuid,
        external_product_id: &str,
        product_billing_type: &str,
        attempt_id: Option<Uuid>,
    ) -> serde_json::Value {
        let mut metadata = json!({
            "herald_entitlement_key": entitlement_key,
            "herald_realm_id": realm_id,
            "herald_user_id": user_id.to_string(),
            "herald_client_app_id": client_app_id.to_string(),
            "clientAppId": client_app_id.to_string(),
        });
        if let Some(aid) = attempt_id {
            metadata["attemptId"] = json!(aid.to_string());
        }

        json!({
            "id": event_id,
            "eventType": "checkout.completed",
            "object": {
                "id": format!("checkout_{}", event_id),
                "status": "completed",
                "product": {
                    "id": external_product_id,
                    "billing_type": product_billing_type,
                },
                "metadata": metadata,
            }
        })
    }

    fn build_checkout_completed_no_billing_info(
        event_id: &str,
        entitlement_key: &str,
        realm_id: &str,
        user_id: Uuid,
        client_app_id: Uuid,
        external_product_id: &str,
        attempt_id: Option<Uuid>,
    ) -> serde_json::Value {
        let mut metadata = json!({
            "herald_entitlement_key": entitlement_key,
            "herald_realm_id": realm_id,
            "herald_user_id": user_id.to_string(),
            "herald_client_app_id": client_app_id.to_string(),
            "clientAppId": client_app_id.to_string(),
        });
        if let Some(aid) = attempt_id {
            metadata["attemptId"] = json!(aid.to_string());
        }

        json!({
            "id": event_id,
            "eventType": "checkout.completed",
            "object": {
                "id": format!("checkout_{}", event_id),
                "status": "completed",
                "product": {
                    "id": external_product_id,
                },
                "metadata": metadata,
            }
        })
    }

    #[test_context(CreemOneTimeTestContext)]
    #[tokio::test]
    async fn test_creem_checkout_completed_one_time_fulfills_immediately(
        ctx: &mut CreemOneTimeTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "test_creem_wh_secret_1time";
        let realm_id = ctx._realm_id.clone();
        let event_id = generate_test_event_id();
        let client_app_id = Uuid::parse_str(&ctx._client_app_id).unwrap();
        let entitlement_key = "one-time-800";
        let external_product_id = format!("prod_1time_{}", entitlement_key);
        let points_amount = 800;

        set_webhook_secret(ctx, webhook_secret).await;

        let user_id = create_test_user(ctx, "creem-1time-fulfill@test.com").await;
        create_points_wallet(ctx, user_id, &realm_id).await;

        let mapping_id = create_one_time_mapping(
            ctx,
            &realm_id,
            &external_product_id,
            entitlement_key,
            points_amount,
            true,
        )
        .await;

        let attempt_id = create_pending_payment_attempt(
            ctx, &realm_id, user_id, mapping_id, 999, // amount in cents
        )
        .await;

        let payload = build_checkout_completed_with_billing_kind(
            &event_id,
            entitlement_key,
            &realm_id,
            user_id,
            client_app_id,
            &external_product_id,
            "one_time",
            Some(attempt_id),
            Some("onetime"),
        );

        let response = send_webhook_with_signature(&app, &realm_id, payload, webhook_secret).await;
        assert_webhook_success(&response);

        let status = get_payment_attempt_status(ctx, attempt_id)
            .await
            .expect("Payment attempt should exist");
        assert_eq!(
            status, "Succeeded",
            "Payment attempt should be marked Succeeded after one-time fulfillment"
        );

        let (topup_balance, subscription_balance) =
            get_wallet_balances(ctx, user_id, &realm_id).await;
        assert!(
            topup_balance >= points_amount,
            "Expected topup_balance >= {} after one-time fulfillment, got {}",
            points_amount,
            topup_balance,
        );

        assert_eq!(
            subscription_balance, 0,
            "subscription_balance should remain 0 for one-time purchase"
        );

        let ledger_count = count_ledger_entries(ctx, user_id, &realm_id, "topup_credit").await;
        assert!(
            ledger_count >= 1,
            "Expected at least 1 topup_credit ledger entry, got {}",
            ledger_count,
        );
    }

    #[test_context(CreemOneTimeTestContext)]
    #[tokio::test]
    async fn test_creem_checkout_completed_recurring_defers_to_subscription_paid(
        ctx: &mut CreemOneTimeTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "test_creem_wh_secret_recurring";
        let realm_id = ctx._realm_id.clone();
        let event_id = generate_test_event_id();
        let client_app_id = Uuid::parse_str(&ctx._client_app_id).unwrap();
        let entitlement_key = "recurring-defer";
        let external_product_id = format!("prod_recurring_{}", entitlement_key);

        set_webhook_secret(ctx, webhook_secret).await;

        let user_id = create_test_user(ctx, "creem-recurring-defer@test.com").await;
        create_points_wallet(ctx, user_id, &realm_id).await;

        create_recurring_mapping(
            ctx,
            &realm_id,
            &external_product_id,
            entitlement_key,
            1000,
            true,
        )
        .await;

        let payload = build_checkout_completed_with_billing_kind(
            &event_id,
            entitlement_key,
            &realm_id,
            user_id,
            client_app_id,
            &external_product_id,
            "subscription",
            None, // no attempt_id -- recurring checkout typically has none
            Some("recurring"),
        );

        let response = send_webhook_with_signature(&app, &realm_id, payload, webhook_secret).await;
        assert_webhook_success(&response);

        let (topup_balance, subscription_balance) =
            get_wallet_balances(ctx, user_id, &realm_id).await;
        assert_eq!(
            topup_balance, 0,
            "topup_balance should remain 0 when recurring defers to subscription.paid"
        );
        assert_eq!(
            subscription_balance, 0,
            "subscription_balance should remain 0 when recurring defers to subscription.paid"
        );

        let event_count = count_payment_events(ctx, &event_id).await;
        assert_eq!(
            event_count, 1,
            "Payment event should be recorded for recurring checkout.completed"
        );
    }

    #[test_context(CreemOneTimeTestContext)]
    #[tokio::test]
    async fn test_creem_checkout_completed_billing_type_from_metadata_priority(
        ctx: &mut CreemOneTimeTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "test_creem_wh_secret_meta";
        let realm_id = ctx._realm_id.clone();
        let event_id = generate_test_event_id();
        let client_app_id = Uuid::parse_str(&ctx._client_app_id).unwrap();
        let entitlement_key = "meta-priority";
        let external_product_id = format!("prod_meta_{}", entitlement_key);
        let points_amount = 500;

        set_webhook_secret(ctx, webhook_secret).await;

        let user_id = create_test_user(ctx, "creem-meta-priority@test.com").await;
        create_points_wallet(ctx, user_id, &realm_id).await;

        let mapping_id = create_recurring_mapping(
            ctx,
            &realm_id,
            &external_product_id,
            entitlement_key,
            points_amount,
            true,
        )
        .await;

        let attempt_id =
            create_pending_payment_attempt(ctx, &realm_id, user_id, mapping_id, 999).await;

        let payload = build_checkout_completed_with_billing_kind(
            &event_id,
            entitlement_key,
            &realm_id,
            user_id,
            client_app_id,
            &external_product_id,
            "one_time", // metadata overrides DB recurring
            Some(attempt_id),
            Some("recurring"), // product field says recurring, but metadata should win
        );

        let response = send_webhook_with_signature(&app, &realm_id, payload, webhook_secret).await;
        assert_webhook_success(&response);

        let status = get_payment_attempt_status(ctx, attempt_id)
            .await
            .expect("Payment attempt should exist");
        assert_eq!(
            status, "Succeeded",
            "Payment attempt should be Succeeded when metadata overrides to one_time"
        );
    }

    #[test_context(CreemOneTimeTestContext)]
    #[tokio::test]
    async fn test_creem_checkout_completed_billing_type_from_product_field_fallback(
        ctx: &mut CreemOneTimeTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "test_creem_wh_secret_prod";
        let realm_id = ctx._realm_id.clone();
        let event_id = generate_test_event_id();
        let client_app_id = Uuid::parse_str(&ctx._client_app_id).unwrap();
        let entitlement_key = "prod-fallback";
        let external_product_id = format!("prod_fallback_{}", entitlement_key);
        let points_amount = 300;

        set_webhook_secret(ctx, webhook_secret).await;

        let user_id = create_test_user(ctx, "creem-prod-fallback@test.com").await;
        create_points_wallet(ctx, user_id, &realm_id).await;

        let mapping_id = create_one_time_mapping(
            ctx,
            &realm_id,
            &external_product_id,
            entitlement_key,
            points_amount,
            true,
        )
        .await;

        let attempt_id =
            create_pending_payment_attempt(ctx, &realm_id, user_id, mapping_id, 999).await;

        let payload = build_checkout_completed_no_metadata_billing_kind(
            &event_id,
            entitlement_key,
            &realm_id,
            user_id,
            client_app_id,
            &external_product_id,
            "onetime", // Creem's raw string
            Some(attempt_id),
        );

        let response = send_webhook_with_signature(&app, &realm_id, payload, webhook_secret).await;
        assert_webhook_success(&response);

        let status = get_payment_attempt_status(ctx, attempt_id)
            .await
            .expect("Payment attempt should exist");
        assert_eq!(
            status, "Succeeded",
            "Payment attempt should be Succeeded when product billing_type=onetime triggers one-time path"
        );
    }

    #[test_context(CreemOneTimeTestContext)]
    #[tokio::test]
    async fn test_creem_onetime_normalized_to_domain_one_time(ctx: &mut CreemOneTimeTestContext) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "test_creem_wh_secret_norm";
        let realm_id = ctx._realm_id.clone();
        let event_id = generate_test_event_id();
        let client_app_id = Uuid::parse_str(&ctx._client_app_id).unwrap();
        let entitlement_key = "norm-test";
        let external_product_id = format!("prod_norm_{}", entitlement_key);
        let points_amount = 400;

        set_webhook_secret(ctx, webhook_secret).await;

        let user_id = create_test_user(ctx, "creem-norm@test.com").await;
        create_points_wallet(ctx, user_id, &realm_id).await;

        let mapping_id = create_one_time_mapping(
            ctx,
            &realm_id,
            &external_product_id,
            entitlement_key,
            points_amount,
            true,
        )
        .await;

        let attempt_id =
            create_pending_payment_attempt(ctx, &realm_id, user_id, mapping_id, 999).await;

        let payload = build_checkout_completed_with_billing_kind(
            &event_id,
            entitlement_key,
            &realm_id,
            user_id,
            client_app_id,
            &external_product_id,
            "onetime", // Creem raw format, should normalize to one_time
            Some(attempt_id),
            None, // no product billing_type to isolate metadata normalization
        );

        let response = send_webhook_with_signature(&app, &realm_id, payload, webhook_secret).await;
        assert_webhook_success(&response);

        let status = get_payment_attempt_status(ctx, attempt_id)
            .await
            .expect("Payment attempt should exist");
        assert_eq!(
            status, "Succeeded",
            "onetime should normalize to one_time and trigger one-time fulfillment"
        );

        let (topup_balance, _) = get_wallet_balances(ctx, user_id, &realm_id).await;
        assert!(
            topup_balance >= points_amount,
            "Expected topup_balance >= {} after onetime normalization, got {}",
            points_amount,
            topup_balance,
        );
    }

    #[test_context(CreemOneTimeTestContext)]
    #[tokio::test]
    async fn test_creem_checkout_completed_billing_type_from_mapping_lookup_fallback(
        ctx: &mut CreemOneTimeTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "test_creem_wh_secret_map";
        let realm_id = ctx._realm_id.clone();
        let event_id = generate_test_event_id();
        let client_app_id = Uuid::parse_str(&ctx._client_app_id).unwrap();
        let entitlement_key = "map-lookup";
        let external_product_id = format!("prod_maplookup_{}", entitlement_key);
        let points_amount = 600;

        set_webhook_secret(ctx, webhook_secret).await;

        let user_id = create_test_user(ctx, "creem-map-lookup@test.com").await;
        create_points_wallet(ctx, user_id, &realm_id).await;

        let mapping_id = create_one_time_mapping(
            ctx,
            &realm_id,
            &external_product_id,
            entitlement_key,
            points_amount,
            true,
        )
        .await;

        let attempt_id =
            create_pending_payment_attempt(ctx, &realm_id, user_id, mapping_id, 999).await;

        let payload = build_checkout_completed_no_billing_info(
            &event_id,
            entitlement_key,
            &realm_id,
            user_id,
            client_app_id,
            &external_product_id,
            Some(attempt_id),
        );

        let response = send_webhook_with_signature(&app, &realm_id, payload, webhook_secret).await;
        assert_webhook_success(&response);

        let status = get_payment_attempt_status(ctx, attempt_id)
            .await
            .expect("Payment attempt should exist");
        assert_eq!(
            status, "Succeeded",
            "Payment attempt should be Succeeded when mapping lookup billing_type=one_time triggers one-time path"
        );
    }

    // US-PA-003 — an unrecognized product billing_type word must not force the recurring
    // default: the operator-configured mapping's billing_type wins.
    #[test_context(CreemOneTimeTestContext)]
    #[tokio::test]
    async fn test_creem_checkout_completed_unknown_word_form_falls_back_to_mapping(
        ctx: &mut CreemOneTimeTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "test_creem_wh_secret_unknown_word";
        let realm_id = ctx._realm_id.clone();
        let event_id = generate_test_event_id();
        let client_app_id = Uuid::parse_str(&ctx._client_app_id).unwrap();
        let entitlement_key = "unknown-word";
        let external_product_id = format!("prod_unknownword_{}", entitlement_key);
        let points_amount = 600;

        set_webhook_secret(ctx, webhook_secret).await;

        let user_id = create_test_user(ctx, "creem-unknown-word@test.com").await;
        create_points_wallet(ctx, user_id, &realm_id).await;

        let mapping_id = create_one_time_mapping(
            ctx,
            &realm_id,
            &external_product_id,
            entitlement_key,
            points_amount,
            true,
        )
        .await;

        let attempt_id =
            create_pending_payment_attempt(ctx, &realm_id, user_id, mapping_id, 999).await;

        let payload = build_checkout_completed_no_metadata_billing_kind(
            &event_id,
            entitlement_key,
            &realm_id,
            user_id,
            client_app_id,
            &external_product_id,
            "usage_based_pricing",
            Some(attempt_id),
        );

        let response = send_webhook_with_signature(&app, &realm_id, payload, webhook_secret).await;
        assert_webhook_success(&response);

        let status = get_payment_attempt_status(ctx, attempt_id)
            .await
            .expect("Payment attempt should exist");
        assert_eq!(
            status, "Succeeded",
            "an unrecognized provider word form must defer to the mapping's billing_type=one_time, not force the recurring default"
        );
    }

    #[test_context(CreemOneTimeTestContext)]
    #[tokio::test]
    async fn test_creem_checkout_completed_no_attempt_id_logs_only(
        ctx: &mut CreemOneTimeTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "test_creem_wh_secret_noatt";
        let realm_id = ctx._realm_id.clone();
        let event_id = generate_test_event_id();
        let client_app_id = Uuid::parse_str(&ctx._client_app_id).unwrap();
        let entitlement_key = "no-attempt";
        let external_product_id = format!("prod_noattempt_{}", entitlement_key);
        let points_amount = 200;

        set_webhook_secret(ctx, webhook_secret).await;

        let user_id = create_test_user(ctx, "creem-no-attempt@test.com").await;
        create_points_wallet(ctx, user_id, &realm_id).await;

        create_one_time_mapping(
            ctx,
            &realm_id,
            &external_product_id,
            entitlement_key,
            points_amount,
            true,
        )
        .await;

        let payload = build_checkout_completed_with_billing_kind(
            &event_id,
            entitlement_key,
            &realm_id,
            user_id,
            client_app_id,
            &external_product_id,
            "one_time",
            None, // no attemptId
            Some("onetime"),
        );

        let response = send_webhook_with_signature(&app, &realm_id, payload, webhook_secret).await;
        assert!(
            response.status() == StatusCode::OK || response.status() == StatusCode::ACCEPTED,
            "Expected OK or ACCEPTED for checkout.completed without attemptId, got {}",
            response.status(),
        );

        let (topup_balance, _) = get_wallet_balances(ctx, user_id, &realm_id).await;
        assert_eq!(
            topup_balance, 0,
            "topup_balance should remain 0 when no attemptId is provided"
        );

        let event_count = count_payment_events(ctx, &event_id).await;
        assert_eq!(
            event_count, 1,
            "Payment event should be recorded as audit even without attemptId"
        );
    }

    async fn create_creem_one_time_mapping_with_role(
        ctx: &CreemOneTimeTestContext,
        realm_id: &str,
        external_product_id: &str,
        entitlement_key: &str,
        points_per_period: i64,
        role_ids: &[Uuid],
    ) -> Uuid {
        let mapping_id = Uuid::now_v7();
        let bucket_id = crate::tests::helpers::points_helpers::ensure_test_bucket_for_realm(
            &ctx.app_state.pool,
            realm_id,
        )
        .await;
        // Distribution-rules model: bare mapping row + a fixed `topup` rule for
        // the points grant (the role-grant dimension stays on `granted_role_ids`).
        sqlx::query(
            "INSERT INTO provider_entitlement_mappings
                (id, realm_id, payment_provider, external_product_id, entitlement_key,
                 billing_type, enabled, granted_role_ids, created_at, updated_at)
             VALUES ($1, $2, 'creem', $3, $4, 'one_time', true, $5, NOW(), NOW())",
        )
        .bind(mapping_id)
        .bind(realm_id)
        .bind(external_product_id)
        .bind(entitlement_key)
        .bind(role_ids)
        .execute(&ctx.app_state.pool)
        .await
        .expect("Failed to create Creem one-time mapping with granted_role_ids");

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
        .bind(points_per_period)
        .execute(&ctx.app_state.pool)
        .await
        .expect("Failed to seed mapping-owned topup distribution rule");
        mapping_id
    }

    async fn create_creem_succeeded_attempt(
        ctx: &CreemOneTimeTestContext,
        realm_id: &str,
        user_id: Uuid,
        mapping_id: Uuid,
        payment_id: &str,
        amount: i64,
    ) -> Uuid {
        let attempt_id = Uuid::now_v7();
        // `payment_attempts.bucket_id` was removed by the distribution-rules
        // refactor; refund bucket resolution uses the rule snapshot
        // (`payment_attempt_point_rules`), which direct-SQL setup does not
        // materialize (async-payment balance-assertion deferral).
        sqlx::query(
            "INSERT INTO payment_attempts
                (id, realm_id, user_id, payment_provider, target_type, target_id,
                 amount, currency, status, provider_reference,
                 provider_status, expires_at, created_at, updated_at)
             VALUES ($1, $2, $3, 'creem', 'entitlement_mapping', $4,
                     $5, 'USD', 'Succeeded', $6,
                     'succeeded', NOW() + INTERVAL '1 hour', NOW(), NOW())",
        )
        .bind(attempt_id)
        .bind(realm_id)
        .bind(user_id)
        .bind(mapping_id)
        .bind(amount)
        .bind(payment_id)
        .execute(&ctx.app_state.pool)
        .await
        .expect("Failed to create Creem succeeded payment_attempt snapshot");
        attempt_id
    }

    async fn count_payment_roles_by_source_id(
        ctx: &CreemOneTimeTestContext,
        user_id: Uuid,
        source_id: &str,
    ) -> i64 {
        sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM user_roles
             WHERE user_id = $1 AND source = 'payment' AND source_id = $2",
        )
        .bind(user_id)
        .bind(source_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap()
    }

    #[test_context(CreemOneTimeTestContext)]
    #[tokio::test]
    async fn test_pay_model_creem_one_time_refund_revokes_role(ctx: &mut CreemOneTimeTestContext) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "test_creem_wh_secret_pm_refund";
        let realm_id = ctx._realm_id.clone();
        set_webhook_secret(ctx, webhook_secret).await;

        let token = crate::tests::helpers::billing_helpers::setup_billing_admin_session(
            ctx,
            "pm-creem-refund-role-admin@test.com",
        )
        .await;
        let role_id = crate::tests::helpers::rbac_helpers::create_role(
            ctx,
            &realm_id,
            &token,
            "pm-creem-refund-role",
            "pay_model creem one_time refund role",
        )
        .await;

        let entitlement_key = "pm-creem-refund-role";
        let external_product_id = format!("prod_creem_{entitlement_key}");
        let mapping_id = create_creem_one_time_mapping_with_role(
            ctx,
            &realm_id,
            &external_product_id,
            entitlement_key,
            500,
            &[role_id],
        )
        .await;

        let user_id = create_test_user(ctx, "pm-creem-refund-role@test.com").await;
        create_points_wallet(ctx, user_id, &realm_id).await;

        let payment_id = format!("pay_creem_refund_{}", Uuid::now_v7());
        let attempt_id =
            create_creem_succeeded_attempt(ctx, &realm_id, user_id, mapping_id, &payment_id, 500)
                .await;

        sqlx::query(
            "INSERT INTO user_roles
                (id, user_id, role_id, realm_id, client_id, principal_type, principal_id,
                 source, source_id, expires_at)
             VALUES ($1, $2, $3, $4, $5, 'user', $2::text, 'payment', $6, NULL)",
        )
        .bind(Uuid::now_v7())
        .bind(user_id)
        .bind(role_id)
        .bind(&realm_id)
        .bind(&ctx._client_id)
        .bind(attempt_id.to_string())
        .execute(&ctx.app_state.pool)
        .await
        .expect("seed payment role grant");

        // Seed a rule-attributed topup_credit ledger mirroring
        // `fulfill_one_time_purchase` output, so the refund's
        // `revoke_topup_source_proportional(source_id = attempt.id)` finds and
        // revokes the grant. A raw unattributed ledger would be silently
        // skipped (the revoke JOINs distribution_events on source_id and
        // requires distribution_rule_id IS NOT NULL).
        let _ledger_id =
            crate::tests::helpers::points_helpers::seed_fulfilled_topup_ledger_for_attempt(
                ctx, &realm_id, user_id, attempt_id, 500, None,
            )
            .await;

        assert_eq!(
            count_payment_roles_by_source_id(ctx, user_id, &attempt_id.to_string()).await,
            1,
            "pre-condition: payment role grant present"
        );
        let (topup_before, _) = get_wallet_balances(ctx, user_id, &realm_id).await;
        assert_eq!(topup_before, 500, "pre-condition: 500 topup granted");

        // `build_refund_created_event_with_user_and_type` builder.
        let refund_event_id = generate_test_event_id();
        let refund_id = format!("re_pm_creem_{refund_event_id}");
        let payload =
            crate::tests::helpers::webhook_helpers::build_refund_created_event_with_user_and_type(
                refund_event_id,
                refund_id,
                payment_id,
                500, // refund amount
                500, // original amount
                &realm_id,
                user_id,
                "topup",
            );
        let response = send_webhook_with_signature(&app, &realm_id, payload, webhook_secret).await;
        assert!(
            response.status() == StatusCode::OK || response.status() == StatusCode::ACCEPTED,
            "refund webhook must return success, got {}",
            response.status()
        );

        assert_eq!(
            count_payment_roles_by_source_id(ctx, user_id, &attempt_id.to_string()).await,
            0,
            "Creem one_time refund must revoke the permanent payment-source role (DEC-pay_model-004)"
        );

        let (topup_after, _) = get_wallet_balances(ctx, user_id, &realm_id).await;
        assert_eq!(
            topup_after, 0,
            "Creem one_time refund must also revoke the topup points"
        );
    }
}
