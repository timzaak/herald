// Client App phone policy, OIDC `phone` scope dual authorization (`allowPhoneRead` + `phone` scope),
// and cross-app SSO `SsoReauth` scenarios (US-SP-007 / US-SP-008).

use crate::tests::helpers::auth_helpers::{
    create_admin_session_with_user, enable_totp_for_session, generate_totp_code,
    grant_realm_admin_role, mint_first_party_session, obtain_reauth_token,
};
use crate::tests::helpers::device_code_helpers::{
    create_client_app_with_device_code_grant, device_authorize, device_token_poll, device_verify,
};
use crate::tests::helpers::oauth_pkce_helpers::{
    compute_code_challenge, extract_auth_code_from_redirect, generate_code_verifier,
    generate_state, oauth_authorize_with_oidc, oauth_token_exchange,
};
use crate::tests::helpers::otp_helpers::{
    enable_phone_login, read_sms_login_debug_code, unique_cn_phone,
};
use crate::tests::helpers::test_setup_helpers::{create_user_and_login, record_test_user_consent};
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode, header},
    response::Response,
};
use base64::Engine;
use herald_core::domain::authentication::{AuthMethod, BrowserTokenService};
use herald_core::domain::client::ports::ClientService;
use herald_core::domain::user::ports::UserRepository;
use serde_json::{Value, json};
use test_context::test_context;
use tower::ServiceExt;

