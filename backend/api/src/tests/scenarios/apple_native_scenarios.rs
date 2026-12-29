use crate::tests::helpers::apple_native_helpers::{
    MintAppleIdTokenOpts, full_apple_jwks_url, mint_test_apple_id_token, spawn_apple_default_jwks,
    spawn_apple_wiremock_jwks, test_kid, wrong_keypair,
};
use crate::tests::helpers::oauth_pkce_helpers::{
    compute_code_challenge, extract_auth_code_from_redirect, generate_code_verifier,
    oauth_token_exchange,
};
use crate::tests::response_json;
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use serde_json::{Value, json};
use test_context::test_context;
use tower::ServiceExt;

// Mirrors OAUTH_STATE_TTL_SECONDS so the seeded downstream state matches production TTL semantics.
// so the downstream-state seed below matches production TTL semantics.
const OAUTH_STATE_TTL_SECONDS: u64 = 300;

/// Seeds an enabled Apple provider config; client_id is apple-test-client-id so test-minted tokens' aud validates.
/// `google_one_tap_scenarios.rs` direct-SQL seeding pattern). `client_id`
/// is `apple-test-client-id` so test identity tokens minted with the same
/// `aud` will validate.
async fn enable_apple_provider(ctx: &TestContext) {
    sqlx::query(
        "INSERT INTO oauth_provider_config (id, realm_id, provider_type, client_id, client_secret, scopes, enabled)
         VALUES ($1, $2, 'apple', 'apple-test-client-id', 'apple-test-client-secret',
                 ARRAY['email', 'name'], true)
         ON CONFLICT (realm_id, provider_type)
         DO UPDATE SET client_id = EXCLUDED.client_id,
                       client_secret = EXCLUDED.client_secret,
                       scopes = EXCLUDED.scopes,
                       enabled = true",
    )
    .bind(uuid::Uuid::now_v7())
    .bind(&ctx._realm_id)
    .execute(&ctx._app_state.pool)
    .await
    .expect("failed to seed enabled Apple provider config");
}

/// Enables realm registration policy; without it OAuth auto-provisioning is rejected with 409.
/// accounts is permitted (mirrors `email_otp_send_verify_scenarios.rs` /
/// `client_app_turnstile_scenarios.rs`). Without this, `find_or_create_user`
/// rejects new-account creation with HTTP 409.
async fn enable_registration(ctx: &TestContext) {
    sqlx::query(
        "INSERT INTO realm_config (realm_id, config_type, config_key, config_value, enabled)
         VALUES ($1, 'registration', 'enabled', 'true', true)
         ON CONFLICT (realm_id, config_type, config_key)
         DO UPDATE SET config_value = 'true', enabled = true",
    )
    .bind(&ctx._realm_id)
    .execute(&ctx._app_state.pool)
    .await
    .expect("failed to enable registration");
}

/// POST apple/native-login; jwks_url overrides the JWKS source on a private owned AppState copy (ctx.app_state untouched).
///
/// `jwks_url` overrides the Apple native handler's JWKS source on a private
/// owned `AppState` copy (via `create_unified_test_router_with_state`) so the
/// request drives signature verification against the scenario's wiremock JWKS
/// rather than the real Apple endpoint. The shared `ctx.app_state` is
/// untouched. Caller owns the response.
async fn post_apple_native(
    ctx: &TestContext,
    jwks_url: &str,
    identity_token: &str,
    client_id: &str,
    downstream_state: Option<&str>,
) -> axum::response::Response {
    let mut payload = json!({
        "identityToken": identity_token,
        "clientId": client_id,
    });
    if let Some(ds) = downstream_state {
        payload["downstreamState"] = json!(ds);
    }
    let request = Request::builder()
        .method("POST")
        .uri(format!("/api/oauth/{}/apple/native-login", ctx._realm_id))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "5.5.5.5")
        .body(Body::from(payload.to_string()))
        .unwrap();
    ctx.create_unified_test_router_with_state(|s| {
        s.apple_jwks_url = jwks_url.to_string();
    })
    .oneshot(request)
    .await
    .unwrap()
}

