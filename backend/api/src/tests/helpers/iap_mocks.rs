// Trust posture: the upstream verifier only accepts a fabricated JWS under
// `LocalTesting` (chain check skipped), while the HTTP handlers accept only
// `production` / `sandbox` realms — so these scenarios exercise rejection paths.

#![allow(dead_code)]
#![allow(clippy::let_underscore_future)]

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path},
};

/// Fabricated 3-segment JWS: decodes only under the upstream `LocalTesting`
/// environment (signature check skipped); rejected under Production/Sandbox.
pub fn make_apple_jws(payload_json: &Value) -> String {
    let header = json!({ "alg": "ES256", "typ": "JWS" });
    let header_b64 = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&header).unwrap());
    let payload_b64 = URL_SAFE_NO_PAD.encode(serde_json::to_vec(payload_json).unwrap());
    let signature_b64 = URL_SAFE_NO_PAD.encode(b"dummy-signature");
    format!("{header_b64}.{payload_b64}.{signature_b64}")
}

pub fn decode_jws_payload(jws: &str) -> Option<Value> {
    let segs: Vec<&str> = jws.split('.').collect();
    if segs.len() != 3 {
        return None;
    }
    let bytes = URL_SAFE_NO_PAD.decode(segs[1]).ok()?;
    serde_json::from_slice(&bytes).ok()
}

pub struct AppleJwsFixtures {
    /// Verifies only under `LocalTesting`; rejected under Production/Sandbox.
    pub valid_shape: String,
    /// Rejected under any environment that actually checks signatures.
    pub tampered_payload: String,
    /// Maps to the upstream `InvalidAppIdentifier` rejection.
    pub wrong_trust_anchor: String,
}

/// `data.bundleId` / `environment` populated so the verifier's
/// notification-level guards run.
pub fn make_apple_notification_body(
    bundle_id: &str,
    environment: &str,
    notification_type: &str,
    signed_transaction_info: &str,
) -> String {
    let payload = json!({
        "notificationType": notification_type,
        "notificationUUID": Uuid::new_v4().to_string(),
        "data": {
            "bundleId": bundle_id,
            "environment": environment,
            "signedTransactionInfo": signed_transaction_info,
        }
    });
    make_apple_jws(&payload)
}

/// Throwaway EC P-256 key: `AppleServerApiClient` builds its signing key via
/// `EncodingKey::from_ec_pem`, which panics on non-EC input, so a parseable
/// EC key is required even though the signature is never validated.
pub fn test_apple_ec_p8_pem() -> &'static str {
    "-----BEGIN PRIVATE KEY-----\nMIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQg4PTjHSmxKdgc/3qH\n7psmnyTFvqIUR5q1gzkik/bo2wmhRANCAAQ0R8pYA+QNS30MR4nyoYoBz5NbyJ66\nPUZLrrdOpD/fQtF7xNTQwXV0vpIJhpmfXcu+MnwKdgVcUTWlsXiallSu\n-----END PRIVATE KEY-----"
}

/// `environment` is written verbatim; the handler only accepts
/// `production` / `sandbox`. `app_apple_id: None` deliberately skips the row —
/// pass None freely for sandbox (the key is optional there), or to exercise the
/// production-without-app_apple_id fail-closed path.
pub async fn insert_apple_realm_config(
    pool: &PgPool,
    realm_id: &str,
    bundle_id: &str,
    issuer_id: &str,
    key_id: &str,
    private_key_p8: &str,
    environment: &str,
    app_apple_id: Option<i64>,
) {
    let mut rows: Vec<(&str, String, bool)> = vec![
        ("bundle_id", bundle_id.to_string(), false),
        ("issuer_id", issuer_id.to_string(), false),
        ("key_id", key_id.to_string(), false),
        ("private_key_p8", private_key_p8.to_string(), true),
        ("environment", environment.to_string(), false),
    ];
    if let Some(app_apple_id) = app_apple_id {
        rows.push(("app_apple_id", app_apple_id.to_string(), false));
    }
    for (key, value, is_secret) in rows {
        sqlx::query(
            "INSERT INTO realm_config (realm_id, config_type, config_key, config_value, is_secret, enabled, metadata)
             VALUES ($1, 'apple', $2, $3, $4, true, null)
             ON CONFLICT (realm_id, config_type, config_key)
             DO UPDATE SET config_value = EXCLUDED.config_value, is_secret = EXCLUDED.is_secret, enabled = true, updated_at = CURRENT_TIMESTAMP",
        )
        .bind(realm_id)
        .bind(key)
        .bind(value)
        .bind(is_secret)
        .execute(pool)
        .await
        .expect("Failed to upsert Apple realm_config row");
    }
}

