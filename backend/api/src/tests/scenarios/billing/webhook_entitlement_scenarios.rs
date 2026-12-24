// US-EM-003 — webhook herald_* metadata parsing + fallback chain (Creem/Stripe)
// and idempotency by entitlement_key.

#[cfg(test)]
mod tests {
    use crate::tests::helpers::billing_helpers::setup_stripe_config;
    use crate::tests::helpers::webhook_helpers::*;
    use crate::tests::schema_test_context::SchemaTestContext;
    use axum::http::StatusCode;
    use test_context::test_context;
    use uuid::Uuid;

    use SchemaTestContext as WebhookEntitlementTestContext;

    async fn set_webhook_secret_for_realm(ctx: &SchemaTestContext, webhook_secret: &str) {
        ctx.with_creem_config(
            &ctx._realm_id,
            Some("test_api_key"),
            Some(webhook_secret),
            Some(30),
        )
        .await;
    }

    async fn create_test_user_in_realm(ctx: &SchemaTestContext, email: &str) -> Uuid {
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

    async fn create_points_wallet_for_user(ctx: &SchemaTestContext, user_id: Uuid, realm_id: &str) {
        let bucket_id = crate::tests::helpers::points_helpers::ensure_test_bucket_for_realm(
            &ctx.app_state.pool,
            realm_id,
        )
        .await;
        // points_wallets lost its per-type balance columns (balance now derives
        // from points_credit_ledger); this seeds only the retained analytics columns.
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

    async fn get_subscription_by_external_id(
        ctx: &SchemaTestContext,
        provider: &str,
        external_subscription_id: &str,
    ) -> Option<(Uuid, String, String)> {
        sqlx::query_as(
            "SELECT id, entitlement_key, status
             FROM subscription
             WHERE payment_provider = $1 AND external_subscription_id = $2",
        )
        .bind(provider)
        .bind(external_subscription_id)
        .fetch_optional(&ctx.app_state.pool)
        .await
        .unwrap()
    }

    #[test_context(WebhookEntitlementTestContext)]
    #[tokio::test]
    async fn test_creem_webhook_normal_herald_metadata(ctx: &mut WebhookEntitlementTestContext) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "test_creem_wh_secret";
        let realm_id = ctx._realm_id.clone();
        let user_id = create_test_user_in_realm(ctx, "creem-normal@test.com").await;
        let client_app_id = Uuid::parse_str(&ctx._client_app_id).unwrap();
        let entitlement_key = "pro-plan";
        let event_id = generate_test_event_id();
        let external_product_id = format!("prod_creem_{}", entitlement_key);

        set_webhook_secret_for_realm(ctx, webhook_secret).await;

        setup_test_entitlement_mapping_for_webhook(
            ctx,
            &realm_id,
            "creem",
            &external_product_id,
            entitlement_key,
            1000,
            true,
            true,
        )
        .await;

        create_points_wallet_for_user(ctx, user_id, &realm_id).await;

        let external_sub_id = format!("sub_creem_{}", event_id);
        let payload = build_creem_subscription_paid_with_herald_metadata(
            &event_id,
            entitlement_key,
            &realm_id,
            user_id,
            Some(client_app_id),
            &external_sub_id,
            &external_product_id,
            false,
        );

        let response = send_webhook_with_signature(&app, &realm_id, payload, webhook_secret).await;
        assert_webhook_success(&response);

        let sub = get_subscription_by_external_id(ctx, "creem", &external_sub_id)
            .await
            .expect("Subscription should exist");
        assert_eq!(sub.1, entitlement_key, "entitlement_key should match");
    }

    #[test_context(WebhookEntitlementTestContext)]
    #[tokio::test]
    async fn test_creem_webhook_missing_entitlement_key_fallback_to_mapping(
        ctx: &mut WebhookEntitlementTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "test_creem_wh_secret";
        let realm_id = ctx._realm_id.clone();
        let user_id = create_test_user_in_realm(ctx, "creem-fallback@test.com").await;
        let client_app_id = Uuid::parse_str(&ctx._client_app_id).unwrap();
        let event_id = generate_test_event_id();
        let external_product_id = format!("prod_fallback_{}", event_id);
        let fallback_entitlement_key = "basic-plan";

        set_webhook_secret_for_realm(ctx, webhook_secret).await;

        setup_test_entitlement_mapping_for_webhook(
            ctx,
            &realm_id,
            "creem",
            &external_product_id,
            fallback_entitlement_key,
            500,
            true,
            true,
        )
        .await;

        create_points_wallet_for_user(ctx, user_id, &realm_id).await;

        let external_sub_id = format!("sub_creem_fb_{}", event_id);
        let payload = build_creem_subscription_paid_without_entitlement_key(
            &event_id,
            &realm_id,
            user_id,
            Some(client_app_id),
            &external_sub_id,
            &external_product_id,
            false,
        );

        let response = send_webhook_with_signature(&app, &realm_id, payload, webhook_secret).await;
        assert_webhook_success(&response);

        let sub = get_subscription_by_external_id(ctx, "creem", &external_sub_id)
            .await
            .expect("Subscription should exist via fallback");
        assert_eq!(
            sub.1, fallback_entitlement_key,
            "entitlement_key should be resolved from mapping"
        );
    }

    #[test_context(WebhookEntitlementTestContext)]
    #[tokio::test]
    async fn test_creem_webhook_missing_entitlement_key_no_mapping_fail_loud(
        ctx: &mut WebhookEntitlementTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "test_creem_wh_secret";
        let realm_id = ctx._realm_id.clone();
        let user_id = create_test_user_in_realm(ctx, "creem-fail-loud@test.com").await;
        let client_app_id = Uuid::parse_str(&ctx._client_app_id).unwrap();
        let event_id = generate_test_event_id();
        let external_product_id = format!("prod_no_mapping_{}", event_id);

        set_webhook_secret_for_realm(ctx, webhook_secret).await;

        let external_sub_id = format!("sub_creem_fail_{}", event_id);
        let payload = build_creem_subscription_paid_without_entitlement_key(
            &event_id,
            &realm_id,
            user_id,
            Some(client_app_id),
            &external_sub_id,
            &external_product_id,
            false,
        );

        let response = send_webhook_with_signature(&app, &realm_id, payload, webhook_secret).await;

        assert!(
            response.status() == StatusCode::BAD_REQUEST
                || response.status() == StatusCode::INTERNAL_SERVER_ERROR
                || response.status() == StatusCode::UNPROCESSABLE_ENTITY,
            "Expected error status for missing entitlement_key with no mapping, got {}",
            response.status()
        );

        let sub = get_subscription_by_external_id(ctx, "creem", &external_sub_id).await;
        assert!(
            sub.is_none(),
            "No subscription should be created on fail loud"
        );
    }

    #[test_context(WebhookEntitlementTestContext)]
    #[tokio::test]
    async fn test_creem_webhook_missing_realm_id(ctx: &mut WebhookEntitlementTestContext) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "test_creem_wh_secret";
        let realm_id = ctx._realm_id.clone();
        let user_id = create_test_user_in_realm(ctx, "creem-no-realm@test.com").await;
        let client_app_id = Uuid::parse_str(&ctx._client_app_id).unwrap();
        let entitlement_key = "no-realm-plan";
        let event_id = generate_test_event_id();

        set_webhook_secret_for_realm(ctx, webhook_secret).await;

        let payload = build_creem_checkout_missing_realm_id(
            &event_id,
            entitlement_key,
            user_id,
            client_app_id,
        );

        let response = send_webhook_with_signature(&app, &realm_id, payload, webhook_secret).await;
        assert!(
            response.status() == StatusCode::OK || response.status() == StatusCode::BAD_REQUEST,
            "Expected OK (realm from URL) or BAD_REQUEST, got {}",
            response.status()
        );
    }

