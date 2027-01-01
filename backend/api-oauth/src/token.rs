// serde_json::Value indexing is panic-free (missing/wrong-type reads yield
// Null, mapped to absence paths); clippy cannot see that contract, so it is
// silenced file-wide. Slice/array/str indexing must still use .get()/.first().
#![allow(clippy::indexing_slicing)]

// The refresh grant here is the only rotation path for MCP families; the
// browser refresh endpoint rejects them.

use axum::{
    body::Bytes,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use herald_api_base::application::http::auth::util::{
    ClientIp, rate_limit_hit, user_agent_from_headers,
};
use herald_api_base::application::http::server::api_entities::{ApiError, ErrorResponse};
use herald_api_base::application::http::state::AppState;
use herald_core::domain::authentication::{
    AuthMethod, CredentialClass, CredentialScope, RefreshBinding, RefreshError,
};
use herald_core::domain::client::cimd::cimd_client_uuid;
use herald_core::domain::client::ports::ClientService;
use herald_core::domain::client::{is_cimd_client_id, is_mcp_client};
use herald_core::domain::security_constants::OAUTH_TOKEN_IP_RATE_LIMIT;
use herald_core::domain::user::UserRepository;
use herald_core::infrastructure::authentication::BROWSER_ACCESS_TOKEN_TTL_SECONDS;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use utoipa::ToSchema;

const FIRST_PARTY_CALLBACK_PATH: &str = "/callback";

/// OAuth 2.0 token request (RFC 6749), grant-discriminated.
///
/// Field names use snake_case per OAuth 2.0 specification rather than the
/// project-wide camelCase convention. `authorization_code` requires
/// code/redirect_uri/client_id/code_verifier; `refresh_token` (MCP only this
/// round) requires refresh_token/client_id/resource and accepts an optional
/// scope (absent = inherit, explicit = must equal the original set).
#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct TokenRequest {
    pub grant_type: String,
    pub code: Option<String>,
    pub redirect_uri: Option<String>,
    pub client_id: Option<String>,
    pub code_verifier: Option<String>,
    pub refresh_token: Option<String>,
    /// RFC 8707 resource; the exchange must repeat the code's resource, the
    /// refresh grant the bound one.
    pub resource: Option<String>,
    /// Refresh grant only: absent inherits the original set, explicit must equal it.
    pub scope: Option<String>,
}

/// OAuth 2.0 token response (RFC 6749)
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct TokenResponse {
    pub access_token: String,
    pub refresh_token: String,
    pub token_type: String,
    pub expires_in: u64,
    pub refresh_expires_in: u64,
    /// OIDC identity token; present only when the authorization request
    /// carried `openid`, so non-OIDC responses stay byte-identical.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id_token: Option<String>,
}

/// MCP token response: the RFC 6749 fields plus the granted `scope`
/// (stable-sorted, space-joined). Never carries an id_token.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct McpTokenResponse {
    pub access_token: String,
    pub refresh_token: String,
    pub token_type: String,
    pub expires_in: u64,
    pub refresh_expires_in: u64,
    pub scope: String,
}

/// RFC 6749 §5.2 token error body for the MCP grant surface.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct OAuthTokenError {
    pub error: String,
    pub error_description: String,
}

fn verify_pkce(code_verifier: &str, code_challenge: &str) -> bool {
    let mut hasher = Sha256::new();
    hasher.update(code_verifier.as_bytes());
    let hash = hasher.finalize();
    let computed = URL_SAFE_NO_PAD.encode(hash);
    computed == code_challenge
}

/// RFC 7636 §4.1 verifier shape (43..=128, unreserved set) — part of the MCP
/// client contract; checked here rather than letting the digest silently mismatch.
fn validate_pkce_verifier(code_verifier: &str) -> Result<(), (String, String)> {
    let len = code_verifier.len();
    let charset_ok = code_verifier
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~'));
    if (43..=128).contains(&len) && charset_ok {
        Ok(())
    } else {
        Err((
            "invalid_request".to_string(),
            "code_verifier must be 43-128 characters from the unreserved set".to_string(),
        ))
    }
}

/// Standard OIDC/OAuth clients POST form-urlencoded per RFC 6749 §4.1.3
/// while the first-party flow uses JSON; one struct serves both wire forms.
fn parse_token_request(headers: &HeaderMap, body: &[u8]) -> Result<TokenRequest, ApiError> {
    let content_type = headers
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    let is_form = content_type.split(';').next().is_some_and(|mime| {
        mime.trim()
            .eq_ignore_ascii_case("application/x-www-form-urlencoded")
    });
    if is_form {
        serde_urlencoded::from_bytes(body)
            .map_err(|_| ApiError::bad_request("invalid token request body"))
    } else {
        serde_json::from_slice(body)
            .map_err(|_| ApiError::bad_request("invalid token request body"))
    }
}

fn token_grant_error(error: &str, description: &str) -> Response {
    (
        StatusCode::BAD_REQUEST,
        [(header::CACHE_CONTROL, "no-store")],
        axum::Json(OAuthTokenError {
            error: error.to_string(),
            error_description: description.to_string(),
        }),
    )
        .into_response()
}

fn mcp_token_response(response: &McpTokenResponse) -> Response {
    // RFC 6749 §5.1: token responses must not be stored.
    (
        StatusCode::OK,
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::PRAGMA, "no-cache"),
        ],
        axum::Json(response),
    )
        .into_response()
}

fn mcp_scope_wire(scopes: &HashSet<CredentialScope>) -> String {
    let mut wires: Vec<&str> = scopes.iter().filter_map(|s| s.mcp_wire()).collect();
    wires.sort_unstable();
    wires.join(" ")
}

/// Authorize already enforced the four-wire whitelist, so an unknown token
/// here means a tampered state record.
fn parse_mcp_scope(scope: &str) -> Result<HashSet<CredentialScope>, (String, String)> {
    let mut scopes = HashSet::new();
    for token in scope.split_whitespace() {
        match CredentialScope::from_mcp_wire(token) {
            Some(scope) => {
                scopes.insert(scope);
            }
            None => {
                return Err((
                    "invalid_scope".to_string(),
                    format!("unknown scope token '{token}'"),
                ));
            }
        }
    }
    Ok(scopes)
}

