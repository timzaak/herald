// US-ESI-008, US-ESI-009

use std::sync::Arc;

use axum::{
    Router,
    body::Body,
    http::{Method, Request, StatusCode, header},
};
use herald_core::domain::enterprise_identity::EnterpriseProtocol;
use herald_core::domain::organization::{
    CreateOrgDto, OrgActorOrigin, OrgCallerScope, OrganizationService,
};
use serde_json::json;
use test_context::test_context;
use tower::ServiceExt;
use uuid::Uuid;

use crate::application::http::server::create_api_routes;
use crate::tests::helpers::ldap_helpers::{MockLdapAuthenticator, MockLdapState, MockLdapUser};
use crate::tests::helpers::test_setup_helpers::create_test_user;
use crate::tests::response_json;
use crate::tests::schema_test_context::SchemaTestContext as TestContext;

pub(super) fn router_with_org_ldap(
    ctx: &TestContext,
    ldap_auth: Arc<MockLdapAuthenticator>,
) -> (Router, Arc<crate::AppState>) {
    let mut state = (*ctx._app_state).clone();
    state.enterprise_identity_enabled = true;
    state.ldap_authenticator = ldap_auth;
    let arc_state = Arc::new(state);
    let router = create_api_routes(arc_state.clone()).with_state((*arc_state).clone());
    (router, arc_state)
}

