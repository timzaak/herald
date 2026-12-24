// US-AP-001, US-AP-002 — async points strategy: default conservative (no
// fulfillment on unpaid), eager fulfills immediately, invalid value falls back to conservative.

#[cfg(test)]
mod tests {
    use crate::tests::helpers::async_payment_helpers::{
        create_one_time_mapping, create_pending_payment_attempt, create_points_wallet,
        create_recurring_mapping, create_test_user, get_payment_attempt_status,
        get_subscription_balance, get_topup_balance, set_async_points_strategy,
    };
    use crate::tests::helpers::billing_helpers::setup_stripe_config;
    use crate::tests::helpers::webhook_helpers::{
        generate_test_event_id, send_stripe_webhook_with_signature,
    };
    use crate::tests::schema_test_context::SchemaTestContext;
    use axum::http::StatusCode;
    use serde_json::json;
    use test_context::test_context;
    use uuid::Uuid;

    use SchemaTestContext as StrategyTestContext;

    fn build_stripe_checkout_completed_unpaid(
        event_id: &str,
        realm_id: &str,
        user_id: Uuid,
        client_app_id: Uuid,
        attempt_id: Uuid,
        entitlement_key: &str,
    ) -> serde_json::Value {
        json!({
            "id": event_id,
            "object": "event",
            "type": "checkout.session.completed",
            "api_version": "2020-08-27",
            "created": chrono::Utc::now().timestamp(),
            "data": {
                "object": {
                    "id": format!("cs_test_{}", Uuid::now_v7()),
                    "object": "checkout.session",
                    "status": "complete",
                    "payment_status": "unpaid",
                    "mode": "payment",
                    "metadata": {
                        "attemptId": attempt_id.to_string(),
                        "herald_realm_id": realm_id,
                        "herald_user_id": user_id.to_string(),
                        "herald_client_app_id": client_app_id.to_string(),
                        "herald_entitlement_key": entitlement_key,
                        "clientAppId": client_app_id.to_string(),
                    },
                    "display_items": [{
                        "price": {
                            "product": format!("prod_stripe_{}", entitlement_key),
                        }
                    }]
                }
            }
        })
    }

    fn build_stripe_checkout_completed_unpaid_subscription(
        event_id: &str,
        realm_id: &str,
        user_id: Uuid,
        client_app_id: Uuid,
        attempt_id: Uuid,
        entitlement_key: &str,
        subscription_id: &str,
    ) -> serde_json::Value {
        json!({
            "id": event_id,
            "object": "event",
            "type": "checkout.session.completed",
            "api_version": "2020-08-27",
            "created": chrono::Utc::now().timestamp(),
            "data": {
                "object": {
                    "id": format!("cs_test_{}", Uuid::now_v7()),
                    "object": "checkout.session",
                    "status": "complete",
                    "payment_status": "unpaid",
                    "mode": "subscription",
                    "subscription": subscription_id,
                    "metadata": {
                        "attemptId": attempt_id.to_string(),
                        "herald_realm_id": realm_id,
                        "herald_user_id": user_id.to_string(),
                        "herald_client_app_id": client_app_id.to_string(),
                        "herald_entitlement_key": entitlement_key,
                        "clientAppId": client_app_id.to_string(),
                    },
                    "display_items": [{
                        "price": {
                            "product": format!("prod_stripe_{}", entitlement_key),
                        }
                    }]
                }
            }
        })
    }

    fn build_stripe_checkout_completed_paid(
        event_id: &str,
        realm_id: &str,
        user_id: Uuid,
        client_app_id: Uuid,
        attempt_id: Uuid,
        entitlement_key: &str,
    ) -> serde_json::Value {
        json!({
            "id": event_id,
            "object": "event",
            "type": "checkout.session.completed",
            "api_version": "2020-08-27",
            "created": chrono::Utc::now().timestamp(),
            "data": {
                "object": {
                    "id": format!("cs_test_{}", Uuid::now_v7()),
                    "object": "checkout.session",
                    "status": "complete",
                    "payment_status": "paid",
                    "mode": "payment",
                    "customer": format!("cus_test_{}", Uuid::now_v7()),
                    "payment_intent": format!("pi_test_{}", Uuid::now_v7()),
                    "metadata": {
                        "attemptId": attempt_id.to_string(),
                        "herald_realm_id": realm_id,
                        "herald_user_id": user_id.to_string(),
                        "herald_client_app_id": client_app_id.to_string(),
                        "herald_entitlement_key": entitlement_key,
                        "clientAppId": client_app_id.to_string(),
                    },
                    "display_items": [{
                        "price": {
                            "product": format!("prod_stripe_{}", entitlement_key),
                        }
                    }]
                }
            }
        })
    }

