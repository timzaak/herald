// Realm TOTP DEK cutover scenarios.
// US-TO-002 (docs/user-stories/index.md): enable encrypts with the realm's
// own active DEK; per-realm DEKs are independent random keys — one realm's
// ciphertext must not open under another realm's DEK.
// US-TO-003 (docs/user-stories/index.md): login decrypts with the active DEK;
// legacy env-era rows fail CLOSED on the code path, backup codes stay usable
// on the same temp token, and reauth → disable → enable restores TOTP.

use crate::tests::helpers::auth_helpers::{
    enable_totp_for_session, generate_totp_code, obtain_reauth_token,
};
use crate::tests::helpers::realm_totp_dek_helpers::{
    ensure_realm_totp_dek, set_test_totp_kek_material,
};
use crate::tests::helpers::test_setup_helpers::create_test_user;
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use herald_core::domain::totp_key_management::ports::RealmTotpKeyRepository;
use herald_core::domain::user_totp::UserTotpService;
use herald_core::infrastructure::totp_key_management::repositories::PostgresRealmTotpKeyRepository;
use herald_core::infrastructure::totp_key_management::sealing::TotpRealmDekSealing;
use serde_json::json;
use test_context::test_context;
use tower::ServiceExt;
use uuid::Uuid;

/// Password login for `email`; returns the body so callers extract the
/// flow-specific field (`tempToken` during the 2FA challenge, `accessToken`
/// before TOTP is enabled). `client_ip` scopes the per-IP rate limit bucket.
async fn password_login(
    ctx: &TestContext,
    email: &str,
    password: &str,
    client_ip: &str,
) -> serde_json::Value {
    let app = ctx.create_unified_test_router();
    let payload = json!({
        "clientId": ctx._client_id,
        "email": email,
        "password": password,
        "turnstileToken": "dummy"
    });
    let request = Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/login", ctx._realm_id))
        .header("content-type", "application/json")
        .header("x-forwarded-for", client_ip)
        .body(Body::from(payload.to_string()))
        .unwrap();
    let response = app.oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK, "first factor must pass");
    crate::tests::response_json(response).await
}

/// Raw verify-totp call preserving status + body for negative assertions.
async fn verify_totp_login_raw(
    ctx: &TestContext,
    temp_token: &str,
    code: Option<&str>,
    backup_code: Option<&str>,
) -> (StatusCode, serde_json::Value) {
    let app = ctx.create_unified_test_router();
    let mut payload = json!({ "tempToken": temp_token });
    if let Some(c) = code {
        payload["code"] = json!(c);
    }
    if let Some(bc) = backup_code {
        payload["backupCode"] = json!(bc);
    }
    let request = Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/login/verify-totp", ctx._realm_id))
        .header("content-type", "application/json")
        .body(Body::from(payload.to_string()))
        .unwrap();
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let body: serde_json::Value = crate::tests::response_json(response).await;
    (status, body)
}

/// Pre-cutover production encryption, kept only here: raw first 32 bytes of
/// TOTP_SECRET_KEY as the data key, same hex(nonce):hex(ct) wire form — no
/// production reader can decrypt rows in this form anymore.
fn legacy_env_era_secret_hash(secret: &str) -> String {
    let env_value = std::env::var("TOTP_SECRET_KEY").expect("KEK material set by test");
    let key: [u8; 32] = env_value.as_bytes()[..32].try_into().expect(">=32 bytes");
    UserTotpService::encrypt_secret(secret, &key).expect("legacy encrypt")
}

