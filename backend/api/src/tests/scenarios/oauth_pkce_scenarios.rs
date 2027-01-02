use crate::tests::helpers::auth_helpers::{
    create_admin_session_with_user, enable_totp_for_session, generate_totp_code,
    grant_realm_admin_role,
};
use crate::tests::helpers::google_one_tap_helpers::{
    MintIdTokenOpts, full_jwks_url, mint_test_google_id_token, spawn_default_jwks,
};
use crate::tests::helpers::ldap_helpers::{enable_ldap, ldap_login_ext, mock_dir, one_mock_user};
use crate::tests::helpers::oauth_pkce_helpers::*;
use crate::tests::helpers::passkey_authenticator::Es256Authenticator;
use crate::tests::helpers::passkey_flow_helpers::{
    RP_ORIGIN, register_one_passkey, setup_realm_passkey_config,
};
use crate::tests::helpers::test_setup_helpers::{create_test_user, login_user};
use crate::tests::response_json;
use crate::tests::schema_test_context::SchemaTestContext;
use axum::http::StatusCode;
use serde_json::{Value, json};
use test_context::test_context;
use tower::ServiceExt;

async fn setup_admin_session(ctx: &mut SchemaTestContext, email: &str) -> String {
    let (admin_token, user_id) = create_admin_session_with_user(ctx, email, 1800).await;
    grant_realm_admin_role(ctx, &user_id).await;
    admin_token
}

async fn setup_realm_totp_config(ctx: &SchemaTestContext, enabled: bool, force_enabled: bool) {
    let config_uuid = uuid::Uuid::now_v7();
    let config_value = serde_json::json!({ "enabled": enabled, "force_enabled": force_enabled });
    let metadata = serde_json::json!({ "force_enabled": force_enabled });

    let existing: Option<String> = sqlx::query_scalar(
        "SELECT id::text FROM realm_config
         WHERE realm_id = $1 AND config_type = 'totp' AND config_key = 'settings'",
    )
    .bind(&ctx._realm_id)
    .fetch_optional(&ctx._app_state.pool)
    .await
    .unwrap();

    if let Some(id) = existing {
        sqlx::query(
            "UPDATE realm_config
             SET enabled = $1, metadata = $2::jsonb, updated_at = NOW()
             WHERE id = $3",
        )
        .bind(enabled)
        .bind(metadata.to_string())
        .bind(&id)
        .execute(&ctx._app_state.pool)
        .await
        .expect("Failed to update realm TOTP config");
    } else {
        sqlx::query(
            "INSERT INTO realm_config (id, realm_id, config_type, config_key, config_value, is_secret, enabled, metadata, created_at, updated_at)
             VALUES ($1, $2, 'totp', 'settings', $3, false, $4, $5::jsonb, NOW(), NOW())",
        )
        .bind(config_uuid)
        .bind(&ctx._realm_id)
        .bind(config_value.to_string())
        .bind(enabled)
        .bind(metadata.to_string())
        .execute(&ctx._app_state.pool)
        .await
        .expect("Failed to create realm TOTP config");
    }
}

/// Enables TOTP for a logged-in user; returns the base32 secret.
async fn enable_totp_for_user(
    ctx: &SchemaTestContext,
    session_token: &str,
    password: &str,
) -> String {
    enable_totp_for_session(ctx, session_token, password)
        .await
        .0
}

