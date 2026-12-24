// Drives the real domain write paths (`PointsService::grant_points_internal`
// → `grant_points_atomic`) rather than legacy single-wallet helpers.

#![allow(dead_code)]

use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use herald_core::domain::common::entities::app_errors::CoreError;
use herald_core::domain::points::entities::{CreditSourceType, CreditType};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

/// Options for [`create_test_credit_bucket`].
#[derive(Default, Clone)]
pub struct CreditBucketOpts {
    pub name: Option<String>,
    /// Must match `^[a-z0-9-]{1,64}$`; defaults to a unique slug.
    pub bucket_key: Option<String>,
    pub enabled: Option<bool>,
    pub display_order: Option<i32>,
}

/// Bucket starts with no `credit_bucket_client_apps` rows; attach coverage
/// via [`attach_bucket_client_app`].
pub async fn create_test_credit_bucket(
    pool: &PgPool,
    realm_id: &str,
    opts: CreditBucketOpts,
) -> Uuid {
    let bucket_id = Uuid::now_v7();
    let bucket_key = opts
        .bucket_key
        .unwrap_or_else(|| format!("bucket-{}", bucket_id));
    let name = opts
        .name
        .unwrap_or_else(|| format!("Test Bucket {}", bucket_id));
    let enabled = opts.enabled.unwrap_or(true);
    let display_order = opts.display_order.unwrap_or(0);

    sqlx::query(
        r#"INSERT INTO credit_buckets
             (id, realm_id, bucket_key, name, display_order, enabled,
              created_at, updated_at)
           VALUES ($1, $2, $3, $4, $5, $6, NOW(), NOW())"#,
    )
    .bind(bucket_id)
    .bind(realm_id)
    .bind(&bucket_key)
    .bind(&name)
    .bind(display_order)
    .bind(enabled)
    .execute(pool)
    .await
    .expect("Failed to insert credit_buckets row");

    bucket_id
}

/// Coverage is resolved only from these explicit rows at consume time; no
/// implicit / default bucket is merged in.
pub async fn attach_bucket_client_app(
    pool: &PgPool,
    realm_id: &str,
    bucket_id: Uuid,
    client_app_id: Uuid,
) {
    sqlx::query(
        r#"INSERT INTO credit_bucket_client_apps
             (bucket_id, client_app_id, realm_id, created_at)
           VALUES ($1, $2, $3, NOW())
           ON CONFLICT (bucket_id, client_app_id) DO NOTHING"#,
    )
    .bind(bucket_id)
    .bind(client_app_id)
    .bind(realm_id)
    .execute(pool)
    .await
    .expect("Failed to insert credit_bucket_client_apps row");
}

pub async fn grant_points_to_bucket(
    ctx: &TestContext,
    realm_id: &str,
    user_id: Uuid,
    bucket_id: Uuid,
    credit_type: CreditType,
    source_type: CreditSourceType,
    amount: i64,
    expires_at: Option<chrono::DateTime<chrono::Utc>>,
    source_id: Option<String>,
    description: Option<String>,
    idempotency_key: Option<String>,
) -> Result<Uuid, CoreError> {
    ctx.app_state
        .points_service
        .grant_points_internal(
            realm_id,
            user_id,
            bucket_id,
            credit_type,
            source_type,
            amount,
            expires_at,
            // effective_at: None ⟺ immediately available.
            None,
            source_id,
            description,
            idempotency_key,
        )
        .await
}

pub async fn admin_grant_to_bucket(
    ctx: &TestContext,
    realm_id: &str,
    user_id: Uuid,
    bucket_id: Uuid,
    amount: i64,
    expires_at: Option<chrono::DateTime<chrono::Utc>>,
) -> Uuid {
    grant_points_to_bucket(
        ctx,
        realm_id,
        user_id,
        bucket_id,
        CreditType::GrantedCredit,
        CreditSourceType::AdminGrant,
        amount,
        expires_at,
        Some(format!("admin-grant-{}", Uuid::now_v7())),
        Some("Test admin grant".to_string()),
        None,
    )
    .await
    .expect("admin_grant_to_bucket failed")
}