#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_realm_totp_key_enable_uses_realm_dek(ctx: &mut TestContext) {
    set_test_totp_kek_material();

    let email = "rtk-dek-user@cas.com";
    let password = "password123";
    create_test_user(ctx, email, password).await;
    super::user_passkey_scenarios::setup_realm_totp_config(ctx, true, false).await;

    // First-factor login, then the full enable ceremony (reauth → setup →
    // verify) — enable must provision and use the realm's active DEK.
    let login_body = password_login(ctx, email, password, "3.3.3.4").await;
    let login = login_body["accessToken"]
        .as_str()
        .expect("accessToken before TOTP enable")
        .to_string();
    let (secret, _backup_codes) = enable_totp_for_session(ctx, &login, password).await;

    let row: (String, i32, bool) = sqlx::query_as(
        "SELECT secret_hash, key_version, enabled
         FROM user_totp_config WHERE user_id = (SELECT id FROM account WHERE email = $1)",
    )
    .bind(email)
    .fetch_one(&ctx._app_state.pool)
    .await
    .expect("TOTP config row");
    assert_eq!(row.1, 1, "key_version = active DEK version");
    assert!(row.2, "row enabled after verification");

    // The row opens under THIS realm's active DEK and yields the same secret.
    let repository = PostgresRealmTotpKeyRepository::new(ctx._app_state.db.clone());
    let own_dek = repository
        .get_active_key(&ctx._realm_id)
        .await
        .expect("active DEK lookup")
        .expect("enable provisioned the realm DEK");
    let decrypted = UserTotpService::decrypt_secret(&row.0, &own_dek.key)
        .expect("secret_hash must decrypt under the realm's own DEK");
    assert_eq!(decrypted, secret);

    // Cross-realm isolation: a different realm's DEK is an independent random
    // key and must NOT open this realm's ciphertext.
    let other_realm = format!("{}-other", ctx._realm_id);
    ensure_realm_totp_dek(ctx, &other_realm).await;
    let other_dek = repository
        .get_active_key(&other_realm)
        .await
        .expect("other realm DEK")
        .expect("other realm DEK row");
    assert_ne!(own_dek.key, other_dek.key, "realms hold independent DEKs");
    assert!(
        UserTotpService::decrypt_secret(&row.0, &other_dek.key).is_err(),
        "another realm's DEK must not decrypt this realm's secret"
    );

    sqlx::query("DELETE FROM realm_config WHERE realm_id = $1 AND config_type = 'totp_key'")
        .bind(&other_realm)
        .execute(&ctx._app_state.pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM account WHERE email = $1")
        .bind(email)
        .execute(&ctx._app_state.pool)
        .await
        .unwrap();
}

#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_realm_totp_key_active_selection_is_deterministic(ctx: &mut TestContext) {
    set_test_totp_kek_material();

    // Two enabled versions (only reachable by manual row insertion): the
    // highest metadata.version must always win.
    let sealing = TotpRealmDekSealing::from_env().expect("KEK material set");
    let dek_v1 = [1u8; 32];
    let dek_v2 = [2u8; 32];

    sqlx::query(
        "INSERT INTO realm_config (id, realm_id, config_type, config_key, config_value, is_secret, enabled, metadata, created_at, updated_at)
         VALUES ($1, $2, 'totp_key', 'version_1', $3, true, true, '{\"version\": 1}'::jsonb, NOW(), NOW()),
                ($4, $2, 'totp_key', 'version_2', $5, true, true, '{\"version\": 2}'::jsonb, NOW(), NOW())",
    )
    .bind(Uuid::now_v7())
    .bind(&ctx._realm_id)
    .bind(sealing.wrap_dek(&dek_v1).unwrap())
    .bind(Uuid::now_v7())
    .bind(sealing.wrap_dek(&dek_v2).unwrap())
    .execute(&ctx._app_state.pool)
    .await
    .expect("seed two enabled versions");

    let repository = PostgresRealmTotpKeyRepository::new(ctx._app_state.db.clone());
    for round in 1..=2 {
        let active = repository
            .get_active_key(&ctx._realm_id)
            .await
            .expect("active key lookup")
            .expect("an enabled row exists");
        assert_eq!(active.version, 2, "round {round}: highest version wins");
        assert_eq!(
            active.key, dek_v2,
            "round {round}: the version-2 DEK is returned"
        );
    }
}

