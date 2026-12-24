/// POST /api/device/{realmId}/authorize scenario tests (US-DC-001).
#[cfg(test)]
mod tests {
    use crate::tests::helpers::auth_helpers::{
        create_admin_session_with_user, grant_realm_admin_role,
    };
    use crate::tests::helpers::device_code_helpers::{
        create_client_app_with_device_code_grant, delete_device_code_redis, device_authorize,
        device_confirm, device_token_poll, device_verify, set_device_code_status_redis,
    };
    use crate::tests::helpers::test_setup_helpers::record_test_user_consent;
    use crate::tests::response_json;
    use crate::tests::schema_test_context::SchemaTestContext;
    use serde_json::{Value, json};
    use test_context::test_context;
    use tower::ServiceExt;
    use uuid::Uuid;

    async fn setup_admin_session(ctx: &mut SchemaTestContext, email: &str) -> String {
        let (admin_token, user_id) = create_admin_session_with_user(ctx, email, 1800).await;
        grant_realm_admin_role(ctx, &user_id).await;
        // The fixture admin never passed signup, so record consent to the current agreements here — else the confirm/token consent gates (correctly) block every device authorization.
        let realm_id = ctx._realm_id.clone();
        record_test_user_consent(
            &ctx._app_state.pool,
            Uuid::parse_str(&user_id).expect("valid user id"),
            &realm_id,
        )
        .await;
        admin_token
    }

    // US-DC-001

    #[test_context(SchemaTestContext)]
    #[tokio::test]
    async fn test_scenario_device_authorization_success(ctx: &mut SchemaTestContext) {
        let realm_id = ctx._realm_id.clone();
        let admin_token = setup_admin_session(ctx, "dc-auth-success@test.com").await;

        let create_response = create_client_app_with_device_code_grant(
            ctx,
            &realm_id,
            &admin_token,
            "dc-test-app",
            "DC Test App",
            true,
            true,
        )
        .await;
        assert_eq!(
            create_response.status(),
            201,
            "Client app creation should succeed"
        );

        let response = device_authorize(ctx, &realm_id, "dc-test-app").await;
        assert_eq!(
            response.status(),
            200,
            "Device authorization should succeed"
        );

        let json: Value = response_json(response).await;

        assert!(
            json["device_code"].is_string(),
            "device_code should be a string"
        );
        assert!(
            json["user_code"].is_string(),
            "user_code should be a string"
        );
        assert!(
            json["verification_uri"].is_string(),
            "verification_uri should be a string"
        );
        assert!(
            json["verification_uri_complete"].is_string(),
            "verification_uri_complete should be a string"
        );

        assert_eq!(json["expires_in"], 900, "expires_in should be 900 seconds");
        assert_eq!(json["interval"], 5, "interval should be 5 seconds");

        let user_code = json["user_code"].as_str().unwrap();
        let valid_chars: std::collections::HashSet<char> = "BCDFGHJKMNPQRSTVWXYZ".chars().collect();
        assert_eq!(
            user_code.len(),
            9,
            "user_code should be 9 chars (XXXX-XXXX)"
        );
        assert_eq!(
            user_code.chars().nth(4),
            Some('-'),
            "user_code should have hyphen at position 4"
        );
        for (i, c) in user_code.chars().enumerate() {
            if i == 4 {
                assert_eq!(c, '-', "char at position 4 should be hyphen");
            } else {
                assert!(
                    valid_chars.contains(&c),
                    "char '{}' at position {} should be in valid alphabet",
                    c,
                    i
                );
            }
        }

        let verification_uri = json["verification_uri"].as_str().unwrap();
        assert!(
            verification_uri.contains(&format!("/{}/device", realm_id)),
            "verification_uri should contain /{}/device, got: {}",
            realm_id,
            verification_uri
        );

        let verification_uri_complete = json["verification_uri_complete"].as_str().unwrap();
        assert!(
            verification_uri_complete.contains(&format!("/{}/device/{}", realm_id, user_code)),
            "verification_uri_complete should contain /{}/device/{}, got: {}",
            realm_id,
            user_code,
            verification_uri_complete
        );
    }

    // US-DC-001

    #[test_context(SchemaTestContext)]
    #[tokio::test]
    async fn test_scenario_device_user_code_format(ctx: &mut SchemaTestContext) {
        let realm_id = ctx._realm_id.clone();
        let admin_token = setup_admin_session(ctx, "dc-user-code-format@test.com").await;

        let create_response = create_client_app_with_device_code_grant(
            ctx,
            &realm_id,
            &admin_token,
            "dc-format-app",
            "DC Format App",
            true,
            true,
        )
        .await;
        assert_eq!(create_response.status(), 201);

        let response1 = device_authorize(ctx, &realm_id, "dc-format-app").await;
        assert_eq!(response1.status(), 200);
        let json1: Value = response_json(response1).await;

        let response2 = device_authorize(ctx, &realm_id, "dc-format-app").await;
        assert_eq!(response2.status(), 200);
        let json2: Value = response_json(response2).await;

        let valid_chars: std::collections::HashSet<char> = "BCDFGHJKMNPQRSTVWXYZ".chars().collect();

        for (label, json_val) in [("first", &json1), ("second", &json2)] {
            let user_code = json_val["user_code"].as_str().unwrap();
            assert_eq!(
                user_code.len(),
                9,
                "{} user_code should be 9 chars, got {}",
                label,
                user_code.len()
            );
            assert_eq!(
                user_code.chars().nth(4),
                Some('-'),
                "{} user_code should have hyphen at position 4",
                label
            );
            for (i, c) in user_code.chars().enumerate() {
                if i != 4 {
                    assert!(
                        valid_chars.contains(&c),
                        "{} user_code: invalid char '{}' at position {}",
                        label,
                        c,
                        i
                    );
                }
            }
        }

        let device_code1 = json1["device_code"].as_str().unwrap();
        let device_code2 = json2["device_code"].as_str().unwrap();
        assert_ne!(
            device_code1, device_code2,
            "Two authorization requests should produce different device_code values"
        );
    }