/// Exchange an authorization code or refresh token for OAuth/OIDC tokens
#[utoipa::path(
    post,
    path = "/api/oauth/{realmId}/token",
    tag = "oauth",
    params(
        ("realmId" = String, Path, description = "Realm ID"),
    ),
    request_body(
        description = "Dual encoding per openid-connect.md §5.1: JSON (first-party flow) or RFC 6749 §4.1.3 form-urlencoded (standard OIDC/MCP clients); both deserialize into the same snake_case field names. Grants: authorization_code (all clients), refresh_token (MCP credential families only — built-in, registered, or CIMD self-asserted clients on the canonical or a whitelisted external MCP resource)",
        content(
            (TokenRequest = "application/json"),
            (TokenRequest = "application/x-www-form-urlencoded")
        )
    ),
    responses(
        (status = 200, description = "Access token issued", body = TokenResponse),
        (status = 400, description = "Bad request / grant error", body = ErrorResponse),
    )
)]
#[tracing::instrument(
    // Body carries credentials (code, verifier, refresh tokens); only http.route is recorded.
    skip(state, body, headers, ip),
    fields(http.route = "/api/oauth/{realmId}/token")
)]
pub async fn oauth_token(
    Path(realm_id): Path<String>,
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    // Per-IP cap mirroring /authorize: an unauthenticated code flood must not
    // hit Redis/DB at network speed.
    rate_limit_hit(
        &state,
        format!("rl:oauth-token:ip:{ip}"),
        OAUTH_TOKEN_IP_RATE_LIMIT.0,
        OAUTH_TOKEN_IP_RATE_LIMIT.1,
    )
    .await?;

    let req = parse_token_request(&headers, &body)?;

    // MCP-class requests (resource-bearing, preset MCP client, CIMD) get the
    // RFC 6749 OAuthTokenError shape; other clients keep the historical ApiError
    // shape so existing integrations' error parsing is untouched.
    let mcp_class_request = req.resource.is_some()
        || req
            .client_id
            .as_deref()
            .is_some_and(|client_id| is_mcp_client(client_id) || is_cimd_client_id(client_id));

    match req.grant_type.as_str() {
        "authorization_code" => {
            token_authorization_code(&state, &realm_id, &ip, &headers, req, mcp_class_request).await
        }
        "refresh_token" => token_refresh(&state, &realm_id, &ip, req).await,
        _ => {
            if mcp_class_request {
                Ok(token_grant_error(
                    "unsupported_grant_type",
                    "grant_type must be 'authorization_code' or 'refresh_token'",
                ))
            } else {
                Err(ApiError::bad_request(
                    "grant_type must be 'authorization_code'",
                ))
            }
        }
    }
}

