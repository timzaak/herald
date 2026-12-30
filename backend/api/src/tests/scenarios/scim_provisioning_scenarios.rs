// US-ESI-004, US-ESI-005, US-ESI-006, US-ESI-007

use std::sync::Arc;

use axum::{
    Router,
    body::Body,
    http::{Method, Request, StatusCode, header},
};
use herald_core::domain::enterprise_identity::EnterpriseProtocol;
use herald_core::domain::organization::{
    CreateOrgDto, ORG_TIER_ADMIN, OrgActorOrigin, OrgAuthorizationChecker, OrgCallerScope,
    OrgCheckOutcome, OrganizationService, UpsertMemberDto,
};
use serde_json::{Value, json};
use test_context::test_context;
use tower::ServiceExt;
use uuid::Uuid;

use crate::application::http::server::create_api_routes;
use crate::tests::response_json;
use crate::tests::schema_test_context::SchemaTestContext as TestContext;

fn enabled_router(ctx: &TestContext) -> (Router, Arc<crate::AppState>) {
    let mut state = (*ctx._app_state).clone();
    state.enterprise_identity_enabled = true;
    let arc_state = Arc::new(state);
    let router = create_api_routes(arc_state.clone()).with_state((*arc_state).clone());
    (router, arc_state)
}

async fn seed_org_with_scim(
    ctx: &TestContext,
    client_id: &str,
) -> (
    herald_core::domain::organization::Organization,
    Uuid,
    String,
) {
    let owner_id: Uuid = sqlx::query_scalar(
        "INSERT INTO account (realm_id, email, password, status, email_verified)
         VALUES ($1, $2, NULL, 1, TRUE) RETURNING id",
    )
    .bind(&ctx._realm_id)
    .bind(format!(
        "scim-owner-{}@example.com",
        Uuid::now_v7().simple()
    ))
    .fetch_one(&ctx._app_state.pool)
    .await
    .expect("seed owner");

    let app_id: Uuid = sqlx::query_scalar(
        "INSERT INTO client_app (realm_id, client_id, name, enabled, is_first_party, allowed_origins, redirect_uris)
         VALUES ($1, $2, 'SCIM App', TRUE, FALSE, '[\"http://localhost:5173\"]'::jsonb, '[\"http://localhost:5173/cb\"]'::jsonb)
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
        client_app_name: "SCIM App".to_string(),
        api_key_id: "test-key".to_string(),
        origin: OrgActorOrigin::ClientCredential,
    };
    let created = ctx
        ._app_state
        .org_service
        .create_org(
            caller,
            CreateOrgDto {
                external_id: format!("scim-org-{}", Uuid::now_v7().simple()),
                name: Some("Acme SCIM Org".to_string()),
                owner_user_id: owner_id,
            },
            herald_core::domain::AuditContext::ext_client(client_id, None, String::new(), None),
        )
        .await
        .expect("create org");

    let issued = ctx
        ._app_state
        .enterprise_identity_repo
        .rotate_scim_token(
            &ctx._realm_id,
            app_id,
            created.organization.id,
            Some(owner_id),
        )
        .await
        .expect("issue token");

    ctx._app_state
        .enterprise_identity_repo
        .set_connection_enabled(
            &ctx._realm_id,
            app_id,
            created.organization.id,
            EnterpriseProtocol::Scim,
            true,
        )
        .await
        .expect("enable scim");

    (created.organization, owner_id, issued.token)
}

async fn scim_call(
    router: &Router,
    method: Method,
    uri: &str,
    bearer: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {bearer}"))
        .header(header::CONTENT_TYPE, "application/scim+json")
        .body(match body {
            Some(v) => Body::from(v.to_string()),
            None => Body::empty(),
        })
        .expect("build req");
    let resp = router.clone().oneshot(req).await.expect("send");
    let status = resp.status();
    let json = if status == StatusCode::NO_CONTENT {
        json!({})
    } else {
        response_json(resp).await
    };
    (status, json)
}

