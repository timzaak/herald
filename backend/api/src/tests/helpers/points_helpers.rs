#![allow(dead_code)]

use crate::tests::schema_test_context::SchemaTestContext;
use herald_core::domain::authentication::Identity;
use herald_core::domain::client_api_keys::entities::ClientApiKey;
use herald_core::domain::points::entities::{CreditType, PointsQuotaEntitlement, TransactionType};
use herald_core::domain::user::entities::User;
use sqlx::Row;
use uuid::Uuid;

/// Ensure a user row exists in the account table (needed by grant_points_atomic).
async fn ensure_test_user_exists(ctx: &SchemaTestContext, user_id: Uuid, realm_id: &str) {
    sqlx::query(
        "INSERT INTO account (id, realm_id, email, password, status, created_at, updated_at)
         VALUES ($1, $2, $3, '$2a$12$dummy_password_hash', 1, NOW(), NOW())
         ON CONFLICT (id) DO NOTHING",
    )
    .bind(user_id)
    .bind(realm_id)
    .bind(format!("wallet-user-{}@test.com", user_id))
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to ensure user exists");
}

/// Single legacy bucket per realm, shared by all legacy wallets/ledgers/txns
/// (pre-bucket single-pool semantics); satisfies the NOT NULL `bucket_id`
/// columns on those tables. Registration-bonus routing is separate.
pub async fn ensure_test_bucket_for_realm(pool: &sqlx::PgPool, realm_id: &str) -> Uuid {
    use sqlx::Row;

    // Deterministic legacy bucket key. realm_id is not guaranteed to match the
    // `^[a-z0-9-]{1,64}$` bucket_key constraint, so derive a short stable slug
    // from a hex hash of the realm_id.
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    use std::hash::Hasher;
    hasher.write(realm_id.as_bytes());
    let slug = format!("legacy-{:016x}", hasher.finish());

    sqlx::query(
        r#"INSERT INTO credit_buckets
             (id, realm_id, bucket_key, name, display_order, enabled,
              created_at, updated_at)
           VALUES ($1, $2, $3, 'Legacy Test Bucket', 0, true, NOW(), NOW())
           ON CONFLICT (realm_id, bucket_key) DO NOTHING"#,
    )
    .bind(Uuid::now_v7())
    .bind(realm_id)
    .bind(&slug)
    .execute(pool)
    .await
    .expect("Failed to ensure legacy credit bucket");

    let row = sqlx::query("SELECT id FROM credit_buckets WHERE realm_id = $1 AND bucket_key = $2")
        .bind(realm_id)
        .bind(&slug)
        .fetch_one(pool)
        .await
        .expect("Failed to fetch legacy credit bucket");
    let bucket_id: Uuid = row.get("id");

    // Consume coverage resolves from `credit_bucket_client_apps` (no
    // default-bucket merging), so attach every existing client app in the
    // realm. Idempotent; later-created apps attach at their own site.
    sqlx::query(
        r#"INSERT INTO credit_bucket_client_apps
             (bucket_id, client_app_id, realm_id, created_at)
           SELECT $1, id, $2, NOW()
           FROM client_app
           WHERE realm_id = $2
           ON CONFLICT (bucket_id, client_app_id) DO NOTHING"#,
    )
    .bind(bucket_id)
    .bind(realm_id)
    .execute(pool)
    .await
    .expect("Failed to attach existing client apps to legacy credit bucket");

    bucket_id
}

/// Bare mapping seeders create NO distribution rule and the renewal trigger
/// reads CURRENT rules at grant time, so this rule must exist first. `limit`
/// is the single period window's limit; targets the realm's legacy bucket.
pub async fn seed_subscription_renewal_rule(
    pool: &sqlx::PgPool,
    realm_id: &str,
    mapping_id: Uuid,
    limit: i64,
) {
    let bucket_id = ensure_test_bucket_for_realm(pool, realm_id).await;
    let rule_id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO points_distribution_rules
            (id, realm_id, owner_type, entitlement_mapping_id, bucket_id,
             trigger_sources, grant_mode, validity_days, quota_windows,
             enabled, display_order)
         VALUES ($1, $2, 'entitlement_mapping', $3, $4, $5, 'quota', 0, $6, true, 0)",
    )
    .bind(rule_id)
    .bind(realm_id)
    .bind(mapping_id)
    .bind(bucket_id)
    .bind(&["subscription_renewal"][..])
    .bind(serde_json::json!([{"windowSeconds": 2_592_000, "limit": limit, "key": "period"}]))
    .execute(pool)
    .await
    .expect("Failed to seed subscription_renewal quota rule");
}

/// `RealmRegistration` rule pair a registration event selects atomically;
/// `None`/0 bonus seeds only the fixed rule (CHECK requires amount > 0).
pub async fn seed_realm_registration_rules(
    pool: &sqlx::PgPool,
    realm_id: &str,
    registration_bonus: i64,
    free_periodic_amount: Option<i64>,
    window_seconds: i64,
    _validity_days: i64,
) {
    let bucket_id = ensure_test_bucket_for_realm(pool, realm_id).await;

    // Skipped when the bonus is <= 0 (CHECK requires points_amount > 0).
    if registration_bonus > 0 {
        let reg_rule_id = uuid::Uuid::now_v7();
        sqlx::query(
            "INSERT INTO points_distribution_rules
                (id, realm_id, owner_type, entitlement_mapping_id, bucket_id,
                 trigger_sources, grant_mode, points_amount, validity_days,
                 enabled, display_order)
             VALUES ($1, $2, 'realm_registration', NULL, $3, $4, 'fixed', $5, 0, true, 0)",
        )
        .bind(reg_rule_id)
        .bind(realm_id)
        .bind(bucket_id)
        .bind(&["registration"][..])
        .bind(registration_bonus)
        .execute(pool)
        .await
        .expect("Failed to seed registration fixed rule");
    }

    // Free-periodic grant — quota rule over a single window.
    if let Some(amount) = free_periodic_amount
        && amount > 0
    {
        let free_rule_id = uuid::Uuid::now_v7();
        sqlx::query(
                "INSERT INTO points_distribution_rules
                    (id, realm_id, owner_type, entitlement_mapping_id, bucket_id,
                     trigger_sources, grant_mode, quota_windows,
                     enabled, display_order)
                 VALUES ($1, $2, 'realm_registration', NULL, $3, $4, 'quota', $5, true, 1)",
            )
            .bind(free_rule_id)
            .bind(realm_id)
            .bind(bucket_id)
            .bind(&["free_periodic_grant"][..])
            .bind(serde_json::json!([{"windowSeconds": window_seconds, "limit": amount, "key": "window"}]))
            .execute(pool)
            .await
            .expect("Failed to seed free_periodic_grant quota rule");
    }
}

/// No-op if the legacy bucket has not been materialized yet; each client-app
/// helper should call this so consume-path coverage resolution sees it.
pub async fn attach_client_app_to_legacy_bucket(
    pool: &sqlx::PgPool,
    realm_id: &str,
    client_app_id: Uuid,
) {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    use std::hash::Hasher;
    hasher.write(realm_id.as_bytes());
    let slug = format!("legacy-{:016x}", hasher.finish());

    sqlx::query(
        r#"INSERT INTO credit_bucket_client_apps
             (bucket_id, client_app_id, realm_id, created_at)
           SELECT b.id, $1, b.realm_id, NOW()
           FROM credit_buckets b
           WHERE b.realm_id = $2 AND b.bucket_key = $3
           ON CONFLICT (bucket_id, client_app_id) DO NOTHING"#,
    )
    .bind(client_app_id)
    .bind(realm_id)
    .bind(&slug)
    .execute(pool)
    .await
    .expect("Failed to attach client app to legacy credit bucket");
}

/// Also ensures the user row exists (needed by grant_points_atomic).
pub async fn create_points_wallet(
    ctx: &mut SchemaTestContext,
    user_id: Uuid,
    realm_id: &str,
) -> Uuid {
    ensure_test_user_exists(ctx, user_id, realm_id).await;

    let bucket_id = ensure_test_bucket_for_realm(&ctx.app_state.pool, realm_id).await;
    let wallet_id = Uuid::now_v7();

    // Wallets carry no stored balance columns; only lifetime-analytics
    // columns are seeded.
    sqlx::query(
        "INSERT INTO points_wallets (id, user_id, realm_id, bucket_id, total_topup_granted, total_subscription_granted, total_recharged, total_consumed, status, created_at, updated_at)
         VALUES ($1, $2, $3, $4, 0, 0, 0, 0, 'active', NOW(), NOW())
         ON CONFLICT (realm_id, user_id, bucket_id) DO NOTHING",
    )
    .bind(wallet_id)
    .bind(user_id)
    .bind(realm_id)
    .bind(bucket_id)
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to create points wallet");

    // Re-read in case the unique (realm, user, bucket) row pre-existed.
    let row = sqlx::query(
        "SELECT id FROM points_wallets WHERE realm_id = $1 AND user_id = $2 AND bucket_id = $3",
    )
    .bind(realm_id)
    .bind(user_id)
    .bind(bucket_id)
    .fetch_one(&ctx.app_state.pool)
    .await
    .expect("Failed to fetch points wallet after ensure");
    let existing: Uuid = row.get("id");
    existing
}

/// Returns `(user_id, bucket_id)` for quota-window scenario tests.
pub async fn create_user_wallet_and_bucket_for_test(
    ctx: &mut SchemaTestContext,
    realm_id: &str,
    email: &str,
) -> (Uuid, Uuid) {
    let user_id = crate::tests::scenarios::points::fixtures::create_test_user(
        &ctx.app_state.pool,
        realm_id,
        email,
    )
    .await;
    create_points_wallet(ctx, user_id, realm_id).await;
    let bucket_id = ensure_test_bucket_for_realm(&ctx.app_state.pool, realm_id).await;
    (user_id, bucket_id)
}