async fn token_authorization_code(
    state: &AppState,
    realm_id: &str,
    ip: &str,
    headers: &HeaderMap,
    req: TokenRequest,
    mcp_class_request: bool,
) -> Result<Response, ApiError> {
    let user_agent = user_agent_from_headers(headers);
    let missing_field = |field: &str| -> Result<Response, ApiError> {
        if mcp_class_request {
            Ok(token_grant_error("invalid_request", field))
        } else {
            Err(ApiError::bad_request("invalid token request body"))
        }
    };

    let Some(code) = req.code.clone() else {
        return missing_field("'code' is required");
    };
    let Some(request_redirect_uri) = req.redirect_uri.clone() else {
        return missing_field("'redirect_uri' is required");
    };
    let Some(request_client_id) = req.client_id.clone() else {
        return missing_field("'client_id' is required");
    };
    let Some(code_verifier) = req.code_verifier.clone() else {
        return missing_field("'code_verifier' is required");
    };
    // Verifier shape is an MCP-only gate: applying it to every client would
    // reject legacy third-party verifiers that only ever faced the digest.
    if mcp_class_request && let Err((error, description)) = validate_pkce_verifier(&code_verifier) {
        return Ok(token_grant_error(&error, &description));
    }

    // Atomically get-and-delete authorization code (one-time use)
    let key = format!("oauth:code:{}", code);
    let code_json: Option<String> = state
        .cache
        .get_del(&key)
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "GETDEL failed for OAuth authorization code");
            ApiError::internal("Internal server error".to_string())
        })?
        .and_then(|bytes| String::from_utf8(bytes).ok());

    let code_json = match code_json {
        Some(json) => json,
        // Code consumed/expired/never existed: MCP surface gets the RFC 6749
        // error body, first-party keeps its historical ApiError shape.
        None => {
            if mcp_class_request {
                return Ok(token_grant_error(
                    "invalid_grant",
                    "authorization code is invalid, expired, or already used",
                ));
            }
            return Err(ApiError::bad_request(
                "Invalid or expired authorization code".to_string(),
            ));
        }
    };

    let stored: serde_json::Value = serde_json::from_str(&code_json).map_err(|e| {
        tracing::error!(error = %e, "Failed to parse authorization code data");
        ApiError::internal("Internal server error".to_string())
    })?;

    let stored_client_id = stored["client_id"].as_str().unwrap_or("");
    let stored_redirect_uri = stored["redirect_uri"].as_str().unwrap_or("");
    let stored_realm_id = stored["realm_id"].as_str().unwrap_or("");
    let stored_user_id = stored["user_id"].as_str().unwrap_or("");
    let stored_code_challenge = stored["code_challenge"].as_str().unwrap_or("");

    // MCP classification follows the STORED resource (own canonical = opaque
    // family, external entry = JWT family); request parameters can never upgrade
    // a browser code into this class.
    let stored_resource = stored["resource"].as_str();

    // RFC 8707: the exchange must repeat the code's resource; any other audience refused.
    if let Some(resource) = stored_resource
        && req.resource.as_deref() != Some(resource)
    {
        return Ok(token_grant_error(
            "invalid_target",
            "the 'resource' parameter must repeat the resource the authorization code was issued for",
        ));
    }
    // A browser code carries no resource: request-side `resource` must not
    // silently audience-bind the exchange (RFC 8707 §3 — absent ≠ present).
    if stored_resource.is_none() && req.resource.is_some() {
        return Err(ApiError::bad_request(
            "The 'resource' parameter is not supported for this client",
        ));
    }
    // CIMD identities hold resource-bound families only: a browser-flow CIMD
    // code has no client_app row to attach a family to — refused as invalid target.
    if stored_resource.is_none() && is_cimd_client_id(stored_client_id) {
        return Ok(token_grant_error(
            "invalid_target",
            "a self-asserted (CIMD) client may only exchange authorizations that carry an MCP resource",
        ));
    }

    let is_cimd_client = is_cimd_client_id(stored_client_id);

    if let Err(e) = validate_code_bindings(
        stored_client_id,
        stored_redirect_uri,
        stored_realm_id,
        stored_code_challenge,
        realm_id,
        &req,
    ) {
        if stored_resource.is_some() {
            return Ok(token_grant_error("invalid_grant", &e.to_string()));
        }
        return Err(e);
    }

    // Registered rows keep their enablement recheck; CIMD clients have no row
    // (their identity is the validated https document) and skip to user checks.
    let client_app = if is_cimd_client {
        None
    } else {
        let client_app = state
            .service
            .client_service()
            .get_client_app_by_client_id(realm_id, &request_client_id)
            .await
            .map_err(map_client_error)?;
        if !client_app.enabled {
            if stored_resource.is_some() {
                return Ok(token_grant_error(
                    "invalid_grant",
                    "OAuth client app is not enabled",
                ));
            }
            return Err(ApiError::bad_request("OAuth client app is not enabled"));
        }
        if client_app.is_first_party {
            validate_first_party_redirect(&state.public_base_url, &request_redirect_uri)?;
        }
        Some(client_app)
    };

    let user_id = match uuid::Uuid::parse_str(stored_user_id) {
        Ok(user_id) => user_id,
        Err(_) => {
            // Corrupted code record: invalid_grant for MCP, ApiError for first-party.
            if stored_resource.is_some() {
                return Ok(token_grant_error(
                    "invalid_grant",
                    "authorization code user is invalid",
                ));
            }
            return Err(ApiError::bad_request("authorization code user is invalid"));
        }
    };
    let user = state
        .user_repository
        .get_user_by_id(user_id)
        .await
        .map_err(|error| {
            tracing::error!(%error, %user_id, "OAuth token user lookup failed");
            ApiError::bad_request("authorization code user is invalid")
        })?;
    if user.realm_id != realm_id {
        if stored_resource.is_some() {
            return Ok(token_grant_error(
                "invalid_grant",
                "authorization code user is invalid",
            ));
        }
        return Err(ApiError::bad_request("authorization code user is invalid"));
    }
    // The code outlives the login by up to its TTL; a user disabled in
    // between must not receive credentials of any face.
    if user.status.is_disabled() {
        return Ok(token_grant_error(
            "invalid_grant",
            "authorization code user is invalid",
        ));
    }

    let ceremony_at = stored["mfa_fresh"]
        .as_bool()
        .unwrap_or(false)
        .then(chrono::Utc::now);
    let strong = stored["mfa_verified"].as_bool().unwrap_or(false);
    if let Some(app) = &client_app
        && let Err(err) = herald_api_auth::eic_access_gate::enforce_issuance(
            state, realm_id, user.id, app, strong,
        )
        .await
    {
        if stored_resource.is_some() && !err.status().is_server_error() {
            return Ok(token_grant_error(
                "invalid_grant",
                "Application access denied",
            ));
        }
        return Err(err);
    }
    let stored_auth_method = stored["auth_method"]
        .as_str()
        .map(AuthMethod::from_str_or_unknown)
        .unwrap_or(AuthMethod::Unknown);

    // Defense-in-depth policy recheck at code-exchange time for every registered client
    // (both MCP resource and browser exchanges; guards against TOCTOU policy tightening
    // between authorize/login and /token; US-SP-008).
    if let Some(ref registered_client) = client_app
        && !herald_api_base::application::http::auth::util::client_allows_session_auth_method(
            state,
            realm_id,
            registered_client.phone_policy,
            stored_auth_method,
        )
        .await?
    {
        return Err(herald_api_auth::sms_otp::phone_login_disabled_for_client_error());
    }

    let token_service = &state.browser_token_service;

    if let Some(resource) = stored_resource {
        let origin = crate::oidc_discovery::build_realm_oauth_origin(state, realm_id).await?;
        let canonical = crate::mcp_metadata::build_mcp_resource_uri(&origin, realm_id);

        if resource != canonical {
            // Key + whitelist entry fetched BEFORE any family write so a failure
            // never strands a half-issued family; the own-canonical branch stays
            // key-free (preset MCP clients never bootstrap an OIDC signing key).
            let (active_key, entry) =
                tokio::try_join!(fetch_active_signing_key(state, realm_id), async {
                    state
                        .external_mcp_resource_repo
                        .find_enabled_by_uri(realm_id, resource)
                        .await
                        .map_err(|error| {
                            tracing::error!(
                                %error,
                                realm_id = %realm_id,
                                resource = %resource,
                                "External MCP resource lookup failed at exchange"
                            );
                            ApiError::internal("Internal server error".to_string())
                        })
                },)?;
            // authorize ↔ exchange race guard: entry must still be enabled.
            let Some(entry) = entry else {
                return Ok(token_grant_error(
                    "invalid_target",
                    "the resource is not an enabled external MCP resource in this realm",
                ));
            };
            let entry_scopes =
                crate::mcp_metadata::stored_scope_set(&entry.scopes, realm_id, resource)?;
            // Scope race guard: an entry narrowed between authorize and exchange refuses the over-ask.
            let granted = crate::mcp_metadata::normalized_scope_tokens(
                stored["scope"].as_str().unwrap_or(""),
            );
            if granted.iter().any(|token| !entry_scopes.contains(token)) {
                return Ok(token_grant_error(
                    "invalid_scope",
                    "the stored authorization exceeds the resource's current scope list",
                ));
            }

            let (client_app_id, client_generation, client_name) = match &client_app {
                Some(client_app) => (
                    client_app.id,
                    Some(client_app.mcp_token_generation),
                    Some(entry.display_name.clone()),
                ),
                // CIMD: family key = derived UUID (no row, no client generation);
                // display name rides the code record, same source as own-canonical.
                None => (
                    cimd_client_uuid(realm_id, stored_client_id),
                    None,
                    stored["client_name"].as_str().map(str::to_string),
                ),
            };

            // Consent memory at the exchange choke point (US-MSA-003 scenario 3);
            // best-effort: failure degrades to one extra confirmation, never a skipped one.
            if let Err(error) = state
                .external_mcp_resource_repo
                .grant_upsert_union(realm_id, user.id, stored_client_id, resource, &granted)
                .await
            {
                tracing::warn!(
                    %error,
                    realm_id = %realm_id,
                    "Failed to record external resource grant; next authorize will re-ask consent"
                );
            }

            let issuance = token_service
                .create_external_mcp_token_family(
                    &user,
                    client_app_id,
                    client_name,
                    resource,
                    granted.clone(),
                    entry.generation,
                    client_generation,
                    user_agent,
                    Some(ip.to_string()),
                )
                .await
                .map_err(|error| {
                    tracing::error!(%error, "External MCP token issuance failed");
                    ApiError::internal("Internal server error")
                })?;

            if strong {
                let current = token_service
                    .lookup_refresh_context(&issuance.refresh_token)
                    .await
                    .map_err(|_| ApiError::internal("Cannot verify session"))?
                    .ok_or_else(|| ApiError::unauthorized("Session expired"))?;
                token_service
                    .mark_family_mfa_verified(current.family_id, ceremony_at)
                    .await?;
            }
            // Signed after all family-write inputs are in hand; failable only on
            // key material, already exercised by the pre-fetch above.
            let scope_wire = granted.join(" ");
            let claims = crate::external_token::build_external_access_claims(
                realm_id,
                stored_client_id,
                &user.id.to_string(),
                resource,
                &scope_wire,
                &origin,
                chrono::Utc::now().timestamp(),
            );
            let access_token =
                crate::external_token::issue_external_access_token(claims, &active_key)?;

            return Ok(mcp_token_response(&McpTokenResponse {
                access_token,
                refresh_token: issuance.refresh_token,
                token_type: "Bearer".to_string(),
                expires_in: BROWSER_ACCESS_TOKEN_TTL_SECONDS,
                refresh_expires_in: issuance.refresh_expires_in,
                scope: scope_wire,
            }));
        }

        let granted_scopes = match stored["scope"].as_str() {
            // Authorize normalizes: absent scope → profile-read minimum, empty → empty set.
            Some(scope) => parse_mcp_scope(scope).map_err(|(error, description)| {
                ApiError::internal(format!("stored MCP scope invalid: {error} {description}"))
            })?,
            None => HashSet::from([CredentialScope::McpProfileRead]),
        };
        let scope_wire_value = mcp_scope_wire(&granted_scopes);

        // Registered clients keep the boolean consent table; CIMD has no row, so
        // its memory lives in the external-resource table with the canonical resource.
        match &client_app {
            Some(client_app) if !client_app.is_first_party => {
                crate::consent::record_user_client_grant(state, realm_id, user.id, client_app.id)
                    .await;
            }
            Some(_) => {}
            None => {
                if let Err(error) = state
                    .external_mcp_resource_repo
                    .grant_upsert_union(
                        realm_id,
                        user.id,
                        stored_client_id,
                        resource,
                        &crate::mcp_metadata::normalized_scope_tokens(&scope_wire_value),
                    )
                    .await
                {
                    tracing::warn!(
                        %error,
                        realm_id = %realm_id,
                        "Failed to record CIMD own-resource grant; next authorize will re-ask consent"
                    );
                }
            }
        }

        let tokens = match &client_app {
            Some(client_app) => token_service
                .create_mcp_token_family(
                    &user,
                    client_app,
                    resource,
                    granted_scopes,
                    user_agent,
                    Some(ip.to_string()),
                )
                .await
                .map_err(|error| {
                    tracing::error!(%error, "MCP token issuance failed");
                    ApiError::internal("Internal server error")
                })?,
            None => {
                // CIMD own-canonical: opaque credential on the derived family key;
                // /mcp middleware resolves the client from the token's `cimd_client_id`.
                let display_name = stored["client_name"].as_str().map(str::to_string);
                token_service
                    .create_mcp_token_family_for(
                        &user,
                        cimd_client_uuid(realm_id, stored_client_id),
                        display_name,
                        stored_client_id.to_string(),
                        resource,
                        granted_scopes,
                        user_agent,
                        Some(ip.to_string()),
                    )
                    .await
                    .map_err(|error| {
                        tracing::error!(%error, "CIMD own-resource token issuance failed");
                        ApiError::internal("Internal server error")
                    })?
            }
        };

        if strong {
            herald_api_auth::eic_access_gate::mark_issued_family_at(
                state,
                &tokens.access_token,
                ceremony_at,
            )
            .await?;
        }
        return Ok(mcp_token_response(&McpTokenResponse {
            access_token: tokens.access_token,
            refresh_token: tokens.refresh_token,
            token_type: tokens.token_type,
            expires_in: tokens.expires_in,
            refresh_expires_in: tokens.refresh_expires_in,
            scope: scope_wire_value,
        }));
    }

    // Single choke point all entrance codes pass through, so a completed
    // authorization is remembered here (next /authorize skips the consent UI).
    // First-party clients skip the grant — their login IS the authorization.
    let client_app = client_app.expect("browser exchange requires a registered client");

    if !client_app.is_first_party {
        crate::consent::record_user_client_grant(state, realm_id, user.id, client_app.id).await;
    }

    // The id_token mint runs BEFORE the family write: every step can fail, and
    // once the family lands in Redis the response may no longer fail — a late
    // 500 burns the one-time code and strands an orphan family per retry.
    let stored_scope = stored["scope"].as_str();
    let openid_requested = herald_api_auth::oauth_oidc::scope_requests_openid(stored_scope);
    let phone_scope_granted = client_app.allow_phone_read
        && herald_api_auth::oauth_oidc::scope_requests_phone(stored_scope);
    let id_token = if openid_requested {
        // The code outlives the login by up to its TTL; a user disabled in
        // between must not receive an identity token.
        if user.status.is_disabled() {
            return Err(ApiError::bad_request("authorization code user is invalid"));
        }
        let nonce = stored["nonce"].as_str().map(str::to_string);
        // Five independent reads fetched concurrently — avoids serial DB
        // round-trips on the login critical path.
        let (email_verified, nickname, active_key, origin, attribute_claims) = tokio::try_join!(
            crate::oidc_id_token::resolve_email_verified(state, &user),
            crate::oidc_id_token::profile_nickname(state, &user),
            fetch_active_signing_key(state, realm_id),
            crate::oidc_discovery::build_realm_oauth_origin(state, realm_id),
            crate::oidc_id_token::third_party_attribute_claims(state, &user),
        )?;
        Some(crate::oidc_id_token::issue_id_token(
            realm_id,
            &request_client_id,
            &user,
            email_verified,
            nickname,
            nonce,
            phone_scope_granted,
            attribute_claims,
            &active_key,
            &origin,
        )?)
    } else {
        None
    };

    let tokens = token_service
        .create_oauth_token_family(
            &user,
            &client_app,
            user_agent,
            Some(ip.to_string()),
            openid_requested,
            phone_scope_granted,
            stored_auth_method,
            if strong {
                stored["inherited_ceremony"]
                    .as_i64()
                    .and_then(|ts| chrono::DateTime::from_timestamp(ts, 0))
            } else {
                Some(chrono::Utc::now())
            },
        )
        .await
        .map_err(|error| {
            tracing::error!(%error, "OAuth browser token issuance failed");
            ApiError::internal("Internal server error")
        })?;

    if strong {
        herald_api_auth::eic_access_gate::mark_issued_family_at(
            state,
            &tokens.access_token,
            ceremony_at,
        )
        .await?;
    }
    // Best-effort audit after the family write — it never fails the exchange.
    if openid_requested {
        crate::oidc_id_token::audit_id_token_issued(state, realm_id, &user, &request_client_id, ip)
            .await;
    }

    Ok(axum::Json(TokenResponse {
        access_token: tokens.access_token,
        refresh_token: tokens.refresh_token,
        token_type: tokens.token_type,
        expires_in: tokens.expires_in,
        refresh_expires_in: tokens.refresh_expires_in,
        id_token,
    })
    .into_response())
}

