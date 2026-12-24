//! RFC 7523 JWT bearer grant: self-sign an RS256 JWT (`iss = client_email`,
//! `aud = token_uri`), exchange it at Google's token endpoint for an access
//! token, and cache it until 60s before its `expires_in`.

use crate::error::IapError;
use chrono::{DateTime, Duration, Utc};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio::sync::Mutex;

pub const GOOGLE_TOKEN_URI: &str = "https://oauth2.googleapis.com/token";

/// Refresh the cached token when it would otherwise expire within this window.
const REFRESH_MARGIN_SECONDS: i64 = 60;

pub const PLAY_DEV_SCOPE: &str = "https://www.googleapis.com/auth/androidpublisher";

/// In-memory access-token cache; cloning is cheap (`Arc<Mutex<...>>`). The cache
/// is process-local — multiple processes per realm each call the token endpoint.
#[derive(Clone)]
pub struct GoogleServiceAccountAuth {
    client_email: String,
    private_key: Vec<u8>,
    token_uri: String,
    cached: Arc<Mutex<Option<CachedToken>>>,
}

#[derive(Clone)]
struct CachedToken {
    token: String,
    expires_at: DateTime<Utc>,
}

impl GoogleServiceAccountAuth {
    /// `private_key_pem` is the `private_key` field bytes from the
    /// service-account JSON (PEM-encoded RSA private key).
    pub fn new(client_email: String, private_key_pem: Vec<u8>) -> Self {
        Self::with_token_uri(client_email, private_key_pem, GOOGLE_TOKEN_URI.to_string())
    }

    /// Custom token URI (test mock).
    pub fn with_token_uri(
        client_email: String,
        private_key_pem: Vec<u8>,
        token_uri: String,
    ) -> Self {
        Self {
            client_email,
            private_key: private_key_pem,
            token_uri,
            cached: Arc::new(Mutex::new(None)),
        }
    }

    /// `http` is passed in (not stored) so callers share the connection pool.
    pub async fn access_token(
        &self,
        http: &reqwest::Client,
        scope: &str,
    ) -> Result<String, IapError> {
        {
            let cache = self.cached.lock().await;
            if let Some(token) = cache.as_ref()
                // An overflowed margin reads as "not fresh" — the safe direction.
        && Utc::now()
            .checked_add_signed(Duration::seconds(REFRESH_MARGIN_SECONDS))
            .is_none_or(|margin| token.expires_at > margin)
            {
                return Ok(token.token.clone());
            }
        }

        let jwt = self.sign_grant_jwt(scope)?;
        let token = self.exchange_grant(http, &jwt).await?;

        let mut cache = self.cached.lock().await;
        *cache = Some(CachedToken {
            token: token.access_token.clone(),
            expires_at: Utc::now()
                .checked_add_signed(Duration::seconds(token.expires_in as i64))
                .expect("token TTL fits the DateTime range"),
        });
        Ok(token.access_token)
    }

    /// Separate method so tests can assert the grant claims without the HTTP exchange.
    fn sign_grant_jwt(&self, scope: &str) -> Result<String, IapError> {
        let now = Utc::now();
        let claims = ServiceAccountClaims {
            iss: self.client_email.clone(),
            scope: scope.to_string(),
            aud: self.token_uri.clone(),
            iat: now.timestamp(),
            exp: now
                .checked_add_signed(Duration::seconds(3600))
                .expect("now + 1h fits the DateTime range")
                .timestamp(),
        };
        let header = Header::new(Algorithm::RS256);
        // No `kid`: Google identifies service-account JWT keys by `iss`.
        let encoding_key = EncodingKey::from_rsa_pem(&self.private_key).map_err(|e| {
            IapError::ServiceAccountAuth(format!("invalid RSA private key PEM: {e}"))
        })?;
        encode(&header, &claims, &encoding_key).map_err(|e| {
            IapError::ServiceAccountAuth(format!("failed to sign service-account JWT: {e}"))
        })
    }

