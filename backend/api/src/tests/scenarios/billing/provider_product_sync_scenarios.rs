// US-BL-SYNC-001 — Stripe metadata propagation into provider_product_info;
// re-sync takes the latest metadata. No network: a FakeProviderApi seam drives
// the real sync loop against the DB-backed repository.

#![allow(dead_code)]

#[cfg(test)]
mod tests {
    use crate::tests::helpers::points_helpers::create_test_identity;
    use crate::tests::schema_test_context::SchemaTestContext;
    use herald_core::domain::authentication::Identity;
    use herald_core::domain::billing::{
        ProviderApiPort, ProviderPrice, ProviderProduct, ProviderProductSyncService, SyncStatus,
    };
    use herald_core::domain::common::entities::app_errors::CoreError;
    use herald_core::infrastructure::authorization::policies::PermissionBasedBillingPolicy;
    use serde_json::{Value, json};
    use std::collections::HashMap;
    use std::sync::Arc;
    use test_context::test_context;

    use SchemaTestContext as SyncTestContext;

    #[derive(Debug, Clone)]
    pub(super) struct FakeProviderApi {
        pub products: Vec<ProviderProduct>,
    }

    impl ProviderApiPort for FakeProviderApi {
        fn fetch_products(
            &self,
            _realm_id: &str,
            _payment_provider: &str,
        ) -> std::pin::Pin<
            Box<
                dyn std::future::Future<Output = Result<Vec<ProviderProduct>, CoreError>>
                    + Send
                    + '_,
            >,
        > {
            let products = self.products.clone();
            Box::pin(async move { Ok(products) })
        }
    }

    pub(super) async fn build_sync_service(
        ctx: &SyncTestContext,
        products: Vec<ProviderProduct>,
    ) -> Arc<
        ProviderProductSyncService<
            herald_core::infrastructure::billing::PostgresBillingRepository,
            PermissionBasedBillingPolicy,
            FakeProviderApi,
        >,
    > {
        let repository = ctx.app_state.billing_repository.clone();
        let policy = Arc::new(PermissionBasedBillingPolicy::new(
            ctx.app_state.permission_checker.clone(),
        ));
        let provider_api = Arc::new(FakeProviderApi { products });
        Arc::new(ProviderProductSyncService::new(
            repository,
            policy,
            provider_api,
        ))
    }

    async fn fetch_single_product_info(
        ctx: &SyncTestContext,
        realm_id: &str,
        external_product_id: &str,
        external_price_id: Option<&str>,
    ) -> Value {
        let row: (Value,) = if let Some(pid) = external_price_id {
            sqlx::query_as(
                "SELECT provider_product_info
                 FROM provider_entitlement_mappings
                 WHERE realm_id = $1
                   AND external_product_id = $2
                   AND external_price_id = $3",
            )
            .bind(realm_id)
            .bind(external_product_id)
            .bind(pid)
            .fetch_one(&ctx.app_state.pool)
            .await
            .expect("mapping row must exist")
        } else {
            sqlx::query_as(
                "SELECT provider_product_info
                 FROM provider_entitlement_mappings
                 WHERE realm_id = $1
                   AND external_product_id = $2
                   AND external_price_id IS NULL",
            )
            .bind(realm_id)
            .bind(external_product_id)
            .fetch_one(&ctx.app_state.pool)
            .await
            .expect("mapping row must exist")
        };
        row.0
    }

    async fn count_mappings_for_product(
        ctx: &SyncTestContext,
        realm_id: &str,
        external_product_id: &str,
    ) -> i64 {
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM provider_entitlement_mappings
             WHERE realm_id = $1 AND external_product_id = $2",
        )
        .bind(realm_id)
        .bind(external_product_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .expect("count query must succeed");
        count
    }

