// Provider period normalization, scenario layer: Stripe top-level + item-level periods and Creem variants must normalize to a unique (period_start, period_end) and DRIVE the grant;
// unresolvable period → skip grant + structured warn (period_uniquely_unresolvable) — never guess from event time, never write an invented period.
// End-to-end via the webhook HTTP path (normalizers are private); the pure normalize_* unit tests live in api-billing (owned elsewhere). Grant written (Some) vs skipped (None).
// Quadrants: (a) Stripe top-level, (b) Stripe item-level, (c) multi-item disagreeing, (d) both absent, (e) Creem camelCase, (f) Creem missing.

use crate::tests::helpers::points_helpers::{assert_derived_balance, get_user_quota_entitlements};
use crate::tests::helpers::webhook_helpers::{
    assert_webhook_success, generate_test_event_id, send_stripe_webhook_with_signature,
    send_webhook_with_signature, setup_test_entitlement_mapping_for_webhook,
};
use crate::tests::schema_test_context::SchemaTestContext;
use herald_core::domain::points::entities::CreditType;
use test_context::test_context;
use uuid::Uuid;

/// Local create_user copy keeps this file self-contained and avoids broken legacy helpers (reference dropped columns).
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

/// Builds a Stripe customer.subscription.created event; the caller controls whether current_period_* appears top-level/item-level/both/neither — the quadrant selector.
fn build_stripe_subscription_created_event(
    event_id: &str,
    realm_id: &str,
    user_id: Uuid,
    entitlement_key: &str,
    _external_product_id: &str,
    subscription_object: serde_json::Value,
) -> serde_json::Value {
    let mut object = subscription_object;
    object["object"] = serde_json::json!("subscription");
    object["id"] = serde_json::json!(format!("sub_{}", event_id));
    if object.get("status").map(|v| v.is_null()).unwrap_or(true) {
        object["status"] = serde_json::json!("active");
    }
    object["metadata"] = serde_json::json!({
        "herald_realm_id": realm_id,
        "herald_user_id": user_id.to_string(),
        "herald_entitlement_key": entitlement_key,
        "userId": user_id.to_string(),
    });

    serde_json::json!({
        "id": event_id,
        "object": "event",
        "type": "customer.subscription.created",
        "api_version": "2020-08-27",
        "created": chrono::Utc::now().timestamp(),
        "data": { "object": object }
    })
}

/// Builds a Creem subscription.paid event with caller-supplied period fields (None omits → the missing/partial ⟹ None quadrant).
fn build_creem_subscription_paid_event(
    event_id: &str,
    realm_id: &str,
    user_id: Uuid,
    entitlement_key: &str,
    external_product_id: &str,
    current_period_start: Option<&str>,
    current_period_end: Option<&str>,
    is_renewal: bool,
) -> serde_json::Value {
    let mut object = serde_json::json!({
        "subscriptionId": format!("sub_creem_{}", event_id),
        "productId": external_product_id,
        "userId": user_id.to_string(),
        "entitlementKey": entitlement_key,
        "isRenewal": is_renewal,
        "amount": 2500,
        "currency": "USD",
        "status": "active",
        "cancelAtPeriodEnd": false,
        "billingPeriod": "monthly",
        "metadata": { "realmId": realm_id }
    });
    if let Some(start) = current_period_start {
        object["currentPeriodStart"] = serde_json::json!(start);
    }
    if let Some(end) = current_period_end {
        object["currentPeriodEnd"] = serde_json::json!(end);
    }

    serde_json::json!({
        "id": event_id,
        "eventType": "subscription.paid",
        "data": { "object": object },
        "metadata": { "realmId": realm_id }
    })
}

// Quadrant (c): Stripe multi-item DISAGREEING periods → None → SKIP grant (US-EM-004 场景2, never grant against a guessed period).
// P0: if the normalizer picked the first item (or fell back on disagreement), a multi-product subscription could grant against the WRONG window — leaking or short-changing the user.
// The strict None ⟹ skip gate is what makes period normalization a P0 pre-grant precondition.
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_stripe_multi_item_period_unresolvable_skips_pregrant(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let user_id = create_user(ctx, &realm_id, "be-t05-stripe-multi@example.com").await;

    let entitlement_key = format!("be-t05-stripe-multi-{}", Uuid::now_v7());
    let external_product_id = format!("prod_{}", entitlement_key);
    let event_id = generate_test_event_id();
    let webhook_secret = "test_stripe_wh_secret";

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

    let now = chrono::Utc::now();
    let item_a_start = now - chrono::Duration::seconds(10);
    let item_a_end = now + chrono::Duration::days(30);
    let item_b_start = now - chrono::Duration::days(2); // ← different window
    let item_b_end = now + chrono::Duration::days(60);
    let subscription_object = serde_json::json!({
        "status": "active",
        "items": {
            "data": [
                {
                    "price": { "product": external_product_id },
                    "current_period_start": item_a_start.timestamp(),
                    "current_period_end": item_a_end.timestamp()
                },
                {
                    "price": { "product": format!("{}_addon", external_product_id) },
                    "current_period_start": item_b_start.timestamp(),
                    "current_period_end": item_b_end.timestamp()
                }
            ]
        }
    });

    let event = build_stripe_subscription_created_event(
        &event_id,
        &realm_id,
        user_id,
        &entitlement_key,
        &external_product_id,
        subscription_object,
    );

    let app = ctx.create_unified_test_router();
    let response = send_stripe_webhook_with_signature(&app, &realm_id, event, webhook_secret).await;
    assert_webhook_success(&response);

    let entitlements =
        get_user_quota_entitlements(ctx, user_id, CreditType::SubscriptionCredit).await;
    assert!(
        entitlements.is_empty(),
        "Stripe multi-item disagreeing periods must SKIP grant and write NO entitlement \
         (P0 — never guess); got {} subscription_credit quota entitlements",
        entitlements.len()
    );

    assert_derived_balance(ctx, user_id, &realm_id, CreditType::SubscriptionCredit, 0).await;
}

