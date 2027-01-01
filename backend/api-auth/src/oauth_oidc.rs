// serde_json::Value indexing is panic-free (missing/wrong-type reads yield Null, mapped to
// absence paths); clippy cannot see that contract, so it is silenced file-wide.
// Slice/array/str indexing must still use .get()/.first().
#![allow(clippy::indexing_slicing)]

//! Scope semantics: presence detection of the literal `openid` token only; other scope
//! tokens pass through verbatim, never parsed, validated, or rejected.

/// Appends percent-encoded `code`/`state` query params; `state` is client-controlled, so raw
/// concatenation would let `&`/`#`/`%` rewrite the query. `iss` (RFC 9207) appended when seeded.
pub fn append_code_and_state(
    redirect_uri: &str,
    code: &str,
    state: &str,
    iss: Option<&str>,
) -> String {
    match url::Url::parse(redirect_uri) {
        Ok(mut url) => {
            url.query_pairs_mut()
                .append_pair("code", code)
                .append_pair("state", state);
            append_iss(&mut url, iss);
            url.into()
        }
        // redirect_uri validated at /authorize; keep legacy concatenation rather than failing login.
        Err(_) => format!("{redirect_uri}?code={code}&state={state}"),
    }
}

/// Error counterpart of [`append_code_and_state`]; same encoding rationale and RFC 9207 `iss` semantics.
pub fn append_error_and_state(
    redirect_uri: &str,
    error: &str,
    state: &str,
    iss: Option<&str>,
) -> String {
    match url::Url::parse(redirect_uri) {
        Ok(mut url) => {
            url.query_pairs_mut()
                .append_pair("error", error)
                .append_pair("state", state);
            append_iss(&mut url, iss);
            url.into()
        }
        // redirect_uri validated at /authorize; keep legacy concatenation on this defensive path.
        Err(_) => format!("{redirect_uri}?error={error}&state={state}"),
    }
}

/// RFC 9207 `iss`: append-or-omit (absence for pre-field states); single home of that semantics.
pub fn append_iss(url: &mut url::Url, iss: Option<&str>) {
    if let Some(iss) = iss {
        url.query_pairs_mut().append_pair("iss", iss);
    }
}

/// Reads the RFC 9207 issuer /authorize seeded into the state record; absence-tolerant.
pub fn state_iss(state_data: &serde_json::Value) -> Option<&str> {
    state_data.get("iss").and_then(serde_json::Value::as_str)
}

/// OIDC scope tokens are case-sensitive: `OPENID` or `openidprofile` do not count.
pub fn scope_requests_openid(scope: Option<&str>) -> bool {
    scope.is_some_and(|s| s.split_whitespace().any(|token| token == "openid"))
}

/// OIDC `phone` scope token detection (OIDC Core §5.4): exact case-sensitive token match.
pub fn scope_requests_phone(scope: Option<&str>) -> bool {
    scope.is_some_and(|s| s.split_whitespace().any(|token| token == "phone"))
}

/// Optional authorize-transaction parameters riding the state/code records: OIDC `scope`/`nonce`,
/// MCP RFC 8707 `resource`, CIMD `client_name`, and the first-factor `auth_method` (US-SP-008).
#[derive(Debug, Clone, Copy, Default)]
pub struct OptionalAuthorizeParams<'a> {
    pub scope: Option<&'a str>,
    pub nonce: Option<&'a str>,
    pub resource: Option<&'a str>,
    pub client_name: Option<&'a str>,
    pub auth_method: Option<&'a str>,
}

/// Keys added only when present, so a flow without them produces byte-identical records —
/// the zero-regression guarantee for pre-OIDC clients.
pub fn insert_optional_oidc_fields(
    value: &mut serde_json::Value,
    params: OptionalAuthorizeParams<'_>,
) {
    let Some(object) = value.as_object_mut() else {
        return;
    };
    for (field, param) in [
        ("scope", params.scope),
        ("nonce", params.nonce),
        ("resource", params.resource),
        ("client_name", params.client_name),
        ("auth_method", params.auth_method),
    ] {
        if let Some(param) = param {
            object.insert(field.to_string(), serde_json::Value::from(param));
        }
    }
}

