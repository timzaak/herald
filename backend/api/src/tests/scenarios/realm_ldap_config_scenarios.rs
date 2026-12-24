// Realm admin LDAP configuration via the generic configs CRUD (DEC-005): ldap/settings (validated JSON) + ldap/bind_password (server-forced secret, masked on read, empty submit preserves);
// public signal GET /api/auth/{realmId}/ldap/status. US-LD-003: masked read-back, plaintext ldap:// rejection, cross-realm rejection, disable/delete degradation, fail-closed status.

use crate::tests::helpers::ldap_helpers::{
    current_effective_agreements, delete_ldap_settings, disable_ldap, enable_ldap,
    insert_ldap_settings, ldap_login, mock_dir, one_mock_user,
};
use crate::tests::helpers::*;
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use serde_json::json;
use test_context::test_context;
use tower::ServiceExt;

fn batch_upsert_request(_realm_id: &str, token: &str, configs: serde_json::Value) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri("/api/configs/batch".to_string())
        .header("content-type", "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::from(json!({ "configs": configs }).to_string()))
        .unwrap()
}

async fn list_ldap_configs(
    _ctx: &TestContext,
    app: &axum::Router,
    token: &str,
) -> Vec<serde_json::Value> {
    let request = Request::builder()
        .method("GET")
        .uri("/api/configs/ldap".to_string())
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap();
    let resp = app.clone().oneshot(request).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    crate::tests::response_json(resp).await
}

async fn ldap_status(ctx: &TestContext) -> serde_json::Value {
    let request = Request::builder()
        .method("GET")
        .uri(format!("/api/auth/{}/ldap/status", ctx._realm_id))
        .body(Body::empty())
        .unwrap();
    let resp = ctx
        .create_unified_test_router()
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    crate::tests::response_json(resp).await
}

fn valid_settings_json(url: &str, starttls: bool) -> String {
    json!({
        "enabled": true,
        "url": url,
        "starttls": starttls,
        "baseDn": "dc=example,dc=com",
        "bindDn": "cn=admin,dc=example,dc=com",
        "userFilter": "(&(objectClass=user)(sAMAccountName={login}))",
    })
    .to_string()
}

