// Email OTP Test Helpers
//
// Test-only utilities for the email-OTP login scenarios
// (`email_otp_send_verify_scenarios.rs`). The production OTP code is stored in
// Redis only as its sha256 digest (see `herald_api_base` `hash_otp_code`); the
// raw code is mirrored under the non-production debug companion key
// (`{code_key}:debug`) that production never writes. These helpers inject a
// *known* code into the exact Redis keys the production `verify` handler
// reads, using the same key derivations
// (`emailotp:{realm_id}:{sha256(normalize_email(email))}` for the code and
// `emailotp:attempts:{realm_id}:{digest}` for the INCR attempt counter) and
// the same `StoredOtp` JSON shape (`code` = digest / `max_attempts` /
// `expires_at_ms`).
//
// These helpers MUST stay mechanically in sync with
// `backend/api-auth/src/email_otp.rs` (`otp_cache_key`,
// `otp_attempts_cache_key`, `StoredOtp`, and the `OTP_*` constants). They do
// NOT modify production code.

#![allow(dead_code)]

use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use herald_api_base::application::http::auth::util::{
    email_code_debug_key, hash_otp_code, otp_debug_key,
};
use sha2::{Digest, Sha256};

/// Matches the production `normalize_email` derivation exactly.
fn normalize_email(email: &str) -> String {
    email.trim().to_ascii_lowercase()
}

/// Reproduce `email_otp::otp_cache_key`:
/// `emailotp:{realm_id}:{sha256(normalize_email(email))}` (hex digest).
pub fn otp_cache_key(realm_id: &str, email: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(normalize_email(email).as_bytes());
    let digest = hex::encode(hasher.finalize());
    format!("emailotp:{realm_id}:{digest}")
}

/// Reproduce `email_otp::otp_attempts_cache_key`:
/// `emailotp:attempts:{realm_id}:{digest}` (plain INCR counter).
pub fn otp_attempts_cache_key(realm_id: &str, email: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(normalize_email(email).as_bytes());
    let digest = hex::encode(hasher.finalize());
    format!("emailotp:attempts:{realm_id}:{digest}")
}

/// Field names must match the production `StoredOtp`; `code` is the sha256
/// digest (the verify path compares digests).
#[derive(serde::Serialize, serde::Deserialize)]
struct StoredOtp {
    code: String,
    max_attempts: i64,
    expires_at_ms: Option<u64>,
}

fn now_epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// Writes the exact key + JSON shape the production `send` handler writes.
/// `attempts` seeds the separate INCR counter key (0 leaves no counter,
/// matching a fresh send); an "expired" key test passes a tiny TTL and sleeps.
pub async fn inject_otp_code(
    ctx: &TestContext,
    realm_id: &str,
    email: &str,
    code: &str,
    attempts: i64,
    max_attempts: i64,
    ttl_secs: u64,
) {
    let stored = StoredOtp {
        code: hash_otp_code(code),
        max_attempts,
        expires_at_ms: Some(now_epoch_ms() + ttl_secs * 1000),
    };
    let stored_json = serde_json::to_string(&stored).expect("failed to serialize StoredOtp");
    let key = otp_cache_key(realm_id, email);
    let attempts_key = otp_attempts_cache_key(realm_id, email);

    let conn = &ctx._app_state.cache;
    conn.set_ex(&key, stored_json.into_bytes(), ttl_secs)
        .await
        .expect("failed to inject OTP code into Redis");
    if attempts > 0 {
        conn.set_ex(&attempts_key, attempts.to_string().into_bytes(), ttl_secs)
            .await
            .expect("failed to seed OTP attempt counter");
    } else {
        // Fresh code → fresh counter (production send deletes leftovers).
        conn.del(&attempts_key)
            .await
            .expect("failed to reset OTP attempt counter");
    }
}

/// `None` = no failed verify yet, or the code was consumed (deletes the counter).
pub async fn read_otp_attempts(ctx: &TestContext, realm_id: &str, email: &str) -> Option<i64> {
    let key = otp_attempts_cache_key(realm_id, email);
    let conn = &ctx._app_state.cache;
    conn.get(&key)
        .await
        .expect("failed to read OTP counter")
        .and_then(|v| v.parse().ok())
}