/// Wallets have no stored balances; ledger rows of the requested amounts make
/// the derived balances match the helper's contract.
pub async fn create_points_wallet_with_balance(
    ctx: &mut SchemaTestContext,
    user_id: Uuid,
    realm_id: &str,
    _initial_balance: i64,
    topup_balance: i64,
    subscription_balance: i64,
) -> Uuid {
    ensure_test_user_exists(ctx, user_id, realm_id).await;

    let bucket_id = ensure_test_bucket_for_realm(&ctx.app_state.pool, realm_id).await;
    let wallet_id = Uuid::now_v7();

    sqlx::query(
        "INSERT INTO points_wallets (id, user_id, realm_id, bucket_id, total_topup_granted, total_subscription_granted, total_recharged, total_consumed, status, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $5 + $6, 0, 'active', NOW(), NOW())
         ON CONFLICT (realm_id, user_id, bucket_id) DO NOTHING",
    )
    .bind(wallet_id)
    .bind(user_id)
    .bind(realm_id)
    .bind(bucket_id)
    .bind(topup_balance)
    .bind(subscription_balance)
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to create points wallet with balance");

    let row = sqlx::query(
        "SELECT id FROM points_wallets WHERE realm_id = $1 AND user_id = $2 AND bucket_id = $3",
    )
    .bind(realm_id)
    .bind(user_id)
    .bind(bucket_id)
    .fetch_one(&ctx.app_state.pool)
    .await
    .expect("Failed to fetch points wallet with balance after ensure");
    let existing: Uuid = row.get("id");

    // Seed ledger rows so the derived balance reflects the requested amounts.
    if topup_balance > 0 {
        sqlx::query(
            "INSERT INTO points_credit_ledger (id, user_id, realm_id, bucket_id, credit_type, source_type, source_id, granted_amount, used_amount, revoked_amount, status, created_at, updated_at)
             VALUES ($1, $2, $3, $4, 'topup_credit', 'system_grant', $5, $6, 0, 0, 'active', NOW(), NOW())",
        )
        .bind(Uuid::now_v7())
        .bind(user_id)
        .bind(realm_id)
        .bind(bucket_id)
        .bind(format!("seed-topup-{}", existing))
        .bind(topup_balance)
        .execute(&ctx.app_state.pool)
        .await
        .expect("Failed to seed topup ledger for create_points_wallet_with_balance");
    }
    if subscription_balance > 0 {
        sqlx::query(
            "INSERT INTO points_credit_ledger (id, user_id, realm_id, bucket_id, credit_type, source_type, source_id, granted_amount, used_amount, revoked_amount, status, created_at, updated_at)
             VALUES ($1, $2, $3, $4, 'subscription_credit', 'system_grant', $5, $6, 0, 0, 'active', NOW(), NOW())",
        )
        .bind(Uuid::now_v7())
        .bind(user_id)
        .bind(realm_id)
        .bind(bucket_id)
        .bind(format!("seed-sub-{}", existing))
        .bind(subscription_balance)
        .execute(&ctx.app_state.pool)
        .await
        .expect("Failed to seed subscription ledger for create_points_wallet_with_balance");
    }

    existing
}

/// Balances are DERIVED (ledger predicate + quota-window model), matching the
/// legacy grouping: `topup` = topup + registration + free_periodic.
pub async fn get_points_wallet_by_user(
    ctx: &SchemaTestContext,
    user_id: Uuid,
) -> Option<(Uuid, i64, i64, i64)> {
    let row = sqlx::query(
        "SELECT w.id, w.realm_id, w.bucket_id,
                COALESCE(SUM(l.remaining_amount) FILTER (
                    WHERE l.status = 'active' AND l.remaining_amount > 0
                      AND (l.effective_at IS NULL OR l.effective_at <= NOW())
                      AND (l.expires_at  IS NULL OR l.expires_at  >  NOW())
                ), 0)::BIGINT AS total_balance,
                COALESCE(SUM(l.remaining_amount) FILTER (
                    WHERE l.status = 'active' AND l.remaining_amount > 0
                      AND l.credit_type IN ('topup_credit','registration_credit','free_periodic_credit')
                      AND (l.effective_at IS NULL OR l.effective_at <= NOW())
                      AND (l.expires_at  IS NULL OR l.expires_at  >  NOW())
                ), 0)::BIGINT AS topup_balance
         FROM points_wallets w
         LEFT JOIN points_credit_ledger l
           ON l.realm_id = w.realm_id AND l.user_id = w.user_id AND l.bucket_id = w.bucket_id
         WHERE w.user_id = $1
         GROUP BY w.id
         ORDER BY MAX(w.created_at) DESC
         LIMIT 1"
    )
    .bind(user_id)
    .fetch_optional(&ctx.app_state.pool)
    .await
    .unwrap()?;

    use sqlx::Row;
    let wallet_id: Uuid = row.get("id");
    let realm_id: String = row.get("realm_id");
    let bucket_id: Uuid = row.get("bucket_id");
    let ledger_total: i64 = row.get("total_balance");
    let topup_balance: i64 = row.get("topup_balance");

    // Subscription availability comes from the quota window model.
    let subscription_balance = compute_window_available(
        ctx,
        &realm_id,
        user_id,
        bucket_id,
        CreditType::SubscriptionCredit,
    )
    .await;

    Some((
        wallet_id,
        ledger_total + subscription_balance,
        topup_balance,
        subscription_balance,
    ))
}

/// Balances are DERIVED from `points_credit_ledger` (consumption predicate)
/// plus the quota-window model.
pub async fn get_points_balance(
    ctx: &SchemaTestContext,
    wallet_id: Uuid,
) -> Option<(i64, i64, i64)> {
    let row = sqlx::query(
        "SELECT w.realm_id, w.bucket_id, w.user_id,
                COALESCE(SUM(l.remaining_amount) FILTER (
                    WHERE l.status = 'active' AND l.remaining_amount > 0
                      AND (l.effective_at IS NULL OR l.effective_at <= NOW())
                      AND (l.expires_at  IS NULL OR l.expires_at  >  NOW())
                ), 0)::BIGINT AS total_balance,
                COALESCE(SUM(l.remaining_amount) FILTER (
                    WHERE l.status = 'active' AND l.remaining_amount > 0
                      AND l.credit_type IN ('topup_credit','registration_credit','free_periodic_credit')
                      AND (l.effective_at IS NULL OR l.effective_at <= NOW())
                      AND (l.expires_at  IS NULL OR l.expires_at  >  NOW())
                ), 0)::BIGINT AS topup_balance
         FROM points_wallets w
         LEFT JOIN points_credit_ledger l
           ON l.realm_id = w.realm_id AND l.user_id = w.user_id AND l.bucket_id = w.bucket_id
         WHERE w.id = $1
         GROUP BY w.id"
    )
    .bind(wallet_id)
    .fetch_optional(&ctx.app_state.pool)
    .await
    .unwrap()?;

    use sqlx::Row;
    let realm_id: String = row.get("realm_id");
    let bucket_id: Uuid = row.get("bucket_id");
    let user_id: Uuid = row.get("user_id");
    let ledger_total: i64 = row.get("total_balance");
    let topup_balance: i64 = row.get("topup_balance");

    let subscription_balance = compute_window_available(
        ctx,
        &realm_id,
        user_id,
        bucket_id,
        CreditType::SubscriptionCredit,
    )
    .await;

    Some((
        ledger_total + subscription_balance,
        topup_balance,
        subscription_balance,
    ))
}

/// Window-quota credit types sum the first-window `limit` from
/// `points_quota_entitlements` instead of ledger `granted_amount`.
pub async fn get_total_credit_by_type(
    ctx: &SchemaTestContext,
    user_id: Uuid,
    credit_type: CreditType,
) -> i64 {
    if credit_type == CreditType::SubscriptionCredit
        || credit_type == CreditType::FreePeriodicCredit
    {
        let entitlements = get_user_quota_entitlements(ctx, user_id, credit_type).await;
        return entitlements
            .iter()
            .map(|e| e.quota_windows.first().map(|w| w.limit).unwrap_or(0))
            .sum();
    }

    sqlx::query_scalar::<_, i64>(
        "SELECT COALESCE(SUM(granted_amount), 0)::BIGINT FROM points_credit_ledger
         WHERE user_id = $1 AND credit_type = $2",
    )
    .bind(user_id)
    .bind(credit_type.to_string())
    .fetch_one(&ctx.app_state.pool)
    .await
    .unwrap()
}

/// Window-quota credit types return `compute_window_available` instead.
pub async fn get_remaining_credit_by_type(
    ctx: &SchemaTestContext,
    user_id: Uuid,
    credit_type: CreditType,
) -> i64 {
    if credit_type == CreditType::SubscriptionCredit
        || credit_type == CreditType::FreePeriodicCredit
    {
        let realm_id = ctx._realm_id.clone();
        let bucket_id = ensure_test_bucket_for_realm(&ctx.app_state.pool, &realm_id).await;
        return compute_window_available(ctx, &realm_id, user_id, bucket_id, credit_type).await;
    }

    sqlx::query_scalar::<_, i64>(
        "SELECT COALESCE(SUM(remaining_amount), 0)::BIGINT FROM points_credit_ledger
         WHERE user_id = $1 AND credit_type = $2",
    )
    .bind(user_id)
    .bind(credit_type.to_string())
    .fetch_one(&ctx.app_state.pool)
    .await
    .unwrap()
}

/// Get transactions for a user
/// Returns Vec of (transaction_id, transaction_type, amount)
pub async fn get_user_transactions(
    ctx: &SchemaTestContext,
    user_id: Uuid,
    limit: i64,
) -> Vec<(Uuid, String, i64)> {
    sqlx::query(
        "SELECT id, type, amount FROM points_transactions WHERE user_id = $1 ORDER BY created_at DESC LIMIT $2"
    )
    .bind(user_id)
    .bind(limit)
    .fetch_all(&ctx.app_state.pool)
    .await
    .unwrap()
    .into_iter()
    .map(|row| (
        row.get("id"),
        row.get("type"),
        row.get("amount"),
    ))
    .collect()
}