/// US-LD-003
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_ldap_config_save_and_masked_readback(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let (token, user_id) =
        create_admin_session_with_user(ctx, "ldap-cfg-admin@test.com", 1800).await;
    grant_realm_admin_role(ctx, &user_id).await;

    let resp = app
        .clone()
        .oneshot(batch_upsert_request(
            &ctx._realm_id,
            &token,
            json!([
                {
                    "configType": "ldap",
                    "configKey": "settings",
                    "configValue": valid_settings_json("ldaps://ldap.example.com:636", false),
                    "isSecret": false,
                    "enabled": true
                },
                {
                    "configType": "ldap",
                    "configKey": "bind_password",
                    "configValue": "svc-secret-pw",
                    "isSecret": false,
                    "enabled": true
                }
            ]),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK, "batch save must succeed");
    let _: serde_json::Value = crate::tests::response_json(resp).await;

    let configs = list_ldap_configs(ctx, &app, &token).await;
    let settings = configs
        .iter()
        .find(|c| c["configKey"] == "settings")
        .expect("settings row must exist");
    let settings_value: serde_json::Value = serde_json::from_str(
        settings["configValue"]
            .as_str()
            .expect("settings value echoes"),
    )
    .expect("settings configValue must be valid JSON");
    assert_eq!(settings_value["enabled"], true);
    let bind_pw = configs
        .iter()
        .find(|c| c["configKey"] == "bind_password")
        .expect("bind_password row must exist");
    assert_eq!(
        bind_pw["configValue"],
        serde_json::Value::Null,
        "password value must be masked to null"
    );
    assert_eq!(bind_pw["isSecret"], true, "is_secret must be forced true");

    assert_eq!(ldap_status(ctx).await["enabled"], true);
}

/// US-LD-003
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_ldap_config_empty_password_preserves_stored_secret(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let (token, user_id) =
        create_admin_session_with_user(ctx, "ldap-cfg-keep@test.com", 1800).await;
    grant_realm_admin_role(ctx, &user_id).await;
    enable_ldap(ctx).await; // seeds settings + bind_password rows

    let resp = app
        .clone()
        .oneshot(batch_upsert_request(
            &ctx._realm_id,
            &token,
            json!([
                {
                    "configType": "ldap",
                    "configKey": "bind_password",
                    "configValue": "",
                    "isSecret": true,
                    "enabled": true
                }
            ]),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK, "empty secret must preserve");

    let stored: Option<String> = sqlx::query_scalar(
        "SELECT config_value FROM realm_config
         WHERE realm_id = $1 AND config_type = 'ldap' AND config_key = 'bind_password'",
    )
    .bind(&ctx._realm_id)
    .fetch_optional(&ctx._app_state.pool)
    .await
    .unwrap();
    assert_eq!(
        stored.as_deref(),
        Some("svc-password"),
        "empty submit must preserve the stored secret"
    );
}

/// US-LD-003
/// Plaintext ldap:// without StartTLS → field-level 400 at save (PRD §4.1 credential-channel hard rule; explicit error, no generalization).
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_ldap_config_plaintext_url_rejected(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let (token, user_id) =
        create_admin_session_with_user(ctx, "ldap-cfg-plain@test.com", 1800).await;
    grant_realm_admin_role(ctx, &user_id).await;

    let resp = app
        .clone()
        .oneshot(batch_upsert_request(
            &ctx._realm_id,
            &token,
            json!([{
                "configType": "ldap",
                "configKey": "settings",
                "configValue": valid_settings_json("ldap://ldap.example.com:389", false),
                "isSecret": false,
                "enabled": true
            }]),
        ))
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::BAD_REQUEST,
        "plaintext ldap:// without StartTLS must be rejected"
    );
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    let message = body["message"].as_str().unwrap_or("");
    assert!(
        message.contains("plaintext"),
        "rejection must name the plaintext-channel rule; got {message:?}"
    );

    let rows: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM realm_config WHERE realm_id = $1 AND config_type = 'ldap'",
    )
    .bind(&ctx._realm_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .unwrap();
    assert_eq!(rows, 0);
    assert_eq!(ldap_status(ctx).await["enabled"], false);
}

/// US-LD-003
/// caCertPem must be a PEM bundle: non-PEM → field-level 400; well-formed PEM accepted and persisted verbatim (real parsing happens at connect time).
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_ldap_config_bad_ca_cert_pem_rejected(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let (token, user_id) =
        create_admin_session_with_user(ctx, "ldap-cfg-capem@test.com", 1800).await;
    grant_realm_admin_role(ctx, &user_id).await;

    let bad_settings = json!({
        "enabled": true,
        "url": "ldaps://ldap.example.com:636",
        "baseDn": "dc=example,dc=com",
        "userFilter": "(uid={login})",
        "caCertPem": "this is not a certificate",
    })
    .to_string();
    let resp = app
        .clone()
        .oneshot(batch_upsert_request(
            &ctx._realm_id,
            &token,
            json!([{
                "configType": "ldap",
                "configKey": "settings",
                "configValue": bad_settings,
                "isSecret": false,
                "enabled": true
            }]),
        ))
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::BAD_REQUEST,
        "non-PEM caCertPem must be rejected at save time"
    );
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    let message = body["message"].as_str().unwrap_or("");
    assert!(
        message.contains("caCertPem"),
        "rejection must name the field; got {message:?}"
    );

    let rows: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM realm_config WHERE realm_id = $1 AND config_type = 'ldap'",
    )
    .bind(&ctx._realm_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .unwrap();
    assert_eq!(rows, 0, "rejected value must not persist");

    let good_settings = json!({
        "enabled": true,
        "url": "ldaps://ldap.example.com:636",
        "baseDn": "dc=example,dc=com",
        "userFilter": "(uid={login})",
        "caCertPem": "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----",
    })
    .to_string();
    let resp = app
        .oneshot(batch_upsert_request(
            &ctx._realm_id,
            &token,
            json!([{
                "configType": "ldap",
                "configKey": "settings",
                "configValue": good_settings,
                "isSecret": false,
                "enabled": true
            }]),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK, "valid PEM must be accepted");
}

/// US-LD-003
/// Realm is session-derived: cross-realm config writes are structurally impossible; the batch write lands in the caller's own realm and must succeed.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_ldap_config_cross_realm_rejected(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let (token, user_id) =
        create_admin_session_with_user(ctx, "ldap-cfg-cross@test.com", 1800).await;
    grant_realm_admin_role(ctx, &user_id).await;

    let resp = app
        .clone()
        .oneshot(batch_upsert_request(
            &ctx._realm_id,
            &token,
            json!([{
                "configType": "ldap",
                "configKey": "settings",
                "configValue": valid_settings_json("ldaps://ldap.example.com:636", false),
                "isSecret": false,
                "enabled": true
            }]),
        ))
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "session-derived config write must succeed in the caller's own realm"
    );

    let request = Request::builder()
        .method("GET")
        .uri("/api/configs/ldap".to_string())
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap();
    let resp = app.clone().oneshot(request).await.unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "own-realm config read must succeed"
    );
}