/// `base_url` wires the per-realm Developer API + OAuth token-endpoint
/// override; `None` uses the production default endpoints.
pub async fn insert_google_realm_config(
    pool: &PgPool,
    realm_id: &str,
    package_name: &str,
    service_account_json: &str,
    base_url: Option<&str>,
) {
    let mut rows: Vec<(&str, String, bool)> = vec![
        ("package_name", package_name.to_string(), false),
        (
            "service_account_json",
            service_account_json.to_string(),
            true,
        ),
    ];
    if let Some(base) = base_url.filter(|b| !b.is_empty()) {
        rows.push(("base_url", base.to_string(), false));
    }
    for (key, value, is_secret) in rows {
        sqlx::query(
            "INSERT INTO realm_config (realm_id, config_type, config_key, config_value, is_secret, enabled, metadata)
             VALUES ($1, 'google', $2, $3, $4, true, null)
             ON CONFLICT (realm_id, config_type, config_key)
             DO UPDATE SET config_value = EXCLUDED.config_value, is_secret = EXCLUDED.is_secret, enabled = true, updated_at = CURRENT_TIMESTAMP",
        )
        .bind(realm_id)
        .bind(key)
        .bind(value)
        .bind(is_secret)
        .execute(pool)
        .await
        .expect("Failed to upsert Google realm_config row");
    }
}

/// Shape the production `load_google_credentials` parses.
pub fn build_service_account_json(client_email: &str, rsa_pem: &str) -> String {
    json!({
        "type": "service_account",
        "client_email": client_email,
        "private_key": rsa_pem,
        "token_uri": "https://oauth2.googleapis.com/token",
    })
    .to_string()
}

/// Wiremock stub for the 5 Play Developer API endpoints plus the OAuth
/// `/token` grant; mocks are mounted on demand by the caller.
pub struct GooglePlayMockServer {
    pub server: MockServer,
}

impl GooglePlayMockServer {
    pub async fn start() -> Self {
        Self {
            server: MockServer::start().await,
        }
    }

    pub fn base_url(&self) -> String {
        self.server.uri()
    }

    pub fn token_uri(&self) -> String {
        format!("{}/token", self.server.uri())
    }