pub async fn assert_transaction_exists(
    ctx: &SchemaTestContext,
    user_id: Uuid,
    transaction_type: TransactionType,
    expected_amount: i64,
) {
    let transactions = get_user_transactions(ctx, user_id, 100).await;

    let found = transactions.iter().any(|(_id, tx_type, amount)| {
        tx_type == &transaction_type.to_string() && *amount == expected_amount
    });

    assert!(
        found,
        "Expected transaction of type {:?} with amount {} not found for user",
        transaction_type, expected_amount
    );
}

pub async fn create_credit_ledger_entry_v2(
    ctx: &SchemaTestContext,
    user_id: Uuid,
    realm_id: &str,
    credit_type: herald_core::domain::points::entities::CreditType,
    source_type: herald_core::domain::points::entities::CreditSourceType,
    source_id: String,
    amount: i64,
    expires_at: Option<chrono::DateTime<chrono::Utc>>,
) -> Uuid {
    let ledger_id = Uuid::now_v7();

    let bucket_id = ensure_test_bucket_for_realm(&ctx.app_state.pool, realm_id).await;

    sqlx::query(
        "INSERT INTO points_credit_ledger (id, user_id, realm_id, bucket_id, credit_type, source_type, source_id, granted_amount, used_amount, revoked_amount, expires_at, status, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, 0, 0, $9, 'active', NOW(), NOW())"
    )
    .bind(ledger_id)
    .bind(user_id)
    .bind(realm_id)
    .bind(bucket_id)
    .bind(credit_type.to_string())
    .bind(source_type.to_string())
    .bind(source_id)
    .bind(amount)
    .bind(expires_at)
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to create credit ledger entry");

    // Only the retained lifetime-analytics columns are bumped (no stored
    // balances); analytics-style assertions keep holding.
    let (topup_bump, sub_bump) = match credit_type {
        herald_core::domain::points::entities::CreditType::TopupCredit => (amount, 0),
        herald_core::domain::points::entities::CreditType::SubscriptionCredit => (0, amount),
        _ => (0, 0),
    };
    sqlx::query(
        "UPDATE points_wallets
         SET total_topup_granted = total_topup_granted + $1,
             total_subscription_granted = total_subscription_granted + $2,
             total_recharged = total_recharged + $1 + $2,
             updated_at = NOW()
         WHERE user_id = $3 AND realm_id = $4",
    )
    .bind(topup_bump)
    .bind(sub_bump)
    .bind(user_id)
    .bind(realm_id)
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to update account analytics after creating ledger");

    ledger_id
}

/// Used to seed `payment_attempts` snapshots scoped to the same pool.
pub async fn get_wallet_bucket_id(ctx: &SchemaTestContext, realm_id: &str, user_id: Uuid) -> Uuid {
    let row =
        sqlx::query("SELECT bucket_id FROM points_wallets WHERE realm_id = $1 AND user_id = $2")
            .bind(realm_id)
            .bind(user_id)
            .fetch_one(&ctx.app_state.pool)
            .await
            .expect("Failed to fetch wallet bucket_id");
    let bucket_id: Uuid = row.get("bucket_id");
    bucket_id
}

/// Replicates production's rule snapshot; raw-SQL `payment_attempts` inserts
/// MUST call this or fulfillment grants 0 points and refund/revocation
/// handlers resolve no bucket. Zero matched rules is valid (no-op).
pub async fn snapshot_attempt_rules_for_mapping(
    pool: &sqlx::PgPool,
    payment_attempt_id: Uuid,
    realm_id: &str,
    mapping_id: Uuid,
    trigger: &str,
) {
    sqlx::query(
        "INSERT INTO payment_attempt_point_rules \
            (payment_attempt_id, rule_id, bucket_id, created_at) \
         SELECT $1, r.id, r.bucket_id, NOW() \
         FROM points_distribution_rules r \
         WHERE r.realm_id = $2 \
           AND r.entitlement_mapping_id = $3 \
           AND r.enabled = TRUE \
           AND $4 = ANY(r.trigger_sources) \
         ORDER BY r.display_order, r.id",
    )
    .bind(payment_attempt_id)
    .bind(realm_id)
    .bind(mapping_id)
    .bind(trigger)
    .execute(pool)
    .await
    .expect("Failed to snapshot payment_attempt_point_rules");
}

/// The routing bucket lives in the `payment_attempt_point_rules` snapshot,
/// materialized here as a minimal disabled mapping + enabled `topup` rule;
/// revocation additionally requires the ledger attributed to this attempt.
pub async fn create_payment_attempt_snapshot(
    ctx: &SchemaTestContext,
    realm_id: &str,
    user_id: Uuid,
    provider_reference: &str,
    bucket_id: Uuid,
    original_amount: i64,
) -> (Uuid, Uuid, Uuid) {
    let attempt_id = Uuid::now_v7();
    let mapping_id = Uuid::now_v7();
    let rule_id = Uuid::now_v7();

    // Minimal disabled one-time mapping owning the snapshot anchor rule.
    sqlx::query(
        "INSERT INTO provider_entitlement_mappings
            (id, realm_id, payment_provider, external_product_id, entitlement_key,
             billing_type, enabled, created_at, updated_at)
         VALUES ($1, $2, 'creem', $3, $4, 'one_time', false, NOW(), NOW())",
    )
    .bind(mapping_id)
    .bind(realm_id)
    .bind(format!("prod_snapshot_{mapping_id}"))
    .bind(format!("snapshot-{mapping_id}"))
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to create snapshot anchor mapping");

    // Enabled fixed topup rule targeting the pool the original grant landed in.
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
    .bind(original_amount)
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to create snapshot anchor rule");

    sqlx::query(
        "INSERT INTO payment_attempts
            (id, realm_id, user_id, payment_provider, target_type, target_id,
             amount, currency, status, provider_reference,
             provider_status, expires_at, created_at, updated_at)
         VALUES ($1, $2, $3, 'creem', 'entitlement_mapping', $4,
                 $5, 'usd', 'Succeeded', $6,
                 'succeeded', NOW() + INTERVAL '1 hour', NOW(), NOW())
         ON CONFLICT DO NOTHING",
    )
    .bind(attempt_id)
    .bind(realm_id)
    .bind(user_id)
    .bind(mapping_id)
    .bind(original_amount)
    .bind(provider_reference)
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to create payment_attempt snapshot");

    sqlx::query(
        "INSERT INTO payment_attempt_point_rules
            (payment_attempt_id, rule_id, bucket_id, created_at)
         VALUES ($1, $2, $3, NOW())",
    )
    .bind(attempt_id)
    .bind(rule_id)
    .bind(bucket_id)
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to snapshot payment_attempt_point_rules");

    (attempt_id, mapping_id, rule_id)
}

/// Attributed topup ledger + distribution event, exactly what production
/// one-time fulfillment writes — the revoke JOIN silently skips an
/// unattributed ledger, so this attribution is required for revoke tests.
pub async fn seed_attributed_topup_ledger(
    ctx: &SchemaTestContext,
    realm_id: &str,
    user_id: Uuid,
    attempt_id: Uuid,
    mapping_id: Uuid,
    rule_id: Uuid,
    bucket_id: Uuid,
    amount: i64,
    expires_at: Option<chrono::DateTime<chrono::Utc>>,
) -> Uuid {
    let event_id = Uuid::now_v7();
    let event_key = format!("payment:{attempt_id}");
    sqlx::query(
        "INSERT INTO points_distribution_events
            (id, realm_id, user_id, trigger, event_key, source_id,
             owner_type, entitlement_mapping_id, status, result_count,
             completed_at, created_at)
         VALUES ($1, $2, $3, 'topup', $4, $5,
                 'entitlement_mapping', $6, 'completed', 1, NOW(), NOW())",
    )
    .bind(event_id)
    .bind(realm_id)
    .bind(user_id)
    .bind(&event_key)
    .bind(attempt_id.to_string())
    .bind(mapping_id)
    .execute(&ctx.app_state.pool)
    .await
    .expect("seed attributed topup distribution_event");

    let ledger_id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO points_credit_ledger
            (id, user_id, realm_id, bucket_id, credit_type, source_type, source_id,
             granted_amount, used_amount, revoked_amount, expires_at, status,
             distribution_event_id, distribution_rule_id, created_at, updated_at)
         VALUES ($1, $2, $3, $4, 'topup_credit', 'topup', $5,
                 $6, 0, 0, $7, 'active', $8, $9, NOW(), NOW())",
    )
    .bind(ledger_id)
    .bind(user_id)
    .bind(realm_id)
    .bind(bucket_id)
    .bind(attempt_id.to_string())
    .bind(amount)
    .bind(expires_at)
    .bind(event_id)
    .bind(rule_id)
    .execute(&ctx.app_state.pool)
    .await
    .expect("seed attributed topup_credit ledger");

    // Match `create_credit_ledger_entry_v2`: bump the wallet's retained
    // lifetime-analytics columns so analytics-style assertions still hold.
    sqlx::query(
        "UPDATE points_wallets
         SET total_topup_granted = total_topup_granted + $1,
             total_recharged = total_recharged + $1,
             updated_at = NOW()
         WHERE user_id = $2 AND realm_id = $3",
    )
    .bind(amount)
    .bind(user_id)
    .bind(realm_id)
    .execute(&ctx.app_state.pool)
    .await
    .expect("update account analytics after seeding attributed topup ledger");

    ledger_id
}