/// Write side of the `oauth:code:{code}` record for /token; one builder for every login
/// entrance and the OAuth path so the fields can only drift in one place.
pub fn build_oauth_code_record(
    code_challenge: &str,
    client_id: &str,
    redirect_uri: &str,
    user_id: &str,
    realm_id: &str,
    params: OptionalAuthorizeParams<'_>,
) -> String {
    let mut value = serde_json::json!({
        "code_challenge": code_challenge,
        "client_id": client_id,
        "redirect_uri": redirect_uri,
        "user_id": user_id,
        "realm_id": realm_id,
    });
    insert_optional_oidc_fields(&mut value, params);
    value.to_string()
}

/// [`build_oauth_code_record`] with OIDC/MCP parameters copied from the stored authorize-state
/// JSON; /authorize only grants these from its own server-side state — login pages and
/// callbacks can never grant them.
pub fn build_oauth_code_record_from_state(
    code_challenge: &str,
    client_id: &str,
    redirect_uri: &str,
    user_id: &str,
    realm_id: &str,
    state_data: &serde_json::Value,
    auth_method: Option<&str>,
) -> String {
    build_oauth_code_record(
        code_challenge,
        client_id,
        redirect_uri,
        user_id,
        realm_id,
        OptionalAuthorizeParams {
            scope: state_data.get("scope").and_then(serde_json::Value::as_str),
            nonce: state_data.get("nonce").and_then(serde_json::Value::as_str),
            resource: state_data
                .get("resource")
                .and_then(serde_json::Value::as_str),
            client_name: state_data
                .get("client_name")
                .and_then(serde_json::Value::as_str),
            auth_method,
        },
    )
}

/// Defense-in-depth policy recheck before consuming OAuth state or minting a code
/// (guards against TOCTOU policy tightening during 2FA/passkey completion; US-SP-008).
/// Short-circuits with zero DB queries for non-phone `auth_method` or CIMD clients.
pub async fn ensure_oauth_client_allows_auth_method(
    state: &herald_api_base::application::http::state::AppState,
    realm_id: &str,
    oauth_client_id: &str,
    auth_method: herald_core::domain::authentication::entities::AuthMethod,
) -> Result<(), herald_api_base::application::http::server::api_entities::ApiError> {
    use herald_core::domain::client::{is_cimd_client_id, ports::ClientService};
    use herald_core::domain::common::entities::app_errors::CoreError;

    if !auth_method.is_phone_auth() || is_cimd_client_id(oauth_client_id) {
        return Ok(());
    }
    let oauth_client = match state
        .service
        .client_service()
        .get_client_app_by_client_id(realm_id, oauth_client_id)
        .await
    {
        Ok(client) => client,
        Err(CoreError::NotFound) => return Ok(()),
        Err(error) => {
            tracing::error!(
                %error,
                realm_id = %realm_id,
                client_id = %oauth_client_id,
                "Client app lookup failed during OAuth phone_policy check"
            );
            return Err(
                herald_api_base::application::http::server::api_entities::ApiError::internal(
                    "Internal server error".to_string(),
                ),
            );
        }
    };
    if !herald_api_base::application::http::auth::util::client_allows_session_auth_method(
        state,
        realm_id,
        oauth_client.phone_policy,
        auth_method,
    )
    .await?
    {
        return Err(crate::sms_otp::phone_login_disabled_for_client_error());
    }
    Ok(())
}

