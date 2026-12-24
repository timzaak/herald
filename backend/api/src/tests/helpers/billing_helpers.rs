#![allow(dead_code)]

use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use uuid::Uuid;

pub async fn setup_billing_admin_session(ctx: &mut TestContext, email: &str) -> String {
    let (admin_token, user_id) =
        crate::tests::helpers::create_admin_session_with_user(ctx, email, 1800).await;

    crate::tests::helpers::grant_realm_admin_role(ctx, &user_id).await;

    admin_token
}

pub async fn setup_billing_admin_session_with_user(
    ctx: &mut TestContext,
    email: &str,
) -> (String, Uuid) {
    let (admin_token, user_id) =
        crate::tests::helpers::create_admin_session_with_user(ctx, email, 1800).await;

    crate::tests::helpers::grant_realm_admin_role(ctx, &user_id).await;

    let user_uuid = Uuid::parse_str(&user_id).expect("Invalid user_id format");
    (admin_token, user_uuid)
}

pub async fn setup_test_entitlement_mapping(
    ctx: &mut TestContext,
    realm_id: &str,
    payment_provider: &str,
    external_product_id: &str,
    entitlement_key: &str,
) -> Uuid {
    let mapping_id = Uuid::now_v7();

    // Grant config lives in `points_distribution_rules` (owner = mapping), so
    // the mapping row carries no grant columns; a bare row defaults to disabled.
    sqlx::query(
        "INSERT INTO provider_entitlement_mappings
            (id, realm_id, payment_provider, external_product_id, entitlement_key, enabled)
         VALUES ($1, $2, $3, $4, $5, false)",
    )
    .bind(mapping_id)
    .bind(realm_id)
    .bind(payment_provider)
    .bind(external_product_id)
    .bind(entitlement_key)
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to create test entitlement mapping");

    mapping_id
}

/// Direct SQL, so the parent mapping's billing_type is not constrained by
/// domain-level validation.
#[allow(clippy::too_many_arguments)]
pub async fn seed_mapping_owned_fixed_rule(
    ctx: &mut TestContext,
    realm_id: &str,
    mapping_id: Uuid,
    bucket_id: Uuid,
    trigger_sources: &[&str],
    points_amount: i64,
    validity_days: i64,
    enabled: bool,
) {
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
    .bind(trigger_sources)
    .bind(points_amount)
    .bind(validity_days)
    .bind(enabled)
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to seed mapping-owned distribution rule");
}