    #[test_context(SyncTestContext)]
    #[tokio::test]
    async fn test_sync_stripe_product_metadata_propagates_into_jsonb(ctx: &mut SyncTestContext) {
        let realm_id = ctx._realm_id.clone();
        crate::tests::helpers::points_helpers::ensure_test_bucket_for_realm(
            &ctx.app_state.pool,
            &realm_id,
        )
        .await;

        let (_token, user_id) =
            crate::tests::helpers::billing_helpers::setup_billing_admin_session_with_user(
                ctx,
                "sync-stripe-meta-prop@test.com",
            )
            .await;

        let identity: Identity = create_test_identity(user_id, &realm_id);

        let product = ProviderProduct {
            external_product_id: "prod_meta_1".to_string(),
            name: "Pro Plan".to_string(),
            description: Some("Pro tier".to_string()),
            product_metadata: Some(HashMap::from([
                ("tier".to_string(), "pro".to_string()),
                ("internal_id".to_string(), "abc".to_string()),
            ])),
            prices: vec![ProviderPrice {
                external_price_id: Some("price_1".to_string()),
                price: Some(1999),
                currency: Some("usd".to_string()),
                billing_type: Some("recurring".to_string()),
                billing_period: Some("month".to_string()),
                price_metadata: Some(HashMap::from([(
                    "nickname".to_string(),
                    "Monthly".to_string(),
                )])),
            }],
        };

        let service = build_sync_service(ctx, vec![product]).await;
        let result = service
            .sync_provider_products(identity, &realm_id, "stripe")
            .await
            .expect("sync must complete");

        assert_eq!(result.sync_status, SyncStatus::Completed);
        assert_eq!(result.products_synced, 1);

        assert_eq!(
            count_mappings_for_product(ctx, &realm_id, "prod_meta_1").await,
            1,
            "expected exactly one mapping row"
        );

        let info = fetch_single_product_info(ctx, &realm_id, "prod_meta_1", Some("price_1")).await;

        assert_eq!(
            info["product_metadata"],
            json!({"tier": "pro", "internal_id": "abc"}),
            "product_metadata must propagate into JSONB"
        );
        assert_eq!(
            info["price_metadata"],
            json!({"nickname": "Monthly"}),
            "price_metadata must propagate into JSONB"
        );

        assert_eq!(info["name"], "Pro Plan");
        assert!(info["description"].is_string());
        assert_eq!(info["price"], 1999);
        assert_eq!(info["currency"], "usd");
    }

    #[test_context(SyncTestContext)]
    #[tokio::test]
    async fn test_sync_stripe_metadata_null_when_provider_returns_none(ctx: &mut SyncTestContext) {
        let realm_id = ctx._realm_id.clone();
        crate::tests::helpers::points_helpers::ensure_test_bucket_for_realm(
            &ctx.app_state.pool,
            &realm_id,
        )
        .await;

        let (_token, user_id) =
            crate::tests::helpers::billing_helpers::setup_billing_admin_session_with_user(
                ctx,
                "sync-stripe-meta-null@test.com",
            )
            .await;
        let identity: Identity = create_test_identity(user_id, &realm_id);

        let product = ProviderProduct {
            external_product_id: "prod_nometa_1".to_string(),
            name: "No-Meta Plan".to_string(),
            description: None,
            product_metadata: None,
            prices: vec![ProviderPrice {
                external_price_id: Some("price_nometa_1".to_string()),
                price: Some(499),
                currency: Some("usd".to_string()),
                billing_type: Some("recurring".to_string()),
                billing_period: Some("month".to_string()),
                price_metadata: None,
            }],
        };

        let service = build_sync_service(ctx, vec![product]).await;
        let result = service
            .sync_provider_products(identity, &realm_id, "stripe")
            .await
            .expect("sync must complete");

        assert_eq!(result.sync_status, SyncStatus::Completed);

        let info =
            fetch_single_product_info(ctx, &realm_id, "prod_nometa_1", Some("price_nometa_1"))
                .await;

        assert!(
            info["product_metadata"].is_null(),
            "product_metadata must be null when provider returns None"
        );
        assert!(
            info["price_metadata"].is_null(),
            "price_metadata must be null when provider returns None"
        );
    }

