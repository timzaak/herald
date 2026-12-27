// US-PA-003 — forged webhooks must be rejected with 401 (auth failure per the
// utoipa contract) at the HTTP boundary AND leave no payment_event row: a
// forged-but-persisted event is a fulfillment integrity hole.

#[cfg(test)]
mod tests {
    use crate::tests::helpers::billing_helpers::setup_stripe_config;
    use crate::tests::helpers::webhook_helpers::{
        generate_test_event_id, send_stripe_webhook_with_signature,
        send_stripe_webhook_without_signature, send_webhook_with_invalid_signature,
    };
    use crate::tests::schema_test_context::SchemaTestContext;
    use axum::http::StatusCode;
    use serde_json::json;
    use test_context::test_context;

    use SchemaTestContext as SignatureRejectionTestContext;

    async fn payment_event_count(ctx: &SignatureRejectionTestContext, realm_id: &str) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM payment_event WHERE realm_id = $1")
            .bind(realm_id)
            .fetch_one(&ctx.app_state.pool)
            .await
            .expect("Failed to count payment_event rows")
    }

    fn stripe_event_payload() -> serde_json::Value {
        json!({
            "id": generate_test_event_id(),
            "type": "checkout.session.completed",
            "data": { "object": { "mode": "payment" } }
        })
    }

    fn creem_event_payload() -> serde_json::Value {
        json!({
            "id": generate_test_event_id(),
            "eventType": "checkout.completed",
            "payload": { "metadata": {} }
        })
    }

    #[test_context(SignatureRejectionTestContext)]
    #[tokio::test]
    async fn test_scenario_stripe_forged_signature_rejected_401(
        ctx: &mut SignatureRejectionTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let realm_id = ctx._realm_id.clone();
        setup_stripe_config(ctx, &realm_id, "sk_test_key", "whsec_real_secret").await;

        // Valid header format, but HMAC computed under an attacker-chosen
        // secret instead of the configured one.
        let payload = stripe_event_payload();
        let resp = send_stripe_webhook_with_signature(
            &app,
            &realm_id,
            payload,
            "whsec_attacker_known_secret",
        )
        .await;
        assert_eq!(
            resp.status(),
            StatusCode::UNAUTHORIZED,
            "A forged Stripe signature must be rejected as 401, got {}",
            resp.status()
        );
        assert_eq!(
            payment_event_count(ctx, &realm_id).await,
            0,
            "A forged Stripe callback must not persist any payment_event"
        );
    }

    #[test_context(SignatureRejectionTestContext)]
    #[tokio::test]
    async fn test_scenario_stripe_missing_signature_rejected_400(
        ctx: &mut SignatureRejectionTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let realm_id = ctx._realm_id.clone();
        setup_stripe_config(ctx, &realm_id, "sk_test_key", "whsec_real_secret").await;

        let payload = stripe_event_payload();
        let resp = send_stripe_webhook_without_signature(&app, &realm_id, payload).await;
        assert_eq!(
            resp.status(),
            StatusCode::BAD_REQUEST,
            "Missing stripe-signature header is a malformed request (400), got {}",
            resp.status()
        );
        assert_eq!(
            payment_event_count(ctx, &realm_id).await,
            0,
            "An unsigned Stripe callback must not persist any payment_event"
        );
    }

    #[test_context(SignatureRejectionTestContext)]
    #[tokio::test]
    async fn test_scenario_creem_forged_signature_rejected_401(
        ctx: &mut SignatureRejectionTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let realm_id = ctx._realm_id.clone();
        ctx.with_creem_config(
            &realm_id,
            Some("test_api_key"),
            Some("whsec_creem_real"),
            Some(30),
        )
        .await;

        let resp =
            send_webhook_with_invalid_signature(&app, &realm_id, creem_event_payload()).await;
        assert_eq!(
            resp.status(),
            StatusCode::UNAUTHORIZED,
            "A forged Creem signature must be rejected as 401, got {}",
            resp.status()
        );
        assert_eq!(
            payment_event_count(ctx, &realm_id).await,
            0,
            "A forged Creem callback must not persist any payment_event"
        );
    }
}