/// Seeds oauth:state:{state} in Redis with the production DownstreamAuthorizationState shape; returns the matching PKCE code_verifier.
/// `DownstreamAuthorizationState` JSON shape (mirrors production
/// `backend/api-oauth/src/helper.rs` + the `issue_downstream_authorization_code`
/// reader). Returns the PKCE `code_verifier` that matches the stored
/// `code_challenge`, so the scenario can subsequently exchange the issued
/// `ac_*` code via `/token`.
async fn seed_downstream_state(
    ctx: &TestContext,
    downstream_state: &str,
    client_id: &str,
    redirect_uri: &str,
) -> String {
    let code_verifier = generate_code_verifier();
    let code_challenge = compute_code_challenge(&code_verifier);
    let state_value = json!({
        "client_id": client_id,
        "realm_id": ctx._realm_id,
        "redirect_uri": redirect_uri,
        "code_challenge": code_challenge,
    })
    .to_string();

    let conn = &ctx._app_state.cache;
    conn.set_ex(
        &format!("oauth:state:{downstream_state}"),
        state_value.into_bytes(),
        OAUTH_STATE_TTL_SECONDS,
    )
    .await
    .expect("failed to seed downstream oauth state");
    code_verifier
}

/// Production table is `provider` with columns `type`/`open_id` (migration 0001_core.sql:63).
/// `sub`) for the test Realm. The production table is `provider` with column
/// `type` (not `provider_type`) and `open_id` — see migration 0001_core.sql:63.
async fn count_provider_links_by_open_id(ctx: &TestContext, provider_user_id: &str) -> i64 {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM provider
         WHERE realm_id = $1 AND type = 'apple' AND open_id = $2",
    )
    .bind(&ctx._realm_id)
    .bind(provider_user_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .unwrap_or(0)
}

/// US-AL-001
#[test_context(TestContext)]
#[tokio::test]
async fn apple_native_creates_new_user_and_returns_token_family(ctx: &mut TestContext) {
    enable_apple_provider(ctx).await;
    enable_registration(ctx).await;
    // user has no consent rows, but the social entrance deems consent at the
    // callback (covered by the One Tap deemed-consent scenario), so the
    // platform-default agreements can stay deployed without gating this
    // session.
    let jwks = spawn_apple_default_jwks().await;
    let jwks_url = full_apple_jwks_url(&jwks.0.uri());

    let apple_sub = format!("apple-newuser-{}", uuid::Uuid::now_v7());
    let id_token = mint_test_apple_id_token(&MintAppleIdTokenOpts {
        sub: apple_sub.clone(),
        ..Default::default()
    });

    let resp = post_apple_native(ctx, &jwks_url, &id_token, &ctx._client_id, None).await;
    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "direct-session mode must return 200 for a fresh Apple sub"
    );
    let (resp, token) = crate::tests::extract_bearer_token(resp).await;
    assert!(
        token.is_some(),
        "Apple native direct-session must issue a non-empty Bearer accessToken"
    );

    let body: Value = response_json(resp).await;
    assert_eq!(body["tokenType"], "Bearer");
    assert!(
        body["refreshToken"].as_str().is_some(),
        "response must include refreshToken"
    );
    assert!(
        body["expiresIn"].as_u64().is_some(),
        "response must include expiresIn"
    );
    let user_id_str = body["userId"]
        .as_str()
        .expect("response must include userId");
    let user_id = uuid::Uuid::parse_str(user_id_str).expect("userId must be a valid UUID");

    let user_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM account WHERE realm_id = $1 AND id = $2")
            .bind(&ctx._realm_id)
            .bind(user_id)
            .fetch_one(&ctx._app_state.pool)
            .await
            .unwrap();
    assert_eq!(
        user_count, 1,
        "Apple native must create exactly one account"
    );

    let link_count = count_provider_links_by_open_id(ctx, &apple_sub).await;
    assert_eq!(
        link_count, 1,
        "Apple native must create exactly one provider link to Apple"
    );
}