/// For a caller-owned attempt (e.g. a Stripe succeeded attempt seeded for a
/// role-revoke assertion); creates the attribution FKs the revoke requires.
pub async fn seed_fulfilled_topup_ledger_for_attempt(
    ctx: &SchemaTestContext,
    realm_id: &str,
    user_id: Uuid,
    attempt_id: Uuid,
    amount: i64,
    expires_at: Option<chrono::DateTime<chrono::Utc>>,
) -> Uuid {
    let bucket_id = ensure_test_bucket_for_realm(&ctx.app_state.pool, realm_id).await;
    let mapping_id = Uuid::now_v7();
    let rule_id = Uuid::now_v7();

    sqlx::query(
        "INSERT INTO provider_entitlement_mappings
            (id, realm_id, payment_provider, external_product_id, entitlement_key,
             billing_type, enabled, created_at, updated_at)
         VALUES ($1, $2, 'creem', $3, $4, 'one_time', false, NOW(), NOW())",
    )
    .bind(mapping_id)
    .bind(realm_id)
    .bind(format!("prod_attributed_{mapping_id}"))
    .bind(format!("attributed-{mapping_id}"))
    .execute(&ctx.app_state.pool)
    .await
    .expect("seed attribution anchor mapping");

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
    .bind(amount)
    .execute(&ctx.app_state.pool)
    .await
    .expect("seed attribution anchor rule");

    seed_attributed_topup_ledger(
        ctx, realm_id, user_id, attempt_id, mapping_id, rule_id, bucket_id, amount, expires_at,
    )
    .await
}

/// Attributed quota entitlement + distribution event; an unattributed row is
/// invisible to the revoke UPDATE. `event_key` uses production's
/// `event_key_for_subscription_period` anchoring.
pub async fn seed_attributed_subscription_quota(
    ctx: &SchemaTestContext,
    realm_id: &str,
    user_id: Uuid,
    subscription_id: Uuid,
    bucket_id: Uuid,
    credit_type: herald_core::domain::points::entities::CreditType,
    source_type: herald_core::domain::points::entities::QuotaSourceType,
    quota_windows: &[(i64, i64, &str)],
    effective_from: chrono::DateTime<chrono::Utc>,
    effective_until: Option<chrono::DateTime<chrono::Utc>>,
) -> Uuid {
    let mapping_id = Uuid::now_v7();
    let rule_id = Uuid::now_v7();
    let trigger = source_type.as_str();

    // Attribution anchor: a disabled mapping plus an enabled quota rule matching
    // the entitlement's grant window. Production revoke requires a non-null
    // `distribution_rule_id` on the entitlement; this rule is its FK target.
    sqlx::query(
        "INSERT INTO provider_entitlement_mappings
            (id, realm_id, payment_provider, external_product_id, entitlement_key,
             billing_type, enabled, created_at, updated_at)
         VALUES ($1, $2, 'creem', $3, $4, 'recurring', false, NOW(), NOW())",
    )
    .bind(mapping_id)
    .bind(realm_id)
    .bind(format!("prod_attributed_{mapping_id}"))
    .bind(format!("attributed-{mapping_id}"))
    .execute(&ctx.app_state.pool)
    .await
    .expect("seed subscription attribution anchor mapping");

    let windows_json = quota_windows_jsonb(quota_windows);
    sqlx::query(
        "INSERT INTO points_distribution_rules
            (id, realm_id, owner_type, entitlement_mapping_id, bucket_id,
             trigger_sources, grant_mode, points_amount, validity_days,
             quota_windows, enabled, display_order)
         VALUES ($1, $2, 'entitlement_mapping', $3, $4,
                 $5, 'quota', NULL, 0, $6, true, 0)",
    )
    .bind(rule_id)
    .bind(realm_id)
    .bind(mapping_id)
    .bind(bucket_id)
    .bind(&[trigger][..])
    .bind(&windows_json)
    .execute(&ctx.app_state.pool)
    .await
    .expect("seed subscription attribution anchor quota rule");

    // Completed distribution event keyed exactly as production's
    // `event_key_for_subscription_period` builds it; the revoke's
    // `LIKE 'subscription:{subscription_id}:%'` must match it.
    let event_id = Uuid::now_v7();
    let event_key = format!(
        "subscription:{subscription_id}:period:{}",
        effective_from.to_rfc3339()
    );
    sqlx::query(
        "INSERT INTO points_distribution_events
            (id, realm_id, user_id, trigger, event_key, source_id,
             owner_type, entitlement_mapping_id, status, result_count,
             completed_at, created_at)
         VALUES ($1, $2, $3, $4, $5, $6,
                 'entitlement_mapping', $7, 'completed', 1, NOW(), NOW())",
    )
    .bind(event_id)
    .bind(realm_id)
    .bind(user_id)
    .bind(trigger)
    .bind(&event_key)
    .bind(subscription_id.to_string())
    .bind(mapping_id)
    .execute(&ctx.app_state.pool)
    .await
    .expect("seed attributed subscription distribution_event");

    // Attributed quota entitlement — both attribution columns non-null so the
    // revoke UPDATE reaches this row through the event join.
    let entitlement_id = Uuid::now_v7();
    sqlx::query(
        r#"INSERT INTO points_quota_entitlements
             (id, user_id, realm_id, bucket_id, credit_type, source_type, source_id,
              quota_windows, effective_from, effective_until, status, idempotency_key,
              distribution_event_id, distribution_rule_id, created_at, updated_at)
           VALUES ($1, $2, $3, $4, $5, $6, $7,
                   $8, $9, $10, 'active', $11,
                   $12, $13, NOW(), NOW())"#,
    )
    .bind(entitlement_id)
    .bind(user_id)
    .bind(realm_id)
    .bind(bucket_id)
    .bind(credit_type.to_string())
    .bind(trigger)
    .bind(subscription_id.to_string())
    .bind(&windows_json)
    .bind(effective_from)
    .bind(effective_until)
    .bind(format!("test:{subscription_id}:{entitlement_id}"))
    .bind(event_id)
    .bind(rule_id)
    .execute(&ctx.app_state.pool)
    .await
    .expect("seed attributed subscription quota entitlement");

    entitlement_id
}

/// Helper function to convert a database row to PointsCreditLedger
fn row_to_credit_ledger(
    row: &sqlx::postgres::PgRow,
) -> herald_core::domain::points::entities::PointsCreditLedger {
    herald_core::domain::points::entities::PointsCreditLedger {
        id: row.get("id"),
        user_id: row.get("user_id"),
        realm_id: row.get("realm_id"),
        bucket_id: row.get("bucket_id"),
        credit_type: row.get::<String, _>("credit_type").parse().unwrap(),
        source_type: row.get::<String, _>("source_type").parse().unwrap(),
        source_id: row.get("source_id"),
        granted_amount: row.get("granted_amount"),
        used_amount: row.get("used_amount"),
        revoked_amount: row.get("revoked_amount"),
        remaining_amount: row.get("remaining_amount"),
        expires_at: row.get("expires_at"),
        effective_at: row.get("effective_at"),
        status: row.get::<String, _>("status").parse().unwrap(),
        distribution_event_id: row.get("distribution_event_id"),
        distribution_rule_id: row.get("distribution_rule_id"),
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
    }
}

/// Get all ledgers for a user
pub async fn get_user_ledgers(
    ctx: &SchemaTestContext,
    user_id: Uuid,
) -> Vec<herald_core::domain::points::entities::PointsCreditLedger> {
    let rows = sqlx::query(
        "SELECT * FROM points_credit_ledger WHERE user_id = $1 ORDER BY created_at DESC",
    )
    .bind(user_id)
    .fetch_all(&ctx.app_state.pool)
    .await
    .unwrap();

    rows.into_iter()
        .map(|row| row_to_credit_ledger(&row))
        .collect()
}

/// Get ledgers by credit type
pub async fn get_user_ledgers_by_credit_type(
    ctx: &SchemaTestContext,
    user_id: Uuid,
    credit_type: herald_core::domain::points::entities::CreditType,
) -> Vec<herald_core::domain::points::entities::PointsCreditLedger> {
    let rows = sqlx::query(
        "SELECT * FROM points_credit_ledger WHERE user_id = $1 AND credit_type = $2 ORDER BY created_at DESC"
    )
    .bind(user_id)
    .bind(credit_type.to_string())
    .fetch_all(&ctx.app_state.pool)
    .await
    .unwrap();

    rows.into_iter()
        .map(|row| row_to_credit_ledger(&row))
        .collect()
}