pub fn consume_points_ext_request(
    realm_id: &str,
    user_id: Uuid,
    client_app_id: Uuid,
    amount: i64,
    description: Option<&str>,
    idempotency_key: Option<&str>,
    api_key: &str,
) -> Request<Body> {
    let mut body = serde_json::json!({
        "userId": user_id.to_string(),
        "clientAppId": client_app_id.to_string(),
        "amount": amount,
    });
    if let Some(desc) = description {
        body["description"] = serde_json::json!(desc);
    }
    if let Some(key) = idempotency_key {
        body["idempotencyKey"] = serde_json::json!(key);
    }

    Request::builder()
        .method("POST")
        .uri(format!("/api/ext/points/{}/consume", realm_id))
        .header("content-type", "application/json")
        .header("X-API-Key", api_key)
        .body(Body::from(body.to_string()))
        .unwrap()
}

pub async fn consume_points_ext_via_api(
    ctx: &TestContext,
    realm_id: &str,
    user_id: Uuid,
    client_app_id: Uuid,
    amount: i64,
    description: Option<&str>,
    idempotency_key: Option<&str>,
    api_key: &str,
) -> (StatusCode, Option<serde_json::Value>) {
    let app = ctx.create_unified_test_router();
    let request = consume_points_ext_request(
        realm_id,
        user_id,
        client_app_id,
        amount,
        description,
        idempotency_key,
        api_key,
    );
    let response = app.oneshot(request).await.unwrap();

    let status = response.status();
    let body_bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let body: Option<serde_json::Value> = if body_bytes.is_empty() {
        None
    } else {
        Some(serde_json::from_slice(&body_bytes).unwrap())
    };
    (status, body)
}

// Routing source is the `payment_attempt.bucket_id` snapshot (in-flight
// attempts are not rerouted on mapping change); first fulfillment freezes
// `subscription.bucket_id`. Webhook HTTP paths live in billing/webhook helpers.

/// `bucket_id` is NOT NULL, frozen at subscription creation; a missing row is
/// always a test-setup bug.
pub async fn read_subscription_bucket(pool: &PgPool, subscription_id: Uuid) -> Uuid {
    sqlx::query_scalar::<_, Uuid>("SELECT bucket_id FROM subscription WHERE id = $1")
        .bind(subscription_id)
        .fetch_optional(pool)
        .await
        .expect("Failed to read subscription.bucket_id")
        .expect("subscription row disappeared — test-setup bug")
}

pub async fn read_attempt_bucket(pool: &PgPool, attempt_id: Uuid) -> Option<Uuid> {
    sqlx::query_scalar::<_, Option<Uuid>>("SELECT bucket_id FROM payment_attempts WHERE id = $1")
        .bind(attempt_id)
        .fetch_optional(pool)
        .await
        .expect("Failed to read payment_attempts.bucket_id")
        .flatten()
}

/// Wallets are created lazily on first grant; wallets have no stored balance
/// columns — the balance is derived from `points_credit_ledger`.
pub async fn read_wallet_total_balance(
    pool: &PgPool,
    realm_id: &str,
    user_id: Uuid,
    bucket_id: Uuid,
) -> i64 {
    let row: Option<i64> = sqlx::query_scalar(
        "SELECT COALESCE(SUM(l.remaining_amount) FILTER (
                    WHERE l.status = 'active' AND l.remaining_amount > 0
                      AND (l.effective_at IS NULL OR l.effective_at <= NOW())
                      AND (l.expires_at  IS NULL OR l.expires_at  >  NOW())
                ), 0)::BIGINT
         FROM points_wallets w
         LEFT JOIN points_credit_ledger l
           ON l.realm_id = w.realm_id AND l.user_id = w.user_id AND l.bucket_id = w.bucket_id
         WHERE w.realm_id = $1 AND w.user_id = $2 AND w.bucket_id = $3
         GROUP BY w.id",
    )
    .bind(realm_id)
    .bind(user_id)
    .bind(bucket_id)
    .fetch_optional(pool)
    .await
    .expect("Failed to read wallet total_balance");
    row.unwrap_or(0)
}