    async fn exchange_grant(
        &self,
        http: &reqwest::Client,
        jwt: &str,
    ) -> Result<TokenResponse, IapError> {
        let resp = http
            .post(&self.token_uri)
            .form(&[
                ("grant_type", "urn:ietf:params:oauth:grant-type:jwt-bearer"),
                ("assertion", jwt),
            ])
            .send()
            .await
            .map_err(IapError::Transport)?;

        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(IapError::ServiceAccountAuth(format!(
                "google token endpoint returned status={status} body={body}"
            )));
        }

        let token: TokenResponse = resp.json().await.map_err(IapError::Transport)?;
        Ok(token)
    }
}

/// Claims for the service-account JWT bearer grant (RFC 7523 §2.1).
#[derive(Debug, Serialize)]
struct ServiceAccountClaims {
    iss: String,
    scope: String,
    aud: String,
    iat: i64,
    exp: i64,
}

/// Google OAuth token endpoint response.
#[derive(Debug, Deserialize)]
struct TokenResponse {
    access_token: String,
    expires_in: i64,
}

#[cfg(test)]
mod tests {
    //! Covers grant claims correctness, token caching / expiry refresh, and
    //! error status mapping. RSA keys are generated at runtime (dev-only `rsa`
    //! dep) instead of shipping a static PEM fixture.