    #[test_context(SyncTestContext)]
    #[tokio::test]
    async fn test_sync_stripe_resync_updates_metadata_to_latest(ctx: &mut SyncTestContext) {
        let realm_id = ctx._realm_id.clone();
        crate::tests::helpers::points_helpers::ensure_test_bucket_for_realm(
            &ctx.app_state.pool,
            &realm_id,
        )
        .await;

        let (_token, user_id) =
            crate::tests::helpers::billing_helpers::setup_billing_admin_session_with_user(
                ctx,
                "sync-stripe-resync@test.com",
            )
            .await;

        let first_product = ProviderProduct {
            external_product_id: "prod_resync_1".to_string(),
            name: "Resync Plan".to_string(),
            description: None,
            product_metadata: Some(HashMap::from([("v".to_string(), "1".to_string())])),
            prices: vec![ProviderPrice {
                external_price_id: Some("price_resync_1".to_string()),
                price: Some(999),
                currency: Some("usd".to_string()),
                billing_type: Some("recurring".to_string()),
                billing_period: Some("month".to_string()),
                price_metadata: None,
            }],
        };
        let service = build_sync_service(ctx, vec![first_product]).await;
        let identity: Identity = create_test_identity(user_id, &realm_id);
        service
            .sync_provider_products(identity, &realm_id, "stripe")
            .await
            .expect("first sync must complete");

        let info_after_first =
            fetch_single_product_info(ctx, &realm_id, "prod_resync_1", Some("price_resync_1"))
                .await;
        assert_eq!(info_after_first["product_metadata"], json!({"v": "1"}));

        let second_product = ProviderProduct {
            external_product_id: "prod_resync_1".to_string(),
            name: "Resync Plan".to_string(),
            description: None,
            product_metadata: Some(HashMap::from([("v".to_string(), "2".to_string())])),
            prices: vec![ProviderPrice {
                external_price_id: Some("price_resync_1".to_string()),
                price: Some(999),
                currency: Some("usd".to_string()),
                billing_type: Some("recurring".to_string()),
                billing_period: Some("month".to_string()),
                price_metadata: None,
            }],
        };
        let service_v2 = build_sync_service(ctx, vec![second_product]).await;
        let identity2: Identity = create_test_identity(user_id, &realm_id);
        let result = service_v2
            .sync_provider_products(identity2, &realm_id, "stripe")
            .await
            .expect("second sync must complete");
        assert_eq!(result.sync_status, SyncStatus::Completed);

        assert_eq!(
            count_mappings_for_product(ctx, &realm_id, "prod_resync_1").await,
            1,
            "re-sync must update in place, not duplicate"
        );

        let info_after_second =
            fetch_single_product_info(ctx, &realm_id, "prod_resync_1", Some("price_resync_1"))
                .await;
        assert_eq!(
            info_after_second["product_metadata"],
            json!({"v": "2"}),
            "re-sync must update product_metadata to the latest value"
        );
    }

    // US-BL-SYNC-003 — Creem surfaces price at product level (no external_price_id): a real
    // ProviderPrice lands one row; all-four-fields-absent falls back to one NULL-price row.

    async fn fetch_mapping_columns(
        ctx: &SyncTestContext,
        realm_id: &str,
        external_product_id: &str,
        external_price_id: Option<&str>,
    ) -> (Option<String>, Option<String>, Option<String>) {
        let row: (Option<String>, Option<String>, Option<String>) =
            if let Some(pid) = external_price_id {
                sqlx::query_as(
                    "SELECT external_price_id, billing_type, billing_period
                 FROM provider_entitlement_mappings
                 WHERE realm_id = $1
                   AND external_product_id = $2
                   AND external_price_id = $3",
                )
                .bind(realm_id)
                .bind(external_product_id)
                .bind(pid)
                .fetch_one(&ctx.app_state.pool)
                .await
                .expect("mapping row must exist")
            } else {
                sqlx::query_as(
                    "SELECT external_price_id, billing_type, billing_period
                 FROM provider_entitlement_mappings
                 WHERE realm_id = $1
                   AND external_product_id = $2
                   AND external_price_id IS NULL",
                )
                .bind(realm_id)
                .bind(external_product_id)
                .fetch_one(&ctx.app_state.pool)
                .await
                .expect("mapping row must exist")
            };
        row
    }