#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_realm_totp_key_cutover_legacy_rows_fail_closed(ctx: &mut TestContext) {
    set_test_totp_kek_material();

    let email = "rtk-cutover-user@cas.com";
    let password = "password123";
    let user_id = create_test_user(ctx, email, password).await;
    super::user_passkey_scenarios::setup_realm_totp_config(ctx, true, false).await;

    // Provision the realm DEK first (as a pre-cutover deployment would have
    // its keystore row), then hand-craft a LEGACY env-era row.
    let active_dek = ensure_realm_totp_dek(ctx, &ctx._realm_id).await;

    // [Stage a] legacy secret_hash (raw env material) + a real bcrypt backup code.
    let legacy_secret = UserTotpService::generate_secret();
    let legacy_hash = legacy_env_era_secret_hash(&legacy_secret);
    let backup_code = "554433";
    let backup_hash = UserTotpService::hash_backup_code(backup_code).unwrap();
    let config_id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO user_totp_config
            (id, user_id, realm_id, secret_hash, key_version, enabled, verified_at, created_at, updated_at)
         VALUES ($1, $2, $3, $4, 1, true, NOW(), NOW(), NOW())",
    )
    .bind(config_id)
    .bind(user_id)
    .bind(&ctx._realm_id)
    .bind(&legacy_hash)
    .execute(&ctx._app_state.pool)
    .await
    .expect("seed legacy TOTP row");
    sqlx::query(
        "INSERT INTO user_totp_backup_codes (user_totp_config_id, code_hash, used, created_at)
         VALUES ($1, $2, false, NOW())",
    )
    .bind(config_id)
    .bind(&backup_hash)
    .execute(&ctx._app_state.pool)
    .await
    .expect("seed backup code");

    let login_body = password_login(ctx, email, password, "3.3.3.3").await;
    assert!(
        login_body["requiresTotp"].as_bool().unwrap_or(false),
        "TOTP-enabled user must land in the second-factor challenge"
    );
    let temp_token = login_body["tempToken"]
        .as_str()
        .expect("tempToken")
        .to_string();

    // [Stage b] TOTP code path fails CLOSED: 500 generic body, no session, and
    // no internal cause ("decrypt") leaking into the response.
    let (status, body) = verify_totp_login_raw(
        ctx,
        &temp_token,
        Some(&generate_totp_code(&legacy_secret)),
        None,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::INTERNAL_SERVER_ERROR,
        "code path must 500"
    );
    assert_eq!(
        body["message"].as_str(),
        Some("Internal server error"),
        "body must be the generic internal error"
    );
    assert!(
        !body.to_string().to_lowercase().contains("decrypt"),
        "no internal cause may leak"
    );
    assert!(
        body["accessToken"].as_str().is_none(),
        "no session may be issued on the failed code path"
    );

    // [Stage c] SAME temp token, backup code: 200 + session — the documented
    // recovery entry that must survive the cutover (bcrypt path never decrypts).
    let (status, body) = verify_totp_login_raw(ctx, &temp_token, None, Some(backup_code)).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "backup code must still complete login"
    );
    let session_token = body["accessToken"]
        .as_str()
        .expect("backup-code login issues a session")
        .to_string();

    // [Stage d] documented self-service recovery: password reauth → disable →
    // enable. The rewritten row must open under the active DEK, and a fresh
    // code login must succeed.
    let disable_reauth =
        obtain_reauth_token(ctx, &session_token, "remove_authenticator", password).await;
    let app = ctx.create_unified_test_router();
    let disable_request = Request::builder()
        .method("DELETE")
        .uri("/api/user/totp")
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {}", session_token))
        .body(Body::from(
            json!({ "reauth_token": disable_reauth }).to_string(),
        ))
        .unwrap();
    let disable_response = app.oneshot(disable_request).await.unwrap();
    assert_eq!(
        disable_response.status(),
        StatusCode::OK,
        "disable must work after password reauth"
    );

    let (new_secret, _new_backups) = enable_totp_for_session(ctx, &session_token, password).await;

    let recovered_hash: (String,) = sqlx::query_as(
        "SELECT secret_hash FROM user_totp_config WHERE user_id = $1 AND enabled = true",
    )
    .bind(user_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .expect("re-enabled row exists");
    assert_ne!(recovered_hash.0, legacy_hash, "row was rewritten");
    let decrypted = UserTotpService::decrypt_secret(&recovered_hash.0, &active_dek.key)
        .expect("re-enabled row must decrypt under the active DEK");
    assert_eq!(decrypted, new_secret);

    let recovery_login_body = password_login(ctx, email, password, "3.3.3.3").await;
    assert!(
        recovery_login_body["requiresTotp"]
            .as_bool()
            .unwrap_or(false),
        "TOTP-enabled user must land in the second-factor challenge"
    );
    let recovery_temp = recovery_login_body["tempToken"]
        .as_str()
        .expect("tempToken")
        .to_string();
    let (status, body) = verify_totp_login_raw(
        ctx,
        &recovery_temp,
        Some(&generate_totp_code(&new_secret)),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "fresh code login must succeed");
    assert!(
        body["accessToken"].as_str().is_some(),
        "recovery end state issues a session"
    );

    sqlx::query("DELETE FROM account WHERE email = $1")
        .bind(email)
        .execute(&ctx._app_state.pool)
        .await
        .unwrap();
}
