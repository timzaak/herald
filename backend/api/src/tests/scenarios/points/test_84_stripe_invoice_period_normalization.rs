// Renewal grant on a REALISTIC Stripe Invoice payload (sibling to test_81): an Invoice has NO top-level current_period_* and uses lines.data (not items.data);
// each subscription line's period.{start,end} IS the billing period being paid. Before the fix the handler read items/top-level only → renewal credits SILENTLY NEVER GRANTED;
// the fix swaps in normalize_stripe_invoice_period (lines.data[].period.{start,end}). End-to-end via the webhook HTTP path (normalizer private; unit tests owned in api-billing).
// P0 quadrants: (g) single-line period → Some → grant; (h) no line with a period → None → SKIP.

use crate::tests::helpers::points_helpers::{assert_derived_balance, get_user_quota_entitlements};
use crate::tests::helpers::webhook_helpers::{
    assert_webhook_success, generate_test_event_id, send_stripe_webhook_with_signature,
    setup_test_entitlement_mapping_for_webhook,
};
use crate::tests::schema_test_context::SchemaTestContext;
use herald_core::domain::points::entities::CreditType;
use test_context::test_context;
use uuid::Uuid;

// Local helpers mirror test_81, kept self-contained.

async fn create_user(ctx: &SchemaTestContext, realm_id: &str, email: &str) -> Uuid {
    let user_id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO account (id, realm_id, email, password, status)
         VALUES ($1, $2, $3, $4, 1)
         ON CONFLICT (realm_id, email) DO NOTHING",
    )
    .bind(user_id)
    .bind(realm_id)
    .bind(email)
    .bind("$2a$12$dummy_password_hash")
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to create test user");
    user_id
}

/// Builds a Stripe invoice.payment_succeeded event with a REALISTIC Invoice data.object (no top-level current_period_*; lines under lines.data).
/// Caller controls whether the subscription line carries period: Some → grant fires; None → skipped (P0).
pub(crate) fn build_stripe_invoice_payment_succeeded_event(
    event_id: &str,
    realm_id: &str,
    user_id: Uuid,
    entitlement_key: &str,
    stripe_subscription_id: &str,
    line_period: Option<(i64, i64)>,
) -> serde_json::Value {
    let mut line = serde_json::json!({
        "id": format!("il_{}", event_id),
        "object": "line_item",
        "type": "subscription",
        "subscription": stripe_subscription_id,
        "quantity": 1,
        "amount": 2500,
        "currency": "usd",
    });
    if let Some((start, end)) = line_period {
        line["period"] = serde_json::json!({ "start": start, "end": end });
    }

    serde_json::json!({
        "id": event_id,
        "object": "event",
        "type": "invoice.payment_succeeded",
        "api_version": "2020-08-27",
        "created": chrono::Utc::now().timestamp(),
        "data": {
            "object": {
                "id": format!("in_{}", event_id),
                "object": "invoice",
                "status": "paid",
                "subscription": stripe_subscription_id,
                "amount_paid": 2500,
                "currency": "usd",
                "lines": { "data": [ line ] },
                "metadata": {
                    "herald_realm_id": realm_id,
                    "herald_user_id": user_id.to_string(),
                    "herald_entitlement_key": entitlement_key,
                    "userId": user_id.to_string(),
                }
            }
        }
    })
}

// Quadrant (g): single-line period → Some → renewal grant (US-EM-004 场景2); the current-period grant is immediately available (effective_at = period_start <= now).
// Regression guard: before the fix normalize_stripe_period against an Invoice always returned None → renewals silently never granted.
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_stripe_invoice_period_normalized_drives_renewal_grant(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let user_id = create_user(ctx, &realm_id, "be-t05-stripe-inv-ok@example.com").await;

    let entitlement_key = format!("be-t05-stripe-inv-ok-{}", Uuid::now_v7());
    let external_product_id = format!("prod_{}", entitlement_key);
    let event_id = generate_test_event_id();
    let webhook_secret = "test_stripe_wh_secret";
    let stripe_subscription_id = format!("sub_inv_ok_{}", Uuid::now_v7());

    crate::tests::helpers::billing_helpers::setup_stripe_config(
        ctx,
        &realm_id,
        "sk_test_key",
        webhook_secret,
    )
    .await;

    let mapping_id = setup_test_entitlement_mapping_for_webhook(
        ctx,
        &realm_id,
        "stripe",
        &external_product_id,
        &entitlement_key,
        1000,
        true,
        true,
    )
    .await;
    crate::tests::helpers::points_helpers::seed_subscription_renewal_rule(
        &ctx.app_state.pool,
        &realm_id,
        mapping_id,
        1000,
    )
    .await;

    let now = chrono::Utc::now();
    let period_start = now - chrono::Duration::seconds(10);
    let period_end = now + chrono::Duration::days(30);
    let event = build_stripe_invoice_payment_succeeded_event(
        &event_id,
        &realm_id,
        user_id,
        &entitlement_key,
        &stripe_subscription_id,
        Some((period_start.timestamp(), period_end.timestamp())),
    );

    let app = ctx.create_unified_test_router();
    let response = send_stripe_webhook_with_signature(&app, &realm_id, event, webhook_secret).await;
    assert_webhook_success(&response);

    let entitlements =
        get_user_quota_entitlements(ctx, user_id, CreditType::SubscriptionCredit).await;
    assert!(
        !entitlements.is_empty(),
        "Stripe invoice single-line period must normalize to Some and drive a renewal grant; \
         got 0 subscription_credit quota entitlements"
    );

    assert_derived_balance(
        ctx,
        user_id,
        &realm_id,
        CreditType::SubscriptionCredit,
        1000,
    )
    .await;
}

// Scenario (h): Stripe invoice with NO line carrying a period → None → SKIP

// Quadrant (h): no line with a period → None → SKIP (US-EM-004 场景2): renewal counterpart to test_81 (d) — a fallback to event-time-as-period must not reappear.
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_stripe_invoice_no_line_period_skips_renewal_grant(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let user_id = create_user(ctx, &realm_id, "be-t05-stripe-inv-miss@example.com").await;

    let entitlement_key = format!("be-t05-stripe-inv-miss-{}", Uuid::now_v7());
    let external_product_id = format!("prod_{}", entitlement_key);
    let event_id = generate_test_event_id();
    let webhook_secret = "test_stripe_wh_secret";
    let stripe_subscription_id = format!("sub_inv_miss_{}", Uuid::now_v7());

    crate::tests::helpers::billing_helpers::setup_stripe_config(
        ctx,
        &realm_id,
        "sk_test_key",
        webhook_secret,
    )
    .await;

    setup_test_entitlement_mapping_for_webhook(
        ctx,
        &realm_id,
        "stripe",
        &external_product_id,
        &entitlement_key,
        1000,
        true,
        true,
    )
    .await;

    let event = build_stripe_invoice_payment_succeeded_event(
        &event_id,
        &realm_id,
        user_id,
        &entitlement_key,
        &stripe_subscription_id,
        None,
    );

    let app = ctx.create_unified_test_router();
    let response = send_stripe_webhook_with_signature(&app, &realm_id, event, webhook_secret).await;
    assert_webhook_success(&response);

    let entitlements =
        get_user_quota_entitlements(ctx, user_id, CreditType::SubscriptionCredit).await;
    assert!(
        entitlements.is_empty(),
        "Stripe invoice with NO line carrying a period must SKIP the renewal grant (P0 — \
         never guess); got {} subscription_credit quota entitlements",
        entitlements.len()
    );

    assert_derived_balance(ctx, user_id, &realm_id, CreditType::SubscriptionCredit, 0).await;
}
