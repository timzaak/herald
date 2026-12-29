// US-ESI-001

use std::sync::Arc;

use axum::{
    Router,
    body::Body,
    http::{Method, Request, StatusCode, header},
};
use serde_json::{Value, json};
use test_context::test_context;
use tower::ServiceExt;
use uuid::Uuid;

use crate::application::http::server::create_api_routes;
use crate::tests::helpers::auth_helpers::{create_admin_session_with_user, grant_realm_admin_role};
use crate::tests::helpers::rbac_helpers::grant_single_permission;
use crate::tests::helpers::test_setup_helpers::create_test_user;
use crate::tests::response_json;
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use herald_core::domain::organization::{ORG_TIER_OWNER, OrganizationService};

fn enabled_router(ctx: &TestContext) -> Router {
    let mut state = (*ctx._app_state).clone();
    state.enterprise_identity_enabled = true;
    let arc_state = Arc::new(state);
    create_api_routes(arc_state.clone()).with_state((*arc_state).clone())
}

async fn seed_client_app_and_org(
    ctx: &TestContext,
    client_id: &str,
    external_id: &str,
) -> (Uuid, Uuid) {
    let owner_id: Uuid = sqlx::query_scalar(
        "INSERT INTO account (realm_id, email, password, status, email_verified)
         VALUES ($1, $2, NULL, 1, TRUE) RETURNING id",
    )
    .bind(&ctx._realm_id)
    .bind(format!("owner-{}@example.com", Uuid::now_v7().simple()))
    .fetch_one(&ctx._app_state.pool)
    .await
    .expect("seed owner");

    let app_id: Uuid = sqlx::query_scalar(
        "INSERT INTO client_app (realm_id, client_id, name, enabled, is_first_party, allowed_origins, redirect_uris)
         VALUES ($1, $2, $3, TRUE, FALSE, '[\"http://localhost:5173\"]'::jsonb, '[\"http://localhost:5173/cb\"]'::jsonb)
         RETURNING id",
    )
    .bind(&ctx._realm_id)
    .bind(client_id)
    .bind(format!("App {client_id}"))
    .fetch_one(&ctx._app_state.pool)
    .await
    .expect("seed client app");

    let caller = herald_core::domain::organization::OrgCallerScope {
        realm_id: ctx._realm_id.clone(),
        client_app_id: app_id,
        client_id: client_id.to_string(),
        client_app_name: format!("App {client_id}"),
        api_key_id: "test-key".to_string(),
        origin: herald_core::domain::organization::OrgActorOrigin::ClientCredential,
    };
    let created = ctx
        ._app_state
        .org_service
        .create_org(
            caller,
            herald_core::domain::organization::CreateOrgDto {
                external_id: external_id.to_string(),
                name: Some(format!("Org {external_id}")),
                owner_user_id: owner_id,
            },
            herald_core::domain::AuditContext::ext_client(client_id, None, String::new(), None),
        )
        .await
        .expect("create org");

    let role_name: String = sqlx::query_scalar(
        "SELECT r.name FROM org_memberships m JOIN roles r ON r.id = m.role_id WHERE m.org_id = $1 AND m.user_id = $2",
    )
    .bind(created.organization.id)
    .bind(owner_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .expect("owner role");
    assert_eq!(role_name, ORG_TIER_OWNER);

    (app_id, created.organization.id)
}

async fn send_admin_json(
    router: &Router,
    method: Method,
    uri: &str,
    token: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let builder = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json");
    let req = builder
        .body(match body {
            Some(v) => Body::from(v.to_string()),
            None => Body::empty(),
        })
        .expect("build request");
    let resp = router.clone().oneshot(req).await.expect("send request");
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .expect("read body");
    let json = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).expect("valid json body")
    };
    (status, json)
}