/// Get ledger by ID
pub async fn get_ledger_by_id(
    ctx: &SchemaTestContext,
    ledger_id: Uuid,
) -> herald_core::domain::points::entities::PointsCreditLedger {
    let row = sqlx::query("SELECT * FROM points_credit_ledger WHERE id = $1")
        .bind(ledger_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();

    row_to_credit_ledger(&row)
}

/// Bumps `used_amount` (recomputes GENERATED `remaining_amount`) plus the
/// wallet's `total_consumed` analytics column; no stored balance to decrement.
pub async fn consume_points_from_ledger(ctx: &SchemaTestContext, ledger_id: Uuid, amount: i64) {
    sqlx::query(
        "UPDATE points_credit_ledger
         SET used_amount = used_amount + $1,
             updated_at = NOW()
         WHERE id = $2",
    )
    .bind(amount)
    .bind(ledger_id)
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to consume points from ledger");

    // Wallet matched by the ledger's (realm_id, user_id, bucket_id).
    sqlx::query(
        "UPDATE points_wallets w
         SET total_consumed = w.total_consumed + $1,
             updated_at = NOW()
         FROM points_credit_ledger l
         WHERE l.id = $2 AND w.realm_id = l.realm_id
           AND w.user_id = l.user_id AND w.bucket_id = l.bucket_id",
    )
    .bind(amount)
    .bind(ledger_id)
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to sync wallet total_consumed after manual ledger consume");
}

/// Get revocation records for a user
pub async fn get_revocation_records(
    ctx: &SchemaTestContext,
    user_id: Uuid,
) -> Vec<herald_core::domain::points::entities::PointsRevocationRecord> {
    let rows = sqlx::query(
        "SELECT * FROM points_revocation_records WHERE user_id = $1 ORDER BY created_at DESC",
    )
    .bind(user_id)
    .fetch_all(&ctx.app_state.pool)
    .await
    .unwrap();

    rows.into_iter()
        .map(
            |row| herald_core::domain::points::entities::PointsRevocationRecord {
                id: row.get("id"),
                ledger_id: row.get("ledger_id"),
                user_id: row.get("user_id"),
                realm_id: row.get("realm_id"),
                revocation_type: row.get::<String, _>("revocation_type").parse().unwrap(),
                revoked_amount: row.get("revoked_amount"),
                reason: row.get("reason"),
                reference_id: row.get("reference_id"),
                created_at: row.get("created_at"),
            },
        )
        .collect()
}

/// Get consumption allocations for a user
pub async fn get_consumption_allocations(
    ctx: &SchemaTestContext,
    user_id: Uuid,
) -> Vec<herald_core::domain::points::entities::PointsConsumptionAllocation> {
    let rows = sqlx::query(
        "SELECT * FROM points_consumption_allocations WHERE user_id = $1 ORDER BY created_at DESC",
    )
    .bind(user_id)
    .fetch_all(&ctx.app_state.pool)
    .await
    .unwrap();

    rows.into_iter()
        .map(
            |row| herald_core::domain::points::entities::PointsConsumptionAllocation {
                id: row.get("id"),
                transaction_id: row.get("transaction_id"),
                ledger_id: row.get("ledger_id"),
                wallet_id: row.get("wallet_id"),
                user_id: row.get("user_id"),
                realm_id: row.get("realm_id"),
                bucket_id: row.get("bucket_id"),
                allocated_amount: row.get("allocated_amount"),
                ledger_remaining_after: row.get("ledger_remaining_after"),
                created_at: row.get("created_at"),
            },
        )
        .collect()
}

/// Create a test Identity for a user
pub fn create_test_identity(user_id: Uuid, realm_id: &str) -> Identity {
    let user = User {
        id: user_id,
        realm_id: realm_id.to_string(),
        email: "test@example.com".to_string(),
        nickname: None,
        password_hash: None,
        provider_ids: Vec::new(),
        status: herald_core::domain::user::entities::UserStatus::Normal,
        phone: None,
        phone_version: 0,
        locale: None,
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
    };
    Identity::User(user)
}

/// Create a test ThirdParty identity for points.consume scenarios.
pub fn create_test_third_party_identity(realm_id: &str) -> Identity {
    Identity::ThirdParty(ClientApiKey {
        id: Uuid::now_v7().to_string(),
        name: "Test API Key".to_string(),
        api_key_hash: "sha256:test".to_string(),
        realm_id: realm_id.to_string(),
        client_app_id: None,
        enabled: true,
        expires_at: None,
        created_at: chrono::Utc::now(),
        last_used_at: None,
    })
}

/// Aggregates over every `(user, bucket)` wallet row; derived figures are
/// non-negative by construction (`remaining_amount`, window `remaining` >= 0).
pub async fn assert_balances_non_negative(
    ctx: &SchemaTestContext,
    user_id: Uuid,
    realm_id: &str,
) -> (i64, i64, i64) {
    let account = sqlx::query(
        "SELECT COALESCE(SUM(l.remaining_amount) FILTER (
                    WHERE l.status = 'active' AND l.remaining_amount > 0
                      AND (l.effective_at IS NULL OR l.effective_at <= NOW())
                      AND (l.expires_at  IS NULL OR l.expires_at  >  NOW())
                ), 0)::BIGINT AS total_balance,
                COALESCE(SUM(l.remaining_amount) FILTER (
                    WHERE l.status = 'active' AND l.remaining_amount > 0
                      AND l.credit_type IN ('topup_credit','registration_credit','free_periodic_credit')
                      AND (l.effective_at IS NULL OR l.effective_at <= NOW())
                      AND (l.expires_at  IS NULL OR l.expires_at  >  NOW())
                ), 0)::BIGINT AS topup_balance
         FROM points_wallets w
         LEFT JOIN points_credit_ledger l
           ON l.realm_id = w.realm_id AND l.user_id = w.user_id AND l.bucket_id = w.bucket_id
         WHERE w.user_id = $1 AND w.realm_id = $2",
    )
    .bind(user_id)
    .bind(realm_id)
    .fetch_one(&ctx.app_state.pool)
    .await
    .expect("Failed to fetch account");

    use sqlx::Row;
    let ledger_total: i64 = account.get("total_balance");
    let topup_balance: i64 = account.get("topup_balance");

    // Aggregate subscription availability across all of the user's wallets in
    // this realm (typically one).
    let wallet_rows =
        sqlx::query("SELECT bucket_id FROM points_wallets WHERE user_id = $1 AND realm_id = $2")
            .bind(user_id)
            .bind(realm_id)
            .fetch_all(&ctx.app_state.pool)
            .await
            .expect("Failed to fetch wallet buckets");

    let mut subscription_balance: i64 = 0;
    for row in wallet_rows {
        let bucket_id: Uuid = row.get("bucket_id");
        subscription_balance += compute_window_available(
            ctx,
            realm_id,
            user_id,
            bucket_id,
            CreditType::SubscriptionCredit,
        )
        .await;
    }

    let total_balance = ledger_total + subscription_balance;

    assert!(
        total_balance >= 0,
        "total_balance must never go negative, got {}",
        total_balance
    );
    assert!(
        topup_balance >= 0,
        "topup_balance must never go negative, got {}",
        topup_balance
    );
    assert!(
        subscription_balance >= 0,
        "subscription_balance must never go negative, got {}",
        subscription_balance
    );

    (total_balance, topup_balance, subscription_balance)
}

/// Assert ledger accounting invariant: granted == used + revoked + remaining, and remaining >= 0
pub async fn assert_ledger_invariants(ctx: &SchemaTestContext, user_id: Uuid) {
    let ledgers = get_user_ledgers(ctx, user_id).await;
    for ledger in &ledgers {
        assert!(
            ledger.remaining_amount >= 0,
            "ledger {} remaining_amount must be >= 0, got {}",
            ledger.id,
            ledger.remaining_amount
        );
        assert_eq!(
            ledger.granted_amount,
            ledger.used_amount + ledger.revoked_amount + ledger.remaining_amount,
            "ledger accounting invariant broken for ledger {}: granted={} != used={} + revoked={} + remaining={}",
            ledger.id,
            ledger.granted_amount,
            ledger.used_amount,
            ledger.revoked_amount,
            ledger.remaining_amount
        );
    }
}

/// Derived-vs-derived comparison: obtain values from
/// `assert_balances_non_negative` (same predicate and grouping); subscription
/// compares against the quota-window model.
pub async fn assert_account_matches_ledger_sums(
    ctx: &SchemaTestContext,
    user_id: Uuid,
    realm_id: &str,
    topup_balance: i64,
    subscription_balance: i64,
) {
    let topup_ledger_sum: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(remaining_amount), 0)::BIGINT FROM points_credit_ledger
         WHERE user_id = $1 AND realm_id = $2
           AND credit_type IN ('topup_credit', 'registration_credit', 'free_periodic_credit')
           AND status = 'active' AND remaining_amount > 0
           AND (effective_at IS NULL OR effective_at <= NOW())
           AND (expires_at  IS NULL OR expires_at  >  NOW())",
    )
    .bind(user_id)
    .bind(realm_id)
    .fetch_one(&ctx.app_state.pool)
    .await
    .expect("Failed to sum topup ledger remaining");

    let bucket_id = ensure_test_bucket_for_realm(&ctx.app_state.pool, realm_id).await;
    let sub_quota_sum = compute_window_available(
        ctx,
        realm_id,
        user_id,
        bucket_id,
        CreditType::SubscriptionCredit,
    )
    .await;

    assert_eq!(
        topup_balance, topup_ledger_sum,
        "topup_balance ({}) must match ledger sum ({})",
        topup_balance, topup_ledger_sum
    );
    assert_eq!(
        subscription_balance, sub_quota_sum,
        "subscription_balance ({}) must match quota window availability ({})",
        subscription_balance, sub_quota_sum
    );
}

/// Subscription grants live in `points_quota_entitlements` (`source_id` =
/// subscription id); joins `subscription` to aggregate by `entitlement_key`.
pub async fn verify_points_granted_for_entitlement(
    ctx: &SchemaTestContext,
    user_id: Uuid,
    entitlement_key: &str,
    expected_amount: i64,
) {
    let rows = sqlx::query(
        r#"SELECT q.quota_windows
           FROM points_quota_entitlements q
           JOIN subscription s ON s.id = q.source_id::uuid
           WHERE q.user_id = $1
             AND q.credit_type = 'subscription_credit'
             AND s.entitlement_key = $2"#,
    )
    .bind(user_id)
    .bind(entitlement_key)
    .fetch_all(&ctx.app_state.pool)
    .await
    .unwrap();

    use sqlx::Row;
    let total: i64 = rows
        .iter()
        .map(|row| {
            let windows: serde_json::Value = row.get("quota_windows");
            windows
                .as_array()
                .and_then(|arr| arr.first())
                .and_then(|w| w.get("limit").and_then(|v| v.as_i64()))
                .unwrap_or(0)
        })
        .sum();

    assert!(
        total >= expected_amount,
        "Expected at least {} subscription credit granted for entitlement {}, got {}",
        expected_amount,
        entitlement_key,
        total
    );
}

/// Derived SUM (ledger + quota windows); 0 if no wallet.
pub async fn get_points_balance_for_user(ctx: &SchemaTestContext, user_id: Uuid) -> i64 {
    let ledger_balance: Option<i64> = sqlx::query_scalar(
        "SELECT COALESCE(SUM(l.remaining_amount) FILTER (
                    WHERE l.status = 'active' AND l.remaining_amount > 0
                      AND (l.effective_at IS NULL OR l.effective_at <= NOW())
                      AND (l.expires_at  IS NULL OR l.expires_at  >  NOW())
                ), 0)::BIGINT
         FROM points_wallets w
         LEFT JOIN points_credit_ledger l
           ON l.realm_id = w.realm_id AND l.user_id = w.user_id AND l.bucket_id = w.bucket_id
         WHERE w.user_id = $1",
    )
    .bind(user_id)
    .fetch_optional(&ctx.app_state.pool)
    .await
    .unwrap()
    .flatten();

    let ledger_balance = ledger_balance.unwrap_or(0);

    // Add subscription window availability from the quota model. Scope to the
    // first wallet found for the user (tests use a single wallet per user).
    let wallet =
        sqlx::query("SELECT realm_id, bucket_id FROM points_wallets WHERE user_id = $1 LIMIT 1")
            .bind(user_id)
            .fetch_optional(&ctx.app_state.pool)
            .await
            .unwrap();

    if let Some(row) = wallet {
        use sqlx::Row;
        let realm_id: String = row.get("realm_id");
        let bucket_id: Uuid = row.get("bucket_id");
        let sub_available = compute_window_available(
            ctx,
            &realm_id,
            user_id,
            bucket_id,
            CreditType::SubscriptionCredit,
        )
        .await;
        ledger_balance + sub_available
    } else {
        ledger_balance
    }
}

