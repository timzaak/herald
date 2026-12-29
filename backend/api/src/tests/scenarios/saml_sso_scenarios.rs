// US-ESI-002, US-ESI-003

use std::sync::Arc;

use axum::{
    Router,
    body::Body,
    http::{Method, Request, StatusCode, header},
};
use herald_core::domain::enterprise_identity::EnterpriseProtocol;
use serde_json::json;
use test_context::test_context;
use tower::ServiceExt;
use uuid::Uuid;

use crate::application::http::server::create_api_routes;
use crate::tests::helpers::test_setup_helpers::create_test_user;
use crate::tests::response_json;
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use herald_api_auth::enterprise_pending::{EnterpriseResolveOutcome, resolve_enterprise_identity};
use herald_core::domain::organization::{
    CreateOrgDto, OrgActorOrigin, OrgCallerScope, OrganizationService,
};

fn enabled_router(ctx: &TestContext) -> (Router, Arc<crate::AppState>) {
    let mut state = (*ctx._app_state).clone();
    state.enterprise_identity_enabled = true;
    let arc_state = Arc::new(state);
    let router = create_api_routes(arc_state.clone()).with_state((*arc_state).clone());
    (router, arc_state)
}

async fn seed_org_with_saml(ctx: &TestContext, client_id: &str) -> (Uuid, Uuid) {
    let owner_id: Uuid = sqlx::query_scalar(
        "INSERT INTO account (realm_id, email, password, status, email_verified)
         VALUES ($1, $2, NULL, 1, TRUE) RETURNING id",
    )
    .bind(&ctx._realm_id)
    .bind(format!(
        "saml-owner-{}@example.com",
        Uuid::now_v7().simple()
    ))
    .fetch_one(&ctx._app_state.pool)
    .await
    .expect("seed owner");

    let app_id: Uuid = sqlx::query_scalar(
        "INSERT INTO client_app (realm_id, client_id, name, enabled, is_first_party, allowed_origins, redirect_uris)
         VALUES ($1, $2, 'SAML App', TRUE, FALSE, '[\"http://localhost:5173\"]'::jsonb, '[\"http://localhost:5173/cb\"]'::jsonb)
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
        client_app_name: "SAML App".to_string(),
        api_key_id: "test-key".to_string(),
        origin: OrgActorOrigin::ClientCredential,
    };
    let org = ctx
        ._app_state
        .org_service
        .create_org(
            caller,
            CreateOrgDto {
                external_id: format!("saml-org-{}", Uuid::now_v7().simple()),
                name: Some("Acme SAML Org".to_string()),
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
            org.organization.id,
            EnterpriseProtocol::Saml,
            json!({
                "idpEntityId": "https://idp.acme.example",
                "ssoUrl": "https://idp.acme.example/sso",
                "idpCertificates": []
            }),
            None,
            false,
            None,
        )
        .await
        .expect("save saml");
    ctx._app_state
        .enterprise_identity_repo
        .set_connection_enabled(
            &ctx._realm_id,
            app_id,
            org.organization.id,
            EnterpriseProtocol::Saml,
            true,
        )
        .await
        .expect("enable saml");

    (app_id, org.organization.id)
}

#[test_context(TestContext)]
#[tokio::test]
async fn saml_metadata_status_and_replayed_acs_rejected(ctx: &mut TestContext) {
    let (router, _) = enabled_router(ctx);
    let client_id = "saml-test-client";
    let (_app_id, org_id) = seed_org_with_saml(ctx, client_id).await;

    let req = Request::builder()
        .method(Method::GET)
        .uri(format!(
            "/api/auth/enterprise/{}/{}/status?client_id={client_id}",
            ctx._realm_id, org_id
        ))
        .body(Body::empty())
        .expect("build req");
    let resp = router.clone().oneshot(req).await.expect("send");
    assert_eq!(resp.status(), StatusCode::OK);
    let body: serde_json::Value = response_json(resp).await;
    assert_eq!(body["available"], json!(true));
    assert_eq!(body["protocol"], json!("saml"));

    let req = Request::builder()
        .method(Method::GET)
        .uri(format!(
            "/api/auth/saml/{}/{}/metadata",
            ctx._realm_id, org_id
        ))
        .body(Body::empty())
        .expect("build req");
    let resp = router.clone().oneshot(req).await.expect("send");
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .expect("read body");
    let xml = String::from_utf8(bytes.to_vec()).expect("utf8");
    assert!(xml.contains("EntityDescriptor"));
    assert!(xml.contains(&format!("/api/auth/saml/{}/{org_id}/acs", ctx._realm_id)));

    let req = Request::builder()
        .method(Method::POST)
        .uri(format!("/api/auth/saml/{}/{}/acs", ctx._realm_id, org_id))
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(
            "SAMLResponse=invalid&RelayState=replayed-state-token",
        ))
        .expect("build req");
    let resp = router.clone().oneshot(req).await.expect("send");
    assert_eq!(resp.status(), StatusCode::SEE_OTHER);
    let location = resp
        .headers()
        .get(header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(location.contains("enterprise_error=saml_response_replayed"));
}

#[test_context(TestContext)]
#[tokio::test]
async fn non_scim_first_login_requires_email_and_verifies_existing_account(ctx: &mut TestContext) {
    let (router, state) = enabled_router(ctx);
    let client_id = "saml-pending-client";
    let (app_id, org_id) = seed_org_with_saml(ctx, client_id).await;

    let existing_email = "existing-member@acme.example";
    let existing_password = "RealPassword123!";
    let account = create_test_user(ctx, existing_email, existing_password).await;
    sqlx::query("DELETE FROM user_agreement_consent WHERE user_id = $1")
        .bind(account)
        .execute(&state.pool)
        .await
        .unwrap();
    let consent_count = || {
        sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM user_agreement_consent WHERE user_id = $1",
        )
        .bind(account)
        .fetch_one(&state.pool)
    };

    let outcome = resolve_enterprise_identity(
        &state,
        &ctx._realm_id,
        app_id,
        org_id,
        Some("Acme SAML Org".to_string()),
        EnterpriseProtocol::Saml,
        "idp-subject-001",
        None,
        Some("Alice".to_string()),
        Some(client_id.to_string()),
        Some("http://localhost:5173/cb".to_string()),
        None,
    )
    .await
    .expect("resolve");

    let token = match outcome {
        EnterpriseResolveOutcome::PendingChallenge { token, status } => {
            assert_eq!(status, "needs_email");
            token
        }
        other => panic!("expected PendingChallenge, got {other:?}"),
    };

    let req = Request::builder()
        .method(Method::POST)
        .uri(format!("/api/auth/enterprise/pending/{token}/submit-email"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({ "email": existing_email }).to_string()))
        .expect("build req");
    let resp = router.clone().oneshot(req).await.expect("send");
    assert_eq!(resp.status(), StatusCode::OK);
    let body: serde_json::Value = response_json(resp).await;
    assert_eq!(body["nextStep"], json!("verify_existing_account"));

    let digest = herald_core::domain::common::code_digest::hash_verification_code(
        "previous@example.org\x00123456",
    );
    state
        .cache
        .set_ex(&format!("ent:pending:otp:{token}"), digest.into_bytes(), 60)
        .await
        .unwrap();
    let req = Request::post(format!(
        "/api/auth/enterprise/pending/{token}/verify-existing-account"
    ))
    .header(header::CONTENT_TYPE, "application/json")
    .body(Body::from(
        json!({"method":"email_otp","code":"123456"}).to_string(),
    ))
    .unwrap();
    assert_eq!(
        router.clone().oneshot(req).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );

    let req = Request::builder()
        .method(Method::POST)
        .uri(format!(
            "/api/auth/enterprise/pending/{token}/verify-existing-account"
        ))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({ "method": "password", "password": "wrong-password" }).to_string(),
        ))
        .expect("build req");
    let resp = router.clone().oneshot(req).await.expect("send");
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    let link = state
        .enterprise_identity_repo
        .find_link_by_subject(org_id, EnterpriseProtocol::Saml, "idp-subject-001")
        .await
        .expect("lookup");
    assert!(link.is_none());

    assert_eq!(
        consent_count().await.unwrap(),
        0,
        "failed verification must not record consent"
    );

    let req = Request::builder()
        .method(Method::POST)
        .uri(format!(
            "/api/auth/enterprise/pending/{token}/verify-existing-account"
        ))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({ "method": "password", "password": existing_password }).to_string(),
        ))
        .expect("build req");
    let resp = router.clone().oneshot(req).await.expect("send");
    assert_eq!(resp.status(), StatusCode::OK);
    let body: serde_json::Value = response_json(resp).await;
    assert_eq!(body["nextStep"], json!("completed"));
    assert!(body["accessToken"].is_string());
    assert_eq!(
        consent_count().await.unwrap(),
        2,
        "successful SAML binding records both effective agreements"
    );

    let link = state
        .enterprise_identity_repo
        .find_link_by_subject(org_id, EnterpriseProtocol::Saml, "idp-subject-001")
        .await
        .expect("lookup");
    assert!(link.is_some());
}

#[test_context(TestContext)]
#[tokio::test]
async fn pending_challenge_expires_when_the_connection_is_disabled(ctx: &mut TestContext) {
    let (router, state) = enabled_router(ctx);
    let client = "saml-disable";
    let (app, org) = seed_org_with_saml(ctx, client).await;
    let outcome = resolve_enterprise_identity(
        &state,
        &ctx._realm_id,
        app,
        org,
        None,
        EnterpriseProtocol::Saml,
        "pending-user",
        None,
        None,
        Some(client.into()),
        None,
        None,
    )
    .await
    .unwrap();
    let EnterpriseResolveOutcome::PendingChallenge { token, .. } = outcome else {
        panic!("expected pending login")
    };
    state
        .enterprise_identity_repo
        .set_connection_enabled(&ctx._realm_id, app, org, EnterpriseProtocol::Saml, false)
        .await
        .unwrap();
    let req = Request::get(format!("/api/auth/enterprise/pending/{token}"))
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        router.oneshot(req).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
}