    // US-AP-001 — no config row defaults to conservative.
    #[test_context(StrategyTestContext)]
    #[tokio::test]
    async fn test_strategy_default_is_conservative(ctx: &mut StrategyTestContext) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "whsec_strategy_default";
        let realm_id = ctx._realm_id.clone();
        let client_app_id = Uuid::parse_str(&ctx._client_app_id).unwrap();
        let entitlement_key = "strategy-default";

        setup_stripe_config(ctx, &realm_id, "sk_test_default", webhook_secret).await;
        let mapping_id = create_one_time_mapping(ctx, &realm_id, entitlement_key, 500).await;
        let user_id = create_test_user(ctx, &realm_id, "strategy-default@test.com").await;
        create_points_wallet(ctx, user_id, &realm_id).await;
        let attempt_id = create_pending_payment_attempt(ctx, &realm_id, user_id, mapping_id).await;

        let event_id = generate_test_event_id();
        let payload = build_stripe_checkout_completed_unpaid(
            &event_id,
            &realm_id,
            user_id,
            client_app_id,
            attempt_id,
            entitlement_key,
        );
        let response =
            send_stripe_webhook_with_signature(&app, &realm_id, payload, webhook_secret).await;
        assert_eq!(response.status(), StatusCode::OK, "Expected 200 OK");

        let attempt_status = get_payment_attempt_status(ctx, attempt_id)
            .await
            .expect("Payment attempt should exist");
        assert_eq!(
            attempt_status, "Pending",
            "Attempt should remain Pending under default conservative strategy"
        );

