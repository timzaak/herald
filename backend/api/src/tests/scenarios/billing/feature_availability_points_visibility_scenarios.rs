// Feature-Availability Points Visibility (wallet-existence rule) Scenarios
//
// User-side points visibility follows the CALLER'S wallet existence, not the
// realm's entitlement-mapping capability: a backend-created wallet row is the
// proof the realm's points flow has reached this user (registration rule,
// purchase fulfillment, subscription or manual grant — every path creates the
// wallet lazily inside the same transaction, so absence means "points never
// reached this user").
//
// Covers:
//   - Same realm, two users: the wallet holder reports pointsVisible=true;
//     the wallet-less user reports pointsVisible=false. (The old
//     `has_enabled_mappings` rule answered identically for both — this test
//     pins the per-user split.)
//   - After an admin grant lands (creating the wallet row), the wallet-less
//     user's flag flips to true — visibility tracks the wallet lifecycle.
//   - purchaseVisible is independent of wallet existence (cold start: the
//     purchase entry must stay reachable so the first purchase can create
//     the wallet); in a realm without one-time mappings it is false.
//

#[cfg(test)]
mod tests {
    use crate::tests::helpers::auth_helpers::create_admin_session_with_user;
    use crate::tests::helpers::credit_bucket_helpers::{
        CreditBucketOpts, admin_grant_to_bucket, create_test_credit_bucket,
    };
    use crate::tests::schema_test_context::SchemaTestContext;
    use axum::{
        body::Body,
        http::{Request, StatusCode},
    };
    use test_context::test_context;
    use tower::ServiceExt;

    use SchemaTestContext as PointsVisibilityTestContext;

    /// GET /api/user/feature-availability as the given token.
    async fn fetch_user_feature_availability(app: &axum::Router, token: &str) -> serde_json::Value {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/user/feature-availability")
                    .header("authorization", format!("Bearer {}", token))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::OK,
            "user feature-availability should return 200"
        );
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    // Test: pointsVisible follows the caller's wallet existence (per-user)
    // Given: user A holds a wallet; user B (same realm) does not
    // When: each calls GET /api/user/feature-availability
    // Then: A: pointsVisible=true, hasWallet=true
    //  And: B: pointsVisible=false, hasWallet=false
    //  And: both report purchaseVisible=false (realm has no one-time packs)
    #[test_context(PointsVisibilityTestContext)]
    #[tokio::test]
    async fn test_points_visibility_follows_wallet_existence_per_user(
        ctx: &mut PointsVisibilityTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let pool = ctx.app_state.pool.clone();
        let realm_id = ctx._realm_id.clone();

        let (token_a, user_a) =
            create_admin_session_with_user(ctx, "fa-points-holder@test.com", 1800).await;
        let user_a: uuid::Uuid = user_a.parse().expect("user A id parses");
        let (token_b, _user_b) =
            create_admin_session_with_user(ctx, "fa-points-less@test.com", 1800).await;
        let _ = realm_id;

        // User A gets a wallet (helper ensures a bucket + ledger row).
        crate::tests::scenarios::points::fixtures::create_test_points_wallet(&pool, user_a, 500)
            .await;

        let body_a = fetch_user_feature_availability(&app, &token_a).await;
        let body_b = fetch_user_feature_availability(&app, &token_b).await;

        assert_eq!(
            body_a["user"]["pointsVisible"], true,
            "wallet holder must see the points area"
        );
        assert_eq!(body_a["user"]["hasWallet"], true);
        assert_eq!(
            body_b["user"]["pointsVisible"], false,
            "wallet-less user must NOT see the points area even in the same realm"
        );
        assert_eq!(body_b["user"]["hasWallet"], false);
        assert_eq!(
            body_b["user"]["purchaseVisible"], false,
            "no one-time mappings in this realm ⇒ no purchase entry"
        );
    }

    // Test: an admin grant creates the wallet and flips the visibility flag
    // Given: user B has no wallet (pointsVisible=false)
    // When: an admin grants points into a bucket for B (wallet row created)
    // Then: B's feature-availability flips to pointsVisible=true — visibility
    //       tracks the wallet lifecycle ("backend created it ⇒ visible").
    #[test_context(PointsVisibilityTestContext)]
    #[tokio::test]
    async fn test_grant_creates_wallet_and_flips_visibility(ctx: &mut PointsVisibilityTestContext) {
        let app = ctx.create_unified_test_router();
        let pool = ctx.app_state.pool.clone();
        let realm_id = ctx._realm_id.clone();

        let (token_b, user_b) =
            create_admin_session_with_user(ctx, "fa-points-flip@test.com", 1800).await;
        let user_b: uuid::Uuid = user_b.parse().expect("user B id parses");

        let before = fetch_user_feature_availability(&app, &token_b).await;
        assert_eq!(before["user"]["pointsVisible"], false);

        let bucket = create_test_credit_bucket(
            &pool,
            &realm_id,
            CreditBucketOpts {
                name: Some("FA visibility bucket".into()),
                bucket_key: Some(format!("fa-vis-{}", uuid::Uuid::now_v7())),
                ..Default::default()
            },
        )
        .await;
        admin_grant_to_bucket(ctx, &realm_id, user_b, bucket, 120, None).await;

        let after = fetch_user_feature_availability(&app, &token_b).await;
        assert_eq!(
            after["user"]["pointsVisible"], true,
            "grant created the wallet row ⇒ the points area must become visible"
        );
        assert_eq!(after["user"]["hasWallet"], true);
    }

    // Test: cold start — the purchase entry stays reachable without a wallet
    // Given: the realm has an enabled one-time mapping; the caller holds no
    //        wallet
    // When:  the caller calls GET /api/user/feature-availability
    // Then:  purchaseVisible=true — the first purchase creates the wallet, so
    //        gating the purchase entry on hasWallet would deadlock the cold
    //        start (US-CB-008)
    //  And:  hasWallet=false / pointsVisible=false (the area itself stays hidden)
    #[test_context(PointsVisibilityTestContext)]
    #[tokio::test]
    async fn test_cold_start_purchase_entry_reachable_without_wallet(
        ctx: &mut PointsVisibilityTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let realm_id = ctx._realm_id.clone();

        crate::tests::helpers::async_payment_helpers::create_one_time_mapping(
            ctx,
            &realm_id,
            &format!("fa-cold-start-{}", uuid::Uuid::now_v7()),
            100,
        )
        .await;

        let (token_b, _user_b) =
            create_admin_session_with_user(ctx, "fa-cold-start@test.com", 1800).await;

        let body = fetch_user_feature_availability(&app, &token_b).await;

        assert_eq!(
            body["user"]["purchaseVisible"], true,
            "cold start: the purchase entry must stay reachable without a wallet"
        );
        assert_eq!(body["user"]["hasWallet"], false);
        assert_eq!(
            body["user"]["pointsVisible"], false,
            "no wallet yet ⇒ the points area itself stays hidden"
        );
    }
}