/// Absence-proofs of "no code was issued" must assert on this key, not the
/// counter (a successful send leaves the code key present).
pub async fn read_otp_code(ctx: &TestContext, realm_id: &str, email: &str) -> Option<String> {
    let key = otp_cache_key(realm_id, email);
    let conn = &ctx._app_state.cache;
    conn.get(&key).await.expect("failed to read OTP code key")
}

pub async fn delete_otp_code(ctx: &TestContext, realm_id: &str, email: &str) {
    let key = otp_cache_key(realm_id, email);
    let conn = &ctx._app_state.cache;
    conn.del(&key).await.expect("failed to delete OTP key");
}

// The debug-echo derivation is imported from production so it cannot drift;
// the DB row stores only the sha256 digest, so suites needing the raw code
// read the non-production debug echo instead.

pub async fn read_email_code_debug_echo(
    app_state: &std::sync::Arc<herald_api_base::application::http::state::AppState>,
    realm_id: &str,
    code_type: &str,
    email: &str,
) -> Option<String> {
    let key = otp_debug_key(&email_code_debug_key(realm_id, code_type, email));
    let conn = &app_state.cache;
    conn.get(&key)
        .await
        .expect("failed to read email code debug echo")
}

// The SMS channel fails loud when unconfigured (no email-style silent no-op),
// so send scenarios must seed channel rows pointing at a wiremock server.

/// Bare 11-digit national form (wrap with `+86` for E.164). The pid in the
/// bucket matters: nextest's per-process SEQ restarts at 0, so two parallel
/// tests could otherwise mint the same number and cross-talk in shared Redis.
pub fn unique_cn_phone(prefix: &str) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .subsec_nanos() as u64;
    let pid = std::process::id() as u64;
    let bucket = ((nanos / 10_000) ^ pid.wrapping_mul(7_919)) % 10_000;
    format!("{prefix}{:04}{:04}", bucket, n % 10_000)
}

fn sms_phone_digest(e164: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(e164.as_bytes());
    hex::encode(hasher.finalize())
}

/// Reproduce `sms_otp::login_otp_key`.
pub fn sms_otp_cache_key(realm_id: &str, client_id: &str, e164: &str) -> String {
    format!(
        "smsotp:login:{}:{}:{}",
        realm_id,
        client_id,
        sms_phone_digest(e164)
    )
}

/// Reproduce `sms_otp::login_attempts_key`.
pub fn sms_otp_attempts_key(realm_id: &str, client_id: &str, e164: &str) -> String {
    format!(
        "smsotp:login:attempts:{}:{}:{}",
        realm_id,
        client_id,
        sms_phone_digest(e164)
    )
}

/// Reproduce `user_phone::bind_otp_key`.
pub fn sms_bind_otp_key(
    realm_id: &str,
    client_id: &str,
    user_id: uuid::Uuid,
    e164: &str,
) -> String {
    format!(
        "smsotp:bind:{}:{}:{}:{}",
        realm_id,
        client_id,
        user_id,
        sms_phone_digest(e164)
    )
}

/// Reproduce `user_phone::bind_attempts_key`.
pub fn sms_bind_attempts_key(
    realm_id: &str,
    client_id: &str,
    user_id: uuid::Uuid,
    e164: &str,
) -> String {
    format!(
        "smsotp:bind:attempts:{}:{}:{}:{}",
        realm_id,
        client_id,
        user_id,
        sms_phone_digest(e164)
    )
}

/// Reproduce `phone::pending_key` (admin rebind pending record).
pub fn sms_admin_rebind_key(realm_id: &str, user_id: uuid::Uuid) -> String {
    format!("smsotp:adminrebind:{realm_id}:{user_id}")
}

/// Raw code from the debug companion key (`{pending_key}:debug`); the stored
/// record carries only the digest.
pub async fn read_sms_admin_rebind_code(
    ctx: &TestContext,
    realm_id: &str,
    user_id: uuid::Uuid,
) -> Option<String> {
    let conn = &ctx._app_state.cache;
    conn.get(&otp_debug_key(&sms_admin_rebind_key(realm_id, user_id)))
        .await
        .expect("failed to read admin rebind debug code")
}

