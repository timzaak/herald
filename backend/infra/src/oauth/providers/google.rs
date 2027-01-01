use herald_domain::common::entities::app_errors::CoreError;
use herald_domain::oauth::{
    entities::ProviderType,
    http_client::{HttpClient, HttpClientRequestBuilder, HttpMethod},
    ports::OAuthProviderHandler,
    value_objects::{OAuthConfig, OAuthUserInfo},
};
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};
use oauth2::{
    AuthUrl, AuthorizationCode, ClientId, ClientSecret, RedirectUrl, Scope, TokenResponse,
    TokenUrl, basic::BasicClient,
};
use serde::Deserialize;

pub struct GoogleOAuthProvider;

impl GoogleOAuthProvider {
    const AUTH_URL: &'static str = "https://accounts.google.com/o/oauth2/v2/auth";
    const TOKEN_URL: &'static str = "https://oauth2.googleapis.com/token";
    const USER_INFO_URL: &'static str = "https://www.googleapis.com/oauth2/v2/userinfo";

    pub const GOOGLE_JWKS_URL: &'static str = "https://www.googleapis.com/oauth2/v3/certs";

    const ISSUERS: [&'static str; 2] = ["accounts.google.com", "https://accounts.google.com"];
}

#[derive(Debug, Deserialize)]
pub struct GoogleIdTokenClaims {
    pub sub: String,
    pub iss: String,
    pub aud: String,
    pub exp: u64,
    pub nonce: Option<String>,
    pub email: Option<String>,
    pub email_verified: Option<StringOrBool>,
    pub name: Option<String>,
    pub picture: Option<String>,
}

/// Tolerates Google's `email_verified` arriving as bool or string.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum StringOrBool {
    Bool(bool),
    Str(String),
}

#[derive(Debug, Deserialize)]
struct GoogleJwks {
    keys: Vec<GoogleJwk>,
}

#[derive(Debug, Deserialize)]
struct GoogleJwk {
    kid: String,
    n: String,
    e: String,
}

#[derive(Deserialize)]
struct GoogleUserInfo {
    id: String,
    email: String,
    verified_email: bool,
    picture: Option<String>,
    name: Option<String>,
}

impl OAuthProviderHandler for GoogleOAuthProvider {
    fn provider_type(&self) -> &'static str {
        "google"
    }

    fn display_name(&self) -> &'static str {
        "Google"
    }

    fn get_auth_url(&self, state: &str, config: &OAuthConfig) -> Result<String, CoreError> {
        let client = BasicClient::new(ClientId::new(config.client_id.clone()))
            .set_client_secret(ClientSecret::new(config.client_secret.clone()))
            .set_auth_uri(AuthUrl::new(Self::AUTH_URL.to_string())?)
            .set_token_uri(TokenUrl::new(Self::TOKEN_URL.to_string())?)
            .set_redirect_uri(RedirectUrl::new(config.redirect_uri.clone())?);

        // Realm-configured scopes; OIDC defaults if none (legacy data path).
        let scopes: Vec<Scope> = if config.scopes.is_empty() {
            vec![
                Scope::new("openid".to_string()),
                Scope::new("email".to_string()),
                Scope::new("profile".to_string()),
            ]
        } else {
            config
                .scopes
                .iter()
                .map(|s| Scope::new(s.clone()))
                .collect()
        };

        let (auth_url, _csrf_token) = client
            .authorize_url(|| oauth2::CsrfToken::new(state.to_string()))
            .add_scopes(scopes)
            .url();

        Ok(auth_url.to_string())
    }

    #[allow(clippy::manual_async_fn)]
    fn exchange_code_and_get_user<H>(
        &self,
        code: String,
        config: &OAuthConfig,
        http_client: &H,
    ) -> impl Future<Output = Result<OAuthUserInfo, CoreError>> + Send
    where
        H: HttpClient + Send + Sync,
    {
        async move {
            let client = BasicClient::new(ClientId::new(config.client_id.clone()))
                .set_client_secret(ClientSecret::new(config.client_secret.clone()))
                .set_auth_uri(AuthUrl::new(Self::AUTH_URL.to_string())?)
                .set_token_uri(TokenUrl::new(Self::TOKEN_URL.to_string())?)
                .set_redirect_uri(RedirectUrl::new(config.redirect_uri.clone())?);

            let oauth_http_client = oauth2::reqwest::ClientBuilder::new()
                .redirect(oauth2::reqwest::redirect::Policy::none())
                .build()
                .map_err(|e| {
                    CoreError::InternalServerError(format!(
                        "Failed to build OAuth HTTP client: {}",
                        e
                    ))
                })?;

            let token_result = client
                .exchange_code(AuthorizationCode::new(code))
                .request_async(&oauth_http_client)
                .await
                .map_err(|e| CoreError::BadRequest(format!("Token exchange failed: {}", e)))?;

            let access_token = token_result.access_token().secret();

            let response = http_client
                .request(
                    HttpClientRequestBuilder::new(Self::USER_INFO_URL, HttpMethod::Get)
                        .bearer_auth(access_token)
                        .build(),
                )
                .await?;

            if !response.is_success() {
                let status_code = response.status_code;
                let response_body = response.body_as_string().unwrap_or_default();
                return Err(CoreError::InternalServerError(format!(
                    "Failed to get user info from Google: status={}, body={}",
                    status_code, response_body
                )));
            }

            let response_body = response.body_as_string()?;
            let user_info: GoogleUserInfo = serde_json::from_str(&response_body).map_err(|e| {
                CoreError::InternalServerError(format!("Failed to parse user info: {}", e))
            })?;

            if !user_info.verified_email {
                return Err(CoreError::BadRequest("Email not verified".to_string()));
            }

            Ok(OAuthUserInfo {
                provider_type: ProviderType::Google,
                provider_user_id: user_info.id.clone(),
                email: user_info.email,
                verified: user_info.verified_email,
                avatar: user_info.picture,
                name: user_info.name,
                union_id: None, // Google doesn't provide UnionID
                open_id: Some(user_info.id),
            })
        }
    }
}