pub async fn sum_ledger_granted_in_bucket(
    pool: &PgPool,
    user_id: Uuid,
    bucket_id: Uuid,
    credit_type: &str,
) -> i64 {
    let row: Option<i64> = sqlx::query_scalar(
        "SELECT COALESCE(SUM(granted_amount - revoked_amount), 0)::BIGINT
           FROM points_credit_ledger
          WHERE user_id = $1 AND bucket_id = $2 AND credit_type = $3",
    )
    .bind(user_id)
    .bind(bucket_id)
    .bind(credit_type)
    .fetch_optional(pool)
    .await
    .expect("Failed to sum ledger amounts in bucket")
    .or(Some(0));
    row.unwrap_or(0)
}

pub async fn count_ledger_in_bucket(
    pool: &PgPool,
    user_id: Uuid,
    bucket_id: Uuid,
    credit_type: &str,
) -> i64 {
    sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*)::BIGINT FROM points_credit_ledger
          WHERE user_id = $1 AND bucket_id = $2 AND credit_type = $3",
    )
    .bind(user_id)
    .bind(bucket_id)
    .bind(credit_type)
    .fetch_one(pool)
    .await
    .expect("Failed to count ledger rows in bucket")
}

/// Cross-pool leak detector.
pub async fn count_ledger_outside_bucket(
    pool: &PgPool,
    user_id: Uuid,
    excluded_bucket_id: Uuid,
) -> i64 {
    sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*)::BIGINT FROM points_credit_ledger
          WHERE user_id = $1 AND bucket_id IS DISTINCT FROM $2",
    )
    .bind(user_id)
    .bind(excluded_bucket_id)
    .fetch_one(pool)
    .await
    .expect("Failed to count ledger rows outside bucket")
}

// `delete_credit_bucket` rejects when an active subscription or a holder with
// balance references the bucket; the seed helpers materialize exactly those
// rows so delete-intercept scenarios assert the 409 `bucket_in_use` body.

/// The subscription references the bucket via its `subscription_credit`
/// quota entitlement (`points_quota_entitlements.source_id = subscription_id`)
/// — what the delete guard joins on.
pub async fn seed_active_subscription_on_bucket(
    pool: &PgPool,
    realm_id: &str,
    bucket_id: Uuid,
) -> Uuid {
    use sqlx::Row;

    let user_id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO account (id, realm_id, email, password, status)
         VALUES ($1, $2, $3, '$2a$12$dummy_password_hash', 1)",
    )
    .bind(user_id)
    .bind(realm_id)
    .bind(format!("bucket-sub-owner-{}@test.com", user_id))
    .execute(pool)
    .await
    .expect("insert account for subscription seed");

    let subscription_id = Uuid::now_v7();
    let row = sqlx::query(
        r#"INSERT INTO subscription
             (id, realm_id, user_id, external_subscription_id, external_product_id,
              payment_provider, status, entitlement_key, created_at, updated_at, billing_type)
           VALUES ($1, $2, $3, $4, 'prod-seed', 'creem', 'active', '', NOW(), NOW(), 'recurring')
           RETURNING id"#,
    )
    .bind(subscription_id)
    .bind(realm_id)
    .bind(user_id)
    .bind(format!("ext-sub-{}", subscription_id))
    .fetch_one(pool)
    .await
    .expect("insert subscription row");
    let id: Uuid = row.get("id");

    sqlx::query(
        r#"INSERT INTO points_wallets (id, user_id, realm_id, bucket_id, created_at, updated_at)
           VALUES ($1, $2, $3, $4, NOW(), NOW())
           ON CONFLICT DO NOTHING"#,
    )
    .bind(Uuid::now_v7())
    .bind(user_id)
    .bind(realm_id)
    .bind(bucket_id)
    .execute(pool)
    .await
    .expect("insert wallet for subscription-bucket seed");

    sqlx::query(
        r#"INSERT INTO points_quota_entitlements
             (id, user_id, realm_id, bucket_id, credit_type, source_type, source_id,
              quota_windows, effective_from, effective_until, status, idempotency_key,
              distribution_event_id, distribution_rule_id, created_at, updated_at)
           VALUES ($1, $2, $3, $4, 'subscription_credit', 'subscription_initial', $5,
                   $6::jsonb, NOW(), NOW() + INTERVAL '30 days', 'active', $7,
                   NULL, NULL, NOW(), NOW())"#,
    )
    .bind(Uuid::now_v7())
    .bind(user_id)
    .bind(realm_id)
    .bind(bucket_id)
    .bind(subscription_id.to_string())
    .bind(serde_json::json!([{"windowSeconds": 2592000, "limit": 1000, "key": "period"}]))
    .bind(format!("seed-sub-{}", subscription_id))
    .execute(pool)
    .await
    .expect("insert subscription_credit quota entitlement for bucket seed");

    id
}