    // US-DC-001

    #[test_context(SchemaTestContext)]
    #[tokio::test]
    async fn test_scenario_device_authorization_client_disabled(ctx: &mut SchemaTestContext) {
        let realm_id = ctx._realm_id.clone();
        let admin_token = setup_admin_session(ctx, "dc-client-disabled@test.com").await;

        let create_response = create_client_app_with_device_code_grant(
            ctx,
            &realm_id,
            &admin_token,
            "dc-disabled-app",
            "DC Disabled App",
            false, // enabled = false
            true,  // device_code_grant_enabled = true
        )
        .await;
        assert_eq!(create_response.status(), 201);

        let response = device_authorize(ctx, &realm_id, "dc-disabled-app").await;
        assert_eq!(
            response.status(),
            403,
            "Disabled client should return 403 Forbidden"
        );

        let json: Value = response_json(response).await;
        assert_eq!(
            json["error"].as_str(),
            Some("client_app_disabled"),
            "error should be 'client_app_disabled', got: {:?}",
            json["error"]
        );
    }

    // US-DC-001

    #[test_context(SchemaTestContext)]
    #[tokio::test]
    async fn test_scenario_device_authorization_invalid_client(ctx: &mut SchemaTestContext) {
        let realm_id = ctx._realm_id.clone();

        let response = device_authorize(ctx, &realm_id, "nonexistent-client-id").await;
        assert_eq!(
            response.status(),
            401,
            "Nonexistent client should return 401 Unauthorized"
        );

        let json: Value = response_json(response).await;
        assert_eq!(
            json["error"].as_str(),
            Some("invalid_client"),
            "error should be 'invalid_client', got: {:?}",
            json["error"]
        );
    }

    /// Token endpoint resolves the device state's user_id to a real account (the token family is user-bound), so seed a real user id.
    async fn seed_device_user(ctx: &SchemaTestContext, realm_id: &str) -> String {
        let user_id = uuid::Uuid::now_v7();
        sqlx::query(
            "INSERT INTO account (id, realm_id, email, password, status)
             VALUES ($1, $2, $3, '$2a$12$dummy_password_hash', 1)",
        )
        .bind(user_id)
        .bind(realm_id)
        .bind(format!("dc-user-{}@test.com", user_id))
        .execute(&ctx._app_state.pool)
        .await
        .expect("failed to seed device user");
        user_id.to_string()
    }

    // US-DC-003

    #[test_context(SchemaTestContext)]
    #[tokio::test]
    async fn test_scenario_device_token_polling_success(ctx: &mut SchemaTestContext) {
        let realm_id = ctx._realm_id.clone();
        let admin_token = setup_admin_session(ctx, "dc-token-success@test.com").await;

        let create_response = create_client_app_with_device_code_grant(
            ctx,
            &realm_id,
            &admin_token,
            "dc-token-success-app",
            "DC Token Success App",
            true,
            true,
        )
        .await;
        assert_eq!(
            create_response.status(),
            201,
            "Client app creation should succeed"
        );

        let auth_response = device_authorize(ctx, &realm_id, "dc-token-success-app").await;
        assert_eq!(
            auth_response.status(),
            200,
            "Device authorization should succeed"
        );

        let auth_json: Value = response_json(auth_response).await;
        let device_code = auth_json["device_code"].as_str().unwrap();

        // Simulate authorization with a real account id + seeded consent — the poll-time consent gate would otherwise refuse to mint the family.
        let device_user = seed_device_user(ctx, &realm_id).await;
        record_test_user_consent(
            &ctx._app_state.pool,
            Uuid::parse_str(&device_user).expect("valid user id"),
            &realm_id,
        )
        .await;
        set_device_code_status_redis(ctx, device_code, "authorized", Some(&device_user)).await;

        let token_response = device_token_poll(ctx, &realm_id, device_code).await;
        assert_eq!(
            token_response.status(),
            200,
            "Token polling should succeed when authorized"
        );

        let token_json: Value = response_json(token_response).await;

        assert!(
            token_json["access_token"].is_string(),
            "access_token should be a string"
        );
        assert!(
            !token_json["access_token"].as_str().unwrap().is_empty(),
            "access_token should not be empty"
        );

        assert_eq!(
            token_json["token_type"].as_str(),
            Some("Bearer"),
            "token_type should be 'Bearer'"
        );

        assert!(
            token_json["expires_in"].is_number(),
            "expires_in should be a number"
        );
        assert!(
            token_json["expires_in"].as_i64().unwrap() > 0,
            "expires_in should be positive"
        );
    }

    // US-DC-003

    #[test_context(SchemaTestContext)]
    #[tokio::test]
    async fn test_scenario_device_token_polling_consumed_code(ctx: &mut SchemaTestContext) {
        let realm_id = ctx._realm_id.clone();
        let admin_token = setup_admin_session(ctx, "dc-token-consumed@test.com").await;

        let create_response = create_client_app_with_device_code_grant(
            ctx,
            &realm_id,
            &admin_token,
            "dc-token-consumed-app",
            "DC Token Consumed App",
            true,
            true,
        )
        .await;
        assert_eq!(create_response.status(), 201);

        let auth_response = device_authorize(ctx, &realm_id, "dc-token-consumed-app").await;
        assert_eq!(auth_response.status(), 200);
        let auth_json: Value = response_json(auth_response).await;
        let device_code = auth_json["device_code"].as_str().unwrap();

        // Real account + consent seeded: the poll-time consent gate would otherwise refuse.
        let device_user = seed_device_user(ctx, &realm_id).await;
        record_test_user_consent(
            &ctx._app_state.pool,
            Uuid::parse_str(&device_user).expect("valid user id"),
            &realm_id,
        )
        .await;
        set_device_code_status_redis(ctx, device_code, "authorized", Some(&device_user)).await;
        let first_poll = device_token_poll(ctx, &realm_id, device_code).await;
        assert_eq!(first_poll.status(), 200, "First token poll should succeed");

        let second_poll = device_token_poll(ctx, &realm_id, device_code).await;
        assert_eq!(second_poll.status(), 400, "Consumed code should return 400");

        let json: Value = response_json(second_poll).await;
        assert_eq!(
            json["error"].as_str(),
            Some("invalid_request"),
            "error should be 'invalid_request' for consumed code, got: {:?}",
            json["error"]
        );
    }