/// Shared registered-client recheck chain: enabled, bound to the family, frozen
/// generation intact. `Ok(Some)` = RFC 6749 rejection to return, `Ok(None)` = passed.
async fn recheck_registered_client(
    state: &AppState,
    realm_id: &str,
    request_client_id: &str,
    family_client_app_id: uuid::Uuid,
    expected_generation: i64,
    stale_message: &str,
) -> Result<Option<Response>, ApiError> {
    let client_app = state
        .service
        .client_service()
        .get_client_app_by_client_id(realm_id, request_client_id)
        .await
        .map_err(map_client_error)?;
    if !client_app.enabled {
        return Ok(Some(token_grant_error(
            "invalid_grant",
            "client app is not enabled",
        )));
    }
    if client_app.id != family_client_app_id {
        return Ok(Some(token_grant_error("invalid_grant", "client mismatch")));
    }
    if client_app.mcp_token_generation != expected_generation {
        return Ok(Some(token_grant_error("invalid_grant", stale_message)));
    }
    Ok(None)
}

/// Family key = deterministic derived UUID of the https identity (no row to re-check).
fn is_cimd_family_key(
    realm_id: &str,
    request_client_id: &str,
    family_client_app_id: uuid::Uuid,
) -> bool {
    is_cimd_client_id(request_client_id)
        && cimd_client_uuid(realm_id, request_client_id) == family_client_app_id
}

