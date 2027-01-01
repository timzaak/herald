// JWKS is injected by overriding `state.google_jwks_url` on a private
// `AppState` copy — no env var involved, so scenarios are safe under
// parallel nextest runs.

#![allow(dead_code)]

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use rsa::{
    PrivateKey, PublicKey,
    pkcs8::{EncodePrivateKey, LineEnding},
    traits::PublicKeyParts,
};
use serde::Serialize;
use std::sync::OnceLock;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path},
};

/// RSA-2048 keypair + its JWK public components (base64url `n` / `e`).
pub struct TestRsaKeypair {
    pub private_key_pem: String,
    pub n_b64: String,
    pub e_b64: String,
}

impl TestRsaKeypair {
    fn from_generated() -> Self {
        use getrandom::SysRng;
        let mut rng = SysRng;
        let priv_key =
            PrivateKey::new(&mut rng, 2048).expect("failed to generate 2048-bit RSA key");
        Self::from_private_key(priv_key)
    }

    fn from_private_key(priv_key: PrivateKey) -> Self {
        let pub_key = PublicKey::from(&priv_key);
        // JWK minimal-octets encoding (RFC 7518): trimmed big-endian, not the
        // limb-size-padded plain `to_bytes`.
        let n_b64 = URL_SAFE_NO_PAD.encode(pub_key.n().to_be_bytes_trimmed_vartime());
        let e_b64 = URL_SAFE_NO_PAD.encode(pub_key.e().to_be_bytes_trimmed_vartime());
        let private_key_pem = priv_key
            .to_pkcs8_pem(LineEnding::LF)
            .expect("failed to encode RSA private key as PKCS#8 PEM")
            .to_string();
        Self {
            private_key_pem,
            n_b64,
            e_b64,
        }
    }
}

static DEFAULT_KEYPAIR: OnceLock<TestRsaKeypair> = OnceLock::new();
static WRONG_KEYPAIR: OnceLock<TestRsaKeypair> = OnceLock::new();

/// All "valid" test ID Tokens are signed with this key; the wiremock JWKS
/// serves its public components under the test `kid`.
pub fn default_keypair() -> &'static TestRsaKeypair {
    DEFAULT_KEYPAIR.get_or_init(TestRsaKeypair::from_generated)
}

/// Signs tokens whose signature must NOT validate against the default JWKS.
pub fn wrong_keypair() -> &'static TestRsaKeypair {
    WRONG_KEYPAIR.get_or_init(TestRsaKeypair::from_generated)
}

/// JSON-friendly `email_verified` claim: Google accepts bool or string.
#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
pub enum EmailVerifiedValue {
    Bool(bool),
    Str(String),
}

/// Mint options; the struct doubles as the JWT claims payload (field names
/// match the OIDC claim names), so signing inputs are `#[serde(skip)]`.
#[derive(Serialize)]
pub struct MintIdTokenOpts<'a> {
    pub sub: String,
    pub aud: String,
    pub iss: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nonce: Option<String>,
    pub exp: u64,
    pub iat: u64,
    pub email: String,
    /// `Bool(false)` or `Str("false")` exercises the unverified-email 401 branch.
    pub email_verified: EmailVerifiedValue,
    pub name: Option<String>,
    pub picture: Option<String>,
    /// Must match the `kid` the JWKS serves.
    #[serde(skip)]
    pub kid: &'a str,
    #[serde(skip)]
    pub override_private_key_pem: Option<String>,
}

impl<'a> Default for MintIdTokenOpts<'a> {
    fn default() -> Self {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        Self {
            sub: uuid::Uuid::now_v7().to_string(),
            aud: "google-test-client-id".to_string(),
            iss: "https://accounts.google.com".to_string(),
            nonce: Some("gis-attempt".into()),
            exp: now + 3600,
            iat: now,
            email: format!("ot-{}@test.com", uuid::Uuid::now_v7()),
            email_verified: EmailVerifiedValue::Bool(true),
            name: Some("One Tap Test User".to_string()),
            picture: Some("https://test.invalid/photo.png".to_string()),
            kid: test_kid(),
            override_private_key_pem: None,
        }
    }
}

pub fn test_kid() -> &'static str {
    "test-google-one-tap-kid"
}

/// `verify_google_id_token` GETs the *full* JWKS URL it is handed — always
/// pass [`full_jwks_url(base)`]; the bare base URL would hit `/` and 404.
pub const GOOGLE_JWKS_PATH: &str = "/oauth2/v3/certs";

pub fn full_jwks_url(base_uri: &str) -> String {
    format!("{}{}", base_uri.trim_end_matches('/'), GOOGLE_JWKS_PATH)
}

pub fn mint_test_google_id_token(opts: &MintIdTokenOpts<'_>) -> String {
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

    encode(&header, opts, &encoding_key).expect("failed to encode test Google ID Token")
}

/// A non-2xx `status` exercises the "JWKS unreachable → 503" branch.
pub async fn spawn_wiremock_jwks(kid: &str, n_b64: &str, e_b64: &str, status: u16) -> MockServer {
    let server = MockServer::start().await;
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
        .and(path("/oauth2/v3/certs"))
        .respond_with(response)
        .mount(&server)
        .await;
    server
}

pub async fn spawn_default_jwks() -> (MockServer, &'static str) {
    let kp = default_keypair();
    let server = spawn_wiremock_jwks(test_kid(), &kp.n_b64, &kp.e_b64, 200).await;
    (server, test_kid())
}
