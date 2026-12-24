// US-PM-004, US-PM-005, US-PM-006, US-PM-002, US-PM-009 — pay_model: buyout
// (one_time + permanent role, Google ack-only), restore-purchase idempotency,
// non-renewing fixed-duration subscriptions, mapping 400 contracts, migration
// 0011 regression, Apple no-local-expiry accepted risk.

#[cfg(test)]
mod tests {
    use crate::tests::helpers::auth_helpers::create_admin_session_with_user;
    use crate::tests::helpers::billing_helpers::setup_billing_admin_session;
    use crate::tests::helpers::iap_mocks::{
        GooglePlayMockServer, build_service_account_json, fresh_rsa_pem, insert_google_realm_config,
    };
    use crate::tests::helpers::points_helpers::{
        ensure_test_bucket_for_realm, get_points_wallet_by_user,
    };
    use crate::tests::schema_test_context::SchemaTestContext;
    use axum::{
        body::{Body, to_bytes},
        http::{Request, StatusCode, header},
    };
    use serde_json::{Value, json};
    use sqlx::Row;
    use test_context::test_context;
    use tower::ServiceExt;
    use uuid::Uuid;

    use SchemaTestContext as PayModelContext;

    fn iap_receipt_request(_realm_id: &str, token: &str, body: Value) -> Request<Body> {
        Request::builder()
            .method("POST")
            .uri("/api/bill/purchase/iap/receipt".to_string())
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header("Content-Type", "application/json")
            .body(Body::from(json!(body).to_string()))
            .unwrap()
    }