    // US-DC-003

    #[test_context(SchemaTestContext)]
    #[tokio::test]
    async fn test_scenario_device_token_polling_authorization_pending(ctx: &mut SchemaTestContext) {
        let realm_id = ctx._realm_id.clone();
        let admin_token = setup_admin_session(ctx, "dc-token-pending@test.com").await;

        let create_response = create_client_app_with_device_code_grant(
            ctx,
            &realm_id,
            &admin_token,
            "dc-token-pending-app",
            "DC Token Pending App",
            true,
            true,
        )
        .await;
        assert_eq!(create_response.status(), 201);

        let auth_response = device_authorize(ctx, &realm_id, "dc-token-pending-app").await;
        assert_eq!(auth_response.status(), 200);
        let auth_json: Value = response_json(auth_response).await;
        let device_code = auth_json["device_code"].as_str().unwrap();

        let poll_response = device_token_poll(ctx, &realm_id, device_code).await;
        assert_eq!(
            poll_response.status(),
            400,
            "Pending authorization should return 400"
        );

        let json: Value = response_json(poll_response).await;
        assert_eq!(
            json["error"].as_str(),
            Some("authorization_pending"),
            "error should be 'authorization_pending', got: {:?}",
            json["error"]
        );
    }

    // US-DC-003

    #[test_context(SchemaTestContext)]
    #[tokio::test]
    async fn test_scenario_device_token_polling_slow_down(ctx: &mut SchemaTestContext) {
        let realm_id = ctx._realm_id.clone();
        let admin_token = setup_admin_session(ctx, "dc-token-slowdown@test.com").await;

        let create_response = create_client_app_with_device_code_grant(
            ctx,
            &realm_id,
            &admin_token,
            "dc-token-slowdown-app",
            "DC Token Slowdown App",
            true,
            true,
        )
        .await;
        assert_eq!(create_response.status(), 201);

        let auth_response = device_authorize(ctx, &realm_id, "dc-token-slowdown-app").await;
        assert_eq!(auth_response.status(), 200);
        let auth_json: Value = response_json(auth_response).await;
        let device_code = auth_json["device_code"].as_str().unwrap();

        let first_poll = device_token_poll(ctx, &realm_id, device_code).await;
        assert_eq!(
            first_poll.status(),
            400,
            "First poll should return 400 (pending)"
        );
        let first_json: Value = response_json(first_poll).await;
        assert_eq!(
            first_json["error"].as_str(),
            Some("authorization_pending"),
            "First poll should be 'authorization_pending'"
        );

        let second_poll = device_token_poll(ctx, &realm_id, device_code).await;
        assert_eq!(
            second_poll.status(),
            400,
            "Fast second poll should return 400"
        );

        let json: Value = response_json(second_poll).await;
        assert_eq!(
            json["error"].as_str(),
            Some("slow_down"),
            "error should be 'slow_down', got: {:?}",
            json["error"]
        );
    }

    // US-DC-003

    #[test_context(SchemaTestContext)]
    #[tokio::test]
    async fn test_scenario_device_token_polling_expired(ctx: &mut SchemaTestContext) {
        let realm_id = ctx._realm_id.clone();
        let admin_token = setup_admin_session(ctx, "dc-token-expired@test.com").await;

        let create_response = create_client_app_with_device_code_grant(
            ctx,
            &realm_id,
            &admin_token,
            "dc-token-expired-app",
            "DC Token Expired App",
            true,
            true,
        )
        .await;
        assert_eq!(create_response.status(), 201);

        let auth_response = device_authorize(ctx, &realm_id, "dc-token-expired-app").await;
        assert_eq!(auth_response.status(), 200);
        let auth_json: Value = response_json(auth_response).await;
        let device_code = auth_json["device_code"].as_str().unwrap();
        let user_code = auth_json["user_code"].as_str().unwrap();

        delete_device_code_redis(ctx, device_code, user_code).await;

        let poll_response = device_token_poll(ctx, &realm_id, device_code).await;
        assert_eq!(
            poll_response.status(),
            400,
            "Expired code should return 400"
        );

        let json: Value = response_json(poll_response).await;
        assert_eq!(
            json["error"].as_str(),
            Some("expired_token"),
            "error should be 'expired_token', got: {:?}",
            json["error"]
        );
    }

    // US-DC-003

    #[test_context(SchemaTestContext)]
    #[tokio::test]
    async fn test_scenario_device_token_polling_access_denied(ctx: &mut SchemaTestContext) {
        let realm_id = ctx._realm_id.clone();
        let admin_token = setup_admin_session(ctx, "dc-token-denied@test.com").await;

        let create_response = create_client_app_with_device_code_grant(
            ctx,
            &realm_id,
            &admin_token,
            "dc-token-denied-app",
            "DC Token Denied App",
            true,
            true,
        )
        .await;
        assert_eq!(create_response.status(), 201);

        let auth_response = device_authorize(ctx, &realm_id, "dc-token-denied-app").await;
        assert_eq!(auth_response.status(), 200);
        let auth_json: Value = response_json(auth_response).await;
        let device_code = auth_json["device_code"].as_str().unwrap();

        set_device_code_status_redis(ctx, device_code, "denied", None).await;

        let poll_response = device_token_poll(ctx, &realm_id, device_code).await;
        assert_eq!(
            poll_response.status(),
            403,
            "Denied authorization should return 403"
        );

        let json: Value = response_json(poll_response).await;
        assert_eq!(
            json["error"].as_str(),
            Some("access_denied"),
            "error should be 'access_denied', got: {:?}",
            json["error"]
        );
    }