/// Raw login OTP code from the non-production debug companion key.
pub async fn read_sms_login_debug_code(
    ctx: &TestContext,
    realm_id: &str,
    client_id: &str,
    e164: &str,
) -> Option<String> {
    let conn = &ctx._app_state.cache;
    conn.get(&otp_debug_key(&sms_otp_cache_key(
        realm_id, client_id, e164,
    )))
    .await
    .expect("failed to read login OTP debug code")
}

/// Raw bind OTP code from the non-production debug companion key.
pub async fn read_sms_bind_debug_code(
    ctx: &TestContext,
    realm_id: &str,
    client_id: &str,
    user_id: uuid::Uuid,
    e164: &str,
) -> Option<String> {
    let conn = &ctx._app_state.cache;
    conn.get(&otp_debug_key(&sms_bind_otp_key(
        realm_id, client_id, user_id, e164,
    )))
    .await
    .expect("failed to read bind OTP debug code")
}

/// Inject a known SMS login-OTP code scoped to `(realm_id, client_id, user_id, phone_version)`.
pub async fn inject_sms_otp_code(
    ctx: &TestContext,
    realm_id: &str,
    client_id: &str,
    e164: &str,
    code: &str,
    attempts: i64,
    max_attempts: i64,
    ttl_secs: u64,
) {
    let (user_id, phone_version): (uuid::Uuid, i64) =
        sqlx::query_as("SELECT id, phone_version FROM account WHERE realm_id = $1 AND phone = $2")
            .bind(realm_id)
            .bind(e164)
            .fetch_one(&ctx._app_state.pool)
            .await
            .expect("inject_sms_otp_code requires an account bound to the phone");
    inject_scoped_sms_code_at_key(
        ctx,
        &sms_otp_cache_key(realm_id, client_id, e164),
        &sms_otp_attempts_key(realm_id, client_id, e164),
        herald_api_base::application::http::auth::util::ScopedSmsOtp {
            code: hash_otp_code(code),
            realm_id: realm_id.to_string(),
            client_id: client_id.to_string(),
            user_id,
            phone_e164: e164.to_string(),
            purpose: herald_api_base::application::http::auth::util::SmsOtpPurpose::Login,
            phone_version,
            max_attempts,
            expires_at_ms: now_epoch_ms() + ttl_secs * 1000,
        },
        attempts,
        ttl_secs,
    )
    .await;
}

pub async fn inject_sms_bind_code(
    ctx: &TestContext,
    realm_id: &str,
    client_id: &str,
    user_id: uuid::Uuid,
    e164: &str,
    code: &str,
    attempts: i64,
    max_attempts: i64,
    ttl_secs: u64,
) {
    let phone_version: i64 =
        sqlx::query_scalar("SELECT phone_version FROM account WHERE realm_id = $1 AND id = $2")
            .bind(realm_id)
            .bind(user_id)
            .fetch_one(&ctx._app_state.pool)
            .await
            .expect("inject_sms_bind_code requires the target account");
    inject_scoped_sms_code_at_key(
        ctx,
        &sms_bind_otp_key(realm_id, client_id, user_id, e164),
        &sms_bind_attempts_key(realm_id, client_id, user_id, e164),
        herald_api_base::application::http::auth::util::ScopedSmsOtp {
            code: hash_otp_code(code),
            realm_id: realm_id.to_string(),
            client_id: client_id.to_string(),
            user_id,
            phone_e164: e164.to_string(),
            purpose: herald_api_base::application::http::auth::util::SmsOtpPurpose::Bind,
            phone_version,
            max_attempts,
            expires_at_ms: now_epoch_ms() + ttl_secs * 1000,
        },
        attempts,
        ttl_secs,
    )
    .await;
}

async fn inject_scoped_sms_code_at_key(
    ctx: &TestContext,
    key: &str,
    attempts_key: &str,
    stored: herald_api_base::application::http::auth::util::ScopedSmsOtp,
    attempts: i64,
    ttl_secs: u64,
) {
    let stored_json = serde_json::to_string(&stored).expect("failed to serialize ScopedSmsOtp");
    let conn = &ctx._app_state.cache;
    conn.set_ex(key, stored_json.into_bytes(), ttl_secs)
        .await
        .expect("failed to inject SMS OTP code");
    if attempts > 0 {
        conn.set_ex(attempts_key, attempts.to_string().into_bytes(), ttl_secs)
            .await
            .expect("failed to seed SMS attempt counter");
    } else {
        conn.del(attempts_key)
            .await
            .expect("failed to reset SMS attempt counter");
    }
}