/// Re-verify at login completion that the pending transaction's MCP client is still enabled:
/// state (and the browser) can outlive a disable by minutes. Non-MCP clients keep existing behavior.
pub async fn ensure_mcp_client_still_enabled(
    state: &herald_api_base::application::http::state::AppState,
    realm_id: &str,
    oauth_client_id: &str,
) -> Result<(), herald_api_base::application::http::server::api_entities::ApiError> {
    use herald_core::domain::client::ports::ClientService;

    if !herald_core::domain::client::is_mcp_client(oauth_client_id) {
        return Ok(());
    }
    let client_app = state
        .service
        .client_service()
        .get_client_app_by_client_id(realm_id, oauth_client_id)
        .await
        .map_err(|error| match error {
            // A missing row reads as "not enabled" for the in-flight flow this guard exists for.
            herald_core::domain::common::entities::app_errors::CoreError::NotFound => {
                herald_api_base::application::http::server::api_entities::ApiError::bad_request(
                    "OAuth client app is not enabled".to_string(),
                )
            }
            // Infrastructure failure must surface as 5xx, not a permanent-looking "client disabled".
            _ => herald_api_base::application::http::server::api_entities::ApiError::internal(
                "Internal server error".to_string(),
            ),
        })?;
    if !client_app.enabled {
        return Err(
            herald_api_base::application::http::server::api_entities::ApiError::forbidden(
                "Client app is disabled".to_string(),
            ),
        );
    }
    Ok(())
}

/// One-time-state ritual shared by every completion path: /authorize wrote the record only after
/// validating client/redirect/realm, so a mismatch means parameters were substituted post hoc.
/// `consume=false` keeps the state pending (consent probe); `consume=true` GETDELs (one-shot).
pub async fn load_and_match_state(
    cache: &herald_core::infrastructure::cache::CacheBackend,
    oauth_client_id: &str,
    redirect_uri: &str,
    state_param: &str,
    realm_id: &str,
    consume: bool,
) -> Result<serde_json::Value, herald_api_base::application::http::server::api_entities::ApiError> {
    use herald_api_base::application::http::server::api_entities::ApiError;

    let state_key = format!("oauth:state:{}", state_param);
    let state_raw: Option<Vec<u8>> = if consume {
        cache.get_del(&state_key).await
    } else {
        cache.get_bytes(&state_key).await
    }
    .map_err(|e| {
        tracing::error!(error = %e, "State lookup failed for OAuth state");
        ApiError::internal("Internal server error".to_string())
    })?;
    let state_json: Option<String> = state_raw.and_then(|bytes| String::from_utf8(bytes).ok());

    let state_json = state_json.ok_or_else(|| {
        ApiError::bad_request(
            "OAuth state not found or already used. Please restart the authorization flow."
                .to_string(),
        )
    })?;

    let state_data: serde_json::Value = serde_json::from_str(&state_json).map_err(|e| {
        tracing::error!(error = %e, "Failed to parse OAuth state JSON");
        ApiError::internal("Internal server error".to_string())
    })?;

    if state_data["client_id"].as_str().unwrap_or("") != oauth_client_id {
        return Err(ApiError::bad_request(
            "OAuth state client_id mismatch".to_string(),
        ));
    }
    if state_data["realm_id"].as_str().unwrap_or("") != realm_id {
        return Err(ApiError::bad_request(
            "OAuth state realm_id mismatch".to_string(),
        ));
    }
    if state_data["redirect_uri"].as_str().unwrap_or("") != redirect_uri {
        return Err(ApiError::bad_request(
            "OAuth state redirect_uri mismatch".to_string(),
        ));
    }
    Ok(state_data)
}

/// Build the hosted consent page continuation URL without consuming `oauth:state`.
/// Absolute (realm public URL): JSON login entrances hand this URL to callers on
/// other origins, where a relative path would resolve against the caller's origin.
pub async fn build_consent_redirect_url(
    state: &herald_api_base::application::http::state::AppState,
    realm_id: &str,
    login_client_id: &str,
    oauth_client_id: &str,
    redirect_uri: &str,
    state_param: &str,
) -> Result<String, herald_api_base::application::http::server::api_entities::ApiError> {
    use herald_api_base::application::http::server::api_entities::ApiError;

    let base_url = herald_api_base::application::http::common::public_helper::realm_public_url(
        state,
        realm_id,
        "auth/consent",
    )
    .await?;
    let mut url = url::Url::parse(&base_url).map_err(|_| {
        ApiError::internal("Invalid public base URL for consent redirect".to_string())
    })?;
    url.query_pairs_mut()
        .append_pair("clientId", login_client_id)
        .append_pair("oauthClientId", oauth_client_id)
        .append_pair("redirectUri", redirect_uri)
        .append_pair("state", state_param);
    Ok(url.into())
}