    #[test_context(SchemaTestContext)]
    #[tokio::test]
    async fn test_scenario_device_verify_and_confirm_flow(ctx: &mut SchemaTestContext) {
        let realm_id = ctx._realm_id.clone();
        let admin_token = setup_admin_session(ctx, "dc-verify-flow@test.com").await;

        let create_response = create_client_app_with_device_code_grant(
            ctx,
            &realm_id,
            &admin_token,
            "dc-verify-flow-app",
            "Test CLI App",
            true,
            true,
        )
        .await;
        assert_eq!(
            create_response.status(),
            201,
            "Client app creation should succeed"
        );

        let auth_response = device_authorize(ctx, &realm_id, "dc-verify-flow-app").await;
        assert_eq!(
            auth_response.status(),
            200,
            "Device authorization should succeed"
        );
        let auth_json: Value = response_json(auth_response).await;
        let device_code = auth_json["device_code"].as_str().unwrap().to_string();
        let user_code = auth_json["user_code"].as_str().unwrap().to_string();

        let verify_response = device_verify(ctx, &realm_id, &user_code, &admin_token).await;
        assert_eq!(verify_response.status(), 200, "Verify should return 200");
        let verify_json: Value = response_json(verify_response).await;
        assert_eq!(
            verify_json["client_app_name"].as_str(),
            Some("Test CLI App"),
            "client_app_name should match, got: {:?}",
            verify_json["client_app_name"]
        );

        let confirm_response = device_confirm(ctx, &realm_id, &user_code, true, &admin_token).await;
        assert_eq!(confirm_response.status(), 200, "Confirm should return 200");
        let confirm_json: Value = response_json(confirm_response).await;
        assert_eq!(
            confirm_json["status"].as_str(),
            Some("authorized"),
            "status should be 'approved', got: {:?}",
            confirm_json["status"]
        );

        let token_response = device_token_poll(ctx, &realm_id, &device_code).await;
        assert_eq!(token_response.status(), 200, "Token poll should return 200");
        let token_json: Value = response_json(token_response).await;
        assert!(
            token_json["access_token"].is_string(),
            "access_token should be a string"
        );
        assert!(
            !token_json["access_token"].as_str().unwrap().is_empty(),
            "access_token should not be empty"
        );
    }

    // US-DC-002

    #[test_context(SchemaTestContext)]
    #[tokio::test]
    async fn test_scenario_device_verify_invalid_code(ctx: &mut SchemaTestContext) {
        let realm_id = ctx._realm_id.clone();
        let admin_token = setup_admin_session(ctx, "dc-verify-invalid@test.com").await;

        let response = device_verify(ctx, &realm_id, "BBBB-BBBB", &admin_token).await;
        assert_eq!(
            response.status(),
            404,
            "Invalid user_code should return 404"
        );

        let json: Value = response_json(response).await;
        assert_eq!(
            json["error"].as_str(),
            Some("not_found"),
            "error should be 'not_found', got: {:?}",
            json["error"]
        );
    }

    // US-DC-002

    #[test_context(SchemaTestContext)]
    #[tokio::test]
    async fn test_scenario_device_verify_already_used(ctx: &mut SchemaTestContext) {
        let realm_id = ctx._realm_id.clone();
        let admin_token_a = setup_admin_session(ctx, "dc-verify-user-a@test.com").await;

        let create_response = create_client_app_with_device_code_grant(
            ctx,
            &realm_id,
            &admin_token_a,
            "dc-verify-used-app",
            "DC Verify Used App",
            true,
            true,
        )
        .await;
        assert_eq!(create_response.status(), 201);

        let auth_response = device_authorize(ctx, &realm_id, "dc-verify-used-app").await;
        assert_eq!(auth_response.status(), 200);
        let auth_json: Value = response_json(auth_response).await;
        let user_code = auth_json["user_code"].as_str().unwrap();

        let verify_a = device_verify(ctx, &realm_id, user_code, &admin_token_a).await;
        assert_eq!(verify_a.status(), 200, "User A verify should succeed");

        let (admin_token_b, _user_id_b) =
            create_admin_session_with_user(ctx, "dc-verify-user-b@test.com", 1800).await;
        let verify_b = device_verify(ctx, &realm_id, user_code, &admin_token_b).await;
        assert_eq!(
            verify_b.status(),
            409,
            "User B verify should return 409 Conflict"
        );

        let json: Value = response_json(verify_b).await;
        assert_eq!(
            json["error"].as_str(),
            Some("already_used"),
            "error should be 'already_used', got: {:?}",
            json["error"]
        );
    }

    // US-DC-002

    #[test_context(SchemaTestContext)]
    #[tokio::test]
    async fn test_scenario_device_confirm_denied(ctx: &mut SchemaTestContext) {
        let realm_id = ctx._realm_id.clone();
        let admin_token = setup_admin_session(ctx, "dc-confirm-denied@test.com").await;

        let create_response = create_client_app_with_device_code_grant(
            ctx,
            &realm_id,
            &admin_token,
            "dc-confirm-denied-app",
            "DC Confirm Denied App",
            true,
            true,
        )
        .await;
        assert_eq!(create_response.status(), 201);

        let auth_response = device_authorize(ctx, &realm_id, "dc-confirm-denied-app").await;
        assert_eq!(auth_response.status(), 200);
        let auth_json: Value = response_json(auth_response).await;
        let device_code = auth_json["device_code"].as_str().unwrap().to_string();
        let user_code = auth_json["user_code"].as_str().unwrap();

        let verify_response = device_verify(ctx, &realm_id, user_code, &admin_token).await;
        assert_eq!(verify_response.status(), 200, "Verify should succeed");

        let confirm_response = device_confirm(ctx, &realm_id, user_code, false, &admin_token).await;
        assert_eq!(confirm_response.status(), 200, "Confirm should return 200");
        let confirm_json: Value = response_json(confirm_response).await;
        assert_eq!(
            confirm_json["status"].as_str(),
            Some("denied"),
            "status should be 'denied', got: {:?}",
            confirm_json["status"]
        );

        let token_response = device_token_poll(ctx, &realm_id, &device_code).await;
        assert_eq!(
            token_response.status(),
            403,
            "Token poll after denial should return 403"
        );

        let json: Value = response_json(token_response).await;
        assert_eq!(
            json["error"].as_str(),
            Some("access_denied"),
            "error should be 'access_denied', got: {:?}",
            json["error"]
        );
    }