/// The key for "no code was issued" absence proofs.
pub async fn read_sms_otp_code(
    ctx: &TestContext,
    realm_id: &str,
    client_id: &str,
    e164: &str,
) -> Option<String> {
    let conn = &ctx._app_state.cache;
    conn.get(&sms_otp_cache_key(realm_id, client_id, e164))
        .await
        .expect("failed to read SMS code key")
}

pub async fn read_sms_otp_attempts(
    ctx: &TestContext,
    realm_id: &str,
    client_id: &str,
    e164: &str,
) -> Option<i64> {
    let conn = &ctx._app_state.cache;
    conn.get(&sms_otp_attempts_key(realm_id, client_id, e164))
        .await
        .expect("failed to read SMS attempt counter")
        .and_then(|v| v.parse().ok())
}

pub async fn read_sms_admin_rebind(
    ctx: &TestContext,
    realm_id: &str,
    user_id: uuid::Uuid,
) -> Option<String> {
    let conn = &ctx._app_state.cache;
    conn.get(&sms_admin_rebind_key(realm_id, user_id))
        .await
        .expect("failed to read admin rebind pending record")
}

pub async fn seed_sms_channel_aliyun(pool: &sqlx::PgPool, realm_id: &str, base_url: &str) {
    let rows: [(&str, &str); 6] = [
        ("provider", "aliyun"),
        ("aliyun_access_key_id", "test-key-id"),
        ("aliyun_access_key_secret", "test-key-secret"),
        ("aliyun_sign_name", "TestSign"),
        ("aliyun_template_code", "SMS_000000001"),
        ("base_url", base_url),
    ];
    for (key, value) in rows {
        sqlx::query(
            "INSERT INTO realm_config (realm_id, config_type, config_key, config_value, is_secret, enabled, metadata, created_at, updated_at)
             VALUES ($1, 'sms', $2, $3, false, true, '{}'::jsonb, NOW(), NOW())
             ON CONFLICT (realm_id, config_type, config_key)
             DO UPDATE SET config_value = EXCLUDED.config_value, enabled = true, updated_at = NOW()",
        )
        .bind(realm_id)
        .bind(key)
        .bind(value)
        .execute(pool)
        .await
        .expect("failed to seed sms channel row");
    }
}

pub async fn seed_phone_login_config(pool: &sqlx::PgPool, realm_id: &str, enabled: bool) {
    sqlx::query(
        "INSERT INTO realm_config (realm_id, config_type, config_key, config_value, is_secret, enabled, metadata, created_at, updated_at)
         VALUES ($1, 'phone_login', 'settings', $2, false, true, '{}'::jsonb, NOW(), NOW())
         ON CONFLICT (realm_id, config_type, config_key)
         DO UPDATE SET config_value = EXCLUDED.config_value, enabled = true, updated_at = NOW()",
    )
    .bind(realm_id)
    .bind(format!(r#"{{"enabled":{enabled},"default_country_code":"CN"}}"#))
    .execute(pool)
    .await
    .expect("failed to seed phone_login config");
}

/// Mirrored from `security_constants`; drift breaks the scenario assertions.
pub const SMS_OTP_MAX_ATTEMPTS: i64 = 5;
pub const SMS_OTP_CODE_TTL_SECONDS: u64 = 300;

pub async fn start_aliyun_wiremock() -> wiremock::MockServer {
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"Code": "OK"})))
        .mount(&server)
        .await;
    server
}

pub async fn enable_phone_login(ctx: &TestContext) -> wiremock::MockServer {
    let server = start_aliyun_wiremock().await;
    seed_sms_channel_aliyun(&ctx._app_state.pool, &ctx._realm_id, &server.uri()).await;
    seed_phone_login_config(&ctx._app_state.pool, &ctx._realm_id, true).await;
    server
}
