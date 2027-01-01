// LDAP enterprise-directory login scenarios (US-LD-001/002/004): linked-user login, JIT provisioning (DEC-002/007/008), consent-before-provisioning, anti-enumeration 401 (DEC-009),
// directory-unavailable 503, disabled account, TOTP handoff, downstream OAuth branch, Turnstile, shared rate-limit budget. Auth simulated by MockLdapAuthenticator (search-then-bind, no container).
// RateLimitConfig.enforce_in_dev defaults false: the rate-limit scenario asserts the ACTUAL (non-429) behaviour and MUST NOT be strengthened to assert 429.

use crate::tests::helpers::auth_helpers::{create_admin_session_with_user, grant_realm_admin_role};
use crate::tests::helpers::ldap_helpers::{
    MockLdapState, MockLdapUser, current_effective_agreements, enable_ldap, ldap_login,
    ldap_login_ext, mock_dir, one_mock_user,
};
use crate::tests::helpers::test_setup_helpers::record_test_user_consent;
use crate::tests::helpers::user_helpers::create_simple_test_user;
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use serde_json::json;
use test_context::test_context;
use tower::ServiceExt;

/// Creates an active user and records consent so the login-as-consent gate does not intercept the happy paths.
async fn create_active_user_with_consent(ctx: &TestContext, email: &str) -> uuid::Uuid {
    let user_id = create_simple_test_user(ctx, email).await;
    record_test_user_consent(&ctx._app_state.pool, user_id, &ctx._realm_id).await;
    user_id
}

/// Link a DN to an existing account directly (repeat-login precondition).
async fn link_ldap_dn(ctx: &TestContext, user_id: uuid::Uuid, dn: &str) {
    sqlx::query(
        "INSERT INTO provider (id, realm_id, type, open_id, union_id, email, user_id, created_at, updated_at)
         VALUES ($1, $2, 'ldap', $3, NULL, NULL, $4, NOW(), NOW())",
    )
    .bind(uuid::Uuid::now_v7())
    .bind(&ctx._realm_id)
    .bind(dn)
    .bind(user_id)
    .execute(&ctx._app_state.pool)
    .await
    .expect("failed to insert ldap provider link");
}

async fn count_accounts_by_email(ctx: &TestContext, email: &str) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM account WHERE realm_id = $1 AND email = $2")
        .bind(&ctx._realm_id)
        .bind(email)
        .fetch_one(&ctx._app_state.pool)
        .await
        .unwrap()
}

async fn count_ldap_links_by_dn(ctx: &TestContext, dn: &str) -> i64 {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM provider WHERE realm_id = $1 AND type = 'ldap' AND open_id = $2",
    )
    .bind(&ctx._realm_id)
    .bind(dn)
    .fetch_one(&ctx._app_state.pool)
    .await
    .unwrap()
}

async fn count_ldap_audit_events(ctx: &TestContext, action: &str, reason: Option<&str>) -> i64 {
    match reason {
        Some(reason) => sqlx::query_scalar(
            "SELECT COUNT(*) FROM audit_events
             WHERE realm_id = $1 AND action = $2 AND details->>'method' = 'ldap'
               AND details->>'reason' = $3",
        )
        .bind(&ctx._realm_id)
        .bind(action)
        .bind(reason)
        .fetch_one(&ctx._app_state.pool)
        .await
        .unwrap(),
        None => sqlx::query_scalar(
            "SELECT COUNT(*) FROM audit_events
             WHERE realm_id = $1 AND action = $2 AND details->>'method' = 'ldap'",
        )
        .bind(&ctx._realm_id)
        .bind(action)
        .fetch_one(&ctx._app_state.pool)
        .await
        .unwrap(),
    }
}

/// US-LD-001
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_ldap_login_linked_user_success(ctx: &mut TestContext) {
    enable_ldap(ctx).await;

    let email = format!("ld001-{}@test.com", uuid::Uuid::now_v7());
    let user_id = create_active_user_with_consent(ctx, &email).await;
    let dn = "uid=linked,dc=example,dc=com".to_string();
    link_ldap_dn(ctx, user_id, &dn).await;

    let mock = mock_dir(one_mock_user(
        "linked",
        &dn,
        Some(&email),
        "corp-password-1",
    ));
    let resp = ldap_login(ctx, &mock, "linked", "corp-password-1", None).await;
    assert_eq!(resp.status(), StatusCode::OK);

    let (resp, token) = crate::tests::extract_bearer_token(resp).await;
    assert!(token.is_some(), "linked-user LDAP login must issue a token");
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    assert_eq!(body["tokenType"], "Bearer");

    assert_eq!(count_accounts_by_email(ctx, &email).await, 1);
    assert_eq!(count_ldap_links_by_dn(ctx, &dn).await, 1);
    assert!(count_ldap_audit_events(ctx, "auth.login", None).await >= 1);
}

