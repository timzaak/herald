use crate::tests::helpers::*;
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use serde_json::json;
use test_context::test_context;
use tower::ServiceExt;
use uuid::Uuid;

async fn count_audit_events_by_action(pool: &sqlx::PgPool, realm_id: &str, action: &str) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM audit_events WHERE realm_id = $1 AND action = $2")
        .bind(realm_id)
        .bind(action)
        .fetch_one(pool)
        .await
        .expect("Failed to count audit_events")
}

async fn count_all_audit_events(pool: &sqlx::PgPool, realm_id: &str) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM audit_events WHERE realm_id = $1")
        .bind(realm_id)
        .fetch_one(pool)
        .await
        .expect("Failed to count audit_events")
}

async fn fetch_audit_events_raw(
    pool: &sqlx::PgPool,
    realm_id: &str,
    action: &str,
) -> Vec<(String, String, String, String, Option<String>, String)> {
    sqlx::query_as::<_, (String, String, String, String, Option<String>, String)>(
        "SELECT category, action, actor_id, target_id, target_name, result
         FROM audit_events
         WHERE realm_id = $1 AND action = $2
         ORDER BY created_at DESC",
    )
    .bind(realm_id)
    .bind(action)
    .fetch_all(pool)
    .await
    .expect("Failed to query audit_events")
}

#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_user_create_produces_audit_event(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let realm_id = ctx._realm_id.clone();

    let (admin_token, admin_user_id) =
        create_admin_session_with_user(ctx, "audit-user-create@test.com", 1800).await;
    grant_realm_admin_role(ctx, &admin_user_id).await;

    let baseline = count_all_audit_events(&ctx.app_state.pool, &realm_id).await;

    // Note: role_ids requires at least 1 element due to #[validate(length(min = 1))].
    let user_role_id: Uuid =
        sqlx::query_scalar("SELECT id FROM roles WHERE realm_id = $1 AND name = 'user' LIMIT 1")
            .bind(&realm_id)
            .fetch_one(&ctx.app_state.pool)
            .await
            .expect("Should have 'user' role after RBAC init");

    let new_email = format!("created-user-{}@audit-test.com", Uuid::now_v7().as_simple());
    let create_payload = json!({
        "email": new_email,
        "password": "Password123!",
        "status": "normal",
        "roleIds": [user_role_id]
    });

    let req = Request::builder()
        .method("POST")
        .uri("/api/users".to_string())
        .header("content-type", "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {}", admin_token))
        .body(Body::from(create_payload.to_string()))
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::CREATED,
        "User creation should return 201 Created"
    );

    let body: serde_json::Value = crate::tests::response_json(resp).await;
    let created_user_id = body["id"]
        .as_str()
        .expect("Response should contain user ID");

    let events = fetch_audit_events_raw(&ctx.app_state.pool, &realm_id, "user.create").await;

    assert!(
        !events.is_empty(),
        "Expected at least one user.create audit event, found {}",
        events.len()
    );

    let event = &events[0];
    assert_eq!(
        event.0, "user_management",
        "Category should be user_management"
    );
    assert_eq!(event.1, "user.create", "Action should be user.create");
    assert_eq!(event.5, "success", "Result should be success");

    assert_eq!(
        event.3, created_user_id,
        "target_id should match the created user's ID"
    );

    let after = count_all_audit_events(&ctx.app_state.pool, &realm_id).await;
    assert!(
        after > baseline,
        "Audit event count should have increased: before={}, after={}",
        baseline,
        after
    );
}

#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_user_update_produces_audit_event(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let realm_id = ctx._realm_id.clone();

    let (admin_token, admin_user_id) =
        create_admin_session_with_user(ctx, "audit-user-update@test.com", 1800).await;
    grant_realm_admin_role(ctx, &admin_user_id).await;

    let target_email = format!(
        "update-target-{}@audit-test.com",
        Uuid::now_v7().as_simple()
    );
    let target_user_id = crate::tests::helpers::test_setup_helpers::create_test_user(
        ctx,
        &target_email,
        "Password123!",
    )
    .await;

    let update_payload = json!({
        "nickname": "Updated Nickname"
    });

    let req = Request::builder()
        .method("PUT")
        .uri(format!("/api/users/{}", target_user_id))
        .header("content-type", "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {}", admin_token))
        .body(Body::from(update_payload.to_string()))
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK, "User update should succeed");

    let events = fetch_audit_events_raw(&ctx.app_state.pool, &realm_id, "user.update").await;

    assert!(
        !events.is_empty(),
        "Expected at least one user.update audit event, found {}",
        events.len()
    );

    let event = &events[0];
    assert_eq!(
        event.0, "user_management",
        "Category should be user_management"
    );
    assert_eq!(event.1, "user.update", "Action should be user.update");
    assert_eq!(event.5, "success", "Result should be success");
    assert_eq!(
        event.3,
        target_user_id.to_string(),
        "target_id should match the updated user's ID"
    );
}