/// US-AL-003
#[test_context(TestContext)]
#[tokio::test]
async fn apple_native_matches_existing_user_by_open_id(ctx: &mut TestContext) {
    enable_apple_provider(ctx).await;
    enable_registration(ctx).await;
    let jwks = spawn_apple_default_jwks().await;
    let jwks_url = full_apple_jwks_url(&jwks.0.uri());

    let apple_sub = format!("apple-returning-{}", uuid::Uuid::now_v7());
    let email = format!("apple-return-{}@test.com", uuid::Uuid::now_v7());

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // Use distinct iat/exp so both tokens are unique JWTs even when minted within
    // the same second; apple_native_login enforces one-time replay protection.
    let first_token = mint_test_apple_id_token(&MintAppleIdTokenOpts {
        sub: apple_sub.clone(),
        email: Some(email.clone()),
        iat: now.saturating_sub(60),
        exp: now + 3540,
        ..Default::default()
    });
    let first_resp = post_apple_native(ctx, &jwks_url, &first_token, &ctx._client_id, None).await;
    assert_eq!(first_resp.status(), StatusCode::OK);
    let first_body: Value = response_json(first_resp).await;
    let first_user_id = first_body["userId"]
        .as_str()
        .expect("first login must return userId")
        .to_string();

    let second_token = mint_test_apple_id_token(&MintAppleIdTokenOpts {
        sub: apple_sub.clone(),
        email: Some(email.clone()),
        iat: now,
        exp: now + 3600,
        ..Default::default()
    });
    let second_resp = post_apple_native(ctx, &jwks_url, &second_token, &ctx._client_id, None).await;
    assert_eq!(
        second_resp.status(),
        StatusCode::OK,
        "second Apple native login with the same sub must succeed"
    );
    let second_body: Value = response_json(second_resp).await;
    let second_user_id = second_body["userId"]
        .as_str()
        .expect("second login must return userId")
        .to_string();
    assert_eq!(
        second_user_id, first_user_id,
        "Apple native must reuse the same user_id for the same Apple sub"
    );

    let user_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM account WHERE realm_id = $1 AND email = $2")
            .bind(&ctx._realm_id)
            .bind(&email)
            .fetch_one(&ctx._app_state.pool)
            .await
            .unwrap();
    assert_eq!(
        user_count, 1,
        "no duplicate account on second Apple native login"
    );

    let link_count = count_provider_links_by_open_id(ctx, &apple_sub).await;
    assert_eq!(
        link_count, 1,
        "no duplicate provider link on second Apple native login"
    );
}

/// US-AL-003
#[test_context(TestContext)]
#[tokio::test]
async fn apple_native_matches_existing_user_by_email(ctx: &mut TestContext) {
    enable_apple_provider(ctx).await;
    let jwks = spawn_apple_default_jwks().await;
    let jwks_url = full_apple_jwks_url(&jwks.0.uri());

    let email = format!("apple-email-{}@test.com", uuid::Uuid::now_v7());
    let existing_user_id = uuid::Uuid::now_v7();
    sqlx::query(
        "INSERT INTO account (id, realm_id, email, password, status)
         VALUES ($1, $2, $3, '$2a$12$dummy_password_hash', 1)",
    )
    .bind(existing_user_id)
    .bind(&ctx._realm_id)
    .bind(&email)
    .execute(&ctx._app_state.pool)
    .await
    .unwrap();

    let apple_sub = format!("apple-emailmatch-{}", uuid::Uuid::now_v7());
    let id_token = mint_test_apple_id_token(&MintAppleIdTokenOpts {
        sub: apple_sub.clone(),
        email: Some(email.clone()),
        ..Default::default()
    });

    let resp = post_apple_native(ctx, &jwks_url, &id_token, &ctx._client_id, None).await;
    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "Apple native with a matching email must link to the existing account"
    );
    let body: Value = response_json(resp).await;
    let returned_user_id = body["userId"]
        .as_str()
        .expect("Apple native email-match must return userId");

    assert_eq!(
        returned_user_id,
        existing_user_id.to_string(),
        "Apple native must bind to the pre-existing email/password account, not create a new one"
    );

    let user_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM account WHERE realm_id = $1 AND email = $2")
            .bind(&ctx._realm_id)
            .bind(&email)
            .fetch_one(&ctx._app_state.pool)
            .await
            .unwrap();
    assert_eq!(user_count, 1, "no duplicate account for email match");

    let link_count = count_provider_links_by_open_id(ctx, &apple_sub).await;
    assert_eq!(
        link_count, 1,
        "an Apple provider link must be created on the existing account"
    );
}