    fn mapping_request(method: &str, _realm_id: &str, token: &str, body: Value) -> Request<Body> {
        Request::builder()
            .method(method)
            .uri("/api/bill/entitlement-mappings".to_string())
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header("Content-Type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    }

    async fn body_json(response: axum::response::Response) -> Value {
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    }

    async fn insert_mapping(
        ctx: &PayModelContext,
        realm_id: &str,
        provider: &str,
        external_product_id: &str,
        billing_type: &str,
        entitlement_key: &str,
        _points_per_period: Option<i64>,
        granted_role_ids: Option<&[Uuid]>,
        service_duration_days: Option<i64>,
    ) -> Uuid {
        let mapping_id = Uuid::now_v7();
        // `granted_role_ids` is UUID[] NOT NULL DEFAULT '{}' (migration 0006);
        // an explicit NULL bind violates NOT NULL, so map `None` to an empty
        // array to let the column default semantics apply.
        let empty_roles: &[Uuid] = &[];
        let roles: &[Uuid] = granted_role_ids.unwrap_or(empty_roles);
        sqlx::query(
            "INSERT INTO provider_entitlement_mappings
                (id, realm_id, payment_provider, external_product_id, entitlement_key,
                 billing_type, enabled, granted_role_ids, service_duration_days,
                 created_at, updated_at)
             VALUES ($1, $2, $3, $4, $5, $6, true, $7, $8, NOW(), NOW())",
        )
        .bind(mapping_id)
        .bind(realm_id)
        .bind(provider)
        .bind(external_product_id)
        .bind(entitlement_key)
        .bind(billing_type)
        .bind(roles)
        .bind(service_duration_days)
        .execute(&ctx.app_state.pool)
        .await
        .expect("insert mapping");
        mapping_id
    }

    async fn wire_google_realm(
        ctx: &PayModelContext,
        realm_id: &str,
        google_mock: &GooglePlayMockServer,
    ) {
        let rsa_pem = fresh_rsa_pem();
        let sa_json = build_service_account_json(
            "svc@herald-test.iam.gserviceaccount.com",
            std::str::from_utf8(&rsa_pem).unwrap(),
        );
        insert_google_realm_config(
            &ctx.app_state.pool,
            realm_id,
            "com.herald.app",
            &sa_json,
            Some(&google_mock.base_url()),
        )
        .await;
    }

    async fn count_payment_roles_by_source_id(
        ctx: &PayModelContext,
        user_id: Uuid,
        source_id: &str,
    ) -> i64 {
        sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM user_roles
             WHERE user_id = $1 AND source = 'payment' AND source_id = $2",
        )
        .bind(user_id)
        .bind(source_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap()
    }

    async fn count_payment_events(
        ctx: &PayModelContext,
        provider: &str,
        external_event_id: &str,
    ) -> i64 {
        sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM payment_event
             WHERE payment_provider = $1 AND external_event_id = $2",
        )
        .bind(provider)
        .bind(external_event_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap()
    }

    // 1. Buyout IAP → permanent role (DEC-pay_model-001)

    // US-PM-004 — buyout (one_time + role, no points) routes through acknowledge_product
    // (not consume) and grants a permanent role.
    #[test_context(PayModelContext)]
    #[tokio::test]
    async fn test_pay_model_buyout_iap_grants_permanent_role(ctx: &mut PayModelContext) {
        let realm_id = ctx._realm_id.clone();
        let (token, user_id_str) =
            create_admin_session_with_user(ctx, "pm-buyout-grant@test.com", 1800).await;
        let user_id = Uuid::parse_str(&user_id_str).expect("user id parses");

        let role_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO roles (id, name, realm_id, client_id, is_builtin)
             VALUES ($1, $2, $3, $4, false)",
        )
        .bind(role_id)
        .bind("pm-buyout-role")
        .bind(&realm_id)
        .bind(&ctx._client_id)
        .execute(&ctx.app_state.pool)
        .await
        .expect("create buyout role");

        let mapping_id = insert_mapping(
            ctx,
            &realm_id,
            "google",
            "hero_unlock",
            "one_time",
            "hero",
            None,
            Some(&[role_id]),
            None,
        )
        .await;

        let google_mock = GooglePlayMockServer::start().await;
        google_mock.mount_token_stub().await;
        let purchase_token = "gplay-buyout-1";
        google_mock
            .mount_product_get_success(
                "com.herald.app",
                "hero_unlock",
                purchase_token,
                &user_id_str,
            )
            .await;
        google_mock
            .mount_product_acknowledge_success("com.herald.app", "hero_unlock", purchase_token)
            .await;
        wire_google_realm(ctx, &realm_id, &google_mock).await;

        let app = ctx.create_unified_test_router();
        let response = app
            .oneshot(iap_receipt_request(
                &realm_id,
                &token,
                json!({
                    "provider": "google",
                    "receipt": purchase_token,
                    "productId": "hero_unlock",
                    "targetType": "entitlement_mapping",
                    "targetId": mapping_id,
                    "productType": "one_time",
                }),
            ))
            .await
            .unwrap();

        let status = response.status();
        let body = body_json(response).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "buyout IAP receipt must succeed, body={body}"
        );
        assert_eq!(body["status"], "succeeded");
        assert_eq!(body["billingType"], "one_time");

        let attempt_id: Uuid = sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM payment_attempts
             WHERE realm_id = $1 AND payment_provider = 'google'
             ORDER BY created_at DESC LIMIT 1",
        )
        .bind(&realm_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .expect("a google payment_attempt must exist after fulfillment");

        assert_eq!(
            count_payment_roles_by_source_id(ctx, user_id, &attempt_id.to_string()).await,
            1,
            "buyout fulfillment must grant exactly 1 permanent payment-source role"
        );

        let row = sqlx::query(
            "SELECT expires_at FROM user_roles
             WHERE user_id = $1 AND source = 'payment' AND source_id = $2",
        )
        .bind(user_id)
        .bind(attempt_id.to_string())
        .fetch_one(&ctx.app_state.pool)
        .await
        .expect("role row must exist");
        let expires_at: Option<chrono::DateTime<chrono::Utc>> = row.get("expires_at");
        assert!(
            expires_at.is_none(),
            "buyout role grant must be permanent (expires_at NULL), got {expires_at:?}"
        );
    }

    #[test_context(PayModelContext)]
    #[tokio::test]
    async fn test_pay_model_buyout_google_uses_acknowledge_not_consume(ctx: &mut PayModelContext) {
        let realm_id = ctx._realm_id.clone();
        let (token, user_id_str) =
            create_admin_session_with_user(ctx, "pm-buyout-ack@test.com", 1800).await;

        let role_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO roles (id, name, realm_id, client_id, is_builtin)
             VALUES ($1, $2, $3, $4, false)",
        )
        .bind(role_id)
        .bind("pm-ack-role")
        .bind(&realm_id)
        .bind(&ctx._client_id)
        .execute(&ctx.app_state.pool)
        .await
        .expect("create role");

        let mapping_id = insert_mapping(
            ctx,
            &realm_id,
            "google",
            "level_pack_1",
            "one_time",
            "levelpack",
            None,
            Some(&[role_id]),
            None,
        )
        .await;