    #[test_context(SyncTestContext)]
    #[tokio::test]
    async fn test_sync_creem_product_with_price_fields_lands_single_real_price_row(
        ctx: &mut SyncTestContext,
    ) {
        let realm_id = ctx._realm_id.clone();
        crate::tests::helpers::points_helpers::ensure_test_bucket_for_realm(
            &ctx.app_state.pool,
            &realm_id,
        )
        .await;

        let (_token, user_id) =
            crate::tests::helpers::billing_helpers::setup_billing_admin_session_with_user(
                ctx,
                "sync-creem-full@test.com",
            )
            .await;
        let identity: Identity = create_test_identity(user_id, &realm_id);

        let product = ProviderProduct {
            external_product_id: "creem_prod_full".to_string(),
            name: "Creem Pro".to_string(),
            description: Some("Creem monthly".to_string()),
            product_metadata: None,
            prices: vec![ProviderPrice {
                external_price_id: None,
                price: Some(1999),
                currency: Some("usd".to_string()),
                billing_type: Some("recurring".to_string()),
                billing_period: Some("every-month".to_string()),
                price_metadata: None,
            }],
        };

        let service = build_sync_service(ctx, vec![product]).await;
        let result = service
            .sync_provider_products(identity, &realm_id, "creem")
            .await
            .expect("sync must complete");

        assert_eq!(result.sync_status, SyncStatus::Completed);
        assert_eq!(result.products_synced, 1);
        assert_eq!(result.prices_synced, 1);

        assert_eq!(
            count_mappings_for_product(ctx, &realm_id, "creem_prod_full").await,
            1,
            "expected exactly one mapping row for the Creem product"
        );

        let (ext_price_id, billing_type, billing_period) =
            fetch_mapping_columns(ctx, &realm_id, "creem_prod_full", None).await;
        assert!(
            ext_price_id.is_none(),
            "external_price_id must be NULL for a Creem (product-level) price row"
        );
        assert_eq!(
            billing_type.as_deref(),
            Some("recurring"),
            "billing_type must be parsed and stored as the BillingType text value"
        );
        assert_eq!(
            billing_period.as_deref(),
            Some("every-month"),
            "billing_period must propagate verbatim"
        );

        let info = fetch_single_product_info(ctx, &realm_id, "creem_prod_full", None).await;
        assert_eq!(info["price"], 1999);
        assert_eq!(info["currency"], "usd");
        assert_eq!(info["billing_type"], "recurring");
        assert_eq!(info["billing_period"], "every-month");
    }

    #[test_context(SyncTestContext)]
    #[tokio::test]
    async fn test_sync_creem_product_without_price_fields_falls_back_to_null_price_row(
        ctx: &mut SyncTestContext,
    ) {
        let realm_id = ctx._realm_id.clone();
        crate::tests::helpers::points_helpers::ensure_test_bucket_for_realm(
            &ctx.app_state.pool,
            &realm_id,
        )
        .await;

        let (_token, user_id) =
            crate::tests::helpers::billing_helpers::setup_billing_admin_session_with_user(
                ctx,
                "sync-creem-empty@test.com",
            )
            .await;
        let identity: Identity = create_test_identity(user_id, &realm_id);

        let product = ProviderProduct {
            external_product_id: "creem_prod_empty".to_string(),
            name: "Creem Legacy".to_string(),
            description: None,
            product_metadata: None,
            prices: vec![],
        };

        let service = build_sync_service(ctx, vec![product]).await;
        let result = service
            .sync_provider_products(identity, &realm_id, "creem")
            .await
            .expect("sync must complete");

        assert_eq!(result.sync_status, SyncStatus::Completed);
        assert_eq!(result.products_synced, 1);
        assert_eq!(result.prices_synced, 1);

        assert_eq!(
            count_mappings_for_product(ctx, &realm_id, "creem_prod_empty").await,
            1,
            "expected exactly one NULL-price mapping row"
        );

        let (ext_price_id, billing_type, billing_period) =
            fetch_mapping_columns(ctx, &realm_id, "creem_prod_empty", None).await;
        assert!(ext_price_id.is_none(), "external_price_id must be NULL");
        assert!(billing_type.is_none(), "billing_type must be NULL");
        assert!(billing_period.is_none(), "billing_period must be NULL");

        let info = fetch_single_product_info(ctx, &realm_id, "creem_prod_empty", None).await;
        assert!(info["price"].is_null(), "price must be null in JSONB");
        assert!(
            info["billing_period"].is_null(),
            "billing_period must be null in JSONB"
        );
    }

    #[test_context(SyncTestContext)]
    #[tokio::test]
    async fn test_sync_creem_does_not_create_duplicate_rows_on_resync(ctx: &mut SyncTestContext) {
        let realm_id = ctx._realm_id.clone();
        crate::tests::helpers::points_helpers::ensure_test_bucket_for_realm(
            &ctx.app_state.pool,
            &realm_id,
        )
        .await;

        let (_token, user_id) =
            crate::tests::helpers::billing_helpers::setup_billing_admin_session_with_user(
                ctx,
                "sync-creem-resync@test.com",
            )
            .await;

        let make_product = || ProviderProduct {
            external_product_id: "creem_prod_full".to_string(),
            name: "Creem Pro".to_string(),
            description: Some("Creem monthly".to_string()),
            product_metadata: None,
            prices: vec![ProviderPrice {
                external_price_id: None,
                price: Some(1999),
                currency: Some("usd".to_string()),
                billing_type: Some("recurring".to_string()),
                billing_period: Some("every-month".to_string()),
                price_metadata: None,
            }],
        };

        let service = build_sync_service(ctx, vec![make_product()]).await;
        let identity: Identity = create_test_identity(user_id, &realm_id);
        service
            .sync_provider_products(identity, &realm_id, "creem")
            .await
            .expect("first sync must complete");
        assert_eq!(
            count_mappings_for_product(ctx, &realm_id, "creem_prod_full").await,
            1,
            "first sync must land exactly one row"
        );

        let service_v2 = build_sync_service(ctx, vec![make_product()]).await;
        let identity2: Identity = create_test_identity(user_id, &realm_id);
        let result = service_v2
            .sync_provider_products(identity2, &realm_id, "creem")
            .await
            .expect("second sync must complete");
        assert_eq!(result.sync_status, SyncStatus::Completed);

        assert_eq!(
            count_mappings_for_product(ctx, &realm_id, "creem_prod_full").await,
            1,
            "re-sync must not create a duplicate row (NULLS NOT DISTINCT dedup)"
        );
    }

