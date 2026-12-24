// JWKS is injected by overriding `state.apple_jwks_url` on a private
// `AppState` copy — no env var involved, so scenarios are safe under
// parallel nextest runs.

#![allow(dead_code)]

use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use serde::Serialize;

// Keypair fixtures are provider-agnostic and live in `google_one_tap_helpers`.
pub use crate::tests::helpers::google_one_tap_helpers::{default_keypair, wrong_keypair};

/// `verify_apple_id_token` GETs the *full* JWKS URL it is handed — always pass
/// [`full_apple_jwks_url(base)`]; the bare base URL would hit `/` and 404.
pub const APPLE_JWKS_PATH: &str = "/auth/keys";

pub fn test_kid() -> &'static str {
    "test-apple-native-kid"
}

pub fn full_apple_jwks_url(base_uri: &str) -> String {
    format!("{}{}", base_uri.trim_end_matches('/'), APPLE_JWKS_PATH)
}

/// Mint options; the struct doubles as the JWT claims payload (field names
/// match Apple's claim names), so signing inputs are `#[serde(skip)]`.
#[derive(Serialize)]
pub struct MintAppleIdTokenOpts<'a> {
    pub sub: String,
    pub aud: String,
    pub iss: String,
    pub exp: u64,
    pub iat: u64,
    /// `None` omits the claim (Apple omits email after first authorization).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    /// Apple serializes this as the string "true"/"false", never a bool.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email_verified: Option<String>,
    /// Must match the `kid` the JWKS serves.
    #[serde(skip)]
    pub kid: &'a str,
    #[serde(skip)]
    pub override_private_key_pem: Option<String>,
}

impl<'a> Default for MintAppleIdTokenOpts<'a> {
    fn default() -> Self {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        Self {
            sub: uuid::Uuid::now_v7().to_string(),
            aud: "apple-test-client-id".to_string(),
            iss: "https://appleid.apple.com".to_string(),
            exp: now + 3600,
            iat: now,
            email: Some(format!("apple-{}@test.com", uuid::Uuid::now_v7())),
            email_verified: Some("true".to_string()),
            kid: test_kid(),
            override_private_key_pem: None,
        }
    }
}

pub fn mint_test_apple_id_token(opts: &MintAppleIdTokenOpts<'_>) -> String {
    let pem = opts
        .override_private_key_pem
        .as_deref()
        .unwrap_or(&default_keypair().private_key_pem);
    let encoding_key = EncodingKey::from_rsa_pem(pem.as_bytes())
        .expect("failed to build RSA EncodingKey from test PEM");

    let header = Header {
        typ: Some("JWT".to_string()),
        alg: Algorithm::RS256,
        kid: Some(opts.kid.to_string()),
        ..Default::default()
    };

    encode(&header, opts, &encoding_key).expect("failed to encode test Apple identity token")
}

/// A non-2xx `status` exercises the "JWKS unreachable → 503" branch.
pub async fn spawn_apple_wiremock_jwks(
    kid: &str,
    n_b64: &str,
    e_b64: &str,
    status: u16,
) -> wiremock::MockServer {
    use wiremock::{
        Mock, ResponseTemplate,
        matchers::{method, path},
    };

    let server = wiremock::MockServer::start().await;
    let body = serde_json::json!({
        "keys": [
            {
                "kid": kid,
                "kty": "RSA",
                "alg": "RS256",
                "use": "sig",
                "n": n_b64,
                "e": e_b64,
            }
        ]
    });
    let response = if (200..300).contains(&status) {
        ResponseTemplate::new(status).set_body_json(body)
    } else {
        ResponseTemplate::new(status).set_body_string("upstream jwks unavailable")
    };
    Mock::given(method("GET"))
        .and(path(APPLE_JWKS_PATH))
        .respond_with(response)
        .mount(&server)
        .await;
    server
}

pub async fn spawn_apple_default_jwks() -> (wiremock::MockServer, &'static str) {
    let kp = default_keypair();
    let server = spawn_apple_wiremock_jwks(test_kid(), &kp.n_b64, &kp.e_b64, 200).await;
    (server, test_kid())
}
