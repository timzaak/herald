// P0 security hardening scenarios for phone authentication (US-SP-001..004):
// - US-SP-001: OTP context binding (`client_id`, `purpose`, `phone_version`) & immediate invalidation on bind/rebind (including A->B->A)/unbind/admin disposition/account deletion.
// - US-SP-002: Admin privilege parity on unbind & rebind/send (403 + zero SMS + failure audit), plus peer-admin localized email notice using recipient locale (never admin Accept-Language).
// - US-SP-003: Anti-enumeration static route gate before user lookup, identical [200, 429] send cadence for registered vs unregistered without debiting shared SMS budget on unregistered, uniform 400 + 6th 429 on verify.
// - US-SP-004: Twilio ContentVariables HTTP contract verified via wiremock.
// - US-SP-001 / US-SP-008: First-party PKCE continuation on sms_otp_verify mints FirstParty + AuthMethod::SmsOtp.

use crate::tests::helpers::auth_helpers::{
    create_admin_session_with_user, grant_realm_admin_role, mint_first_party_session,
    obtain_reauth_token,
};
use crate::tests::helpers::oauth_pkce_helpers::{
    compute_code_challenge, create_client_app_with_redirect_uris, extract_auth_code_from_redirect,
    generate_code_verifier, generate_state, oauth_authorize, oauth_token_exchange,
};
use crate::tests::helpers::otp_helpers::{
    SMS_OTP_CODE_TTL_SECONDS, SMS_OTP_MAX_ATTEMPTS, enable_phone_login, inject_sms_otp_code,
    read_sms_admin_rebind_code, read_sms_bind_debug_code, read_sms_login_debug_code,
    seed_phone_login_config, start_aliyun_wiremock, unique_cn_phone,
};
use crate::tests::helpers::test_setup_helpers::{create_user_and_login, record_test_user_consent};
use crate::tests::helpers::{assign_role_to_user, create_role};
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode, header},
    response::Response,
};
use herald_core::domain::authentication::{AuthMethod, BrowserTokenService};
use herald_core::domain::authorization::permission_service::PermissionService;
use herald_core::domain::user::ports::UserRepository;
use serde_json::{Value, json};
use test_context::test_context;
use tower::ServiceExt;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn create_active_phone_user(
    ctx: &mut TestContext,
    email: &str,
    e164: &str,
    locale: Option<&str>,
) -> uuid::Uuid {
    let (user_id, _) = create_user_and_login(ctx, email, "password123").await;
    record_test_user_consent(&ctx._app_state.pool, user_id, &ctx._realm_id).await;
    sqlx::query("UPDATE account SET phone = $1, locale = $2 WHERE id = $3")
        .bind(e164)
        .bind(locale)
        .bind(user_id)
        .execute(&ctx._app_state.pool)
        .await
        .expect("failed to set user phone/locale");
    user_id
}