// US-TP-001, US-TP-015, US-TP-016, US-RU-008

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_oauth_pkce_full_flow_success(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let admin_token = setup_admin_session(ctx, "pkce-full-flow@test.com").await;

    let redirect_uri = "https://myapp.com/callback";
    let create_response = create_client_app_with_redirect_uris(
        ctx,
        &realm_id,
        &admin_token,
        "pkce-test-app",
        "PKCE Test App",
        &[redirect_uri],
    )
    .await;
    assert_eq!(
        create_response.status(),
        201,
        "Client app creation should succeed"
    );

    let code_verifier = generate_code_verifier();
    let code_challenge = compute_code_challenge(&code_verifier);
    let state = generate_state();

    let authorize_response = oauth_authorize(
        ctx,
        &realm_id,
        "pkce-test-app",
        redirect_uri,
        &state,
        &code_challenge,
        "S256",
    )
    .await;

    assert_eq!(
        authorize_response.status(),
        StatusCode::FOUND,
        "Authorize should return 302 redirect"
    );

    let location = authorize_response
        .headers()
        .get("location")
        .and_then(|v| v.to_str().ok())
        .expect("Should have Location header");
    assert!(
        location.contains(&format!("/{}/auth/consent", realm_id)),
        "Redirect should point to the OAuth consent page, got: {}",
        location
    );

    let email = "pkce-user@test.com";
    let password = "password123";
    let _user_id = create_test_user(ctx, email, password).await;

    // Deferred consent: the fresh app has no remembered grant, so the login
    // mints the session plus the consent page instead of a code; complete
    // the consent to mint the code.
    let auth_code = crate::tests::helpers::oauth_pkce_helpers::login_and_complete_consent(
        ctx,
        &realm_id,
        email,
        password,
        "pkce-test-app",
        redirect_uri,
        &state,
    )
    .await;

    assert!(
        auth_code.starts_with("ac_"),
        "Auth code should have ac_ prefix, got: {}",
        auth_code
    );

    let token_response = oauth_token_exchange(
        ctx,
        &realm_id,
        "authorization_code",
        &auth_code,
        redirect_uri,
        "pkce-test-app",
        &code_verifier,
    )
    .await;

    assert_eq!(
        token_response.status(),
        StatusCode::OK,
        "Token exchange should succeed"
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

    let access_token = token_json["access_token"].as_str().unwrap();
    let app = ctx.create_unified_test_router();
    let status_request = axum::http::Request::builder()
        .uri("/api/auth/status")
        .header("authorization", format!("Bearer {}", access_token))
        .body(axum::body::Body::empty())
        .unwrap();
    let status_response = app.oneshot(status_request).await.unwrap();
    assert_eq!(status_response.status(), StatusCode::OK);

    let status_json: Value = response_json(status_response).await;
    assert_eq!(
        status_json["authenticated"], true,
        "Session should be authenticated"
    );
}

// US-RU-010, US-TP-001

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_oauth_pkce_totp_flow_success(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let admin_token = setup_admin_session(ctx, "pkce-totp-flow@test.com").await;

    unsafe {
        std::env::set_var("TOTP_SECRET_KEY", "test_key_32_bytes_long_1234567890");
    }

    setup_realm_totp_config(ctx, true, false).await;

    let redirect_uri = "https://totpapp.com/callback";
    let create_response = create_client_app_with_redirect_uris(
        ctx,
        &realm_id,
        &admin_token,
        "pkce-totp-app",
        "PKCE TOTP App",
        &[redirect_uri],
    )
    .await;
    assert_eq!(create_response.status(), 201);

    let email = "pkce-totp-user@test.com";
    let password = "password123";
    let _user_id = create_test_user(ctx, email, password).await;

    let session_token = login_user(ctx, email, password).await;
    let _totp_secret = enable_totp_for_user(ctx, &session_token, password).await;

    let code_verifier = generate_code_verifier();
    let code_challenge = compute_code_challenge(&code_verifier);
    let state = generate_state();

    let authorize_response = oauth_authorize(
        ctx,
        &realm_id,
        "pkce-totp-app",
        redirect_uri,
        &state,
        &code_challenge,
        "S256",
    )
    .await;
    assert_eq!(authorize_response.status(), StatusCode::FOUND);

    let login_response = login_with_oauth(
        ctx,
        &realm_id,
        email,
        password,
        "pkce-totp-app",
        redirect_uri,
        &state,
    )
    .await;

    assert_eq!(login_response.status(), StatusCode::OK);

    let login_json: Value = response_json(login_response).await;
    assert_eq!(login_json["requiresTotp"].as_bool(), Some(true));
    assert!(
        login_json["tempToken"].is_string(),
        "Should return tempToken for TOTP"
    );
    assert!(
        login_json["redirectTo"].is_null() || login_json["redirectTo"].is_string(),
        "redirectTo should not be set yet (TOTP required)"
    );

    let _temp_token = login_json["tempToken"].as_str().unwrap().to_string();

    let email2 = "pkce-totp-user2@test.com";
    let _user_id2 = create_test_user(ctx, email2, password).await;
    let session_token2 = login_user(ctx, email2, password).await;
    let totp_secret = enable_totp_for_user(ctx, &session_token2, password).await;

    let code_verifier2 = generate_code_verifier();
    let code_challenge2 = compute_code_challenge(&code_verifier2);
    let state2 = generate_state();

    let authorize_response2 = oauth_authorize(
        ctx,
        &realm_id,
        "pkce-totp-app",
        redirect_uri,
        &state2,
        &code_challenge2,
        "S256",
    )
    .await;
    assert_eq!(authorize_response2.status(), StatusCode::FOUND);

    let login_response2 = login_with_oauth(
        ctx,
        &realm_id,
        email2,
        password,
        "pkce-totp-app",
        redirect_uri,
        &state2,
    )
    .await;
    assert_eq!(login_response2.status(), StatusCode::OK);

    let login_json2: Value = response_json(login_response2).await;
    assert_eq!(login_json2["requiresTotp"].as_bool(), Some(true));
    let temp_token2 = login_json2["tempToken"].as_str().unwrap().to_string();

    let totp_code = generate_totp_code(&totp_secret);
    let verify_response = verify_totp_with_oauth(ctx, &realm_id, &temp_token2, &totp_code).await;

    assert_eq!(
        verify_response.status(),
        StatusCode::OK,
        "TOTP verify should succeed"
    );

    // Deferred consent: TOTP completion hands back the session plus the
    // consent page; approve the consent with that session to mint the code.
    let verify_json: Value = response_json(verify_response).await;
    let verify_session = verify_json["accessToken"]
        .as_str()
        .expect("TOTP completion carries the deferred-consent session");
    let auth_code = crate::tests::helpers::oauth_pkce_helpers::approve_consent(
        ctx,
        &realm_id,
        verify_session,
        "pkce-totp-app",
        redirect_uri,
        &state2,
    )
    .await;

    let token_response = oauth_token_exchange(
        ctx,
        &realm_id,
        "authorization_code",
        &auth_code,
        redirect_uri,
        "pkce-totp-app",
        &code_verifier2,
    )
    .await;

    assert_eq!(
        token_response.status(),
        StatusCode::OK,
        "Token exchange should succeed"
    );

    let token_json: Value = response_json(token_response).await;
    assert!(
        token_json["access_token"].is_string(),
        "access_token should be a string"
    );
    assert_eq!(token_json["token_type"].as_str(), Some("Bearer"));
}

// Regression: normal login flow completely unaffected by OAuth changes.

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_oauth_pkce_normal_login_regression(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();

    let email = "normal-login@test.com";
    let password = "password123";
    let user_id = create_test_user(ctx, email, password).await;

    let app = ctx.create_unified_test_router();
    let login_payload = serde_json::json!({
        "clientId": ctx._client_id,
        "email": email,
        "password": password,
        "turnstileToken": "dummy"
    });

    let login_request = axum::http::Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/login", realm_id))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "3.3.3.3")
        .body(axum::body::Body::from(login_payload.to_string()))
        .unwrap();

    let login_response = app.clone().oneshot(login_request).await.unwrap();

    assert_eq!(
        login_response.status(),
        StatusCode::OK,
        "Normal login should succeed"
    );

    assert!(
        !login_response
            .headers()
            .contains_key(axum::http::header::SET_COOKIE)
    );
    let (_login_response, token) = crate::tests::extract_bearer_token(login_response).await;
    let token = token.expect("Normal login should return accessToken");

    let status_request = axum::http::Request::builder()
        .uri("/api/auth/status")
        .header("authorization", format!("Bearer {}", token))
        .body(axum::body::Body::empty())
        .unwrap();

    let status_response = app.oneshot(status_request).await.unwrap();
    assert_eq!(status_response.status(), StatusCode::OK);

    let status_json: Value = response_json(status_response).await;
    let status_data = status_json.get("data").unwrap_or(&status_json);
    assert_eq!(
        status_data["authenticated"], true,
        "Should be authenticated"
    );
    assert_eq!(
        status_data["userId"].as_str(),
        Some(user_id.to_string().as_str()),
        "userId should match"
    );
}

// US-TP-001, US-TP-006, US-TP-016

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_oauth_pkce_code_replay_rejected(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let admin_token = setup_admin_session(ctx, "pkce-replay@test.com").await;

    let redirect_uri = "https://replayapp.com/callback";
    let create_response = create_client_app_with_redirect_uris(
        ctx,
        &realm_id,
        &admin_token,
        "pkce-replay-app",
        "PKCE Replay App",
        &[redirect_uri],
    )
    .await;
    assert_eq!(create_response.status(), 201);

    let code_verifier = generate_code_verifier();
    let code_challenge = compute_code_challenge(&code_verifier);
    let state = generate_state();

    let _authorize_response = oauth_authorize(
        ctx,
        &realm_id,
        "pkce-replay-app",
        redirect_uri,
        &state,
        &code_challenge,
        "S256",
    )
    .await;

    let email = "pkce-replay-user@test.com";
    let password = "password123";
    let _user_id = create_test_user(ctx, email, password).await;

    // Deferred consent: the fresh app has no remembered grant, so the login
    // mints the session plus the consent page instead of a code; complete
    // the consent to mint the code.
    let auth_code = crate::tests::helpers::oauth_pkce_helpers::login_and_complete_consent(
        ctx,
        &realm_id,
        email,
        password,
        "pkce-replay-app",
        redirect_uri,
        &state,
    )
    .await;

    let first_exchange = oauth_token_exchange(
        ctx,
        &realm_id,
        "authorization_code",
        &auth_code,
        redirect_uri,
        "pkce-replay-app",
        &code_verifier,
    )
    .await;
    assert_eq!(
        first_exchange.status(),
        StatusCode::OK,
        "First exchange should succeed"
    );

    let second_exchange = oauth_token_exchange(
        ctx,
        &realm_id,
        "authorization_code",
        &auth_code,
        redirect_uri,
        "pkce-replay-app",
        &code_verifier,
    )
    .await;

    assert_eq!(
        second_exchange.status(),
        StatusCode::BAD_REQUEST,
        "Replayed code should return 400"
    );

    let error_json: Value = response_json(second_exchange).await;
    assert!(
        error_json["error"].is_string() || error_json["message"].is_string(),
        "Response should contain error information"
    );
}

// US-TP-001, US-TP-016

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_oauth_pkce_verifier_mismatch_rejected(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let admin_token = setup_admin_session(ctx, "pkce-verifier-mismatch@test.com").await;

    let redirect_uri = "https://verifierapp.com/callback";
    let create_response = create_client_app_with_redirect_uris(
        ctx,
        &realm_id,
        &admin_token,
        "pkce-verifier-app",
        "PKCE Verifier App",
        &[redirect_uri],
    )
    .await;
    assert_eq!(create_response.status(), 201);

    let code_verifier_a = generate_code_verifier();
    let code_challenge_a = compute_code_challenge(&code_verifier_a);
    let state = generate_state();

    let _authorize_response = oauth_authorize(
        ctx,
        &realm_id,
        "pkce-verifier-app",
        redirect_uri,
        &state,
        &code_challenge_a,
        "S256",
    )
    .await;

    let email = "pkce-verifier-user@test.com";
    let password = "password123";
    let _user_id = create_test_user(ctx, email, password).await;

    // Deferred consent: the fresh app has no remembered grant, so the login
    // mints the session plus the consent page instead of a code; complete
    // the consent to mint the code.
    let auth_code = crate::tests::helpers::oauth_pkce_helpers::login_and_complete_consent(
        ctx,
        &realm_id,
        email,
        password,
        "pkce-verifier-app",
        redirect_uri,
        &state,
    )
    .await;

    let code_verifier_b = generate_code_verifier();
    assert_ne!(
        code_verifier_a, code_verifier_b,
        "Verifiers should be different"
    );

    let token_response = oauth_token_exchange(
        ctx,
        &realm_id,
        "authorization_code",
        &auth_code,
        redirect_uri,
        "pkce-verifier-app",
        &code_verifier_b,
    )
    .await;

    assert_eq!(
        token_response.status(),
        StatusCode::BAD_REQUEST,
        "PKCE mismatch should return 400"
    );

    let error_json: Value = response_json(token_response).await;
    let error_msg = error_json["error"]
        .as_str()
        .or_else(|| error_json["message"].as_str())
        .unwrap_or("");
    assert!(
        error_msg.to_lowercase().contains("pkce")
            || error_msg.to_lowercase().contains("verification"),
        "Error should mention PKCE verification failure, got: {}",
        error_msg
    );
}

// US-TP-001

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_oauth_pkce_state_mismatch_rejected(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let admin_token = setup_admin_session(ctx, "pkce-state-mismatch@test.com").await;

    let redirect_uri = "https://stateapp.com/callback";
    let create_response = create_client_app_with_redirect_uris(
        ctx,
        &realm_id,
        &admin_token,
        "pkce-state-app",
        "PKCE State App",
        &[redirect_uri],
    )
    .await;
    assert_eq!(create_response.status(), 201);

    let code_verifier = generate_code_verifier();
    let code_challenge = compute_code_challenge(&code_verifier);
    let state_original = generate_state();

    let _authorize_response = oauth_authorize(
        ctx,
        &realm_id,
        "pkce-state-app",
        redirect_uri,
        &state_original,
        &code_challenge,
        "S256",
    )
    .await;

    let email = "pkce-state-user@test.com";
    let password = "password123";
    let _user_id = create_test_user(ctx, email, password).await;

    let state_different = generate_state();
    assert_ne!(
        state_original, state_different,
        "States should be different"
    );

    let login_response = login_with_oauth(
        ctx,
        &realm_id,
        email,
        password,
        "pkce-state-app",
        redirect_uri,
        &state_different,
    )
    .await;

    assert_eq!(
        login_response.status(),
        StatusCode::BAD_REQUEST,
        "State mismatch should return 400"
    );

    let error_json: Value = response_json(login_response).await;
    assert!(
        error_json["error"].is_string() || error_json["message"].is_string(),
        "Response should contain error information"
    );
}

// US-TP-001, US-TP-008

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_oauth_pkce_redirect_uri_not_whitelisted_rejected(
    ctx: &mut SchemaTestContext,
) {
    let realm_id = ctx._realm_id.clone();
    let admin_token = setup_admin_session(ctx, "pkce-redirect-whitelist@test.com").await;

    let create_response = create_client_app_with_redirect_uris(
        ctx,
        &realm_id,
        &admin_token,
        "pkce-whitelist-app",
        "PKCE Whitelist App",
        &["https://myapp.com/callback"],
    )
    .await;
    assert_eq!(create_response.status(), 201);

    let code_verifier = generate_code_verifier();
    let code_challenge = compute_code_challenge(&code_verifier);
    let state = generate_state();

    let authorize_response = oauth_authorize(
        ctx,
        &realm_id,
        "pkce-whitelist-app",
        "https://evil.com/callback",
        &state,
        &code_challenge,
        "S256",
    )
    .await;

    assert_eq!(
        authorize_response.status(),
        StatusCode::BAD_REQUEST,
        "Non-whitelisted redirect URI should return 400"
    );

    let error_json: Value = response_json(authorize_response).await;
    let error_msg = error_json["error"]
        .as_str()
        .or_else(|| error_json["message"].as_str())
        .unwrap_or("");
    assert!(
        error_msg.to_lowercase().contains("whitelist")
            || error_msg.to_lowercase().contains("redirect"),
        "Error should mention whitelist/redirect URI, got: {}",
        error_msg
    );
}

// US-TP-001

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_oauth_pkce_redirect_uri_prefix_bypass_rejected(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let admin_token = setup_admin_session(ctx, "pkce-prefix-bypass@test.com").await;

    let create_response = create_client_app_with_redirect_uris(
        ctx,
        &realm_id,
        &admin_token,
        "pkce-prefix-app",
        "PKCE Prefix App",
        &["https://myapp.com/callback"],
    )
    .await;
    assert_eq!(create_response.status(), 201);

    let code_verifier = generate_code_verifier();
    let code_challenge = compute_code_challenge(&code_verifier);
    let state = generate_state();

    let authorize_response_subpath = oauth_authorize(
        ctx,
        &realm_id,
        "pkce-prefix-app",
        "https://myapp.com/callback/extra",
        &state,
        &code_challenge,
        "S256",
    )
    .await;

    assert_eq!(
        authorize_response_subpath.status(),
        StatusCode::BAD_REQUEST,
        "Subpath redirect URI should be rejected (exact match required)"
    );

    let state2 = generate_state();
    let authorize_response_domain = oauth_authorize(
        ctx,
        &realm_id,
        "pkce-prefix-app",
        "https://myapp.com.evil.com/callback",
        &state2,
        &code_challenge,
        "S256",
    )
    .await;

    assert_eq!(
        authorize_response_domain.status(),
        StatusCode::BAD_REQUEST,
        "Domain bypass redirect URI should be rejected (exact match required)"
    );
}

// US-TP-001

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_oauth_pkce_unsupported_challenge_method_rejected(
    ctx: &mut SchemaTestContext,
) {
    let realm_id = ctx._realm_id.clone();
    let admin_token = setup_admin_session(ctx, "pkce-challenge-method@test.com").await;

    let redirect_uri = "https://methodapp.com/callback";
    let create_response = create_client_app_with_redirect_uris(
        ctx,
        &realm_id,
        &admin_token,
        "pkce-method-app",
        "PKCE Method App",
        &[redirect_uri],
    )
    .await;
    assert_eq!(create_response.status(), 201);

    let code_verifier = generate_code_verifier();
    let code_challenge = compute_code_challenge(&code_verifier);
    let state = generate_state();

    let authorize_response = oauth_authorize(
        ctx,
        &realm_id,
        "pkce-method-app",
        redirect_uri,
        &state,
        &code_challenge,
        "plain",
    )
    .await;

    assert_eq!(
        authorize_response.status(),
        StatusCode::BAD_REQUEST,
        "Unsupported code_challenge_method should return 400"
    );

    let error_json: Value = response_json(authorize_response).await;
    let error_msg = error_json["error"]
        .as_str()
        .or_else(|| error_json["message"].as_str())
        .unwrap_or("");
    assert!(
        error_msg.to_lowercase().contains("unsupported")
            || error_msg.to_lowercase().contains("code_challenge_method"),
        "Error should mention unsupported code_challenge_method, got: {}",
        error_msg
    );
}

// Implicit Flow removed: response_type=token must be rejected.

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_oauth_pkce_response_type_token_rejected(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let admin_token = setup_admin_session(ctx, "pkce-response-type@test.com").await;

    let redirect_uri = "https://responsetypeapp.com/callback";
    let create_response = create_client_app_with_redirect_uris(
        ctx,
        &realm_id,
        &admin_token,
        "pkce-resptype-app",
        "PKCE RespType App",
        &[redirect_uri],
    )
    .await;
    assert_eq!(create_response.status(), 201);

    let code_verifier = generate_code_verifier();
    let code_challenge = compute_code_challenge(&code_verifier);
    let state = generate_state();

    let app = ctx.create_unified_test_router();
    let query = format!(
        "/api/oauth/{}/authorize?client_id={}&redirect_uri={}&state={}&response_type=token&code_challenge={}&code_challenge_method=S256",
        realm_id,
        urlencoding::encode("pkce-resptype-app"),
        urlencoding::encode(redirect_uri),
        urlencoding::encode(&state),
        urlencoding::encode(&code_challenge),
    );

    let request = axum::http::Request::builder()
        .method("GET")
        .uri(&query)
        .body(axum::body::Body::empty())
        .unwrap();

    let authorize_response = app.oneshot(request).await.unwrap();

    assert_eq!(
        authorize_response.status(),
        StatusCode::BAD_REQUEST,
        "response_type=token should return 400"
    );

    let error_json: Value = response_json(authorize_response).await;
    let error_msg = error_json["error"]
        .as_str()
        .or_else(|| error_json["message"].as_str())
        .unwrap_or("");
    assert!(
        error_msg.to_lowercase().contains("response_type"),
        "Error should mention response_type, got: {}",
        error_msg
    );
}

// US-TP-016

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_oauth_pkce_token_client_mismatch_rejected(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let admin_token = setup_admin_session(ctx, "pkce-client-mismatch@test.com").await;

    let redirect_uri_a = "https://clienta.com/callback";
    let create_response_a = create_client_app_with_redirect_uris(
        ctx,
        &realm_id,
        &admin_token,
        "pkce-client-a",
        "PKCE Client A",
        &[redirect_uri_a],
    )
    .await;
    assert_eq!(create_response_a.status(), 201);

    let redirect_uri_b = "https://clientb.com/callback";
    let create_response_b = create_client_app_with_redirect_uris(
        ctx,
        &realm_id,
        &admin_token,
        "pkce-client-b",
        "PKCE Client B",
        &[redirect_uri_b],
    )
    .await;
    assert_eq!(create_response_b.status(), 201);

    let code_verifier = generate_code_verifier();
    let code_challenge = compute_code_challenge(&code_verifier);
    let state = generate_state();

    let _authorize_response = oauth_authorize(
        ctx,
        &realm_id,
        "pkce-client-a",
        redirect_uri_a,
        &state,
        &code_challenge,
        "S256",
    )
    .await;

    let email = "pkce-mismatch-user@test.com";
    let password = "password123";
    let _user_id = create_test_user(ctx, email, password).await;

    // Deferred consent: the fresh app has no remembered grant, so the login
    // mints the session plus the consent page instead of a code; complete
    // the consent to mint the code.
    let auth_code = crate::tests::helpers::oauth_pkce_helpers::login_and_complete_consent(
        ctx,
        &realm_id,
        email,
        password,
        "pkce-client-a",
        redirect_uri_a,
        &state,
    )
    .await;

    let token_response_wrong_client = oauth_token_exchange(
        ctx,
        &realm_id,
        "authorization_code",
        &auth_code,
        redirect_uri_a,
        "pkce-client-b", // wrong client_id
        &code_verifier,
    )
    .await;

    assert_eq!(
        token_response_wrong_client.status(),
        StatusCode::BAD_REQUEST,
        "client_id mismatch should return 400"
    );

    let error_json: Value = response_json(token_response_wrong_client).await;
    let error_msg = error_json["error"]
        .as_str()
        .or_else(|| error_json["message"].as_str())
        .unwrap_or("");
    assert!(
        error_msg.to_lowercase().contains("client_id")
            || error_msg.to_lowercase().contains("mismatch"),
        "Error should mention client_id mismatch, got: {}",
        error_msg
    );

    let code_verifier2 = generate_code_verifier();
    let code_challenge2 = compute_code_challenge(&code_verifier2);
    let state2 = generate_state();

    let _authorize_response2 = oauth_authorize(
        ctx,
        &realm_id,
        "pkce-client-a",
        redirect_uri_a,
        &state2,
        &code_challenge2,
        "S256",
    )
    .await;

    // Same deferred-consent mint for the redirect_uri mismatch branch.
    let auth_code2 = crate::tests::helpers::oauth_pkce_helpers::login_and_complete_consent(
        ctx,
        &realm_id,
        email,
        password,
        "pkce-client-a",
        redirect_uri_a,
        &state2,
    )
    .await;

    let token_response_wrong_uri = oauth_token_exchange(
        ctx,
        &realm_id,
        "authorization_code",
        &auth_code2,
        redirect_uri_b, // wrong redirect_uri
        "pkce-client-a",
        &code_verifier2,
    )
    .await;

    assert_eq!(
        token_response_wrong_uri.status(),
        StatusCode::BAD_REQUEST,
        "redirect_uri mismatch should return 400"
    );

    let error_json2: Value = response_json(token_response_wrong_uri).await;
    let error_msg2 = error_json2["error"]
        .as_str()
        .or_else(|| error_json2["message"].as_str())
        .unwrap_or("");
    assert!(
        error_msg2.to_lowercase().contains("redirect_uri")
            || error_msg2.to_lowercase().contains("mismatch"),
        "Error should mention redirect_uri mismatch, got: {}",
        error_msg2
    );
}

// US-TP-001

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_oauth_pkce_code_expired_rejected(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let admin_token = setup_admin_session(ctx, "pkce-code-expired@test.com").await;

    let redirect_uri = "https://expiredapp.com/callback";
    let create_response = create_client_app_with_redirect_uris(
        ctx,
        &realm_id,
        &admin_token,
        "pkce-expired-app",
        "PKCE Expired App",
        &[redirect_uri],
    )
    .await;
    assert_eq!(create_response.status(), 201);

    let code_verifier = generate_code_verifier();
    let code_challenge = compute_code_challenge(&code_verifier);
    let state = generate_state();

    let _authorize_response = oauth_authorize(
        ctx,
        &realm_id,
        "pkce-expired-app",
        redirect_uri,
        &state,
        &code_challenge,
        "S256",
    )
    .await;

    let email = "pkce-expired-user@test.com";
    let password = "password123";
    let _user_id = create_test_user(ctx, email, password).await;

    // Deferred consent: the fresh app has no remembered grant, so the login
    // mints the session plus the consent page instead of a code; complete
    // the consent to mint the code.
    let auth_code = crate::tests::helpers::oauth_pkce_helpers::login_and_complete_consent(
        ctx,
        &realm_id,
        email,
        password,
        "pkce-expired-app",
        redirect_uri,
        &state,
    )
    .await;

    delete_oauth_code_redis(ctx, &auth_code).await;

    let token_response = oauth_token_exchange(
        ctx,
        &realm_id,
        "authorization_code",
        &auth_code,
        redirect_uri,
        "pkce-expired-app",
        &code_verifier,
    )
    .await;

    assert_eq!(
        token_response.status(),
        StatusCode::BAD_REQUEST,
        "Expired code should return 400"
    );

    let error_json: Value = response_json(token_response).await;
    let error_msg = error_json["error"]
        .as_str()
        .or_else(|| error_json["message"].as_str())
        .unwrap_or("");
    assert!(
        error_msg.to_lowercase().contains("expired")
            || error_msg.to_lowercase().contains("invalid")
            || error_msg.to_lowercase().contains("authorization code"),
        "Error should mention expired/invalid authorization code, got: {}",
        error_msg
    );
}

/// 回归：authorize 曾只对 scope/nonce 设 4096 上限——state 直接成为 Redis 键名、code_challenge 原样进入存储值，未认证调用者可写入攻击者体量字节（300s TTL）。
/// 修复后 state 与 code_challenge 同受 OAUTH_AUTHORIZE_EXTRA_PARAM_MAX_BYTES 限制，超限 400。
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_oauth_pkce_oversized_state_and_challenge_rejected(
    ctx: &mut SchemaTestContext,
) {
    let realm_id = ctx._realm_id.clone();
    let admin_token = setup_admin_session(ctx, "pkce-oversized@test.com").await;

    let redirect_uri = "https://oversizedapp.com/callback";
    let create_response = create_client_app_with_redirect_uris(
        ctx,
        &realm_id,
        &admin_token,
        "pkce-oversized-app",
        "PKCE Oversized App",
        &[redirect_uri],
    )
    .await;
    assert_eq!(create_response.status(), 201);

    let code_verifier = generate_code_verifier();
    let code_challenge = compute_code_challenge(&code_verifier);
    let app = ctx.create_unified_test_router();

    let authorize_uri = |state: &str, challenge: &str| {
        format!(
            "/api/oauth/{}/authorize?client_id={}&redirect_uri={}&state={}&response_type=code&code_challenge={}&code_challenge_method=S256",
            realm_id,
            urlencoding::encode("pkce-oversized-app"),
            urlencoding::encode(redirect_uri),
            urlencoding::encode(state),
            urlencoding::encode(challenge),
        )
    };

    let oversized_state = "s".repeat(8192);
    let response = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method("GET")
                .uri(authorize_uri(&oversized_state, &code_challenge))
                .header("x-forwarded-for", "5.5.5.5")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        response.status(),
        axum::http::StatusCode::BAD_REQUEST,
        "an oversized state must be rejected, not seeded into Redis"
    );

    let oversized_challenge = "c".repeat(6000);
    let response = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method("GET")
                .uri(authorize_uri(&generate_state(), &oversized_challenge))
                .header("x-forwarded-for", "5.5.5.6")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        response.status(),
        axum::http::StatusCode::BAD_REQUEST,
        "an oversized code_challenge must be rejected"
    );

    let response = app
        .oneshot(
            axum::http::Request::builder()
                .method("GET")
                .uri(authorize_uri(&generate_state(), &code_challenge))
                .header("x-forwarded-for", "5.5.5.7")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), axum::http::StatusCode::FOUND);
}

