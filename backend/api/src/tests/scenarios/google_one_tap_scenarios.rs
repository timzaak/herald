use crate::tests::helpers::google_one_tap_helpers::{
    EmailVerifiedValue, MintIdTokenOpts, default_keypair, full_jwks_url, mint_test_google_id_token,
    spawn_default_jwks, spawn_wiremock_jwks, test_kid, wrong_keypair,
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
const OAUTH_STATE_TTL_SECONDS: u64 = 300;

/// Seeds an enabled Google provider config; client_id defaults to OAuthProviderTestConfig::google() so test-minted tokens' aud validates.
async fn enable_google_provider(ctx: &TestContext) {
    sqlx::query(
        "INSERT INTO oauth_provider_config (id, realm_id, provider_type, client_id, client_secret, scopes, enabled)
         VALUES ($1, $2, 'google', 'google-test-client-id', 'google-test-client-secret',
                 ARRAY['openid', 'email', 'profile'], true)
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
    .expect("failed to seed enabled Google provider config");
}

/// Enables realm registration policy; without it OAuth auto-provisioning is rejected with 409.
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

/// POST google/one-tap; jwks_url overrides the JWKS source on a private owned AppState copy (ctx.app_state untouched).
async fn post_one_tap(
    ctx: &TestContext,
    jwks_url: &str,
    credential: &str,
    client_id: &str,
    downstream_state: Option<&str>,
) -> axum::response::Response {
    let mut payload = json!({
        "credential": credential,
        "nonce": "gis-attempt",
        "clientId": client_id,
    });
    if let Some(ds) = downstream_state {
        payload["downstreamState"] = json!(ds);
    }
    post_payload(ctx, jwks_url, payload).await
}

async fn post_payload(
    ctx: &TestContext,
    jwks_url: &str,
    payload: Value,
) -> axum::response::Response {
    let request = Request::builder()
        .method("POST")
        .uri(format!("/api/oauth/{}/google/one-tap", ctx._realm_id))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "5.5.5.5")
        .body(Body::from(payload.to_string()))
        .unwrap();
    ctx.create_unified_test_router_with_state(|s| {
        s.google_jwks_url = jwks_url.to_string();
    })
    .oneshot(request)
    .await
    .unwrap()
}

/// Seeds oauth:state:{state} in Redis with the production DownstreamAuthorizationState shape; returns the matching PKCE code_verifier.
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

/// Production table is `provider` (not oauth_provider_link) with columns `type`/`open_id` (migration 0001_core.sql:61).
async fn count_provider_links_by_open_id(ctx: &TestContext, provider_user_id: &str) -> i64 {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM provider
         WHERE realm_id = $1 AND type = 'google' AND open_id = $2",
    )
    .bind(&ctx._realm_id)
    .bind(provider_user_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .unwrap_or(0)
}

#[test_context(TestContext)]
#[tokio::test]
async fn google_one_tap_creates_new_user_and_returns_token_family(ctx: &mut TestContext) {
    enable_google_provider(ctx).await;
    enable_registration(ctx).await;
    // New OAuth user has no consent rows: the social entrance deems consent at the callback (see the deemed-consent scenario), so defaults stay deployed without gating this session.
    // OAuth first-login creation is a registration for points purposes (注册积分): seed a Registration rule so the grant is observable.
    const REGISTRATION_BONUS: i64 = 1000;
    crate::tests::helpers::points_helpers::seed_realm_registration_rules(
        &ctx._app_state.pool,
        &ctx._realm_id,
        REGISTRATION_BONUS,
        None,
        86400,
        1,
    )
    .await;
    let jwks = spawn_default_jwks().await;
    let jwks_url = full_jwks_url(&jwks.0.uri());

    let google_sub = format!("ot-newuser-{}", uuid::Uuid::now_v7());
    let id_token = mint_test_google_id_token(&MintIdTokenOpts {
        sub: google_sub.clone(),
        email: format!("ot-{}@test.com", uuid::Uuid::now_v7()),
        ..Default::default()
    });

    let resp = post_one_tap(ctx, &jwks_url, &id_token, &ctx._client_id, None).await;
    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "direct-session mode must return 200 for a fresh verified Google sub"
    );
    let (resp, token) = crate::tests::extract_bearer_token(resp).await;
    assert!(
        token.is_some(),
        "One Tap direct-session must issue a non-empty Bearer accessToken"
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
    assert_eq!(user_count, 1, "One Tap must create exactly one account");

    let link_count = count_provider_links_by_open_id(ctx, &google_sub).await;
    assert_eq!(
        link_count, 1,
        "One Tap must create exactly one oauth_provider_link to Google"
    );

    let ledgers = crate::tests::helpers::points_helpers::get_user_ledgers_by_credit_type(
        ctx,
        user_id,
        herald_core::domain::points::entities::CreditType::RegistrationCredit,
    )
    .await;
    assert_eq!(ledgers.len(), 1, "exactly one registration ledger row");
    assert_eq!(ledgers[0].granted_amount, REGISTRATION_BONUS);
    assert_eq!(
        ledgers[0].source_type,
        herald_core::domain::points::entities::CreditSourceType::Registration
    );
}

#[test_context(TestContext)]
#[tokio::test]
async fn google_one_tap_matches_existing_user_by_open_id(ctx: &mut TestContext) {
    enable_google_provider(ctx).await;
    enable_registration(ctx).await;
    let jwks = spawn_default_jwks().await;
    let jwks_url = full_jwks_url(&jwks.0.uri());

    let google_sub = format!("ot-returning-{}", uuid::Uuid::now_v7());
    let email = format!("ot-return-{}@test.com", uuid::Uuid::now_v7());

    let first_token = mint_test_google_id_token(&MintIdTokenOpts {
        sub: google_sub.clone(),
        email: email.clone(),
        ..Default::default()
    });
    let first_resp = post_one_tap(ctx, &jwks_url, &first_token, &ctx._client_id, None).await;
    assert_eq!(first_resp.status(), StatusCode::OK);
    let first_body: Value = response_json(first_resp).await;
    let first_user_id = first_body["userId"]
        .as_str()
        .expect("first login must return userId")
        .to_string();

    let second_token = mint_test_google_id_token(&MintIdTokenOpts {
        nonce: Some("second-attempt".into()),
        sub: google_sub.clone(),
        email: email.clone(),
        ..Default::default()
    });
    let second_resp = post_payload(
        ctx,
        &jwks_url,
        json!({"credential": second_token, "clientId": ctx._client_id, "nonce": "second-attempt"}),
    )
    .await;
    assert_eq!(
        second_resp.status(),
        StatusCode::OK,
        "second One Tap login with the same sub must succeed"
    );
    let second_body: Value = response_json(second_resp).await;
    let second_user_id = second_body["userId"]
        .as_str()
        .expect("second login must return userId")
        .to_string();
    assert_eq!(
        second_user_id, first_user_id,
        "One Tap must reuse the same user_id for the same Google sub"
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
        "no duplicate account on second One Tap login"
    );

    let link_count = count_provider_links_by_open_id(ctx, &google_sub).await;
    assert_eq!(
        link_count, 1,
        "no duplicate oauth_provider_link on second One Tap login"
    );
}

#[test_context(TestContext)]
#[tokio::test]
async fn google_one_tap_matches_existing_user_by_email(ctx: &mut TestContext) {
    enable_google_provider(ctx).await;
    let jwks = spawn_default_jwks().await;
    let jwks_url = full_jwks_url(&jwks.0.uri());

    let email = format!("ot-email-{}@test.com", uuid::Uuid::now_v7());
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

    let google_sub = format!("ot-emailmatch-{}", uuid::Uuid::now_v7());
    let id_token = mint_test_google_id_token(&MintIdTokenOpts {
        sub: google_sub.clone(),
        email: email.clone(),
        ..Default::default()
    });

    let resp = post_one_tap(ctx, &jwks_url, &id_token, &ctx._client_id, None).await;
    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "One Tap with a matching email must link to the existing account"
    );
    let body: Value = response_json(resp).await;
    let returned_user_id = body["userId"]
        .as_str()
        .expect("One Tap email-match must return userId");

    assert_eq!(
        returned_user_id,
        existing_user_id.to_string(),
        "One Tap must bind to the pre-existing email/password account, not create a new one"
    );

    let user_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM account WHERE realm_id = $1 AND email = $2")
            .bind(&ctx._realm_id)
            .bind(&email)
            .fetch_one(&ctx._app_state.pool)
            .await
            .unwrap();
    assert_eq!(user_count, 1, "no duplicate account for email match");

    let link_count = count_provider_links_by_open_id(ctx, &google_sub).await;
    assert_eq!(
        link_count, 1,
        "a Google oauth_provider_link must be created on the existing account"
    );
}