/// Get points grant schedule by entitlement_key.
/// Returns Vec of (id, entitlement_key, points_per_period, granted_periods, max_periods, active).
pub async fn get_points_grant_schedule_by_entitlement(
    ctx: &SchemaTestContext,
    entitlement_key: &str,
) -> Vec<(Uuid, String, i64, i64, Option<i64>, bool)> {
    let rows = sqlx::query(
        "SELECT id, entitlement_key, points_per_period, granted_periods, max_periods, active
         FROM points_grant_schedules
         WHERE entitlement_key = $1
         ORDER BY created_at DESC",
    )
    .bind(entitlement_key)
    .fetch_all(&ctx.app_state.pool)
    .await
    .unwrap();

    rows.into_iter()
        .map(|row| {
            use sqlx::Row;
            (
                row.get("id"),
                row.get("entitlement_key"),
                row.get("points_per_period"),
                row.get("granted_periods"),
                row.get("max_periods"),
                row.get("active"),
            )
        })
        .collect()
}

/// Mirrors production `compute_available_balance` / consumption selection.
const DERIVED_AVAILABLE_PREDICATE: &str = concat!(
    "status = 'active'",
    " AND remaining_amount > 0",
    " AND (effective_at IS NULL OR effective_at <= NOW())",
    " AND (expires_at IS NULL OR expires_at > NOW())"
);

/// The DB CHECK rejects an inverted window; keep `effective_at <= expires_at`.
pub async fn inject_effective_at(
    ctx: &SchemaTestContext,
    ledger_id: Uuid,
    effective_at: Option<chrono::DateTime<chrono::Utc>>,
) {
    sqlx::query(
        "UPDATE points_credit_ledger SET effective_at = $1, updated_at = NOW() WHERE id = $2",
    )
    .bind(effective_at)
    .bind(ledger_id)
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to inject effective_at on ledger row");
}

/// Does NOT touch wallet stored columns so derived-balance assertions aren't
/// masked; use `create_credit_ledger_entry_v2` for analytics-sync cases.
pub async fn create_credit_ledger_entry_with_effective_at(
    ctx: &SchemaTestContext,
    user_id: Uuid,
    realm_id: &str,
    credit_type: herald_core::domain::points::entities::CreditType,
    source_type: herald_core::domain::points::entities::CreditSourceType,
    source_id: String,
    amount: i64,
    expires_at: Option<chrono::DateTime<chrono::Utc>>,
    effective_at: Option<chrono::DateTime<chrono::Utc>>,
) -> Uuid {
    let ledger_id = Uuid::now_v7();
    let bucket_id = ensure_test_bucket_for_realm(&ctx.app_state.pool, realm_id).await;

    sqlx::query(
        "INSERT INTO points_credit_ledger
            (id, user_id, realm_id, bucket_id, credit_type, source_type, source_id,
             granted_amount, used_amount, revoked_amount,
             expires_at, effective_at, status, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, 0, 0, $9, $10, 'active', NOW(), NOW())",
    )
    .bind(ledger_id)
    .bind(user_id)
    .bind(realm_id)
    .bind(bucket_id)
    .bind(credit_type.to_string())
    .bind(source_type.to_string())
    .bind(source_id)
    .bind(amount)
    .bind(expires_at)
    .bind(effective_at)
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to create credit ledger entry with effective_at");

    ledger_id
}

/// Mirrors production balance assembly; never reads the stored column.
pub async fn get_derived_balance_by_credit_type(
    ctx: &SchemaTestContext,
    user_id: Uuid,
    realm_id: &str,
    credit_type: herald_core::domain::points::entities::CreditType,
) -> i64 {
    let sql = format!(
        "SELECT COALESCE(SUM(remaining_amount), 0)::BIGINT FROM points_credit_ledger
         WHERE user_id = $1 AND realm_id = $2 AND credit_type = $3 AND ({pred})",
        pred = DERIVED_AVAILABLE_PREDICATE
    );
    let ledger_total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
        .bind(user_id)
        .bind(realm_id)
        .bind(credit_type.to_string())
        .fetch_one(&ctx.app_state.pool)
        .await
        .expect("Failed to compute derived balance by credit_type");

    if credit_type == CreditType::SubscriptionCredit
        || credit_type == CreditType::FreePeriodicCredit
    {
        let bucket_id = ensure_test_bucket_for_realm(&ctx.app_state.pool, realm_id).await;
        return ledger_total
            + compute_window_available(ctx, realm_id, user_id, bucket_id, credit_type).await;
    }

    ledger_total
}

/// Per-pool assertions: prefer `get_derived_balance_by_credit_type`.
pub async fn get_derived_total_balance(
    ctx: &SchemaTestContext,
    user_id: Uuid,
    realm_id: &str,
) -> i64 {
    let sql = format!(
        "SELECT COALESCE(SUM(remaining_amount), 0)::BIGINT FROM points_credit_ledger
         WHERE user_id = $1 AND realm_id = $2 AND ({pred})",
        pred = DERIVED_AVAILABLE_PREDICATE
    );
    let ledger_total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
        .bind(user_id)
        .bind(realm_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .expect("Failed to compute derived total balance");

    let bucket_id = ensure_test_bucket_for_realm(&ctx.app_state.pool, realm_id).await;
    let sub_available = compute_window_available(
        ctx,
        realm_id,
        user_id,
        bucket_id,
        CreditType::SubscriptionCredit,
    )
    .await;
    let free_available = compute_window_available(
        ctx,
        realm_id,
        user_id,
        bucket_id,
        CreditType::FreePeriodicCredit,
    )
    .await;

    ledger_total + sub_available + free_available
}

/// Canonical balance assertion; the stored column is not the authority and
/// may lag or diverge.
pub async fn assert_derived_balance(
    ctx: &SchemaTestContext,
    user_id: Uuid,
    realm_id: &str,
    credit_type: herald_core::domain::points::entities::CreditType,
    expected: i64,
) {
    let actual = get_derived_balance_by_credit_type(ctx, user_id, realm_id, credit_type).await;
    assert_eq!(
        actual, expected,
        "derived available balance for {:?} (user {}) expected {}, got {}; \
         predicate = status='active' AND remaining_amount>0 AND (effective_at IS NULL OR \
         effective_at<=NOW()) AND (expires_at IS NULL OR expires_at>NOW())",
        credit_type, user_id, expected, actual
    );
}

/// Free-periodic schedules resolve by `points_per_period` directly (never via
/// `entitlement_key`, which production persists as ''); pass `""` to mirror.
pub async fn create_free_grant_schedule(
    ctx: &SchemaTestContext,
    user_id: Uuid,
    realm_id: &str,
    grant_period_type: &str,
    points_per_period: i64,
    validity_days: i64,
    next_grant_time: chrono::DateTime<chrono::Utc>,
    granted_periods: i64,
    entitlement_key: &str,
) -> Uuid {
    let schedule_id = Uuid::now_v7();
    let bucket_id = ensure_test_bucket_for_realm(&ctx.app_state.pool, realm_id).await;

    // NOT NULL FK columns on points_grant_schedules; a fresh rule_id per call
    // also satisfies UNIQUE(realm_id, user_id, distribution_rule_id).
    let rule_id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO points_distribution_rules
            (id, realm_id, owner_type, bucket_id, trigger_sources,
             grant_mode, points_amount, validity_days, grant_period_type,
             enabled, display_order)
         VALUES ($1, $2, 'realm_registration', $3, $4, 'fixed', $5, $6, $7, true, 0)",
    )
    .bind(rule_id)
    .bind(realm_id)
    .bind(bucket_id)
    .bind(&["free_periodic_grant"][..])
    // Scaffolding amount only: scheduled grants read the schedule's
    // points_per_period, but the CHECK requires rule points_amount > 0.
    .bind(points_per_period.max(1))
    .bind(validity_days)
    .bind(grant_period_type)
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to seed distribution rule for free grant schedule");

    let event_id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO points_distribution_events
            (id, realm_id, user_id, trigger, event_key, source_id,
             owner_type, status, result_count, completed_at)
         VALUES ($1, $2, $3, 'free_periodic_grant', $4, $5,
                 'realm_registration', 'completed', 0, NOW())",
    )
    .bind(event_id)
    .bind(realm_id)
    .bind(user_id)
    .bind(format!("sched:{}", schedule_id))
    .bind(schedule_id.to_string())
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to seed distribution event for free grant schedule");

    sqlx::query(
        "INSERT INTO points_grant_schedules
            (id, user_id, realm_id, bucket_id, subscription_id, entitlement_key,
             grant_period_type, base_time, next_grant_time, points_per_period,
             validity_days, granted_periods, max_periods, active,
             distribution_event_id, distribution_rule_id, created_at, updated_at)
         VALUES ($1, $2, $3, $4, NULL, $5, $6, $7, $8, $9, $10, $11, NULL, TRUE, $12, $13, NOW(), NOW())",
    )
    .bind(schedule_id)
    .bind(user_id)
    .bind(realm_id)
    .bind(bucket_id)
    .bind(entitlement_key)
    .bind(grant_period_type)
    .bind(next_grant_time) // base_time anchors the schedule
    .bind(next_grant_time)
    .bind(points_per_period)
    .bind(validity_days)
    .bind(granted_periods)
    .bind(event_id)
    .bind(rule_id)
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to create free grant schedule");

    schedule_id
}