/// Lifetime for a single-use consent ticket handed to the SPA via HTTP 302 redirect callbacks
/// (social OAuth, WeChat, SAML) so the SPA can exchange it for Bearer tokens before probing consent.
pub const CONSENT_TICKET_TTL_SECONDS: u64 = 120;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ConsentTicketPayload {
    pub realm_id: String,
    pub tokens: herald_core::domain::authentication::BrowserTokenSet,
    pub oauth_client_id: String,
    pub redirect_uri: String,
    pub state: String,
}

/// Store a short-lived, single-use ticket in cache and return the absolute consent URL carrying
/// `consentTicket` for HTTP 302 callback entrances that cannot return JSON Bearer tokens directly.
#[allow(clippy::too_many_arguments)]
pub async fn store_consent_ticket_and_build_url(
    state: &herald_api_base::application::http::state::AppState,
    realm_id: &str,
    login_client_id: &str,
    oauth_client_id: &str,
    redirect_uri: &str,
    state_param: &str,
    tokens: herald_core::domain::authentication::BrowserTokenSet,
) -> Result<String, herald_api_base::application::http::server::api_entities::ApiError> {
    use herald_api_base::application::http::server::api_entities::ApiError;

    let ticket = format!(
        "ct_{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    let payload = ConsentTicketPayload {
        realm_id: realm_id.to_string(),
        tokens,
        oauth_client_id: oauth_client_id.to_string(),
        redirect_uri: redirect_uri.to_string(),
        state: state_param.to_string(),
    };
    let encoded = serde_json::to_vec(&payload)
        .map_err(|_| ApiError::internal("Failed to serialize consent ticket".to_string()))?;
    state
        .cache
        .set_ex(
            &format!("oauth:consent_ticket:{ticket}"),
            encoded,
            CONSENT_TICKET_TTL_SECONDS,
        )
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "Failed to store consent ticket");
            ApiError::internal("Internal server error".to_string())
        })?;

    let base_url = herald_api_base::application::http::common::public_helper::realm_public_url(
        state,
        realm_id,
        "auth/consent",
    )
    .await?;
    let mut url = url::Url::parse(&base_url)
        .map_err(|_| ApiError::internal("Invalid public base URL for consent redirect"))?;
    url.query_pairs_mut()
        .append_pair("clientId", login_client_id)
        .append_pair("oauthClientId", oauth_client_id)
        .append_pair("redirectUri", redirect_uri)
        .append_pair("state", state_param)
        .append_pair("consentTicket", &ticket);
    Ok(url.into())
}

/// Atomically consume (`GETDEL`) a single-use consent ticket and verify it matches the pending
/// realm and OAuth transaction parameters.
pub async fn consume_consent_ticket(
    cache: &herald_core::infrastructure::cache::CacheBackend,
    realm_id: &str,
    ticket: &str,
    oauth_client_id: &str,
    redirect_uri: &str,
    state_param: &str,
) -> Result<ConsentTicketPayload, herald_api_base::application::http::server::api_entities::ApiError>
{
    use herald_api_base::application::http::server::api_entities::ApiError;

    let raw = cache
        .get_del(&format!("oauth:consent_ticket:{ticket}"))
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "Failed to consume consent ticket");
            ApiError::internal("Internal server error".to_string())
        })?;
    let Some(bytes) = raw else {
        return Err(ApiError::unauthorized(
            "Consent ticket not found, expired, or already used".to_string(),
        ));
    };
    let payload: ConsentTicketPayload = serde_json::from_slice(&bytes)
        .map_err(|_| ApiError::internal("Invalid consent ticket payload".to_string()))?;
    if payload.realm_id != realm_id
        || payload.oauth_client_id != oauth_client_id
        || payload.redirect_uri != redirect_uri
        || payload.state != state_param
    {
        return Err(ApiError::bad_request(
            "Consent ticket does not match pending authorization".to_string(),
        ));
    }
    Ok(payload)
}

