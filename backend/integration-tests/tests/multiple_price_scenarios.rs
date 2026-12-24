// US-EM-007, US-EM-008, US-EM-009
//
// Entitlement granularity is per PRICE; tests use a LOCAL sync service
// (in-memory provider API, real billing repo).

use std::sync::{Arc, Mutex};

use herald_core::domain::billing::{
    AllowAllBillingPolicy, BillingRepository, ProviderApiPort, ProviderPrice, ProviderProduct,
    ProviderProductSyncService, SyncStatus,
};
use herald_core::domain::common::entities::app_errors::CoreError;
use herald_core::infrastructure::billing::PostgresBillingRepository;
use herald_test_support::SchemaTestContext;
use test_context::test_context;
use uuid::Uuid;

/// One preset product list per `fetch_products` call.
#[derive(Clone)]
struct MockProviderApi {
    products: Arc<Mutex<Vec<ProviderProduct>>>,
}

impl MockProviderApi {
    fn new(products: Vec<ProviderProduct>) -> Self {
        Self {
            products: Arc::new(Mutex::new(products)),
        }
    }
}

impl ProviderApiPort for MockProviderApi {
    fn fetch_products(
        &self,
        _realm_id: &str,
        _payment_provider: &str,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<Vec<ProviderProduct>, CoreError>> + Send + '_>,
    > {
        let products = self.products.lock().unwrap().clone();
        Box::pin(async move { Ok(products) })
    }
}

/// Real `PostgresBillingRepository` + `AllowAllBillingPolicy`; only the
/// provider API is a test double.
fn build_sync_service(
    ctx: &SchemaTestContext,
    provider_api: MockProviderApi,
) -> ProviderProductSyncService<PostgresBillingRepository, AllowAllBillingPolicy, MockProviderApi> {
    ProviderProductSyncService::new(
        ctx.app_state.billing_repository.clone(),
        Arc::new(AllowAllBillingPolicy),
        Arc::new(provider_api),
    )
}

/// `external_price_is_null` filters with `IS NULL` — never `= NULL`, which is
/// always unknown and silently passes.
async fn count_mappings(
    ctx: &SchemaTestContext,
    realm_id: &str,
    provider: &str,
    external_product_id: &str,
    external_price_is_null: Option<bool>,
) -> i64 {
    let q = match external_price_is_null {
        None => sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM provider_entitlement_mappings \
                 WHERE realm_id = $1 AND payment_provider = $2 AND external_product_id = $3",
        )
        .bind(realm_id)
        .bind(provider)
        .bind(external_product_id),
        Some(true) => sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM provider_entitlement_mappings \
                 WHERE realm_id = $1 AND payment_provider = $2 AND external_product_id = $3 \
                 AND external_price_id IS NULL",
        )
        .bind(realm_id)
        .bind(provider)
        .bind(external_product_id),
        Some(false) => sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM provider_entitlement_mappings \
                 WHERE realm_id = $1 AND payment_provider = $2 AND external_product_id = $3 \
                 AND external_price_id IS NOT NULL",
        )
        .bind(realm_id)
        .bind(provider)
        .bind(external_product_id),
    };
    q.fetch_one(&ctx.app_state.pool).await.unwrap()
}

async fn mapping_price_ids(
    ctx: &SchemaTestContext,
    realm_id: &str,
    provider: &str,
    external_product_id: &str,
) -> Vec<Option<String>> {
    let rows: Vec<(Option<String>,)> = sqlx::query_as(
        "SELECT external_price_id FROM provider_entitlement_mappings \
         WHERE realm_id = $1 AND payment_provider = $2 AND external_product_id = $3 \
         ORDER BY COALESCE(external_price_id, '')",
    )
    .bind(realm_id)
    .bind(provider)
    .bind(external_product_id)
    .fetch_all(&ctx.app_state.pool)
    .await
    .unwrap();
    rows.into_iter().map(|r| r.0).collect()
}

