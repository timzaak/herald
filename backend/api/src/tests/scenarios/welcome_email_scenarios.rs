// Welcome email switch + reply-to config scenarios (US-WE-002): round trip, invalid reply_to rejection, non-admin-realm write rejection, permission enforcement.

use crate::tests::helpers::auth_helpers::{
    create_admin_session_with_user, grant_realm_admin_role, mint_first_party_session,
};
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use herald_core::domain::authorization::principal_types;
use serde_json::json;
use test_context::test_context;
use tower::ServiceExt;

/// Admin realm session with settings.manage (seeded realm-admin role); configs endpoints pin the realm by session, so this reads/writes the admin realm's rows.
async fn create_admin_realm_session(ctx: &TestContext, email: &str) -> (String, String) {
    let (token, user_id) = create_admin_session_with_user(ctx, email, 1800).await;
    grant_realm_admin_role(ctx, &user_id).await;
    (token, user_id)
}

/// Session pinned to a non-admin realm whose user holds settings.manage: the realm guard must reject platform-owned config writes with 400.
async fn create_other_realm_session(ctx: &TestContext, email: &str) -> (String, String) {
    let realm_b = format!("we-b-{}", uuid::Uuid::now_v7().simple());
    sqlx::query("INSERT INTO realm (id, name) VALUES ($1, 'Welcome Other Realm')")
        .bind(&realm_b)
        .execute(&ctx._app_state.pool)
        .await
        .expect("failed to create other realm");

    let client_app_id = uuid::Uuid::now_v7();
    sqlx::query(
        "INSERT INTO client_app (id, realm_id, client_id, name, is_first_party)
         VALUES ($1, $2, 'admin-web-console', 'Welcome Other Console', true)",
    )
    .bind(client_app_id)
    .bind(&realm_b)
    .execute(&ctx._app_state.pool)
    .await
    .expect("failed to create other realm console client");

    let user_b = uuid::Uuid::now_v7();
    sqlx::query(
        "INSERT INTO account (id, realm_id, email, password, status)
         VALUES ($1, $2, $3, '$2a$12$dummy_password_hash', 1)",
    )
    .bind(user_b)
    .bind(&realm_b)
    .bind(email)
    .execute(&ctx._app_state.pool)
    .await
    .expect("failed to create other realm user");

    let role_b = uuid::Uuid::now_v7();
    sqlx::query(
        "INSERT INTO roles (id, name, description, realm_id, client_id, is_builtin)
         VALUES ($1, 'realm-admin', 'Realm Administrator with full access to this realm', $2, 'admin-web-console', false)",
    )
    .bind(role_b)
    .bind(&realm_b)
    .execute(&ctx._app_state.pool)
    .await
    .expect("failed to create other realm role");
    for action in ["view", "manage"] {
        sqlx::query(
            "INSERT INTO role_policies (id, role_id, realm_id, resource, action)
             VALUES ($1, $2, $3, 'settings', $4)",
        )
        .bind(uuid::Uuid::now_v7())
        .bind(role_b)
        .bind(&realm_b)
        .bind(action)
        .execute(&ctx._app_state.pool)
        .await
        .expect("failed to grant settings policy");
    }
    sqlx::query(
        "INSERT INTO user_roles (id, user_id, role_id, realm_id, client_id, principal_type, principal_id)
         VALUES ($1, $2, $3, $4, 'admin-web-console', $5, $2::text)",
    )
    .bind(uuid::Uuid::now_v7())
    .bind(user_b)
    .bind(role_b)
    .bind(&realm_b)
    .bind(principal_types::USER)
    .execute(&ctx._app_state.pool)
    .await
    .expect("failed to attach role to user");

    let token = mint_first_party_session(ctx, user_b).await;
    (token, user_b.to_string())
}

fn put_config_request(token: &str, key: &str, value: &str) -> Request<Body> {
    Request::builder()
        .method("PUT")
        .uri("/api/configs")
        .header("content-type", "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::from(
            json!({
                "configType": "welcome_email",
                "configKey": key,
                "configValue": value,
                "isSecret": false,
                "enabled": true,
                "metadata": null
            })
            .to_string(),
        ))
        .unwrap()
}