pub(super) async fn seed_org_with_ldap(ctx: &TestContext, client_id: &str) -> (Uuid, Uuid) {
    let owner_id: Uuid = sqlx::query_scalar(
        "INSERT INTO account (realm_id, email, password, status, email_verified)
         VALUES ($1, $2, NULL, 1, TRUE) RETURNING id",
    )
    .bind(&ctx._realm_id)
    .bind(format!(
        "ldap-owner-{}@example.com",
        Uuid::now_v7().simple()
    ))
    .fetch_one(&ctx._app_state.pool)
    .await
    .expect("seed owner");

    let app_id: Uuid = sqlx::query_scalar(
        "INSERT INTO client_app (realm_id, client_id, name, enabled, is_first_party, allowed_origins, redirect_uris)
         VALUES ($1, $2, 'Org LDAP App', TRUE, FALSE, '[\"http://localhost:5173\"]'::jsonb, '[\"http://localhost:5173/cb\"]'::jsonb)
         RETURNING id",
    )
    .bind(&ctx._realm_id)
    .bind(client_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .expect("seed app");

    let caller = OrgCallerScope {
        realm_id: ctx._realm_id.clone(),
        client_app_id: app_id,
        client_id: client_id.to_string(),
        client_app_name: "Org LDAP App".to_string(),
        api_key_id: "test-key".to_string(),
        origin: OrgActorOrigin::ClientCredential,
    };
    let created = ctx
        ._app_state
        .org_service
        .create_org(
            caller,
            CreateOrgDto {
                external_id: format!("ldap-org-{}", Uuid::now_v7().simple()),
                name: Some("Acme LDAP Org".to_string()),
                owner_user_id: owner_id,
            },
            herald_core::domain::AuditContext::ext_client(client_id, None, String::new(), None),
        )
        .await
        .expect("create org");

    ctx._app_state
        .enterprise_identity_repo
        .upsert_connection(
            &ctx._realm_id,
            app_id,
            created.organization.id,
            EnterpriseProtocol::Ldap,
            json!({
                "url": "ldaps://ldap.acme.example:636",
                "starttls": false,
                "baseDn": "dc=acme,dc=example",
                "bindDn": "cn=svc,dc=acme,dc=example",
                "userFilter": "(uid={login})",
                "mailAttribute": "mail",
                "displayNameAttribute": "cn"
            }),
            None,
            false,
            None,
        )
        .await
        .expect("save ldap");

    ctx._app_state
        .enterprise_identity_repo
        .set_connection_enabled(
            &ctx._realm_id,
            app_id,
            created.organization.id,
            EnterpriseProtocol::Ldap,
            true,
        )
        .await
        .expect("enable ldap");

    (app_id, created.organization.id)
}

#[test_context(TestContext)]
#[tokio::test]
async fn org_ldap_login_succeeds_for_linked_user_and_returns_503_without_fallback(
    ctx: &mut TestContext,
) {
    let client_id = "org-ldap-app";
    let (app_id, org_id) = seed_org_with_ldap(ctx, client_id).await;
    let email = "bob@acme.example";
    create_test_user(ctx, email, "ignored-pw").await;
    let bob_uid: Uuid =
        sqlx::query_scalar("SELECT id FROM account WHERE realm_id = $1 AND email = $2")
            .bind(&ctx._realm_id)
            .bind(email)
            .fetch_one(&ctx._app_state.pool)
            .await
            .expect("bob uid");

    ctx._app_state
        .enterprise_identity_repo
        .create_identity_link(
            &ctx._realm_id,
            app_id,
            org_id,
            EnterpriseProtocol::Ldap,
            "uid=bob,dc=acme,dc=example",
            bob_uid,
            Some(email),
            Some("Bob"),
        )
        .await
        .expect("link bob");

    let ldap_auth = Arc::new(MockLdapAuthenticator::new(MockLdapState {
        users: vec![MockLdapUser {
            username: "bob".to_string(),
            password: "corp-password".to_string(),
            dn: "uid=bob,dc=acme,dc=example".to_string(),
            email: Some(email.to_string()),
            display_name: Some("Bob".to_string()),
        }],
        fail_with: None,
    }));

    let (router, state) = router_with_org_ldap(ctx, ldap_auth.clone());

    use super::consent_gate_scenarios::{publish_new_version_as_admin, set_legal_consent_switch};
    let publish = || publish_new_version_as_admin(ctx, &ctx._realm_id, "terms_of_service");
    let current_tos = || {
        sqlx::query_scalar::<_,Uuid>(
        "SELECT consented_version_id FROM user_agreement_consent WHERE user_id = $1 AND agreement_type = 'terms_of_service'",
    ).bind(bob_uid).fetch_one(&state.pool)
    };
    let original = current_tos().await.unwrap();
    let updated = publish().await;
    assert_ne!(original, updated);
    set_legal_consent_switch(ctx, &ctx._realm_id, false).await;

    let req = Request::builder()
        .method(Method::POST)
        .uri(format!(
            "/api/auth/org-ldap/{}/{org_id}/login",
            ctx._realm_id
        ))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "clientId": client_id,
                "username": "bob",
                "password": "corp-password"
            })
            .to_string(),
        ))
        .expect("build req");
    let resp = router.clone().oneshot(req).await.expect("send");
    assert_eq!(resp.status(), StatusCode::OK);
    let body: serde_json::Value = response_json(resp).await;
    assert_eq!(body["status"], json!("authenticated"));
    assert!(body["accessToken"].is_string());

    assert_eq!(current_tos().await.unwrap(), original);
    set_legal_consent_switch(ctx, &ctx._realm_id, true).await;

    let nonce = Uuid::now_v7().to_string();
    let callback = "http://localhost:5173/cb";
    let key = format!("oauth:state:{nonce}");
    let authorization = json!({"client_id":client_id, "realm_id":ctx._realm_id, "redirect_uri":callback,"code_challenge":"stored-pkce"});
    state
        .cache
        .set_ex(&key, authorization.to_string().into_bytes(), 60)
        .await
        .unwrap();
    let login = |client: &str| {
        Request::post(format!(
            "/api/auth/org-ldap/{}/{org_id}/login",
            ctx._realm_id
        ))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({"clientId":client_id,"username":"bob","password":"corp-password",
            "oauthClientId":client,"redirectUri":callback,"state":nonce})
            .to_string(),
        ))
        .unwrap()
    };
    assert_eq!(
        router
            .clone()
            .oneshot(login("different-app"))
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    let resp = router.clone().oneshot(login(client_id)).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body: serde_json::Value = response_json(resp).await;
    // Deferred consent: the org login mints the session plus the consent page
    // instead of the code; approve the consent with that session to mint it.
    let session_token = body["accessToken"].as_str().unwrap();
    let consent_uri = body["redirectUrl"].as_str().unwrap();
    assert!(consent_uri.contains(&format!("/{}/auth/consent?", ctx._realm_id)));
    let decision_req = Request::builder()
        .method(Method::POST)
        .uri(format!("/api/oauth/{}/consent", ctx._realm_id))
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {session_token}"))
        .body(Body::from(
            json!({
                "oauth_client_id": client_id,
                "redirect_uri": callback,
                "state": nonce,
                "approved": true,
            })
            .to_string(),
        ))
        .expect("build decision req");
    let decision = router
        .clone()
        .oneshot(decision_req)
        .await
        .expect("send decision");
    assert_eq!(decision.status(), StatusCode::OK);
    let decision_body: serde_json::Value = response_json(decision).await;
    assert_eq!(decision_body["status"], json!("authorized"));
    let uri = decision_body["redirect_to"].as_str().unwrap();
    assert!(uri.starts_with(&format!("{callback}?code=ac_")));
    assert!(uri.contains(&format!("&state={nonce}")));
    assert!(state.cache.get(&key).await.unwrap().is_none());

    assert_eq!(current_tos().await.unwrap(), updated);
    let agreements: serde_json::Value = sqlx::query_scalar(
        "SELECT details->'agreements' FROM audit_events WHERE target_id = $1 AND action = 'agreement.consent' AND details->>'source' = 'enterprise_login'",
    ).bind(bob_uid.to_string()).fetch_one(&state.pool).await.unwrap();
    assert_eq!(
        agreements,
        json!([{"agreement_type":"terms_of_service","version_id":updated}]),
        "only the changed agreement should be recorded"
    );

    // TOTP enrollment needs a fresh-consent password session, so it must run
    // before the agreement publication below; the MFA completion is still what
    // records consent for that newest version.
    super::user_passkey_scenarios::setup_realm_totp_config(ctx, true, false).await;
    unsafe { std::env::set_var("TOTP_SECRET_KEY", "test_key_32_bytes_long_1234567890") };
    let session =
        super::user_passkey_scenarios::create_session(ctx, "bob@acme.example", "ignored-pw").await;
    let (_, backup_codes) =
        crate::tests::helpers::auth_helpers::enable_totp_for_session(ctx, &session, "ignored-pw")
            .await;
    let code = backup_codes
        .first()
        .expect("TOTP setup should return backup codes")
        .as_str();
    let latest = publish().await;
    let req = Request::post(format!(
        "/api/auth/org-ldap/{}/{org_id}/login",
        ctx._realm_id
    ))
    .header(header::CONTENT_TYPE, "application/json")
    .body(Body::from(
        json!({"clientId":client_id,"username":"bob","password":"corp-password"}).to_string(),
    ))
    .unwrap();
    let response = router.clone().oneshot(req).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let pending: serde_json::Value = response_json(response).await;
    assert!(pending.get("accessToken").is_none());
    assert!(pending.get("redirectUrl").is_none());
    let token = pending["challengeToken"].as_str().unwrap();
    assert_eq!(
        current_tos().await.unwrap(),
        updated,
        "MFA must precede consent"
    );
    let verify = || {
        Request::post(format!("/api/auth/{}/login/verify-totp", ctx._realm_id))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({"tempToken":token, "backupCode":code}).to_string(),
            ))
            .unwrap()
    };
    let response = router.clone().oneshot(verify()).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let completed: serde_json::Value = response_json(response).await;
    assert!(completed["accessToken"].is_string());
    assert_eq!(current_tos().await.unwrap(), latest);
    assert_eq!(
        router.clone().oneshot(verify()).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );

    ldap_auth.set_state(MockLdapState {
        users: Vec::new(),
        fail_with: Some(herald_core::domain::ldap::LdapAuthError::Unavailable(
            "directory timeout".to_string(),
        )),
    });
    let req = Request::builder()
        .method(Method::POST)
        .uri(format!(
            "/api/auth/org-ldap/{}/{org_id}/login",
            ctx._realm_id
        ))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "clientId": client_id,
                "username": "bob",
                "password": "corp-password"
            })
            .to_string(),
        ))
        .expect("build req");
    let resp = router.clone().oneshot(req).await.expect("send");
    assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
}