    use super::*;
    use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode};
    use rand::rngs::OsRng;
    use rsa::pkcs1::EncodeRsaPrivateKey;
    use rsa::{RsaPrivateKey, pkcs1::LineEnding};
    use serde::Deserialize;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// Fresh 2048-bit RSA keypair as PKCS#1 PEM (slow, ~tens of ms, avoids a static fixture).
    fn fresh_rsa_pem() -> Vec<u8> {
        let mut rng = OsRng;
        let key = RsaPrivateKey::new(&mut rng, 2048).expect("generate RSA keypair");
        key.to_pkcs1_pem(LineEnding::LF)
            .expect("encode PKCS#1 PEM")
            .as_bytes()
            .to_vec()
    }

    #[derive(Debug, Deserialize, PartialEq)]
    struct GrantClaims {
        iss: String,
        aud: String,
        scope: String,
        iat: i64,
        exp: i64,
    }

    fn http_client() -> reqwest::Client {
        reqwest::Client::builder()
            .no_proxy()
            .build()
            .expect("test http client")
    }

    /// Decodes the assertion JWT from the recorded token request; the signature
    /// verifies via public components derived from `signing_pem` (`from_rsa_pem`
    /// only accepts public key PEMs).
    async fn capture_assertion_claims(server: &MockServer, signing_pem: &[u8]) -> GrantClaims {
        use base64::Engine;
        use rsa::pkcs1::DecodeRsaPrivateKey;
        use rsa::traits::PublicKeyParts;

        let requests = server
            .received_requests()
            .await
            .expect("request recording enabled");
        let token_req = requests
            .iter()
            .find(|r| r.url.path() == "/token")
            .expect("at least one token request recorded");
        let form: std::collections::HashMap<String, String> =
            url::form_urlencoded::parse(&token_req.body)
                .into_owned()
                .collect();
        let assertion = form
            .get("assertion")
            .expect("assertion form field present")
            .clone();
        let grant_type = form.get("grant_type").map(String::as_str).unwrap_or("");
        assert_eq!(
            grant_type, "urn:ietf:params:oauth:grant-type:jwt-bearer",
            "grant_type form field"
        );

        let private_key =
            rsa::RsaPrivateKey::from_pkcs1_pem(std::str::from_utf8(signing_pem).unwrap())
                .expect("parse signing private key PEM");
        // jsonwebtoken 9.3 `from_rsa_components` takes base64url strings of
        // the modulus / exponent.
        let n_b64 =
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(private_key.n().to_bytes_be());
        let e_b64 =
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(private_key.e().to_bytes_be());
        let decoding_key = DecodingKey::from_rsa_components(&n_b64, &e_b64)
            .expect("build RSA decoding key from public components");
        // aud/exp are asserted directly below, so disable jsonwebtoken's aud validation.
        let mut validation = Validation::new(Algorithm::RS256);
        validation.validate_aud = false;
        let token_data = decode::<GrantClaims>(&assertion, &decoding_key, &validation)
            .expect("decode + verify assertion JWT");
        token_data.claims
    }

    #[tokio::test]
    async fn jwt_grant_carries_correct_claims_and_exchanges_for_access_token() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token": "ya29.test-token",
                "expires_in": 3600,
                "token_type": "Bearer",
            })))
            .mount(&server)
            .await;

        let pem = fresh_rsa_pem();
        let auth = GoogleServiceAccountAuth::with_token_uri(
            "svc-account@herald-test.iam.gserviceaccount.com".to_string(),
            pem.clone(),
            format!("{}/token", server.uri()),
        );

        let token = auth
            .access_token(&http_client(), PLAY_DEV_SCOPE)
            .await
            .expect("access token");
        assert_eq!(token, "ya29.test-token");

        let claims = capture_assertion_claims(&server, &pem).await;
        assert_eq!(
            claims.iss, "svc-account@herald-test.iam.gserviceaccount.com",
            "iss must be the service account email"
        );
        assert_eq!(
            claims.aud,
            format!("{}/token", server.uri()),
            "aud must be the token endpoint"
        );
        assert_eq!(
            claims.scope, PLAY_DEV_SCOPE,
            "scope must be requested scope"
        );
        assert!(
            claims.exp > claims.iat,
            "exp must be after iat (typically iat + 3600s)"
        );
        assert!(
            claims.exp - claims.iat >= 3500 && claims.exp - claims.iat <= 3600,
            "exp-iat should be ~3600s (1h), got {}",
            claims.exp - claims.iat
        );
    }

    #[tokio::test]
    async fn access_token_cache_reuses_token_within_expiry_window() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token": "ya29.cached",
                "expires_in": 3600,
                "token_type": "Bearer",
            })))
            .expect(1)
            .mount(&server)
            .await;

        let auth = GoogleServiceAccountAuth::with_token_uri(
            "svc@herald-test.iam.gserviceaccount.com".to_string(),
            fresh_rsa_pem(),
            format!("{}/token", server.uri()),
        );

        let http = http_client();
        let first = auth
            .access_token(&http, PLAY_DEV_SCOPE)
            .await
            .expect("first access token");
        let second = auth
            .access_token(&http, PLAY_DEV_SCOPE)
            .await
            .expect("cached access token");

        assert_eq!(first, "ya29.cached");
        assert_eq!(
            second, first,
            "second call within expiry must return the cached token"
        );
    }

    #[tokio::test]
    async fn access_token_cache_refreshes_after_expiry() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token": "ya29.first",
                "expires_in": 1,
                "token_type": "Bearer",
            })))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token": "ya29.refreshed",
                "expires_in": 3600,
                "token_type": "Bearer",
            })))
            .mount(&server)
            .await;

        let auth = GoogleServiceAccountAuth::with_token_uri(
            "svc@herald-test.iam.gserviceaccount.com".to_string(),
            fresh_rsa_pem(),
            format!("{}/token", server.uri()),
        );

        let http = http_client();
        let first = auth
            .access_token(&http, PLAY_DEV_SCOPE)
            .await
            .expect("first token");
        tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
        let second = auth
            .access_token(&http, PLAY_DEV_SCOPE)
            .await
            .expect("refreshed token");

        assert_eq!(first, "ya29.first");
        assert_eq!(
            second, "ya29.refreshed",
            "after expiry the access token must be refreshed from the endpoint"
        );
    }

    #[tokio::test]
    async fn token_endpoint_error_surfaces_as_service_account_auth_error() {
        let server = MockServer::start().await;

        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(ResponseTemplate::new(400).set_body_json(serde_json::json!({
                "error": "invalid_grant",
                "error_description": "Invalid JWT signature.",
            })))
            .mount(&server)
            .await;

        let auth = GoogleServiceAccountAuth::with_token_uri(
            "svc@herald-test.iam.gserviceaccount.com".to_string(),
            fresh_rsa_pem(),
            format!("{}/token", server.uri()),
        );

        let result = auth.access_token(&http_client(), PLAY_DEV_SCOPE).await;
        assert!(
            matches!(result, Err(IapError::ServiceAccountAuth(ref msg))
                if msg.contains("status=400") && msg.contains("invalid_grant")),
            "token endpoint error must surface as ServiceAccountAuth carrying status, got {result:?}"
        );
    }
}