// MCP agent client via browser authorization (US-MCP-001): PRM/AS discovery → controlled registration → authorize(resource/scope/PKCE) → login → code → token.

/// The MCP client's canonical loopback callback used by the V2 chains: an
/// arbitrary port on the registered 127.0.0.1 template (RFC 8252 §7.3
/// dynamic-port rule under test).
const MCP_TEST_REDIRECT_URI: &str = "http://127.0.0.1:43119/callback";

/// Sort a space-delimited scope wire string so set-equality can be asserted
/// order-independently (the registration endpoint returns a joined string,
/// not an array).
fn sorted_scope_tokens(scope: &str) -> Vec<String> {
    let mut tokens: Vec<String> = scope.split_whitespace().map(str::to_string).collect();
    tokens.sort();
    tokens
}

/// Exchanges an entrance-minted ac_* code repeating the canonical resource, and asserts the MCP token contract (200, Bearer, stable-sorted scope, RFC 6749 §5.1 no-store headers, no id_token).
/// WHY: every V2 entrance must prove resource/scope survived state → code → token; one shared assert keeps the entrances from drifting into weaker assertion sets.
async fn exchange_mcp_code_and_assert(
    ctx: &SchemaTestContext,
    realm_id: &str,
    auth_code: &str,
    redirect_uri: &str,
    code_verifier: &str,
    expected_scope: &str,
) -> Value {
    assert!(
        auth_code.starts_with("ac_"),
        "MCP auth code must use the ac_ prefix, got {auth_code}"
    );

    let response = oauth_token_exchange_with_resource(
        ctx,
        realm_id,
        auth_code,
        redirect_uri,
        MCP_CLIENT_ID,
        code_verifier,
        Some(&mcp_canonical_resource(ctx, realm_id)),
    )
    .await;
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "MCP token exchange repeating the code's resource must succeed"
    );
    assert_eq!(
        response
            .headers()
            .get("cache-control")
            .and_then(|v| v.to_str().ok()),
        Some("no-store"),
        "MCP token response must carry Cache-Control: no-store"
    );
    assert_eq!(
        response
            .headers()
            .get("pragma")
            .and_then(|v| v.to_str().ok()),
        Some("no-cache"),
        "MCP token response must carry Pragma: no-cache"
    );

    let body: Value = response_json(response).await;
    assert!(
        body["access_token"].as_str().is_some_and(|t| !t.is_empty()),
        "MCP token response must carry a non-empty access_token"
    );
    assert!(
        body["refresh_token"]
            .as_str()
            .is_some_and(|t| !t.is_empty()),
        "MCP token response must carry a refresh_token (standard refresh is the only MCP rotation path)"
    );
    assert_eq!(
        body["token_type"].as_str(),
        Some("Bearer"),
        "token_type must be Bearer"
    );
    assert_eq!(
        body["scope"].as_str(),
        Some(expected_scope),
        "granted scope must be the stable-sorted wire form of the authorized set"
    );
    assert!(
        body.get("id_token").is_none(),
        "the MCP token response must never carry an id_token (self face, not OIDC)"
    );
    body
}