#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_user_delete_produces_audit_event(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let realm_id = ctx._realm_id.clone();

    let (admin_token, admin_user_id) =
        create_admin_session_with_user(ctx, "audit-user-delete@test.com", 1800).await;
    grant_realm_admin_role(ctx, &admin_user_id).await;

    let target_email = format!(
        "delete-target-{}@audit-test.com",
        Uuid::now_v7().as_simple()
    );
    let target_user_id = crate::tests::helpers::test_setup_helpers::create_test_user(
        ctx,
        &target_email,
        "Password123!",
    )
    .await;

    let req = Request::builder()
        .method("DELETE")
        .uri(format!("/api/users/{}", target_user_id))
        .header(header::AUTHORIZATION, format!("Bearer {}", admin_token))
        .body(Body::empty())
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::NO_CONTENT,
        "User deletion should return 204 No Content"
    );

    let events = fetch_audit_events_raw(&ctx.app_state.pool, &realm_id, "user.delete").await;

    assert!(
        !events.is_empty(),
        "Expected at least one user.delete audit event, found {}",
        events.len()
    );

    let event = &events[0];
    assert_eq!(
        event.0, "user_management",
        "Category should be user_management"
    );
    assert_eq!(event.1, "user.delete", "Action should be user.delete");
    assert_eq!(event.5, "success", "Result should be success");
    assert_eq!(
        event.3,
        target_user_id.to_string(),
        "target_id should match the deleted user's ID"
    );
}

#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_realm_create_produces_audit_events(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();

    let (admin_token, admin_user_id) =
        create_admin_session_with_user(ctx, "audit-realm-create@test.com", 1800).await;
    grant_realm_admin_role(ctx, &admin_user_id).await;

    let timestamp = chrono::Utc::now().timestamp_millis();
    let new_realm_id = format!("auditr{}", timestamp % 1000000000);

    let create_payload = json!({
        "id": new_realm_id,
        "name": "Audit Test Realm",
        "adminUser": {
            "email": format!("admin-{}@audit-realm.com", timestamp),
            "password": "Password123!"
        }
    });

    let req = Request::builder()
        .method("POST")
        .uri("/api/realms")
        .header("content-type", "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {}", admin_token))
        .body(Body::from(create_payload.to_string()))
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::CREATED,
        "Realm creation should return 201 Created"
    );

    // Events are scoped to the ACTOR's realm, not the created realm (target_id keeps the new realm id) — else they'd be invisible in the audit list.
    let actor_realm_id = ctx._realm_id.clone();

    let create_events =
        fetch_audit_events_raw(&ctx.app_state.pool, &actor_realm_id, "realm.create").await;
    assert!(
        !create_events.is_empty(),
        "Expected at least one realm.create audit event in actor realm {}, found 0",
        actor_realm_id
    );
    assert_eq!(
        create_events[0].3, new_realm_id,
        "realm.create target_id should match the created realm's id"
    );
    assert_eq!(
        create_events[0].5, "success",
        "realm.create result should be success"
    );

    let rbac_init_events =
        fetch_audit_events_raw(&ctx.app_state.pool, &actor_realm_id, "realm.rbac_init").await;
    assert!(
        !rbac_init_events.is_empty(),
        "Expected at least one realm.rbac_init audit event in actor realm {}, found 0",
        actor_realm_id
    );
    assert_eq!(
        rbac_init_events[0].3, new_realm_id,
        "realm.rbac_init target_id should match the created realm's id"
    );
}

#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_login_success_produces_audit_event(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();

    let email = format!("audit-login-ok-{}@test.com", Uuid::now_v7().as_simple());
    let password = "password123";
    let user_id =
        crate::tests::helpers::test_setup_helpers::create_test_user(ctx, &email, password).await;

    let baseline = count_audit_events_by_action(&ctx.app_state.pool, &realm_id, "auth.login").await;

    let app = ctx.create_unified_test_router();
    let login_payload = json!({
        "clientId": ctx._client_id,
        "email": email,
        "password": password,
        "turnstileToken": "dummy"
    });

    let req = Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/login", realm_id))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "3.3.3.3")
        .body(Body::from(login_payload.to_string()))
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK, "Login should succeed");

    let after = count_audit_events_by_action(&ctx.app_state.pool, &realm_id, "auth.login").await;
    assert!(
        after > baseline,
        "auth.login event count should have increased: before={}, after={}",
        baseline,
        after
    );

    let events = fetch_audit_events_raw(&ctx.app_state.pool, &realm_id, "auth.login").await;

    let event = &events[0];
    assert_eq!(event.0, "auth", "Category should be auth");
    assert_eq!(event.5, "success", "Result should be success");
    assert_eq!(
        event.2,
        user_id.to_string(),
        "actor_id should match the logged-in user's ID"
    );
    assert_eq!(
        event.4,
        Some(email),
        "target_name should identify the logged-in user for audit display"
    );
}

#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_login_failure_produces_audit_event(ctx: &mut TestContext) {
    let realm_id = ctx._realm_id.clone();

    let email = format!("audit-login-fail-{}@test.com", Uuid::now_v7().as_simple());
    let _ =
        crate::tests::helpers::test_setup_helpers::create_test_user(ctx, &email, "correctpassword")
            .await;

    let baseline =
        count_audit_events_by_action(&ctx.app_state.pool, &realm_id, "auth.login_failed").await;

    let app = ctx.create_unified_test_router();
    let login_payload = json!({
        "clientId": ctx._client_id,
        "email": email,
        "password": "wrongpassword",
        "turnstileToken": "dummy"
    });

    let req = Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/login", realm_id))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "3.3.3.3")
        .body(Body::from(login_payload.to_string()))
        .unwrap();

    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::UNAUTHORIZED,
        "Login should fail with 401"
    );

    let after =
        count_audit_events_by_action(&ctx.app_state.pool, &realm_id, "auth.login_failed").await;
    assert!(
        after > baseline,
        "auth.login_failed event count should have increased: before={}, after={}",
        baseline,
        after
    );

    let events = fetch_audit_events_raw(&ctx.app_state.pool, &realm_id, "auth.login_failed").await;

    let event = &events[0];
    assert_eq!(event.0, "auth", "Category should be auth");
    assert_eq!(event.5, "failure", "Result should be failure");
}
