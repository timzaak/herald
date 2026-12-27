use crate::application::http::realm::CreateRealmValidator;
use crate::application::http::realm::UpdateRealmValidator;
use crate::application::http::realm::validators::InitialAdminUserValidator;
use crate::tests::helpers::auth_helpers::{create_admin_session_with_user, grant_realm_admin_role};
use crate::tests::response_json;
use crate::tests::schema_test_context::SchemaTestContext;
use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use herald_core::domain::authorization::permission_service::PermissionService;
use herald_core::domain::{
    authentication::BrowserTokenService, client::ports::ClientService, user::UserRepository,
};
use serde_json::json;
use test_context::test_context;
use tower::ServiceExt;

use SchemaTestContext as RealmTestContext;

#[test_context(RealmTestContext)]
#[tokio::test]
async fn test_create_realm_success(ctx: &mut RealmTestContext) {
    let (admin_token, admin_user_id) =
        create_admin_session_with_user(ctx, "realmtest@cas.com", 1800).await;
    grant_realm_admin_role(ctx, &admin_user_id).await;

    let app = ctx.create_unified_test_router();

    let payload = json!(CreateRealmValidator {
        id: None,
        name: "Test Realm Auto".to_string(),
        description: None,
        admin_user: InitialAdminUserValidator {
            email: "admin@test.com".to_string(),
            password: "password123".to_string(),
        },
    });

    let req = Request::builder()
        .method("POST")
        .uri("/api/realms")
        .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
        .header("content-type", "application/json")
        .body(Body::from(payload.to_string()))
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);

    let realm: serde_json::Value = response_json(resp).await;
    assert_eq!(realm["name"], "Test Realm Auto");
    assert!(!realm["id"].as_str().unwrap().is_empty());
    assert!(realm["meta"].is_null());

    let payload = json!(CreateRealmValidator {
        id: Some("customrealm".to_string()),
        name: "Custom Realm".to_string(),
        description: None,
        admin_user: InitialAdminUserValidator {
            email: "admin2@test.com".to_string(),
            password: "password123".to_string(),
        },
    });

    let req = Request::builder()
        .method("POST")
        .uri("/api/realms")
        .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
        .header("content-type", "application/json")
        .body(Body::from(payload.to_string()))
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);

    let realm: serde_json::Value = response_json(resp).await;
    assert_eq!(realm["id"], "customrealm");
    assert_eq!(realm["name"], "Custom Realm");
}

#[test_context(RealmTestContext)]
#[tokio::test]
async fn test_list_realms(ctx: &mut RealmTestContext) {
    let (admin_token, admin_user_id) =
        create_admin_session_with_user(ctx, "listrealms@cas.com", 1800).await;
    grant_realm_admin_role(ctx, &admin_user_id).await;

    let app = ctx.create_unified_test_router();

    let payload = json!(CreateRealmValidator {
        id: Some("listtest".to_string()),
        name: "List Test Realm".to_string(),
        description: None,
        admin_user: InitialAdminUserValidator {
            email: "listadmin@test.com".to_string(),
            password: "password123".to_string(),
        },
    });

    let req = Request::builder()
        .method("POST")
        .uri("/api/realms")
        .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
        .header("content-type", "application/json")
        .body(Body::from(payload.to_string()))
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);

    let req = Request::builder()
        .method("GET")
        .uri("/api/realms")
        .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
        .body(Body::empty())
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let response: serde_json::Value = response_json(resp).await;
    let realms = response["realms"].as_array().unwrap();
    assert!(!realms.is_empty());
    assert!(realms.iter().any(|r| r["id"] == ctx._realm_id));
}

#[test_context(RealmTestContext)]
#[tokio::test]
async fn test_update_realm(ctx: &mut RealmTestContext) {
    let (admin_token, admin_user_id) =
        create_admin_session_with_user(ctx, "updaterealm@cas.com", 1800).await;
    grant_realm_admin_role(ctx, &admin_user_id).await;

    let app = ctx.create_unified_test_router();

    let payload = json!(CreateRealmValidator {
        id: Some("updatetest".to_string()),
        name: "Original Name".to_string(),
        description: None,
        admin_user: InitialAdminUserValidator {
            email: "updateadmin@test.com".to_string(),
            password: "password123".to_string(),
        },
    });

    let req = Request::builder()
        .method("POST")
        .uri("/api/realms")
        .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
        .header("content-type", "application/json")
        .body(Body::from(payload.to_string()))
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);

    // Creation auto-creates a realm-admin user in "updatetest"; we drive the
    // update as that user to exercise self-realm editing.
    let realm_admin_user_id: uuid::Uuid = sqlx::query_scalar(
        "SELECT id FROM account WHERE realm_id = 'updatetest' AND email = 'updateadmin@test.com'",
    )
    .fetch_one(&ctx._app_state.pool)
    .await
    .expect("realm admin user should exist");

    let realm_admin_user = ctx
        ._app_state
        .user_repository
        .get_user_by_id(realm_admin_user_id)
        .await
        .unwrap();
    let first_party_app = ctx
        ._app_state
        .service
        .client_service()
        .get_client_app_by_client_id(&ctx._realm_id, &ctx._client_id)
        .await
        .unwrap();
    let realm_admin_token = ctx
        ._app_state
        .browser_token_service
        .create_first_party_token_family(&realm_admin_user, &first_party_app, None, None)
        .await
        .unwrap()
        .access_token;

    let role_id: uuid::Uuid = sqlx::query_scalar(
        "SELECT id FROM roles WHERE realm_id = 'updatetest' AND name = 'realm-admin'",
    )
    .fetch_optional(&ctx._app_state.pool)
    .await
    .unwrap()
    .expect("realm-admin role should exist in updatetest");

    sqlx::query(
        "INSERT INTO user_roles (id, user_id, role_id, realm_id, client_id, principal_type, principal_id)
         VALUES ($1, $2, $3, $4, $5, 'user', $2::text)
         ON CONFLICT DO NOTHING",
    )
    .bind(uuid::Uuid::now_v7())
    .bind(realm_admin_user_id)
    .bind(role_id)
    .bind("updatetest")
    .bind(&ctx._client_id)
    .execute(&ctx._app_state.pool)
    .await
    .expect("grant realm-admin role");

    let _ = ctx
        ._app_state
        .permission_checker
        .invalidate_user_role_cache("updatetest", &realm_admin_user_id.to_string())
        .await;

    let update_payload = json!(UpdateRealmValidator {
        name: "Updated Name".to_string(),
        description: None,
    });

    let req = Request::builder()
        .method("PUT")
        .uri("/api/realms/updatetest")
        .header(header::AUTHORIZATION, format!("Bearer {realm_admin_token}"))
        .header("content-type", "application/json")
        .body(Body::from(update_payload.to_string()))
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let realm: serde_json::Value = response_json(resp).await;
    assert_eq!(realm["id"], "updatetest");
    assert_eq!(realm["name"], "Updated Name");
}