async fn post_sms_send(
    app: &Router,
    realm_id: &str,
    client_id: &str,
    phone: &str,
    ip: &str,
) -> Response {
    app.clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/auth/{realm_id}/login/sms-otp/send"))
                .header("content-type", "application/json")
                .header("x-forwarded-for", ip)
                .body(Body::from(
                    json!({ "clientId": client_id, "phone": phone }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap()
}

async fn post_sms_verify(
    app: &Router,
    realm_id: &str,
    client_id: &str,
    phone: &str,
    code: &str,
    ip: &str,
) -> Response {
    app.clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/auth/{realm_id}/login/sms-otp/verify"))
                .header("content-type", "application/json")
                .header("x-forwarded-for", ip)
                .body(Body::from(
                    json!({ "clientId": client_id, "phone": phone, "code": code }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap()
}

async fn create_sub_admin_with_grants(
    ctx: &mut TestContext,
    email: &str,
    grants: &[(&str, &str)],
) -> (String, String) {
    let (token, user_id) = create_admin_session_with_user(ctx, email, 1800).await;
    grant_realm_admin_role(ctx, &user_id).await;

    let role_id = create_role(
        ctx,
        &ctx._realm_id,
        &token,
        "sub-admin-sp002",
        "Sub-admin with limited grants",
    )
    .await;

    for (resource, action) in grants {
        sqlx::query(
            "INSERT INTO role_policies (id, realm_id, role_id, resource, action, created_at)
             VALUES ($1, $2, $3, $4, $5, NOW())",
        )
        .bind(uuid::Uuid::now_v7())
        .bind(&ctx._realm_id)
        .bind(role_id)
        .bind(resource)
        .bind(action)
        .execute(&ctx._app_state.pool)
        .await
        .expect("failed to insert sub-admin policy");
    }

    sqlx::query("DELETE FROM user_roles WHERE user_id = $1::uuid AND role_id <> $2")
        .bind(&user_id)
        .bind(role_id)
        .execute(&ctx._app_state.pool)
        .await
        .expect("failed to revoke realm-admin role");

    assign_role_to_user(
        ctx,
        &ctx._realm_id,
        &token,
        user_id.parse().unwrap(),
        role_id,
    )
    .await;

    let _ = ctx
        ._app_state
        .permission_checker
        .invalidate_user_role_cache(&ctx._realm_id, &user_id)
        .await;

    (token, user_id)
}

async fn seed_resend_wiremock(ctx: &TestContext) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/emails"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "em_test_1" })))
        .mount(&server)
        .await;

    for (key, value) in [
        ("provider", "resend"),
        ("from_address", "noreply@example.test"),
        ("resend_api_key", "re_test_key"),
        ("base_url", server.uri().as_str()),
    ] {
        sqlx::query(
            "INSERT INTO realm_config (id, realm_id, config_type, config_key, config_value, is_secret, enabled, metadata, created_at, updated_at)
             VALUES (uuidv7(), $1, 'email', $2, $3, false, true, '{}'::jsonb, NOW(), NOW())
             ON CONFLICT (realm_id, config_type, config_key)
             DO UPDATE SET config_value = EXCLUDED.config_value, enabled = true, updated_at = NOW()",
        )
        .bind(&ctx._realm_id)
        .bind(key)
        .bind(value)
        .execute(&ctx._app_state.pool)
        .await
        .expect("failed to seed resend wiremock email config");
    }

    server
}

/// US-SP-001: every phone mutation (self-service rebind incl. A -> B -> A, unbind,
/// admin unbind/rebind, account deletion) bumps `phone_version` and invalidates
/// pending login OTPs.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_phone_mutation_immediately_invalidates_pending_login_otp(
    ctx: &mut TestContext,
) {
    enable_phone_login(ctx).await;
    let app = ctx.create_unified_test_router();

    let (admin_token, admin_id) =
        create_admin_session_with_user(ctx, "sp001-admin@test.com", 1800).await;
    grant_realm_admin_role(ctx, &admin_id).await;

    // 1) A -> B -> A self-service rebind invalidates an OTP minted before the rebind.
    let phone_a = format!("+86{}", unique_cn_phone("138"));
    let phone_b = format!("+86{}", unique_cn_phone("139"));
    let user_id = create_active_phone_user(ctx, "sp001-aba@test.com", &phone_a, None).await;
    let fp_token = mint_first_party_session(ctx, user_id).await;

    assert_eq!(
        post_sms_send(&app, &ctx._realm_id, &ctx._client_id, &phone_a, "10.0.1.1")
            .await
            .status(),
        StatusCode::OK
    );
    let old_login_code = read_sms_login_debug_code(ctx, &ctx._realm_id, &ctx._client_id, &phone_a)
        .await
        .expect("login debug code must exist");

    // Rebind A -> B
    let reauth1 = obtain_reauth_token(ctx, &fp_token, "change_phone", "password123").await;
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/user/phone/bind/send")
                .header("content-type", "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {fp_token}"))
                .body(Body::from(
                    json!({ "phone": phone_b, "reauthToken": reauth1 }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let bind_b_code =
        read_sms_bind_debug_code(ctx, &ctx._realm_id, &ctx._client_id, user_id, &phone_b)
            .await
            .unwrap();
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/user/phone/bind/confirm")
                .header("content-type", "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {fp_token}"))
                .body(Body::from(
                    json!({ "phone": phone_b, "code": bind_b_code }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    // Rebind B -> A (same number as originally issued!)
    let reauth2 = obtain_reauth_token(ctx, &fp_token, "change_phone", "password123").await;
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/user/phone/bind/send")
                .header("content-type", "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {fp_token}"))
                .body(Body::from(
                    json!({ "phone": phone_a, "reauthToken": reauth2 }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let bind_a_code =
        read_sms_bind_debug_code(ctx, &ctx._realm_id, &ctx._client_id, user_id, &phone_a)
            .await
            .unwrap();
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/user/phone/bind/confirm")
                .header("content-type", "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {fp_token}"))
                .body(Body::from(
                    json!({ "phone": phone_a, "code": bind_a_code }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    // Even though phone_a is bound again, old_login_code carries stale phone_version -> 400!
    let verify_old = post_sms_verify(
        &app,
        &ctx._realm_id,
        &ctx._client_id,
        &phone_a,
        &old_login_code,
        "10.0.1.1",
    )
    .await;
    assert_eq!(
        verify_old.status(),
        StatusCode::BAD_REQUEST,
        "A->B->A rebind must invalidate login OTP issued before the phone_version bump"
    );

    // 2) Self-service unbind invalidates a freshly issued login OTP.
    assert_eq!(
        post_sms_send(&app, &ctx._realm_id, &ctx._client_id, &phone_a, "10.0.1.2")
            .await
            .status(),
        StatusCode::OK
    );
    let pre_unbind_code = read_sms_login_debug_code(ctx, &ctx._realm_id, &ctx._client_id, &phone_a)
        .await
        .unwrap();
    let reauth_unbind = obtain_reauth_token(ctx, &fp_token, "remove_phone", "password123").await;
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/user/phone/unbind")
                .header("content-type", "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {fp_token}"))
                .body(Body::from(
                    json!({ "reauthToken": reauth_unbind }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        post_sms_verify(
            &app,
            &ctx._realm_id,
            &ctx._client_id,
            &phone_a,
            &pre_unbind_code,
            "10.0.1.2",
        )
        .await
        .status(),
        StatusCode::BAD_REQUEST
    );

    // 3) Admin rebind invalidates a pending login OTP.
    let phone_c = format!("+86{}", unique_cn_phone("137"));
    let phone_d = format!("+86{}", unique_cn_phone("136"));
    let target_rebind =
        create_active_phone_user(ctx, "sp001-admin-rebind@test.com", &phone_c, None).await;
    inject_sms_otp_code(
        ctx,
        &ctx._realm_id,
        &ctx._client_id,
        &phone_c,
        "112233",
        0,
        SMS_OTP_MAX_ATTEMPTS,
        SMS_OTP_CODE_TTL_SECONDS,
    )
    .await;
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/users/{target_rebind}/phone/rebind/send"))
                .header("content-type", "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
                .body(Body::from(json!({ "phone": phone_d }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let admin_code = read_sms_admin_rebind_code(ctx, &ctx._realm_id, target_rebind)
        .await
        .unwrap();
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/users/{target_rebind}/phone/rebind/confirm"))
                .header("content-type", "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
                .body(Body::from(json!({ "code": admin_code }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        post_sms_verify(
            &app,
            &ctx._realm_id,
            &ctx._client_id,
            &phone_c,
            "112233",
            "10.0.1.3",
        )
        .await
        .status(),
        StatusCode::BAD_REQUEST
    );

    // 4) Admin unbind invalidates a pending login OTP.
    inject_sms_otp_code(
        ctx,
        &ctx._realm_id,
        &ctx._client_id,
        &phone_d,
        "223344",
        0,
        SMS_OTP_MAX_ATTEMPTS,
        SMS_OTP_CODE_TTL_SECONDS,
    )
    .await;
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri(format!("/api/users/{target_rebind}/phone"))
                .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        post_sms_verify(
            &app,
            &ctx._realm_id,
            &ctx._client_id,
            &phone_d,
            "223344",
            "10.0.1.4",
        )
        .await
        .status(),
        StatusCode::BAD_REQUEST
    );

    // 5) Account deletion (anonymization) invalidates a pending login OTP.
    let phone_e = format!("+86{}", unique_cn_phone("135"));
    let del_user = create_active_phone_user(ctx, "sp001-delete@test.com", &phone_e, None).await;
    inject_sms_otp_code(
        ctx,
        &ctx._realm_id,
        &ctx._client_id,
        &phone_e,
        "334455",
        0,
        SMS_OTP_MAX_ATTEMPTS,
        SMS_OTP_CODE_TTL_SECONDS,
    )
    .await;
    ctx._app_state
        .user_repository
        .anonymize_user_for_deletion(&ctx._realm_id, del_user)
        .await
        .unwrap();
    assert_eq!(
        post_sms_verify(
            &app,
            &ctx._realm_id,
            &ctx._client_id,
            &phone_e,
            "334455",
            "10.0.1.5",
        )
        .await
        .status(),
        StatusCode::BAD_REQUEST
    );
}

/// US-SP-001: a login OTP issued for client A cannot verify on client B, and
/// cannot be redeemed at bind/confirm or admin rebind/confirm.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_otp_cross_client_and_cross_purpose_rejected(ctx: &mut TestContext) {
    enable_phone_login(ctx).await;

    let (admin_token, admin_id) =
        create_admin_session_with_user(ctx, "sp001-cross-admin@test.com", 1800).await;
    grant_realm_admin_role(ctx, &admin_id).await;

    let app_b_id = "sp001-client-b";
    let realm_id = ctx._realm_id.clone();
    let resp = create_client_app_with_redirect_uris(
        ctx,
        &realm_id,
        &admin_token,
        app_b_id,
        "Client B",
        &["https://client-b.example/cb"],
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CREATED);

    let phone = format!("+86{}", unique_cn_phone("138"));
    let user_id = create_active_phone_user(ctx, "sp001-cross@test.com", &phone, None).await;
    let fp_token = mint_first_party_session(ctx, user_id).await;
    let app = ctx.create_unified_test_router();

    // Send login OTP scoped to client A (`ctx._client_id`).
    assert_eq!(
        post_sms_send(&app, &ctx._realm_id, &ctx._client_id, &phone, "10.0.2.1")
            .await
            .status(),
        StatusCode::OK
    );
    let login_code = read_sms_login_debug_code(ctx, &ctx._realm_id, &ctx._client_id, &phone)
        .await
        .expect("login OTP debug code must be written");

    // Cross-client verify on client B -> 400 uniform error, no token.
    let cross_client = post_sms_verify(
        &app,
        &ctx._realm_id,
        app_b_id,
        &phone,
        &login_code,
        "10.0.2.1",
    )
    .await;
    assert_eq!(cross_client.status(), StatusCode::BAD_REQUEST);
    let body: Value = crate::tests::response_json(cross_client).await;
    assert_eq!(body["message"], "Invalid or expired verification code");

    // Cross-purpose verify on self-service bind/confirm -> 400.
    let cross_bind = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/user/phone/bind/confirm")
                .header("content-type", "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {fp_token}"))
                .body(Body::from(
                    json!({ "phone": phone, "code": login_code }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cross_bind.status(), StatusCode::BAD_REQUEST);

    // Cross-purpose verify on admin rebind/confirm -> 400.
    let cross_admin = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/users/{user_id}/phone/rebind/confirm"))
                .header("content-type", "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
                .body(Body::from(json!({ "code": login_code }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cross_admin.status(), StatusCode::BAD_REQUEST);

    // Original client A can still verify its own OTP cleanly.
    let legit = post_sms_verify(
        &app,
        &ctx._realm_id,
        &ctx._client_id,
        &phone,
        &login_code,
        "10.0.2.1",
    )
    .await;
    assert_eq!(legit.status(), StatusCode::OK);
}

/// US-SP-002: a lower-privilege admin (`users.manage` only) is rejected with 403
/// on both unbind and rebind/send against a `realm-admin` target (zero SMS sent,
/// `privilege_parity` failure audited), while a peer admin succeeds and triggers
/// best-effort email notices in the target user's locale (never the admin's Accept-Language).
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_admin_privilege_parity_and_localized_email_notice(ctx: &mut TestContext) {
    let sms_wiremock = enable_phone_login(ctx).await;
    let email_wiremock = seed_resend_wiremock(ctx).await;

    // Higher-privilege target: realm-admin with bound phone.
    let (_target_admin_token, target_admin_id_str) =
        create_admin_session_with_user(ctx, "sp002-target-realm-admin@test.com", 1800).await;
    grant_realm_admin_role(ctx, &target_admin_id_str).await;
    let target_admin_id = uuid::Uuid::parse_str(&target_admin_id_str).unwrap();
    let target_admin_phone = format!("+86{}", unique_cn_phone("138"));
    sqlx::query("UPDATE account SET phone = $1 WHERE id = $2")
        .bind(&target_admin_phone)
        .bind(target_admin_id)
        .execute(&ctx._app_state.pool)
        .await
        .unwrap();

    // Lower-privilege delegated sub-admin holding ONLY `users.manage` + `users.view`.
    let (sub_admin_token, _) = create_sub_admin_with_grants(
        ctx,
        "sp002-low-admin@test.com",
        &[("users", "view"), ("users", "manage")],
    )
    .await;

    let app = ctx.create_unified_test_router();

    // 1) Low-privilege admin tries DELETE /api/users/{realm_admin}/phone -> 403 + audit.
    let unbind_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri(format!("/api/users/{target_admin_id}/phone"))
                .header(header::AUTHORIZATION, format!("Bearer {sub_admin_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unbind_resp.status(), StatusCode::FORBIDDEN);

    let still_bound: Option<String> = sqlx::query_scalar("SELECT phone FROM account WHERE id = $1")
        .bind(target_admin_id)
        .fetch_one(&ctx._app_state.pool)
        .await
        .unwrap();
    assert_eq!(still_bound.as_deref(), Some(target_admin_phone.as_str()));

    // 2) Low-privilege admin tries POST /api/users/{realm_admin}/phone/rebind/send -> 403 BEFORE SMS!
    let new_phone_blocked = format!("+86{}", unique_cn_phone("139"));
    let rebind_send_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/users/{target_admin_id}/phone/rebind/send"))
                .header("content-type", "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {sub_admin_token}"))
                .body(Body::from(
                    json!({ "phone": new_phone_blocked }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(rebind_send_resp.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        sms_wiremock.received_requests().await.unwrap().len(),
        0,
        "privilege parity check must run BEFORE dispatching any SMS"
    );

    let parity_audits: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit_events
         WHERE realm_id = $1
           AND target_id = $2
           AND result = 'failure'
           AND details->>'reason' = 'privilege_parity'",
    )
    .bind(&ctx._realm_id)
    .bind(target_admin_id.to_string())
    .fetch_one(&ctx._app_state.pool)
    .await
    .unwrap();
    assert!(
        parity_audits >= 2,
        "both unbind and rebind/send rejections must write privilege_parity failure audits, got {parity_audits}"
    );

    // 3) Peer realm-admin unbinds English-locale user while sending Accept-Language: zh-CN ->
    //    email notice must be rendered in English (target's locale), never admin's locale.
    let (peer_admin_token, peer_admin_id) =
        create_admin_session_with_user(ctx, "sp002-peer-admin@test.com", 1800).await;
    grant_realm_admin_role(ctx, &peer_admin_id).await;

    let en_phone = format!("+86{}", unique_cn_phone("137"));
    let en_user =
        create_active_phone_user(ctx, "sp002-en-user@test.com", &en_phone, Some("en")).await;
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri(format!("/api/users/{en_user}/phone"))
                .header(header::AUTHORIZATION, format!("Bearer {peer_admin_token}"))
                .header(header::ACCEPT_LANGUAGE, "zh-CN")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);

    // 4) Peer realm-admin rebinds zh-CN-locale user while sending Accept-Language: en ->
    //    email notice must be rendered in Chinese with only masked phone (never raw E.164).
    let zh_old_phone = format!("+86{}", unique_cn_phone("136"));
    let zh_new_phone = format!("+86{}", unique_cn_phone("135"));
    let zh_user =
        create_active_phone_user(ctx, "sp002-zh-user@test.com", &zh_old_phone, Some("zh-CN")).await;
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/users/{zh_user}/phone/rebind/send"))
                .header("content-type", "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {peer_admin_token}"))
                .header(header::ACCEPT_LANGUAGE, "en")
                .body(Body::from(json!({ "phone": zh_new_phone }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let rebind_code = read_sms_admin_rebind_code(ctx, &ctx._realm_id, zh_user)
        .await
        .unwrap();
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/users/{zh_user}/phone/rebind/confirm"))
                .header("content-type", "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {peer_admin_token}"))
                .header(header::ACCEPT_LANGUAGE, "en")
                .body(Body::from(json!({ "code": rebind_code }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let sent_emails = email_wiremock.received_requests().await.unwrap();
    assert_eq!(
        sent_emails.len(),
        2,
        "both admin unbind and admin rebind must dispatch localized email notices"
    );

    let unbind_email: Value = serde_json::from_slice(&sent_emails[0].body).unwrap();
    assert_eq!(unbind_email["to"][0], "sp002-en-user@test.com");
    assert!(
        unbind_email["subject"]
            .as_str()
            .unwrap()
            .contains("phone number was removed"),
        "expected English subject for en user despite admin zh-CN header, got: {}",
        unbind_email["subject"]
    );
    assert!(
        !unbind_email["text"].as_str().unwrap().contains(&en_phone),
        "notification email must never leak raw E.164 phone"
    );

    let rebind_email: Value = serde_json::from_slice(&sent_emails[1].body).unwrap();
    assert_eq!(rebind_email["to"][0], "sp002-zh-user@test.com");
    assert!(
        rebind_email["subject"]
            .as_str()
            .unwrap()
            .contains("手机号已被管理员更换"),
        "expected Chinese subject for zh-CN user despite admin en header, got: {}",
        rebind_email["subject"]
    );
    let zh_text = rebind_email["text"].as_str().unwrap();
    assert!(
        zh_text.contains("****"),
        "rebind notice should include masked phone"
    );
    assert!(
        !zh_text.contains(&zh_new_phone),
        "rebind notice must never leak raw E.164 phone"
    );
}

/// US-SP-003: static region gate fires before user lookup (400 for both registered
/// and unregistered on unlisted region); on allowed regions both registered and
/// unregistered observe identical [200, 429] send cadence without debiting the
/// shared SMS budget for unregistered phones; verify returns identical 400 five
/// times and 429 on the 6th for both.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_sms_otp_anti_enumeration_gates_rate_limits_and_budget_isolation(
    ctx: &mut TestContext,
) {
    let aliyun_mock = start_aliyun_wiremock().await;
    let (admin_token, admin_id) =
        create_admin_session_with_user(ctx, "sp003-admin@test.com", 1800).await;
    grant_realm_admin_role(ctx, &admin_id).await;

    // Configure routed mode allowing ONLY CN so GB is an unlisted region.
    let app_dev = ctx.create_unified_test_router();
    let put_routing = app_dev
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/api/configs/sms/routing")
                .header("content-type", "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
                .body(Body::from(
                    json!({
                        "channels": [{
                            "id": "cn-aliyun",
                            "name": "China Aliyun",
                            "provider": "aliyun",
                            "secret": "test-aliyun-secret",
                            "aliyunAccessKeyId": "test-ak",
                            "aliyunSignName": "TestSign",
                            "defaultLocale": "zh-CN",
                            "defaultTemplateId": "SMS_CN_001",
                            "baseUrl": aliyun_mock.uri()
                        }],
                        "routes": [{
                            "id": "route-cn",
                            "name": "Mainland China",
                            "regions": ["CN"],
                            "channelId": "cn-aliyun"
                        }]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(put_routing.status(), StatusCode::OK);
    seed_phone_login_config(&ctx._app_state.pool, &ctx._realm_id, true).await;

    let reg_gb = "+442079460958";
    let unreg_gb = "+442079460959";
    create_active_phone_user(ctx, "sp003-gb@test.com", reg_gb, None).await;

    let reg_cn = format!("+86{}", unique_cn_phone("138"));
    let unreg_cn = format!("+86{}", unique_cn_phone("139"));
    create_active_phone_user(ctx, "sp003-cn@test.com", &reg_cn, None).await;

    // 1) Unlisted region (GB): BOTH registered and unregistered get 400 (no existence oracle).
    let r_gb = post_sms_send(
        &app_dev,
        &ctx._realm_id,
        &ctx._client_id,
        reg_gb,
        "198.51.100.10",
    )
    .await;
    let u_gb = post_sms_send(
        &app_dev,
        &ctx._realm_id,
        &ctx._client_id,
        unreg_gb,
        "198.51.100.11",
    )
    .await;
    assert_eq!(r_gb.status(), StatusCode::BAD_REQUEST);
    assert_eq!(u_gb.status(), StatusCode::BAD_REQUEST);

    // 2) Production-enforced rate limits on allowed region (CN):
    let app_prod = ctx.create_unified_test_router_with_state(|s| {
        s.app_env = "production".to_string();
    });

    // Registered CN: [200, 429]
    assert_eq!(
        post_sms_send(
            &app_prod,
            &ctx._realm_id,
            &ctx._client_id,
            &reg_cn,
            "198.51.100.20"
        )
        .await
        .status(),
        StatusCode::OK
    );
    assert_eq!(
        post_sms_send(
            &app_prod,
            &ctx._realm_id,
            &ctx._client_id,
            &reg_cn,
            "198.51.100.21"
        )
        .await
        .status(),
        StatusCode::TOO_MANY_REQUESTS
    );

    // Unregistered CN: identical [200, 429] cadence!
    assert_eq!(
        post_sms_send(
            &app_prod,
            &ctx._realm_id,
            &ctx._client_id,
            &unreg_cn,
            "198.51.100.22"
        )
        .await
        .status(),
        StatusCode::OK
    );
    assert_eq!(
        post_sms_send(
            &app_prod,
            &ctx._realm_id,
            &ctx._client_id,
            &unreg_cn,
            "198.51.100.23"
        )
        .await
        .status(),
        StatusCode::TOO_MANY_REQUESTS
    );

    // 3) Unregistered login send must NOT debit `unified_sms_budget_key`: a legitimate
    //    authenticated user can immediately bind `unreg_cn` without hitting 429!
    let (binder_id, _) = create_user_and_login(ctx, "sp003-binder@test.com", "password123").await;
    let binder_token = mint_first_party_session(ctx, binder_id).await;
    let reauth = obtain_reauth_token(ctx, &binder_token, "change_phone", "password123").await;
    let bind_resp = app_prod
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/user/phone/bind/send")
                .header("content-type", "application/json")
                .header("x-forwarded-for", "198.51.100.24")
                .header(header::AUTHORIZATION, format!("Bearer {binder_token}"))
                .body(Body::from(
                    json!({ "phone": unreg_cn, "reauthToken": reauth }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        bind_resp.status(),
        StatusCode::OK,
        "unregistered login send must not debit the shared unified_sms_budget_key"
    );

    // 4) Verify stage: both registered (wrong code) and unregistered return identical
    //    400 message 5 times, and 429 on the 6th attempt.
    let unreg_verify_phone = format!("+86{}", unique_cn_phone("137"));
    for attempt in 1..=5 {
        let r_resp = post_sms_verify(
            &app_prod,
            &ctx._realm_id,
            &ctx._client_id,
            &reg_cn,
            "000000",
            &format!("198.51.100.{}", 40 + attempt),
        )
        .await;
        let u_resp = post_sms_verify(
            &app_prod,
            &ctx._realm_id,
            &ctx._client_id,
            &unreg_verify_phone,
            "000000",
            &format!("198.51.100.{}", 60 + attempt),
        )
        .await;
        assert_eq!(r_resp.status(), StatusCode::BAD_REQUEST);
        assert_eq!(u_resp.status(), StatusCode::BAD_REQUEST);
        let r_body: Value = crate::tests::response_json(r_resp).await;
        let u_body: Value = crate::tests::response_json(u_resp).await;
        assert_eq!(r_body["message"], "Invalid or expired verification code");
        assert_eq!(u_body["message"], "Invalid or expired verification code");
    }

    assert_eq!(
        post_sms_verify(
            &app_prod,
            &ctx._realm_id,
            &ctx._client_id,
            &reg_cn,
            "000000",
            "198.51.100.90",
        )
        .await
        .status(),
        StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(
        post_sms_verify(
            &app_prod,
            &ctx._realm_id,
            &ctx._client_id,
            &unreg_verify_phone,
            "000000",
            "198.51.100.91",
        )
        .await
        .status(),
        StatusCode::TOO_MANY_REQUESTS
    );
}

/// US-SP-004: Twilio channel dispatches `ContentSid` + `ContentVariables={"1":"..."}`
/// and never sends the legacy `Variables` form parameter.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_twilio_send_uses_content_variables_and_not_variables(ctx: &mut TestContext) {
    let twilio_mock = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/2010-04-01/Accounts/AC_TEST_123/Messages.json"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "sid": "SM_TEST_1" })))
        .mount(&twilio_mock)
        .await;

    for (key, value) in [
        ("provider", "twilio"),
        ("twilio_account_sid", "AC_TEST_123"),
        ("twilio_auth_token", "twilio-secret-token"),
        ("twilio_from", "+15005550006"),
        ("twilio_content_sid", "HX_TEST_TPL_001"),
        ("base_url", twilio_mock.uri().as_str()),
    ] {
        sqlx::query(
            "INSERT INTO realm_config (id, realm_id, config_type, config_key, config_value, is_secret, enabled, metadata, created_at, updated_at)
             VALUES (uuidv7(), $1, 'sms', $2, $3, false, true, '{}'::jsonb, NOW(), NOW())
             ON CONFLICT (realm_id, config_type, config_key)
             DO UPDATE SET config_value = EXCLUDED.config_value, enabled = true, updated_at = NOW()",
        )
        .bind(&ctx._realm_id)
        .bind(key)
        .bind(value)
        .execute(&ctx._app_state.pool)
        .await
        .unwrap();
    }
    seed_phone_login_config(&ctx._app_state.pool, &ctx._realm_id, true).await;

    let us_phone = "+12125551234";
    create_active_phone_user(ctx, "sp004-twilio@test.com", us_phone, None).await;

    let app = ctx.create_unified_test_router();
    let resp = post_sms_send(&app, &ctx._realm_id, &ctx._client_id, us_phone, "10.0.4.1").await;
    assert_eq!(resp.status(), StatusCode::OK);

    let reqs = twilio_mock.received_requests().await.unwrap();
    assert_eq!(reqs.len(), 1);
    let body_str = String::from_utf8(reqs[0].body.clone()).unwrap();
    let params: std::collections::HashMap<String, String> =
        url::form_urlencoded::parse(body_str.as_bytes())
            .into_owned()
            .collect();

    assert_eq!(
        params.get("ContentSid").map(String::as_str),
        Some("HX_TEST_TPL_001")
    );
    assert!(
        params
            .get("ContentVariables")
            .is_some_and(|v| v.starts_with(r#"{"1":""#) && v.ends_with(r#""}"#)),
        "expected ContentVariables JSON, got {:?}",
        params.get("ContentVariables")
    );
    assert!(
        !params.contains_key("Variables"),
        "legacy Variables param must never be sent to Twilio"
    );
}

/// US-SP-001 / US-SP-008: first-party PKCE continuation on `sms_otp_verify`
/// exchanges via `/api/oauth/{realmId}/token` into a `FirstParty` token family
/// recording `AuthMethod::SmsOtp` (enabling first-party PhoneManage & SSO policy checks).
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_sms_otp_verify_first_party_pkce_issues_first_party_sms_otp_session(
    ctx: &mut TestContext,
) {
    enable_phone_login(ctx).await;

    let phone = format!("+86{}", unique_cn_phone("138"));
    create_active_phone_user(ctx, "sp001-pkce@test.com", &phone, None).await;

    let redirect_uri = format!(
        "{}/callback",
        ctx._app_state.public_base_url.trim_end_matches('/')
    );
    let verifier = generate_code_verifier();
    let challenge = compute_code_challenge(&verifier);
    let state = generate_state();

    let auth_resp = oauth_authorize(
        ctx,
        &ctx._realm_id,
        &ctx._client_id,
        &redirect_uri,
        &state,
        &challenge,
        "S256",
    )
    .await;
    assert_eq!(auth_resp.status(), StatusCode::FOUND);

    let app = ctx.create_unified_test_router();
    assert_eq!(
        post_sms_send(&app, &ctx._realm_id, &ctx._client_id, &phone, "10.0.5.1")
            .await
            .status(),
        StatusCode::OK
    );
    let code = read_sms_login_debug_code(ctx, &ctx._realm_id, &ctx._client_id, &phone)
        .await
        .unwrap();

    let verify_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/auth/{}/login/sms-otp/verify", ctx._realm_id))
                .header("content-type", "application/json")
                .header("x-forwarded-for", "10.0.5.1")
                .body(Body::from(
                    json!({
                        "clientId": ctx._client_id,
                        "phone": phone,
                        "code": code,
                        "oauthClientId": ctx._client_id,
                        "redirectUri": redirect_uri,
                        "state": state,
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(verify_resp.status(), StatusCode::OK);
    let verify_body: Value = crate::tests::response_json(verify_resp).await;
    let redirect_to = verify_body["redirectTo"]
        .as_str()
        .expect("OAuth PKCE continuation must return redirectTo");
    let auth_code =
        extract_auth_code_from_redirect(redirect_to).expect("redirectTo must contain code");

    let token_resp = oauth_token_exchange(
        ctx,
        &ctx._realm_id,
        "authorization_code",
        &auth_code,
        &redirect_uri,
        &ctx._client_id,
        &verifier,
    )
    .await;
    assert_eq!(token_resp.status(), StatusCode::OK);
    let token_body: Value = crate::tests::response_json(token_resp).await;
    let access_token = token_body["access_token"]
        .as_str()
        .expect("token exchange must return access_token");

    // Verify stored token metadata is FirstParty + AuthMethod::SmsOtp.
    let token_data = ctx
        ._app_state
        .browser_token_service
        .lookup_access_token(access_token)
        .await
        .unwrap()
        .expect("access token must be valid");
    assert_eq!(token_data.auth_method, AuthMethod::SmsOtp);

    // FirstParty session can view `/api/user/phone` with `bindAllowed = true`.
    let phone_resp = app
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/user/phone")
                .header(header::AUTHORIZATION, format!("Bearer {access_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(phone_resp.status(), StatusCode::OK);
    let phone_body: Value = crate::tests::response_json(phone_resp).await;
    assert_eq!(phone_body["bound"], true);
    assert_eq!(phone_body["bindAllowed"], true);
}
