// Realm admin Email-OTP config endpoints (US-EO-003): PUT/GET /api/realms/{realmId}/config/email-otp — enable/disable + read-back, cross-realm rejection, autoRegister round-trip, permission enforcement.

use crate::tests::helpers::email_config_helpers::*;
use crate::tests::helpers::*;
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use serde_json::json;
use test_context::test_context;
use tower::ServiceExt;

fn put_config_request(
    realm_id: &str,
    token: &str,
    enabled: bool,
    auto_register: bool,
) -> Request<Body> {
    Request::builder()
        .method("PUT")
        .uri(format!("/api/realms/{realm_id}/config/email-otp"))
        .header("content-type", "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::from(
            json!({
                "enabled": enabled,
                "autoRegister": auto_register
            })
            .to_string(),
        ))
        .unwrap()
}

fn get_config_request(realm_id: &str, token: &str) -> Request<Body> {
    Request::builder()
        .method("GET")
        .uri(format!("/api/realms/{realm_id}/config/email-otp"))
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap()
}

/// US-EO-003
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_admin_enable_disable_email_otp(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let (token, user_id) =
        create_admin_session_with_user(ctx, "email-otp-config-admin@test.com", 1800).await;
    grant_realm_admin_role(ctx, &user_id).await;
    insert_resend_email_config_direct(&ctx._app_state.pool, &ctx._realm_id).await;

    let resp = app
        .clone()
        .oneshot(put_config_request(&ctx._realm_id, &token, true, false))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    assert_eq!(body["enabled"], true);
    assert_eq!(body["autoRegister"], false);
    assert_eq!(body["message"], "Realm Email OTP configuration updated");
    assert!(
        body["updatedAt"].as_str().is_some(),
        "PUT response must include updatedAt"
    );

    let resp = app
        .clone()
        .oneshot(get_config_request(&ctx._realm_id, &token))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    assert_eq!(body["enabled"], true);
    assert_eq!(body["autoRegister"], false);

    let resp = app
        .clone()
        .oneshot(put_config_request(&ctx._realm_id, &token, false, false))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    assert_eq!(body["enabled"], false);

    let resp = app
        .clone()
        .oneshot(get_config_request(&ctx._realm_id, &token))
        .await
        .unwrap();
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    assert_eq!(body["enabled"], false);
    assert_eq!(body["autoRegister"], false);

    // Auth-policy changes are "关键配置变更" (audit PRD): each PUT must leave an audit trail naming the new values.
    let enabled_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit_events
         WHERE realm_id = $1 AND action = 'email_otp_config.update'
           AND details->>'enabled' = 'true' AND details->>'auto_register' = 'false'",
    )
    .bind(&ctx._realm_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .unwrap();
    assert_eq!(
        enabled_count, 1,
        "Email OTP enable must be audited with the new policy values"
    );
    let disabled_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit_events
         WHERE realm_id = $1 AND action = 'email_otp_config.update'
           AND details->>'enabled' = 'false'",
    )
    .bind(&ctx._realm_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .unwrap();
    assert_eq!(
        disabled_count, 1,
        "Email OTP disable must be audited with the new policy values"
    );
}

/// US-EO-003
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_admin_email_otp_config_cross_realm_rejected(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let (token, user_id) =
        create_admin_session_with_user(ctx, "email-otp-cross-realm@test.com", 1800).await;
    grant_realm_admin_role(ctx, &user_id).await;

    let other_realm_id = uuid::Uuid::now_v7().to_string();

    let resp = app
        .clone()
        .oneshot(put_config_request(&other_realm_id, &token, true, false))
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::FORBIDDEN,
        "PUT config/email-otp for a different realm should be 403"
    );
    let _: serde_json::Value = crate::tests::response_json(resp).await;

    let resp = app
        .oneshot(get_config_request(&other_realm_id, &token))
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::FORBIDDEN,
        "GET config/email-otp for a different realm should be 403"
    );
    let _: serde_json::Value = crate::tests::response_json(resp).await;
}