#[test_context(RealmTestContext)]
#[tokio::test]
async fn test_create_realm_duplicate_id_fails(ctx: &mut RealmTestContext) {
    let (admin_token, admin_user_id) =
        create_admin_session_with_user(ctx, "duplicate@cas.com", 1800).await;
    grant_realm_admin_role(ctx, &admin_user_id).await;

    let app = ctx.create_unified_test_router();

    let payload = json!(CreateRealmValidator {
        id: Some("duplicate".to_string()),
        name: "First Realm".to_string(),
        description: None,
        admin_user: InitialAdminUserValidator {
            email: "dupadmin1@test.com".to_string(),
            password: "password123".to_string(),
        },
    });

    let req = Request::builder()
        .method("POST")
        .uri("/api/realms")
        .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
        .header("content-type", "application/json")
        .body(Body::from(payload.to_string()))
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);

    let payload = json!(CreateRealmValidator {
        id: Some("duplicate".to_string()),
        name: "Second Realm".to_string(),
        description: None,
        admin_user: InitialAdminUserValidator {
            email: "dupadmin2@test.com".to_string(),
            password: "password123".to_string(),
        },
    });

    let req = Request::builder()
        .method("POST")
        .uri("/api/realms")
        .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
        .header("content-type", "application/json")
        .body(Body::from(payload.to_string()))
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

    let error: serde_json::Value = response_json(resp).await;
    assert_eq!(error["code"], 400);
    assert!(error["message"].as_str().is_some());
}

#[test_context(RealmTestContext)]
#[tokio::test]
async fn test_delete_realm_success_and_wipes_data(ctx: &mut RealmTestContext) {
    let (admin_token, admin_user_id) =
        create_admin_session_with_user(ctx, "delete@cas.com", 1800).await;
    grant_realm_admin_role(ctx, &admin_user_id).await;

    let app = ctx.create_unified_test_router();

    let payload = json!(CreateRealmValidator {
        id: Some("deletetest".to_string()),
        name: "Delete Test Realm".to_string(),
        description: None,
        admin_user: InitialAdminUserValidator {
            email: "deleteadmin@test.com".to_string(),
            password: "password123".to_string(),
        },
    });

    let req = Request::builder()
        .method("POST")
        .uri("/api/realms")
        .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
        .header("content-type", "application/json")
        .body(Body::from(payload.to_string()))
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);

    let req = Request::builder()
        .method("DELETE")
        .uri("/api/realms/deletetest")
        .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
        .body(Body::empty())
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::NO_CONTENT,
        "realm.manage in the admin realm deletes the realm (realm.manage is the create/delete permission)"
    );

    let req = Request::builder()
        .method("GET")
        .uri("/api/realms/deletetest")
        .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
        .body(Body::empty())
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

#[test_context(RealmTestContext)]
#[tokio::test]
async fn test_delete_realm_rejects_admin_realm(ctx: &mut RealmTestContext) {
    let (admin_token, admin_user_id) =
        create_admin_session_with_user(ctx, "deleteadmin@cas.com", 1800).await;
    grant_realm_admin_role(ctx, &admin_user_id).await;

    let app = ctx.create_unified_test_router();

    let req = Request::builder()
        .method("DELETE")
        .uri("/api/realms/admin")
        .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
        .body(Body::empty())
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::BAD_REQUEST,
        "the admin realm hosts the platform operators — deletion must be refused"
    );
}

#[test_context(RealmTestContext)]
#[tokio::test]
async fn test_delete_realm_requires_realm_manage(ctx: &mut RealmTestContext) {
    let (admin_token, admin_user_id) =
        create_admin_session_with_user(ctx, "deletenoperm@cas.com", 1800).await;
    // Deliberately NOT granted realm-admin (no realm.manage).

    let app = ctx.create_unified_test_router();

    let req = Request::builder()
        .method("DELETE")
        .uri("/api/realms/some-other-realm")
        .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
        .body(Body::empty())
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::FORBIDDEN,
        "deletion requires realm.manage; a session without it must be denied"
    );
}

#[test_context(RealmTestContext)]
#[tokio::test]
async fn test_delete_missing_realm_returns_404(ctx: &mut RealmTestContext) {
    let (admin_token, admin_user_id) =
        create_admin_session_with_user(ctx, "delete404@cas.com", 1800).await;
    grant_realm_admin_role(ctx, &admin_user_id).await;

    let app = ctx.create_unified_test_router();

    let req = Request::builder()
        .method("DELETE")
        .uri("/api/realms/never-existed")
        .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
        .body(Body::empty())
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}