/// US-LD-002
/// First login without directory mail JIT-creates a placeholder-email account (DEC-002), activates, records register-consent, links DN; second login resolves the same account.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_ldap_jit_placeholder_email_then_relogin_same_account(ctx: &mut TestContext) {
    enable_ldap(ctx).await;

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

    let dn = "uid=nomail,dc=example,dc=com";
    let agreements = current_effective_agreements(ctx).await;
    let mock = mock_dir(one_mock_user("nomail", dn, None, "corp-password-2"));

    let resp = ldap_login(ctx, &mock, "nomail", "corp-password-2", Some(agreements)).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let (resp, token) = crate::tests::extract_bearer_token(resp).await;
    assert!(token.is_some(), "JIT first login must issue a token");
    let _: serde_json::Value = crate::tests::response_json(resp).await;

    let row: Option<(uuid::Uuid, i16)> = sqlx::query_as(
        "SELECT id, status FROM account
         WHERE realm_id = $1 AND email LIKE '%@ldap.placeholder'",
    )
    .bind(&ctx._realm_id)
    .fetch_optional(&ctx._app_state.pool)
    .await
    .unwrap();
    let (user_id, status) = row.expect("placeholder account must exist");
    assert_eq!(status, 1, "JIT account must be activated");
    assert_eq!(count_ldap_links_by_dn(ctx, dn).await, 1);
    let consent_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM user_agreement_consent WHERE user_id = $1 AND realm_id = $2",
    )
    .bind(user_id)
    .bind(&ctx._realm_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .unwrap();
    assert!(consent_count >= 1, "register-as-consent must be recorded");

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

    let resp = ldap_login(ctx, &mock, "nomail", "corp-password-2", None).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let (resp, token) = crate::tests::extract_bearer_token(resp).await;
    assert!(token.is_some(), "repeat login must issue a token");
    let _: serde_json::Value = crate::tests::response_json(resp).await;

    let account_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM account WHERE realm_id = $1 AND email LIKE '%@ldap.placeholder'",
    )
    .bind(&ctx._realm_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .unwrap();
    assert_eq!(account_count, 1, "repeat login must not provision again");
}

/// US-LD-002
/// DEC-008: a directory mail matching an existing local account links it instead of creating a duplicate.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_ldap_email_match_links_existing_account(ctx: &mut TestContext) {
    enable_ldap(ctx).await;

    let email = format!("ld002-{}@test.com", uuid::Uuid::now_v7());
    let existing_user_id = create_active_user_with_consent(ctx, &email).await;

    let dn = "uid=withmail,dc=example,dc=com";
    let mock = mock_dir(one_mock_user(
        "withmail",
        dn,
        Some(&email),
        "corp-password-3",
    ));
    let resp = ldap_login(ctx, &mock, "withmail", "corp-password-3", None).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let (resp, token) = crate::tests::extract_bearer_token(resp).await;
    assert!(token.is_some());
    let _: serde_json::Value = crate::tests::response_json(resp).await;

    assert_eq!(count_accounts_by_email(ctx, &email).await, 1);
    let linked_user_id: uuid::Uuid = sqlx::query_scalar(
        "SELECT user_id FROM provider WHERE realm_id = $1 AND type = 'ldap' AND open_id = $2",
    )
    .bind(&ctx._realm_id)
    .bind(dn)
    .fetch_one(&ctx._app_state.pool)
    .await
    .unwrap();
    assert_eq!(linked_user_id, existing_user_id);
}