/// Wallets have no stored balance columns; this ledger row is what makes the
/// derived balance non-zero (delete-holder intercept and overview totals).
pub async fn seed_granted_credit_ledger_on_bucket(
    pool: &PgPool,
    realm_id: &str,
    user_id: Uuid,
    bucket_id: Uuid,
    amount: i64,
) -> Uuid {
    let ledger_id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO points_credit_ledger
            (id, user_id, realm_id, bucket_id, credit_type, source_type, source_id,
             granted_amount, used_amount, revoked_amount,
             expires_at, effective_at, status, created_at, updated_at)
         VALUES ($1, $2, $3, $4, 'granted_credit', 'admin_grant', $5, $6, 0, 0,
                 NULL, NULL, 'active', NOW(), NOW())",
    )
    .bind(ledger_id)
    .bind(user_id)
    .bind(realm_id)
    .bind(bucket_id)
    .bind(format!("granted-overview-{}", Uuid::now_v7()))
    .bind(amount)
    .execute(pool)
    .await
    .expect("seed granted_credit ledger row on bucket");
    ledger_id
}

pub async fn seed_wallet_with_balance_on_bucket(
    pool: &PgPool,
    realm_id: &str,
    user_id: Uuid,
    bucket_id: Uuid,
    balance: i64,
) -> Uuid {
    use sqlx::Row;

    let wallet_id = Uuid::now_v7();
    let row = sqlx::query(
        r#"INSERT INTO points_wallets
             (id, realm_id, user_id, bucket_id, total_topup_granted,
              total_recharged, total_consumed, total_subscription_granted,
              status, created_at, updated_at)
           VALUES ($1, $2, $3, $4, $5, $5, 0, 0, 'active', NOW(), NOW())
           ON CONFLICT (realm_id, user_id, bucket_id) DO NOTHING
           RETURNING id"#,
    )
    .bind(wallet_id)
    .bind(realm_id)
    .bind(user_id)
    .bind(bucket_id)
    .bind(balance)
    .fetch_optional(pool)
    .await
    .expect("insert points_wallets row with balance");

    let id: Uuid = match row {
        Some(row) => row.get("id"),
        None => sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM points_wallets
                  WHERE realm_id = $1 AND user_id = $2 AND bucket_id = $3",
        )
        .bind(realm_id)
        .bind(user_id)
        .bind(bucket_id)
        .fetch_one(pool)
        .await
        .expect("fetch pre-existing wallet id in seed_wallet_with_balance_on_bucket"),
    };

    if balance > 0 {
        sqlx::query(
            r#"INSERT INTO points_credit_ledger
                 (id, realm_id, user_id, bucket_id, credit_type, source_type,
                  source_id, granted_amount, used_amount, revoked_amount,
                  status, created_at, updated_at)
               VALUES ($1, $2, $3, $4, 'topup_credit', 'system_grant', $5,
                       $6, 0, 0, 'active', NOW(), NOW())"#,
        )
        .bind(Uuid::now_v7())
        .bind(realm_id)
        .bind(user_id)
        .bind(bucket_id)
        .bind(format!("seed-bucket-{}", id))
        .bind(balance)
        .execute(pool)
        .await
        .expect("insert ledger row for seed_wallet_with_balance_on_bucket");
    }

    id
}

pub fn auth_admin_request(
    method: &str,
    uri: &str,
    token: &str,
    body: Option<&serde_json::Value>,
) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json")
        .header(
            axum::http::header::AUTHORIZATION,
            format!("Bearer {}", token),
        )
        .body(if let Some(b) = body {
            Body::from(b.to_string())
        } else {
            Body::empty()
        })
        .unwrap()
}