    // PRD §4.1: sync must not clobber Herald-managed billing_type to NULL — a NULLed
    // value makes every later purchase fail with "has no billing_type set".
    #[test_context(SyncTestContext)]
    #[tokio::test]
    async fn test_sync_creem_resync_preserves_configured_billing_type(ctx: &mut SyncTestContext) {
        let realm_id = ctx._realm_id.clone();
        crate::tests::helpers::points_helpers::ensure_test_bucket_for_realm(
            &ctx.app_state.pool,
            &realm_id,
        )
        .await;

        let (_token, user_id) =
            crate::tests::helpers::billing_helpers::setup_billing_admin_session_with_user(
                ctx,
                "sync-creem-bt-preserve@test.com",
            )
            .await;

        let make_product = |id: &str| ProviderProduct {
            external_product_id: id.to_string(),
            name: format!("Creem {id}"),
            description: None,
            product_metadata: None,
            prices: vec![ProviderPrice {
                external_price_id: None,
                price: Some(1999),
                currency: Some("usd".to_string()),
                billing_type: Some("recurring".to_string()),
                billing_period: Some("every-month".to_string()),
                price_metadata: None,
            }],
        };
        let service = build_sync_service(
            ctx,
            vec![
                make_product("creem_prod_bt_nullprice"),
                make_product("creem_prod_bt_unknown"),
            ],
        )
        .await;
        let identity: Identity = create_test_identity(user_id, &realm_id);
        service
            .sync_provider_products(identity, &realm_id, "creem")
            .await
            .expect("first sync must complete");
        for pid in ["creem_prod_bt_nullprice", "creem_prod_bt_unknown"] {
            let (_, billing_type, _) = fetch_mapping_columns(ctx, &realm_id, pid, None).await;
            assert_eq!(
                billing_type.as_deref(),
                Some("recurring"),
                "{pid}: first sync must land billing_type = recurring"
            );
        }

        let mut null_price = make_product("creem_prod_bt_nullprice");
        null_price.prices.clear();
        let mut unknown_form = make_product("creem_prod_bt_unknown");
        unknown_form.prices[0].billing_type = Some("lifetime".to_string());
        unknown_form.prices[0].billing_period = None;
        let service_v2 = build_sync_service(ctx, vec![null_price, unknown_form]).await;
        let identity2: Identity = create_test_identity(user_id, &realm_id);
        let result = service_v2
            .sync_provider_products(identity2, &realm_id, "creem")
            .await
            .expect("re-sync must complete");
        assert_eq!(result.sync_status, SyncStatus::Completed);

        let (_, bt_nullprice, _) =
            fetch_mapping_columns(ctx, &realm_id, "creem_prod_bt_nullprice", None).await;
        assert_eq!(
            bt_nullprice.as_deref(),
            Some("recurring"),
            "a NULL_PRICE re-sync must preserve the stored billing_type"
        );
        let (_, bt_unknown, _) =
            fetch_mapping_columns(ctx, &realm_id, "creem_prod_bt_unknown", None).await;
        assert_eq!(
            bt_unknown.as_deref(),
            Some("recurring"),
            "an unparseable provider word form must preserve the stored billing_type"
        );
    }

    // US-BL-SYNC-004 — real HTTP batch PUT: batch updates must not write billing_period
    // (provider-sync-owned; regression guard for the checkout reader).