#[allow(clippy::too_many_arguments)]
pub async fn setup_test_entitlement_mapping_with_points(
    ctx: &mut TestContext,
    realm_id: &str,
    payment_provider: &str,
    external_product_id: &str,
    entitlement_key: &str,
    points_per_period: i64,
    grant_on_subscribe: bool,
    enabled: bool,
) -> Uuid {
    let mapping_id = Uuid::now_v7();

    sqlx::query(
        "INSERT INTO provider_entitlement_mappings
            (id, realm_id, payment_provider, external_product_id, entitlement_key, enabled)
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(mapping_id)
    .bind(realm_id)
    .bind(payment_provider)
    .bind(external_product_id)
    .bind(entitlement_key)
    .bind(enabled)
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to create test entitlement mapping with points");

    if grant_on_subscribe {
        let bucket_id = crate::tests::helpers::points_helpers::ensure_test_bucket_for_realm(
            &ctx.app_state.pool,
            realm_id,
        )
        .await;
        seed_mapping_owned_fixed_rule(
            ctx,
            realm_id,
            mapping_id,
            bucket_id,
            &["subscription_initial"],
            points_per_period,
            0,
            enabled,
        )
        .await;
    }

    mapping_id
}

/// Grant rule is seeded when points amount and a billing-type trigger are both
/// known; `grant_period_type` / `max_periods` are intentionally dropped (no
/// mapping-owned fixed-rule equivalent).
#[allow(clippy::too_many_arguments, unused_variables)]
pub async fn setup_test_entitlement_mapping_full(
    ctx: &mut TestContext,
    realm_id: &str,
    payment_provider: &str,
    external_product_id: &str,
    external_price_id: Option<&str>,
    entitlement_key: &str,
    billing_type: Option<&str>,
    billing_period: Option<&str>,
    points_per_period: Option<i64>,
    grant_period_type: Option<&str>,
    validity_days: Option<i64>,
    grant_on_subscribe: bool,
    max_periods: Option<i64>,
    enabled: bool,
    provider_product_info: Option<serde_json::Value>,
) -> Uuid {
    let mapping_id = Uuid::now_v7();

    sqlx::query(
        "INSERT INTO provider_entitlement_mappings
            (id, realm_id, payment_provider, external_product_id, external_price_id,
             entitlement_key, billing_type, billing_period, enabled, provider_product_info)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(mapping_id)
    .bind(realm_id)
    .bind(payment_provider)
    .bind(external_product_id)
    .bind(external_price_id)
    .bind(entitlement_key)
    .bind(billing_type)
    .bind(billing_period)
    .bind(enabled)
    .bind(provider_product_info)
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to create full test entitlement mapping");

    let trigger = match billing_type {
        Some("one_time") => Some("topup"),
        Some("recurring") | Some("non_renewing") if grant_on_subscribe => {
            Some("subscription_initial")
        }
        _ => None,
    };
    if let (Some(amount), Some(trig)) = (points_per_period, trigger) {
        let bucket_id = crate::tests::helpers::points_helpers::ensure_test_bucket_for_realm(
            &ctx.app_state.pool,
            realm_id,
        )
        .await;
        seed_mapping_owned_fixed_rule(
            ctx,
            realm_id,
            mapping_id,
            bucket_id,
            &[trig],
            amount,
            validity_days.unwrap_or(0),
            enabled,
        )
        .await;
    }

    mapping_id
}

pub async fn create_test_subscription_with_entitlement(
    ctx: &mut TestContext,
    realm_id: &str,
    entitlement_key: &str,
    external_price_id: &str,
) -> Uuid {
    let subscription_id = Uuid::now_v7();
    let external_subscription_id = format!("sub_test_{}", subscription_id);
    let user_id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO account (id, realm_id, email, password, status)
         VALUES ($1, $2, $3, '$2a$12$dummy_password_hash', 1)",
    )
    .bind(user_id)
    .bind(realm_id)
    .bind(format!("subscription-owner-{}@test.com", user_id))
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to create subscription owner");

    sqlx::query(
        "INSERT INTO subscription
            (id, realm_id, user_id, status, entitlement_key, external_price_id,
             external_subscription_id, external_product_id, payment_provider,
             current_period_start, current_period_end,
             cancel_at_period_end, created_at, updated_at, billing_type)
         VALUES ($1, $2, $3, 'active', $4, $5,
                 $6, $7, 'creem', NOW(), NOW() + INTERVAL '30 days',
                 false, NOW(), NOW(), 'recurring')",
    )
    .bind(subscription_id)
    .bind(realm_id)
    .bind(user_id)
    .bind(entitlement_key)
    .bind(external_price_id)
    .bind(&external_subscription_id)
    .bind(format!("prod_{}", subscription_id))
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to create test subscription with entitlement");

    subscription_id
}

pub fn client_app_create_json(client_id: &str, name: &str, redirect_uris: &[&str]) -> String {
    use serde_json::json;

    let payload = json!({
        "clientId": client_id,
        "name": name,
        "redirectUris": redirect_uris,
        "enabled": true
    });

    payload.to_string()
}

pub async fn setup_stripe_config(
    ctx: &TestContext,
    realm_id: &str,
    api_key: &str,
    webhook_secret: &str,
) {
    sqlx::query(
        "INSERT INTO realm_config (realm_id, config_type, config_key, config_value, enabled, created_at, updated_at)
         VALUES ($1, 'stripe', $2, $3, true, NOW(), NOW())
         ON CONFLICT (realm_id, config_type, config_key) DO UPDATE SET config_value = $3, enabled = true, updated_at = NOW()"
    )
    .bind(realm_id)
    .bind("api_key")
    .bind(api_key)
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to insert Stripe API key");

    sqlx::query(
        "INSERT INTO realm_config (realm_id, config_type, config_key, config_value, enabled, created_at, updated_at)
         VALUES ($1, 'stripe', $2, $3, true, NOW(), NOW())
         ON CONFLICT (realm_id, config_type, config_key) DO UPDATE SET config_value = $3, enabled = true, updated_at = NOW()"
    )
    .bind(realm_id)
    .bind("webhook_secret")
    .bind(webhook_secret)
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to insert Stripe webhook secret");

    sqlx::query(
        "INSERT INTO realm_config (realm_id, config_type, config_key, config_value, enabled, created_at, updated_at)
         VALUES ($1, 'stripe', $2, $3, true, NOW(), NOW())
         ON CONFLICT (realm_id, config_type, config_key) DO UPDATE SET config_value = $3, enabled = true, updated_at = NOW()"
    )
    .bind(realm_id)
    .bind("timeout")
    .bind("30")
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to insert Stripe timeout");
}

pub async fn insert_realm_base_url(
    ctx: &TestContext,
    realm_id: &str,
    provider: &str,
    base_url: &str,
) {
    sqlx::query(
        "INSERT INTO realm_config (realm_id, config_type, config_key, config_value, enabled, created_at, updated_at)
         VALUES ($1, $2, 'base_url', $3, true, NOW(), NOW())
         ON CONFLICT (realm_id, config_type, config_key) DO UPDATE SET config_value = $3, enabled = true, updated_at = NOW()"
    )
    .bind(realm_id)
    .bind(provider)
    .bind(base_url)
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to insert base_url realm config");
}