pub async fn auth_admin_request_via_api(
    ctx: &TestContext,
    method: &str,
    uri: &str,
    token: &str,
    body: Option<&serde_json::Value>,
) -> (StatusCode, Option<serde_json::Value>) {
    let app = ctx.create_unified_test_router();
    let request = auth_admin_request(method, uri, token, body);
    let response = app.oneshot(request).await.unwrap();

    let status = response.status();
    let body_bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let parsed: Option<serde_json::Value> = if body_bytes.is_empty() {
        None
    } else {
        Some(serde_json::from_slice(&body_bytes).unwrap_or(serde_json::Value::Null))
    };
    (status, parsed)
}

// User- and admin-facing queries are one handler (`GET /api/points/wallets`,
// `.../transactions`) gated on `points.view`; distinct admin routes are a
// known contract gap — tests exercise the real route.

pub fn auth_user_get_request(uri: &str, query: &str, token: &str) -> Request<Body> {
    let full_uri = if query.is_empty() {
        uri.to_string()
    } else {
        format!("{}?{}", uri, query)
    };
    Request::builder()
        .method("GET")
        .uri(full_uri)
        .header(
            axum::http::header::AUTHORIZATION,
            format!("Bearer {}", token),
        )
        .body(Body::empty())
        .unwrap()
}

pub async fn auth_user_get_via_api(
    ctx: &TestContext,
    uri: &str,
    query: &str,
    token: &str,
) -> (StatusCode, Option<serde_json::Value>) {
    let app = ctx.create_unified_test_router();
    let request = auth_user_get_request(uri, query, token);
    let response = app.oneshot(request).await.unwrap();

    let status = response.status();
    let body_bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let parsed: Option<serde_json::Value> = if body_bytes.is_empty() {
        None
    } else {
        Some(serde_json::from_slice(&body_bytes).unwrap_or(serde_json::Value::Null))
    };
    (status, parsed)
}

/// Explicit `created_at` lets window-boundary scenarios backdate rows; the
/// row carries a real `wallet_id` (NOT NULL constraint) and `bucket_id`.
pub async fn seed_transaction_on_bucket(
    pool: &PgPool,
    realm_id: &str,
    user_id: Uuid,
    bucket_id: Uuid,
    txn_type: &str,
    amount: i64,
    created_at: chrono::DateTime<chrono::Utc>,
) -> Uuid {
    use sqlx::Row;

    let wallet_id: Uuid = sqlx::query_scalar::<_, Option<Uuid>>(
        "SELECT id FROM points_wallets
              WHERE realm_id = $1 AND user_id = $2 AND bucket_id = $3",
    )
    .bind(realm_id)
    .bind(user_id)
    .bind(bucket_id)
    .fetch_optional(pool)
    .await
    .expect("lookup wallet for seed_transaction_on_bucket")
    .flatten()
    .unwrap_or_else(Uuid::now_v7);

    sqlx::query(
        r#"INSERT INTO points_wallets
             (id, realm_id, user_id, bucket_id, status,
              created_at, updated_at)
           VALUES ($1, $2, $3, $4, 'active', NOW(), NOW())
           ON CONFLICT (realm_id, user_id, bucket_id) DO NOTHING"#,
    )
    .bind(wallet_id)
    .bind(realm_id)
    .bind(user_id)
    .bind(bucket_id)
    .execute(pool)
    .await
    .expect("ensure wallet for seed_transaction_on_bucket");

    // Re-read in case the row pre-existed (unique (realm, user, bucket)).
    let wallet_id: Uuid = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM points_wallets
          WHERE realm_id = $1 AND user_id = $2 AND bucket_id = $3",
    )
    .bind(realm_id)
    .bind(user_id)
    .bind(bucket_id)
    .fetch_one(pool)
    .await
    .expect("fetch wallet id for seed_transaction_on_bucket");

    let txn_id = Uuid::now_v7();
    let row = sqlx::query(
        r#"INSERT INTO points_transactions
             (id, realm_id, user_id, wallet_id, bucket_id, type, amount,
              balance_after, description, created_at)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8, 'seed txn', $9)
           RETURNING id"#,
    )
    .bind(txn_id)
    .bind(realm_id)
    .bind(user_id)
    .bind(wallet_id)
    .bind(bucket_id)
    .bind(txn_type)
    .bind(amount)
    .bind(amount.max(0))
    .bind(created_at)
    .fetch_one(pool)
    .await
    .expect("insert seed points_transactions row");
    let id: Uuid = row.get("id");
    id
}