/// Verifies signature (JWKS), `aud` = client_id, `iss`, `exp`. The
/// `email_verified` judgement is left to the caller — no hardcoded
/// "reject unverified" policy. `jwks_url` injectable for tests.
pub async fn verify_google_id_token<H>(
    id_token: &str,
    client_id: &str,
    http_client: &H,
    jwks_url: &str,
) -> Result<GoogleIdTokenClaims, CoreError>
where
    H: HttpClient + Send + Sync,
{
    let header = decode_header(id_token)
        .map_err(|e| CoreError::BadRequest(format!("Invalid Google id_token header: {}", e)))?;

    let kid = header
        .kid
        .ok_or_else(|| CoreError::BadRequest("Google id_token missing kid".to_string()))?;

    let keys_response = http_client.get(jwks_url).await?;
    if !keys_response.is_success() {
        let status_code = keys_response.status_code;
        let response_body = keys_response.body_as_string().unwrap_or_default();
        return Err(CoreError::InternalServerError(format!(
            "Failed to get Google public keys: status={}, body={}",
            status_code, response_body
        )));
    }

    let keys_body = keys_response.body_as_string()?;
    let jwks: GoogleJwks = serde_json::from_str(&keys_body).map_err(|e| {
        CoreError::InternalServerError(format!("Failed to parse Google public keys: {}", e))
    })?;

    let jwk = jwks
        .keys
        .into_iter()
        .find(|key| key.kid == kid)
        .ok_or_else(|| CoreError::BadRequest("No matching Google public key".to_string()))?;

    let decoding_key = DecodingKey::from_rsa_components(&jwk.n, &jwk.e)
        .map_err(|e| CoreError::InternalServerError(format!("Invalid Google public key: {}", e)))?;

    let mut validation = Validation::new(Algorithm::RS256);
    validation.set_audience(&[client_id]);
    validation.set_issuer(&GoogleOAuthProvider::ISSUERS);

    let token_data = decode::<GoogleIdTokenClaims>(id_token, &decoding_key, &validation)
        .map_err(|e| CoreError::BadRequest(format!("Invalid Google id_token: {}", e)))?;

    Ok(token_data.claims)
}

#[cfg(test)]
mod tests {
    use super::*;
    use herald_domain::oauth::value_objects::OAuthConfig;

    fn make_config(scopes: Vec<String>) -> OAuthConfig {
        OAuthConfig {
            client_id: "test-client-id".to_string(),
            client_secret: "test-secret".to_string(),
            redirect_uri: "https://example.com/callback".to_string(),
            scopes,
        }
    }

    // Realm-configured scopes must reach the authorize URL, not a hardcoded constant.
    #[test]
    fn get_auth_url_honors_realm_configured_scopes() {
        let url = GoogleOAuthProvider
            .get_auth_url(
                "state-123",
                &make_config(vec!["openid".into(), "email".into()]),
            )
            .expect("auth url");

        assert!(url.contains("scope=openid+email"), "url was: {url}");
    }

    // No configured scopes (legacy data) → OIDC defaults, never an empty scope.
    #[test]
    fn get_auth_url_falls_back_to_oidc_defaults_when_scopes_empty() {
        let url = GoogleOAuthProvider
            .get_auth_url("state-123", &make_config(vec![]))
            .expect("auth url");

        assert!(url.contains("scope=openid"), "url was: {url}");
        assert!(url.contains("email"), "url was: {url}");
        assert!(url.contains("profile"), "url was: {url}");
    }
}