/// Active OIDC signing key, mapped to the shared "key unavailable" 500 face.
async fn fetch_active_signing_key(
    state: &AppState,
    realm_id: &str,
) -> Result<herald_core::infrastructure::oidc_signing_key::ActiveSigningKey, ApiError> {
    state
        .oidc_signing_key_store
        .active_signing_key()
        .await
        .map_err(|error| {
            tracing::error!(%error, %realm_id, "OIDC active signing key unavailable");
            ApiError::internal("Internal server error")
        })
}

/// Refresh grant for resource-bound MCP families. The trusted family record
/// supplies the audience/generation/scope bindings; the request may only
/// repeat them, never change them.
async fn token_refresh(
    state: &AppState,
    realm_id: &str,
    ip: &str,
    req: TokenRequest,
) -> Result<Response, ApiError> {
    let Some(refresh_token) = req.refresh_token.as_deref() else {
        return Ok(token_grant_error(
            "invalid_request",
            "'refresh_token' is required",
        ));
    };
    let Some(request_client_id) = req.client_id.as_deref() else {
        return Ok(token_grant_error(
            "invalid_request",
            "'client_id' is required",
        ));
    };
    let Some(request_resource) = req.resource.as_deref() else {
        return Ok(token_grant_error(
            "invalid_request",
            "'resource' is required for the refresh_token grant",
        ));
    };

    let token_service = &state.browser_token_service;
    let Some(current) = token_service
        .lookup_refresh_context(refresh_token)
        .await
        .map_err(|error| {
            tracing::error!(%error, "MCP refresh context lookup failed");
            ApiError::internal("Internal server error")
        })?
    else {
        return Ok(token_grant_error(
            "invalid_grant",
            "refresh token is invalid or expired",
        ));
    };
    let Some(family) = token_service
        .lookup_refresh_family(current.family_id)
        .await
        .map_err(|error| {
            tracing::error!(%error, "MCP refresh family lookup failed");
            ApiError::internal("Internal server error")
        })?
    else {
        return Ok(token_grant_error(
            "invalid_grant",
            "refresh token is invalid or expired",
        ));
    };

    // Trusted bindings from the family record; the rotation re-checks every field atomically.
    let (Some(family_audience), Some(family_generation)) =
        (family.audience.clone(), family.mcp_token_generation)
    else {
        return Ok(token_grant_error(
            "invalid_grant",
            "refresh token is invalid or expired",
        ));
    };

    // Only MCP families rotate here; browser families rotate via the browser endpoint.
    if family.credential_class != CredentialClass::Mcp {
        return Ok(token_grant_error(
            "invalid_grant",
            "refresh token is invalid or expired",
        ));
    }

    if current.realm_id != realm_id {
        return Ok(token_grant_error("invalid_grant", "realm mismatch"));
    }
    if family_audience != request_resource {
        return Ok(token_grant_error(
            "invalid_target",
            "the 'resource' parameter must equal the resource this refresh token was issued for",
        ));
    }
    // Explicit scope must equal the granted set — refresh cannot widen or shift
    // what was authorized. External families defer to their branch below, whose
    // target is the narrowed intersection with the entry's CURRENT list.
    if let Some(scope) = req.scope.as_deref()
        && !family.external_family
    {
        let requested = match parse_mcp_scope(scope) {
            Ok(requested) => requested,
            Err((error, description)) => {
                return Ok(token_grant_error(&error, &description));
            }
        };
        if requested != family.allowed_scopes {
            return Ok(token_grant_error(
                "invalid_scope",
                "the refresh grant cannot change the granted scope set; restart authorization for a different scope",
            ));
        }
    }

    let origin = crate::oidc_discovery::build_realm_oauth_origin(state, realm_id).await?;
    let canonical = crate::mcp_metadata::build_mcp_resource_uri(&origin, realm_id);

    let user_id = uuid::Uuid::parse_str(&current.user_id)
        .map_err(|_| ApiError::internal("Internal server error".to_string()))?;
    let user = state
        .user_repository
        .get_user_by_id(user_id)
        .await
        .map_err(|error| {
            tracing::error!(%error, %user_id, "MCP refresh user lookup failed");
            ApiError::internal("Internal server error")
        })?;
    if user.realm_id != realm_id || user.status.is_disabled() {
        return Ok(token_grant_error(
            "invalid_grant",
            "refresh token is invalid or expired",
        ));
    }

    if !herald_core::domain::client::is_cimd_client_id(request_client_id) {
        let app = state
            .service
            .client_service()
            .get_client_app_by_client_id(realm_id, request_client_id)
            .await
            .map_err(map_client_error)?;
        if let Err(err) = herald_api_auth::eic_access_gate::enforce_issuance(
            state,
            realm_id,
            user_id,
            &app,
            family.mfa_verified,
        )
        .await
        {
            if err.status().is_server_error() {
                return Err(err);
            }
            return Ok(token_grant_error(
                "invalid_grant",
                "Application access denied",
            ));
        }
    }
    if family_audience == canonical {
        // CIMD: no client_app row; the Lua binding re-checks (realm/client/
        // audience/generation) remain authoritative; user checks above still ran.
        let is_cimd_family = family.client_generation.is_none()
            && is_cimd_family_key(realm_id, request_client_id, family.client_app_id);
        if !is_cimd_family {
            // Disabled (and possibly re-enabled) since issuance: family dead by construction.
            if let Some(rejection) = recheck_registered_client(
                state,
                realm_id,
                request_client_id,
                family.client_app_id,
                family_generation,
                "refresh token is invalid or expired",
            )
            .await?
            {
                return Ok(rejection);
            }
        }

        let scope_wire_value = mcp_scope_wire(&family.allowed_scopes);
        let binding = RefreshBinding {
            realm_id: family.realm_id.clone(),
            client_app_id: family.client_app_id,
            audience: family_audience,
            mcp_token_generation: family_generation,
        };
        match token_service
            .refresh_mcp(refresh_token, &current, &family, &binding)
            .await
        {
            Ok(tokens) => Ok(mcp_token_response(&McpTokenResponse {
                access_token: tokens.access_token,
                refresh_token: tokens.refresh_token,
                token_type: tokens.token_type,
                expires_in: tokens.expires_in,
                refresh_expires_in: tokens.refresh_expires_in,
                scope: scope_wire_value,
            })),
            Err(RefreshError::Invalid) | Err(RefreshError::ReuseDetected) => {
                tracing::warn!(realm_id = %realm_id, client_id = %request_client_id, ip = %ip, "MCP refresh rejected");
                Ok(token_grant_error(
                    "invalid_grant",
                    "refresh token is invalid, expired, or revoked",
                ))
            }
        }
    } else {
        // The entry is the audience's kill switch: disabled/deleted entries refuse
        // every refresh; re-enabling does not revive families (generation
        // monotonicity); a client disable-re-enable is mirrored by the frozen generation.
        let entry = state
            .external_mcp_resource_repo
            .find_enabled_by_uri(realm_id, &family_audience)
            .await
            .map_err(|error| {
                tracing::error!(
                    %error,
                    realm_id = %realm_id,
                    resource = %family_audience,
                    "External MCP resource lookup failed at refresh"
                );
                ApiError::internal("Internal server error".to_string())
            })?;
        let Some(entry) = entry else {
            return Ok(token_grant_error(
                "invalid_target",
                "the resource is not an enabled external MCP resource in this realm",
            ));
        };
        if entry.generation != family_generation {
            // Disabled/re-enabled since issuance: family dead by construction (US-MSA-002 s2).
            return Ok(token_grant_error(
                "invalid_grant",
                "refresh token is invalid, expired, or revoked",
            ));
        }

        if !family.external_family {
            // Non-canonical audience without the external marker is corrupt — refuse closed.
            return Ok(token_grant_error(
                "invalid_grant",
                "refresh token is invalid, expired, or revoked",
            ));
        }
        let external_scopes = family.external_scopes.clone().unwrap_or_default();

        match family.client_generation {
            Some(client_generation) => {
                if let Some(rejection) = recheck_registered_client(
                    state,
                    realm_id,
                    request_client_id,
                    family.client_app_id,
                    client_generation,
                    "refresh token is invalid, expired, or revoked",
                )
                .await?
                {
                    return Ok(rejection);
                }
            }
            None => {
                if !is_cimd_family_key(realm_id, request_client_id, family.client_app_id) {
                    return Ok(token_grant_error("invalid_grant", "client mismatch"));
                }
            }
        }

        // Intersection with the entry's CURRENT list (PRD §4.1: narrowing takes
        // effect at the latest on the next renewal). Empty → nothing left to authorize.
        let entry_scopes =
            crate::mcp_metadata::stored_scope_set(&entry.scopes, realm_id, &family_audience)?;
        // Family scopes are sorted; the filter keeps that order.
        let intersection: Vec<String> = external_scopes
            .into_iter()
            .filter(|token| entry_scopes.contains(token))
            .collect();
        if intersection.is_empty() {
            return Ok(token_grant_error(
                "invalid_scope",
                "no requested scope remains allowed for this resource",
            ));
        }
        // Explicit scope must equal what this renewal grants — the intersection,
        // not the frozen issuance-time set: after an admin narrows the entry, a
        // client echoing its last refresh's scope must still pass (RFC 6749 §6).
        if let Some(scope) = req.scope.as_deref() {
            let requested = crate::mcp_metadata::normalized_scope_tokens(scope);
            if requested != intersection {
                return Ok(token_grant_error(
                    "invalid_scope",
                    "the refresh grant cannot change the granted scope set; restart authorization for a different scope",
                ));
            }
        }
        let scope_wire_value = intersection.join(" ");

        // Signing key fetched BEFORE the rotation commits (Postgres vs Redis):
        // fetching after would strand a committed rotation whose 5xx retry trips
        // reuse detection and kills the family on a transient failure.
        let active_key = fetch_active_signing_key(state, realm_id).await?;

        let binding = RefreshBinding {
            realm_id: family.realm_id.clone(),
            client_app_id: family.client_app_id,
            audience: family_audience,
            mcp_token_generation: entry.generation,
        };
        let rotation = match token_service
            .refresh_external_mcp(refresh_token, &current, &family, &binding)
            .await
        {
            Ok(rotation) => rotation,
            Err(RefreshError::Invalid) | Err(RefreshError::ReuseDetected) => {
                tracing::warn!(realm_id = %realm_id, client_id = %request_client_id, ip = %ip, "External MCP refresh rejected");
                return Ok(token_grant_error(
                    "invalid_grant",
                    "refresh token is invalid, expired, or revoked",
                ));
            }
        };

        // New access credential is the audience-bound JWT; no opaque access record.
        // Signing is the only remaining post-rotation failure surface.
        let claims = crate::external_token::build_external_access_claims(
            realm_id,
            request_client_id,
            &current.user_id,
            &binding.audience,
            &scope_wire_value,
            &origin,
            chrono::Utc::now().timestamp(),
        );
        let access_token = crate::external_token::issue_external_access_token(claims, &active_key)?;

        Ok(mcp_token_response(&McpTokenResponse {
            access_token,
            refresh_token: rotation.refresh_token,
            token_type: "Bearer".to_string(),
            expires_in: BROWSER_ACCESS_TOKEN_TTL_SECONDS,
            refresh_expires_in: rotation.refresh_expires_in,
            scope: scope_wire_value,
        }))
    }
}