/// US-EO-003
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_admin_email_otp_auto_register_toggle(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let (token, user_id) =
        create_admin_session_with_user(ctx, "email-otp-autoreg@test.com", 1800).await;
    grant_realm_admin_role(ctx, &user_id).await;
    insert_resend_email_config_direct(&ctx._app_state.pool, &ctx._realm_id).await;

    let resp = app
        .clone()
        .oneshot(put_config_request(&ctx._realm_id, &token, true, true))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    assert_eq!(body["enabled"], true);
    assert_eq!(body["autoRegister"], true);

    let resp = app
        .clone()
        .oneshot(get_config_request(&ctx._realm_id, &token))
        .await
        .unwrap();
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    assert_eq!(body["enabled"], true);
    assert_eq!(body["autoRegister"], true);

    let resp = app
        .clone()
        .oneshot(put_config_request(&ctx._realm_id, &token, true, false))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let resp = app
        .oneshot(get_config_request(&ctx._realm_id, &token))
        .await
        .unwrap();
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    assert_eq!(body["enabled"], true);
    assert_eq!(body["autoRegister"], false);
}

/// US-EO-003
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_admin_email_otp_config_permission_enforced(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let (token, _user_id) =
        create_admin_session_with_user(ctx, "email-otp-plain-user@test.com", 1800).await;

    let resp = app
        .clone()
        .oneshot(put_config_request(&ctx._realm_id, &token, true, false))
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::FORBIDDEN,
        "PUT config/email-otp without settings.manage should be 403"
    );
    let _: serde_json::Value = crate::tests::response_json(resp).await;

    let resp = app
        .oneshot(get_config_request(&ctx._realm_id, &token))
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::FORBIDDEN,
        "GET config/email-otp without settings.view should be 403"
    );
    let _: serde_json::Value = crate::tests::response_json(resp).await;
}

/// US-EO-003
/// OTP codes are delivered by email: enabling without an email channel → 400 (write-path guard, mirrors the registration-side gate); disabling / pre-setting autoRegister stays allowed.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_enable_email_otp_without_email_config_rejected(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let (token, user_id) =
        create_admin_session_with_user(ctx, "email-otp-no-email@test.com", 1800).await;
    grant_realm_admin_role(ctx, &user_id).await;

    delete_email_config_direct(&ctx._app_state.pool, &ctx._realm_id).await;

    let resp = app
        .clone()
        .oneshot(put_config_request(&ctx._realm_id, &token, true, false))
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::BAD_REQUEST,
        "enabling Email-OTP without email config should be 400"
    );
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    assert!(
        body["message"]
            .as_str()
            .unwrap_or("")
            .contains("Cannot enable Email OTP login without email configuration"),
        "error message should mention missing email configuration, got: {:?}",
        body
    );

    let resp = app
        .clone()
        .oneshot(get_config_request(&ctx._realm_id, &token))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    assert_eq!(body["enabled"], false);
    assert_eq!(body["autoRegister"], false);

    let resp = app
        .clone()
        .oneshot(put_config_request(&ctx._realm_id, &token, false, true))
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "disabling / pre-setting autoRegister without email config should stay allowed"
    );
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    assert_eq!(body["enabled"], false);
    assert_eq!(body["autoRegister"], true);
}

/// US-EO-003
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_enable_email_otp_with_email_config_succeeds(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let (token, user_id) =
        create_admin_session_with_user(ctx, "email-otp-with-email@test.com", 1800).await;
    grant_realm_admin_role(ctx, &user_id).await;

    insert_resend_email_config_direct(&ctx._app_state.pool, &ctx._realm_id).await;

    let resp = app
        .clone()
        .oneshot(put_config_request(&ctx._realm_id, &token, true, true))
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "enabling Email-OTP with email configured should succeed"
    );
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    assert_eq!(body["enabled"], true);
    assert_eq!(body["autoRegister"], true);
}