/// Test-only construct (production schedules are free-periodic only).
/// `first_period_start` anchors the period_number derivation.
pub async fn create_subscription_grant_schedule(
    ctx: &SchemaTestContext,
    user_id: Uuid,
    realm_id: &str,
    subscription_id: Uuid,
    entitlement_key: &str,
    points_per_period: i64,
    next_grant_time: chrono::DateTime<chrono::Utc>,
    first_period_start: chrono::DateTime<chrono::Utc>,
    granted_periods: i64,
) -> Uuid {
    let schedule_id = Uuid::now_v7();
    let bucket_id = ensure_test_bucket_for_realm(&ctx.app_state.pool, realm_id).await;

    // NOT NULL FK columns on points_grant_schedules; scaffolding only.
    let rule_id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO points_distribution_rules
            (id, realm_id, owner_type, bucket_id, trigger_sources,
             grant_mode, points_amount, validity_days, enabled, display_order)
         VALUES ($1, $2, 'realm_registration', $3, $4, 'fixed', $5, 0, true, 0)",
    )
    .bind(rule_id)
    .bind(realm_id)
    .bind(bucket_id)
    .bind(&["subscription_renewal"][..])
    .bind(points_per_period)
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to seed distribution rule for subscription grant schedule");

    let event_id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO points_distribution_events
            (id, realm_id, user_id, trigger, event_key, source_id,
             owner_type, status, result_count, completed_at)
         VALUES ($1, $2, $3, 'subscription_renewal', $4, $5,
                 'realm_registration', 'completed', 0, NOW())",
    )
    .bind(event_id)
    .bind(realm_id)
    .bind(user_id)
    .bind(format!("sched:{}", schedule_id))
    .bind(subscription_id.to_string())
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to seed distribution event for subscription grant schedule");

    sqlx::query(
        "INSERT INTO points_grant_schedules
            (id, user_id, realm_id, bucket_id, subscription_id, entitlement_key,
             grant_period_type, base_time, next_grant_time, points_per_period,
             validity_days, granted_periods, max_periods, active,
             distribution_event_id, distribution_rule_id, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, 'monthly', $7, $8, $9, 0, $10, NULL, TRUE, $11, $12, NOW(), NOW())",
    )
    .bind(schedule_id)
    .bind(user_id)
    .bind(realm_id)
    .bind(bucket_id)
    .bind(subscription_id)
    .bind(entitlement_key)
    .bind(first_period_start)
    .bind(next_grant_time)
    .bind(points_per_period)
    .bind(granted_periods)
    .bind(event_id)
    .bind(rule_id)
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to create subscription grant schedule");

    schedule_id
}

/// Simulates what `process_due_schedules` would apply, without the worker.
pub async fn advance_schedule(
    ctx: &SchemaTestContext,
    schedule_id: Uuid,
    new_next_grant_time: chrono::DateTime<chrono::Utc>,
    new_granted_periods: i64,
) {
    sqlx::query(
        "UPDATE points_grant_schedules
         SET next_grant_time = $1, granted_periods = $2, updated_at = NOW()
         WHERE id = $3",
    )
    .bind(new_next_grant_time)
    .bind(new_granted_periods)
    .bind(schedule_id)
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to advance grant schedule");
}

/// `ledger_id` is a NOT NULL FK (the reclaim row-positioning bridge).
pub async fn create_grant_record(
    ctx: &SchemaTestContext,
    schedule_id: Uuid,
    period_number: i64,
    amount: i64,
    grant_time: chrono::DateTime<chrono::Utc>,
    ledger_id: Uuid,
) {
    let user_id: Uuid =
        sqlx::query_scalar("SELECT user_id FROM points_grant_schedules WHERE id = $1")
            .bind(schedule_id)
            .fetch_one(&ctx.app_state.pool)
            .await
            .expect("Failed to fetch schedule user_id for grant record");
    let realm_id: String =
        sqlx::query_scalar("SELECT realm_id FROM points_grant_schedules WHERE id = $1")
            .bind(schedule_id)
            .fetch_one(&ctx.app_state.pool)
            .await
            .expect("Failed to fetch schedule realm_id for grant record");

    sqlx::query(
        "INSERT INTO points_grant_records
            (id, schedule_id, user_id, realm_id, period_number, granted_amount, grant_time, ledger_id, created_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, NOW())",
    )
    .bind(Uuid::now_v7())
    .bind(schedule_id)
    .bind(user_id)
    .bind(realm_id)
    .bind(period_number)
    .bind(amount)
    .bind(grant_time)
    .bind(ledger_id)
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to create grant record");
}

/// Asserts the period-level business idempotency key.
pub async fn grant_record_exists(
    ctx: &SchemaTestContext,
    schedule_id: Uuid,
    period_number: i64,
) -> bool {
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM points_grant_records WHERE schedule_id = $1 AND period_number = $2)",
    )
    .bind(schedule_id)
    .bind(period_number)
    .fetch_one(&ctx.app_state.pool)
    .await
    .expect("Failed to check grant record existence")
}

/// Same lookup production reclaim performs; reclaim tests MUST use this
/// rather than guessing by `source_id`.
pub async fn find_ledger_id_by_schedule_period(
    ctx: &SchemaTestContext,
    schedule_id: Uuid,
    period_number: i64,
) -> Option<Uuid> {
    sqlx::query_scalar::<_, Option<Uuid>>(
        "SELECT ledger_id FROM points_grant_records WHERE schedule_id = $1 AND period_number = $2 LIMIT 1",
    )
    .bind(schedule_id)
    .bind(period_number)
    .fetch_optional(&ctx.app_state.pool)
    .await
    .expect("Failed to find ledger_id by schedule period")
    .flatten()
}

/// Asserts non-leak of future-effective rows and pre-grant counts.
pub async fn count_future_effective_active_rows(
    ctx: &SchemaTestContext,
    user_id: Uuid,
    realm_id: &str,
) -> i64 {
    sqlx::query_scalar(
        "SELECT COUNT(*)::BIGINT FROM points_credit_ledger
         WHERE user_id = $1 AND realm_id = $2
           AND status = 'active' AND effective_at IS NOT NULL AND effective_at > NOW()",
    )
    .bind(user_id)
    .bind(realm_id)
    .fetch_one(&ctx.app_state.pool)
    .await
    .expect("Failed to count future-effective active rows")
}

/// Production serde JSONB shape (`QuotaWindowDbJson`).
pub fn quota_windows_jsonb(windows: &[(i64, i64, &str)]) -> serde_json::Value {
    serde_json::Value::Array(
        windows
            .iter()
            .map(|(secs, limit, key)| {
                serde_json::json!({
                    "windowSeconds": secs,
                    "limit": limit,
                    "key": key,
                })
            })
            .collect(),
    )
}

/// Count ACTIVE quota entitlement rows for `(user, bucket, credit_type)` under
/// the production active predicate. A revoked/expired entitlement is excluded.
pub async fn count_active_quota_entitlements(
    ctx: &SchemaTestContext,
    realm_id: &str,
    user_id: Uuid,
    bucket_id: Uuid,
    credit_type: herald_core::domain::points::entities::CreditType,
) -> i64 {
    sqlx::query_scalar(
        r#"SELECT COUNT(*)::BIGINT FROM points_quota_entitlements
           WHERE realm_id = $1 AND user_id = $2 AND bucket_id = $3
             AND credit_type = $4
             AND status = 'active'
             AND effective_from <= NOW()
             AND (effective_until IS NULL OR effective_until > NOW())"#,
    )
    .bind(realm_id)
    .bind(user_id)
    .bind(bucket_id)
    .bind(credit_type.to_string())
    .fetch_one(&ctx.app_state.pool)
    .await
    .expect("Failed to count active quota entitlements")
}

/// Status-independent: asserts grant idempotency (one row per event).
pub async fn count_all_quota_entitlements(
    ctx: &SchemaTestContext,
    realm_id: &str,
    user_id: Uuid,
    bucket_id: Uuid,
    credit_type: herald_core::domain::points::entities::CreditType,
) -> i64 {
    sqlx::query_scalar(
        r#"SELECT COUNT(*)::BIGINT FROM points_quota_entitlements
           WHERE realm_id = $1 AND user_id = $2 AND bucket_id = $3
             AND credit_type = $4"#,
    )
    .bind(realm_id)
    .bind(user_id)
    .bind(bucket_id)
    .bind(credit_type.to_string())
    .fetch_one(&ctx.app_state.pool)
    .await
    .expect("Failed to count all quota entitlements")
}

/// Asserts the revoke transition: `status='revoked'` + `effective_until` set.
pub async fn quota_entitlement_status(
    ctx: &SchemaTestContext,
    realm_id: &str,
    user_id: Uuid,
    bucket_id: Uuid,
    credit_type: herald_core::domain::points::entities::CreditType,
    source_id: &str,
) -> (String, bool) {
    let row = sqlx::query(
        r#"SELECT status, effective_until IS NOT NULL AS effective_until_set
           FROM points_quota_entitlements
           WHERE realm_id = $1 AND user_id = $2 AND bucket_id = $3
             AND credit_type = $4 AND source_id = $5
           ORDER BY created_at DESC LIMIT 1"#,
    )
    .bind(realm_id)
    .bind(user_id)
    .bind(bucket_id)
    .bind(credit_type.to_string())
    .bind(source_id)
    .fetch_one(&ctx.app_state.pool)
    .await
    .expect("Failed to fetch quota entitlement status");
    use sqlx::Row;
    (
        row.get::<String, _>("status"),
        row.get::<bool, _>("effective_until_set"),
    )
}