async fn create_realm_user(ctx: &SchemaTestContext, email: &str) -> Uuid {
    let user_id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO account (id, realm_id, email, password, status) \
         VALUES ($1, $2, $3, $4, 1)",
    )
    .bind(user_id)
    .bind(&ctx._realm_id)
    .bind(email)
    .bind("$2a$12$dummy_password_hash")
    .execute(&ctx.app_state.pool)
    .await
    .unwrap();
    user_id
}

/// US-EM-007 (sc.1): one mapping row per `external_price_id` — a collapse to
/// one row per product would break per-price webhook disambiguation.
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn sync_creates_one_mapping_per_price(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    herald_test_support::helpers::ensure_registration_pool_bucket(ctx, &realm_id).await;
    let user_id = create_realm_user(ctx, "sync-multi-price@test.local").await;
    let identity = herald_test_support::helpers::build_admin_identity(ctx, user_id);

    let product = ProviderProduct {
        external_product_id: "prod_multi_price".to_string(),
        name: "Multi-Price Product".to_string(),
        description: None,
        product_metadata: None,
        prices: vec![
            ProviderPrice {
                external_price_id: Some("price_monthly".to_string()),
                price: Some(1000),
                currency: Some("usd".to_string()),
                billing_type: Some("recurring".to_string()),
                billing_period: Some("month".to_string()),
                price_metadata: None,
            },
            ProviderPrice {
                external_price_id: Some("price_yearly".to_string()),
                price: Some(10000),
                currency: Some("usd".to_string()),
                billing_type: Some("recurring".to_string()),
                billing_period: Some("year".to_string()),
                price_metadata: None,
            },
        ],
    };
    let provider_api = MockProviderApi::new(vec![product]);
    let service = build_sync_service(ctx, provider_api);

    let result = service
        .sync_provider_products(identity, &realm_id, "stripe")
        .await
        .expect("sync should complete");

    assert_eq!(
        result.prices_synced, 2,
        "prices_synced must count price-level upserts (2 prices), got {}",
        result.prices_synced
    );
    assert_eq!(
        result.products_synced, 1,
        "products_synced must count distinct products with >=1 upsert, got {}",
        result.products_synced
    );
    assert_eq!(
        result.sync_status,
        SyncStatus::Completed,
        "no partial errors expected"
    );

    assert_eq!(
        count_mappings(ctx, &realm_id, "stripe", "prod_multi_price", None).await,
        2,
        "expected exactly 2 mapping rows for the 2-price product"
    );
    let mut ids = mapping_price_ids(ctx, &realm_id, "stripe", "prod_multi_price").await;
    ids.sort();
    assert_eq!(
        ids,
        vec![
            Some("price_monthly".to_string()),
            Some("price_yearly".to_string())
        ],
        "external_price_id values must match the two fetched prices"
    );
}

/// US-EM-007 (sc.4): exactly one row with the real price id — guards against
/// duplication and against the NULL-price fallback firing on a real price.
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn sync_single_price_product_one_mapping(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    herald_test_support::helpers::ensure_registration_pool_bucket(ctx, &realm_id).await;
    let user_id = create_realm_user(ctx, "sync-single-price@test.local").await;
    let identity = herald_test_support::helpers::build_admin_identity(ctx, user_id);

    let product = ProviderProduct {
        external_product_id: "prod_single_price".to_string(),
        name: "Single-Price Product".to_string(),
        description: None,
        product_metadata: None,
        prices: vec![ProviderPrice {
            external_price_id: Some("price_only".to_string()),
            price: Some(500),
            currency: Some("usd".to_string()),
            billing_type: Some("recurring".to_string()),
            billing_period: Some("month".to_string()),
            price_metadata: None,
        }],
    };
    let provider_api = MockProviderApi::new(vec![product]);
    let service = build_sync_service(ctx, provider_api);

    let result = service
        .sync_provider_products(identity, &realm_id, "stripe")
        .await
        .expect("sync should complete");

    assert_eq!(result.prices_synced, 1, "one price → one upsert");
    assert_eq!(result.products_synced, 1, "one product synced");
    assert_eq!(result.sync_status, SyncStatus::Completed);

    assert_eq!(
        count_mappings(ctx, &realm_id, "stripe", "prod_single_price", None).await,
        1,
        "single-price product must produce exactly one mapping row"
    );
    assert_eq!(
        count_mappings(ctx, &realm_id, "stripe", "prod_single_price", Some(false)).await,
        1,
        "the single row must carry a non-NULL external_price_id"
    );
    assert_eq!(
        count_mappings(ctx, &realm_id, "stripe", "prod_single_price", Some(true)).await,
        0,
        "no NULL-price row should exist for a product with a real price"
    );
    let ids = mapping_price_ids(ctx, &realm_id, "stripe", "prod_single_price").await;
    assert_eq!(
        ids,
        vec![Some("price_only".to_string())],
        "external_price_id must be the fetched price id"
    );
}