        let topup = get_topup_balance(ctx, user_id, &realm_id).await;
        assert_eq!(
            topup, 0,
            "No points should be granted under conservative strategy"
        );
    }

    // US-AP-001, US-AP-002 — explicit eager config fulfills immediately on unpaid.
    #[test_context(StrategyTestContext)]
    #[tokio::test]
    async fn test_strategy_eager_configured(ctx: &mut StrategyTestContext) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "whsec_strategy_eager";
        let realm_id = ctx._realm_id.clone();
        let client_app_id = Uuid::parse_str(&ctx._client_app_id).unwrap();
        let entitlement_key = "strategy-eager";

        setup_stripe_config(ctx, &realm_id, "sk_test_eager", webhook_secret).await;
        set_async_points_strategy(ctx, &realm_id, "eager").await;
        let mapping_id = create_one_time_mapping(ctx, &realm_id, entitlement_key, 500).await;
        let user_id = create_test_user(ctx, &realm_id, "strategy-eager@test.com").await;
        create_points_wallet(ctx, user_id, &realm_id).await;
        let attempt_id = create_pending_payment_attempt(ctx, &realm_id, user_id, mapping_id).await;

        let event_id = generate_test_event_id();
        let payload = build_stripe_checkout_completed_unpaid(
            &event_id,
            &realm_id,
            user_id,
            client_app_id,
            attempt_id,
            entitlement_key,
        );
        let response =
            send_stripe_webhook_with_signature(&app, &realm_id, payload, webhook_secret).await;
        assert_eq!(response.status(), StatusCode::OK, "Expected 200 OK");

        let attempt_status = get_payment_attempt_status(ctx, attempt_id)
            .await
            .expect("Payment attempt should exist");
        assert_eq!(
            attempt_status, "Succeeded",
            "Attempt should be Succeeded under eager strategy"
        );

        let topup = get_topup_balance(ctx, user_id, &realm_id).await;
        assert_eq!(
            topup, 500,
            "topup_balance should be 500 under eager strategy"
        );
    }

    // US-AP-001 — invalid strategy value treated as conservative (safety net).
    #[test_context(StrategyTestContext)]
    #[tokio::test]
    async fn test_strategy_invalid_value_treated_as_conservative(ctx: &mut StrategyTestContext) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "whsec_strategy_invalid";
        let realm_id = ctx._realm_id.clone();
        let client_app_id = Uuid::parse_str(&ctx._client_app_id).unwrap();
        let entitlement_key = "strategy-invalid";

        setup_stripe_config(ctx, &realm_id, "sk_test_invalid", webhook_secret).await;
        set_async_points_strategy(ctx, &realm_id, "garbage").await;
        let mapping_id = create_one_time_mapping(ctx, &realm_id, entitlement_key, 500).await;
        let user_id = create_test_user(ctx, &realm_id, "strategy-invalid@test.com").await;
        create_points_wallet(ctx, user_id, &realm_id).await;
        let attempt_id = create_pending_payment_attempt(ctx, &realm_id, user_id, mapping_id).await;

        let event_id = generate_test_event_id();
        let payload = build_stripe_checkout_completed_unpaid(
            &event_id,
            &realm_id,
            user_id,
            client_app_id,
            attempt_id,
            entitlement_key,
        );
        let response =
            send_stripe_webhook_with_signature(&app, &realm_id, payload, webhook_secret).await;
        assert_eq!(response.status(), StatusCode::OK, "Expected 200 OK");

        let attempt_status = get_payment_attempt_status(ctx, attempt_id)
            .await
            .expect("Payment attempt should exist");
        assert_eq!(
            attempt_status, "Pending",
            "Attempt should remain Pending with invalid strategy value"
        );

        let topup = get_topup_balance(ctx, user_id, &realm_id).await;
        assert_eq!(
            topup, 0,
            "No points should be granted with invalid strategy value"
        );
    }

    // US-AP-002 — eager + one-time + unpaid fulfills with topup_balance.
    #[test_context(StrategyTestContext)]
    #[tokio::test]
    async fn test_checkout_completed_eager_unpaid_fulfills_one_time(ctx: &mut StrategyTestContext) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "whsec_eager_onetime";
        let realm_id = ctx._realm_id.clone();
        let client_app_id = Uuid::parse_str(&ctx._client_app_id).unwrap();
        let entitlement_key = "eager-onetime";

        setup_stripe_config(ctx, &realm_id, "sk_test_eager_ot", webhook_secret).await;
        set_async_points_strategy(ctx, &realm_id, "eager").await;
        let mapping_id = create_one_time_mapping(ctx, &realm_id, entitlement_key, 500).await;
        let user_id = create_test_user(ctx, &realm_id, "eager-onetime@test.com").await;
        create_points_wallet(ctx, user_id, &realm_id).await;
        let attempt_id = create_pending_payment_attempt(ctx, &realm_id, user_id, mapping_id).await;

        let event_id = generate_test_event_id();
        let payload = build_stripe_checkout_completed_unpaid(
            &event_id,
            &realm_id,
            user_id,
            client_app_id,
            attempt_id,
            entitlement_key,
        );
        let response =
            send_stripe_webhook_with_signature(&app, &realm_id, payload, webhook_secret).await;
        assert_eq!(response.status(), StatusCode::OK, "Expected 200 OK");

        let attempt_status = get_payment_attempt_status(ctx, attempt_id)
            .await
            .expect("Payment attempt should exist");
        assert_eq!(
            attempt_status, "Succeeded",
            "One-time attempt should be Succeeded under eager strategy"
        );

        let topup = get_topup_balance(ctx, user_id, &realm_id).await;
        assert_eq!(
            topup, 500,
            "topup_balance should be 500 for one-time eager fulfillment"
        );
    }

    // US-AP-002 — eager must not double-grant the normal paid path (regression guard).
    #[test_context(StrategyTestContext)]
    #[tokio::test]
    async fn test_checkout_completed_eager_paid_fulfills_normally(ctx: &mut StrategyTestContext) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "whsec_eager_paid";
        let realm_id = ctx._realm_id.clone();
        let client_app_id = Uuid::parse_str(&ctx._client_app_id).unwrap();
        let entitlement_key = "eager-paid";

        setup_stripe_config(ctx, &realm_id, "sk_test_eager_paid", webhook_secret).await;
        set_async_points_strategy(ctx, &realm_id, "eager").await;
        let mapping_id = create_one_time_mapping(ctx, &realm_id, entitlement_key, 500).await;
        let user_id = create_test_user(ctx, &realm_id, "eager-paid@test.com").await;
        create_points_wallet(ctx, user_id, &realm_id).await;
        let attempt_id = create_pending_payment_attempt(ctx, &realm_id, user_id, mapping_id).await;

        let event_id = generate_test_event_id();
        let payload = build_stripe_checkout_completed_paid(
            &event_id,
            &realm_id,
            user_id,
            client_app_id,
            attempt_id,
            entitlement_key,
        );
        let response =
            send_stripe_webhook_with_signature(&app, &realm_id, payload, webhook_secret).await;
        assert_eq!(response.status(), StatusCode::OK, "Expected 200 OK");

        let attempt_status = get_payment_attempt_status(ctx, attempt_id)
            .await
            .expect("Payment attempt should exist");
        assert_eq!(
            attempt_status, "Succeeded",
            "Paid attempt should be Succeeded regardless of strategy"
        );

        let topup = get_topup_balance(ctx, user_id, &realm_id).await;
        assert_eq!(
            topup, 500,
            "topup_balance should be exactly 500 (not doubled) for paid eager checkout"
        );
    }

    // US-AP-002 — eager + subscription + unpaid fulfills with subscription_balance.
    #[test_context(StrategyTestContext)]
    #[tokio::test]
    async fn test_checkout_completed_eager_unpaid_fulfills_subscription(
        ctx: &mut StrategyTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let webhook_secret = "whsec_eager_sub";
        let realm_id = ctx._realm_id.clone();
        let client_app_id = Uuid::parse_str(&ctx._client_app_id).unwrap();
        let entitlement_key = "eager-sub";

        setup_stripe_config(ctx, &realm_id, "sk_test_eager_sub", webhook_secret).await;
        set_async_points_strategy(ctx, &realm_id, "eager").await;
        let mapping_id = create_recurring_mapping(ctx, &realm_id, entitlement_key, 500).await;
        let user_id = create_test_user(ctx, &realm_id, "eager-sub@test.com").await;
        create_points_wallet(ctx, user_id, &realm_id).await;
        let attempt_id = create_pending_payment_attempt(ctx, &realm_id, user_id, mapping_id).await;

        let event_id = generate_test_event_id();
        let stripe_sub_id = format!("sub_test_{}", Uuid::now_v7());
        let payload = build_stripe_checkout_completed_unpaid_subscription(
            &event_id,
            &realm_id,
            user_id,
            client_app_id,
            attempt_id,
            entitlement_key,
            &stripe_sub_id,
        );
        let response =
            send_stripe_webhook_with_signature(&app, &realm_id, payload, webhook_secret).await;
        assert_eq!(response.status(), StatusCode::OK, "Expected 200 OK");

        let attempt_status = get_payment_attempt_status(ctx, attempt_id)
            .await
            .expect("Payment attempt should exist");
        assert_eq!(
            attempt_status, "Succeeded",
            "Subscription attempt should be Succeeded under eager strategy"
        );

        let sub_balance = get_subscription_balance(ctx, user_id, &realm_id).await;
        assert_eq!(
            sub_balance, 500,
            "subscription_balance should be 500 for subscription eager fulfillment"
        );
    }
    /// US-EM-003: a product may have many owners. Stripe can deliver either
    /// event first and its period start differs from our provisional timestamp.
    #[test_context(StrategyTestContext)]
    #[tokio::test]
    async fn stripe_subscription_order_preserves_each_buyer_and_grants_once(
        ctx: &mut StrategyTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let realm = ctx._realm_id.clone();
        let secret = "whsec_order";
        setup_stripe_config(ctx, &realm, "sk_test_order", secret).await;
        let mapping = create_recurring_mapping(ctx, &realm, "order", 500).await;
        let mut owners = Vec::new();
        for checkout_first in [true, false] {
            let user =
                create_test_user(ctx, &realm, &format!("order-{checkout_first}@test.com")).await;
            create_points_wallet(ctx, user, &realm).await;
            let attempt = create_pending_payment_attempt(ctx, &realm, user, mapping).await;
            let external = format!("sub_order_{user}");
            let mut checkout = build_stripe_checkout_completed_unpaid_subscription(
                &generate_test_event_id(),
                &realm,
                user,
                mapping,
                attempt,
                "order",
                &external,
            );
            checkout["data"]["object"]["payment_status"] = json!("paid");
            let start = chrono::Utc::now().timestamp() - 60;
            let created = json!({
                "id": generate_test_event_id(), "type": "customer.subscription.created", "created": start,
                "data": {"object": {
                    "id": external, "object":"subscription", "status":"active",
                    "current_period_start": start, "current_period_end": start + 2592000,
                    "metadata": checkout["data"]["object"]["metadata"],
                    "items":{"data":[{"price":{"product":"prod_stripe_order"}}]}
                }}
            });
            let events = if checkout_first {
                [checkout, created]
            } else {
                [created, checkout]
            };
            for event in events {
                let response =
                    send_stripe_webhook_with_signature(&app, &realm, event, secret).await;
                assert_eq!(response.status(), StatusCode::OK);
            }
            owners.push((external, user));
        }
        for (external, user) in owners {
            let stored: Vec<Uuid> = sqlx::query_scalar("SELECT user_id FROM subscription WHERE payment_provider='stripe' AND external_subscription_id=$1")
                .bind(external).fetch_all(&ctx.app_state.pool).await.unwrap();
            assert_eq!(stored, vec![user]);
            assert_eq!(get_subscription_balance(ctx, user, &realm).await, 500);
        }
    }
}