/// MIN over active entitlement windows of `(limit - SUM(consume))`, floored
/// at 0; mirrors production `compute_window_available_in_tx`. No active
/// entitlement = 0 (the reclaim-zero invariant).
pub async fn compute_window_available(
    ctx: &SchemaTestContext,
    realm_id: &str,
    user_id: Uuid,
    bucket_id: Uuid,
    credit_type: herald_core::domain::points::entities::CreditType,
) -> i64 {
    let rows = sqlx::query(
        r#"SELECT id, quota_windows FROM points_quota_entitlements
           WHERE realm_id = $1 AND user_id = $2 AND bucket_id = $3
             AND credit_type = $4
             AND status = 'active'
             AND effective_from <= NOW()
             AND (effective_until IS NULL OR effective_until > NOW())"#,
    )
    .bind(realm_id)
    .bind(user_id)
    .bind(bucket_id)
    .bind(credit_type.to_string())
    .fetch_all(&ctx.app_state.pool)
    .await
    .expect("Failed to fetch active quota entitlements for window view");

    use sqlx::Row;
    let mut min_remaining: Option<i64> = None;
    for row in rows {
        let entitlement_id: Uuid = row.get("id");
        let windows: serde_json::Value = row.get("quota_windows");
        let windows = windows
            .as_array()
            .expect("quota_windows must be a JSON array");
        for win in windows {
            let window_seconds: i64 = win
                .get("windowSeconds")
                .and_then(|v| v.as_i64())
                .expect("windowSeconds present");
            let limit: i64 = win
                .get("limit")
                .and_then(|v| v.as_i64())
                .expect("limit present");
            // Production scopes by credit_type+bucket+user, not per
            // entitlement id: window availability is the shared rolling cap.
            let _ = entitlement_id; // scope marker; aggregation is per (user,bucket,credit_type)
            let used: i64 = sqlx::query_scalar(
                r#"SELECT COALESCE(SUM(ABS(amount)), 0)::BIGINT FROM points_transactions
                   WHERE realm_id = $1 AND user_id = $2 AND bucket_id = $3
                     AND credit_type = $4 AND type = 'consume'
                     AND created_at >= NOW() - make_interval(secs => $5)"#,
            )
            .bind(realm_id)
            .bind(user_id)
            .bind(bucket_id)
            .bind(credit_type.to_string())
            .bind(window_seconds)
            .fetch_one(&ctx.app_state.pool)
            .await
            .expect("Failed to sum consume in window");
            let remaining = (limit - used).max(0);
            min_remaining = Some(match min_remaining {
                None => remaining,
                Some(cur) => cur.min(remaining),
            });
        }
    }
    min_remaining.unwrap_or(0)
}

/// Assert window availability equals `expected`. The canonical reclaim-zero
/// assertion: after revoke, no active entitlement ⟹ availability 0.
pub async fn assert_window_available(
    ctx: &SchemaTestContext,
    realm_id: &str,
    user_id: Uuid,
    bucket_id: Uuid,
    credit_type: herald_core::domain::points::entities::CreditType,
    expected: i64,
) {
    let actual = compute_window_available(ctx, realm_id, user_id, bucket_id, credit_type).await;
    assert_eq!(
        actual, expected,
        "window availability for {:?} (user {}) expected {}, got {}; \
         active entitlement count determines availability (revoked/expired ⟹ 0)",
        credit_type, user_id, expected, actual
    );
}

/// Returns rows regardless of status, for transition assertions.
pub async fn get_user_quota_entitlements(
    ctx: &SchemaTestContext,
    user_id: Uuid,
    credit_type: CreditType,
) -> Vec<PointsQuotaEntitlement> {
    let realm_id = ctx._realm_id.clone();
    let bucket_id = ensure_test_bucket_for_realm(&ctx.app_state.pool, &realm_id).await;

    let rows = sqlx::query(
        r#"SELECT id, user_id, realm_id, bucket_id, credit_type, source_type, source_id,
                  quota_windows, effective_from, effective_until, status, idempotency_key,
                  distribution_event_id, distribution_rule_id,
                  created_at, updated_at
           FROM points_quota_entitlements
           WHERE realm_id = $1 AND user_id = $2 AND bucket_id = $3 AND credit_type = $4
           ORDER BY created_at DESC"#,
    )
    .bind(&realm_id)
    .bind(user_id)
    .bind(bucket_id)
    .bind(credit_type.to_string())
    .fetch_all(&ctx.app_state.pool)
    .await
    .expect("Failed to fetch user quota entitlements");

    #[derive(Debug, serde::Deserialize)]
    struct QuotaWindowDbJson {
        #[serde(rename = "windowSeconds")]
        window_seconds: i64,
        limit: i64,
        key: String,
    }

    rows.into_iter()
        .map(|row| {
            use sqlx::Row;
            let quota_windows: serde_json::Value = row.get("quota_windows");
            let quota_windows: Vec<QuotaWindowDbJson> = serde_json::from_value(quota_windows)
                .expect("quota_windows must deserialize to Vec<QuotaWindowDbJson>");
            let quota_windows = quota_windows
                .into_iter()
                .map(|w| herald_core::domain::points::entities::QuotaWindow {
                    window_seconds: w.window_seconds,
                    limit: w.limit,
                    key: w.key,
                })
                .collect();
            PointsQuotaEntitlement {
                id: row.get("id"),
                user_id: row.get("user_id"),
                realm_id: row.get("realm_id"),
                bucket_id: row.get("bucket_id"),
                credit_type: row.get::<String, _>("credit_type").parse().unwrap(),
                source_type: row.get::<String, _>("source_type").parse().unwrap(),
                source_id: row.get("source_id"),
                quota_windows,
                effective_from: row.get("effective_from"),
                effective_until: row.get("effective_until"),
                status: row.get::<String, _>("status").parse().unwrap(),
                idempotency_key: row.get("idempotency_key"),
                distribution_event_id: row.get("distribution_event_id"),
                distribution_rule_id: row.get("distribution_rule_id"),
                created_at: row.get("created_at"),
                updated_at: row.get("updated_at"),
            }
        })
        .collect()
}

/// The common "exactly one subscription grant" assertion.
pub async fn count_subscription_quota_entitlements(
    ctx: &SchemaTestContext,
    user_id: Uuid,
) -> usize {
    let realm_id = ctx._realm_id.clone();
    let bucket_id = ensure_test_bucket_for_realm(&ctx.app_state.pool, &realm_id).await;
    count_all_quota_entitlements(
        ctx,
        &realm_id,
        user_id,
        bucket_id,
        CreditType::SubscriptionCredit,
    )
    .await as usize
}

/// Quota-model equivalent of `get_total_credit_by_type`.
pub async fn get_total_quota_limit_by_type(
    ctx: &SchemaTestContext,
    user_id: Uuid,
    credit_type: CreditType,
) -> i64 {
    let entitlements = get_user_quota_entitlements(ctx, user_id, credit_type).await;
    entitlements
        .iter()
        .filter(|e| {
            e.status == herald_core::domain::points::entities::QuotaEntitlementStatus::Active
        })
        .map(|e| e.quota_windows.first().map(|w| w.limit).unwrap_or(0))
        .sum()
}

/// Intentionally table-level: stable setup for window aggregation.
pub async fn grant_quota_entitlement_for_test(
    ctx: &SchemaTestContext,
    realm_id: &str,
    user_id: Uuid,
    bucket_id: Uuid,
    credit_type: herald_core::domain::points::entities::CreditType,
    source_type: herald_core::domain::points::entities::QuotaSourceType,
    source_id: &str,
    quota_windows: &[(i64, i64, &str)],
    effective_from: chrono::DateTime<chrono::Utc>,
    effective_until: Option<chrono::DateTime<chrono::Utc>>,
) -> Uuid {
    let entitlement_id = Uuid::now_v7();
    sqlx::query(
        r#"INSERT INTO points_quota_entitlements
             (id, user_id, realm_id, bucket_id, credit_type, source_type, source_id,
              quota_windows, effective_from, effective_until, status, idempotency_key,
              created_at, updated_at)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, 'active', $11, NOW(), NOW())"#,
    )
    .bind(entitlement_id)
    .bind(user_id)
    .bind(realm_id)
    .bind(bucket_id)
    .bind(credit_type.to_string())
    .bind(source_type.as_str())
    .bind(source_id)
    .bind(quota_windows_jsonb(quota_windows))
    .bind(effective_from)
    .bind(effective_until)
    .bind(format!("test:{source_id}:{entitlement_id}"))
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to grant quota entitlement for test");
    entitlement_id
}

/// Proves lifecycle cleanup never deletes written usage history.
pub async fn seed_quota_consume_for_test(
    ctx: &SchemaTestContext,
    realm_id: &str,
    user_id: Uuid,
    bucket_id: Uuid,
    credit_type: herald_core::domain::points::entities::CreditType,
    amount: i64,
    created_at: chrono::DateTime<chrono::Utc>,
) -> Uuid {
    let wallet_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM points_wallets
         WHERE realm_id = $1 AND user_id = $2 AND bucket_id = $3",
    )
    .bind(realm_id)
    .bind(user_id)
    .bind(bucket_id)
    .fetch_one(&ctx.app_state.pool)
    .await
    .expect("wallet should exist before seeding quota consume");

    let transaction_id = Uuid::now_v7();
    sqlx::query(
        r#"INSERT INTO points_transactions
             (id, wallet_id, user_id, realm_id, bucket_id, type, amount,
              balance_after, credit_type, description, client_app_id, correlation_id,
              created_at, updated_at)
           VALUES ($1, $2, $3, $4, $5, 'consume', $6, 0, $7,
                   'quota consume test seed', $8, $9, $10, $10)"#,
    )
    .bind(transaction_id)
    .bind(wallet_id)
    .bind(user_id)
    .bind(realm_id)
    .bind(bucket_id)
    .bind(amount)
    .bind(credit_type.to_string())
    .bind(Uuid::parse_str(&ctx._client_app_id).expect("client_app_id must be a UUID"))
    .bind(format!("quota-consume-{transaction_id}"))
    .bind(created_at)
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to seed quota consume for test");
    transaction_id
}