/// Downstream mode: records deemed consent for the fresh user and issues the ac_* code in the SAME response (no consentRequired detour).
/// US-AL-002
#[test_context(TestContext)]
#[tokio::test]
async fn apple_native_downstream_mode_issues_authorization_code(ctx: &mut TestContext) {
    enable_apple_provider(ctx).await;
    enable_registration(ctx).await;
    let jwks = spawn_apple_default_jwks().await;
    let jwks_url = full_apple_jwks_url(&jwks.0.uri());

    let apple_sub = format!("apple-downstream-{}", uuid::Uuid::now_v7());
    let id_token = mint_test_apple_id_token(&MintAppleIdTokenOpts {
        sub: apple_sub.clone(),
        ..Default::default()
    });

    // Downstream client_id must be a registered enabled ClientApp (reuse the pre-seeded first-party app);
    // redirect_uri must satisfy the first-party gate: exactly http://localhost:8080/callback.
    let downstream_oauth_client_id = ctx._client_id.clone();
    let redirect_uri = "http://localhost:8080/callback";
    let downstream_state = format!("ds-{}", uuid::Uuid::now_v7());
    let code_verifier = seed_downstream_state(
        ctx,
        &downstream_state,
        &downstream_oauth_client_id,
        redirect_uri,
    )
    .await;

    let resp = post_apple_native(
        ctx,
        &jwks_url,
        &id_token,
        &downstream_oauth_client_id,
        Some(&downstream_state),
    )
    .await;
    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "downstream mode with a valid downstreamState must return 200"
    );
    let body: Value = response_json(resp).await;
    assert!(
        !body
            .as_object()
            .expect("downstream body must be an object")
            .contains_key("consentRequired"),
        "deemed consent must not detour the downstream code issuance"
    );
    let redirect_uri_resp = body["redirectUri"]
        .as_str()
        .expect("downstream mode must return redirectUri directly");

    let auth_code = extract_auth_code_from_redirect(redirect_uri_resp)
        .expect("redirectUri must carry an authorization code");
    assert!(
        auth_code.starts_with("ac_"),
        "downstream auth code must use the ac_ prefix; got {auth_code}"
    );

    let token_resp = oauth_token_exchange(
        ctx,
        &ctx._realm_id,
        "authorization_code",
        &auth_code,
        redirect_uri,
        &downstream_oauth_client_id,
        &code_verifier,
    )
    .await;
    assert_eq!(
        token_resp.status(),
        StatusCode::OK,
        "the downstream ac_ code must exchange for an access token via /token with the correct PKCE verifier"
    );
    let token_body: Value = response_json(token_resp).await;
    assert!(
        token_body["access_token"].as_str().is_some(),
        "/token exchange must return access_token"
    );
}

/// US-AL-002
#[test_context(TestContext)]
#[tokio::test]
async fn apple_native_rejects_invalid_signature(ctx: &mut TestContext) {
    enable_apple_provider(ctx).await;
    let jwks = spawn_apple_default_jwks().await;
    let jwks_url = full_apple_jwks_url(&jwks.0.uri());

    // Sign with the wrong keypair but keep kid pointing at the served JWKS: JWK is found, signature fails.
    let wrong_pem = wrong_keypair().private_key_pem.clone();
    let id_token = mint_test_apple_id_token(&MintAppleIdTokenOpts {
        sub: format!("apple-badsig-{}", uuid::Uuid::now_v7()),
        override_private_key_pem: Some(wrong_pem),
        ..Default::default()
    });

    let resp = post_apple_native(ctx, &jwks_url, &id_token, &ctx._client_id, None).await;
    assert_eq!(
        resp.status(),
        StatusCode::UNAUTHORIZED,
        "an identity token whose signature does not match the JWK must be rejected with 401"
    );
    let _: Value = response_json(resp).await;
}