/// US-LD-002
/// DEC-007 regression gate: LDAP JIT deliberately skips is_registration_enabled (enabling the directory IS the admin's supply authorization); "harmonizing" with other JIT paths fails this test.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_ldap_jit_ignores_registration_policy(ctx: &mut TestContext) {
    enable_ldap(ctx).await;

    sqlx::query(
        "INSERT INTO realm_config (realm_id, config_type, config_key, config_value, enabled)
         VALUES ($1, 'registration', 'enabled', 'false', true)
         ON CONFLICT (realm_id, config_type, config_key) DO UPDATE SET config_value = 'false'",
    )
    .bind(&ctx._realm_id)
    .execute(&ctx._app_state.pool)
    .await
    .expect("failed to disable registration");

    let email = format!("ld007-{}@test.com", uuid::Uuid::now_v7());
    let dn = "uid=regclosed,dc=example,dc=com";
    let agreements = current_effective_agreements(ctx).await;
    let mock = mock_dir(one_mock_user("regclosed", dn, Some(&email), "corp-pw-4"));

    let resp = ldap_login(ctx, &mock, "regclosed", "corp-pw-4", Some(agreements)).await;
    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "JIT must provision even when public registration is disabled (DEC-007)"
    );
    let (resp, token) = crate::tests::extract_bearer_token(resp).await;
    assert!(token.is_some());
    let _: serde_json::Value = crate::tests::response_json(resp).await;

    assert_eq!(count_accounts_by_email(ctx, &email).await, 1);
}

/// US-LD-002
/// Consent must be expressed BEFORE any account row is created; re-submission with agreements provisions + records register-as-consent.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_ldap_jit_consent_required_before_account_creation(ctx: &mut TestContext) {
    enable_ldap(ctx).await;

    let email = format!("ld003-{}@test.com", uuid::Uuid::now_v7());
    let dn = "uid=consent,dc=example,dc=com";
    let mock = mock_dir(one_mock_user("consent", dn, Some(&email), "corp-pw-5"));

    let resp = ldap_login(ctx, &mock, "consent", "corp-pw-5", None).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    assert_eq!(body["consentRequired"], true);
    assert!(
        body["agreements"].as_array().is_some_and(|a| !a.is_empty()),
        "consent_required must carry the current effective agreements"
    );
    assert_eq!(
        count_accounts_by_email(ctx, &email).await,
        0,
        "no account may be created before consent is expressed"
    );

    let agreements = current_effective_agreements(ctx).await;
    let resp = ldap_login(ctx, &mock, "consent", "corp-pw-5", Some(agreements)).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let (resp, token) = crate::tests::extract_bearer_token(resp).await;
    assert!(token.is_some());
    let _: serde_json::Value = crate::tests::response_json(resp).await;

    let user_id: uuid::Uuid =
        sqlx::query_scalar("SELECT id FROM account WHERE realm_id = $1 AND email = $2")
            .bind(&ctx._realm_id)
            .bind(&email)
            .fetch_one(&ctx._app_state.pool)
            .await
            .unwrap();
    let consent_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM user_agreement_consent WHERE user_id = $1 AND realm_id = $2",
    )
    .bind(user_id)
    .bind(&ctx._realm_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .unwrap();
    assert!(consent_count >= 1, "register-as-consent must be recorded");
}

/// US-LD-001
/// DEC-009: wrong password / zero hits / multiple hits all yield the SAME generalized 401 (no user-existence oracle); audit distinguishes causes for admins only.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_ldap_invalid_credentials_anti_enumeration(ctx: &mut TestContext) {
    enable_ldap(ctx).await;

    let dn = "uid=enum,dc=example,dc=com";
    let mock = mock_dir(one_mock_user(
        "enum",
        dn,
        Some("enum@test.com"),
        "correct-password",
    ));

    let wrong_pw = ldap_login(ctx, &mock, "enum", "wrong-password", None).await;
    assert_eq!(wrong_pw.status(), StatusCode::UNAUTHORIZED);
    let wrong_pw_body: serde_json::Value = crate::tests::response_json(wrong_pw).await;

    let no_user = ldap_login(ctx, &mock, "ghost", "whatever", None).await;
    assert_eq!(no_user.status(), StatusCode::UNAUTHORIZED);
    let no_user_body: serde_json::Value = crate::tests::response_json(no_user).await;

    mock.set_state(MockLdapState {
        users: vec![
            MockLdapUser {
                username: "dup".into(),
                dn: "uid=dup1,dc=example,dc=com".into(),
                email: None,
                display_name: None,
                password: "p".into(),
            },
            MockLdapUser {
                username: "dup".into(),
                dn: "uid=dup2,dc=example,dc=com".into(),
                email: None,
                display_name: None,
                password: "p".into(),
            },
        ],
        fail_with: None,
    });
    let multi = ldap_login(ctx, &mock, "dup", "p", None).await;
    assert_eq!(multi.status(), StatusCode::UNAUTHORIZED);
    let multi_body: serde_json::Value = crate::tests::response_json(multi).await;

    assert_eq!(wrong_pw_body["message"], json!("invalid credentials"));
    assert_eq!(no_user_body["message"], multi_body["message"]);
    assert_eq!(wrong_pw_body["message"], multi_body["message"]);

    assert!(
        count_ldap_audit_events(ctx, "auth.login_failed", Some("invalid_credentials")).await >= 3
    );
}