/// RFC 6749 consent gate for login entrances: peeks at `oauth:state` (`consume = false`) and
/// returns `Some(consent_url)` when a non-first-party client (or CIMD / external-resource flow)
/// has no covering remembered grant for this user. Leaving `oauth:state` intact ensures login
/// alone can never mint a third-party authorization code without explicit consent.
#[allow(clippy::too_many_arguments)]
pub async fn oauth_consent_redirect_if_needed(
    state: &herald_api_base::application::http::state::AppState,
    realm_id: &str,
    user_id: uuid::Uuid,
    login_client_id: &str,
    oauth_client_id: &str,
    redirect_uri: &str,
    state_param: &str,
) -> Result<Option<String>, herald_api_base::application::http::server::api_entities::ApiError> {
    use herald_api_base::application::http::server::api_entities::ApiError;
    use herald_core::domain::client::ports::ClientService;

    let state_data = load_and_match_state(
        &state.cache,
        oauth_client_id,
        redirect_uri,
        state_param,
        realm_id,
        false,
    )
    .await?;

    let is_cimd_client = herald_core::domain::client::is_cimd_client_id(oauth_client_id);
    let client_app = if is_cimd_client {
        None
    } else {
        let is_mcp_client = herald_core::domain::client::is_mcp_client(oauth_client_id);
        let result = state
            .service
            .client_service()
            .get_client_app_by_client_id(realm_id, oauth_client_id)
            .await;
        let client_app = if is_mcp_client {
            result.map_err(|error| match error {
                // A missing row reads as "not enabled" for the in-flight flow this guard exists for.
                herald_core::domain::common::entities::app_errors::CoreError::NotFound => {
                    ApiError::bad_request("OAuth client app is not enabled".to_string())
                }
                // Infrastructure failure must surface as 5xx, not a permanent-looking "client disabled".
                _ => ApiError::internal("Internal server error".to_string()),
            })?
        } else {
            result.map_err(|_| ApiError::internal("Internal server error".to_string()))?
        };
        if is_mcp_client && !client_app.enabled {
            return Err(ApiError::forbidden("Client app is disabled".to_string()));
        }
        Some(client_app)
    };

    let stored_resource = state_data["resource"].as_str();
    let stored_scope = state_data["scope"].as_str();
    let requested_scopes: Vec<&str> = stored_scope
        .map(|s| s.split_whitespace().collect())
        .unwrap_or_default();

    let needs_consent = if let Some(client_app) = client_app {
        if crate::eic_access_gate::enforce_client_app_access(state, realm_id, user_id, &client_app)
            .await?
        {
            true
        } else if client_app.is_first_party {
            false
        } else if let Some(resource_uri) = stored_resource {
            if resource_uri == own_canonical_resource_uri(state, realm_id).await? {
                // Own-canonical flows record consent in the boolean user_client_grant (token
                // exchange writes it there) — external_resource_grant has no writer for this
                // (client, resource) pair, so without this fallback the gate re-prompts every login.
                !user_client_grant_remembered(&state.pool, user_id, client_app.id).await?
            } else {
                !external_resource_grant_covers(
                    &state.pool,
                    realm_id,
                    user_id,
                    oauth_client_id,
                    resource_uri,
                    &requested_scopes,
                )
                .await?
            }
        } else {
            !user_client_grant_remembered(&state.pool, user_id, client_app.id).await?
        }
    } else {
        // CIMD client: no registered client row; consent unless a remembered grant covers
        // the resource, and consent itself is mandatory when the state carries no resource.
        let Some(resource_uri) = stored_resource else {
            return Ok(Some(
                build_consent_redirect_url(
                    state,
                    realm_id,
                    login_client_id,
                    oauth_client_id,
                    redirect_uri,
                    state_param,
                )
                .await?,
            ));
        };
        !external_resource_grant_covers(
            &state.pool,
            realm_id,
            user_id,
            oauth_client_id,
            resource_uri,
            &requested_scopes,
        )
        .await?
    };

    if needs_consent {
        Ok(Some(
            build_consent_redirect_url(
                state,
                realm_id,
                login_client_id,
                oauth_client_id,
                redirect_uri,
                state_param,
            )
            .await?,
        ))
    } else {
        Ok(None)
    }
}