        let google_mock = GooglePlayMockServer::start().await;
        google_mock.mount_token_stub().await;
        let purchase_token = "gplay-ack-1";
        google_mock
            .mount_product_get_success(
                "com.herald.app",
                "level_pack_1",
                purchase_token,
                &user_id_str,
            )
            .await;
        google_mock
            .mount_product_acknowledge_success("com.herald.app", "level_pack_1", purchase_token)
            .await;
        wire_google_realm(ctx, &realm_id, &google_mock).await;

        let app = ctx.create_unified_test_router();
        let response = app
            .oneshot(iap_receipt_request(
                &realm_id,
                &token,
                json!({
                    "provider": "google",
                    "receipt": purchase_token,
                    "productId": "level_pack_1",
                    "targetType": "entitlement_mapping",
                    "targetId": mapping_id,
                    "productType": "one_time",
                }),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        let requests = google_mock
            .server
            .received_requests()
            .await
            .unwrap_or_default();
        let ack_seen = requests
            .iter()
            .any(|r| r.method == "POST" && r.url.path().ends_with(":acknowledge"));
        let consume_seen = requests
            .iter()
            .any(|r| r.method == "POST" && r.url.path().ends_with(":consume"));
        assert!(
            ack_seen,
            "buyout (non-consumable) fulfillment must call products.acknowledge"
        );
        assert!(
            !consume_seen,
            "buyout (non-consumable) fulfillment must NOT call products.consume (would break restore purchase)"
        );
    }

    // US-PM-004 — buyout bundle (one_time + points + role) must be ACKNOWLEDGED, not
    // consumed: consuming would erase the Google purchase record, break restore
    // purchases, and leave re-purchase rejected by Herald's own M3 dedup.
    #[test_context(PayModelContext)]
    #[tokio::test]
    async fn test_pay_model_buyout_bundle_points_plus_role_acknowledged_not_consumed(
        ctx: &mut PayModelContext,
    ) {
        let realm_id = ctx._realm_id.clone();
        let (token, user_id_str) =
            create_admin_session_with_user(ctx, "pm-bundle-ack@test.com", 1800).await;
        let user_id = Uuid::parse_str(&user_id_str).expect("user id parses");

        let role_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO roles (id, name, realm_id, client_id, is_builtin)
             VALUES ($1, $2, $3, $4, false)",
        )
        .bind(role_id)
        .bind("pm-bundle-role")
        .bind(&realm_id)
        .bind(&ctx._client_id)
        .execute(&ctx.app_state.pool)
        .await
        .expect("create role");

        let mapping_id = insert_mapping(
            ctx,
            &realm_id,
            "google",
            "founder_pack",
            "one_time",
            "founder",
            None,
            Some(&[role_id]),
            None,
        )
        .await;

        // Enabled topup rule > 0: without the granted_role_ids guard in the
        // consumable-points-pack classification this bundle would (wrongly)
        // be routed to products.consume.
        let bucket_id = ensure_test_bucket_for_realm(&ctx.app_state.pool, &realm_id).await;
        let rule_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO points_distribution_rules
                (id, realm_id, owner_type, entitlement_mapping_id, bucket_id,
                 trigger_sources, grant_mode, points_amount, validity_days,
                 enabled, display_order)
             VALUES ($1, $2, 'entitlement_mapping', $3, $4, $5, 'fixed', 100, 0, true, 0)",
        )
        .bind(rule_id)
        .bind(&realm_id)
        .bind(mapping_id)
        .bind(bucket_id)
        .bind(&["topup"][..])
        .execute(&ctx.app_state.pool)
        .await
        .expect("seed topup rule for buyout bundle");

        let google_mock = GooglePlayMockServer::start().await;
        google_mock.mount_token_stub().await;
        let purchase_token = "gplay-bundle-1";
        google_mock
            .mount_product_get_success(
                "com.herald.app",
                "founder_pack",
                purchase_token,
                &user_id_str,
            )
            .await;
        google_mock
            .mount_product_acknowledge_success("com.herald.app", "founder_pack", purchase_token)
            .await;
        wire_google_realm(ctx, &realm_id, &google_mock).await;

        let app = ctx.create_unified_test_router();
        let response = app
            .oneshot(iap_receipt_request(
                &realm_id,
                &token,
                json!({
                    "provider": "google",
                    "receipt": purchase_token,
                    "productId": "founder_pack",
                    "targetType": "entitlement_mapping",
                    "targetId": mapping_id,
                    "productType": "one_time",
                }),
            ))
            .await
            .unwrap();