/// Drives the password entrance's MCP chain and returns (auth_code, code_verifier); keeps every negative branch on the identical happy-path prefix.
async fn mcp_password_login_to_code(
    ctx: &SchemaTestContext,
    realm_id: &str,
    email: &str,
    password: &str,
    scope: Option<&str>,
) -> (String, String) {
    let code_verifier = generate_code_verifier();
    let code_challenge = compute_code_challenge(&code_verifier);
    let state = generate_state();
    let authorize = oauth_authorize_with_mcp(
        ctx,
        realm_id,
        MCP_CLIENT_ID,
        MCP_TEST_REDIRECT_URI,
        &state,
        &code_challenge,
        "S256",
        scope,
        Some(&mcp_canonical_resource(ctx, realm_id)),
    )
    .await;
    assert_eq!(
        authorize.status(),
        StatusCode::FOUND,
        "MCP authorize must reach the login page"
    );
    // Deferred consent: the MCP client has no remembered grant, so the login
    // mints the session plus the consent page instead of a code; complete the
    // consent to mint the code.
    let code = crate::tests::helpers::oauth_pkce_helpers::login_and_complete_consent(
        ctx,
        realm_id,
        email,
        password,
        MCP_CLIENT_ID,
        MCP_TEST_REDIRECT_URI,
        &state,
    )
    .await;
    (code, code_verifier)
}