/// The realm's canonical MCP resource URI (`{origin}/mcp/{realm}`), derived exactly like the
/// api-oauth probe's `own_canonical_uri`: shared `realm_public_url_parts` + domain builder.
async fn own_canonical_resource_uri(
    state: &herald_api_base::application::http::state::AppState,
    realm_id: &str,
) -> Result<String, herald_api_base::application::http::server::api_entities::ApiError> {
    let (origin, _) =
        herald_api_base::application::http::common::public_helper::realm_public_url_parts(
            state, realm_id,
        )
        .await?;
    Ok(herald_core::domain::client::mcp_resource_uri(
        &origin, realm_id,
    ))
}

/// Whether the boolean per-(user, client) consent memory has a row. Own-canonical and
/// no-resource browser flows both record consent this way (scope-less, unlike external grants).
async fn user_client_grant_remembered(
    pool: &sqlx::PgPool,
    user_id: uuid::Uuid,
    client_app_id: uuid::Uuid,
) -> Result<bool, herald_api_base::application::http::server::api_entities::ApiError> {
    use herald_api_base::application::http::server::api_entities::ApiError;

    let exists: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM user_client_grant WHERE user_id = $1 AND client_app_id = $2",
    )
    .bind(user_id)
    .bind(client_app_id)
    .fetch_optional(pool)
    .await
    .map_err(|e| {
        tracing::error!(error = %e, "Database query failed: user_client_grant lookup");
        ApiError::internal("Internal server error".to_string())
    })?;
    Ok(exists.is_some())
}

async fn external_resource_grant_covers(
    pool: &sqlx::PgPool,
    realm_id: &str,
    user_id: uuid::Uuid,
    oauth_client_id: &str,
    resource_uri: &str,
    requested_scopes: &[&str],
) -> Result<bool, herald_api_base::application::http::server::api_entities::ApiError> {
    use herald_api_base::application::http::server::api_entities::ApiError;

    let granted: Option<Vec<String>> = sqlx::query_scalar(
        "SELECT granted_scopes FROM external_resource_grant
         WHERE realm_id = $1 AND user_id = $2 AND client_id = $3 AND resource_uri = $4",
    )
    .bind(realm_id)
    .bind(user_id)
    .bind(oauth_client_id)
    .bind(resource_uri)
    .fetch_optional(pool)
    .await
    .map_err(|e| {
        tracing::error!(error = %e, "Database query failed: external_resource_grant lookup");
        ApiError::internal("Internal server error".to_string())
    })?;
    Ok(matches!(
        granted,
        Some(ref g) if requested_scopes.iter().all(|tok| g.iter().any(|s| s == tok))
    ))
}