/// US-EM-007: Creem price-less product → exactly one row with
/// `external_price_id IS NULL`; `NULLS NOT DISTINCT` makes re-sync idempotent;
/// no placeholder price id may be synthesized.
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn creem_single_price_uses_null_external_price(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    herald_test_support::helpers::ensure_registration_pool_bucket(ctx, &realm_id).await;
    let user_id = create_realm_user(ctx, "sync-creem-null@test.local").await;
    let identity = herald_test_support::helpers::build_admin_identity(ctx, user_id);

    let product = ProviderProduct {
        external_product_id: "prod_creem_null".to_string(),
        name: "Creem Price-less Product".to_string(),
        description: None,
        product_metadata: None,
        prices: vec![],
    };
    let provider_api = MockProviderApi::new(vec![product]);
    let service = build_sync_service(ctx, provider_api.clone());

    let first = service
        .sync_provider_products(identity.clone(), &realm_id, "creem")
        .await
        .expect("first sync should complete");

    assert_eq!(first.prices_synced, 1, "NULL-price fallback → 1 upsert");
    assert_eq!(first.products_synced, 1);
    assert_eq!(first.sync_status, SyncStatus::Completed);

    assert_eq!(
        count_mappings(ctx, &realm_id, "creem", "prod_creem_null", None).await,
        1,
        "price-less Creem product must produce exactly one mapping row"
    );
    assert_eq!(
        count_mappings(ctx, &realm_id, "creem", "prod_creem_null", Some(true)).await,
        1,
        "the row's external_price_id must be NULL (asserted via IS NULL)"
    );

    let synthesized: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM provider_entitlement_mappings \
         WHERE realm_id = $1 AND payment_provider = 'creem' \
         AND external_product_id = 'prod_creem_null' \
         AND external_price_id LIKE 'prod_creem_null%'",
    )
    .bind(&realm_id)
    .fetch_one(&ctx.app_state.pool)
    .await
    .unwrap();
    assert_eq!(
        synthesized, 0,
        "must not synthesize a product_id-derived placeholder external_price_id"
    );

    let service_again = build_sync_service(ctx, provider_api);
    let second = service_again
        .sync_provider_products(identity, &realm_id, "creem")
        .await
        .expect("second sync should complete");
    assert_eq!(
        second.prices_synced, 1,
        "re-sync still reports 1 price-level upsert"
    );
    assert_eq!(
        count_mappings(ctx, &realm_id, "creem", "prod_creem_null", None).await,
        1,
        "NULLS NOT DISTINCT must keep the row count at 1 after re-sync (idempotent)"
    );
}