        let status = response.status();
        let body = body_json(response).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "buyout bundle receipt must succeed, body={body}"
        );
        assert_eq!(body["status"], "succeeded");

        let requests = google_mock
            .server
            .received_requests()
            .await
            .unwrap_or_default();
        let ack_seen = requests
            .iter()
            .any(|r| r.method == "POST" && r.url.path().ends_with(":acknowledge"));
        let consume_seen = requests
            .iter()
            .any(|r| r.method == "POST" && r.url.path().ends_with(":consume"));
        assert!(
            ack_seen,
            "buyout bundle (points + role) fulfillment must call products.acknowledge"
        );
        assert!(
            !consume_seen,
            "buyout bundle (points + role) must NOT be consumed: Google would drop the purchase record, break restore purchases, and Herald's one-per-person dedup would then reject the re-purchase"
        );

        let attempt_id: Uuid = sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM payment_attempts
             WHERE realm_id = $1 AND payment_provider = 'google'
             ORDER BY created_at DESC LIMIT 1",
        )
        .bind(&realm_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .expect("a google payment_attempt must exist after fulfillment");
        assert_eq!(
            count_payment_roles_by_source_id(ctx, user_id, &attempt_id.to_string()).await,
            1,
            "buyout bundle fulfillment must grant exactly 1 permanent payment-source role"
        );

        let wallet = get_points_wallet_by_user(ctx, user_id).await;
        let (_, _, topup_balance, _) =
            wallet.expect("buyout bundle buyer must have a points wallet");
        assert_eq!(
            topup_balance, 100,
            "buyout bundle fulfillment must still issue the mapped topup points"
        );
    }

    // 2. Restore purchase idempotent re-grant (US-PM-005)

    // US-PM-005 — restore purchase: same purchaseToken short-circuits on the existing
    // payment_event; exactly one event and one payment-source grant.
    #[test_context(PayModelContext)]
    #[tokio::test]
    async fn test_pay_model_restore_purchase_idempotent_regrant(ctx: &mut PayModelContext) {
        let realm_id = ctx._realm_id.clone();
        let (token, user_id_str) =
            create_admin_session_with_user(ctx, "pm-restore-idem@test.com", 1800).await;

        let role_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO roles (id, name, realm_id, client_id, is_builtin)
             VALUES ($1, $2, $3, $4, false)",
        )
        .bind(role_id)
        .bind("pm-restore-role")
        .bind(&realm_id)
        .bind(&ctx._client_id)
        .execute(&ctx.app_state.pool)
        .await
        .expect("create role");

        let mapping_id = insert_mapping(
            ctx,
            &realm_id,
            "google",
            "skin_pack",
            "one_time",
            "skins",
            None,
            Some(&[role_id]),
            None,
        )
        .await;

        let google_mock = GooglePlayMockServer::start().await;
        google_mock.mount_token_stub().await;
        let purchase_token = "gplay-restore-1";
        google_mock
            .mount_product_get_success("com.herald.app", "skin_pack", purchase_token, &user_id_str)
            .await;
        google_mock
            .mount_product_acknowledge_success("com.herald.app", "skin_pack", purchase_token)
            .await;
        wire_google_realm(ctx, &realm_id, &google_mock).await;

        let body_req = json!({
            "provider": "google",
            "receipt": purchase_token,
            "productId": "skin_pack",
            "targetType": "entitlement_mapping",
            "targetId": mapping_id,
            "productType": "one_time",
        });

        let app = ctx.create_unified_test_router();
        let r1 = app
            .clone()
            .oneshot(iap_receipt_request(&realm_id, &token, body_req.clone()))
            .await
            .unwrap();
        assert_eq!(r1.status(), StatusCode::OK);
        assert_eq!(body_json(r1).await["status"], "succeeded");

        let r2 = app
            .oneshot(iap_receipt_request(&realm_id, &token, body_req))
            .await
            .unwrap();
        assert_eq!(r2.status(), StatusCode::OK);
        assert_eq!(body_json(r2).await["status"], "succeeded");

        assert_eq!(
            count_payment_events(ctx, "google", purchase_token).await,
            1,
            "restore purchase must not create a second payment_event"
        );
    }

    // 3. Non-renewing → fixed-duration subscription (DEC-pay_model-002)

    // US-PM-006 — non_renewing creates an Active subscription with
    // current_period_end = now + service_duration_days, cancel_at = period end,
    // acknowledged via subscriptions.acknowledge.
    #[test_context(PayModelContext)]
    #[tokio::test]
    async fn test_pay_model_non_renewing_creates_fixed_duration_subscription(
        ctx: &mut PayModelContext,
    ) {
        let realm_id = ctx._realm_id.clone();
        let (token, user_id_str) =
            create_admin_session_with_user(ctx, "pm-nr-fixed@test.com", 1800).await;

        let mapping_id = insert_mapping(
            ctx,
            &realm_id,
            "google",
            "season_pass",
            "non_renewing",
            "season",
            None,
            None,
            Some(30), // 30-day service period
        )
        .await;

        let google_mock = GooglePlayMockServer::start().await;
        google_mock.mount_token_stub().await;
        let purchase_token = "gplay-nr-fixed-1";
        google_mock
            .mount_subscription_get_success(
                "com.herald.app",
                purchase_token,
                "season_pass",
                &user_id_str,
            )
            .await;
        google_mock
            .mount_subscription_acknowledge_success("com.herald.app", purchase_token)
            .await;
        wire_google_realm(ctx, &realm_id, &google_mock).await;

        let before = chrono::Utc::now();
        let app = ctx.create_unified_test_router();
        let response = app
            .oneshot(iap_receipt_request(
                &realm_id,
                &token,
                json!({
                    "provider": "google",
                    "receipt": purchase_token,
                    "productId": "season_pass",
                    "targetType": "entitlement_mapping",
                    "targetId": mapping_id,
                    "productType": "non_renewing",
                }),
            ))
            .await
            .unwrap();

        let status = response.status();
        let body = body_json(response).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "non-renewing receipt must succeed, body={body}"
        );
        assert_eq!(body["status"], "succeeded");
        assert_eq!(body["billingType"], "non_renewing");

        let row = sqlx::query(
            "SELECT status, billing_type, current_period_end, cancel_at,
                    cancel_at_period_end
             FROM subscription
             WHERE realm_id = $1 AND payment_provider = 'google'
               AND entitlement_key = 'season'
             ORDER BY created_at DESC LIMIT 1",
        )
        .bind(&realm_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .expect("non-renewing subscription must be created");

        let sub_status: String = row.get("status");
        let billing_type: String = row.get("billing_type");
        let current_period_end: Option<chrono::DateTime<chrono::Utc>> =
            row.get("current_period_end");
        let cancel_at: Option<chrono::DateTime<chrono::Utc>> = row.get("cancel_at");
        let cancel_at_period_end: bool = row.get("cancel_at_period_end");

        assert_eq!(
            sub_status.to_lowercase(),
            "active",
            "non-renewing subscription must be Active"
        );
        assert_eq!(
            billing_type, "non_renewing",
            "subscription.billing_type snapshot must be non_renewing (DEC-pay_model-007)"
        );
        let period_end = current_period_end.expect("current_period_end must be set");
        let min_end = before + chrono::Duration::days(29);
        let max_end = before + chrono::Duration::days(31);
        assert!(
            period_end >= min_end && period_end <= max_end,
            "current_period_end must be ~now+30d ({min_end}..{max_end}), got {period_end}"
        );
        assert_eq!(
            cancel_at,
            Some(period_end),
            "cancel_at must equal current_period_end (expresses 'does not renew')"
        );
        assert!(
            !cancel_at_period_end,
            "cancel_at_period_end must be false for non-renewing"
        );

        let requests = google_mock
            .server
            .received_requests()
            .await
            .unwrap_or_default();
        let sub_ack_seen = requests.iter().any(|r| {
            r.method == "POST"
                && r.url.path().contains("/purchases/subscriptions/tokens/")
                && r.url.path().ends_with(":acknowledge")
        });
        assert!(
            sub_ack_seen,
            "non-renewing fulfillment must call subscriptions.acknowledge"
        );
    }

    // DEC-pay_model-007 — snapshot: billing_type='non_renewing', cancel_at set,
    // cancel_at_period_end=false (read directly by reconciliation/views/api-ext).
    #[test_context(PayModelContext)]
    #[tokio::test]
    async fn test_pay_model_non_renewing_snapshot_billing_type_and_cancel_at(
        ctx: &mut PayModelContext,
    ) {
        let realm_id = ctx._realm_id.clone();
        let (token, user_id_str) =
            create_admin_session_with_user(ctx, "pm-nr-snap@test.com", 1800).await;

        let mapping_id = insert_mapping(
            ctx,
            &realm_id,
            "google",
            "booster_pass",
            "non_renewing",
            "booster",
            None,
            None,
            Some(7),
        )
        .await;

        let google_mock = GooglePlayMockServer::start().await;
        google_mock.mount_token_stub().await;
        let purchase_token = "gplay-nr-snap-1";
        google_mock
            .mount_subscription_get_success(
                "com.herald.app",
                purchase_token,
                "booster_pass",
                &user_id_str,
            )
            .await;
        google_mock
            .mount_subscription_acknowledge_success("com.herald.app", purchase_token)
            .await;
        wire_google_realm(ctx, &realm_id, &google_mock).await;

        let app = ctx.create_unified_test_router();
        let response = app
            .oneshot(iap_receipt_request(
                &realm_id,
                &token,
                json!({
                    "provider": "google",
                    "receipt": purchase_token,
                    "productId": "booster_pass",
                    "targetType": "entitlement_mapping",
                    "targetId": mapping_id,
                    "productType": "non_renewing",
                }),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        let row = sqlx::query(
            "SELECT billing_type, cancel_at, cancel_at_period_end, current_period_end
             FROM subscription
             WHERE realm_id = $1 AND entitlement_key = 'booster'
             ORDER BY created_at DESC LIMIT 1",
        )
        .bind(&realm_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .expect("snapshot row must exist");

        let billing_type: String = row.get("billing_type");
        let cancel_at: Option<chrono::DateTime<chrono::Utc>> = row.get("cancel_at");
        let cancel_at_period_end: bool = row.get("cancel_at_period_end");
        let current_period_end: Option<chrono::DateTime<chrono::Utc>> =
            row.get("current_period_end");

        assert_eq!(billing_type, "non_renewing");
        assert!(cancel_at.is_some(), "cancel_at must be set (not NULL)");
        assert_eq!(
            cancel_at, current_period_end,
            "cancel_at must equal current_period_end"
        );
        assert!(!cancel_at_period_end, "cancel_at_period_end must be false");
    }

    // 4. Mapping 400 contracts (US-PM-002)

    #[test_context(PayModelContext)]
    #[tokio::test]
    async fn test_pay_model_mapping_missing_service_duration_days_returns_400(
        ctx: &mut PayModelContext,
    ) {
        let realm_id = ctx._realm_id.clone();
        let token = setup_billing_admin_session(ctx, "pm-map-400-miss@test.com").await;
        let bucket_id = ensure_test_bucket_for_realm(&ctx.app_state.pool, &realm_id).await;

        let app = ctx.create_unified_test_router();

        for (label, duration) in [("missing", None), ("zero", Some(0)), ("negative", Some(-5))] {
            let mut body = json!({
                "paymentProvider": "google",
                "externalProductId": format!("nr_400_{label}"),
                "entitlementKey": format!("nr-400-{label}"),
                "bucketId": bucket_id,
                "billingType": "non_renewing",
                "enabled": true,
            });
            if let Some(d) = duration {
                body["serviceDurationDays"] = json!(d);
            }
            let response = app
                .clone()
                .oneshot(mapping_request("POST", &realm_id, &token, body))
                .await
                .unwrap();
            assert_eq!(
                response.status(),
                StatusCode::BAD_REQUEST,
                "non_renewing with {label} serviceDurationDays must return 400"
            );
        }
    }

    #[test_context(PayModelContext)]
    #[tokio::test]
    async fn test_pay_model_mapping_non_renewing_with_billing_period_returns_400(
        ctx: &mut PayModelContext,
    ) {
        let realm_id = ctx._realm_id.clone();
        let token = setup_billing_admin_session(ctx, "pm-map-400-mutex@test.com").await;
        let bucket_id = ensure_test_bucket_for_realm(&ctx.app_state.pool, &realm_id).await;

        let app = ctx.create_unified_test_router();
        let body = json!({
            "paymentProvider": "google",
            "externalProductId": "nr_400_mutex",
            "entitlementKey": "nr-400-mutex",
            "bucketId": bucket_id,
            "billingType": "non_renewing",
            "billingPeriod": "monthly",
            "serviceDurationDays": 30,
            "enabled": true,
        });
        let response = app
            .oneshot(mapping_request("POST", &realm_id, &token, body))
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::BAD_REQUEST,
            "non_renewing + billingPeriod must return 400 (billing semantics conflict)"
        );
    }

    // 5. Non-renewing repurchase not blocked (US-PM-006 scenario 3)

    // US-PM-006 s3 — M3 only gates one_time+role; non_renewing always creates a fresh
    // subscription row, even for the same user + product.
    #[test_context(PayModelContext)]
    #[tokio::test]
    async fn test_pay_model_non_renewing_repurchase_not_blocked(ctx: &mut PayModelContext) {
        let realm_id = ctx._realm_id.clone();
        let (token, user_id_str) =
            create_admin_session_with_user(ctx, "pm-nr-rebuy@test.com", 1800).await;

        let mapping_id = insert_mapping(
            ctx,
            &realm_id,
            "google",
            "weekly_pass",
            "non_renewing",
            "weekly",
            None,
            None,
            Some(7),
        )
        .await;

        let google_mock = GooglePlayMockServer::start().await;
        google_mock.mount_token_stub().await;
        google_mock
            .mount_subscription_acknowledge_success("com.herald.app", "gplay-nr-buy-1")
            .await;
        google_mock
            .mount_subscription_acknowledge_success("com.herald.app", "gplay-nr-buy-2")
            .await;
        wire_google_realm(ctx, &realm_id, &google_mock).await;

        let app = ctx.create_unified_test_router();

        for token_n in ["gplay-nr-buy-1", "gplay-nr-buy-2"] {
            google_mock
                .mount_subscription_get_success(
                    "com.herald.app",
                    token_n,
                    "weekly_pass",
                    &user_id_str,
                )
                .await;
            let response = app
                .clone()
                .oneshot(iap_receipt_request(
                    &realm_id,
                    &token,
                    json!({
                        "provider": "google",
                        "receipt": token_n,
                        "productId": "weekly_pass",
                        "targetType": "entitlement_mapping",
                        "targetId": mapping_id,
                        "productType": "non_renewing",
                    }),
                ))
                .await
                .unwrap();
            assert_eq!(
                response.status(),
                StatusCode::OK,
                "non-renewing repurchase ({token_n}) must succeed, not be blocked by M3"
            );
        }

        let sub_count: i64 = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM subscription
             WHERE realm_id = $1 AND entitlement_key = 'weekly'",
        )
        .bind(&realm_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();
        assert_eq!(
            sub_count, 2,
            "two non-renewing purchases must create two distinct subscription rows"
        );
    }

    // 6. Migration 0011 regression (post-migration state, DEC-pay_model-008)

    // Migration 0011 regression: non_renewing + service_duration_days writes succeed
    // (superset CHECK), duration CHECK enforced, subscription.billing_type NOT NULL +
    // CHECK. Rollback intentionally not covered (unidirectional migrations).
    #[test_context(PayModelContext)]
    #[tokio::test]
    async fn test_pay_model_migration_0011_non_renewing_writes_and_legacy_compatible(
        ctx: &mut PayModelContext,
    ) {
        let realm_id = ctx._realm_id.clone();
        let pool = &ctx.app_state.pool;

        // (a) provider_entitlement_mappings: non_renewing + duration writes.
        sqlx::query(
            "INSERT INTO provider_entitlement_mappings
                (id, realm_id, payment_provider, external_product_id, entitlement_key,
                 billing_type, service_duration_days, enabled, created_at, updated_at)
             VALUES ($1, $2, 'google', 'mig_nr_pass', 'mig-nr',
                     'non_renewing', 14, true, NOW(), NOW())",
        )
        .bind(Uuid::now_v7())
        .bind(&realm_id)
        .execute(pool)
        .await
        .expect("non_renewing mapping with service_duration_days must insert after 0011");

        // (b) legacy recurring / one_time remain compatible (superset CHECK).
        for (key, bt) in [("mig-rec", "recurring"), ("mig-ot", "one_time")] {
            sqlx::query(
                "INSERT INTO provider_entitlement_mappings
                    (id, realm_id, payment_provider, external_product_id, entitlement_key,
                     billing_type, enabled, created_at, updated_at)
                 VALUES ($1, $2, 'google', $3, $4, $5, true, NOW(), NOW())",
            )
            .bind(Uuid::now_v7())
            .bind(&realm_id)
            .bind(format!("mig_{bt}"))
            .bind(key)
            .bind(bt)
            .execute(pool)
            .await
            .expect("legacy billing_type must remain compatible after 0011");
        }

        // (c) service_duration_days CHECK: non_renewing without it must fail.
        let bad = sqlx::query(
            "INSERT INTO provider_entitlement_mappings
                (id, realm_id, payment_provider, external_product_id, entitlement_key,
                 billing_type, enabled, created_at, updated_at)
             VALUES ($1, $2, 'google', 'mig_nr_bad', 'mig-nr-bad',
                     'non_renewing', true, NOW(), NOW())",
        )
        .bind(Uuid::now_v7())
        .bind(&realm_id)
        .execute(pool)
        .await;
        assert!(
            bad.is_err(),
            "non_renewing mapping without service_duration_days must violate CHECK (migration 0011)"
        );

        // (d) subscription.billing_type NOT NULL + CHECK recurring/non_renewing.
        let owner = crate::tests::scenarios::points::fixtures::create_test_user(
            pool,
            &realm_id,
            "migration@test.com",
        )
        .await;
        for bt in ["recurring", "non_renewing"] {
            sqlx::query(
                "INSERT INTO subscription
                    (id, realm_id, user_id, external_subscription_id, external_product_id,
                     payment_provider, status, entitlement_key, external_price_id,
                     provider_metadata, synced_at, current_period_start, current_period_end,
                     cancel_at_period_end, cancel_at, created_at, updated_at,
                     billing_type)
                 VALUES ($1, $2, $3, $4, $5,
                         'google', 'active', $6, NULL,
                         NULL, NOW(), NOW(), NOW() + INTERVAL '30 days',
                         false, NULL, NOW(), NOW(), $7)",
            )
            .bind(Uuid::now_v7())
            .bind(&realm_id)
            .bind(owner)
            .bind(format!("mig_sub_{bt}"))
            .bind(format!("mig_prod_{bt}"))
            .bind(format!("mig-{bt}"))
            .bind(bt)
            .execute(pool)
            .await
            .expect("subscription with billing_type={bt} must insert after 0011");
        }

        // (e) subscription.billing_type CHECK rejects one_time (subscription-shape
        //     only) and NULL (NOT NULL).
        let bad_sub = sqlx::query(
            "INSERT INTO subscription
                (id, realm_id, user_id, external_subscription_id, external_product_id,
                 payment_provider, status, entitlement_key, external_price_id,
                 provider_metadata, synced_at, current_period_start, current_period_end,
                 cancel_at_period_end, cancel_at, created_at, updated_at,
                 billing_type)
             VALUES ($1, $2, $3, $4, $5,
                     'google', 'active', 'mig-bad', NULL,
                     NULL, NOW(), NOW(), NOW() + INTERVAL '30 days',
                     false, NULL, NOW(), NOW(), 'one_time')",
        )
        .bind(Uuid::now_v7())
        .bind(&realm_id)
        .bind(owner)
        .bind("mig_sub_bad")
        .bind("mig_prod_bad")
        .execute(pool)
        .await;
        assert!(
            bad_sub.is_err(),
            "subscription.billing_type='one_time' must violate CHECK (subscription-shape only)"
        );
    }

    // 7. Apple non-renewing no-local-expiry fallback (DEC-pay_model-003)

    // US-PM-009 / DEC-pay_model-003 — Apple non-renewing has no server-side expiry event;
    // no local expiry scanner or query-time derivation exists. This pins the negative:
    // nothing locally flips the row to Expired absent a store event.
    #[test_context(PayModelContext)]
    #[tokio::test]
    async fn test_pay_model_apple_non_renewing_no_local_expiry_fallback(ctx: &mut PayModelContext) {
        let realm_id = ctx._realm_id.clone();
        let pool = &ctx.app_state.pool;
        let owner = crate::tests::scenarios::points::fixtures::create_test_user(
            pool,
            &realm_id,
            "apple@test.com",
        )
        .await;

        let sub_id = Uuid::now_v7();
        let past_end = chrono::Utc::now() - chrono::Duration::days(1);
        sqlx::query(
            "INSERT INTO subscription
                (id, realm_id, user_id, external_subscription_id, external_product_id,
                 payment_provider, status, entitlement_key, external_price_id,
                 provider_metadata, synced_at, current_period_start, current_period_end,
                 cancel_at_period_end, cancel_at, created_at, updated_at,
                 billing_type)
             VALUES ($1, $2, $3, $4, $5,
                     'apple', 'active', 'apple-nr', NULL,
                     NULL, NOW(), NOW() - INTERVAL '8 days', $6,
                     false, $6, NOW(), NOW(), 'non_renewing')",
        )
        .bind(sub_id)
        .bind(&realm_id)
        .bind(owner)
        .bind("apple_nr_expired_txn")
        .bind("apple_nr_pass")
        .bind(past_end)
        .execute(pool)
        .await
        .expect("seed apple non-renewing subscription with past period_end");

        let status: String =
            sqlx::query_scalar::<_, String>("SELECT status FROM subscription WHERE id = $1")
                .bind(sub_id)
                .fetch_one(pool)
                .await
                .unwrap();
        assert_eq!(
            status.to_lowercase(),
            "active",
            "Apple non-renewing subscription has NO local expiry fallback (DEC-pay_model-003): \
             absent a store event it stays in its seeded status"
        );
    }
}