/// US-AL-002
#[test_context(TestContext)]
#[tokio::test]
async fn apple_native_rejects_expired_token(ctx: &mut TestContext) {
    enable_apple_provider(ctx).await;
    let jwks = spawn_apple_default_jwks().await;
    let jwks_url = full_apple_jwks_url(&jwks.0.uri());

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let id_token = mint_test_apple_id_token(&MintAppleIdTokenOpts {
        sub: format!("apple-expired-{}", uuid::Uuid::now_v7()),
        iat: now.saturating_sub(7200),
        exp: now.saturating_sub(3600),
        ..Default::default()
    });

    let resp = post_apple_native(ctx, &jwks_url, &id_token, &ctx._client_id, None).await;
    assert_eq!(
        resp.status(),
        StatusCode::UNAUTHORIZED,
        "an expired identity token must be rejected with 401"
    );
    let _: Value = response_json(resp).await;
}

/// US-AL-002
#[test_context(TestContext)]
#[tokio::test]
async fn apple_native_rejects_audience_mismatch(ctx: &mut TestContext) {
    enable_apple_provider(ctx).await;
    let jwks = spawn_apple_default_jwks().await;
    let jwks_url = full_apple_jwks_url(&jwks.0.uri());

    let id_token = mint_test_apple_id_token(&MintAppleIdTokenOpts {
        sub: format!("apple-badaud-{}", uuid::Uuid::now_v7()),
        aud: "some-other-apple-client-id".to_string(),
        ..Default::default()
    });

    let resp = post_apple_native(ctx, &jwks_url, &id_token, &ctx._client_id, None).await;
    assert_eq!(
        resp.status(),
        StatusCode::UNAUTHORIZED,
        "an identity token whose aud does not match the realm's Apple client_id must be rejected with 401"
    );
    let _: Value = response_json(resp).await;
}

/// US-AL-002
#[test_context(TestContext)]
#[tokio::test]
async fn apple_native_rejects_when_apple_provider_not_configured(ctx: &mut TestContext) {
    sqlx::query(
        "DELETE FROM oauth_provider_config
         WHERE realm_id = $1 AND provider_type = 'apple'",
    )
    .bind(&ctx._realm_id)
    .execute(&ctx._app_state.pool)
    .await
    .unwrap();

    // Handler returns 404 before token verification when no provider is configured; the JWKS mock only satisfies the helper signature.
    let jwks = spawn_apple_default_jwks().await;
    let jwks_url = full_apple_jwks_url(&jwks.0.uri());
    let id_token = mint_test_apple_id_token(&MintAppleIdTokenOpts::default());

    let resp = post_apple_native(ctx, &jwks_url, &id_token, &ctx._client_id, None).await;
    assert_eq!(
        resp.status(),
        StatusCode::NOT_FOUND,
        "Apple native login on a realm without an enabled Apple provider must return 404"
    );
    let body: Value = response_json(resp).await;
    let message = body["message"].as_str().unwrap_or("");
    assert!(
        message.contains("Apple provider not configured or not enabled"),
        "404 message must be the exact production string; got {message:?}"
    );
}

/// JWKS endpoint 500 -> 503; must not silently downgrade to 401 or skip signature verification (PRD §4.2/§6).
#[test_context(TestContext)]
#[tokio::test]
async fn apple_native_returns_503_when_jwks_unreachable(ctx: &mut TestContext) {
    enable_apple_provider(ctx).await;

    // JWKS mock returns HTTP 500.
    let jwks = spawn_apple_wiremock_jwks(test_kid(), "", "", 500).await;
    let jwks_url = full_apple_jwks_url(&jwks.uri());

    let id_token = mint_test_apple_id_token(&MintAppleIdTokenOpts::default());

    let resp = post_apple_native(ctx, &jwks_url, &id_token, &ctx._client_id, None).await;
    assert_eq!(
        resp.status(),
        StatusCode::SERVICE_UNAVAILABLE,
        "JWKS unreachable must surface as 503, not silently downgrade to 401 or skip verification"
    );
    let body: Value = response_json(resp).await;
    let message = body["message"].as_str().unwrap_or("");
    assert!(
        message.contains("Upstream service unavailable"),
        "503 message must be the exact upstream-unavailable string; got {message:?}"
    );
}