#[test_context(TestContext)]
#[tokio::test]
async fn deploy_switch_off_hides_public_signal_and_unmounts_routes(ctx: &mut TestContext) {
    let default_router =
        create_api_routes(ctx._app_state.clone()).with_state((*ctx._app_state).clone());
    let public_req = Request::builder()
        .method(Method::GET)
        .uri(format!("/api/public-config/{}", ctx._realm_id))
        .body(Body::empty())
        .expect("build request");
    let public_resp = default_router
        .clone()
        .oneshot(public_req)
        .await
        .expect("send");
    assert_eq!(public_resp.status(), StatusCode::OK);
    let body: Value = response_json(public_resp).await;
    assert_eq!(body["enterpriseIdentityEnabled"], json!(false));

    let email = "admin-off@example.com";
    create_test_user(ctx, email, "password123").await;
    let (token, uid) = create_admin_session_with_user(ctx, email, 1800).await;
    grant_realm_admin_role(ctx, &uid).await;

    let (status, _) = send_admin_json(
        &default_router,
        Method::GET,
        "/api/admin/enterprise-identity/apps",
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[test_context(TestContext)]
#[tokio::test]
async fn admin_endpoints_enforce_dual_permissions(ctx: &mut TestContext) {
    let router = enabled_router(ctx);
    let email = "partial-perm@example.com";
    create_test_user(ctx, email, "password123").await;
    let (token, uid) = create_admin_session_with_user(ctx, email, 1800).await;
    grant_single_permission(ctx, &uid, "settings", "view").await;
    let (status, _) = send_admin_json(
        &router,
        Method::GET,
        "/api/admin/enterprise-identity/apps",
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    grant_single_permission(ctx, &uid, "orgs", "view").await;
    let (status, body) = send_admin_json(
        &router,
        Method::GET,
        "/api/admin/enterprise-identity/apps",
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["apps"].is_array());

    let (app_id, org_id) = seed_client_app_and_org(ctx, "esi-perm-app", "acme-perm").await;
    let conn_uri =
        format!("/api/admin/enterprise-identity/apps/{app_id}/orgs/{org_id}/connections/saml");
    let (write_status, _) = send_admin_json(
        &router,
        Method::PUT,
        &conn_uri,
        &token,
        Some(json!({ "config": { "idpEntityId": "https://idp.example.com", "ssoUrl": "https://idp.example.com/sso" } })),
    )
    .await;
    assert_eq!(write_status, StatusCode::FORBIDDEN);
}

#[test_context(TestContext)]
#[tokio::test]
async fn connection_lifecycle_version_conflict_exclusivity_and_single_show_token(
    ctx: &mut TestContext,
) {
    let router = enabled_router(ctx);
    let email = "esi-full-admin@example.com";
    create_test_user(ctx, email, "password123").await;
    let (token, uid) = create_admin_session_with_user(ctx, email, 1800).await;
    grant_realm_admin_role(ctx, &uid).await;

    let (app_id, org_id) = seed_client_app_and_org(ctx, "esi-life-app", "acme-life").await;
    let base = format!("/api/admin/enterprise-identity/apps/{app_id}/orgs/{org_id}/connections");

    let (st, res) = send_admin_json(
        &router,
        Method::PUT,
        &format!("{base}/saml"),
        &token,
        Some(json!({
            "config": {
                "idpEntityId": "https://idp.acme.example",
                "ssoUrl": "https://idp.acme.example/sso",
                "idpCertificates": [
                    { "pem": "CERT-1", "fingerprintSha256": "fp-1" },
                    { "pem": "CERT-2", "fingerprintSha256": "fp-2" }
                ]
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(res["enabled"], json!(false));
    assert_eq!(res["version"], json!(1));
    assert_eq!(res["idpCertificates"].as_array().map(|a| a.len()), Some(2));

    let (st, _) = send_admin_json(
        &router,
        Method::PUT,
        &format!("{base}/saml"),
        &token,
        Some(json!({
            "expectedVersion": 1,
            "config": {
                "idpEntityId": "https://idp.acme.example",
                "ssoUrl": "https://idp.acme.example/sso",
                "idpCertificates": [
                    { "pem": "CERT-1", "fingerprintSha256": "fp-1" },
                    { "pem": "CERT-2", "fingerprintSha256": "fp-2" },
                    { "pem": "CERT-3", "fingerprintSha256": "fp-3" }
                ]
            }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    let (st, _) = send_admin_json(
        &router,
        Method::PUT,
        &format!("{base}/saml"),
        &token,
        Some(json!({
            "expectedVersion": 99,
            "config": { "idpEntityId": "https://idp.acme.example", "ssoUrl": "https://idp.acme.example/sso" }
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);

    let (st, _) = send_admin_json(
        &router,
        Method::POST,
        &format!("{base}/saml/enable"),
        &token,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _) = send_admin_json(
        &router,
        Method::PUT,
        &format!("{base}/ldap"),
        &token,
        Some(json!({
            "config": {
                "url": "ldaps://ldap.acme.example:636",
                "starttls": false,
                "baseDn": "dc=acme,dc=example",
                "bindDn": "cn=svc,dc=acme,dc=example",
                "userFilter": "(uid={login})",
                "mailAttribute": "mail",
                "displayNameAttribute": "cn"
            },
            "bindPassword": "secret-bind-password"
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _) = send_admin_json(
        &router,
        Method::POST,
        &format!("{base}/ldap/enable"),
        &token,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);

    let (st, _) = send_admin_json(
        &router,
        Method::POST,
        &format!("{base}/saml/disable"),
        &token,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _) = send_admin_json(
        &router,
        Method::POST,
        &format!("{base}/ldap/enable"),
        &token,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let (st, tok_res) = send_admin_json(
        &router,
        Method::POST,
        &format!("{base}/scim/token/rotate"),
        &token,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let plaintext = tok_res["token"].as_str().expect("token").to_string();
    assert!(plaintext.starts_with("hld_scim_"));

    let (st, detail) =
        send_admin_json(&router, Method::GET, &format!("{base}/scim"), &token, None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(detail["scimToken"]["hasActiveToken"], json!(true));
    assert!(!detail.to_string().contains(&plaintext));
}
