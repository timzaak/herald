// OAuth consent layer: authorize redirects to the SPA consent route; probe/decision endpoints carry an already-authenticated user through a pending authorize without re-entering credentials.
// WHY: before it, authorize always landed on /auth/login and the root guard dropped oauthClientId/redirectUri/state — authorization could never complete for session holders (first third-party client hit this in production).
// US-TP-001, US-TP-015, US-RU-008.

use crate::tests::helpers::auth_helpers::{
    create_admin_session_with_role, create_admin_session_with_user,
};
use crate::tests::helpers::mcp_oauth_helpers::mcp_canonical_resource;
use crate::tests::helpers::oauth_pkce_helpers::{
    compute_code_challenge, create_client_app_with_redirect_uris, ensure_mcp_client_enabled,
    extract_auth_code_from_redirect, generate_code_verifier, generate_state, login_with_oauth,
    oauth_authorize, oauth_authorize_with_mcp, oauth_token_exchange,
    oauth_token_exchange_with_resource, redirect_query_param,
};
use crate::tests::helpers::test_setup_helpers::{create_test_user, record_test_user_consent};
use crate::tests::response_json;
use crate::tests::schema_test_context::SchemaTestContext;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::{Value, json};
use test_context::test_context;
use tower::ServiceExt;

/// First-party session (the "browser profile already logged in" precondition) + recorded consent — the helper-created user never passed signup and the consent gate would otherwise block approvals.
async fn setup_session_user(ctx: &mut SchemaTestContext, email: &str) -> (String, String) {
    let (token, user_id) = create_admin_session_with_user(ctx, email, 1800).await;
    record_test_user_consent(
        &ctx._app_state.pool,
        uuid::Uuid::parse_str(&user_id).expect("valid user id"),
        &ctx._realm_id,
    )
    .await;
    (token, user_id)
}

async fn consent_probe(
    ctx: &SchemaTestContext,
    realm_id: &str,
    token: &str,
    oauth_client_id: &str,
    redirect_uri: &str,
    state: &str,
) -> axum::response::Response {
    let uri = format!(
        "/api/oauth/{}/consent?oauth_client_id={}&redirect_uri={}&state={}",
        realm_id,
        urlencoding::encode(oauth_client_id),
        urlencoding::encode(redirect_uri),
        urlencoding::encode(state),
    );
    ctx.create_unified_test_router()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(uri)
                .header("authorization", format!("Bearer {}", token))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap()
}