// US-MCP-001
// Discovery pinning: PRM/AS metadata is the machine-read bootstrap contract — clients derive canonical resource/issuer/registration endpoint from it; a drifted field breaks URL-only clients silently.
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_mcp_discovery_metadata_contract(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let issuer = format!("http://localhost:8080/api/oauth/{realm_id}");

    let prm_response = fetch_mcp_protected_resource_metadata(ctx, &realm_id).await;
    assert_eq!(prm_response.status(), StatusCode::OK, "PRM must be served");
    let prm: Value = response_json(prm_response).await;
    assert_eq!(
        prm["resource"].as_str(),
        Some(mcp_canonical_resource(ctx, &realm_id).as_str()),
        "PRM must publish the realm's canonical MCP resource URI"
    );
    assert_eq!(
        prm["authorization_servers"],
        json!([issuer]),
        "PRM must point at exactly this realm's path-style issuer"
    );
    let prm_scopes: Vec<&str> = prm["scopes_supported"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|s| s.as_str())
        .collect();
    assert_eq!(
        sorted_scope_tokens(&prm_scopes.join(" ")),
        vec![
            "mcp:admin:read",
            "mcp:points:read",
            "mcp:profile:read",
            "mcp:subscriptions:read",
            "mcp:transactions:read",
        ],
        "PRM must advertise exactly the five MCP self scopes (no openid — PRM is not OIDC)"
    );
    assert_eq!(
        prm["bearer_methods_supported"],
        json!(["header"]),
        "the MCP endpoint only accepts the Authorization header"
    );
    assert_eq!(
        prm["resource_name"].as_str(),
        Some("Herald MCP"),
        "PRM resource_name is the human-readable label MCP clients display"
    );

    let unknown = fetch_mcp_protected_resource_metadata(ctx, "no-such-realm").await;
    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);

    let as_response = fetch_mcp_as_metadata(ctx, &realm_id).await;
    assert_eq!(
        as_response.status(),
        StatusCode::OK,
        "AS metadata must be served at the RFC 8414 well-known path"
    );
    let as_metadata: Value = response_json(as_response).await;
    assert_eq!(as_metadata["issuer"].as_str(), Some(issuer.as_str()));
    assert_eq!(
        as_metadata["authorization_endpoint"].as_str(),
        Some(format!("{issuer}/authorize").as_str())
    );
    assert_eq!(
        as_metadata["token_endpoint"].as_str(),
        Some(format!("{issuer}/token").as_str())
    );
    assert_eq!(
        as_metadata["registration_endpoint"].as_str(),
        Some(format!("{issuer}/mcp/register").as_str()),
        "registration_endpoint must point at the pass-through MCP registrar"
    );
    let as_scopes: Vec<&str> = as_metadata["scopes_supported"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|s| s.as_str())
        .collect();
    assert_eq!(
        sorted_scope_tokens(&as_scopes.join(" ")),
        vec![
            "mcp:admin:read",
            "mcp:points:read",
            "mcp:profile:read",
            "mcp:subscriptions:read",
            "mcp:transactions:read",
            "openid",
            "phone",
        ],
        "AS metadata must advertise openid, phone, plus the five MCP scopes"
    );
    assert_eq!(
        as_metadata["response_types_supported"],
        json!(["code"]),
        "only the authorization code flow exists"
    );
    let grant_types: Vec<&str> = as_metadata["grant_types_supported"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|s| s.as_str())
        .collect();
    assert!(grant_types.contains(&"authorization_code"));
    assert!(
        grant_types.contains(&"refresh_token"),
        "AS metadata must advertise the standard refresh grant (MCP-only this round)"
    );
    assert_eq!(
        as_metadata["token_endpoint_auth_methods_supported"],
        json!(["none"]),
        "/token is a PKCE public-client endpoint and never validates a secret"
    );
    assert_eq!(
        as_metadata["code_challenge_methods_supported"],
        json!(["S256"]),
        "PKCE S256 is mandatory"
    );

    let unknown_as = fetch_mcp_as_metadata(ctx, "no-such-realm").await;
    assert_eq!(unknown_as.status(), StatusCode::NOT_FOUND);

    let oidc_response = fetch_oidc_discovery_document(ctx, &realm_id).await;
    assert_eq!(
        oidc_response.status(),
        StatusCode::OK,
        "the legacy OIDC discovery URL must keep working"
    );
    let oidc: Value = response_json(oidc_response).await;
    assert_eq!(oidc["issuer"].as_str(), Some(issuer.as_str()));
    let oidc_scopes: Vec<&str> = oidc["scopes_supported"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|s| s.as_str())
        .collect();
    assert_eq!(
        sorted_scope_tokens(&oidc_scopes.join(" ")),
        vec![
            "mcp:admin:read",
            "mcp:points:read",
            "mcp:profile:read",
            "mcp:subscriptions:read",
            "mcp:transactions:read",
            "openid",
            "phone",
        ],
        "OIDC discovery must advertise the same scope set as the AS metadata"
    );
    let oidc_grants: Vec<&str> = oidc["grant_types_supported"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|s| s.as_str())
        .collect();
    assert!(
        oidc_grants.contains(&"refresh_token"),
        "OIDC discovery must not hide the refresh grant capability"
    );
    assert_eq!(
        oidc["token_endpoint_auth_methods_supported"],
        json!(["none"]),
        "OIDC discovery must declare the public-client auth method"
    );
    for field in [
        "userinfo_endpoint",
        "jwks_uri",
        "claims_supported",
        "subject_type",
        "id_token_signing_alg_values_supported",
    ] {
        assert!(
            oidc[field].is_array() || oidc[field].is_string(),
            "OIDC discovery must keep the {field} field"
        );
    }
}