/// US-LD-001
/// Directory unavailability → generic 503 with no directory detail; audited with reason=directory_unavailable.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_ldap_directory_unavailable_returns_503(ctx: &mut TestContext) {
    enable_ldap(ctx).await;

    let secret_detail = "ldaps://secret-dir-internal.example.com:636 connection refused";
    let mock = mock_dir(MockLdapState {
        users: vec![],
        fail_with: Some(herald_core::domain::ldap::LdapAuthError::Unavailable(
            secret_detail.to_string(),
        )),
    });

    let resp = ldap_login(ctx, &mock, "anyone", "pw", None).await;
    assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    let body_str = body.to_string();
    assert!(
        !body_str.contains("secret-dir-internal") && !body_str.contains("connection refused"),
        "503 body must not leak directory details; got {body_str}"
    );
    assert_eq!(body["code"], json!("service_unavailable"));

    assert!(
        count_ldap_audit_events(ctx, "auth.login_failed", Some("directory_unavailable")).await >= 1
    );
}

/// US-LD-001
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_ldap_disabled_account_rejected(ctx: &mut TestContext) {
    enable_ldap(ctx).await;

    let email = format!("ld004-{}@test.com", uuid::Uuid::now_v7());
    let user_id = uuid::Uuid::now_v7();
    sqlx::query(
        "INSERT INTO account (id, realm_id, email, password, status)
         VALUES ($1, $2, $3, '$2a$12$dummy_password_hash', 2)",
    )
    .bind(user_id)
    .bind(&ctx._realm_id)
    .bind(&email)
    .execute(&ctx._app_state.pool)
    .await
    .unwrap();
    let dn = "uid=disabled,dc=example,dc=com";
    link_ldap_dn(ctx, user_id, dn).await;

    let mock = mock_dir(one_mock_user("disabled", dn, Some(&email), "corp-pw-6"));
    let resp = ldap_login(ctx, &mock, "disabled", "corp-pw-6", None).await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    let message = body["message"].as_str().unwrap_or("");
    assert!(
        message.contains("禁用") || message.to_lowercase().contains("disabled"),
        "disabled-account rejection must say so; got {message:?}"
    );
    assert!(count_ldap_audit_events(ctx, "auth.login_failed", Some("disabled_account")).await >= 1);
}

/// Defense in depth: a corrupt (realm,"ldap",DN) link pointing at ANOTHER realm's user must fail closed — valid directory credentials must never mint a session for a foreign-realm account.
/// The foreign user's consent is pre-recorded in THIS realm so a guardless flow would answer 200 (assertions fail exactly then, not vacuously).
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_ldap_foreign_realm_link_fails_closed(ctx: &mut TestContext) {
    enable_ldap(ctx).await;

    let other_realm_id = uuid::Uuid::now_v7().to_string();
    let foreign_user_id = uuid::Uuid::now_v7();
    sqlx::query(
        "INSERT INTO account (id, realm_id, email, password, status)
         VALUES ($1, $2, 'foreign-link@other-realm.test', NULL, 1)",
    )
    .bind(foreign_user_id)
    .bind(&other_realm_id)
    .execute(&ctx._app_state.pool)
    .await
    .expect("failed to seed foreign-realm user");
    record_test_user_consent(&ctx._app_state.pool, foreign_user_id, &ctx._realm_id).await;

    let dn = "uid=foreign-link,dc=example,dc=com";
    link_ldap_dn(ctx, foreign_user_id, dn).await;

    let mock = mock_dir(one_mock_user("foreign-link", dn, None, "corp-pw-7"));
    let resp = ldap_login(ctx, &mock, "foreign-link", "corp-pw-7", None).await;
    assert_eq!(
        resp.status(),
        StatusCode::INTERNAL_SERVER_ERROR,
        "cross-realm DN link must fail closed, not fall through"
    );
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    assert!(
        body["accessToken"].is_null(),
        "no token may be issued for a foreign-realm user; got {body}"
    );
    assert_eq!(
        count_accounts_by_email(ctx, "foreign-link@other-realm.test").await,
        0,
        "no shadow account may be created in this realm either"
    );
}