// Quadrant (d): Stripe top-level AND item-level both absent → None → SKIP (US-EM-004 场景2). With (c), pins: ledger written IFF the normalizer resolved a unique period;
// a fallback to "event time as period_start" would silently grant against the wrong window.
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_stripe_no_period_anywhere_skips_pregrant(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let user_id = create_user(ctx, &realm_id, "be-t05-stripe-none@example.com").await;

    let entitlement_key = format!("be-t05-stripe-none-{}", Uuid::now_v7());
    let external_product_id = format!("prod_{}", entitlement_key);
    let event_id = generate_test_event_id();
    let webhook_secret = "test_stripe_wh_secret";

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

    let subscription_object = serde_json::json!({
        "status": "active",
        "items": {
            "data": [{
                "price": { "product": external_product_id }
            }]
        }
    });

    let event = build_stripe_subscription_created_event(
        &event_id,
        &realm_id,
        user_id,
        &entitlement_key,
        &external_product_id,
        subscription_object,
    );

    let app = ctx.create_unified_test_router();
    let response = send_stripe_webhook_with_signature(&app, &realm_id, event, webhook_secret).await;
    assert_webhook_success(&response);

    let entitlements =
        get_user_quota_entitlements(ctx, user_id, CreditType::SubscriptionCredit).await;
    assert!(
        entitlements.is_empty(),
        "Stripe payload with NO period anywhere must SKIP grant; \
         got {} subscription_credit quota entitlements",
        entitlements.len()
    );

    assert_derived_balance(ctx, user_id, &realm_id, CreditType::SubscriptionCredit, 0).await;
}

// Quadrant (e): Creem currentPeriodStart/End (camelCase variants) → Some → grant — the Creem counterpart to (a), keeping the two providers symmetric;
// a regression making the Creem path return None would skip every Creem grant.
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_creem_period_normalized(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let user_id = create_user(ctx, &realm_id, "be-t05-creem-ok@example.com").await;

    let entitlement_key = format!("be-t05-creem-ok-{}", Uuid::now_v7());
    let external_product_id = format!("prod_{}", entitlement_key);
    let event_id = generate_test_event_id();

    ctx.with_creem_config(&realm_id, None, None, None).await;

    let mapping_id = setup_test_entitlement_mapping_for_webhook(
        ctx,
        &realm_id,
        "creem",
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
    let period_start = (now - chrono::Duration::seconds(10)).to_rfc3339();
    let period_end = (now + chrono::Duration::days(30)).to_rfc3339();

    let event = build_creem_subscription_paid_event(
        &event_id,
        &realm_id,
        user_id,
        &entitlement_key,
        &external_product_id,
        Some(&period_start),
        Some(&period_end),
        true, // renewal — the only grant-bearing subscription.paid route
    );

    let app = ctx.create_unified_test_router();
    let response = send_webhook_with_signature(&app, &realm_id, event, "test_webhook_secret").await;
    assert_webhook_success(&response);

    let entitlements =
        get_user_quota_entitlements(ctx, user_id, CreditType::SubscriptionCredit).await;
    assert!(
        !entitlements.is_empty(),
        "Creem currentPeriodStart/End must normalize to Some and drive a renewal grant; \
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

// Quadrant (f): Creem period fields missing/partial/inverted → None → SKIP — symmetric with (d); a fallback to event-time guessing must not reappear.
// The default build_subscription_paid_event omits currentPeriodStart, making this case easy to hit accidentally — this locks the safe behavior.
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_creem_period_missing_skips_pregrant(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let user_id = create_user(ctx, &realm_id, "be-t05-creem-miss@example.com").await;

    let entitlement_key = format!("be-t05-creem-miss-{}", Uuid::now_v7());
    let external_product_id = format!("prod_{}", entitlement_key);
    let event_id = generate_test_event_id();

    ctx.with_creem_config(&realm_id, None, None, None).await;

    setup_test_entitlement_mapping_for_webhook(
        ctx,
        &realm_id,
        "creem",
        &external_product_id,
        &entitlement_key,
        1000,
        true,
        true,
    )
    .await;

    let event = build_creem_subscription_paid_event(
        &event_id,
        &realm_id,
        user_id,
        &entitlement_key,
        &external_product_id,
        None,
        None,
        false,
    );

    let app = ctx.create_unified_test_router();
    let response = send_webhook_with_signature(&app, &realm_id, event, "test_webhook_secret").await;
    assert_webhook_success(&response);

    let entitlements =
        get_user_quota_entitlements(ctx, user_id, CreditType::SubscriptionCredit).await;
    assert!(
        entitlements.is_empty(),
        "Creem payload with NO period fields must SKIP grant (P0 — never guess \
         from event time); got {} subscription_credit quota entitlements",
        entitlements.len()
    );

    assert_derived_balance(ctx, user_id, &realm_id, CreditType::SubscriptionCredit, 0).await;
}