async fn create_client_with_policy(
    app: &Router,
    admin_token: &str,
    client_id: &str,
    phone_policy: &str,
    allow_phone_read: bool,
    default_locale: Option<&str>,
    redirect_uris: &[&str],
) -> Value {
    let mut payload = json!({
        "clientId": client_id,
        "name": format!("App {client_id}"),
        "redirectUris": redirect_uris,
        "enabled": true,
        "phonePolicy": phone_policy,
        "allowPhoneRead": allow_phone_read,
    });
    if let Some(loc) = default_locale {
        payload["defaultLocale"] = json!(loc);
    }
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/client")
                .header("content-type", "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
                .body(Body::from(payload.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    crate::tests::response_json(resp).await
}

async fn update_client_policy(
    app: &Router,
    admin_token: &str,
    client_app_db_id: &str,
    patch: Value,
) -> Response {
    app.clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri(format!("/api/client/{client_app_db_id}"))
                .header("content-type", "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
                .body(Body::from(patch.to_string()))
                .unwrap(),
        )
        .await
        .unwrap()
}

fn decode_jwt_payload(jwt: &str) -> Value {
    let parts: Vec<&str> = jwt.split('.').collect();
    assert_eq!(parts.len(), 3, "JWT must have 3 dot-separated segments");
    let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(parts[1])
        .expect("JWT payload must be valid base64url");
    serde_json::from_slice(&raw).expect("JWT payload must be valid JSON")
}

async fn login_via_sms_otp(
    ctx: &TestContext,
    app: &Router,
    client_id: &str,
    phone: &str,
) -> (String, Value) {
    let send = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/auth/{}/login/sms-otp/send", ctx._realm_id))
                .header("content-type", "application/json")
                .header("x-forwarded-for", "10.1.0.1")
                .body(Body::from(
                    json!({ "clientId": client_id, "phone": phone }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(send.status(), StatusCode::OK);
    let code = read_sms_login_debug_code(ctx, &ctx._realm_id, client_id, phone)
        .await
        .expect("SMS login debug code must exist");
    let verify = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/auth/{}/login/sms-otp/verify", ctx._realm_id))
                .header("content-type", "application/json")
                .header("x-forwarded-for", "10.1.0.1")
                .body(Body::from(
                    json!({ "clientId": client_id, "phone": phone, "code": code }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(verify.status(), StatusCode::OK);
    let body: Value = crate::tests::response_json(verify).await;
    let token = body["accessToken"].as_str().unwrap_or_default().to_string();
    (token, body)
}

/// US-SP-007: ClientApp CRUD persists phonePolicy/allowPhoneRead/defaultLocale,
/// protects built-in `herald-mcp`, enforces the 5-policy matrix across status,
/// password login (preserving numeric usernames), SMS OTP, and `/api/user/phone`
/// zero-exposure on `disabled` without deleting shared phone bindings.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_client_app_phone_policy_crud_and_enforcement_matrix(ctx: &mut TestContext) {
    enable_phone_login(ctx).await;

    let (admin_token, admin_id) =
        create_admin_session_with_user(ctx, "sp007-admin@test.com", 1800).await;
    grant_realm_admin_role(ctx, &admin_id).await;
    let app = ctx.create_unified_test_router();

    // Create 5 apps covering every ClientPhonePolicy variant.
    let app_inherit = create_client_with_policy(
        &app,
        &admin_token,
        "app-inherit",
        "inherit",
        false,
        Some("en-us"),
        &["https://inherit.example/cb"],
    )
    .await;
    assert_eq!(app_inherit["phonePolicy"], "inherit");
    assert_eq!(app_inherit["allowPhoneRead"], false);
    assert_eq!(app_inherit["defaultLocale"], "en-US");

    let app_disabled = create_client_with_policy(
        &app,
        &admin_token,
        "app-disabled",
        "disabled",
        false,
        None,
        &["https://disabled.example/cb"],
    )
    .await;
    let _app_bind_only = create_client_with_policy(
        &app,
        &admin_token,
        "app-bind-only",
        "bind_only",
        false,
        None,
        &["https://bindonly.example/cb"],
    )
    .await;
    let _app_sms_only = create_client_with_policy(
        &app,
        &admin_token,
        "app-sms-only",
        "sms_otp_only",
        false,
        None,
        &["https://smsonly.example/cb"],
    )
    .await;
    let _app_pwd_only = create_client_with_policy(
        &app,
        &admin_token,
        "app-pwd-only",
        "password_only",
        false,
        None,
        &["https://pwdonly.example/cb"],
    )
    .await;

    // Built-in `herald-mcp` rejects edits to phonePolicy / allowPhoneRead / defaultLocale.
    let mcp_db_id: Option<uuid::Uuid> = sqlx::query_scalar(
        "SELECT id FROM client_app WHERE realm_id = $1 AND client_id = 'herald-mcp'",
    )
    .bind(&ctx._realm_id)
    .fetch_optional(&ctx._app_state.pool)
    .await
    .unwrap();
    if let Some(mcp_id) = mcp_db_id {
        let reject_mcp = update_client_policy(
            &app,
            &admin_token,
            &mcp_id.to_string(),
            json!({ "phonePolicy": "disabled" }),
        )
        .await;
        assert_eq!(reject_mcp.status(), StatusCode::BAD_REQUEST);
    }

    // 1) phone-login/status?clientId= reflects each policy accurately (and fail-closed for unknown client).
    for (cid, exp_enabled, exp_sms, exp_pwd, exp_bind) in [
        ("app-inherit", true, true, true, true),
        ("app-disabled", false, false, false, false),
        ("app-bind-only", false, false, false, true),
        ("app-sms-only", true, true, false, true),
        ("app-pwd-only", true, false, true, true),
        ("unknown-client", false, false, false, false),
    ] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri(format!(
                        "/api/auth/{}/phone-login/status?clientId={cid}",
                        ctx._realm_id
                    ))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body: Value = crate::tests::response_json(resp).await;
        assert_eq!(body["enabled"], exp_enabled, "enabled mismatch for {cid}");
        assert_eq!(
            body["smsOtpEnabled"], exp_sms,
            "smsOtpEnabled mismatch for {cid}"
        );
        assert_eq!(
            body["phonePasswordEnabled"], exp_pwd,
            "phonePasswordEnabled mismatch for {cid}"
        );
        assert_eq!(
            body["bindAllowed"], exp_bind,
            "bindAllowed mismatch for {cid}"
        );
    }

    // Create a user with bound phone AND a numeric username to verify phone vs username login separation.
    let phone_digits = unique_cn_phone("138");
    let phone_e164 = format!("+86{phone_digits}");
    let (user_id, _) = create_user_and_login(ctx, "sp007-user@test.com", "password123").await;
    record_test_user_consent(&ctx._app_state.pool, user_id, &ctx._realm_id).await;
    let numeric_username = "13900001111";
    sqlx::query("UPDATE account SET phone = $1, username = $2 WHERE id = $3")
        .bind(&phone_e164)
        .bind(numeric_username)
        .bind(user_id)
        .execute(&ctx._app_state.pool)
        .await
        .unwrap();

    // 2) Password login with phone identifier: allowed on inherit & password_only, blocked on disabled & sms_otp_only;
    //    numeric username STILL logs in on disabled!
    for (cid, expected_status) in [
        ("app-inherit", StatusCode::OK),
        ("app-pwd-only", StatusCode::OK),
        ("app-disabled", StatusCode::UNAUTHORIZED),
        ("app-sms-only", StatusCode::UNAUTHORIZED),
    ] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/auth/{}/login", ctx._realm_id))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({
                            "clientId": cid,
                            "username": phone_e164,
                            "password": "password123"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            expected_status,
            "phone+password login on {cid} mismatch"
        );
    }

    let numeric_user_login = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/auth/{}/login", ctx._realm_id))
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "clientId": "app-disabled",
                        "username": numeric_username,
                        "password": "password123"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        numeric_user_login.status(),
        StatusCode::OK,
        "pure numeric username login must still succeed on a phone-disabled app"
    );
    let numeric_body: Value = crate::tests::response_json(numeric_user_login).await;
    let disabled_custom_token = numeric_body["accessToken"].as_str().unwrap().to_string();

    // 3) SMS OTP send & verify return explicit 403 `phone_login_disabled_for_client` on disabled/bind_only/password_only.
    for cid in ["app-disabled", "app-bind-only", "app-pwd-only"] {
        let send_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/auth/{}/login/sms-otp/send", ctx._realm_id))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({ "clientId": cid, "phone": phone_e164 }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(send_resp.status(), StatusCode::FORBIDDEN);
        let body: Value = crate::tests::response_json(send_resp).await;
        assert_eq!(body["code"], "phone_login_disabled_for_client");
    }

    // 4) `/api/user/phone` on `disabled` client -> 403 `phone_disabled_for_client` (zero exposure of bound/maskedPhone).
    let disabled_phone_status = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/user/phone")
                .header(
                    header::AUTHORIZATION,
                    format!("Bearer {disabled_custom_token}"),
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(disabled_phone_status.status(), StatusCode::FORBIDDEN);
    let body: Value = crate::tests::response_json(disabled_phone_status).await;
    assert_eq!(body["code"], "phone_disabled_for_client");
    assert!(body.get("bound").is_none());
    assert!(body.get("maskedPhone").is_none());

    // CustomUserUi session on `bind_only` gets 200 with `bindAllowed: false` (since PhoneManage is FirstParty-only).
    let bind_only_login = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/auth/{}/login", ctx._realm_id))
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "clientId": "app-bind-only",
                        "email": "sp007-user@test.com",
                        "password": "password123"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bind_only_login.status(), StatusCode::OK);
    let bind_only_token =
        crate::tests::response_json::<Value>(bind_only_login).await["accessToken"]
            .as_str()
            .unwrap()
            .to_string();
    let bind_only_status = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/user/phone")
                .header(header::AUTHORIZATION, format!("Bearer {bind_only_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bind_only_status.status(), StatusCode::OK);
    let bind_only_body: Value = crate::tests::response_json(bind_only_status).await;
    assert_eq!(bind_only_body["bound"], true);
    assert_eq!(bind_only_body["bindAllowed"], false);

    // 5) Switching `app-inherit` to `disabled` does NOT erase the user's shared `account.phone`.
    let disable_resp = update_client_policy(
        &app,
        &admin_token,
        app_inherit["id"].as_str().unwrap(),
        json!({ "phonePolicy": "disabled", "defaultLocale": "" }),
    )
    .await;
    assert_eq!(disable_resp.status(), StatusCode::OK);
    let updated_inherit: Value = crate::tests::response_json(disable_resp).await;
    assert_eq!(updated_inherit["phonePolicy"], "disabled");
    assert!(updated_inherit["defaultLocale"].is_null());

    let shared_phone: Option<String> =
        sqlx::query_scalar("SELECT phone FROM account WHERE id = $1")
            .bind(user_id)
            .fetch_one(&ctx._app_state.pool)
            .await
            .unwrap();
    assert_eq!(
        shared_phone.as_deref(),
        Some(phone_e164.as_str()),
        "disabling phone on an app must never delete the user's shared phone binding"
    );
    let _ = app_disabled;
}

/// US-SP-007: OIDC `phone` scope + `client_app.allow_phone_read` dual authorization
/// on `id_token` and `/userinfo`, live revocation on `/userinfo`, zero plaintext on
/// `/api/user/profile`, and discovery advertisement of `phone` / `phone_number` / `phone_number_verified`.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_oidc_phone_scope_dual_authorization_and_live_revocation(
    ctx: &mut TestContext,
) {
    // Seed process-local TOTP encryption key for test TOTP setup (same pattern as oidc_scenarios).
    unsafe {
        std::env::set_var("TOTP_SECRET_KEY", "test_key_32_bytes_long_1234567890");
    }

    ctx._app_state
        .oidc_signing_key_store
        .ensure_active_key()
        .await
        .expect("OIDC signing key bootstrap must succeed");

    let (admin_token, admin_id) =
        create_admin_session_with_user(ctx, "sp007-oidc-admin@test.com", 1800).await;
    grant_realm_admin_role(ctx, &admin_id).await;
    let app = ctx.create_unified_test_router();

    let (user_id, _) = create_user_and_login(ctx, "sp007-oidc-user@test.com", "password123").await;
    record_test_user_consent(&ctx._app_state.pool, user_id, &ctx._realm_id).await;
    let phone_e164 = format!("+86{}", unique_cn_phone("138"));
    sqlx::query("UPDATE account SET phone = $1 WHERE id = $2")
        .bind(&phone_e164)
        .bind(user_id)
        .execute(&ctx._app_state.pool)
        .await
        .unwrap();
    let user_fp_token = mint_first_party_session(ctx, user_id).await;

    // /api/user/profile never contains plaintext phone.
    let profile_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/api/user/profile")
                .header(header::AUTHORIZATION, format!("Bearer {user_fp_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(profile_resp.status(), StatusCode::OK);
    let profile_body: Value = crate::tests::response_json(profile_resp).await;
    assert!(!profile_body.to_string().contains(&phone_e164));

    // OIDC discovery advertises `phone` scope and `phone_number` / `phone_number_verified` claims.
    let disc_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!(
                    "/api/oauth/{}/.well-known/openid-configuration",
                    ctx._realm_id
                ))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(disc_resp.status(), StatusCode::OK);
    let disc: Value = crate::tests::response_json(disc_resp).await;
    assert!(
        disc["scopes_supported"]
            .as_array()
            .unwrap()
            .contains(&json!("phone"))
    );
    let claims = disc["claims_supported"].as_array().unwrap();
    assert!(claims.contains(&json!("phone_number")));
    assert!(claims.contains(&json!("phone_number_verified")));

    let redirect_uri = "https://oidc-phone.example/cb";
    let app_no_read = create_client_with_policy(
        &app,
        &admin_token,
        "oidc-no-phone-read",
        "inherit",
        false,
        None,
        &[redirect_uri],
    )
    .await;
    let app_with_read = create_client_with_policy(
        &app,
        &admin_token,
        "oidc-with-phone-read",
        "inherit",
        true,
        None,
        &[redirect_uri],
    )
    .await;
    let _ = app_no_read;

    // Helper: authorize -> consent approve -> exchange -> return (access_token, id_token_claims, userinfo).
    async fn run_oidc_flow(
        ctx: &TestContext,
        app: &Router,
        user_token: &str,
        client_id: &str,
        redirect_uri: &str,
        scope: &str,
    ) -> (String, Value, Value) {
        let verifier = generate_code_verifier();
        let challenge = compute_code_challenge(&verifier);
        let state = generate_state();
        let auth = oauth_authorize_with_oidc(
            ctx,
            &ctx._realm_id,
            client_id,
            redirect_uri,
            &state,
            &challenge,
            "S256",
            Some(scope),
            Some("nonce-123"),
        )
        .await;
        assert_eq!(auth.status(), StatusCode::FOUND);

        let approve = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/oauth/{}/consent", ctx._realm_id))
                    .header("content-type", "application/json")
                    .header(header::AUTHORIZATION, format!("Bearer {user_token}"))
                    .body(Body::from(
                        json!({
                            "oauth_client_id": client_id,
                            "redirect_uri": redirect_uri,
                            "state": state,
                            "approved": true,
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(approve.status(), StatusCode::OK);
        let approve_body: Value = crate::tests::response_json(approve).await;
        let code =
            extract_auth_code_from_redirect(approve_body["redirect_to"].as_str().unwrap()).unwrap();

        let token_resp = oauth_token_exchange(
            ctx,
            &ctx._realm_id,
            "authorization_code",
            &code,
            redirect_uri,
            client_id,
            &verifier,
        )
        .await;
        assert_eq!(token_resp.status(), StatusCode::OK);
        let token_body: Value = crate::tests::response_json(token_resp).await;
        let access_token = token_body["access_token"].as_str().unwrap().to_string();
        let id_claims = decode_jwt_payload(token_body["id_token"].as_str().unwrap());

        let ui_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri(format!("/api/oauth/{}/userinfo", ctx._realm_id))
                    .header(header::AUTHORIZATION, format!("Bearer {access_token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ui_resp.status(), StatusCode::OK);
        let userinfo: Value = crate::tests::response_json(ui_resp).await;
        (access_token, id_claims, userinfo)
    }

    // Case 1: allowPhoneRead=false + scope="openid phone" -> omitted everywhere.
    let (_, claims1, ui1) = run_oidc_flow(
        ctx,
        &app,
        &user_fp_token,
        "oidc-no-phone-read",
        redirect_uri,
        "openid phone",
    )
    .await;
    assert!(claims1.get("phone_number").is_none());
    assert!(ui1.get("phone_number").is_none());

    // Case 2: allowPhoneRead=true + scope="openid" -> omitted everywhere.
    let (_, claims2, ui2) = run_oidc_flow(
        ctx,
        &app,
        &user_fp_token,
        "oidc-with-phone-read",
        redirect_uri,
        "openid",
    )
    .await;
    assert!(claims2.get("phone_number").is_none());
    assert!(ui2.get("phone_number").is_none());

    // Case 3: allowPhoneRead=true + scope="openid phone" -> present in BOTH id_token & userinfo!
    let (token3, claims3, ui3) = run_oidc_flow(
        ctx,
        &app,
        &user_fp_token,
        "oidc-with-phone-read",
        redirect_uri,
        "openid phone",
    )
    .await;
    assert_eq!(claims3["phone_number"], phone_e164);
    assert_eq!(claims3["phone_number_verified"], true);
    assert_eq!(ui3["phone_number"], phone_e164);
    assert_eq!(ui3["phone_number_verified"], true);

    // Case 4: Admin disables allowPhoneRead -> existing token calling userinfo immediately omits phone!
    let revoke_resp = update_client_policy(
        &app,
        &admin_token,
        app_with_read["id"].as_str().unwrap(),
        json!({ "allowPhoneRead": false }),
    )
    .await;
    assert_eq!(revoke_resp.status(), StatusCode::OK);

    let ui_after_revoke = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!("/api/oauth/{}/userinfo", ctx._realm_id))
                .header(header::AUTHORIZATION, format!("Bearer {token3}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ui_after_revoke.status(), StatusCode::OK);
    let ui_after_body: Value = crate::tests::response_json(ui_after_revoke).await;
    assert!(
        ui_after_body.get("phone_number").is_none(),
        "live revocation of allowPhoneRead must immediately omit phone_number from userinfo"
    );
}

/// US-SP-008: Cross-app SSO `SsoReauth` across OAuth `/consent` (including SMS OTP + TOTP 2FA),
/// first-party `switch-client`, Device Flow `/confirm` (preventing laundering to DeviceCode),
/// `/token` TOCTOU tightening guard, and non-phone session pass-through.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_cross_app_sso_reauth_across_consent_switch_device_and_2fa(
    ctx: &mut TestContext,
) {
    enable_phone_login(ctx).await;

    // Seed process-local TOTP encryption key for test TOTP setup (same pattern as oidc_scenarios).
    unsafe {
        std::env::set_var("TOTP_SECRET_KEY", "test_key_32_bytes_long_1234567890");
    }

    ctx._app_state
        .oidc_signing_key_store
        .ensure_active_key()
        .await
        .expect("OIDC signing key bootstrap must succeed");

    // Enable realm TOTP so the 2FA continuation scenario can bind TOTP.
    sqlx::query(
        "INSERT INTO realm_config (id, realm_id, config_type, config_key, config_value, is_secret, enabled, metadata, created_at, updated_at)
         VALUES (uuidv7(), $1, 'totp', 'settings', '{\"enabled\":true,\"force_enabled\":false}', false, true, '{\"force_enabled\":false}'::jsonb, NOW(), NOW())
         ON CONFLICT (realm_id, config_type, config_key)
         DO UPDATE SET config_value = EXCLUDED.config_value, enabled = true, metadata = EXCLUDED.metadata, updated_at = NOW()",
    )
    .bind(&ctx._realm_id)
    .execute(&ctx._app_state.pool)
    .await
    .unwrap();

    let (admin_token, admin_id) =
        create_admin_session_with_user(ctx, "sp008-admin@test.com", 1800).await;
    grant_realm_admin_role(ctx, &admin_id).await;
    let app = ctx.create_unified_test_router();

    // App A allows SMS OTP (`inherit`); App B disables phone (`disabled`); App C is device-enabled + disabled.
    let _app_a = create_client_with_policy(
        &app,
        &admin_token,
        "sso-app-a",
        "inherit",
        false,
        None,
        &["https://sso-a.example/cb"],
    )
    .await;
    let app_b = create_client_with_policy(
        &app,
        &admin_token,
        "sso-app-b",
        "disabled",
        false,
        None,
        &["https://sso-b.example/cb"],
    )
    .await;
    let _ = app_b;

    let realm_id = ctx._realm_id.clone();
    let dc_create = create_client_app_with_device_code_grant(
        ctx,
        &realm_id,
        &admin_token,
        "sso-device-b",
        "SSO Device B",
        true,
        true,
    )
    .await;
    assert_eq!(dc_create.status(), StatusCode::CREATED);
    let dc_app: Value = crate::tests::response_json(dc_create).await;
    assert_eq!(
        update_client_policy(
            &app,
            &admin_token,
            dc_app["id"].as_str().unwrap(),
            json!({ "phonePolicy": "disabled" }),
        )
        .await
        .status(),
        StatusCode::OK
    );

    // Create user with phone, consent, and realm-admin role (so first-party switch-client to admin-web-console is authorized).
    let phone = format!("+86{}", unique_cn_phone("138"));
    let (user_id, _) = create_user_and_login(ctx, "sp008-user@test.com", "password123").await;
    record_test_user_consent(&ctx._app_state.pool, user_id, &ctx._realm_id).await;
    grant_realm_admin_role(ctx, &user_id.to_string()).await;
    sqlx::query("UPDATE account SET phone = $1 WHERE id = $2")
        .bind(&phone)
        .bind(user_id)
        .execute(&ctx._app_state.pool)
        .await
        .unwrap();

    // 1) Non-phone (email+password) session passes /consent to App B directly with reauthRequired=false!
    let pwd_login = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/auth/{}/login", ctx._realm_id))
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "clientId": "sso-app-a",
                        "email": "sp008-user@test.com",
                        "password": "password123"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(pwd_login.status(), StatusCode::OK);
    let pwd_token = crate::tests::response_json::<Value>(pwd_login).await["accessToken"]
        .as_str()
        .unwrap()
        .to_string();

    let v0 = generate_code_verifier();
    let s0 = generate_state();
    assert_eq!(
        oauth_authorize_with_oidc(
            ctx,
            &ctx._realm_id,
            "sso-app-b",
            "https://sso-b.example/cb",
            &s0,
            &compute_code_challenge(&v0),
            "S256",
            Some("openid"),
            None,
        )
        .await
        .status(),
        StatusCode::FOUND
    );
    let probe_pwd = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!(
                    "/api/oauth/{}/consent?oauth_client_id=sso-app-b&redirect_uri={}&state={s0}",
                    ctx._realm_id,
                    urlencoding::encode("https://sso-b.example/cb")
                ))
                .header(header::AUTHORIZATION, format!("Bearer {pwd_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(probe_pwd.status(), StatusCode::OK);
    let probe_pwd_body: Value = crate::tests::response_json(probe_pwd).await;
    assert_eq!(probe_pwd_body["reauthRequired"], false);

    // 2) Enable TOTP 2FA on the user, then login via SMS OTP + TOTP -> must STILL record AuthMethod::SmsOtp!
    let fp_for_totp = mint_first_party_session(ctx, user_id).await;
    let (totp_secret, _backups) = enable_totp_for_session(ctx, &fp_for_totp, "password123").await;

    let (_empty_tok, sms_2fa_body) = login_via_sms_otp(ctx, &app, "sso-app-a", &phone).await;
    assert_eq!(sms_2fa_body["requiresTotp"], true);
    let temp_token = sms_2fa_body["tempToken"].as_str().unwrap();

    let totp_verify = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/auth/{}/login/verify-totp", ctx._realm_id))
                .header("content-type", "application/json")
                .header("x-forwarded-for", "10.1.0.2")
                .body(Body::from(
                    json!({ "tempToken": temp_token, "code": generate_totp_code(&totp_secret) })
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(totp_verify.status(), StatusCode::OK);
    let sms_2fa_token = crate::tests::response_json::<Value>(totp_verify).await["accessToken"]
        .as_str()
        .unwrap()
        .to_string();
    let td = ctx
        ._app_state
        .browser_token_service
        .lookup_access_token(&sms_2fa_token)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        td.auth_method,
        AuthMethod::SmsOtp,
        "SMS OTP + TOTP 2FA must preserve first-factor AuthMethod::SmsOtp"
    );

    // 3) OAuth /consent from SMS OTP session to disabled App B:
    //    GET /consent -> reauthRequired=true; POST /consent without ticket -> status="reauth_required" (state preserved!);
    //    POST /consent with sso_reauth ticket -> authorized!
    let v1 = generate_code_verifier();
    let s1 = generate_state();
    assert_eq!(
        oauth_authorize_with_oidc(
            ctx,
            &ctx._realm_id,
            "sso-app-b",
            "https://sso-b.example/cb",
            &s1,
            &compute_code_challenge(&v1),
            "S256",
            Some("openid"),
            None,
        )
        .await
        .status(),
        StatusCode::FOUND
    );

    let probe_sms = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!(
                    "/api/oauth/{}/consent?oauth_client_id=sso-app-b&redirect_uri={}&state={s1}",
                    ctx._realm_id,
                    urlencoding::encode("https://sso-b.example/cb")
                ))
                .header(header::AUTHORIZATION, format!("Bearer {sms_2fa_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(probe_sms.status(), StatusCode::OK);
    let probe_sms_body: Value = crate::tests::response_json(probe_sms).await;
    assert_eq!(probe_sms_body["reauthRequired"], true);

    let no_ticket = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/oauth/{}/consent", ctx._realm_id))
                .header("content-type", "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {sms_2fa_token}"))
                .body(Body::from(
                    json!({
                        "oauth_client_id": "sso-app-b",
                        "redirect_uri": "https://sso-b.example/cb",
                        "state": s1,
                        "approved": true,
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(no_ticket.status(), StatusCode::OK);
    let no_ticket_body: Value = crate::tests::response_json(no_ticket).await;
    assert_eq!(no_ticket_body["status"], "reauth_required");

    // Reauth with password for targetOperation=sso_reauth, then retry consent with SAME state (unconsumed!).
    let sso_reauth_ticket =
        obtain_reauth_token(ctx, &sms_2fa_token, "sso_reauth", "password123").await;
    let with_ticket = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/oauth/{}/consent", ctx._realm_id))
                .header("content-type", "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {sms_2fa_token}"))
                .body(Body::from(
                    json!({
                        "oauth_client_id": "sso-app-b",
                        "redirect_uri": "https://sso-b.example/cb",
                        "state": s1,
                        "approved": true,
                        "reauth_token": sso_reauth_ticket,
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(with_ticket.status(), StatusCode::OK);
    let with_ticket_body: Value = crate::tests::response_json(with_ticket).await;
    assert_eq!(with_ticket_body["status"], "authorized");
    let code_b =
        extract_auth_code_from_redirect(with_ticket_body["redirect_to"].as_str().unwrap()).unwrap();
    let tok_b = oauth_token_exchange(
        ctx,
        &ctx._realm_id,
        "authorization_code",
        &code_b,
        "https://sso-b.example/cb",
        "sso-app-b",
        &v1,
    )
    .await;
    assert_eq!(tok_b.status(), StatusCode::OK);
    let tok_b_access = crate::tests::response_json::<Value>(tok_b).await["access_token"]
        .as_str()
        .unwrap()
        .to_string();
    let tok_b_data = ctx
        ._app_state
        .browser_token_service
        .lookup_access_token(&tok_b_access)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(tok_b_data.auth_method, AuthMethod::Reauth);

    // 4) Device Flow /confirm from SMS OTP session to disabled `sso-device-b`:
    //    without reauthToken -> 403 `reauth_required` (device code stays verified, not consumed);
    //    with `sso_reauth` ticket -> 200 approved and device /token receives AuthMethod::Reauth (no laundering to DeviceCode).
    let da_resp = device_authorize(ctx, &ctx._realm_id, "sso-device-b").await;
    assert_eq!(da_resp.status(), StatusCode::OK);
    let da_body: Value = crate::tests::response_json(da_resp).await;
    let device_code = da_body["device_code"].as_str().unwrap();
    let user_code = da_body["user_code"].as_str().unwrap();

    assert_eq!(
        device_verify(ctx, &ctx._realm_id, user_code, &sms_2fa_token)
            .await
            .status(),
        StatusCode::OK
    );

    let dc_blocked = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/device/{}/confirm", ctx._realm_id))
                .header("content-type", "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {sms_2fa_token}"))
                .body(Body::from(
                    json!({ "user_code": user_code, "approved": true }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(dc_blocked.status(), StatusCode::FORBIDDEN);
    let dc_blocked_body: Value = crate::tests::response_json(dc_blocked).await;
    assert_eq!(dc_blocked_body["code"], "reauth_required");

    let dc_reauth = obtain_reauth_token(ctx, &sms_2fa_token, "sso_reauth", "password123").await;
    let dc_ok = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/device/{}/confirm", ctx._realm_id))
                .header("content-type", "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {sms_2fa_token}"))
                .body(Body::from(
                    json!({
                        "user_code": user_code,
                        "approved": true,
                        "reauthToken": dc_reauth
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(dc_ok.status(), StatusCode::OK);

    let dc_poll = device_token_poll(ctx, &ctx._realm_id, device_code).await;
    assert_eq!(dc_poll.status(), StatusCode::OK);
    let dc_token = crate::tests::response_json::<Value>(dc_poll).await["access_token"]
        .as_str()
        .unwrap()
        .to_string();
    let dc_data = ctx
        ._app_state
        .browser_token_service
        .lookup_access_token(&dc_token)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(dc_data.auth_method, AuthMethod::Reauth);

    // 5) First-party `switch-client`: mint a FirstParty SMS OTP session on `user-account-center`,
    //    set `admin-web-console` phone_policy = disabled, then switch-client ->
    //    403 `reauth_required` keeping source session alive; with `reauthToken` -> 200 + AuthMethod::Reauth!
    let admin_console_app = ctx
        ._app_state
        .service
        .client_service()
        .get_client_app_by_client_id(&ctx._realm_id, "admin-web-console")
        .await
        .unwrap();
    assert_eq!(
        update_client_policy(
            &app,
            &admin_token,
            &admin_console_app.id.to_string(),
            json!({ "phonePolicy": "disabled" }),
        )
        .await
        .status(),
        StatusCode::OK
    );

    let uac_app = ctx
        ._app_state
        .service
        .client_service()
        .get_client_app_by_client_id(&ctx._realm_id, "user-account-center")
        .await
        .unwrap();
    let user_entity = ctx
        ._app_state
        .user_repository
        .get_user_by_id(user_id)
        .await
        .unwrap();
    let fp_sms_tokens = ctx
        ._app_state
        .browser_token_service
        .create_first_party_token_family_with_auth_method(
            &user_entity,
            &uac_app,
            None,
            None,
            AuthMethod::SmsOtp,
        )
        .await
        .unwrap();
    let fp_sms_token = fp_sms_tokens.access_token;
    let fp_sms_refresh = fp_sms_tokens.refresh_token;

    let switch_blocked = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/browser-token/switch-client")
                .header("content-type", "application/json")
                .header("x-forwarded-for", "10.1.0.5")
                .header(header::AUTHORIZATION, format!("Bearer {fp_sms_token}"))
                .body(Body::from(
                    json!({
                        "targetClientId": "admin-web-console",
                        "refreshToken": fp_sms_refresh
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(switch_blocked.status(), StatusCode::FORBIDDEN);
    let switch_blocked_body: Value = crate::tests::response_json(switch_blocked).await;
    assert_eq!(switch_blocked_body["code"], "reauth_required");

    // Source session must remain alive after 403 reauth_required!
    assert!(
        ctx._app_state
            .browser_token_service
            .lookup_access_token(&fp_sms_token)
            .await
            .unwrap()
            .is_some(),
        "source session must not be revoked on 403 reauth_required"
    );

    let switch_reauth = obtain_reauth_token(ctx, &fp_sms_token, "sso_reauth", "password123").await;
    let switch_ok = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/browser-token/switch-client")
                .header("content-type", "application/json")
                .header("x-forwarded-for", "10.1.0.5")
                .header(header::AUTHORIZATION, format!("Bearer {fp_sms_token}"))
                .body(Body::from(
                    json!({
                        "targetClientId": "admin-web-console",
                        "refreshToken": fp_sms_refresh,
                        "reauthToken": switch_reauth
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(switch_ok.status(), StatusCode::OK);
    let switched_token = crate::tests::response_json::<Value>(switch_ok).await["accessToken"]
        .as_str()
        .unwrap()
        .to_string();
    let switched_data = ctx
        ._app_state
        .browser_token_service
        .lookup_access_token(&switched_token)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(switched_data.auth_method, AuthMethod::Reauth);

    // 6) TOCTOU defense-in-depth at `/token`: mint an OAuth code for `sso-app-a` using an SMS OTP
    //    session while `sso-app-a` is `inherit`, tighten `sso-app-a` to `disabled`, then `/token` -> 403!
    let v_toctou = generate_code_verifier();
    let s_toctou = generate_state();
    assert_eq!(
        oauth_authorize_with_oidc(
            ctx,
            &ctx._realm_id,
            "sso-app-a",
            "https://sso-a.example/cb",
            &s_toctou,
            &compute_code_challenge(&v_toctou),
            "S256",
            Some("openid"),
            None,
        )
        .await
        .status(),
        StatusCode::FOUND
    );
    let approve_a = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/oauth/{}/consent", ctx._realm_id))
                .header("content-type", "application/json")
                .header(header::AUTHORIZATION, format!("Bearer {sms_2fa_token}"))
                .body(Body::from(
                    json!({
                        "oauth_client_id": "sso-app-a",
                        "redirect_uri": "https://sso-a.example/cb",
                        "state": s_toctou,
                        "approved": true,
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(approve_a.status(), StatusCode::OK);
    let code_a = extract_auth_code_from_redirect(
        crate::tests::response_json::<Value>(approve_a).await["redirect_to"]
            .as_str()
            .unwrap(),
    )
    .unwrap();

    // Admin tightens sso-app-a to disabled BEFORE token exchange.
    let sso_a_entity = ctx
        ._app_state
        .service
        .client_service()
        .get_client_app_by_client_id(&ctx._realm_id, "sso-app-a")
        .await
        .unwrap();
    assert_eq!(
        update_client_policy(
            &app,
            &admin_token,
            &sso_a_entity.id.to_string(),
            json!({ "phonePolicy": "disabled" }),
        )
        .await
        .status(),
        StatusCode::OK
    );

    let toctou_token_resp = oauth_token_exchange(
        ctx,
        &ctx._realm_id,
        "authorization_code",
        &code_a,
        "https://sso-a.example/cb",
        "sso-app-a",
        &v_toctou,
    )
    .await;
    assert_eq!(toctou_token_resp.status(), StatusCode::FORBIDDEN);
    let toctou_body: Value = crate::tests::response_json(toctou_token_resp).await;
    assert_eq!(toctou_body["code"], "phone_login_disabled_for_client");
}