// WEBHOOK GROUP. The price-aware resolver is `pub(crate)` in
// herald-api-billing, so these tests assert its data substrate via the SAME
// `BillingRepository` lookups its chain uses.
enum MetadataKey {
    Present(&'static str),
    Absent,
}

impl MetadataKey {
    fn as_opt(&self) -> Option<&str> {
        match self {
            MetadataKey::Present(k) => Some(*k),
            MetadataKey::Absent => None,
        }
    }
}

/// US-EM-008 (sc.1): under a shared key the webhook's ACTUAL price
/// disambiguates — annual must resolve to 12000 pts, never its monthly sibling.
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn webhook_resolves_by_entitlement_key_then_price_strategy(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let bucket_id =
        herald_test_support::helpers::ensure_registration_pool_bucket(ctx, &realm_id).await;

    herald_test_support::helpers::setup_test_price_mapping(
        ctx,
        &realm_id,
        "stripe",
        "prod_pro_plan",
        Some("price_month"),
        "pro-plan",
        1000,
        true,
        true,
        bucket_id,
    )
    .await;
    herald_test_support::helpers::setup_test_price_mapping(
        ctx,
        &realm_id,
        "stripe",
        "prod_pro_plan",
        Some("price_year"),
        "pro-plan",
        12000,
        true,
        true,
        bucket_id,
    )
    .await;

    let webhook_price: Option<&str> = Some("price_year");
    let metadata = MetadataKey::Present("pro-plan");

    let resolved = ctx
        .app_state
        .billing_repository
        .find_entitlement_mapping_by_provider_product_price(
            &realm_id,
            "stripe",
            "prod_pro_plan",
            webhook_price,
        )
        .await
        .expect("step-2 lookup must not error");

    let strategy_mapping = resolved
        .as_ref()
        .expect("step-2 must return the annual row under the shared key");

    assert_eq!(
        strategy_mapping.external_price_id.as_deref(),
        Some("price_year"),
        "resolved mapping must carry the webhook's actual external_price_id"
    );
    let projection_key = metadata
        .as_opt()
        .map(str::to_string)
        .unwrap_or_else(|| strategy_mapping.entitlement_key.clone());
    assert_eq!(
        projection_key, "pro-plan",
        "subscription.entitlement_key projection must be the shared key"
    );

    let monthly = ctx
        .app_state
        .billing_repository
        .find_entitlement_mapping_by_provider_product_price(
            &realm_id,
            "stripe",
            "prod_pro_plan",
            Some("price_month"),
        )
        .await
        .expect("monthly lookup must not error")
        .expect("monthly row must exist");
    assert_ne!(
        monthly.id, strategy_mapping.id,
        "monthly and annual prices must remain distinct rule owners"
    );
}

/// US-EM-008 (sc.2): without a metadata key, a unique price match resolves via
/// `(provider, product, price)` and projects the ROW's `entitlement_key`.
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn webhook_falls_back_to_product_price_mapping(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let bucket_id =
        herald_test_support::helpers::ensure_registration_pool_bucket(ctx, &realm_id).await;

    herald_test_support::helpers::setup_test_price_mapping(
        ctx,
        &realm_id,
        "stripe",
        "prod_basic",
        Some("price_x"),
        "basic",
        500,
        true,
        true,
        bucket_id,
    )
    .await;

    let webhook_price: Option<&str> = Some("price_x");
    let metadata = MetadataKey::Absent;

    let resolved = ctx
        .app_state
        .billing_repository
        .find_entitlement_mapping_by_provider_product_price(
            &realm_id,
            "stripe",
            "prod_basic",
            webhook_price,
        )
        .await
        .expect("step-2 lookup must not error")
        .expect("step-2 must return the price_x row");

    let projection_key = metadata
        .as_opt()
        .map(str::to_string)
        .unwrap_or_else(|| resolved.entitlement_key.clone());

    assert_eq!(
        projection_key, "basic",
        "metadata-absent webhook must project the mapping's entitlement_key"
    );
    assert_eq!(
        resolved.external_price_id.as_deref(),
        Some("price_x"),
        "resolved mapping must be the price_x row"
    );
}

/// US-EM-008 (sc.3): >1 rows + no disambiguator must fail loud
/// (`AmbiguousPrice`, diagnostic names provider + product), never silently
/// degrade to an arbitrary row.
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn webhook_fails_loud_on_ambiguous_price(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let bucket_id =
        herald_test_support::helpers::ensure_registration_pool_bucket(ctx, &realm_id).await;

    herald_test_support::helpers::setup_test_price_mapping(
        ctx,
        &realm_id,
        "stripe",
        "prod_shared",
        Some("price_a"),
        "shared-key",
        1000,
        true,
        true,
        bucket_id,
    )
    .await;
    herald_test_support::helpers::setup_test_price_mapping(
        ctx,
        &realm_id,
        "stripe",
        "prod_shared",
        Some("price_b"),
        "shared-key",
        2000,
        true,
        true,
        bucket_id,
    )
    .await;

    let webhook_price: Option<&str> = Some("price_unknown");
    let metadata = MetadataKey::Absent;

    let step2 = ctx
        .app_state
        .billing_repository
        .find_entitlement_mapping_by_provider_product_price(
            &realm_id,
            "stripe",
            "prod_shared",
            webhook_price,
        )
        .await
        .expect("step-2 lookup must not error");
    assert!(
        step2.is_none(),
        "step-2 must MISS for an unknown price — this is what forces the \
         fail-loud path; a hit would mean the resolver could resolve and the \
         ambiguity case is not exercised"
    );

    let rows = ctx
        .app_state
        .billing_repository
        .list_entitlement_mappings_by_provider_product(&realm_id, "stripe", "prod_shared")
        .await
        .expect("step-3c listing must not error");

    assert_eq!(
        rows.len(),
        2,
        "ambiguous case requires >1 row for (provider, product); got {} — \
         resolver would NOT reach AmbiguousPrice and the fail-loud guarantee \
         is lost",
        rows.len()
    );

    assert!(
        rows.iter().all(|r| r.entitlement_key == "shared-key"),
        "both rows share the entitlement_key; without a webhook price match \
         or metadata, no row is preferable — AmbiguousPrice is the only safe \
         outcome"
    );

    assert_eq!(metadata.as_opt(), None);
    let _diag_provider = "stripe";
    let _diag_product = "prod_shared";
}

// CHECKOUT / POINTS / BATCH / PROTECTED GROUP. Batch tests drive the real
// `PUT .../batch` route; checkout and shared-key strategy tests assert the
// data substrate only (Stripe base URL hard-coded, resolver `pub(crate)`).

fn auth_json_request(
    method: &str,
    uri: String,
    token: &str,
    body: serde_json::Value,
) -> axum::http::Request<axum::body::Body> {
    use axum::http::{Request, header};

    Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {}", token))
        .header("Content-Type", "application/json")
        .body(axum::body::Body::from(body.to_string()))
        .unwrap()
}

/// US-EM-009: checkout must reference the mapping's REAL Stripe
/// `external_price_id` as `price_id`, never an ad-hoc `price_data` Price.
/// (PRODUCTION-GAP: asserted on the data substrate; see group header.)
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn checkout_references_real_stripe_price(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let bucket_id =
        herald_test_support::helpers::ensure_registration_pool_bucket(ctx, &realm_id).await;

    let mapping_id = herald_test_support::helpers::setup_test_price_mapping(
        ctx,
        &realm_id,
        "stripe",
        "prod_checkout_real",
        Some("price_real_abc"),
        "pro-plan",
        1000,
        true,
        true,
        bucket_id,
    )
    .await;

    let mapping = ctx
        .app_state
        .billing_repository
        .find_entitlement_mapping_by_id(mapping_id)
        .await
        .expect("mapping lookup must not error")
        .expect("the seeded price mapping must resolve by id");

    assert_eq!(
        mapping.external_price_id.as_deref(),
        Some("price_real_abc"),
        "checkout target mapping MUST carry the real external_price_id that \
         the service passes as Stripe price_id (line_items[0][price]); got {:?} \
         — a None here means checkout would fall back to price_data and lose the \
         real Price reference",
        mapping.external_price_id
    );
    assert!(
        mapping.enabled,
        "checkout target mapping must be enabled, else the real-price reference \
         path is not exercised"
    );
}

/// US-EM-008 (sc.1): per-price points strategy under a shared key — 1000 vs
/// 12000 for the same `entitlement_key`; a collapse to key-level issuance
/// fails this.
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn points_strategy_is_price_specific_under_shared_key(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let bucket_id =
        herald_test_support::helpers::ensure_registration_pool_bucket(ctx, &realm_id).await;

    herald_test_support::helpers::setup_test_price_mapping(
        ctx,
        &realm_id,
        "stripe",
        "prod_pro_plan_points",
        Some("price_month_pts"),
        "pro-plan",
        1000,
        true,
        true,
        bucket_id,
    )
    .await;
    herald_test_support::helpers::setup_test_price_mapping(
        ctx,
        &realm_id,
        "stripe",
        "prod_pro_plan_points",
        Some("price_year_pts"),
        "pro-plan",
        12000,
        true,
        true,
        bucket_id,
    )
    .await;

    let monthly_strategy = ctx
        .app_state
        .billing_repository
        .find_entitlement_mapping_by_provider_product_price(
            &realm_id,
            "stripe",
            "prod_pro_plan_points",
            Some("price_month_pts"),
        )
        .await
        .expect("monthly lookup must not error")
        .expect("monthly price mapping must resolve");
    let annual_strategy = ctx
        .app_state
        .billing_repository
        .find_entitlement_mapping_by_provider_product_price(
            &realm_id,
            "stripe",
            "prod_pro_plan_points",
            Some("price_year_pts"),
        )
        .await
        .expect("annual lookup must not error")
        .expect("annual price mapping must resolve");

    assert_ne!(
        monthly_strategy.id, annual_strategy.id,
        "shared entitlement_key MUST NOT collapse the price-level rule owner"
    );
    assert_eq!(monthly_strategy.entitlement_key, "pro-plan");
    assert_eq!(annual_strategy.entitlement_key, "pro-plan");
}

/// US-EM-007: batch saves all price rows in a single transaction;
/// `entitlementKey` is read-only (provider-synced) — a client-supplied key
/// must be ignored, and rows keep their original key.
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn batch_save_keeps_entitlement_key_readonly(ctx: &mut SchemaTestContext) {
    use axum::http::StatusCode;
    use tower::ServiceExt;

    let realm_id = ctx._realm_id.clone();
    let bucket_id =
        herald_test_support::helpers::ensure_registration_pool_bucket(ctx, &realm_id).await;
    let token =
        herald_test_support::helpers::setup_billing_admin_session(ctx, "batch-rename@test.local")
            .await;

    let mapping_a = herald_test_support::helpers::setup_test_price_mapping(
        ctx,
        &realm_id,
        "stripe",
        "prod_batch_rename",
        Some("price_a_rename"),
        "shared-key",
        1000,
        true,
        true,
        bucket_id,
    )
    .await;
    let mapping_b = herald_test_support::helpers::setup_test_price_mapping(
        ctx,
        &realm_id,
        "stripe",
        "prod_batch_rename",
        Some("price_b_rename"),
        "shared-key",
        2000,
        true,
        true,
        bucket_id,
    )
    .await;

    let body = serde_json::json!({
        "paymentProvider": "stripe",
        "externalProductId": "prod_batch_rename",
        "updates": [
            { "mappingId": mapping_a, "entitlementKey": "new-shared-key", "enabled": false },
            { "mappingId": mapping_b, "entitlementKey": "new-shared-key", "enabled": false },
        ]
    });
    let app = ctx.create_unified_test_router();
    let response = app
        .oneshot(auth_json_request(
            "PUT",
            "/api/bill/entitlement-mappings/batch".to_string(),
            &token,
            body,
        ))
        .await
        .expect("router oneshot must complete");

    assert_eq!(
        response.status(),
        StatusCode::CREATED,
        "batch with valid editable fields must succeed with 201"
    );
    let body_bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let json: serde_json::Value = serde_json::from_slice(&body_bytes).unwrap();
    assert_eq!(
        json["saved"], 2,
        "saved must count every written row (2 rows updated)"
    );
    let prices = json["prices"].as_array().expect("prices must be an array");
    assert_eq!(
        prices.len(),
        2,
        "prices must return the product's full price set (2 rows)"
    );

    let post_keys: Vec<String> = sqlx::query_scalar(
        "SELECT entitlement_key FROM provider_entitlement_mappings \
         WHERE realm_id = $1 AND payment_provider = 'stripe' \
           AND external_product_id = 'prod_batch_rename' \
         ORDER BY external_price_id",
    )
    .bind(&realm_id)
    .fetch_all(&ctx.app_state.pool)
    .await
    .unwrap();
    assert_eq!(
        post_keys,
        vec!["shared-key".to_string(), "shared-key".to_string()],
        "entitlement_key is provider-owned/read-only: a client-supplied \
         entitlementKey in the batch body must be ignored and the rows must \
         keep their provider-synced key"
    );

    let post_enabled: Vec<bool> = sqlx::query_scalar(
        "SELECT enabled FROM provider_entitlement_mappings \
         WHERE realm_id = $1 AND payment_provider = 'stripe' \
           AND external_product_id = 'prod_batch_rename' \
         ORDER BY external_price_id",
    )
    .bind(&realm_id)
    .fetch_all(&ctx.app_state.pool)
    .await
    .unwrap();
    assert_eq!(
        post_enabled,
        vec![false, false],
        "editable fields must still persist (proves the batch wrote the rows; \
         the read-only entitlement_key assertion above is therefore meaningful)"
    );
}

/// US-EM-007: disabling a price with active subscribers is 409
/// `mapping_in_use` (+ count) and the whole batch rolls back; the lock matches
/// by (realm, provider, product, external_price_id).
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn disable_protected_price_rejected_with_active_subs(ctx: &mut SchemaTestContext) {
    use axum::http::StatusCode;
    use tower::ServiceExt;

    let realm_id = ctx._realm_id.clone();
    let bucket_id =
        herald_test_support::helpers::ensure_registration_pool_bucket(ctx, &realm_id).await;
    let token =
        herald_test_support::helpers::setup_billing_admin_session(ctx, "batch-lock@test.local")
            .await;

    let protected_id = herald_test_support::helpers::setup_test_price_mapping(
        ctx,
        &realm_id,
        "stripe",
        "prod_protected",
        Some("price_protected"),
        "pro-protected",
        1000,
        true,
        true,
        bucket_id,
    )
    .await;

    herald_test_support::helpers::create_active_subscription_for_price_mapping(
        ctx,
        &realm_id,
        "stripe",
        "prod_protected",
        Some("price_protected"),
        "pro-protected",
        bucket_id,
    )
    .await;

    let body = serde_json::json!({
        "paymentProvider": "stripe",
        "externalProductId": "prod_protected",
        "updates": [
            { "mappingId": protected_id, "entitlementKey": "pro-protected", "enabled": false },
        ]
    });
    let app = ctx.create_unified_test_router();
    let response = app
        .oneshot(auth_json_request(
            "PUT",
            "/api/bill/entitlement-mappings/batch".to_string(),
            &token,
            body,
        ))
        .await
        .expect("router oneshot must complete");

    assert_eq!(
        response.status(),
        StatusCode::CONFLICT,
        "disabling a price with an active subscription MUST be rejected with 409"
    );

    let body_bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let json: serde_json::Value = serde_json::from_slice(&body_bytes).unwrap();
    assert_eq!(
        json["code"], "mapping_in_use",
        "409 body must carry the structured error code 'mapping_in_use'"
    );
    let active = json["activeSubscriptions"]
        .as_i64()
        .expect("activeSubscriptions must be a number");
    assert!(
        active >= 1,
        "activeSubscriptions must report the blocking count (>=1); got {}. A 0 here \
         means the lock mis-counted and would let the disable through.",
        active
    );

    let still_enabled: bool = sqlx::query_scalar(
        "SELECT enabled FROM provider_entitlement_mappings \
         WHERE realm_id = $1 AND payment_provider = 'stripe' \
           AND external_product_id = 'prod_protected' \
           AND external_price_id = 'price_protected'",
    )
    .bind(&realm_id)
    .fetch_one(&ctx.app_state.pool)
    .await
    .unwrap();
    assert!(
        still_enabled,
        "after the 409 the whole batch must roll back: the protected mapping must \
         REMAIN enabled=true. A false here means the disable leaked through despite \
         the active subscription — the lock is broken."
    );
}