#[test_context(TestContext)]
#[tokio::test]
async fn scim_token_rotation_filters_bulk_and_nested_group_rejections(ctx: &mut TestContext) {
    let (router, state) = enabled_router(ctx);
    let (org, owner_id, old_token) = seed_org_with_scim(ctx, "scim-compat-app").await;
    let base = format!("/scim/v2/{}/{}", ctx._realm_id, org.id);

    let (st, err) = scim_call(
        &router,
        Method::GET,
        &format!("{base}/Users?filter=userName%20co%20%22alice%22"),
        &old_token,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(err["scimType"], json!("invalidFilter"));

    let (st, _) = scim_call(
        &router,
        Method::POST,
        &format!("{base}/Bulk"),
        &old_token,
        Some(json!({})),
    )
    .await;
    assert_eq!(st, StatusCode::NOT_IMPLEMENTED);

    let (st, _) = scim_call(
        &router,
        Method::POST,
        &format!("{base}/Groups"),
        &old_token,
        Some(json!({
            "displayName": "ParentGroup",
            "members": [{ "value": Uuid::now_v7().to_string(), "type": "Group" }]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    for payload in [
        json!({"userName":"alice","externalId":"shared"}),
        json!({"userName":"shared"}),
    ] {
        let (status, _) = scim_call(
            &router,
            Method::POST,
            &format!("{base}/Users"),
            &old_token,
            Some(payload),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
    }
    assert!(matches!(
        state
            .enterprise_identity_repo
            .find_scim_user_for_login(org.id, "shared")
            .await,
        Err(
            herald_core::domain::enterprise_identity::EnterpriseIdentityError::IdentityLinkConflict
        )
    ));

    let new_tok = state
        .enterprise_identity_repo
        .rotate_scim_token(&ctx._realm_id, org.client_app_id, org.id, Some(owner_id))
        .await
        .expect("rotate");
    let (st, _) = scim_call(
        &router,
        Method::GET,
        &format!("{base}/Users"),
        &old_token,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    let (st, _) = scim_call(
        &router,
        Method::GET,
        &format!("{base}/Users"),
        &new_tok.token,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
}

#[test_context(TestContext)]
#[tokio::test]
async fn scim_dual_source_immediate_denial_and_delete_directory_preserves_denials(
    ctx: &mut TestContext,
) {
    let (router, state) = enabled_router(ctx);
    let (org, _owner_id, token) = seed_org_with_scim(ctx, "scim-life-app").await;
    let base = format!("/scim/v2/{}/{}", ctx._realm_id, org.id);

    let (st, u1) = scim_call(
        &router,
        Method::POST,
        &format!("{base}/Users"),
        &token,
        Some(json!({
            "externalId": "ext-alice",
            "userName": "alice@acme.example",
            "displayName": "Alice",
            "emails": [{ "value": "alice@acme.example", "primary": true }],
            "active": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let alice_scim_id = u1["id"].as_str().expect("id").to_string();

    let (st, u2) = scim_call(
        &router,
        Method::POST,
        &format!("{base}/Users"),
        &token,
        Some(json!({
            "externalId": "ext-alice",
            "userName": "alice@acme.example",
            "displayName": "Alice Updated",
            "emails": [{ "value": "alice@acme.example", "primary": true }],
            "active": true
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(u2["id"], json!(alice_scim_id));

    let alice_uid: Uuid =
        sqlx::query_scalar("SELECT linked_user_id FROM org_scim_users WHERE id = $1")
            .bind(Uuid::parse_str(&alice_scim_id).expect("uuid"))
            .fetch_one(&state.pool)
            .await
            .expect("alice account");

    let consents: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM user_agreement_consent WHERE user_id = $1")
            .bind(alice_uid)
            .fetch_one(&state.pool)
            .await
            .unwrap();
    assert_eq!(
        consents, 0,
        "provisioning a placeholder is not an enterprise login"
    );

    let caller = OrgCallerScope {
        realm_id: ctx._realm_id.clone(),
        client_app_id: org.client_app_id,
        client_id: "scim-life-app".to_string(),
        client_app_name: "SCIM App".to_string(),
        api_key_id: "test-key".to_string(),
        origin: OrgActorOrigin::ClientCredential,
    };
    state
        .org_service
        .upsert_member(
            caller,
            org.id,
            UpsertMemberDto {
                user_id: alice_uid,
                role: ORG_TIER_ADMIN.to_string(),
                actor_user_id: None,
            },
            herald_core::domain::AuditContext::ext_client(
                "scim-life-app",
                None,
                String::new(),
                None,
            ),
        )
        .await
        .expect("grant manual admin");

    let (st, grp) = scim_call(
        &router,
        Method::POST,
        &format!("{base}/Groups"),
        &token,
        Some(json!({
            "displayName": "Engineering",
            "members": [{ "value": alice_scim_id, "type": "User" }]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    let grp_id = grp["id"].as_str().expect("grp id").to_string();

    let (status, _) = scim_call(
        &router,
        Method::PATCH,
        &format!("{base}/Groups/{grp_id}"),
        &token,
        Some(json!({"Operations":[{"op":"replace","path":"members","value":{}}]})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, page) = scim_call(
        &router,
        Method::GET,
        &format!("{base}/Groups"),
        &token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        page["Resources"][0]["members"][0]["value"],
        json!(alice_scim_id)
    );

    let repo = &state.enterprise_identity_repo;
    assert!(
        repo.find_scim_user_for_login(org.id, "alice@acme.example")
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        repo.find_scim_user_for_login(org.id, "ext-alice")
            .await
            .unwrap()
            .unwrap()
            .linked_user_id,
        Some(alice_uid)
    );

    let group_id = Uuid::parse_str(&grp_id).unwrap();
    let (snapshot, _) = repo
        .get_scim_group(org.id, group_id)
        .await
        .unwrap()
        .unwrap();
    let (status, _) = scim_call(
        &router,
        Method::PATCH,
        &format!("{base}/Groups/{grp_id}"),
        &token,
        Some(json!({"Operations":[{"op":"replace","path":"displayName","value":"Platform"}]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let stale = repo
        .update_scim_group(
            &ctx._realm_id,
            org.client_app_id,
            org.id,
            group_id,
            None,
            snapshot.display_name,
            vec![],
            Some(snapshot.updated_at),
        )
        .await;
    assert!(matches!(
        stale,
        Err(herald_core::domain::enterprise_identity::EnterpriseIdentityError::VersionConflict)
    ));

    let (pre_role, pre_manual, pre_scim): (String, bool, bool) = sqlx::query_as(
        "SELECT r.name, m.manual_source, m.scim_source
         FROM org_memberships m JOIN roles r ON r.id = m.role_id
         WHERE m.org_id = $1 AND m.user_id = $2",
    )
    .bind(org.id)
    .bind(alice_uid)
    .fetch_one(&state.pool)
    .await
    .expect("membership before delete");
    assert_eq!(pre_role, ORG_TIER_ADMIN);
    assert!(pre_manual);
    assert!(pre_scim);

    let (st, _) = scim_call(
        &router,
        Method::DELETE,
        &format!("{base}/Groups/{grp_id}"),
        &token,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let rem_members: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM org_scim_group_members WHERE scim_user_id = $1")
            .bind(Uuid::parse_str(&alice_scim_id).expect("uuid"))
            .fetch_one(&state.pool)
            .await
            .expect("count members");
    assert_eq!(rem_members, 0, "group member should be cascade-deleted");
    let (role_name, manual_source, scim_source): (String, bool, bool) = sqlx::query_as(
        "SELECT r.name, m.manual_source, m.scim_source
         FROM org_memberships m JOIN roles r ON r.id = m.role_id
         WHERE m.org_id = $1 AND m.user_id = $2",
    )
    .bind(org.id)
    .bind(alice_uid)
    .fetch_one(&state.pool)
    .await
    .expect("membership remains");
    assert_eq!(role_name, ORG_TIER_ADMIN);
    assert!(manual_source);
    assert!(
        !scim_source,
        "expected scim_source=false after deleting last group, got role={role_name} manual={manual_source} scim={scim_source}"
    );

    let (st, _) = scim_call(
        &router,
        Method::PATCH,
        &format!("{base}/Users/{alice_scim_id}"),
        &token,
        Some(json!({
            "Operations": [{ "op": "replace", "path": "active", "value": false }]
        })),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    let checker = herald_core::infrastructure::organization::CachedOrgAuthorizationChecker::new(
        state.pool.clone(),
        Arc::new(
            herald_core::infrastructure::authorization::PermissionCache::new(state.cache.clone()),
        ),
    );
    let outcome = checker.check(&org, alice_uid, &[]).await.expect("check");
    assert_eq!(outcome, OrgCheckOutcome::MemberDenied);

    state
        .enterprise_identity_repo
        .delete_connection(
            &ctx._realm_id,
            org.client_app_id,
            org.id,
            EnterpriseProtocol::Scim,
        )
        .await
        .expect("delete scim");

    let denied = state
        .enterprise_identity_repo
        .is_denied(org.id, Some("ext-alice"), Some(alice_uid))
        .await
        .expect("denial check");
    assert!(denied);
}

// US-ESI-006: the same stable subject must regain the original account, not a
// second placeholder that conflicts with the existing SAML / LDAP link.
#[test_context(TestContext)]
#[tokio::test]
async fn scim_rehire_restores_only_the_deleted_subject(ctx: &mut TestContext) {
    let (router, state) = enabled_router(ctx);
    let (org, _, token) = seed_org_with_scim(ctx, "scim-rehire").await;
    let users = format!("/scim/v2/{}/{}/Users", ctx._realm_id, org.id);
    let post = |subject: &str| {
        scim_call(
            &router,
            Method::POST,
            &users,
            &token,
            Some(json!({"externalId":subject,"userName":"alice"})),
        )
    };
    let (status, first) = post("employee-1").await;
    assert_eq!(status, StatusCode::CREATED);
    let uid = |entry: &serde_json::Value| {
        sqlx::query_scalar::<_, Uuid>("SELECT linked_user_id FROM org_scim_users WHERE id=$1")
            .bind(Uuid::parse_str(entry["id"].as_str().unwrap()).unwrap())
            .fetch_one(&state.pool)
    };
    let original = uid(&first).await.unwrap();
    let old = format!("{users}/{}", first["id"].as_str().unwrap());
    assert_eq!(
        scim_call(&router, Method::DELETE, &old, &token, None)
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    let denied = || {
        state
            .enterprise_identity_repo
            .is_denied(org.id, Some("employee-1"), Some(original))
    };
    assert!(denied().await.unwrap());
    let (status, restored) = post("employee-1").await;
    assert_eq!(status, StatusCode::CREATED);
    assert_ne!(first["id"], restored["id"]);
    assert_eq!(uid(&restored).await.unwrap(), original);
    assert!(!denied().await.unwrap());
    assert_eq!(
        scim_call(&router, Method::GET, &old, &token, None).await.0,
        StatusCode::NOT_FOUND
    );
}

// US-ESI-007. Normal grants mark administrators manual. Simulate a legacy
// directory-only owner so the removal guard is exercised before any withdrawal.
#[test_context(TestContext)]
#[tokio::test]
async fn scim_removal_keeps_directory_when_owner_depends_on_it(ctx: &mut TestContext) {
    let (router, state) = enabled_router(ctx);
    let (org, owner, token) = seed_org_with_scim(ctx, "scim-owner-guard").await;
    let source = |manual: bool| {
        sqlx::query("UPDATE org_memberships SET manual_source=$1, scim_source=true WHERE org_id=$2 AND user_id=$3")
        .bind(manual).bind(org.id).bind(owner).execute(&state.pool)
    };
    assert_eq!(source(false).await.unwrap().rows_affected(), 1);
    let remove = || {
        state.enterprise_identity_repo.delete_connection(
            &ctx._realm_id,
            org.client_app_id,
            org.id,
            EnterpriseProtocol::Scim,
        )
    };
    assert!(matches!(remove().await,Err(herald_core::domain::enterprise_identity::EnterpriseIdentityError::OrgAdminProtectionViolated)));
    let url = format!("/scim/v2/{}/{}/Users", ctx._realm_id, org.id);
    assert_eq!(
        scim_call(&router, Method::GET, &url, &token, None).await.0,
        StatusCode::OK
    );
    source(true).await.unwrap();
    remove().await.unwrap();
    assert_eq!(
        scim_call(&router, Method::GET, &url, &token, None).await.0,
        StatusCode::UNAUTHORIZED
    );
    let sources: (bool, bool) = sqlx::query_as(
        "SELECT manual_source,scim_source FROM org_memberships WHERE org_id=$1 AND user_id=$2",
    )
    .bind(org.id)
    .bind(owner)
    .fetch_one(&state.pool)
    .await
    .unwrap();
    assert_eq!(sources, (true, false));
}

// US-ESI-005: equal names in three directories must never share grants or a subject.
#[test_context(TestContext)]
#[tokio::test]
async fn scim_same_subject_isolated_between_apps_and_realms(ctx: &mut TestContext) {
    let (router, state) = enabled_router(ctx);
    let (north, _, north_key) = seed_org_with_scim(ctx, "north-app").await;
    let (south, _, south_key) = seed_org_with_scim(ctx, "south-app").await;
    let other = format!("r-{}", Uuid::now_v7().simple());
    sqlx::query("INSERT INTO realm(id,name) VALUES ($1,'Other')")
        .bind(&other)
        .execute(&state.pool)
        .await
        .unwrap();
    let realm = std::mem::replace(&mut ctx._realm_id, other);
    let (remote, _, remote_key) = seed_org_with_scim(ctx, "remote-app").await;
    ctx._realm_id = realm;
    let mut users = std::collections::HashSet::new();
    let mut ids = vec![];
    for (org, key) in [
        (&north, &north_key),
        (&south, &south_key),
        (&remote, &remote_key),
    ] {
        let path = format!("/scim/v2/{}/{}/Users", org.realm_id, org.id);
        let data = json!({"externalId":"common","userName":"common"});
        if org.id != north.id {
            let (status, body) =
                scim_call(&router, Method::POST, &path, &north_key, Some(data.clone())).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
            assert!(body.get("id").is_none());
            let (status, list) = scim_call(&router, Method::GET, &path, key, None).await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(list["totalResults"], 0);
        }
        let (status, entry) = scim_call(&router, Method::POST, &path, key, Some(data)).await;
        assert_eq!(status, StatusCode::CREATED);
        let uid: Uuid = sqlx::query_scalar(
            "SELECT linked_user_id FROM org_scim_users WHERE org_id=$1 AND external_id='common'",
        )
        .bind(org.id)
        .fetch_one(&state.pool)
        .await
        .unwrap();
        assert!(users.insert(uid));
        ids.push(format!("{path}/{}", entry["id"].as_str().unwrap()));
    }
    let (status, _) = scim_call(&router, Method::DELETE, &ids[0], &north_key, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    for (path, key) in [(&ids[1], &south_key), (&ids[2], &remote_key)] {
        let (status, user) = scim_call(&router, Method::GET, path, key, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(user["active"], true);
    }
}