fn batch_config_request(token: &str, rows: &[(&str, &str)]) -> Request<Body> {
    let configs: Vec<serde_json::Value> = rows
        .iter()
        .map(|(key, value)| {
            json!({
                "configType": "welcome_email",
                "configKey": key,
                "configValue": value,
                "isSecret": false,
                "enabled": true,
                "metadata": null
            })
        })
        .collect();
    Request::builder()
        .method("POST")
        .uri("/api/configs/batch")
        .header("content-type", "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::from(json!({ "configs": configs }).to_string()))
        .unwrap()
}

fn list_config_request(token: &str) -> Request<Body> {
    Request::builder()
        .method("GET")
        .uri("/api/configs/welcome_email")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap()
}

fn delete_config_request(token: &str, key: &str) -> Request<Body> {
    Request::builder()
        .method("DELETE")
        .uri(format!("/api/configs/welcome_email/{key}"))
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap()
}

async fn stored_welcome_rows(ctx: &TestContext) -> Vec<(String, String)> {
    sqlx::query_as(
        "SELECT config_key, config_value FROM realm_config
         WHERE realm_id = 'admin' AND config_type = 'welcome_email'
         ORDER BY config_key",
    )
    .fetch_all(&ctx._app_state.pool)
    .await
    .unwrap()
}

// US-WE-002 (场景1/2 链路): toggle off/on + batch save — the read side must always reflect exactly what was written.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_welcome_email_switch_and_reply_to_round_trip(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let (token, _) = create_admin_realm_session(ctx, "we-roundtrip@test.com").await;

    let resp = app
        .clone()
        .oneshot(put_config_request(&token, "enabled", "false"))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    assert_eq!(body["configType"], "welcome_email");
    assert_eq!(body["configKey"], "enabled");
    assert_eq!(body["configValue"], "false");

    let resp = app
        .clone()
        .oneshot(batch_config_request(
            &token,
            &[("enabled", "true"), ("reply_to", "ops@example.test")],
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let rows = stored_welcome_rows(ctx).await;
    assert_eq!(
        rows,
        vec![
            ("enabled".to_string(), "true".to_string()),
            ("reply_to".to_string(), "ops@example.test".to_string()),
        ],
        "both keys must persist with the written values"
    );

    let resp = app
        .clone()
        .oneshot(list_config_request(&token))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let list: serde_json::Value = crate::tests::response_json(resp).await;
    let list = list.as_array().expect("list endpoint returns an array");
    assert_eq!(list.len(), 2, "both welcome_email rows are visible");
    for row in list {
        assert_eq!(row["configType"], "welcome_email");
        assert_eq!(row["isSecret"], false, "neither key is sensitive");
    }

    // Deleting the reply-to row drops exactly that key: a later mail goes out without a Reply-To header, per the config semantics.
    let resp = app
        .clone()
        .oneshot(delete_config_request(&token, "reply_to"))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    let rows = stored_welcome_rows(ctx).await;
    assert_eq!(
        rows,
        vec![("enabled".to_string(), "true".to_string())],
        "only the deleted key must disappear"
    );
}

// US-WE-002: a malformed reply_to must be refused at the write boundary — otherwise it surfaces only as a silent per-send failure and quietly kills the reply channel.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_welcome_email_reply_to_invalid_value_rejected(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let (token, _) = create_admin_realm_session(ctx, "we-replyto@test.com").await;

    for bad in [
        "not-an-email",
        "missing-at.test",
        "two@@at.test",
        "has space@test.io",
    ] {
        let resp = app
            .clone()
            .oneshot(put_config_request(&token, "reply_to", bad))
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::BAD_REQUEST,
            "reply_to {bad:?} must be rejected as a malformed address"
        );
    }

    assert!(
        stored_welcome_rows(ctx).await.is_empty(),
        "rejected writes must not leave rows behind"
    );

    let resp = app
        .oneshot(put_config_request(&token, "reply_to", "reply@example.test"))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
}

// US-WE-002 / platform-owned config boundary: non-admin-realm sessions refused on every welcome_email write path (the rows would be inert dirty data the signup flow never reads).
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_welcome_email_non_admin_realm_writes_rejected(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let (token, _) = create_other_realm_session(ctx, "we-other@test.com").await;

    let resp = app
        .clone()
        .oneshot(put_config_request(&token, "enabled", "true"))
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::BAD_REQUEST,
        "a non-admin realm upsert of welcome_email must be rejected"
    );
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    assert!(
        body["message"]
            .as_str()
            .is_some_and(|m| m.contains("only valid on the admin realm")),
        "the rejection must name the admin-realm-only rule: {body}"
    );

    let resp = app
        .clone()
        .oneshot(batch_config_request(
            &token,
            &[("enabled", "true"), ("reply_to", "ops@example.test")],
        ))
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::BAD_REQUEST,
        "the batch path must enforce the same realm boundary"
    );

    let resp = app
        .oneshot(delete_config_request(&token, "enabled"))
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::BAD_REQUEST,
        "the delete path must enforce the same realm boundary"
    );
}

// US-WE-002 (场景3): without settings.manage the switch cannot change — permission enforcement independent of the realm boundary.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_welcome_email_requires_settings_manage_permission(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    // Deliberately no realm-admin role: the default admin-realm account holds neither settings.view nor settings.manage.
    let user_uuid = uuid::Uuid::now_v7();
    sqlx::query(
        "INSERT INTO account (id, realm_id, email, password, status)
         VALUES ($1, 'admin', 'we-noperm@test.com', '$2a$12$dummy_password_hash', 1)",
    )
    .bind(user_uuid)
    .execute(&ctx._app_state.pool)
    .await
    .expect("failed to create plain admin realm user");
    let token = mint_first_party_session(ctx, user_uuid).await;

    let resp = app
        .clone()
        .oneshot(put_config_request(&token, "enabled", "false"))
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::FORBIDDEN,
        "changing the welcome switch without settings.manage must be refused"
    );

    let resp = app
        .oneshot(delete_config_request(&token, "enabled"))
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::FORBIDDEN,
        "deleting the welcome switch without settings.manage must be refused"
    );
}