    // US-DC-002

    #[test_context(SchemaTestContext)]
    #[tokio::test]
    async fn test_scenario_device_verify_without_session(ctx: &mut SchemaTestContext) {
        let realm_id = ctx._realm_id.clone();

        let app = ctx.create_unified_test_router();
        let request = axum::http::Request::builder()
            .method("POST")
            .uri(format!("/api/device/{}/verify", realm_id))
            .header("content-type", "application/json")
            .body(axum::body::Body::from(
                serde_json::json!({ "user_code": "BBBB-BBBB" }).to_string(),
            ))
            .unwrap();

        let response = app.oneshot(request).await.unwrap();
        assert_eq!(
            response.status(),
            401,
            "Verify without session should return 401"
        );
    }

    // US-DC-002

    #[test_context(SchemaTestContext)]
    #[tokio::test]
    async fn test_scenario_device_confirm_without_prior_verify(ctx: &mut SchemaTestContext) {
        let realm_id = ctx._realm_id.clone();
        let admin_token = setup_admin_session(ctx, "dc-confirm-no-verify@test.com").await;

        let create_response = create_client_app_with_device_code_grant(
            ctx,
            &realm_id,
            &admin_token,
            "dc-confirm-nv-app",
            "DC Confirm No Verify App",
            true,
            true,
        )
        .await;
        assert_eq!(create_response.status(), 201);

        let auth_response = device_authorize(ctx, &realm_id, "dc-confirm-nv-app").await;
        assert_eq!(auth_response.status(), 200);
        let auth_json: Value = response_json(auth_response).await;
        let user_code = auth_json["user_code"].as_str().unwrap();

        let confirm_response = device_confirm(ctx, &realm_id, user_code, true, &admin_token).await;
        assert_eq!(
            confirm_response.status(),
            400,
            "Confirm without verify should return 400"
        );

        let json: Value = response_json(confirm_response).await;
        assert_eq!(
            json["error"].as_str(),
            Some("invalid_request"),
            "error should be 'invalid_request', got: {:?}",
            json["error"]
        );
    }

    #[test_context(SchemaTestContext)]
    #[tokio::test]
    async fn test_scenario_device_code_grant_config_toggle(ctx: &mut SchemaTestContext) {
        let realm_id = ctx._realm_id.clone();
        let admin_token = setup_admin_session(ctx, "dc-grant-toggle@test.com").await;

        let create_response = create_client_app_with_device_code_grant(
            ctx,
            &realm_id,
            &admin_token,
            "dc-grant-toggle-app",
            "DC Grant Toggle App",
            true,
            false, // device_code_grant_enabled = false
        )
        .await;
        assert_eq!(
            create_response.status(),
            201,
            "Client app creation should succeed"
        );

        let create_json: Value = response_json(create_response).await;
        let app_id = create_json["id"].as_str().unwrap();

        let auth_a = device_authorize(ctx, &realm_id, "dc-grant-toggle-app").await;
        assert_eq!(
            auth_a.status(),
            403,
            "Step A: authorize should return 403 when grant disabled"
        );
        let json_a: Value = response_json(auth_a).await;
        assert_eq!(
            json_a["error"].as_str(),
            Some("unauthorized_client"),
            "Step A: error should be 'unauthorized_client', got: {:?}",
            json_a["error"]
        );

        let app = ctx.create_unified_test_router();
        let update_b = axum::http::Request::builder()
            .method("PUT")
            .uri(format!("/api/client/{}", app_id))
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {}", admin_token))
            .body(axum::body::Body::from(
                json!({
                    "name": "DC Grant Toggle App",
                    "description": "Updated for grant toggle",
                    "redirectUris": ["https://example.com/callback"],
                    "enabled": true,
                    "browserRefreshAbsoluteTtlSeconds": 86400,
                    "deviceCodeGrantEnabled": true
                })
                .to_string(),
            ))
            .unwrap();
        let update_b_resp = app.oneshot(update_b).await.unwrap();
        assert_eq!(update_b_resp.status(), 200, "Step B: update should succeed");

        let auth_b = device_authorize(ctx, &realm_id, "dc-grant-toggle-app").await;
        assert_eq!(
            auth_b.status(),
            200,
            "Step B: authorize should return 200 when grant enabled"
        );

        let app2 = ctx.create_unified_test_router();
        let update_c = axum::http::Request::builder()
            .method("PUT")
            .uri(format!("/api/client/{}", app_id))
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {}", admin_token))
            .body(axum::body::Body::from(
                json!({
                    "name": "DC Grant Toggle App",
                    "description": "Updated for grant toggle",
                    "redirectUris": ["https://example.com/callback"],
                    "enabled": true,
                    "browserRefreshAbsoluteTtlSeconds": 86400,
                    "deviceCodeGrantEnabled": false
                })
                .to_string(),
            ))
            .unwrap();
        let update_c_resp = app2.oneshot(update_c).await.unwrap();
        assert_eq!(update_c_resp.status(), 200, "Step C: update should succeed");

        let auth_c = device_authorize(ctx, &realm_id, "dc-grant-toggle-app").await;
        assert_eq!(
            auth_c.status(),
            403,
            "Step C: authorize should return 403 when grant disabled again"
        );
        let json_c: Value = response_json(auth_c).await;
        assert_eq!(
            json_c["error"].as_str(),
            Some("unauthorized_client"),
            "Step C: error should be 'unauthorized_client', got: {:?}",
            json_c["error"]
        );
    }