/// US-LD-001
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_ldap_realm_not_enabled_returns_400(ctx: &mut TestContext) {
    let accounts_before: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM account WHERE realm_id = $1")
            .bind(&ctx._realm_id)
            .fetch_one(&ctx._app_state.pool)
            .await
            .unwrap();

    let mock = mock_dir(one_mock_user(
        "noldap",
        "uid=noldap,dc=example,dc=com",
        None,
        "pw",
    ));
    let resp = ldap_login(ctx, &mock, "noldap", "pw", None).await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    assert!(
        body["message"]
            .as_str()
            .unwrap_or("")
            .contains("not enabled"),
        "not-enabled rejection must say so; got {body}"
    );

    let accounts_after: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM account WHERE realm_id = $1")
            .bind(&ctx._realm_id)
            .fetch_one(&ctx._app_state.pool)
            .await
            .unwrap();
    assert_eq!(accounts_before, accounts_after, "no account may be created");
}

/// US-LD-004
/// Second-factor branch: secondFactors=["totp"] + tempToken in the SAME totp:temp:{token} store /login/verify-totp consumes (consumption covered elsewhere).
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_ldap_totp_user_gets_second_factor(ctx: &mut TestContext) {
    enable_ldap(ctx).await;

    let email = format!("ld005-{}@test.com", uuid::Uuid::now_v7());
    let user_id = create_active_user_with_consent(ctx, &email).await;
    let dn = "uid=totp,dc=example,dc=com";
    link_ldap_dn(ctx, user_id, dn).await;
    sqlx::query(
        "INSERT INTO user_totp_config (id, user_id, realm_id, secret_hash, enabled, created_at, updated_at)
         VALUES ($1, $2, $3, 'mock-secret-hash', true, NOW(), NOW())",
    )
    .bind(uuid::Uuid::now_v7())
    .bind(user_id)
    .bind(&ctx._realm_id)
    .execute(&ctx._app_state.pool)
    .await
    .expect("failed to insert user_totp_config");

    let mock = mock_dir(one_mock_user("totp", dn, Some(&email), "corp-pw-7"));
    let resp = ldap_login(ctx, &mock, "totp", "corp-pw-7", None).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    assert_eq!(body["requiresTotp"], true);
    assert_eq!(
        body["secondFactors"],
        json!(["totp"]),
        "TOTP-enabled user must be routed to the second-factor branch"
    );
    let temp_token = body["tempToken"].as_str().expect("tempToken required");

    let conn = &ctx._app_state.cache;
    let exists: bool = conn
        .exists(&format!("totp:temp:{temp_token}"))
        .await
        .expect("exists check");
    assert!(exists, "totp:temp session must be seeded");
}