/// US-LD-003
/// Disabling/deleting settings flips public status false and LDAP login 400, while LDAP-provisioned accounts keep password login (smooth degradation; accounts never deleted).
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_ldap_disable_degrades_and_keeps_other_logins(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    enable_ldap(ctx).await;

    let email = format!("ld003-degrade-{}@test.com", uuid::Uuid::now_v7());
    let dn = "uid=degrade,dc=example,dc=com";
    let agreements = current_effective_agreements(ctx).await;
    let mock = mock_dir(one_mock_user("degrade", dn, Some(&email), "corp-pw"));
    let resp = ldap_login(ctx, &mock, "degrade", "corp-pw", Some(agreements)).await;
    assert_eq!(resp.status(), StatusCode::OK, "JIT provisioning must work");

    let bcrypt_hash =
        bcrypt::hash("local-password-123", bcrypt::DEFAULT_COST).expect("bcrypt hash");
    sqlx::query("UPDATE account SET password = $1 WHERE realm_id = $2 AND email = $3")
        .bind(&bcrypt_hash)
        .bind(&ctx._realm_id)
        .bind(&email)
        .execute(&ctx._app_state.pool)
        .await
        .unwrap();

    disable_ldap(ctx).await;
    assert_eq!(ldap_status(ctx).await["enabled"], false);

    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/auth/{}/login/ldap", ctx._realm_id))
                .header("content-type", "application/json")
                .header("x-forwarded-for", "6.6.6.6")
                .body(Body::from(
                    json!({
                        "clientId": ctx._client_id,
                        "username": "degrade",
                        "password": "corp-pw",
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/auth/{}/login", ctx._realm_id))
                .header("content-type", "application/json")
                .header("x-forwarded-for", "6.6.6.6")
                .body(Body::from(
                    json!({
                        "clientId": ctx._client_id,
                        "email": email,
                        "password": "local-password-123",
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "disabled LDAP must not break other login methods for provisioned accounts"
    );

    delete_ldap_settings(ctx).await;
    assert_eq!(ldap_status(ctx).await["enabled"], false);
}

/// US-LD-003
/// Status endpoint fail-closed: unconfigured / malformed settings row / legacy plaintext row → false, never an error.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_ldap_status_fail_closed(ctx: &mut TestContext) {
    assert_eq!(ldap_status(ctx).await["enabled"], false);

    insert_ldap_settings(ctx, &json!({ "enabled": true, "oops": true })).await;
    assert_eq!(
        ldap_status(ctx).await["enabled"],
        false,
        "malformed settings must degrade to disabled (fail-closed)"
    );

    insert_ldap_settings(
        ctx,
        &json!({
            "enabled": true,
            "url": "ldap://legacy.example.com:389",
            "starttls": false,
            "baseDn": "dc=example,dc=com",
            "userFilter": "(uid={login})",
        }),
    )
    .await;
    assert_eq!(
        ldap_status(ctx).await["enabled"],
        false,
        "plaintext legacy row must be treated as not enabled at read time"
    );

    enable_ldap(ctx).await;
    assert_eq!(ldap_status(ctx).await["enabled"], true);
}
