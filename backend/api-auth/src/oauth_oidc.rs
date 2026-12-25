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
}