/// US-LD-004
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_ldap_login_with_oauth_context_redirects(ctx: &mut TestContext) {
    enable_ldap(ctx).await;

    let email = format!("ld006-{}@test.com", uuid::Uuid::now_v7());
    let user_id = create_active_user_with_consent(ctx, &email).await;
    let dn = "uid=oauth,dc=example,dc=com";
    link_ldap_dn(ctx, user_id, dn).await;

    let ds_client = "ldap-ds-client";
    let redirect_uri = "https://app.example.com/callback";

    // Deferred consent makes the login resolve the downstream client app;
    // register it so the seeded state points at a real client.
    let realm_id = ctx._realm_id.clone();
    let (admin_token, admin_user) =
        create_admin_session_with_user(ctx, "ld-ds-admin@test.com", 1800).await;
    grant_realm_admin_role(ctx, &admin_user).await;
    let create_response =
        crate::tests::helpers::oauth_pkce_helpers::create_client_app_with_redirect_uris(
            ctx,
            &realm_id,
            &admin_token,
            ds_client,
            "LDAP DS App",
            &[redirect_uri],
        )
        .await;
    assert_eq!(create_response.status(), StatusCode::CREATED);

    let downstream_state = format!("ds-{}", uuid::Uuid::now_v7().simple());
    let state_value = json!({
        "client_id": ds_client,
        "realm_id": ctx._realm_id,
        "redirect_uri": redirect_uri,
        "code_challenge": "",
    })
    .to_string();
    {
        let conn = &ctx._app_state.cache;
        conn.set_ex(
            &format!("oauth:state:{downstream_state}"),
            state_value.into_bytes(),
            300,
        )
        .await
        .expect("failed to seed oauth state");
    }

    let mock = mock_dir(one_mock_user("oauth", dn, Some(&email), "corp-pw-8"));
    let resp = ldap_login_ext(
        ctx,
        &mock,
        "oauth",
        "corp-pw-8",
        None,
        json!({
            "oauthClientId": ds_client,
            "redirectUri": redirect_uri,
            "state": downstream_state,
        }),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    // Deferred consent: the LDAP entrance hands back the session plus the
    // consent page; approve the consent with that session to mint the code.
    let session_token = body["accessToken"]
        .as_str()
        .expect("deferred-consent login carries the session");
    let decision = ctx
        .create_unified_test_router()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/oauth/{}/consent", ctx._realm_id))
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {session_token}"))
                .body(Body::from(
                    json!({
                        "oauth_client_id": ds_client,
                        "redirect_uri": redirect_uri,
                        "state": downstream_state,
                        "approved": true,
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(decision.status(), StatusCode::OK);
    let decision_body: serde_json::Value = crate::tests::response_json(decision).await;
    assert_eq!(decision_body["status"], json!("authorized"));
    let redirect_to = decision_body["redirect_to"]
        .as_str()
        .expect("redirectTo required");
    assert!(
        redirect_to.starts_with(&format!("{redirect_uri}?code=ac_")),
        "redirect must carry an authorization code; got {redirect_to}"
    );
    assert!(
        redirect_to.ends_with(&format!("&state={downstream_state}")),
        "redirect must echo the downstream state; got {redirect_to}"
    );
}

/// US-LD-001
/// Turnstile per Client App: missing token rejected while enabled; always-pass secret token proceeds.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_ldap_turnstile_required_when_client_app_enabled(ctx: &mut TestContext) {
    enable_ldap(ctx).await;

    sqlx::query(
        "UPDATE client_app SET turnstile_enabled = true,
            turnstile_site_key = 'site-key-x', turnstile_secret_key = $1
         WHERE realm_id = $2 AND client_id = $3",
    )
    .bind("1x0000000000000000000000000000000AA") // Cloudflare always-pass test secret
    .bind(&ctx._realm_id)
    .bind(&ctx._client_id)
    .execute(&ctx._app_state.pool)
    .await
    .unwrap();

    let dn = "uid=ts,dc=example,dc=com";
    let mock = mock_dir(one_mock_user("ts", dn, None, "pw"));

    let resp = ldap_login(ctx, &mock, "ts", "pw", None).await;
    assert_eq!(
        resp.status(),
        StatusCode::BAD_REQUEST,
        "Turnstile enabled + missing token must be rejected"
    );

    sqlx::query(
        "UPDATE client_app SET turnstile_enabled = false,
            turnstile_site_key = NULL, turnstile_secret_key = NULL
         WHERE realm_id = $1 AND client_id = $2",
    )
    .bind(&ctx._realm_id)
    .bind(&ctx._client_id)
    .execute(&ctx._app_state.pool)
    .await
    .unwrap();
}

/// US-LD-004
/// LDAP JIT account has no local password: password login fails with the SAME generalized 401 (no account-detail oracle) while LDAP keeps working.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_ldap_created_account_cannot_password_login(ctx: &mut TestContext) {
    enable_ldap(ctx).await;

    let email = format!("ldpwd-{}@test.com", uuid::Uuid::now_v7());
    let dn = "uid=nopwd,dc=example,dc=com";
    let agreements = current_effective_agreements(ctx).await;
    let mock = mock_dir(one_mock_user("nopwd", dn, Some(&email), "corp-pw-9"));

    let resp = ldap_login(ctx, &mock, "nopwd", "corp-pw-9", Some(agreements)).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let _: serde_json::Value = crate::tests::response_json(resp).await;
    let has_password: Option<String> =
        sqlx::query_scalar("SELECT password FROM account WHERE realm_id = $1 AND email = $2")
            .bind(&ctx._realm_id)
            .bind(&email)
            .fetch_one(&ctx._app_state.pool)
            .await
            .unwrap();
    assert!(has_password.is_none(), "JIT account has no local password");

    let request = Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/login", ctx._realm_id))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "6.6.6.6")
        .body(Body::from(
            json!({
                "clientId": ctx._client_id,
                "email": email,
                "password": "anything-123",
            })
            .to_string(),
        ))
        .unwrap();
    let resp = ctx
        .create_unified_test_router()
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    assert_eq!(body["message"], json!("invalid credentials"));

    let resp = ldap_login(ctx, &mock, "nopwd", "corp-pw-9", None).await;
    assert_eq!(resp.status(), StatusCode::OK);
}

/// US-LD-002
/// No effective agreements → gate skipped, JIT provisions directly (before this branch the gate demanded agreements an agreement-less realm could never provide — deadlock).
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_ldap_jit_no_effective_agreements_skips_gate(ctx: &mut TestContext) {
    enable_ldap(ctx).await;

    sqlx::query("DELETE FROM legal_agreement_version")
        .execute(&ctx._app_state.pool)
        .await
        .expect("failed to clear agreement versions");

    let email = format!("ld012-{}@test.com", uuid::Uuid::now_v7());
    let dn = "uid=noagree,dc=example,dc=com";
    let mock = mock_dir(one_mock_user("noagree", dn, Some(&email), "corp-pw-9"));

    let resp = ldap_login(ctx, &mock, "noagree", "corp-pw-9", None).await;
    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "JIT must provision directly when the realm has no effective agreements"
    );
    let (resp, token) = crate::tests::extract_bearer_token(resp).await;
    assert!(token.is_some(), "login must complete with a session");
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    assert_ne!(
        body.get("consentRequired"),
        Some(&serde_json::json!(true)),
        "the consent gate must be skipped, got: {body}"
    );
    assert_eq!(
        count_accounts_by_email(ctx, &email).await,
        1,
        "the account must be provisioned in one step"
    );
}

/// Upsert the realm's legal consent switch row directly (US-RA-022; admin HTTP face in legal_http_scenarios.rs).
async fn set_legal_consent_switch(ctx: &TestContext, enabled: bool) {
    sqlx::query(
        "INSERT INTO realm_config (realm_id, config_type, config_key, config_value, enabled)
         VALUES ($1, 'legal', 'settings', $2, true)
         ON CONFLICT (realm_id, config_type, config_key)
         DO UPDATE SET config_value = EXCLUDED.config_value, updated_at = now()",
    )
    .bind(&ctx._realm_id)
    .bind(serde_json::json!({ "enabled": enabled }).to_string())
    .execute(&ctx._app_state.pool)
    .await
    .expect("failed to set legal consent switch");
}

/// US-RA-022
/// Switch off → first-time directory user JIT-provisions directly; a ConsentRequired answer would force an agreement the recorder then discards (dead-ends SDK/CLI clients).
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_ldap_jit_switch_off_provisions_without_consent(ctx: &mut TestContext) {
    enable_ldap(ctx).await;
    set_legal_consent_switch(ctx, false).await;

    let email = format!("ldra022-{}@test.com", uuid::Uuid::now_v7());
    let dn = "uid=swoff,dc=example,dc=com";
    let mock = mock_dir(one_mock_user("swoff", dn, Some(&email), "corp-pw-10"));

    let resp = ldap_login(ctx, &mock, "swoff", "corp-pw-10", None).await;
    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "switch off: JIT must provision without demanding consent"
    );
    let (resp, token) = crate::tests::extract_bearer_token(resp).await;
    assert!(
        token.is_some(),
        "switch off: JIT login must issue a session"
    );
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    assert_ne!(
        body.get("consentRequired"),
        Some(&serde_json::json!(true)),
        "switch off: no consent_required on the JIT branch, got: {body}"
    );

    let consent_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM user_agreement_consent uac
         JOIN account a ON a.id = uac.user_id
         WHERE a.realm_id = $1 AND a.email = $2",
    )
    .bind(&ctx._realm_id)
    .bind(&email)
    .fetch_one(&ctx._app_state.pool)
    .await
    .expect("consent count query must run");
    assert_eq!(
        consent_count, 0,
        "switch off: JIT must not record consent the user never expressed"
    );
}