/// Downstream mode: records deemed consent for the fresh user and issues the ac_* code in the SAME response (no consentRequired detour); code exchanges via /token with the PKCE verifier.
#[test_context(TestContext)]
#[tokio::test]
async fn google_one_tap_downstream_mode_issues_authorization_code(ctx: &mut TestContext) {
    enable_google_provider(ctx).await;
    enable_registration(ctx).await;
    let jwks = spawn_default_jwks().await;
    let jwks_url = full_jwks_url(&jwks.0.uri());

    let google_sub = format!("ot-downstream-{}", uuid::Uuid::now_v7());
    let id_token = mint_test_google_id_token(&MintIdTokenOpts {
        sub: google_sub.clone(),
        email: format!("ot-down-{}@test.com", uuid::Uuid::now_v7()),
        ..Default::default()
    });

    // Downstream client_id must be a registered enabled ClientApp (reuse pre-seeded first-party admin-web-console);
    // redirect_uri must satisfy validate_first_party_redirect: exactly http://localhost:8080/callback.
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

    let resp = post_one_tap(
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

#[test_context(TestContext)]
#[tokio::test]
async fn google_one_tap_rejects_invalid_signature(ctx: &mut TestContext) {
    enable_google_provider(ctx).await;
    let jwks = spawn_default_jwks().await;
    let jwks_url = full_jwks_url(&jwks.0.uri());

    // Sign with the wrong keypair but keep kid pointing at the served JWKS: JWK is found, signature fails.
    let wrong_pem = wrong_keypair().private_key_pem.clone();
    let id_token = mint_test_google_id_token(&MintIdTokenOpts {
        sub: format!("ot-badsig-{}", uuid::Uuid::now_v7()),
        override_private_key_pem: Some(wrong_pem),
        ..Default::default()
    });

    let resp = post_one_tap(ctx, &jwks_url, &id_token, &ctx._client_id, None).await;
    assert_eq!(
        resp.status(),
        StatusCode::UNAUTHORIZED,
        "an ID Token whose signature does not match the JWK must be rejected with 401"
    );
    let _: Value = response_json(resp).await;
}

#[test_context(TestContext)]
#[tokio::test]
async fn google_one_tap_rejects_expired_token(ctx: &mut TestContext) {
    enable_google_provider(ctx).await;
    let jwks = spawn_default_jwks().await;
    let jwks_url = full_jwks_url(&jwks.0.uri());

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let id_token = mint_test_google_id_token(&MintIdTokenOpts {
        sub: format!("ot-expired-{}", uuid::Uuid::now_v7()),
        iat: now.saturating_sub(7200),
        // Even within JWT clock skew, a consumed token may have lost its replay marker.
        exp: now.saturating_sub(1),
        ..Default::default()
    });

    let resp = post_one_tap(ctx, &jwks_url, &id_token, &ctx._client_id, None).await;
    assert_eq!(
        resp.status(),
        StatusCode::UNAUTHORIZED,
        "an expired ID Token must be rejected with 401"
    );
    let _: Value = response_json(resp).await;
}

#[test_context(TestContext)]
#[tokio::test]
async fn google_one_tap_rejects_audience_mismatch(ctx: &mut TestContext) {
    enable_google_provider(ctx).await;
    let jwks = spawn_default_jwks().await;
    let jwks_url = full_jwks_url(&jwks.0.uri());

    let id_token = mint_test_google_id_token(&MintIdTokenOpts {
        sub: format!("ot-badaud-{}", uuid::Uuid::now_v7()),
        aud: "some-other-google-client-id".to_string(),
        ..Default::default()
    });

    let resp = post_one_tap(ctx, &jwks_url, &id_token, &ctx._client_id, None).await;
    assert_eq!(
        resp.status(),
        StatusCode::UNAUTHORIZED,
        "an ID Token whose aud does not match the realm's Google client_id must be rejected with 401"
    );
    let _: Value = response_json(resp).await;
}

#[test_context(TestContext)]
#[tokio::test]
async fn google_one_tap_rejects_unverified_email(ctx: &mut TestContext) {
    enable_google_provider(ctx).await;
    let jwks = spawn_default_jwks().await;
    let jwks_url = full_jwks_url(&jwks.0.uri());

    let id_token = mint_test_google_id_token(&MintIdTokenOpts {
        sub: format!("ot-unverified-{}", uuid::Uuid::now_v7()),
        email_verified: EmailVerifiedValue::Bool(false),
        ..Default::default()
    });

    let resp = post_one_tap(ctx, &jwks_url, &id_token, &ctx._client_id, None).await;
    assert_eq!(
        resp.status(),
        StatusCode::UNAUTHORIZED,
        "an ID Token whose email_verified is not true must be rejected with 401"
    );
    let body: Value = response_json(resp).await;
    let message = body["message"].as_str().unwrap_or("");
    assert!(
        message.to_lowercase().contains("verified"),
        "unverified-email rejection should mention verification; got {message:?}"
    );

    let id_token_str_false = mint_test_google_id_token(&MintIdTokenOpts {
        sub: format!("ot-unverified-str-{}", uuid::Uuid::now_v7()),
        email_verified: EmailVerifiedValue::Str("false".to_string()),
        ..Default::default()
    });
    let resp_str = post_one_tap(ctx, &jwks_url, &id_token_str_false, &ctx._client_id, None).await;
    assert_eq!(
        resp_str.status(),
        StatusCode::UNAUTHORIZED,
        "an ID Token whose email_verified is the string \"false\" must also be rejected with 401"
    );
    let _: Value = response_json(resp_str).await;
}

#[test_context(TestContext)]
#[tokio::test]
async fn google_one_tap_rejects_when_google_provider_not_configured(ctx: &mut TestContext) {
    sqlx::query(
        "DELETE FROM oauth_provider_config
         WHERE realm_id = $1 AND provider_type = 'google'",
    )
    .bind(&ctx._realm_id)
    .execute(&ctx._app_state.pool)
    .await
    .unwrap();

    // Handler returns 404 before ID token verification when no provider configured; the JWKS mock only satisfies the helper signature.
    let jwks = spawn_default_jwks().await;
    let jwks_url = full_jwks_url(&jwks.0.uri());
    let id_token = mint_test_google_id_token(&MintIdTokenOpts::default());

    let resp = post_one_tap(ctx, &jwks_url, &id_token, &ctx._client_id, None).await;
    assert_eq!(
        resp.status(),
        StatusCode::NOT_FOUND,
        "One Tap on a realm without an enabled Google provider must return 404"
    );
    let body: Value = response_json(resp).await;
    let message = body["message"].as_str().unwrap_or("");
    assert!(
        message.contains("Google provider not configured or not enabled"),
        "404 message must be the exact production string; got {message:?}"
    );
}

/// JWKS endpoint 500 → 503; must not silently downgrade to 401 or skip signature verification.
#[test_context(TestContext)]
#[tokio::test]
async fn google_one_tap_returns_503_when_jwks_unreachable(ctx: &mut TestContext) {
    enable_google_provider(ctx).await;

    let kp = default_keypair();
    let jwks = spawn_wiremock_jwks(test_kid(), &kp.n_b64, &kp.e_b64, 500).await;
    let jwks_url = full_jwks_url(&jwks.uri());

    let id_token = mint_test_google_id_token(&MintIdTokenOpts::default());

    let resp = post_one_tap(ctx, &jwks_url, &id_token, &ctx._client_id, None).await;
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

/// Registration-disabled realm must NOT auto-provision via OAuth: valid new sub + verified email still 409 with DB untouched (PRD 注册政策优先).
#[test_context(TestContext)]
#[tokio::test]
async fn google_one_tap_blocked_when_registration_disabled(ctx: &mut TestContext) {
    enable_google_provider(ctx).await;
    let jwks = spawn_default_jwks().await;
    let jwks_url = full_jwks_url(&jwks.0.uri());

    let google_sub = format!("ot-noreg-{}", uuid::Uuid::now_v7());
    let email = format!("ot-noreg-{}@test.com", uuid::Uuid::now_v7());
    let id_token = mint_test_google_id_token(&MintIdTokenOpts {
        sub: google_sub.clone(),
        email: email.clone(),
        ..Default::default()
    });

    let resp = post_one_tap(ctx, &jwks_url, &id_token, &ctx._client_id, None).await;
    assert_eq!(
        resp.status(),
        StatusCode::CONFLICT,
        "a registration-disabled realm must refuse OAuth auto-provisioning with 409"
    );
    let body: Value = response_json(resp).await;
    assert_eq!(
        body["code"].as_str().unwrap_or(""),
        "conflict",
        "rejection must carry the standard conflict code; got {:?}",
        body["code"]
    );

    let user_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM account WHERE realm_id = $1 AND email = $2")
            .bind(&ctx._realm_id)
            .bind(&email)
            .fetch_one(&ctx._app_state.pool)
            .await
            .unwrap();
    assert_eq!(
        user_count, 0,
        "registration-disabled realm must not create an account via OAuth"
    );
}

/// Deemed consent: the callback records consent (source=oauth_callback) for current ToS+Privacy and issues the full family in the SAME response; gate lives in issue_callback_token_response (shared by OAuth callback/One Tap/Apple/WeChat entrances).
/// WHY: the provider credential is single-use and cannot replay with agreements inline, so the compliance record lives in the DB (consent rows at current versions + agreement.consent audit with source=oauth_callback);
/// the interactive re-consent gate stays on the credential entrances where login CAN be replayed.
#[test_context(TestContext)]
#[tokio::test]
async fn google_one_tap_deemed_consent_records_consent_and_issues_tokens(ctx: &mut TestContext) {
    enable_google_provider(ctx).await;
    enable_registration(ctx).await;
    let jwks = spawn_default_jwks().await;
    let jwks_url = full_jwks_url(&jwks.0.uri());

    let google_sub = format!("ot-consent-{}", uuid::Uuid::now_v7());
    let email = format!("ot-consent-{}@test.com", uuid::Uuid::now_v7());

    let id_token = mint_test_google_id_token(&MintIdTokenOpts {
        sub: google_sub.clone(),
        email: email.clone(),
        ..Default::default()
    });
    let resp = post_one_tap(ctx, &jwks_url, &id_token, &ctx._client_id, None).await;
    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "deemed consent must stay a 200 direct-login success, not a 4xx"
    );
    let (resp, token) = crate::tests::extract_bearer_token(resp).await;
    assert!(
        token.is_some(),
        "deemed consent must issue the full token family in the same response"
    );
    let body: Value = response_json(resp).await;
    assert!(
        !body
            .as_object()
            .expect("one-tap body must be an object")
            .contains_key("consentRequired"),
        "the social entrance no longer returns consentRequired — consent is deemed recorded"
    );

    let user_id: uuid::Uuid =
        sqlx::query_scalar("SELECT id FROM account WHERE realm_id = $1 AND email = $2")
            .bind(&ctx._realm_id)
            .bind(&email)
            .fetch_one(&ctx._app_state.pool)
            .await
            .expect("the auto-provisioned account must exist");

    let agreements_request = Request::builder()
        .method("GET")
        .uri(format!("/api/legal/public/{}/agreements", ctx._realm_id))
        .body(Body::empty())
        .expect("failed to build agreements request");
    let agreements_resp = ctx
        .create_unified_test_router()
        .oneshot(agreements_request)
        .await
        .expect("agreements request must dispatch");
    assert_eq!(agreements_resp.status(), StatusCode::OK);
    let agreements_body: Value = response_json(agreements_resp).await;
    let current: Vec<(String, uuid::Uuid)> = agreements_body["agreements"]
        .as_array()
        .expect("public agreements must be a list")
        .iter()
        .map(|a| {
            (
                a["agreement_type"].as_str().expect("type").to_string(),
                a["version_id"]
                    .as_str()
                    .expect("version id")
                    .parse()
                    .expect("uuid"),
            )
        })
        .collect();

    let rows: Vec<(String, uuid::Uuid)> = sqlx::query_as(
        "SELECT agreement_type, consented_version_id FROM user_agreement_consent WHERE user_id = $1",
    )
    .bind(user_id)
    .fetch_all(&ctx._app_state.pool)
    .await
    .expect("consent rows must be readable");
    assert_eq!(
        rows.len(),
        2,
        "deemed consent must record one row per agreement type"
    );
    for (agreement_type, version_id) in rows {
        let expected = current
            .iter()
            .find(|(t, _)| *t == agreement_type)
            .map(|(_, id)| *id)
            .unwrap_or_else(|| panic!("unexpected agreement type {agreement_type}"));
        assert_eq!(
            version_id, expected,
            "consented_version_id must match the current effective version for {agreement_type}"
        );
    }

    let audit_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit_events
         WHERE realm_id = $1
           AND category = 'compliance'
           AND action = 'agreement.consent'
           AND target_id = $2
           AND details->>'source' = 'oauth_callback'",
    )
    .bind(&ctx._realm_id)
    .bind(user_id.to_string())
    .fetch_one(&ctx._app_state.pool)
    .await
    .expect("audit query must succeed");
    assert_eq!(
        audit_count, 1,
        "deemed consent must emit one agreement.consent audit event with source=oauth_callback"
    );
}

#[test_context(TestContext)]
#[tokio::test]
async fn google_one_tap_requires_the_signed_nonce_and_consumes_credentials_once(
    ctx: &mut TestContext,
) {
    enable_google_provider(ctx).await;
    enable_registration(ctx).await;
    let (server, _) = spawn_default_jwks().await;
    let url = full_jwks_url(&server.uri());
    let mut claims = MintIdTokenOpts::default();
    let token = mint_test_google_id_token(&claims);
    let mut body = json!({"credential": token, "clientId": ctx._client_id});
    assert_eq!(post_payload(ctx, &url, body.clone()).await.status(), 400);
    body["nonce"] = json!("");
    assert_eq!(post_payload(ctx, &url, body.clone()).await.status(), 400);
    body["nonce"] = json!("wrong");
    assert_eq!(post_payload(ctx, &url, body.clone()).await.status(), 401);
    claims.nonce = None;
    let missing = mint_test_google_id_token(&claims);
    assert_eq!(
        post_one_tap(ctx, &url, &missing, &ctx._client_id, None)
            .await
            .status(),
        401
    );
    assert_eq!(count_provider_links_by_open_id(ctx, &claims.sub).await, 0);
    body["nonce"] = json!("gis-attempt");
    let (a, b) = tokio::join!(
        post_payload(ctx, &url, body.clone()),
        post_payload(ctx, &url, body.clone())
    );
    let mut statuses = [a.status().as_u16(), b.status().as_u16()];
    statuses.sort();
    assert_eq!(statuses, [200, 401], "only one callback may mint a family");
    assert_eq!(post_payload(ctx, &url, body).await.status(), 401);
}