async fn consent_decision(
    ctx: &SchemaTestContext,
    realm_id: &str,
    token: &str,
    oauth_client_id: &str,
    redirect_uri: &str,
    state: &str,
    approved: bool,
) -> axum::response::Response {
    ctx.create_unified_test_router()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/oauth/{}/consent", realm_id))
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {}", token))
                .body(Body::from(
                    json!({
                        "oauth_client_id": oauth_client_id,
                        "redirect_uri": redirect_uri,
                        "state": state,
                        "approved": approved,
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap()
}

/// Rows in user_client_grant for (user, client) — what makes the NEXT authorize silent; asserted explicitly.
async fn grant_count(ctx: &SchemaTestContext, user_id: &str, client_id: &str) -> i64 {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM user_client_grant g
         JOIN client_app c ON c.id = g.client_app_id
         WHERE g.user_id = $1 AND c.realm_id = $2 AND c.client_id = $3",
    )
    .bind(user_id.parse::<uuid::Uuid>().unwrap())
    .bind(&ctx._realm_id)
    .bind(client_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .unwrap()
}

// Test 1: the original production failure — a session holder starts a third-party authorize; before the consent layer the guard ate the params at the login redirect, so no code could ever be issued.

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_oauth_consent_session_user_full_flow(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let admin_token = create_admin_session_with_role(ctx, "consent-admin@test.com", 1800).await;

    let redirect_uri = "https://oncewise.example/callback";
    let create_response = create_client_app_with_redirect_uris(
        ctx,
        &realm_id,
        &admin_token,
        "oncewise-flow",
        "OnceWise Flow",
        &[redirect_uri],
    )
    .await;
    assert_eq!(
        create_response.status(),
        201,
        "Client app creation should succeed"
    );

    let (session_token, user_id) = setup_session_user(ctx, "consent-user@test.com").await;
    assert_eq!(
        grant_count(ctx, &user_id, "oncewise-flow").await,
        0,
        "no grant exists before the first authorization"
    );

    let verifier = generate_code_verifier();
    let code_challenge = compute_code_challenge(&verifier);
    let state = generate_state();
    let authorize_response = oauth_authorize(
        ctx,
        &realm_id,
        "oncewise-flow",
        redirect_uri,
        &state,
        &code_challenge,
        "S256",
    )
    .await;
    assert_eq!(authorize_response.status(), StatusCode::FOUND);
    let location = authorize_response
        .headers()
        .get("location")
        .and_then(|v| v.to_str().ok())
        .expect("authorize must redirect");
    assert!(
        location.contains(&format!("/{}/auth/consent", realm_id)),
        "authorize must land on the consent page, got: {location}"
    );
    assert!(
        location.contains("oauthClientId=oncewise-flow")
            && location.contains(&format!("state={}", urlencoding::encode(&state))),
        "the consent redirect must carry the OAuth continuation params, got: {location}"
    );

    let probe_response = consent_probe(
        ctx,
        &realm_id,
        &session_token,
        "oncewise-flow",
        redirect_uri,
        &state,
    )
    .await;
    assert_eq!(probe_response.status(), StatusCode::OK);
    let probe_body: Value = response_json(probe_response).await;
    assert_eq!(
        probe_body["consent_required"],
        json!(true),
        "first authorization must surface the consent UI"
    );
    assert_eq!(
        probe_body["client_app_name"],
        json!("OnceWise Flow"),
        "the probe must name the client for the consent UI"
    );

    let decision_response = consent_decision(
        ctx,
        &realm_id,
        &session_token,
        "oncewise-flow",
        redirect_uri,
        &state,
        true,
    )
    .await;
    assert_eq!(decision_response.status(), StatusCode::OK);
    let decision_body: Value = response_json(decision_response).await;
    assert_eq!(decision_body["status"], json!("authorized"));
    let redirect_to = decision_body["redirect_to"].as_str().expect("redirect_to");
    let auth_code =
        extract_auth_code_from_redirect(redirect_to).expect("redirect carries the code");
    assert_eq!(
        redirect_query_param(redirect_to, "state").as_deref(),
        Some(state.as_str()),
        "redirect must echo the client state"
    );

    let token_response = oauth_token_exchange(
        ctx,
        &realm_id,
        "authorization_code",
        &auth_code,
        redirect_uri,
        "oncewise-flow",
        &verifier,
    )
    .await;
    assert_eq!(
        token_response.status(),
        StatusCode::OK,
        "the consent-issued code must exchange for tokens"
    );

    assert_eq!(
        grant_count(ctx, &user_id, "oncewise-flow").await,
        1,
        "the token exchange must record the user-client grant"
    );
    let state2 = generate_state();
    let authorize_response = oauth_authorize(
        ctx,
        &realm_id,
        "oncewise-flow",
        redirect_uri,
        &state2,
        &compute_code_challenge(&generate_code_verifier()),
        "S256",
    )
    .await;
    assert_eq!(authorize_response.status(), StatusCode::FOUND);
    let probe_response = consent_probe(
        ctx,
        &realm_id,
        &session_token,
        "oncewise-flow",
        redirect_uri,
        &state2,
    )
    .await;
    assert_eq!(probe_response.status(), StatusCode::OK);
    let probe_body: Value = response_json(probe_response).await;
    assert_eq!(
        probe_body["consent_required"],
        json!(false),
        "a remembered grant must make the next authorize silent"
    );
}

// Denial is a protocol outcome (RFC 6749 §4.1.2.1 error=access_denied) and the one-time state must not survive a decision — else a denied transaction could be replayed into an approval.

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_oauth_consent_deny_redirects_and_consumes_state(
    ctx: &mut SchemaTestContext,
) {
    let realm_id = ctx._realm_id.clone();
    let admin_token =
        create_admin_session_with_role(ctx, "consent-deny-admin@test.com", 1800).await;
    let redirect_uri = "https://denied-app.example/cb";
    let create_response = create_client_app_with_redirect_uris(
        ctx,
        &realm_id,
        &admin_token,
        "denied-app",
        "Denied App",
        &[redirect_uri],
    )
    .await;
    assert_eq!(create_response.status(), 201);

    let (session_token, user_id) = setup_session_user(ctx, "consent-deny-user@test.com").await;

    let state = generate_state();
    let authorize_response = oauth_authorize(
        ctx,
        &realm_id,
        "denied-app",
        redirect_uri,
        &state,
        &compute_code_challenge(&generate_code_verifier()),
        "S256",
    )
    .await;
    assert_eq!(authorize_response.status(), StatusCode::FOUND);

    let decision_response = consent_decision(
        ctx,
        &realm_id,
        &session_token,
        "denied-app",
        redirect_uri,
        &state,
        false,
    )
    .await;
    assert_eq!(decision_response.status(), StatusCode::OK);
    let decision_body: Value = response_json(decision_response).await;
    assert_eq!(decision_body["status"], json!("denied"));
    let redirect_to = decision_body["redirect_to"].as_str().expect("redirect_to");
    assert!(
        redirect_to.starts_with(redirect_uri),
        "the denial must return to the client callback, got: {redirect_to}"
    );
    assert_eq!(
        redirect_query_param(redirect_to, "error").as_deref(),
        Some("access_denied")
    );
    assert_eq!(
        redirect_query_param(redirect_to, "state").as_deref(),
        Some(state.as_str())
    );

    let replay_response = consent_decision(
        ctx,
        &realm_id,
        &session_token,
        "denied-app",
        redirect_uri,
        &state,
        true,
    )
    .await;
    assert_eq!(
        replay_response.status(),
        StatusCode::BAD_REQUEST,
        "a decided state must never authorize anything again"
    );

    assert_eq!(
        grant_count(ctx, &user_id, "denied-app").await,
        0,
        "a denial must not record a grant"
    );
}

// Probe and decision must agree on WHICH transaction is approved: a mismatched client_id on the decision is rejected exactly like the login entrances do (parameter mixing).

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_oauth_consent_decision_rejects_client_mismatch(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let admin_token =
        create_admin_session_with_role(ctx, "consent-mismatch-admin@test.com", 1800).await;
    let redirect_uri = "https://mismatch-app.example/cb";
    for (client_id, name) in [("mismatch-app", "Mismatch App"), ("other-app", "Other App")] {
        let response = create_client_app_with_redirect_uris(
            ctx,
            &realm_id,
            &admin_token,
            client_id,
            name,
            &[redirect_uri],
        )
        .await;
        assert_eq!(response.status(), 201);
    }

    let (session_token, _) = setup_session_user(ctx, "consent-mismatch-user@test.com").await;

    let state = generate_state();
    let authorize_response = oauth_authorize(
        ctx,
        &realm_id,
        "mismatch-app",
        redirect_uri,
        &state,
        &compute_code_challenge(&generate_code_verifier()),
        "S256",
    )
    .await;
    assert_eq!(authorize_response.status(), StatusCode::FOUND);

    let decision_response = consent_decision(
        ctx,
        &realm_id,
        &session_token,
        "other-app",
        redirect_uri,
        &state,
        true,
    )
    .await;
    assert_eq!(
        decision_response.status(),
        StatusCode::BAD_REQUEST,
        "a decision for a different client than the stored state must be rejected"
    );
}

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_oauth_consent_probe_requires_session_and_known_state(
    ctx: &mut SchemaTestContext,
) {
    let realm_id = ctx._realm_id.clone();

    let anonymous_response = consent_probe(
        ctx,
        &realm_id,
        "not-a-real-token",
        "any-app",
        "https://any.example/cb",
        "some-state",
    )
    .await;
    assert_eq!(anonymous_response.status(), StatusCode::UNAUTHORIZED);

    let (session_token, _) = setup_session_user(ctx, "consent-anon-user@test.com").await;
    let unknown_state = consent_probe(
        ctx,
        &realm_id,
        &session_token,
        "any-app",
        "https://any.example/cb",
        "never-seeded-state",
    )
    .await;
    assert_eq!(
        unknown_state.status(),
        StatusCode::BAD_REQUEST,
        "an unknown/expired state must read as a restartable failure"
    );
}

// Password login completion records the grant (fresh-user parity): the code is minted immediately on the continuation page — /token exchange is the single choke point making both entrances count.

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_oauth_login_completion_records_grant(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let admin_token =
        create_admin_session_with_role(ctx, "consent-login-admin@test.com", 1800).await;
    let redirect_uri = "https://login-path-app.example/cb";
    let create_response = create_client_app_with_redirect_uris(
        ctx,
        &realm_id,
        &admin_token,
        "login-path-app",
        "Login Path App",
        &[redirect_uri],
    )
    .await;
    assert_eq!(create_response.status(), 201);

    let email = "consent-fresh-user@test.com";
    let password = "password123";
    let user_id = create_test_user(ctx, email, password).await;

    let verifier = generate_code_verifier();
    let state = generate_state();
    let authorize_response = oauth_authorize(
        ctx,
        &realm_id,
        "login-path-app",
        redirect_uri,
        &state,
        &compute_code_challenge(&verifier),
        "S256",
    )
    .await;
    assert_eq!(authorize_response.status(), StatusCode::FOUND);

    // Deferred consent: the fresh login hands back the session plus the
    // consent page; complete the consent to mint the code.
    let auth_code = crate::tests::helpers::oauth_pkce_helpers::login_and_complete_consent(
        ctx,
        &realm_id,
        email,
        password,
        "login-path-app",
        redirect_uri,
        &state,
    )
    .await;

    assert_eq!(
        grant_count(ctx, &user_id.to_string(), "login-path-app").await,
        0,
        "no grant before the code is exchanged"
    );

    let token_response = oauth_token_exchange(
        ctx,
        &realm_id,
        "authorization_code",
        &auth_code,
        redirect_uri,
        "login-path-app",
        &verifier,
    )
    .await;
    assert_eq!(token_response.status(), StatusCode::OK);

    assert_eq!(
        grant_count(ctx, &user_id.to_string(), "login-path-app").await,
        1,
        "the token exchange must remember the authorization for the next visit"
    );
}

/// WHY: own-canonical registered MCP clients record consent in the boolean `user_client_grant`
/// (the token exchange writes it there — `external_resource_grant` has no writer for this
/// client/resource pair). A login gate that only consults `external_resource_grant` bounces an
/// already-granted user back to the consent page on EVERY fresh login: the deferred-consent
/// loop never closes for herald-mcp-style clients.
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_oauth_login_own_canonical_grant_silent_on_relogin(
    ctx: &mut SchemaTestContext,
) {
    let realm_id = ctx._realm_id.clone();
    ensure_mcp_client_enabled(ctx).await;

    let email = "own-canonical-relogin@test.com";
    let password = "password123";
    let user_id = create_test_user(ctx, email, password).await;

    let redirect_uri = "http://127.0.0.1/callback";
    let canonical = mcp_canonical_resource(ctx, &realm_id);

    let verifier = generate_code_verifier();
    let state = generate_state();
    let authorize_response = oauth_authorize_with_mcp(
        ctx,
        &realm_id,
        "herald-mcp",
        redirect_uri,
        &state,
        &compute_code_challenge(&verifier),
        "S256",
        None,
        Some(&canonical),
    )
    .await;
    assert_eq!(authorize_response.status(), StatusCode::FOUND);

    let login_response = login_with_oauth(
        ctx,
        &realm_id,
        email,
        password,
        "herald-mcp",
        redirect_uri,
        &state,
    )
    .await;
    assert_eq!(login_response.status(), StatusCode::OK);
    let login_body: Value = response_json(login_response).await;
    let first_redirect = login_body["redirectTo"]
        .as_str()
        .expect("deferred consent login must return the consent redirect")
        .to_string();
    assert!(
        first_redirect.contains(&format!("/{}/auth/consent", realm_id)),
        "first own-canonical login must land on the consent page, got: {first_redirect}"
    );

    let session_token = login_body["accessToken"]
        .as_str()
        .expect("deferred consent login carries browser tokens")
        .to_string();
    let probe_response = consent_probe(
        ctx,
        &realm_id,
        &session_token,
        "herald-mcp",
        redirect_uri,
        &state,
    )
    .await;
    assert_eq!(probe_response.status(), StatusCode::OK);
    let probe_body: Value = response_json(probe_response).await;
    assert_eq!(
        probe_body["consent_required"],
        json!(true),
        "first authorization must surface the consent UI"
    );

    let decision_response = consent_decision(
        ctx,
        &realm_id,
        &session_token,
        "herald-mcp",
        redirect_uri,
        &state,
        true,
    )
    .await;
    assert_eq!(decision_response.status(), StatusCode::OK);
    let decision_body: Value = response_json(decision_response).await;
    assert_eq!(decision_body["status"], json!("authorized"));
    let redirect_to = decision_body["redirect_to"].as_str().expect("redirect_to");
    let auth_code =
        extract_auth_code_from_redirect(redirect_to).expect("redirect carries the code");

    let token_response = oauth_token_exchange_with_resource(
        ctx,
        &realm_id,
        &auth_code,
        redirect_uri,
        "herald-mcp",
        &verifier,
        Some(&mcp_canonical_resource(ctx, &realm_id)),
    )
    .await;
    assert_eq!(
        token_response.status(),
        StatusCode::OK,
        "the consent-issued code must exchange for tokens"
    );

    assert_eq!(
        grant_count(ctx, &user_id.to_string(), "herald-mcp").await,
        1,
        "the own-canonical exchange must record the boolean user-client grant"
    );

    let verifier2 = generate_code_verifier();
    let state2 = generate_state();
    let authorize_response = oauth_authorize_with_mcp(
        ctx,
        &realm_id,
        "herald-mcp",
        redirect_uri,
        &state2,
        &compute_code_challenge(&verifier2),
        "S256",
        None,
        Some(&canonical),
    )
    .await;
    assert_eq!(authorize_response.status(), StatusCode::FOUND);

    let relogin_response = login_with_oauth(
        ctx,
        &realm_id,
        email,
        password,
        "herald-mcp",
        redirect_uri,
        &state2,
    )
    .await;
    assert_eq!(relogin_response.status(), StatusCode::OK);
    let relogin_body: Value = response_json(relogin_response).await;
    let second_redirect = relogin_body["redirectTo"]
        .as_str()
        .expect("login completion must return a redirect")
        .to_string();
    assert!(
        extract_auth_code_from_redirect(&second_redirect).is_some(),
        "a remembered own-canonical grant must let re-login mint the code directly \
         (no consent bounce), got: {second_redirect}"
    );
}

// Login-continuation client resolution

/// The consent redirect's clientId names the first-party client bound to the continuation session — resolved per realm (a realm with the console seed disabled still has user-account-center).
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_oauth_consent_login_client_resolved_per_realm(ctx: &mut SchemaTestContext) {
    let realm_id = ctx._realm_id.clone();
    let admin_token =
        create_admin_session_with_role(ctx, "consent-resolve-admin@test.com", 1800).await;

    let redirect_uri = "https://resolve.example/callback";
    let create_response = create_client_app_with_redirect_uris(
        ctx,
        &realm_id,
        &admin_token,
        "resolve-flow",
        "Resolve Flow",
        &[redirect_uri],
    )
    .await;
    assert_eq!(
        create_response.status(),
        201,
        "Client app creation should succeed"
    );

    sqlx::query("UPDATE client_app SET enabled = false WHERE realm_id = $1 AND client_id = $2")
        .bind(&realm_id)
        .bind("admin-web-console")
        .execute(&ctx._app_state.pool)
        .await
        .expect("disable the seeded console client");

    let verifier = generate_code_verifier();
    let code_challenge = compute_code_challenge(&verifier);
    let state = generate_state();
    let authorize_response = oauth_authorize(
        ctx,
        &realm_id,
        "resolve-flow",
        redirect_uri,
        &state,
        &code_challenge,
        "S256",
    )
    .await;
    assert_eq!(authorize_response.status(), StatusCode::FOUND);
    let location = authorize_response
        .headers()
        .get("location")
        .and_then(|v| v.to_str().ok())
        .expect("authorize must redirect")
        .to_string();
    assert!(
        location.contains("clientId=user-account-center"),
        "the login continuation must bind to an enabled first-party client, got: {location}"
    );
    assert!(
        !location.contains("clientId=admin-web-console"),
        "a disabled first-party client must not be handed to the login page, got: {location}"
    );

    let email = "consent-resolve-user@test.com";
    let password = "password123";
    let _user_id = create_test_user(ctx, email, password).await;

    let login_payload = json!({
        "clientId": "user-account-center",
        "email": email,
        "password": password,
        "turnstileToken": "dummy",
        "oauthClientId": "resolve-flow",
        "redirectUri": redirect_uri,
        "state": state,
    });
    let login_response = ctx
        .create_unified_test_router()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/auth/{}/login", realm_id))
                .header("content-type", "application/json")
                .header("x-forwarded-for", "3.3.3.3")
                .body(Body::from(login_payload.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        login_response.status(),
        StatusCode::OK,
        "login through the resolved client must succeed"
    );
    let login_body: Value = response_json(login_response).await;
    // Deferred consent: the fresh login hands back the session plus the
    // consent page; approve the consent with that session to mint the code.
    let session_token = login_body["accessToken"]
        .as_str()
        .expect("the deferred-consent login carries the browser session");
    let auth_code = crate::tests::helpers::oauth_pkce_helpers::approve_consent(
        ctx,
        &realm_id,
        session_token,
        "resolve-flow",
        redirect_uri,
        &state,
    )
    .await;

    let token_response = oauth_token_exchange(
        ctx,
        &realm_id,
        "authorization_code",
        &auth_code,
        redirect_uri,
        "resolve-flow",
        &verifier,
    )
    .await;
    assert_eq!(
        token_response.status(),
        StatusCode::OK,
        "the code minted through the resolved login client must exchange"
    );
}