/// No email claim + no provider record -> placeholder email {sub}@apple.placeholder (Apple omits email after first authorization).
/// US-AL-003, DEC-005
#[test_context(TestContext)]
#[tokio::test]
async fn apple_native_empty_email_creates_with_placeholder(ctx: &mut TestContext) {
    enable_apple_provider(ctx).await;
    enable_registration(ctx).await;
    let jwks = spawn_apple_default_jwks().await;
    let jwks_url = full_apple_jwks_url(&jwks.0.uri());

    let apple_sub = format!("apple-noemail-{}", uuid::Uuid::now_v7());
    let id_token = mint_test_apple_id_token(&MintAppleIdTokenOpts {
        sub: apple_sub.clone(),
        email: None,
        email_verified: None,
        ..Default::default()
    });

    let resp = post_apple_native(ctx, &jwks_url, &id_token, &ctx._client_id, None).await;
    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "empty email + first-create must succeed via placeholder email (DEC-005)"
    );
    let body: Value = response_json(resp).await;
    let user_id_str = body["userId"]
        .as_str()
        .expect("placeholder-email creation must return userId");
    let user_id = uuid::Uuid::parse_str(user_id_str).expect("userId must be a valid UUID");

    // Handler builds verified=false but find_or_create_user does not persist it; OAuth accounts start status=0 (wait-verified).
    // Business guarantee under test: placeholder email + successful creation.
    let stored_email: String =
        sqlx::query_scalar("SELECT email FROM account WHERE realm_id = $1 AND id = $2")
            .bind(&ctx._realm_id)
            .bind(user_id)
            .fetch_one(&ctx._app_state.pool)
            .await
            .unwrap();
    assert_eq!(
        stored_email,
        format!("{apple_sub}@apple.placeholder"),
        "account.email must be the DEC-005 placeholder; got {stored_email}"
    );

    let link_count = count_provider_links_by_open_id(ctx, &apple_sub).await;
    assert_eq!(link_count, 1, "an Apple provider link must be created");
}

/// DEC-005: returning user (existing provider record) with no email is matched by open_id; no duplicate. US-AL-003.
#[test_context(TestContext)]
#[tokio::test]
async fn apple_native_empty_email_existing_user_matches_by_open_id(ctx: &mut TestContext) {
    enable_apple_provider(ctx).await;
    enable_registration(ctx).await;
    let jwks = spawn_apple_default_jwks().await;
    let jwks_url = full_apple_jwks_url(&jwks.0.uri());

    let apple_sub = format!("apple-relapse-{}", uuid::Uuid::now_v7());
    let first_token = mint_test_apple_id_token(&MintAppleIdTokenOpts {
        sub: apple_sub.clone(),
        email: Some(format!("apple-relapse-{}@test.com", uuid::Uuid::now_v7())),
        ..Default::default()
    });
    let first_resp = post_apple_native(ctx, &jwks_url, &first_token, &ctx._client_id, None).await;
    assert_eq!(first_resp.status(), StatusCode::OK);
    let first_body: Value = response_json(first_resp).await;
    let first_user_id = first_body["userId"]
        .as_str()
        .expect("first login must return userId")
        .to_string();

    let second_token = mint_test_apple_id_token(&MintAppleIdTokenOpts {
        sub: apple_sub.clone(),
        email: None,
        email_verified: None,
        ..Default::default()
    });
    let second_resp = post_apple_native(ctx, &jwks_url, &second_token, &ctx._client_id, None).await;
    assert_eq!(
        second_resp.status(),
        StatusCode::OK,
        "returning user with empty email must succeed by open_id match (DEC-005)"
    );
    let second_body: Value = response_json(second_resp).await;
    let second_user_id = second_body["userId"]
        .as_str()
        .expect("second login must return userId");
    assert_eq!(
        second_user_id, first_user_id,
        "empty-email returning user must reuse the same user_id"
    );

    let link_count = count_provider_links_by_open_id(ctx, &apple_sub).await;
    assert_eq!(
        link_count, 1,
        "no duplicate provider link on empty-email returning login"
    );
}