// US-MCP-001
// Pass-through DCR gate: only requests shaped like a genuine MCP desktop client (loopback /callback) get the preset public client identity — never a secret, never per-registration state.
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_mcp_registration_pass_through_contract(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();

    let valid = json!({
        "client_name": "Claude Code",
        "redirect_uris": [
            "http://127.0.0.1:43119/callback",
            "http://localhost:8080/callback",
        ],
    });

    let first = mcp_register_client(ctx, &realm_id, &valid, "application/json").await;
    assert_eq!(
        first.status(),
        StatusCode::CREATED,
        "a loopback-shaped registration must be accepted"
    );
    let body: Value = response_json(first).await;
    assert_eq!(body["client_id"].as_str(), Some("herald-mcp"));
    assert_eq!(body["client_name"].as_str(), Some("Herald MCP"));
    assert_eq!(
        body["redirect_uris"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect::<std::collections::BTreeSet<_>>(),
        MCP_LOOPBACK_REDIRECT_TEMPLATES
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>(),
        "registration must return the three port-free loopback templates"
    );
    assert_eq!(
        body["grant_types"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect::<std::collections::BTreeSet<_>>(),
        ["authorization_code", "refresh_token"]
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>(),
        "registration must advertise both MCP grants"
    );
    assert_eq!(
        body["response_types"],
        json!(["code"]),
        "registration must advertise the code response type"
    );
    assert_eq!(
        body["token_endpoint_auth_method"].as_str(),
        Some("none"),
        "the MCP client is a PKCE public client"
    );
    assert_eq!(
        sorted_scope_tokens(body["scope"].as_str().unwrap()),
        vec![
            "mcp:admin:read",
            "mcp:points:read",
            "mcp:profile:read",
            "mcp:subscriptions:read",
            "mcp:transactions:read",
        ],
        "registration scope must be the five MCP scopes"
    );
    for absent in [
        "client_secret",
        "registration_client_uri",
        "client_id_expires_at",
    ] {
        assert!(
            body.get(absent).is_none(),
            "registration response must not carry {absent}"
        );
    }

    let second = mcp_register_client(ctx, &realm_id, &valid, "application/json").await;
    assert_eq!(second.status(), StatusCode::CREATED);
    let second_body: Value = response_json(second).await;
    assert_eq!(
        second_body["client_id"], body["client_id"],
        "every valid registration returns the same preset client"
    );

    let with_extras = json!({
        "client_name": "VS Code",
        "redirect_uris": ["http://[::1]:65535/callback"],
        "software_id": "vscode",
        "software_version": "1.95",
        "token_endpoint_auth_method": "none",
        "grant_types": ["authorization_code", "refresh_token"],
    });
    let extras = mcp_register_client(ctx, &realm_id, &with_extras, "application/json").await;
    assert_eq!(
        extras.status(),
        StatusCode::CREATED,
        "unknown RFC 7591 fields must not be rejected"
    );

    let missing_name = json!({ "redirect_uris": ["http://127.0.0.1/callback"] });
    let resp = mcp_register_client(ctx, &realm_id, &missing_name, "application/json").await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let error: Value = response_json(resp).await;
    assert_eq!(
        error["error"].as_str(),
        Some("invalid_client_metadata"),
        "a missing client_name must be an OAuth-shaped invalid_client_metadata"
    );
    assert!(
        error["error_description"]
            .as_str()
            .is_some_and(|d| !d.is_empty()),
        "the error must carry a non-empty description"
    );

    let empty_redirects = json!({ "client_name": "x", "redirect_uris": [] });
    let resp = mcp_register_client(ctx, &realm_id, &empty_redirects, "application/json").await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let error: Value = response_json(resp).await;
    assert_eq!(error["error"].as_str(), Some("invalid_client_metadata"));

    for bad_redirect in [
        "https://evil.example/cb",
        "http://127.0.0.1:43119/callback?x=1",
        "http://user@127.0.0.1:43119/callback",
        "http://evil.example/callback",
    ] {
        let bad = json!({ "client_name": "probe", "redirect_uris": [bad_redirect] });
        let resp = mcp_register_client(ctx, &realm_id, &bad, "application/json").await;
        assert_eq!(
            resp.status(),
            StatusCode::BAD_REQUEST,
            "non-loopback/malformed redirect {bad_redirect} must be rejected"
        );
        let error: Value = response_json(resp).await;
        assert_eq!(
            error["error"].as_str(),
            Some("invalid_redirect_uri"),
            "redirect-shape rejections must use invalid_redirect_uri ({bad_redirect})"
        );
    }

    let resp =
        mcp_register_client(ctx, &realm_id, &valid, "application/x-www-form-urlencoded").await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let error: Value = response_json(resp).await;
    assert_eq!(error["error"].as_str(), Some("invalid_client_metadata"));

    let oversize = json!({
        "client_name": "oversize",
        "redirect_uris": ["http://localhost:1/callback"],
        "padding": "x".repeat(5 * 1024),
    });
    let resp = mcp_register_client(ctx, &realm_id, &oversize, "application/json").await;
    assert_eq!(
        resp.status(),
        StatusCode::PAYLOAD_TOO_LARGE,
        "a body over the 4 KiB ceiling must be refused as 413"
    );

    let resp = mcp_register_client(ctx, "no-such-realm", &valid, "application/json").await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

// US-MCP-001
// Authorize gate: resource is the audience binding (wrong target → standard OAuth error redirect), loopback whitelist + dynamic-port is the desktop-client callback contract, state NX is the anti-fixation boundary.
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_mcp_authorize_contract(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    ensure_mcp_client_enabled(ctx).await;
    let canonical = mcp_canonical_resource(ctx, &realm_id);

    let code_challenge = compute_code_challenge(&generate_code_verifier());

    let state = generate_state();
    let response = oauth_authorize_with_mcp(
        ctx,
        &realm_id,
        MCP_CLIENT_ID,
        MCP_TEST_REDIRECT_URI,
        &state,
        &code_challenge,
        "S256",
        Some("mcp:profile:read mcp:points:read"),
        Some(&canonical),
    )
    .await;
    assert_eq!(response.status(), StatusCode::FOUND);
    let location = response
        .headers()
        .get("location")
        .and_then(|v| v.to_str().ok())
        .expect("authorize must redirect to the consent page");
    assert!(
        location.contains(&format!("/{}/auth/consent", realm_id)),
        "authorize must land on the realm consent page, got {location}"
    );
    assert!(
        location.contains("oauthClientId=herald-mcp"),
        "the consent redirect must carry the MCP oauth client id, got {location}"
    );

    let state = generate_state();
    let response = oauth_authorize_with_mcp(
        ctx,
        &realm_id,
        MCP_CLIENT_ID,
        MCP_TEST_REDIRECT_URI,
        &state,
        &code_challenge,
        "S256",
        Some("mcp:profile:read"),
        None,
    )
    .await;
    assert_eq!(
        response.status(),
        StatusCode::FOUND,
        "an MCP authorize rejection must be an error redirect, not a browser error page"
    );
    let location = response
        .headers()
        .get("location")
        .and_then(|v| v.to_str().ok())
        .expect("invalid_target must redirect to the callback");
    assert!(
        location.starts_with(MCP_TEST_REDIRECT_URI),
        "the error redirect must go back to the request's loopback callback, got {location}"
    );
    assert_eq!(
        redirect_query_param(location, "error").as_deref(),
        Some("invalid_target")
    );
    assert!(redirect_query_param(location, "error_description").is_some_and(|d| !d.is_empty()));
    assert_eq!(
        redirect_query_param(location, "state").as_deref(),
        Some(state.as_str()),
        "the error redirect must echo the state so the client can correlate"
    );

    for wrong in [
        mcp_canonical_resource(ctx, "other-realm"),
        "https://attacker.example/resource".to_string(),
    ] {
        let state = generate_state();
        let response = oauth_authorize_with_mcp(
            ctx,
            &realm_id,
            MCP_CLIENT_ID,
            MCP_TEST_REDIRECT_URI,
            &state,
            &code_challenge,
            "S256",
            Some("mcp:profile:read"),
            Some(&wrong),
        )
        .await;
        assert_eq!(response.status(), StatusCode::FOUND);
        let location = response
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
            .expect("wrong resource must redirect");
        assert_eq!(
            redirect_query_param(location, "error").as_deref(),
            Some("invalid_target"),
            "resource {wrong} must be rejected as invalid_target"
        );
        assert_eq!(
            redirect_query_param(location, "state").as_deref(),
            Some(state.as_str())
        );
    }

    for bad_scope in ["openid", "mcp:profile:read mcp:admin:write"] {
        let state = generate_state();
        let response = oauth_authorize_with_mcp(
            ctx,
            &realm_id,
            MCP_CLIENT_ID,
            MCP_TEST_REDIRECT_URI,
            &state,
            &code_challenge,
            "S256",
            Some(bad_scope),
            Some(&canonical),
        )
        .await;
        assert_eq!(response.status(), StatusCode::FOUND);
        let location = response
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
            .expect("invalid scope must redirect");
        assert_eq!(
            redirect_query_param(location, "error").as_deref(),
            Some("invalid_scope"),
            "scope {bad_scope} must be rejected as invalid_scope"
        );
        assert_eq!(
            redirect_query_param(location, "state").as_deref(),
            Some(state.as_str())
        );
    }

    for bad_redirect in [
        "http://user@127.0.0.1:43119/callback",
        "http://127.0.0.1:43119/callback?next=/evil",
        "http://evil.example/callback",
        "http://127.0.0.2/callback",
    ] {
        let response = oauth_authorize_with_mcp(
            ctx,
            &realm_id,
            MCP_CLIENT_ID,
            bad_redirect,
            &generate_state(),
            &code_challenge,
            "S256",
            Some("mcp:profile:read"),
            Some(&canonical),
        )
        .await;
        assert_eq!(
            response.status(),
            StatusCode::BAD_REQUEST,
            "redirect {bad_redirect} must be rejected without redirecting"
        );
        let error: Value = response_json(response).await;
        assert!(
            error["message"]
                .as_str()
                .is_some_and(|m| m.contains("whitelist")),
            "rejection must say the redirect is not whitelisted, got {error}"
        );
    }

    for redirect in [
        "http://127.0.0.1:1/callback",
        "http://localhost:9999/callback",
        "http://[::1]:80/callback",
    ] {
        let response = oauth_authorize_with_mcp(
            ctx,
            &realm_id,
            MCP_CLIENT_ID,
            redirect,
            &generate_state(),
            &code_challenge,
            "S256",
            Some("mcp:profile:read"),
            Some(&canonical),
        )
        .await;
        assert_eq!(
            response.status(),
            StatusCode::FOUND,
            "loopback callback {redirect} with an arbitrary port must be accepted"
        );
    }

    let replay_state = generate_state();
    let first = oauth_authorize_with_mcp(
        ctx,
        &realm_id,
        MCP_CLIENT_ID,
        MCP_TEST_REDIRECT_URI,
        &replay_state,
        &code_challenge,
        "S256",
        Some("mcp:profile:read"),
        Some(&canonical),
    )
    .await;
    assert_eq!(first.status(), StatusCode::FOUND);
    let replay = oauth_authorize_with_mcp(
        ctx,
        &realm_id,
        MCP_CLIENT_ID,
        MCP_TEST_REDIRECT_URI,
        &replay_state,
        &code_challenge,
        "S256",
        Some("mcp:profile:read"),
        Some(&canonical),
    )
    .await;
    assert_eq!(
        replay.status(),
        StatusCode::BAD_REQUEST,
        "a pending state must not be re-seeded"
    );
    let error: Value = response_json(replay).await;
    assert!(
        error["message"]
            .as_str()
            .is_some_and(|m| m.contains("state")),
        "replay rejection must mention the state, got {error}"
    );

    let admin_token = setup_admin_session(ctx, "mcp-authorize-nonmcp@test.com").await;
    let create_response = create_client_app_with_redirect_uris(
        ctx,
        &realm_id,
        &admin_token,
        "mcp-nonmcp-app",
        "MCP NonMCP App",
        &["https://nonmcpapp.com/callback"],
    )
    .await;
    assert_eq!(create_response.status(), 201);
    let response = oauth_authorize_with_mcp(
        ctx,
        &realm_id,
        "mcp-nonmcp-app",
        "https://nonmcpapp.com/callback",
        &generate_state(),
        &code_challenge,
        "S256",
        None,
        Some(&canonical),
    )
    .await;
    assert_eq!(
        response.status(),
        StatusCode::FOUND,
        "a manual client with a resource enters the MCP-class flow (DEC-004)"
    );
    let location = response
        .headers()
        .get(axum::http::header::LOCATION)
        .and_then(|value| value.to_str().ok())
        .expect("authorize redirect location")
        .to_string();
    assert!(
        location.starts_with(&format!("/{realm_id}/auth/consent?")),
        "the manual client lands on the consent page, got: {location}"
    );
}

// US-MCP-001
// Token-side binding: the code's resource binding must be repeated (audience smuggling → invalid_target); PKCE/binding failures are invalid_grant; granted scope echoed stable-sorted.
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_mcp_token_exchange_contract(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    ensure_mcp_client_enabled(ctx).await;
    let canonical = mcp_canonical_resource(ctx, &realm_id);

    let email = "mcp-token-user@test.com";
    let password = "password123";
    let _user_id = create_test_user(ctx, email, password).await;

    let (code, code_verifier) =
        mcp_password_login_to_code(ctx, &realm_id, email, password, Some("mcp:profile:read")).await;

    let response = oauth_token_exchange_with_resource(
        ctx,
        &realm_id,
        &code,
        MCP_TEST_REDIRECT_URI,
        MCP_CLIENT_ID,
        &code_verifier,
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let error: Value = response_json(response).await;
    assert_eq!(
        error["error"].as_str(),
        Some("invalid_target"),
        "omitting the resource at exchange must be invalid_target"
    );

    let (code, code_verifier) =
        mcp_password_login_to_code(ctx, &realm_id, email, password, Some("mcp:profile:read")).await;
    let response = oauth_token_exchange_with_resource(
        ctx,
        &realm_id,
        &code,
        MCP_TEST_REDIRECT_URI,
        MCP_CLIENT_ID,
        &code_verifier,
        Some(&mcp_canonical_resource(ctx, "other-realm")),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let error: Value = response_json(response).await;
    assert_eq!(
        error["error"].as_str(),
        Some("invalid_target"),
        "a mismatched resource must be invalid_target"
    );

    let (code, _code_verifier) =
        mcp_password_login_to_code(ctx, &realm_id, email, password, Some("mcp:profile:read")).await;
    let wrong_verifier = generate_code_verifier();
    let response = oauth_token_exchange_with_resource(
        ctx,
        &realm_id,
        &code,
        MCP_TEST_REDIRECT_URI,
        MCP_CLIENT_ID,
        &wrong_verifier,
        Some(&canonical),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let error: Value = response_json(response).await;
    assert_eq!(
        error["error"].as_str(),
        Some("invalid_grant"),
        "a PKCE verifier mismatch must be invalid_grant on the MCP grant surface"
    );

    let (code, code_verifier) =
        mcp_password_login_to_code(ctx, &realm_id, email, password, Some("mcp:profile:read")).await;
    let response = oauth_token_exchange_with_resource(
        ctx,
        &realm_id,
        &code,
        "http://127.0.0.1:1/callback",
        MCP_CLIENT_ID,
        &code_verifier,
        Some(&canonical),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let error: Value = response_json(response).await;
    assert_eq!(
        error["error"].as_str(),
        Some("invalid_grant"),
        "the code stays bound to its exact redirect URI (port included)"
    );

    let (code, code_verifier) = mcp_password_login_to_code(
        ctx,
        &realm_id,
        email,
        password,
        Some("mcp:subscriptions:read mcp:profile:read mcp:points:read mcp:transactions:read"),
    )
    .await;
    let response = oauth_token_exchange_with_resource(
        ctx,
        &realm_id,
        &code,
        MCP_TEST_REDIRECT_URI,
        MCP_CLIENT_ID,
        &code_verifier,
        Some(&canonical),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = response_json(response).await;
    assert_eq!(
        body["scope"].as_str(),
        Some("mcp:points:read mcp:profile:read mcp:subscriptions:read mcp:transactions:read"),
        "the granted scope must be echoed in stable-sorted order"
    );

    let response = oauth_token_exchange_with_resource(
        ctx,
        &realm_id,
        &code,
        MCP_TEST_REDIRECT_URI,
        MCP_CLIENT_ID,
        &code_verifier,
        Some(&canonical),
    )
    .await;
    assert_eq!(
        response.status(),
        StatusCode::BAD_REQUEST,
        "a consumed code must never exchange twice"
    );
    let error: Value = response_json(response).await;
    assert_eq!(
        error["error"].as_str(),
        Some("invalid_grant"),
        "the MCP grant surface must answer replay with the RFC 6749 error body, got {error}"
    );

    let (code, code_verifier) =
        mcp_password_login_to_code(ctx, &realm_id, email, password, None).await;
    let response = oauth_token_exchange_with_resource(
        ctx,
        &realm_id,
        &code,
        MCP_TEST_REDIRECT_URI,
        MCP_CLIENT_ID,
        &code_verifier,
        Some(&canonical),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = response_json(response).await;
    assert_eq!(
        body["scope"].as_str(),
        Some("mcp:profile:read"),
        "an absent MCP scope must normalize to the profile-read minimum"
    );

    let (code, code_verifier) =
        mcp_password_login_to_code(ctx, &realm_id, email, password, Some("")).await;
    let response = oauth_token_exchange_with_resource(
        ctx,
        &realm_id,
        &code,
        MCP_TEST_REDIRECT_URI,
        MCP_CLIENT_ID,
        &code_verifier,
        Some(&canonical),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = response_json(response).await;
    assert_eq!(
        body["scope"].as_str(),
        Some(""),
        "an explicitly empty MCP scope must grant the empty set, not the default"
    );

    let (code, code_verifier) = mcp_password_login_to_code(
        ctx,
        &realm_id,
        email,
        password,
        Some("mcp:profile:read mcp:points:read"),
    )
    .await;
    let response = oauth_token_exchange_form_with_resource(
        ctx,
        &realm_id,
        &code,
        MCP_TEST_REDIRECT_URI,
        MCP_CLIENT_ID,
        &code_verifier,
        Some(&canonical),
    )
    .await;
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "standard clients POST form-encoded per RFC 6749 §4.1.3 — must be equivalent"
    );
    let cache_control = response
        .headers()
        .get("cache-control")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let body: Value = response_json(response).await;
    assert_eq!(
        body["scope"].as_str(),
        Some("mcp:points:read mcp:profile:read")
    );
    assert_eq!(cache_control.as_deref(), Some("no-store"));
}

// US-MCP-001
// Main V2 chain: authorize-time resource/scope must survive state → code → token (only copied from server-side pending state; any dropped hop = audience-less/over-scoped token).
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_mcp_v2_password_login_preserves_resource_and_scope(
    ctx: &mut SchemaTestContext,
) {
    let realm_id = ctx._realm_id.clone();
    ensure_mcp_client_enabled(ctx).await;

    let email = "mcp-v2-password@test.com";
    let password = "password123";
    let _user_id = create_test_user(ctx, email, password).await;

    let (auth_code, code_verifier) = mcp_password_login_to_code(
        ctx,
        &realm_id,
        email,
        password,
        Some("mcp:points:read mcp:profile:read"),
    )
    .await;

    let response = oauth_token_exchange_with_resource(
        ctx,
        &realm_id,
        &auth_code,
        MCP_TEST_REDIRECT_URI,
        MCP_CLIENT_ID,
        &code_verifier,
        Some(&mcp_canonical_resource(ctx, &realm_id)),
    )
    .await;
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "the password entrance's code must exchange against the canonical resource"
    );
    let body: Value = response_json(response).await;
    assert_eq!(
        body["scope"].as_str(),
        Some("mcp:points:read mcp:profile:read"),
        "the authorized scope set must survive login and exchange unchanged"
    );
}

// US-MCP-001
// TOTP handoff must not lose the pending MCP transaction — the temp session carries the OAuth context; the post-verify code still binds resource/scope.
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_mcp_v2_totp_login_preserves_resource_and_scope(ctx: &mut SchemaTestContext) {
    unsafe {
        std::env::set_var("TOTP_SECRET_KEY", "test_key_32_bytes_long_1234567890");
    }
    let realm_id = ctx._realm_id.clone();
    ensure_mcp_client_enabled(ctx).await;
    setup_realm_totp_config(ctx, true, false).await;

    let email = "mcp-v2-totp@test.com";
    let password = "password123";
    let _user_id = create_test_user(ctx, email, password).await;
    let session_token = login_user(ctx, email, password).await;
    let totp_secret = enable_totp_for_user(ctx, &session_token, password).await;

    let code_verifier = generate_code_verifier();
    let code_challenge = compute_code_challenge(&code_verifier);
    let state = generate_state();
    let authorize = oauth_authorize_with_mcp(
        ctx,
        &realm_id,
        MCP_CLIENT_ID,
        MCP_TEST_REDIRECT_URI,
        &state,
        &code_challenge,
        "S256",
        Some("mcp:profile:read mcp:transactions:read"),
        Some(&mcp_canonical_resource(ctx, &realm_id)),
    )
    .await;
    assert_eq!(authorize.status(), StatusCode::FOUND);

    let login = login_with_oauth(
        ctx,
        &realm_id,
        email,
        password,
        MCP_CLIENT_ID,
        MCP_TEST_REDIRECT_URI,
        &state,
    )
    .await;
    assert_eq!(login.status(), StatusCode::OK);
    let login_json: Value = response_json(login).await;
    assert_eq!(
        login_json["requiresTotp"].as_bool(),
        Some(true),
        "the TOTP user must be routed to the second factor"
    );
    let temp_token = login_json["tempToken"]
        .as_str()
        .expect("TOTP branch must issue a temp token")
        .to_string();

    let totp_code = generate_totp_code(&totp_secret);
    let verify = verify_totp_with_oauth(ctx, &realm_id, &temp_token, &totp_code).await;
    assert_eq!(verify.status(), StatusCode::OK);
    // Deferred consent: TOTP completion hands back the session plus the
    // consent page; approve the consent with that session to mint the code.
    let verify_json: Value = response_json(verify).await;
    let verify_session = verify_json["accessToken"]
        .as_str()
        .expect("TOTP completion carries the deferred-consent session");
    let auth_code = crate::tests::helpers::oauth_pkce_helpers::approve_consent(
        ctx,
        &realm_id,
        verify_session,
        MCP_CLIENT_ID,
        MCP_TEST_REDIRECT_URI,
        &state,
    )
    .await;

    exchange_mcp_code_and_assert(
        ctx,
        &realm_id,
        &auth_code,
        MCP_TEST_REDIRECT_URI,
        &code_verifier,
        "mcp:profile:read mcp:transactions:read",
    )
    .await;
}

// US-MCP-001
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_mcp_v2_ldap_login_preserves_resource_and_scope(ctx: &mut SchemaTestContext) {
    enable_ldap(ctx).await;
    let realm_id = ctx._realm_id.clone();
    ensure_mcp_client_enabled(ctx).await;

    let email = format!("mcp-v2-ldap-{}@test.com", uuid::Uuid::now_v7());
    let user_id = create_test_user(ctx, &email, "password123").await;
    let dn = "uid=mcp-v2,dc=example,dc=com";
    sqlx::query(
        "INSERT INTO provider (id, realm_id, type, open_id, user_id, created_at, updated_at)
         VALUES ($1, $2, 'ldap', $3, $4, NOW(), NOW())",
    )
    .bind(uuid::Uuid::now_v7())
    .bind(&realm_id)
    .bind(dn)
    .bind(user_id)
    .execute(&ctx._app_state.pool)
    .await
    .expect("failed to link the LDAP DN");

    let code_verifier = generate_code_verifier();
    let code_challenge = compute_code_challenge(&code_verifier);
    let state = generate_state();
    let authorize = oauth_authorize_with_mcp(
        ctx,
        &realm_id,
        MCP_CLIENT_ID,
        MCP_TEST_REDIRECT_URI,
        &state,
        &code_challenge,
        "S256",
        Some("mcp:subscriptions:read mcp:profile:read"),
        Some(&mcp_canonical_resource(ctx, &realm_id)),
    )
    .await;
    assert_eq!(authorize.status(), StatusCode::FOUND);

    let mock = mock_dir(one_mock_user("mcp-v2", dn, Some(&email), "corp-pw-1"));
    let login = ldap_login_ext(
        ctx,
        &mock,
        "mcp-v2",
        "corp-pw-1",
        None,
        json!({
            "oauthClientId": MCP_CLIENT_ID,
            "redirectUri": MCP_TEST_REDIRECT_URI,
            "state": state,
        }),
    )
    .await;
    assert_eq!(login.status(), StatusCode::OK);
    // Deferred consent: the LDAP entrance hands back the session plus the
    // consent page; approve the consent with that session to mint the code.
    let login_json: Value = response_json(login).await;
    let login_session = login_json["accessToken"]
        .as_str()
        .expect("LDAP entrance carries the deferred-consent session");
    let auth_code = crate::tests::helpers::oauth_pkce_helpers::approve_consent(
        ctx,
        &realm_id,
        login_session,
        MCP_CLIENT_ID,
        MCP_TEST_REDIRECT_URI,
        &state,
    )
    .await;

    exchange_mcp_code_and_assert(
        ctx,
        &realm_id,
        &auth_code,
        MCP_TEST_REDIRECT_URI,
        &code_verifier,
        "mcp:profile:read mcp:subscriptions:read",
    )
    .await;
}

// US-MCP-001
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_mcp_v2_passkey_login_preserves_resource_and_scope(
    ctx: &mut SchemaTestContext,
) {
    unsafe {
        std::env::set_var("RP_ID", "localhost");
        std::env::set_var("RP_ORIGIN", RP_ORIGIN);
    }
    let realm_id = ctx._realm_id.clone();
    ensure_mcp_client_enabled(ctx).await;
    setup_realm_passkey_config(ctx, &realm_id, true).await;

    let email = "mcp-v2-passkey@test.com";
    let password = "password123";
    let user_id = create_test_user(ctx, email, password).await;
    let session_token = login_user(ctx, email, password).await;
    let mut authenticator = Es256Authenticator::new();
    register_one_passkey(
        ctx,
        &session_token,
        &user_id.to_string(),
        password,
        None,
        &mut authenticator,
    )
    .await;

    let code_verifier = generate_code_verifier();
    let code_challenge = compute_code_challenge(&code_verifier);
    let state = generate_state();
    let authorize = oauth_authorize_with_mcp(
        ctx,
        &realm_id,
        MCP_CLIENT_ID,
        MCP_TEST_REDIRECT_URI,
        &state,
        &code_challenge,
        "S256",
        Some("mcp:points:read mcp:profile:read"),
        Some(&mcp_canonical_resource(ctx, &realm_id)),
    )
    .await;
    assert_eq!(authorize.status(), StatusCode::FOUND);

    let options_request = axum::http::Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{realm_id}/login/passkey/options"))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "9.9.9.9")
        .body(axum::body::Body::from(
            json!({
                "clientId": ctx._client_id,
                "turnstileToken": "dummy",
                "oauth": {
                    "clientId": MCP_CLIENT_ID,
                    "redirectUri": MCP_TEST_REDIRECT_URI,
                    "state": state,
                }
            })
            .to_string(),
        ))
        .unwrap();
    let response = ctx
        .create_unified_test_router()
        .oneshot(options_request)
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let options_body: Value = response_json(response).await;
    let auth_token = options_body["authToken"]
        .as_str()
        .expect("passkey options must return authToken")
        .to_string();

    let assertion = authenticator.authenticate(&options_body["options"], RP_ORIGIN);
    let verify_request = axum::http::Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{realm_id}/login/passkey/verify"))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "9.9.9.9")
        .body(axum::body::Body::from(
            json!({ "authToken": auth_token, "assertion": assertion }).to_string(),
        ))
        .unwrap();
    let response = ctx
        .create_unified_test_router()
        .oneshot(verify_request)
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    // Deferred consent: the passkey entrance hands back the session plus
    // the consent page; approve the consent with that session to mint the
    // code.
    let verify_json: Value = response_json(response).await;
    let verify_session = verify_json["accessToken"]
        .as_str()
        .expect("passkey entrance carries the deferred-consent session");
    let auth_code = crate::tests::helpers::oauth_pkce_helpers::approve_consent(
        ctx,
        &realm_id,
        verify_session,
        MCP_CLIENT_ID,
        MCP_TEST_REDIRECT_URI,
        &state,
    )
    .await;

    exchange_mcp_code_and_assert(
        ctx,
        &realm_id,
        &auth_code,
        MCP_TEST_REDIRECT_URI,
        &code_verifier,
        "mcp:points:read mcp:profile:read",
    )
    .await;
}

// US-MCP-001
// Social entrance consumes the same pending state through typed DownstreamAuthorizationState; the issued code carries the MCP resource/scope (Google identity simulated via shared wiremock JWKS; email-matched pre-existing account).
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_mcp_v2_google_one_tap_preserves_resource_and_scope(
    ctx: &mut SchemaTestContext,
) {
    sqlx::query(
        "INSERT INTO oauth_provider_config (id, realm_id, provider_type, client_id, client_secret, scopes, enabled)
         VALUES ($1, $2, 'google', 'google-test-client-id', 'google-test-client-secret',
                 ARRAY['openid', 'email', 'profile'], true)
         ON CONFLICT (realm_id, provider_type)
         DO UPDATE SET enabled = true",
    )
    .bind(uuid::Uuid::now_v7())
    .bind(&ctx._realm_id)
    .execute(&ctx._app_state.pool)
    .await
    .expect("failed to seed enabled Google provider config");

    let realm_id = ctx._realm_id.clone();
    ensure_mcp_client_enabled(ctx).await;

    let email = format!("mcp-v2-social-{}@test.com", uuid::Uuid::now_v7());
    let _user_id = create_test_user(ctx, &email, "password123").await;

    let jwks = spawn_default_jwks().await;
    let jwks_url = full_jwks_url(&jwks.0.uri());

    let code_verifier = generate_code_verifier();
    let code_challenge = compute_code_challenge(&code_verifier);
    let state = generate_state();
    let authorize = oauth_authorize_with_mcp(
        ctx,
        &realm_id,
        MCP_CLIENT_ID,
        MCP_TEST_REDIRECT_URI,
        &state,
        &code_challenge,
        "S256",
        Some("mcp:profile:read mcp:points:read"),
        Some(&mcp_canonical_resource(ctx, &realm_id)),
    )
    .await;
    assert_eq!(authorize.status(), StatusCode::FOUND);

    let id_token = mint_test_google_id_token(&MintIdTokenOpts {
        sub: format!("mcp-v2-social-{}", uuid::Uuid::now_v7()),
        email: email.clone(),
        ..Default::default()
    });
    let request = axum::http::Request::builder()
        .method("POST")
        .uri(format!("/api/oauth/{realm_id}/google/one-tap"))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "5.5.5.5")
        .body(axum::body::Body::from(
            json!({
                "credential": id_token,
                "nonce":"gis-attempt",
                "clientId": MCP_CLIENT_ID,
                "downstreamState": state,
            })
            .to_string(),
        ))
        .unwrap();
    let response = ctx
        .create_unified_test_router_with_state(|s| {
            s.google_jwks_url = jwks_url.to_string();
        })
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "the social entrance must accept the verified Google identity"
    );
    // Deferred consent: the one-tap entrance hands back the session plus
    // the consent page; approve the consent with that session to mint the
    // code.
    let body: Value = response_json(response).await;
    let tap_session = body["accessToken"]
        .as_str()
        .expect("one-tap downstream mode carries the deferred-consent session");
    let auth_code = crate::tests::helpers::oauth_pkce_helpers::approve_consent(
        ctx,
        &realm_id,
        tap_session,
        MCP_CLIENT_ID,
        MCP_TEST_REDIRECT_URI,
        &state,
    )
    .await;

    exchange_mcp_code_and_assert(
        ctx,
        &realm_id,
        &auth_code,
        MCP_TEST_REDIRECT_URI,
        &code_verifier,
        "mcp:points:read mcp:profile:read",
    )
    .await;
}