/// Login-completion response with deferred consent: freshly minted browser tokens plus the
/// consent-UI URL in `redirectTo`. Single definition of this wire shape for every login
/// entrance (password/LDAP/SMS/TOTP/passkey/Apple/Google One Tap/enterprise).
pub fn deferred_consent_token_response(
    tokens: herald_core::domain::authentication::BrowserTokenSet,
    redirect_to: &str,
) -> axum::response::Response {
    use axum::response::IntoResponse;

    axum::Json(serde_json::json!({
        "accessToken": tokens.access_token,
        "refreshToken": tokens.refresh_token,
        "expiresIn": tokens.expires_in,
        "refreshExpiresIn": tokens.refresh_expires_in,
        "tokenType": tokens.token_type,
        "redirectTo": redirect_to,
    }))
    .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // The detection matrix is the OIDC layer's entire scope semantics; each row pins a distinct
    // rule: absent vs empty, token boundaries ("openidprofile" is not a match), case sensitivity.
    #[test]
    fn scope_detection_matches_only_the_literal_openid_token() {
        assert!(!scope_requests_openid(None));
        assert!(!scope_requests_openid(Some("")));
        assert!(scope_requests_openid(Some("openid")));
        assert!(scope_requests_openid(Some("profile openid")));
        assert!(scope_requests_openid(Some(" openid ")));
        assert!(scope_requests_openid(Some("email profile openid")));
        assert!(!scope_requests_openid(Some("OPENID")));
        assert!(!scope_requests_openid(Some("Openid")));
        assert!(!scope_requests_openid(Some("openidprofile")));
        assert!(!scope_requests_openid(Some("profile")));
    }

    #[test]
    fn scope_requests_phone_matches_only_literal_phone_token() {
        assert!(!scope_requests_phone(None));
        assert!(!scope_requests_phone(Some("")));
        assert!(scope_requests_phone(Some("phone")));
        assert!(scope_requests_phone(Some("openid phone")));
        assert!(scope_requests_phone(Some(" openid  phone  profile ")));
        assert!(!scope_requests_phone(Some("PHONE")));
        assert!(!scope_requests_phone(Some("Phone")));
        assert!(!scope_requests_phone(Some("phonenumber")));
        assert!(!scope_requests_phone(Some("openid profile")));
    }

    // The code record is the /token read contract: copy OIDC params verbatim, keep base fields intact.
    #[test]
    fn state_record_builder_copies_scope_and_nonce_when_present() {
        let state = json!({
            "client_id": "client",
            "scope": "openid profile",
            "nonce": "n-123",
        });
        let record = build_oauth_code_record_from_state(
            "challenge",
            "client",
            "https://app.example/cb",
            "u-1",
            "r-1",
            &state,
            None,
        );
        let value: serde_json::Value = serde_json::from_str(&record).unwrap();
        assert_eq!(value["scope"], json!("openid profile"));
        assert_eq!(value["nonce"], json!("n-123"));
        assert_eq!(value["code_challenge"], json!("challenge"));
        assert_eq!(value["client_id"], json!("client"));
        assert_eq!(value["redirect_uri"], json!("https://app.example/cb"));
        assert_eq!(value["user_id"], json!("u-1"));
        assert_eq!(value["realm_id"], json!("r-1"));
    }

    // Zero-regression anchor: no-OIDC flows must serialize to the exact pre-OIDC bytes.
    #[test]
    fn state_record_builder_without_oidc_fields_matches_pre_oidc_bytes() {
        let state = json!({
            "client_id": "client",
            "realm_id": "r-1",
            "code_challenge": "challenge",
        });
        let record = build_oauth_code_record_from_state(
            "challenge",
            "client",
            "https://app.example/cb",
            "u-1",
            "r-1",
            &state,
            None,
        );
        assert_eq!(
            record,
            r#"{"client_id":"client","code_challenge":"challenge","realm_id":"r-1","redirect_uri":"https://app.example/cb","user_id":"u-1"}"#
        );
    }

    // JSON null scope/nonce must behave like absent keys — null must never leak into the record.
    #[test]
    fn state_record_builder_ignores_null_state_values() {
        let state = json!({"scope": serde_json::Value::Null, "nonce": null});
        let record = build_oauth_code_record_from_state(
            "challenge",
            "client",
            "https://app.example/cb",
            "u-1",
            "r-1",
            &state,
            None,
        );
        let value: serde_json::Value = serde_json::from_str(&record).unwrap();
        assert!(value.get("scope").is_none());
        assert!(value.get("nonce").is_none());
    }

    // None must add no key, Some exactly the given string (same zero-regression rule as the state path).
    #[test]
    fn insert_optional_fields_writes_only_present_parameters() {
        let mut value = json!({"client_id": "client"});
        let before = value.to_string();
        insert_optional_oidc_fields(&mut value, OptionalAuthorizeParams::default());
        assert_eq!(value.to_string(), before);

        insert_optional_oidc_fields(
            &mut value,
            OptionalAuthorizeParams {
                scope: Some("openid"),
                nonce: Some("n-1"),
                resource: None,
                client_name: None,
                auth_method: None,
            },
        );
        assert_eq!(value["scope"], json!("openid"));
        assert_eq!(value["nonce"], json!("n-1"));
        assert!(value.get("resource").is_none());
    }

    // `resource` is the MCP audience binding re-checked at token exchange; must ride state → code verbatim.
    #[test]
    fn state_record_builder_copies_resource_when_present() {
        let state = json!({
            "client_id": "herald-mcp",
            "scope": "mcp:profile:read",
            "resource": "https://herald.example/mcp/acme",
        });
        let record = build_oauth_code_record_from_state(
            "challenge",
            "herald-mcp",
            "http://127.0.0.1:43119/callback",
            "u-1",
            "acme",
            &state,
            None,
        );
        let value: serde_json::Value = serde_json::from_str(&record).unwrap();
        assert_eq!(value["resource"], json!("https://herald.example/mcp/acme"));

        let null_resource = json!({"resource": serde_json::Value::Null});
        let record = build_oauth_code_record_from_state(
            "challenge",
            "c",
            "https://app/cb",
            "u-1",
            "r-1",
            &null_resource,
            None,
        );
        let value: serde_json::Value = serde_json::from_str(&record).unwrap();
        assert!(value.get("resource").is_none());
    }

    #[tokio::test]
    async fn consent_ticket_is_single_use_and_bound_on_moka() {
        let cache = herald_core::infrastructure::cache::CacheBackend::memory();
        let tokens = herald_core::domain::authentication::BrowserTokenSet {
            access_token: "at_test".to_string(),
            refresh_token: "rt_test".to_string(),
            expires_in: 3600,
            refresh_expires_in: 86400,
            token_type: "Bearer".to_string(),
        };
        let payload = ConsentTicketPayload {
            realm_id: "acme".to_string(),
            tokens,
            oauth_client_id: "third-party".to_string(),
            redirect_uri: "https://tp.example/cb".to_string(),
            state: "st_123".to_string(),
        };
        cache
            .set_ex(
                "oauth:consent_ticket:ct_single",
                serde_json::to_vec(&payload).unwrap(),
                CONSENT_TICKET_TTL_SECONDS,
            )
            .await
            .unwrap();

        let consumed = consume_consent_ticket(
            &cache,
            "acme",
            "ct_single",
            "third-party",
            "https://tp.example/cb",
            "st_123",
        )
        .await
        .expect("first consume should succeed");
        assert_eq!(consumed.tokens.access_token, "at_test");

        let replay = consume_consent_ticket(
            &cache,
            "acme",
            "ct_single",
            "third-party",
            "https://tp.example/cb",
            "st_123",
        )
        .await;
        assert!(replay.is_err(), "ticket must be single-use");

        cache
            .set_ex(
                "oauth:consent_ticket:ct_mismatch",
                serde_json::to_vec(&payload).unwrap(),
                CONSENT_TICKET_TTL_SECONDS,
            )
            .await
            .unwrap();
        let mismatch = consume_consent_ticket(
            &cache,
            "acme",
            "ct_mismatch",
            "other-client",
            "https://tp.example/cb",
            "st_123",
        )
        .await;
        assert!(
            mismatch.is_err(),
            "ticket must reject mismatched oauth_client_id"
        );
    }
}