    fn batch_auth_request(
        method: &str,
        uri: String,
        token: &str,
        body: Option<axum::body::Body>,
    ) -> axum::http::Request<axum::body::Body> {
        use axum::http::{Request, header};
        let mut builder = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::AUTHORIZATION, format!("Bearer {}", token));
        if let Some(b) = body {
            builder = builder.header("Content-Type", "application/json");
            builder.body(b).unwrap()
        } else {
            builder.body(axum::body::Body::empty()).unwrap()
        }
    }

    #[test_context(SyncTestContext)]
    #[tokio::test]
    async fn test_batch_update_preserves_synced_billing_period(ctx: &mut SyncTestContext) {
        use tower::ServiceExt;

        let realm_id = ctx._realm_id.clone();
        let token = crate::tests::helpers::billing_helpers::setup_billing_admin_session(
            ctx,
            "sync-batch-bp-preserve@test.com",
        )
        .await;

        let mapping_id =
            crate::tests::helpers::billing_helpers::setup_test_entitlement_mapping_full(
                ctx,
                &realm_id,
                "stripe",
                "prod_bp_1",
                Some("price_bp_1"),
                "initial-key",
                Some("recurring"),
                Some("every-month"),
                Some(100),
                None,
                None,
                true,
                None,
                true,
                None,
            )
            .await;

        let (.., seeded_bp) =
            fetch_mapping_columns(ctx, &realm_id, "prod_bp_1", Some("price_bp_1")).await;
        assert_eq!(
            seeded_bp.as_deref(),
            Some("every-month"),
            "seeded billing_period must be the synced value before the batch update"
        );

        let payload = serde_json::json!({
            "paymentProvider": "stripe",
            "externalProductId": "prod_bp_1",
            "updates": [{
                "mappingId": mapping_id,
                "entitlementKey": "updated-key",
                "pointsPerPeriod": 200,
                "enabled": true
            }]
        });

        let app = ctx.create_unified_test_router();
        let response = app
            .clone()
            .oneshot(batch_auth_request(
                "PUT",
                "/api/bill/entitlement-mappings/batch".to_string(),
                &token,
                Some(axum::body::Body::from(payload.to_string())),
            ))
            .await
            .unwrap();

        assert_eq!(
            response.status(),
            axum::http::StatusCode::CREATED,
            "batch update must succeed"
        );

        let (.., billing_period) =
            fetch_mapping_columns(ctx, &realm_id, "prod_bp_1", Some("price_bp_1")).await;
        assert_eq!(
            billing_period.as_deref(),
            Some("every-month"),
            "billing_period must be UNCHANGED after a batch update that does not target it"
        );
    }

    #[test_context(SyncTestContext)]
    #[tokio::test]
    async fn test_batch_update_with_billing_period_in_payload_still_preserves_synced_value(
        ctx: &mut SyncTestContext,
    ) {
        use tower::ServiceExt;

        let realm_id = ctx._realm_id.clone();
        let token = crate::tests::helpers::billing_helpers::setup_billing_admin_session(
            ctx,
            "sync-batch-bp-ignored@test.com",
        )
        .await;

        let mapping_id =
            crate::tests::helpers::billing_helpers::setup_test_entitlement_mapping_full(
                ctx,
                &realm_id,
                "stripe",
                "prod_bp_2",
                Some("price_bp_2"),
                "initial-key",
                Some("recurring"),
                Some("every-month"),
                Some(100),
                None,
                None,
                true,
                None,
                true,
                None,
            )
            .await;

        let payload = serde_json::json!({
            "paymentProvider": "stripe",
            "externalProductId": "prod_bp_2",
            "updates": [{
                "mappingId": mapping_id,
                "entitlementKey": "updated-key-2",
                "billingPeriod": "every-year",
                "pointsPerPeriod": 300,
                "enabled": true
            }]
        });

        let app = ctx.create_unified_test_router();
        let response = app
            .clone()
            .oneshot(batch_auth_request(
                "PUT",
                "/api/bill/entitlement-mappings/batch".to_string(),
                &token,
                Some(axum::body::Body::from(payload.to_string())),
            ))
            .await
            .unwrap();

        assert_eq!(
            response.status(),
            axum::http::StatusCode::CREATED,
            "batch update must succeed even with the deprecated billing_period field present"
        );

        let (.., billing_period) =
            fetch_mapping_columns(ctx, &realm_id, "prod_bp_2", Some("price_bp_2")).await;
        assert_eq!(
            billing_period.as_deref(),
            Some("every-month"),
            "billing_period must remain the synced value even when the payload tries to change it"
        );
    }
}