    // US-DC-004

    #[test_context(SchemaTestContext)]
    #[tokio::test]
    async fn test_scenario_device_code_default_disabled(ctx: &mut SchemaTestContext) {
        let realm_id = ctx._realm_id.clone();
        let admin_token = setup_admin_session(ctx, "dc-default-disabled@test.com").await;

        let app = ctx.create_unified_test_router();
        let create_request = axum::http::Request::builder()
            .method("POST")
            .uri("/api/client".to_string())
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {}", admin_token))
            .body(axum::body::Body::from(
                json!({
                    "clientId": "dc-default-app",
                    "name": "DC Default App",
                    "description": "App without explicit deviceCodeGrantEnabled",
                    "redirectUris": ["https://example.com/callback"],
                    "enabled": true,
                    "browserRefreshAbsoluteTtlSeconds": 86400
                })
                .to_string(),
            ))
            .unwrap();
        let create_response = app.oneshot(create_request).await.unwrap();
        assert_eq!(
            create_response.status(),
            201,
            "Client app creation should succeed"
        );

        let auth_response = device_authorize(ctx, &realm_id, "dc-default-app").await;
        assert_eq!(
            auth_response.status(),
            403,
            "Default device_code_grant should be disabled"
        );
        let json: Value = response_json(auth_response).await;
        assert_eq!(
            json["error"].as_str(),
            Some("unauthorized_client"),
            "error should be 'unauthorized_client', got: {:?}",
            json["error"]
        );
    }

    // Regression: device-code route registration must not break existing OAuth routes.

    #[test_context(SchemaTestContext)]
    #[tokio::test]
    async fn test_scenario_device_code_oauth_regression(ctx: &mut SchemaTestContext) {
        let realm_id = ctx._realm_id.clone();

        let app = ctx.create_unified_test_router();
        let request = axum::http::Request::builder()
            .method("GET")
            .uri(format!("/api/oauth/{}/google/login", realm_id))
            .body(axum::body::Body::empty())
            .unwrap();
        let response = app.oneshot(request).await.unwrap();

        let status = response.status();
        assert!(
            status.as_u16() != 405,
            "OAuth login route should not return 405 Method Not Allowed (router conflict), got: {}",
            status
        );
        assert!(
            status.as_u16() != 500 || status.as_u16() == 404 || status.as_u16() == 302,
            "OAuth login route should be reachable, got status: {}",
            status
        );
    }

    // US-DC-001

    #[test_context(SchemaTestContext)]
    #[tokio::test]
    async fn test_scenario_device_authorize_missing_client_id(ctx: &mut SchemaTestContext) {
        let realm_id = ctx._realm_id.clone();

        let app = ctx.create_unified_test_router();
        let request = axum::http::Request::builder()
            .method("POST")
            .uri(format!("/api/device/{}/authorize", realm_id))
            .header("content-type", "application/x-www-form-urlencoded")
            .body(axum::body::Body::from(""))
            .unwrap();
        let response = app.oneshot(request).await.unwrap();
        assert_eq!(
            response.status(),
            422,
            "Missing client_id should return 422"
        );
    }

    // US-DC-003

    #[test_context(SchemaTestContext)]
    #[tokio::test]
    async fn test_scenario_device_token_invalid_grant_type(ctx: &mut SchemaTestContext) {
        let realm_id = ctx._realm_id.clone();
        let admin_token = setup_admin_session(ctx, "dc-invalid-grant@test.com").await;

        let create_response = create_client_app_with_device_code_grant(
            ctx,
            &realm_id,
            &admin_token,
            "dc-invalid-grant-app",
            "DC Invalid Grant App",
            true,
            true,
        )
        .await;
        assert_eq!(
            create_response.status(),
            201,
            "Client app creation should succeed"
        );

        let auth_response = device_authorize(ctx, &realm_id, "dc-invalid-grant-app").await;
        assert_eq!(
            auth_response.status(),
            200,
            "Device authorization should succeed"
        );
        let auth_json: Value = response_json(auth_response).await;
        let device_code = auth_json["device_code"].as_str().unwrap();

        let app = ctx.create_unified_test_router();
        let request = axum::http::Request::builder()
            .method("POST")
            .uri(format!("/api/device/{}/token", realm_id))
            .header("content-type", "application/x-www-form-urlencoded")
            .body(axum::body::Body::from(format!(
                "grant_type=authorization_code&device_code={}",
                device_code
            )))
            .unwrap();
        let response = app.oneshot(request).await.unwrap();
        assert_eq!(response.status(), 400, "Wrong grant_type should return 400");

        let json: Value = response_json(response).await;
        assert_eq!(
            json["error"].as_str(),
            Some("invalid_request"),
            "error should be 'invalid_request', got: {:?}",
            json["error"]
        );
    }

    // 登录 consent gate covers the device flow (legal-consent §4.1「登录即同意」): the poll mints a FULL browser token family for the CLI,
    // so a stale-consent session must not push a device to authorized — else the device flow bypasses the consent gate every credential entrance enforces.