/// DEC-005: @privaterelay.appleid.com is a real deliverable mailbox — store as real email (not placeholder) to preserve email linkage. US-AL-001.
#[test_context(TestContext)]
#[tokio::test]
async fn apple_native_privaterelay_email_treated_as_real(ctx: &mut TestContext) {
    enable_apple_provider(ctx).await;
    enable_registration(ctx).await;
    let jwks = spawn_apple_default_jwks().await;
    let jwks_url = full_apple_jwks_url(&jwks.0.uri());

    let apple_sub = format!("apple-relay-{}", uuid::Uuid::now_v7());
    let relay_email = format!(
        "relay-{}@privaterelay.appleid.apple.com",
        uuid::Uuid::now_v7()
    );
    let id_token = mint_test_apple_id_token(&MintAppleIdTokenOpts {
        sub: apple_sub.clone(),
        email: Some(relay_email.clone()),
        ..Default::default()
    });

    let resp = post_apple_native(ctx, &jwks_url, &id_token, &ctx._client_id, None).await;
    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "privaterelay email must create the account successfully"
    );
    let body: Value = response_json(resp).await;
    let user_id_str = body["userId"]
        .as_str()
        .expect("relay-email creation must return userId");
    let user_id = uuid::Uuid::parse_str(user_id_str).expect("userId must be a valid UUID");

    let stored_email: String =
        sqlx::query_scalar("SELECT email FROM account WHERE realm_id = $1 AND id = $2")
            .bind(&ctx._realm_id)
            .bind(user_id)
            .fetch_one(&ctx._app_state.pool)
            .await
            .unwrap();
    assert_eq!(
        stored_email, relay_email,
        "privaterelay address must be stored as the real email, not a placeholder (DEC-005)"
    );
}

/// 回归：email_verified=false 的邮箱不得自动建号（邮箱抢注/跨主体共享风险，三个入口共用 find_or_create_user_by_email）。
/// 占位符邮箱（{sub}@apple.placeholder）不受影响。
#[test_context(TestContext)]
#[tokio::test]
async fn apple_native_unverified_email_rejected_no_account_created(ctx: &mut TestContext) {
    enable_apple_provider(ctx).await;
    enable_registration(ctx).await;
    let jwks = spawn_apple_default_jwks().await;
    let jwks_url = full_apple_jwks_url(&jwks.0.uri());

    let apple_sub = format!("apple-unverified-{}", uuid::Uuid::now_v7());
    let unverified_email = format!("apple-unverified-{}@test.com", uuid::Uuid::now_v7());
    let id_token = mint_test_apple_id_token(&MintAppleIdTokenOpts {
        sub: apple_sub.clone(),
        email: Some(unverified_email.clone()),
        email_verified: Some("false".to_string()),
        ..Default::default()
    });

    let resp = post_apple_native(ctx, &jwks_url, &id_token, &ctx._client_id, None).await;
    assert_eq!(
        resp.status(),
        StatusCode::FORBIDDEN,
        "unverified provider email must not auto-create an account"
    );

    let account_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM account WHERE realm_id = $1 AND email = $2")
            .bind(&ctx._realm_id)
            .bind(&unverified_email)
            .fetch_one(&ctx._app_state.pool)
            .await
            .unwrap();
    assert_eq!(
        account_count, 0,
        "no account may be keyed by the unverified email"
    );
    assert_eq!(
        count_provider_links_by_open_id(ctx, &apple_sub).await,
        0,
        "no provider link may survive the rejected login"
    );
}