fn map_client_error(
    error: herald_core::domain::common::entities::app_errors::CoreError,
) -> ApiError {
    use herald_core::domain::common::entities::app_errors::CoreError;
    match error {
        CoreError::NotFound => ApiError::bad_request("OAuth client app is not enabled"),
        error => {
            tracing::error!(%error, "OAuth Client App lookup failed");
            ApiError::internal("Internal server error")
        }
    }
}

fn validate_code_bindings(
    stored_client_id: &str,
    stored_redirect_uri: &str,
    stored_realm_id: &str,
    stored_code_challenge: &str,
    realm_id: &str,
    request: &TokenRequest,
) -> Result<(), ApiError> {
    if stored_client_id != request.client_id.as_deref().unwrap_or("") {
        return Err(ApiError::bad_request("client_id mismatch"));
    }
    if stored_redirect_uri != request.redirect_uri.as_deref().unwrap_or("") {
        return Err(ApiError::bad_request("redirect_uri mismatch"));
    }
    if stored_realm_id != realm_id {
        return Err(ApiError::bad_request("realm_id mismatch"));
    }
    if !verify_pkce(
        request.code_verifier.as_deref().unwrap_or(""),
        stored_code_challenge,
    ) {
        return Err(ApiError::bad_request("PKCE verification failed"));
    }
    Ok(())
}