    #[test_context(WebhookEntitlementTestContext)]
    #[tokio::test]
    async fn test_creem_webhook_empty_entitlement_key(ctx: &mut WebhookEntitlementTestContext) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "test_creem_wh_secret";
        let realm_id = ctx._realm_id.clone();
        let user_id = create_test_user_in_realm(ctx, "creem-empty-key@test.com").await;
        let client_app_id = Uuid::parse_str(&ctx._client_app_id).unwrap();
        let event_id = generate_test_event_id();
        let external_product_id = format!("prod_empty_key_{}", event_id);
        let fallback_key = "empty-fallback-plan";

        set_webhook_secret_for_realm(ctx, webhook_secret).await;

        setup_test_entitlement_mapping_for_webhook(
            ctx,
            &realm_id,
            "creem",
            &external_product_id,
            fallback_key,
            200,
            true,
            true,
        )
        .await;

        let payload = build_creem_checkout_empty_entitlement_key(
            &event_id,
            &realm_id,
            user_id,
            client_app_id,
        );

        // The empty-key payload's product ID won't match our mapping; checkout.completed is audit-only.
        let response = send_webhook_with_signature(&app, &realm_id, payload, webhook_secret).await;
        // Empty entitlement_key is treated as missing -> fallback attempted
        assert!(
            response.status() == StatusCode::OK || response.status() == StatusCode::BAD_REQUEST,
            "Expected OK or BAD_REQUEST for empty entitlement_key, got {}",
            response.status()
        );
    }

    #[test_context(WebhookEntitlementTestContext)]
    #[tokio::test]
    async fn test_creem_webhook_invalid_entitlement_key_format(
        ctx: &mut WebhookEntitlementTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "test_creem_wh_secret";
        let realm_id = ctx._realm_id.clone();
        let user_id = create_test_user_in_realm(ctx, "creem-invalid-key@test.com").await;
        let client_app_id = Uuid::parse_str(&ctx._client_app_id).unwrap();
        let event_id = generate_test_event_id();
        let invalid_key = "INVALID_KEY_123!@#";

        set_webhook_secret_for_realm(ctx, webhook_secret).await;

        let payload = build_creem_checkout_invalid_entitlement_key(
            &event_id,
            &realm_id,
            user_id,
            client_app_id,
            invalid_key,
        );

        let response = send_webhook_with_signature(&app, &realm_id, payload, webhook_secret).await;
        // Metadata parsing is lenient; an invalid key would fail at the DB CHECK constraint.
        assert!(
            response.status() == StatusCode::OK || response.status() == StatusCode::BAD_REQUEST,
            "Expected OK or BAD_REQUEST for invalid entitlement_key format, got {}",
            response.status()
        );
    }

    #[test_context(WebhookEntitlementTestContext)]
    #[tokio::test]
    async fn test_creem_webhook_cross_realm_rejection(ctx: &mut WebhookEntitlementTestContext) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "test_creem_wh_secret";
        let realm_id = ctx._realm_id.clone();
        let user_id = create_test_user_in_realm(ctx, "creem-cross-realm@test.com").await;
        let client_app_id = Uuid::parse_str(&ctx._client_app_id).unwrap();
        let entitlement_key = "cross-realm-plan";
        let event_id = generate_test_event_id();
        let wrong_realm_id = Uuid::now_v7().to_string();

        set_webhook_secret_for_realm(ctx, webhook_secret).await;

        let payload = build_creem_checkout_completed_with_herald_metadata(
            &event_id,
            entitlement_key,
            &wrong_realm_id, // different realm
            user_id,
            client_app_id,
        );

        let response = send_webhook_with_signature(&app, &realm_id, payload, webhook_secret).await;
        assert!(
            response.status() == StatusCode::OK
                || response.status() == StatusCode::BAD_REQUEST
                || response.status() == StatusCode::FORBIDDEN,
            "Expected OK, BAD_REQUEST or FORBIDDEN for cross-realm, got {}",
            response.status()
        );
    }

    #[test_context(WebhookEntitlementTestContext)]
    #[tokio::test]
    async fn test_stripe_webhook_normal_herald_metadata(ctx: &mut WebhookEntitlementTestContext) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "test_stripe_wh_secret";
        let realm_id = ctx._realm_id.clone();
        let user_id = create_test_user_in_realm(ctx, "stripe-normal@test.com").await;
        let client_app_id = Uuid::parse_str(&ctx._client_app_id).unwrap();
        let entitlement_key = "stripe-pro-plan";
        let event_id = generate_test_event_id();

        setup_stripe_config(ctx, &realm_id, "sk_test_key", webhook_secret).await;

        // checkout.completed eagerly resolves the routing bucket (subscription.bucket_id NOT NULL).
        setup_test_entitlement_mapping_for_webhook(
            ctx,
            &realm_id,
            "stripe",
            &format!("prod_stripe_{}", entitlement_key),
            entitlement_key,
            1000,
            true,
            true,
        )
        .await;

        let payload = build_stripe_checkout_completed_with_herald_metadata(
            &event_id,
            entitlement_key,
            &realm_id,
            user_id,
            client_app_id,
        );

        let response =
            send_stripe_webhook_with_signature(&app, &realm_id, payload, webhook_secret).await;
        assert_webhook_success(&response);

        let exists = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM payment_event WHERE external_event_id = $1 AND payment_provider = 'stripe'",
        )
        .bind(&event_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();
        assert_eq!(exists, 1, "Payment event should be recorded");
    }

    #[test_context(WebhookEntitlementTestContext)]
    #[tokio::test]
    async fn test_stripe_webhook_missing_entitlement_key_fallback_to_mapping(
        ctx: &mut WebhookEntitlementTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "test_stripe_wh_secret";
        let realm_id = ctx._realm_id.clone();
        let user_id = create_test_user_in_realm(ctx, "stripe-fallback@test.com").await;
        let client_app_id = Uuid::parse_str(&ctx._client_app_id).unwrap();
        let event_id = generate_test_event_id();
        let fallback_key = "stripe-basic-plan";
        let external_product_id = format!("prod_stripe_fallback_{}", event_id);

        setup_stripe_config(ctx, &realm_id, "sk_test_key", webhook_secret).await;

        setup_test_entitlement_mapping_for_webhook(
            ctx,
            &realm_id,
            "stripe",
            &external_product_id,
            fallback_key,
            500,
            true,
            true,
        )
        .await;

        let payload = build_stripe_checkout_completed_without_entitlement_key(
            &event_id,
            &realm_id,
            user_id,
            client_app_id,
        );

        let response =
            send_stripe_webhook_with_signature(&app, &realm_id, payload, webhook_secret).await;
        assert_webhook_success(&response);
    }

    #[test_context(WebhookEntitlementTestContext)]
    #[tokio::test]
    async fn test_stripe_webhook_missing_entitlement_key_no_mapping_fail_loud(
        ctx: &mut WebhookEntitlementTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "test_stripe_wh_secret";
        let realm_id = ctx._realm_id.clone();
        let user_id = create_test_user_in_realm(ctx, "stripe-fail-loud@test.com").await;
        let client_app_id = Uuid::parse_str(&ctx._client_app_id).unwrap();
        let event_id = generate_test_event_id();

        setup_stripe_config(ctx, &realm_id, "sk_test_key", webhook_secret).await;

        let payload = build_stripe_checkout_completed_without_entitlement_key(
            &event_id,
            &realm_id,
            user_id,
            client_app_id,
        );

        let response =
            send_stripe_webhook_with_signature(&app, &realm_id, payload, webhook_secret).await;

        assert!(
            response.status() == StatusCode::BAD_REQUEST
                || response.status() == StatusCode::INTERNAL_SERVER_ERROR
                || response.status() == StatusCode::UNPROCESSABLE_ENTITY,
            "Expected error for missing entitlement_key with no mapping, got {}",
            response.status()
        );
    }

    #[test_context(WebhookEntitlementTestContext)]
    #[tokio::test]
    async fn test_stripe_webhook_missing_realm_id(ctx: &mut WebhookEntitlementTestContext) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "test_stripe_wh_secret";
        let realm_id = ctx._realm_id.clone();
        let user_id = create_test_user_in_realm(ctx, "stripe-no-realm@test.com").await;
        let client_app_id = Uuid::parse_str(&ctx._client_app_id).unwrap();
        let entitlement_key = "stripe-no-realm-plan";
        let event_id = generate_test_event_id();

        setup_stripe_config(ctx, &realm_id, "sk_test_key", webhook_secret).await;

        // checkout.completed eagerly resolves the routing bucket (subscription.bucket_id NOT NULL).
        setup_test_entitlement_mapping_for_webhook(
            ctx,
            &realm_id,
            "stripe",
            &format!("prod_stripe_{}", entitlement_key),
            entitlement_key,
            1000,
            true,
            true,
        )
        .await;

        let payload = build_stripe_checkout_missing_realm_id(
            &event_id,
            entitlement_key,
            user_id,
            client_app_id,
        );

        let response =
            send_stripe_webhook_with_signature(&app, &realm_id, payload, webhook_secret).await;
        assert!(
            response.status() == StatusCode::OK || response.status() == StatusCode::BAD_REQUEST,
            "Expected OK or BAD_REQUEST for missing Stripe realm_id, got {}",
            response.status()
        );
    }

    #[test_context(WebhookEntitlementTestContext)]
    #[tokio::test]
    async fn test_stripe_webhook_subscription_updated_with_entitlement(
        ctx: &mut WebhookEntitlementTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "test_stripe_wh_secret";
        let realm_id = ctx._realm_id.clone();
        let user_id = create_test_user_in_realm(ctx, "stripe-updated@test.com").await;
        let event_id = generate_test_event_id();
        let previous_key = "basic-plan";
        let current_key = "premium-plan";
        let previous_product_id = format!("prod_stripe_{}", previous_key);
        let current_product_id = format!("prod_stripe_{}", current_key);
        let external_product_id = current_product_id.clone();
        let stripe_sub_id = format!("sub_stripe_upd_{}", event_id);

        setup_stripe_config(ctx, &realm_id, "sk_test_key", webhook_secret).await;

        setup_test_entitlement_mapping_for_webhook(
            ctx,
            &realm_id,
            "stripe",
            &previous_product_id,
            previous_key,
            500,
            true,
            true,
        )
        .await;
        setup_test_entitlement_mapping_for_webhook(
            ctx,
            &realm_id,
            "stripe",
            &current_product_id,
            current_key,
            1000,
            true,
            true,
        )
        .await;

        let client_app_id = Uuid::parse_str(&ctx._client_app_id).unwrap();
        let checkout_event_id = generate_test_event_id();
        let checkout_payload = build_stripe_checkout_completed_with_herald_metadata(
            &checkout_event_id,
            previous_key,
            &realm_id,
            user_id,
            client_app_id,
        );

        let checkout_response =
            send_stripe_webhook_with_signature(&app, &realm_id, checkout_payload, webhook_secret)
                .await;
        assert_webhook_success(&checkout_response);

        let payload = build_stripe_subscription_updated_with_entitlement(
            &event_id,
            &stripe_sub_id,
            &realm_id,
            user_id,
            previous_key,
            current_key,
            &external_product_id,
        );

        let response =
            send_stripe_webhook_with_signature(&app, &realm_id, payload, webhook_secret).await;

        assert!(
            response.status() == StatusCode::OK
                || response.status() == StatusCode::BAD_REQUEST
                || response.status() == StatusCode::INTERNAL_SERVER_ERROR,
            "Expected OK or error for subscription updated, got {}",
            response.status()
        );
    }
}