    /// Must be mounted before any Developer API call (bearer-auth flow).
    pub async fn mount_token_stub(&self) {
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "ya29.test-token",
                "expires_in": 3600,
                "token_type": "Bearer",
            })))
            .mount(&self.server)
            .await;
    }

    pub async fn mount_subscription_get_success(
        &self,
        package_name: &str,
        token: &str,
        product_id: &str,
        obfuscated_account_id: &str,
    ) {
        // Expiry must stay in the future: production verification rejects
        // receipts whose expiryTime has already passed.
        let expiry_time = (chrono::Utc::now() + chrono::Duration::days(30))
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        Mock::given(method("GET"))
            .and(path(format!(
                "/{package_name}/purchases/subscriptionsv2/tokens/{token}"
            )))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "subscriptionState": "SUBSCRIPTION_STATE_ACTIVE",
                "acknowledgementState": "ACKNOWLEDGEMENT_STATE_ACKNOWLEDGED",
                "obfuscatedExternalAccountId": obfuscated_account_id,
                "lineItems": [{
                    "productId": product_id,
                    "state": "PURCHASED",
                    "expiryTime": expiry_time,
                    "autoRenewingPlan": { "autoRenewalEnabled": true },
                }],
            })))
            .mount(&self.server)
            .await;
    }

    /// Drives the receipt `verification_failed` (422) path.
    pub async fn mount_subscription_get_not_found(&self, package_name: &str, token: &str) {
        Mock::given(method("GET"))
            .and(path(format!(
                "/{package_name}/purchases/subscriptionsv2/tokens/{token}"
            )))
            .respond_with(ResponseTemplate::new(404).set_body_json(json!({
                "error": { "code": 404, "message": "No subscription was found for the token." }
            })))
            .mount(&self.server)
            .await;
    }

    pub async fn mount_subscription_acknowledge_success(&self, package_name: &str, token: &str) {
        Mock::given(method("POST"))
            .and(path(format!(
                "/{package_name}/purchases/subscriptions/tokens/{token}:acknowledge"
            )))
            .respond_with(ResponseTemplate::new(204))
            .mount(&self.server)
            .await;
    }

    pub async fn mount_subscription_acknowledge_failure(&self, package_name: &str, token: &str) {
        Mock::given(method("POST"))
            .and(path(format!(
                "/{package_name}/purchases/subscriptions/tokens/{token}:acknowledge"
            )))
            .respond_with(ResponseTemplate::new(500).set_body_string("backend unavailable"))
            .mount(&self.server)
            .await;
    }

    /// First acknowledge call fails 500; later calls fall through to any
    /// already-mounted success stub (wiremock drops an exhausted
    /// `up_to_n_times` mock from matching). Simulates a transient outage.
    pub async fn mount_subscription_acknowledge_failure_once(
        &self,
        package_name: &str,
        token: &str,
    ) {
        Mock::given(method("POST"))
            .and(path(format!(
                "/{package_name}/purchases/subscriptions/tokens/{token}:acknowledge"
            )))
            .respond_with(ResponseTemplate::new(500).set_body_string("backend unavailable"))
            .with_priority(1)
            .up_to_n_times(1)
            .mount(&self.server)
            .await;
    }

    /// `consumption_state` 0 == not yet consumed.
    pub async fn mount_product_get_success(
        &self,
        package_name: &str,
        product_id: &str,
        token: &str,
        obfuscated_account_id: &str,
    ) {
        self.mount_product_get(package_name, product_id, token, obfuscated_account_id, 0)
            .await;
    }

    /// Drives the dead-zone guard: with a prior Failed attempt the resubmit
    /// recovers; without one it must answer 422 already_consumed.
    pub async fn mount_product_get_already_consumed(
        &self,
        package_name: &str,
        product_id: &str,
        token: &str,
        obfuscated_account_id: &str,
    ) {
        self.mount_product_get(package_name, product_id, token, obfuscated_account_id, 1)
            .await;
    }

    async fn mount_product_get(
        &self,
        package_name: &str,
        product_id: &str,
        token: &str,
        obfuscated_account_id: &str,
        consumption_state: i32,
    ) {
        Mock::given(method("GET"))
            .and(path(format!(
                "/{package_name}/purchases/products/{product_id}/tokens/{token}"
            )))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "consumptionState": consumption_state,
                "acknowledgementState": 1,
                "productId": product_id,
                "purchaseState": 0,
                "obfuscatedExternalAccountId": obfuscated_account_id,
                "purchaseTimeMillis": "1700000000000",
            })))
            .mount(&self.server)
            .await;
    }

    pub async fn mount_product_consume_success(
        &self,
        package_name: &str,
        product_id: &str,
        token: &str,
    ) {
        Mock::given(method("POST"))
            .and(path(format!(
                "/{package_name}/purchases/products/{product_id}/tokens/{token}:consume"
            )))
            .respond_with(ResponseTemplate::new(204))
            .mount(&self.server)
            .await;
    }

    /// Selected by `google_ack_or_consume_in_tx` for `OneTime` mappings with
    /// no points (a non-consumable product that must NOT be consumed).
    pub async fn mount_product_acknowledge_success(
        &self,
        package_name: &str,
        product_id: &str,
        token: &str,
    ) {
        Mock::given(method("POST"))
            .and(path(format!(
                "/{package_name}/purchases/products/{product_id}/tokens/{token}:acknowledge"
            )))
            .respond_with(ResponseTemplate::new(204))
            .mount(&self.server)
            .await;
    }

    pub async fn reset(&self) {
        self.server.reset().await;
    }
}

pub fn fresh_rsa_pem() -> Vec<u8> {
    use getrandom::SysRng;
    use rsa::pkcs1::EncodeRsaPrivateKey;
    use rsa::{PrivateKey, pkcs1::LineEnding};
    let mut rng = SysRng;
    let key = PrivateKey::new(&mut rng, 2048).expect("generate RSA keypair");
    key.to_pkcs1_pem(LineEnding::LF)
        .expect("encode PKCS#1 PEM")
        .as_bytes()
        .to_vec()
}