pub(crate) fn validate_first_party_redirect(
    frontend_url: &str,
    redirect_uri: &str,
) -> Result<(), ApiError> {
    let expected = format!(
        "{}{}",
        frontend_url.trim_end_matches('/'),
        FIRST_PARTY_CALLBACK_PATH
    );
    url::Url::parse(&expected).map_err(|_| ApiError::internal("Frontend URL is invalid"))?;
    if redirect_uri != expected {
        return Err(ApiError::bad_request("redirect_uri mismatch"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::header::{CONTENT_TYPE, HeaderMap};

    fn json_headers() -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, "application/json".parse().unwrap());
        headers
    }

    fn form_headers() -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            CONTENT_TYPE,
            "application/x-www-form-urlencoded".parse().unwrap(),
        );
        headers
    }

    // WHY: standard OIDC clients (Grafana-style) POST form-encoded per RFC
    // 6749 §4.1.3; the JSON body must not be the only wire form.
    #[test]
    fn parse_token_request_accepts_form_and_json_bodies() {
        let from_form = parse_token_request(
            &form_headers(),
            b"grant_type=authorization_code&code=code-123&redirect_uri=https%3A%2F%2Fapp.example.com%2Fcb&client_id=client-a&code_verifier=verifier",
        )
        .expect("form-encoded token request must parse");
        assert_eq!(from_form.grant_type, "authorization_code");
        assert_eq!(from_form.code.as_deref(), Some("code-123"));
        assert_eq!(
            from_form.redirect_uri.as_deref(),
            Some("https://app.example.com/cb")
        );
        assert_eq!(from_form.client_id.as_deref(), Some("client-a"));
        assert_eq!(from_form.code_verifier.as_deref(), Some("verifier"));

        let json_body = serde_json::json!({
            "grant_type": "authorization_code",
            "code": "code-123",
            "redirect_uri": "https://app.example.com/cb",
            "client_id": "client-a",
            "code_verifier": "verifier",
        })
        .to_string()
        .into_bytes();
        let from_json = parse_token_request(&json_headers(), &json_body)
            .expect("JSON token request must keep parsing");
        assert_eq!(from_json.code, from_form.code);
    }

    #[test]
    fn parse_token_request_accepts_refresh_grant_fields() {
        let from_form = parse_token_request(
            &form_headers(),
            b"grant_type=refresh_token&refresh_token=rt&client_id=herald-mcp&resource=https%3A%2F%2Fh.example%2Fmcp%2Facme",
        )
        .expect("refresh grant form body must parse");
        assert_eq!(from_form.grant_type, "refresh_token");
        assert_eq!(from_form.refresh_token.as_deref(), Some("rt"));
        assert_eq!(
            from_form.resource.as_deref(),
            Some("https://h.example/mcp/acme")
        );
    }

    #[test]
    fn parse_token_request_rejects_unparseable_bodies() {
        // Well-formed unknown pairs parse (all-Option fields, grant-validated
        // later); JSON rejects non-JSON bytes and wrongly-typed fields.
        assert!(parse_token_request(&form_headers(), b"grant_type=code&x=1").is_ok());
        assert!(parse_token_request(&json_headers(), b"not json at all").is_err());
        assert!(parse_token_request(&json_headers(), br#"{"grant_type": 5}"#).is_err());
    }

    // WHY (openid-connect.md §5.1 dual encoding): standard OIDC clients read
    // the OpenAPI contract; a JSON-only requestBody hides the RFC 6749 form path.
    #[test]
    fn openapi_token_request_body_declares_json_and_form() {
        use utoipa::OpenApi as _;
        let doc = crate::ApiDoc::openapi();
        let item = doc
            .paths
            .paths
            .get("/api/oauth/{realmId}/token")
            .expect("token path must be registered in ApiDoc");
        let post = item
            .post
            .as_ref()
            .expect("token path must have a POST operation");
        let request_body = post
            .request_body
            .as_ref()
            .expect("token operation must declare a request body");
        // utoipa 6: #[utoipa::path] always inlines the requestBody — a $ref
        // would leave the RFC 6749 form path undocumented.
        let content = match request_body {
            utoipa::openapi::RefOr::T(body) => &body.content,
            utoipa::openapi::RefOr::Ref(_) => panic!("token requestBody must be inline"),
        };
        for content_type in ["application/json", "application/x-www-form-urlencoded"] {
            assert!(
                content.contains_key(content_type),
                "token requestBody must declare {content_type}; declared: {:?}",
                content.keys().collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn verify_pkce_correct_challenge() {
        // Known RFC 7636 test vector (SHA256 + BASE64URL, no pad).
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let challenge = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
        assert!(verify_pkce(verifier, challenge));
    }

    #[test]
    fn verify_pkce_wrong_verifier_fails() {
        let challenge = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
        assert!(!verify_pkce("wrong_verifier", challenge));
    }

    #[test]
    fn verify_pkce_empty_inputs() {
        let hash = {
            let mut h = Sha256::new();
            h.update(b"");
            URL_SAFE_NO_PAD.encode(h.finalize())
        };
        assert!(verify_pkce("", &hash));
    }

    // WHY: RFC 7636 verifier bounds are part of the MCP PKCE contract; a
    // violating verifier must fail shape validation, not just digest-mismatch.
    #[test]
    fn pkce_verifier_shape_follows_rfc7636() {
        assert!(validate_pkce_verifier("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk").is_ok());
        assert!(validate_pkce_verifier("short").is_err());
        let long = "a".repeat(129);
        assert!(validate_pkce_verifier(&long).is_err());
        assert!(validate_pkce_verifier(&"b".repeat(43)).is_ok());
        let bad_charset = "c".repeat(42) + "!";
        assert!(validate_pkce_verifier(&bad_charset).is_err());
    }

    // WHY: the stable wire order is the contract clients use to diff authorizations.
    #[test]
    fn mcp_scope_wire_is_sorted_and_space_joined() {
        let scopes: HashSet<CredentialScope> = [
            CredentialScope::McpSubscriptionsRead,
            CredentialScope::McpProfileRead,
        ]
        .into_iter()
        .collect();
        assert_eq!(
            mcp_scope_wire(&scopes),
            "mcp:profile:read mcp:subscriptions:read"
        );
        assert_eq!(mcp_scope_wire(&HashSet::new()), "");
    }

    #[test]
    fn parse_mcp_scope_rejects_non_mcp_tokens() {
        assert!(parse_mcp_scope("mcp:profile:read mcp:points:read").is_ok());
        assert!(parse_mcp_scope("openid").is_err());
        assert!(parse_mcp_scope("mcp:admin:write").is_err());
        assert!(parse_mcp_scope("").unwrap().is_empty());
    }

    #[test]
    fn first_party_redirect_must_exactly_match_server_frontend_callback() {
        assert!(
            validate_first_party_redirect("https://herald.test/", "https://herald.test/callback")
                .is_ok()
        );
        assert!(
            validate_first_party_redirect("https://herald.test", "https://evil.test/callback")
                .is_err()
        );
        assert!(
            validate_first_party_redirect(
                "https://herald.test",
                "https://herald.test/callback/extra"
            )
            .is_err()
        );
    }

    #[test]
    fn first_party_wrong_client_app_is_rejected_by_code_binding() {
        let request = TokenRequest {
            grant_type: "authorization_code".into(),
            code: Some("one-time-code".into()),
            redirect_uri: Some("https://herald.test/callback".into()),
            client_id: Some("attacker-client".into()),
            code_verifier: Some("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk".into()),
            refresh_token: None,
            resource: None,
            scope: None,
        };
        assert!(
            validate_code_bindings(
                "admin-web-console",
                "https://herald.test/callback",
                "admin",
                "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM",
                "admin",
                &request,
            )
            .is_err(),
            "an authorization code must remain bound to its original Client App"
        );
    }
}