    async fn publish_new_tos_version(ctx: &SchemaTestContext, _realm_id: &str, admin_token: &str) {
        let request = axum::http::Request::builder()
            .method("PUT")
            .uri("/api/legal/admin/agreements/terms_of_service".to_string())
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {admin_token}"))
            .body(axum::body::Body::from(
                json!({ "content": { "en": "device consent gate ToS body" } }).to_string(),
            ))
            .unwrap();
        let response = ctx
            .create_unified_test_router()
            .oneshot(request)
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            200,
            "admin must be able to publish a new ToS version"
        );
    }

    async fn consent_to_current_effective(
        ctx: &SchemaTestContext,
        realm_id: &str,
        session_token: &str,
    ) {
        let agreements_response = ctx
            .create_unified_test_router()
            .oneshot(
                axum::http::Request::builder()
                    .method("GET")
                    .uri(format!("/api/legal/public/{realm_id}/agreements"))
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(agreements_response.status(), 200);
        let body: Value = response_json(agreements_response).await;
        let agreements: Vec<Value> = body["agreements"]
            .as_array()
            .expect("agreements list")
            .iter()
            .map(|a| {
                json!({
                    "agreement_type": a["agreement_type"],
                    "version_id": a["version_id"],
                })
            })
            .collect();
        assert!(!agreements.is_empty(), "published ToS must be listed");

        let response = ctx
            .create_unified_test_router()
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/api/user/consent".to_string())
                    .header("content-type", "application/json")
                    .header("authorization", format!("Bearer {session_token}"))
                    .body(axum::body::Body::from(
                        json!({ "agreements": agreements }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), 204, "consent recording must return 204");
    }

    async fn device_code_status(ctx: &SchemaTestContext, device_code: &str) -> String {
        let conn = &ctx._app_state.cache;
        let raw: Option<String> = conn.get(&format!("device:{}", device_code)).await.unwrap();
        let raw = raw.expect("device code key must exist");
        serde_json::from_str::<Value>(&raw)
            .expect("device state JSON")
            .get("status")
            .and_then(|v| v.as_str())
            .expect("status field")
            .to_string()
    }

    /// Stale-consent confirm blocked (device stays verified); after consent recovery a re-confirm authorizes and the poll mints the family — no flow restart.
    #[test_context(SchemaTestContext)]
    #[tokio::test]
    async fn test_scenario_device_confirm_blocked_by_consent_gate_until_reconsent(
        ctx: &mut SchemaTestContext,
    ) {
        let realm_id = ctx._realm_id.clone();
        let admin_token = setup_admin_session(ctx, "dc-consent-gate@test.com").await;

        let create_response = create_client_app_with_device_code_grant(
            ctx,
            &realm_id,
            &admin_token,
            "dc-consent-gate-app",
            "DC Consent Gate App",
            true,
            true,
        )
        .await;
        assert_eq!(create_response.status(), 201);

        let auth_response = device_authorize(ctx, &realm_id, "dc-consent-gate-app").await;
        assert_eq!(auth_response.status(), 200);
        let auth_json: Value = response_json(auth_response).await;
        let device_code = auth_json["device_code"].as_str().unwrap().to_string();
        let user_code = auth_json["user_code"].as_str().unwrap().to_string();

        let verify_response = device_verify(ctx, &realm_id, &user_code, &admin_token).await;
        assert_eq!(verify_response.status(), 200, "verify precedes the gate");

        publish_new_tos_version(ctx, &realm_id, &admin_token).await;

        let confirm_response = device_confirm(ctx, &realm_id, &user_code, true, &admin_token).await;
        assert_eq!(
            confirm_response.status(),
            200,
            "gated confirm is a 200 consentRequired shape, not a 4xx"
        );
        let confirm_json: Value = response_json(confirm_response).await;
        assert_eq!(
            confirm_json["status"].as_str(),
            Some("consent_required"),
            "gated approve must not authorize, got: {:?}",
            confirm_json["status"]
        );
        assert_eq!(
            confirm_json["consent_required"].as_bool(),
            Some(true),
            "consent_required flag must be set"
        );
        assert!(
            confirm_json["agreements"]
                .as_array()
                .is_some_and(|a| !a.is_empty()),
            "current agreement summaries must accompany the gate"
        );
        assert_eq!(
            device_code_status(ctx, &device_code).await,
            "verified",
            "device must stay verified so a post-consent re-confirm completes the flow"
        );

        consent_to_current_effective(ctx, &realm_id, &admin_token).await;
        let reconfirm_response =
            device_confirm(ctx, &realm_id, &user_code, true, &admin_token).await;
        assert_eq!(reconfirm_response.status(), 200);
        let reconfirm_json: Value = response_json(reconfirm_response).await;
        assert_eq!(
            reconfirm_json["status"].as_str(),
            Some("authorized"),
            "post-consent re-confirm must authorize, got: {:?}",
            reconfirm_json["status"]
        );

        let token_response = device_token_poll(ctx, &realm_id, &device_code).await;
        assert_eq!(token_response.status(), 200);
        let token_json: Value = response_json(token_response).await;
        assert!(
            token_json["access_token"]
                .as_str()
                .is_some_and(|t| !t.is_empty()),
            "poll must mint the full token family after consent recovery"
        );
    }

    /// Poll-time consent gate fallback (device-code PRD §4.1, defense in depth): an agreement published in the confirm→poll window must not mint a full family for a stale-consent user.
    /// Fail closed: 403 consent_required AND consumes the code — recovery is re-consent + restart; a re-poll is consumed-code invalid_request, never a token.
    #[test_context(SchemaTestContext)]
    #[tokio::test]
    async fn test_scenario_device_token_poll_blocked_by_consent_gate_after_window_publication(
        ctx: &mut SchemaTestContext,
    ) {
        let realm_id = ctx._realm_id.clone();
        let admin_token = setup_admin_session(ctx, "dc-poll-consent-gate@test.com").await;

        let create_response = create_client_app_with_device_code_grant(
            ctx,
            &realm_id,
            &admin_token,
            "dc-poll-consent-gate-app",
            "DC Poll Consent Gate App",
            true,
            true,
        )
        .await;
        assert_eq!(create_response.status(), 201);

        let auth_response = device_authorize(ctx, &realm_id, "dc-poll-consent-gate-app").await;
        assert_eq!(auth_response.status(), 200);
        let auth_json: Value = response_json(auth_response).await;
        let device_code = auth_json["device_code"].as_str().unwrap().to_string();
        let user_code = auth_json["user_code"].as_str().unwrap().to_string();

        let verify_response = device_verify(ctx, &realm_id, &user_code, &admin_token).await;
        assert_eq!(verify_response.status(), 200);

        let confirm_response = device_confirm(ctx, &realm_id, &user_code, true, &admin_token).await;
        assert_eq!(confirm_response.status(), 200);
        let confirm_json: Value = response_json(confirm_response).await;
        assert_eq!(
            confirm_json["status"].as_str(),
            Some("authorized"),
            "consent is current, confirm must authorize, got: {:?}",
            confirm_json["status"]
        );

        publish_new_tos_version(ctx, &realm_id, &admin_token).await;

        let poll_response = device_token_poll(ctx, &realm_id, &device_code).await;
        assert_eq!(
            poll_response.status(),
            403,
            "issuance-point consent gate must fail closed with 403"
        );
        let poll_json: Value = response_json(poll_response).await;
        assert_eq!(
            poll_json["error"].as_str(),
            Some("consent_required"),
            "poll gate error must be consent_required, got: {:?}",
            poll_json["error"]
        );
        assert!(
            poll_json["access_token"].is_null(),
            "no token fields may accompany the gate"
        );
        assert_eq!(
            device_code_status(ctx, &device_code).await,
            "consumed",
            "the gated poll consumes the device code — the flow must restart"
        );

        consent_to_current_effective(ctx, &realm_id, &admin_token).await;
        let re_poll_response = device_token_poll(ctx, &realm_id, &device_code).await;
        assert_eq!(re_poll_response.status(), 400);
        let re_poll_json: Value = response_json(re_poll_response).await;
        assert_eq!(
            re_poll_json["error"].as_str(),
            Some("invalid_request"),
            "consumed code must answer invalid_request, got: {:?}",
            re_poll_json["error"]
        );

        let restart_response = device_authorize(ctx, &realm_id, "dc-poll-consent-gate-app").await;
        assert_eq!(restart_response.status(), 200);
        let restart_json: Value = response_json(restart_response).await;
        let new_user_code = restart_json["user_code"].as_str().unwrap().to_string();
        let new_device_code = restart_json["device_code"].as_str().unwrap().to_string();
        assert_eq!(
            device_verify(ctx, &realm_id, &new_user_code, &admin_token)
                .await
                .status(),
            200
        );
        let restart_confirm =
            device_confirm(ctx, &realm_id, &new_user_code, true, &admin_token).await;
        assert_eq!(restart_confirm.status(), 200);
        let final_poll = device_token_poll(ctx, &realm_id, &new_device_code).await;
        assert_eq!(final_poll.status(), 200);
        let final_json: Value = response_json(final_poll).await;
        assert!(
            final_json["access_token"]
                .as_str()
                .is_some_and(|t| !t.is_empty()),
            "restarted flow must mint the full token family"
        );
    }

    /// Cross-realm access rejected by every endpoint, and a wrong-realm poll does NOT consume an authorized code (PRD §4.2):
    /// device_code is a global Redis namespace — without the stored-realm check a leaked code could be redeemed via any realm; the wrong-realm branch must be side-effect free.
    #[test_context(SchemaTestContext)]
    #[tokio::test]
    async fn test_scenario_device_endpoints_reject_cross_realm_without_consuming(
        ctx: &mut SchemaTestContext,
    ) {
        let realm_id = ctx._realm_id.clone();
        let admin_token = setup_admin_session(ctx, "dc-cross-realm@test.com").await;
        let other_realm_id = Uuid::now_v7().to_string();

        let create_response = create_client_app_with_device_code_grant(
            ctx,
            &realm_id,
            &admin_token,
            "dc-cross-realm-app",
            "DC Cross Realm App",
            true,
            true,
        )
        .await;
        assert_eq!(create_response.status(), 201);

        let auth_response = device_authorize(ctx, &realm_id, "dc-cross-realm-app").await;
        assert_eq!(auth_response.status(), 200);
        let auth_json: Value = response_json(auth_response).await;
        let device_code = auth_json["device_code"].as_str().unwrap().to_string();
        let user_code = auth_json["user_code"].as_str().unwrap().to_string();

        let foreign_verify = device_verify(ctx, &other_realm_id, &user_code, &admin_token).await;
        assert_eq!(
            foreign_verify.status(),
            403,
            "wrong-realm verify must be rejected by the identity realm guard"
        );

        assert_eq!(
            device_verify(ctx, &realm_id, &user_code, &admin_token)
                .await
                .status(),
            200
        );
        let foreign_confirm =
            device_confirm(ctx, &other_realm_id, &user_code, true, &admin_token).await;
        assert_eq!(
            foreign_confirm.status(),
            403,
            "wrong-realm confirm must be rejected by the identity realm guard"
        );
        let confirm_response = device_confirm(ctx, &realm_id, &user_code, true, &admin_token).await;
        assert_eq!(confirm_response.status(), 200);
        assert_eq!(
            device_code_status(ctx, &device_code).await,
            "authorized",
            "owning-realm confirm must still authorize after foreign rejections"
        );

        let foreign_poll = device_token_poll(ctx, &other_realm_id, &device_code).await;
        assert_eq!(foreign_poll.status(), 400);
        let foreign_poll_json: Value = response_json(foreign_poll).await;
        assert_eq!(
            foreign_poll_json["error"].as_str(),
            Some("invalid_request"),
            "wrong-realm poll error must be invalid_request, got: {:?}",
            foreign_poll_json["error"]
        );
        assert!(
            foreign_poll_json["access_token"].is_null(),
            "wrong-realm poll must not mint tokens"
        );
        assert_eq!(
            device_code_status(ctx, &device_code).await,
            "authorized",
            "wrong-realm poll must not consume the authorized device code"
        );

        let owning_poll = device_token_poll(ctx, &realm_id, &device_code).await;
        assert_eq!(owning_poll.status(), 200);
        let owning_json: Value = response_json(owning_poll).await;
        assert!(
            owning_json["access_token"]
                .as_str()
                .is_some_and(|t| !t.is_empty()),
            "owning-realm poll must mint the full token family"
        );
    }
}
