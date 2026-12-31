use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::IntoResponse,
};
use serde::Deserialize;
use utoipa::ToSchema;

use herald_api_base::application::http::auth::util::{ClientIp, rate_limit_hit};
use herald_api_base::application::http::server::api_entities::{ApiError, ErrorResponse};
use herald_api_base::application::http::state::AppState;
use herald_core::domain::client::ADMIN_WEB_CONSOLE_CLIENT_ID;
use herald_core::domain::security_constants::{
    OAUTH_AUTHORIZE_EXTRA_PARAM_MAX_BYTES, OAUTH_AUTHORIZE_IP_RATE_LIMIT, OAUTH_STATE_TTL_SECONDS,
};

#[derive(Debug, Deserialize, ToSchema)]
pub struct AuthorizeQueryParams {
    pub client_id: String,
    pub redirect_uri: String,
    pub state: String,
    #[serde(default = "default_response_type")]
    pub response_type: String,
    pub code_challenge: String,
    pub code_challenge_method: Option<String>,
    /// Only the literal `openid` token has meaning (triggers id_token issuance); other tokens
    /// are stored verbatim. The built-in MCP client may only carry the four `mcp:*:read` tokens.
    pub scope: Option<String>,
    /// OIDC security parameter, echoed into the issued id_token's `nonce` claim.
    pub nonce: Option<String>,
    /// RFC 8707 resource indicator: required on the built-in MCP client (must equal the realm's
    /// canonical MCP URI) and on CIMD clients; other clients may name only an enabled whitelisted
    /// external MCP resource.
    pub resource: Option<String>,
}

fn default_response_type() -> String {
    "code".to_string()
}

/// OAuth authorize endpoint (Authorization Code + PKCE)
///
/// Initiates the Authorization Code + PKCE flow:
/// 1. Validates client_id exists and is enabled
/// 2. Validates redirect_uri is in whitelist (exact match only)
/// 3. Validates PKCE code_challenge_method (must be S256 if provided)
/// 4. Stores state token with PKCE parameters in Redis (5 minutes TTL)
/// 5. Redirects to the OAuth consent page with OAuth parameters
///
/// # Arguments
/// * `realm_id` - Realm identifier
/// * `params` - OAuth query parameters (client_id, redirect_uri, state, response_type, code_challenge, code_challenge_method)
///
/// # Returns
/// * 302 redirect to the OAuth consent page with OAuth parameters
///
/// # Errors
/// * 400 - Invalid parameters (missing client_id, redirect_uri, state, or code_challenge)
/// * 400 - Invalid response_type (must be "code")
/// * 400 - Unsupported code_challenge_method (must be "S256")
/// * 404 - Client not found
/// * 403 - Client app is disabled
/// * 400 - Redirect URI not in whitelist
#[utoipa::path(
    get,
    path = "/api/oauth/{realmId}/authorize",
    tag = "oauth",
    params(
        ("realmId" = String, Path, description = "Realm ID"),
        ("client_id" = String, Query, description = "OAuth Client ID"),
        ("redirect_uri" = String, Query, description = "Redirect URI (must be in whitelist, exact match)"),
        ("state" = String, Query, description = "State token (CSRF protection)"),
        ("response_type" = String, Query, description = "Response type (must be 'code')"),
        ("code_challenge" = String, Query, description = "PKCE code challenge (SHA256 + Base64url)"),
        ("code_challenge_method" = Option<String>, Query, description = "PKCE method (must be 'S256' if provided, defaults to S256)"),
        ("scope" = Option<String>, Query, description = "Space-delimited scope tokens; presence of the literal 'openid' token triggers id_token issuance, other tokens are not interpreted. On the canonical own-MCP resource only the four mcp:*:read scopes are accepted (absent defaults to mcp:profile:read on the built-in client); on an external MCP resource the tokens must be a subset of the whitelist entry's declared scopes and 'openid' is refused"),
        ("nonce" = Option<String>, Query, description = "OIDC nonce, echoed into the id_token nonce claim when openid is requested"),
        ("resource" = Option<String>, Query, description = "RFC 8707 resource indicator; required on the built-in MCP client (must equal the realm's canonical {origin}/mcp/{realmId} URI) and on CIMD self-asserted clients (their whitelisted resource); other clients may carry it only to authorize an enabled whitelisted external MCP resource")
    ),
    responses(
        (status = 302, description = "Redirect to /{realmId}/auth/consent with OAuth parameters"),
        (status = 400, description = "Bad request", body = ErrorResponse),
        (status = 403, description = "Client app is disabled", body = ErrorResponse),
        (status = 404, description = "Client not found", body = ErrorResponse)
    )
)]
pub async fn oauth_authorize(
    Path(realm_id): Path<String>,
    Query(params): Query<AuthorizeQueryParams>,
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
) -> Result<impl IntoResponse, ApiError> {
    if params.response_type != "code" {
        return Err(ApiError::bad_request(format!(
            "Invalid response_type '{}'. Only 'code' is supported.",
            params.response_type
        )));
    }

    // Per-IP cap: each request costs a client_app DB read and a Redis state write.
    rate_limit_hit(
        &state,
        format!("rl:oauth-authorize:ip:{ip}"),
        OAUTH_AUTHORIZE_IP_RATE_LIMIT.0,
        OAUTH_AUTHORIZE_IP_RATE_LIMIT.1,
    )
    .await?;

    // Validate code_challenge_method (only S256 is supported)
    if let Some(ref method) = params.code_challenge_method
        && method != "S256"
    {
        return Err(ApiError::bad_request(format!(
            "Unsupported code_challenge_method '{}'. Only 'S256' is supported.",
            method
        )));
    }

    // Size bound: scope/nonce/resource are stored verbatim in the state value and `state` becomes
    // the Redis KEY name, so an unauthenticated caller must not turn /authorize into a storage write primitive.
    for (name, value) in [
        ("scope", params.scope.as_deref()),
        ("nonce", params.nonce.as_deref()),
        ("resource", params.resource.as_deref()),
        ("code_challenge", Some(params.code_challenge.as_str())),
        ("state", Some(params.state.as_str())),
    ] {
        if let Some(value) = value
            && value.len() > OAUTH_AUTHORIZE_EXTRA_PARAM_MAX_BYTES
        {
            return Err(ApiError::bad_request(format!(
                "'{name}' exceeds {OAUTH_AUTHORIZE_EXTRA_PARAM_MAX_BYTES} bytes"
            )));
        }
    }

    // CIMD clients self-assert via their https metadata document (no client_app row); the https-URL
    // shape and the registered client_id charset are disjoint, so the paths are unambiguous.
    let is_preset_mcp = herald_core::domain::client::is_mcp_client(&params.client_id);
    enum ResolvedClient {
        Registered {
            redirect_uris: Vec<String>,
            first_party: bool,
        },
        Cimd,
    }
    // Resolved once here and carried on the state record (like `iss`) so the exchange never
    // re-fetches the document just for the family-meta label.
    let mut cimd_display_name: Option<String> = None;
    let client = if herald_core::domain::client::is_cimd_client_id(&params.client_id) {
        let resolved =
            crate::cimd::resolve_cimd_client(&state, &realm_id, &params.client_id, &ip).await?;
        cimd_display_name = Some(resolved.display_name);
        // Callback must match the document first; a CIMD failure is a plain 400
        // (callback not yet trusted → never an OAuth error redirect).
        let redirect_ok = resolved.document.redirect_uris.iter().any(|entry| {
            if cimd_entry_is_loopback_template(entry) {
                // Port-free loopback entries act as templates (RFC 8252 native clients bind an ephemeral port).
                mcp_loopback_redirect_matches(std::slice::from_ref(entry), &params.redirect_uri)
            } else {
                entry == &params.redirect_uri
            }
        });
        if !redirect_ok {
            tracing::debug!(
                realm_id = %realm_id,
                client_id = %params.client_id,
                redirect_uri = %params.redirect_uri,
                "OAuth authorize failed: redirect_uri not declared in CIMD metadata document"
            );
            return Err(ApiError::bad_request(format!(
                "Redirect URI '{}' is not declared in the client metadata document for '{}'",
                params.redirect_uri, params.client_id
            )));
        }
        ResolvedClient::Cimd
    } else {
        let client_row = sqlx::query_as::<_, (String, String, bool, bool)>(
            "SELECT id::text, redirect_uris::text, enabled, is_first_party FROM client_app
             WHERE realm_id = $1 AND client_id = $2",
        )
        .bind(&realm_id)
        .bind(&params.client_id)
        .fetch_optional(&state.pool)
        .await
        .map_err(|e| {
            tracing::error!(
                realm_id = %realm_id,
                client_id = %params.client_id,
                error = %e,
                "Database query failed: client_app lookup"
            );
            ApiError::internal("Database query failed".to_string())
        })?;

        let Some((_id, redirect_uris, enabled, is_first_party)) = client_row else {
            tracing::debug!(
                realm_id = %realm_id,
                client_id = %params.client_id,
                "OAuth authorize failed: client app not found"
            );
            return Err(ApiError::not_found(format!(
                "Client app with client_id '{}' not found in realm '{}'",
                params.client_id, realm_id
            )));
        };

        if !enabled {
            tracing::debug!(
                realm_id = %realm_id,
                client_id = %params.client_id,
                "OAuth authorize failed: client app is disabled"
            );
            return Err(ApiError::forbidden("Client app is disabled".to_string()));
        }
        let redirect_uris: Vec<String> = serde_json::from_str(&redirect_uris)
            .map_err(|_| ApiError::internal("Failed to parse redirect URIs".to_string()))?;
        ResolvedClient::Registered {
            redirect_uris,
            first_party: is_first_party,
        }
    };

    if let ResolvedClient::Registered {
        redirect_uris,
        first_party,
    } = &client
    {
        if is_preset_mcp {
            // MCP-only loopback matching (RFC 8252 §7.3): scheme/host/path equal a registered
            // template with ANY port; HTTP loopback acceptable in production for this whitelist class.
            if !mcp_loopback_redirect_matches(redirect_uris, &params.redirect_uri) {
                tracing::debug!(
                    realm_id = %realm_id,
                    client_id = %params.client_id,
                    redirect_uri = %params.redirect_uri,
                    "OAuth authorize failed: MCP redirect_uri not in loopback whitelist"
                );
                return Err(ApiError::bad_request(format!(
                    "Redirect URI '{}' is not in the whitelist for client '{}'",
                    params.redirect_uri, params.client_id
                )));
            }
        } else {
            // Enforce HTTPS in production. Local OAuth clients use localhost HTTP in dev/demo.
            herald_core::domain::client::validation::validate_redirect_uri(
                &params.redirect_uri,
                !herald_core::config::is_production(&state.app_env),
            )
            .map_err(|e| ApiError::bad_request(format!("Invalid redirect_uri: {}", e)))?;

            let is_whitelisted = if *first_party {
                crate::token::validate_first_party_redirect(
                    &state.public_base_url,
                    &params.redirect_uri,
                )
                .is_ok()
            } else {
                redirect_uris.contains(&params.redirect_uri)
            };

            if !is_whitelisted {
                tracing::debug!(
                    realm_id = %realm_id,
                    client_id = %params.client_id,
                    redirect_uri = %params.redirect_uri,
                    "OAuth authorize failed: redirect_uri not in whitelist"
                );
                return Err(ApiError::bad_request(format!(
                    "Redirect URI '{}' is not in the whitelist for client '{}'",
                    params.redirect_uri, params.client_id
                )));
            }
        }
    }

    // The issuer rides every seeded state so every code/error redirect can attach it (RFC 9207).
    let origin = crate::oidc_discovery::build_realm_oauth_origin(&state, &realm_id).await?;
    let issuer = crate::oidc_discovery::build_issuer(&origin, &realm_id);
    let canonical = crate::mcp_metadata::build_mcp_resource_uri(&origin, &realm_id);

    // MCP-class behavior is driven by the flow (a `resource` parameter, or the preset MCP client),
    // never by client identity. CIMD identities are resource-bound by construction; refused here
    // after callback validation so the §4.1.2.1 error redirect reaches the client.
    if matches!(client, ResolvedClient::Cimd) && params.resource.is_none() {
        tracing::debug!(
            realm_id = %realm_id,
            client_id = %params.client_id,
            "OAuth authorize failed: CIMD client without resource parameter"
        );
        return Ok(mcp_authorize_error_redirect(
            &params.redirect_uri,
            &params.state,
            "invalid_target",
            "A self-asserted (CIMD) client must send the 'resource' parameter",
            Some(&issuer),
        ));
    }
    let resource_flow = params.resource.is_some() || is_preset_mcp;
    let mcp_resource: Option<(String, Option<String>)> = if resource_flow {
        let Some(resource) = params.resource.as_deref() else {
            tracing::debug!(
                realm_id = %realm_id,
                client_id = %params.client_id,
                "MCP authorize failed: missing resource parameter"
            );
            return Ok(mcp_authorize_error_redirect(
                &params.redirect_uri,
                &params.state,
                "invalid_target",
                "The 'resource' parameter must equal this realm's canonical MCP resource URI",
                Some(&issuer),
            ));
        };

        if resource == canonical {
            // Own canonical resource: the four-scope contract applies to every client class.
            // Absent scope defaults to the profile-read minimum; an explicitly empty scope is
            // the empty set (the client can connect and list tools; every self tool challenges).
            let normalized_scope = match params.scope.as_deref() {
                None => Some(herald_core::domain::authentication::MCP_DEFAULT_SCOPE.to_string()),
                Some("") => Some(String::new()),
                Some(scope) => {
                    let mut tokens = Vec::new();
                    for token in scope.split_whitespace() {
                        match herald_core::domain::authentication::CredentialScope::from_mcp_wire(
                            token,
                        ) {
                            Some(_) => tokens.push(token.to_string()),
                            None => {
                                tracing::debug!(
                                    realm_id = %realm_id,
                                    token = %token,
                                    "MCP authorize failed: invalid scope token"
                                );
                                return Ok(mcp_authorize_error_redirect(
                                    &params.redirect_uri,
                                    &params.state,
                                    "invalid_scope",
                                    "Only the mcp:profile:read, mcp:points:read, mcp:transactions:read, mcp:subscriptions:read and mcp:admin:read scopes are supported",
                                    Some(&issuer),
                                ));
                            }
                        }
                    }
                    Some(tokens.join(" "))
                }
            };
            Some((resource.to_string(), normalized_scope))
        } else {
            // External resource: the realm whitelist is the only target authority;
            // miss/disabled entry → invalid_target redirect to the validated callback.
            let entry = state
                .external_mcp_resource_repo
                .find_enabled_by_uri(&realm_id, resource)
                .await
                .map_err(|e| {
                    tracing::error!(
                        realm_id = %realm_id,
                        resource = %resource,
                        error = %e,
                        "Database query failed: external MCP resource lookup"
                    );
                    ApiError::internal("Database query failed".to_string())
                })?;
            let Some(entry) = entry else {
                tracing::debug!(
                    realm_id = %realm_id,
                    resource = %resource,
                    "OAuth authorize failed: resource not an enabled external entry"
                );
                return Ok(mcp_authorize_error_redirect(
                    &params.redirect_uri,
                    &params.state,
                    "invalid_target",
                    "The 'resource' parameter is not an enabled external MCP resource in this realm",
                    Some(&issuer),
                ));
            };

            // Requested tokens must be a subset of the entry's declared scopes (an empty list
            // authorizes nothing); `openid` refused — the identity layer never couples to an external resource.
            let allowed =
                crate::mcp_metadata::stored_scope_set(&entry.scopes, &realm_id, resource)?;
            let requested: Vec<String> = match params.scope.as_deref() {
                None | Some("") => Vec::new(),
                Some(scope) => {
                    let tokens = crate::mcp_metadata::normalized_scope_tokens(scope);
                    if tokens.iter().any(|token| token == "openid") {
                        return Ok(mcp_authorize_error_redirect(
                            &params.redirect_uri,
                            &params.state,
                            "invalid_scope",
                            "The 'openid' scope is not available for external MCP resources",
                            Some(&issuer),
                        ));
                    }
                    if let Some(unknown) = tokens.iter().find(|token| !allowed.contains(*token)) {
                        return Ok(mcp_authorize_error_redirect(
                            &params.redirect_uri,
                            &params.state,
                            "invalid_scope",
                            &format!("Scope '{unknown}' is not allowed for this resource"),
                            Some(&issuer),
                        ));
                    }
                    tokens
                }
            };
            // A scope-less external authorization has nothing to renew: the refresh renewal rule
            // refuses an empty intersection (PRD §4.1), so its refresh token would be dead on arrival.
            if requested.is_empty() {
                return Ok(mcp_authorize_error_redirect(
                    &params.redirect_uri,
                    &params.state,
                    "invalid_scope",
                    "An external MCP resource authorization must request at least one scope",
                    Some(&issuer),
                ));
            }
            Some((resource.to_string(), Some(requested.join(" "))))
        }
    } else {
        None
    };

    // Resolve the login-continuation client BEFORE the state is seeded: a realm that cannot
    // resolve one has no working login entrance, so fail here rather than leave a pending state.
    let login_client_id = resolve_login_client_id(&state, &realm_id).await?;

    let state_key = format!("oauth:state:{}", params.state);
    let mut state_value = serde_json::json!({
        "client_id": params.client_id,
        "realm_id": realm_id,
        "redirect_uri": params.redirect_uri,
        "code_challenge": params.code_challenge,
        "code_challenge_method": params.code_challenge_method.as_deref().unwrap_or("S256"),
    });
    // OIDC fields added only when present, keeping non-OIDC state byte-identical; the MCP flow
    // writes its normalized scope and canonical resource instead of the raw parameters.
    let (stored_scope, stored_resource) = match &mcp_resource {
        Some((resource, normalized_scope)) => (normalized_scope.clone(), Some(resource.clone())),
        None => (params.scope.clone(), None),
    };
    herald_api_auth::oauth_oidc::insert_optional_oidc_fields(
        &mut state_value,
        herald_api_auth::oauth_oidc::OptionalAuthorizeParams {
            scope: stored_scope.as_deref(),
            nonce: params.nonce.as_deref(),
            resource: stored_resource.as_deref(),
            client_name: cimd_display_name.as_deref(),
            auth_method: None,
        },
    );
    state_value
        .as_object_mut()
        .expect("state value is a JSON object")
        .insert("iss".to_string(), serde_json::Value::from(issuer.as_str()));
    let state_value = state_value.to_string();

    // SET NX: a state token must not overwrite a pending transaction — anyone learning a victim's
    // state value could re-seed it with their own client_id/redirect_uri/PKCE (state fixation).
    // Reused pending state is rejected; clients generate fresh state per flow.
    let seeded = state
        .cache
        .set_if_absent(
            &state_key,
            state_value.as_bytes().to_vec(),
            OAUTH_STATE_TTL_SECONDS,
        )
        .await
        .map_err(|_| ApiError::internal("Internal server error".to_string()))?;
    if !seeded {
        tracing::warn!(
            realm_id = %realm_id,
            client_id = %params.client_id,
            "OAuth authorize rejected: state already pending (replay/fixation attempt)"
        );
        return Err(ApiError::bad_request(
            "state is already in use; start a new authorize flow with a fresh state".to_string(),
        ));
    }

    tracing::debug!(
        realm_id = %realm_id,
        client_id = %params.client_id,
        redirect_uri = %params.redirect_uri,
        "OAuth authorize successful: redirecting to consent page"
    );

    // The browser carries no Herald credential on this navigation (sessions are Bearer tokens held
    // by the SPA, not cookies), so authenticated-vs-anonymous branching happens in the SPA consent
    // route. `clientId` is the login-continuation client, not the OAuth client.
    let consent_url = format!(
        "/{}/auth/consent?clientId={}&oauthClientId={}&redirectUri={}&state={}",
        urlencoding::encode(&realm_id),
        urlencoding::encode(&login_client_id),
        urlencoding::encode(&params.client_id),
        urlencoding::encode(&params.redirect_uri),
        urlencoding::encode(&params.state)
    );

    Ok((
        StatusCode::FOUND,
        [(axum::http::header::LOCATION, consent_url)],
    )
        .into_response())
}

/// Resolves the first-party client the SPA login page binds the continuation session to.
/// `admin-web-console` is preferred (seeded on every creation path), but any enabled first-party
/// client serves; a realm with none is broken beyond this flow.
async fn resolve_login_client_id(state: &AppState, realm_id: &str) -> Result<String, ApiError> {
    let client_id = sqlx::query_scalar::<_, String>(
        "SELECT client_id FROM client_app
         WHERE realm_id = $1 AND enabled AND is_first_party
         ORDER BY (client_id = $2) DESC, created_at, client_id
         LIMIT 1",
    )
    .bind(realm_id)
    .bind(ADMIN_WEB_CONSOLE_CLIENT_ID)
    .fetch_optional(&state.pool)
    .await
    .map_err(|e| {
        tracing::error!(
            realm_id,
            error = %e,
            "Database query failed: first-party client lookup for login continuation"
        );
        ApiError::internal("Database query failed".to_string())
    })?;
    client_id.ok_or_else(|| {
        tracing::error!(
            realm_id,
            "OAuth authorize failed: realm has no enabled first-party client for the login continuation"
        );
        ApiError::internal(
            "No enabled first-party client in realm for login continuation".to_string(),
        )
    })
}

/// MCP-only redirect matching (RFC 8252 §7.3): must equal a registered port-free template on
/// scheme/host/path with an arbitrary port; user info, query and fragment rejected, non-loopback never matches.
pub(crate) fn mcp_loopback_redirect_matches(templates: &[String], redirect_uri: &str) -> bool {
    let Ok(url) = url::Url::parse(redirect_uri) else {
        return false;
    };
    if !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    if url.query().is_some() || url.fragment().is_some() {
        return false;
    }
    if !herald_core::domain::client::cimd::is_loopback_http_host(&url) {
        return false;
    }
    templates.iter().any(|template| {
        url::Url::parse(template).is_ok_and(|tpl| {
            tpl.port().is_none()
                && tpl.scheme() == url.scheme()
                && tpl.host_str() == url.host_str()
                && tpl.path() == url.path()
        })
    })
}

/// 302 to the (already validated) callback with `error`/`error_description`/`state`
/// (RFC 6749 §4.1.2.1) and `iss` (RFC 9207, error responses included).
fn mcp_authorize_error_redirect(
    redirect_uri: &str,
    state: &str,
    error: &str,
    description: &str,
    iss: Option<&str>,
) -> axum::response::Response {
    let mut url = url::Url::parse(redirect_uri).unwrap_or_else(|_| {
        url::Url::parse("http://127.0.0.1/callback").expect("valid fallback URL")
    });
    url.query_pairs_mut()
        .append_pair("error", error)
        .append_pair("error_description", description)
        .append_pair("state", state);
    herald_api_auth::oauth_oidc::append_iss(&mut url, iss);
    (
        StatusCode::FOUND,
        [(axum::http::header::LOCATION, url.to_string())],
    )
        .into_response()
}

/// Port-pinned loopback entries are exact-match declarations, not port-free templates (RFC 8252) —
/// see the test below for why the port check must stay.
fn cimd_entry_is_loopback_template(entry: &str) -> bool {
    url::Url::parse(entry).is_ok_and(|url| {
        url.scheme() == "http"
            && url.port().is_none()
            && herald_core::domain::client::cimd::is_loopback_http_host(&url)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn templates() -> Vec<String> {
        [
            "http://127.0.0.1/callback",
            "http://localhost/callback",
            "http://[::1]/callback",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect()
    }

    // The dynamic-port exemption is scoped to exactly the loopback templates; anything broader
    // would silently widen the MCP callback whitelist class.
    #[test]
    fn loopback_matcher_accepts_any_port_on_registered_templates() {
        let t = templates();
        for uri in [
            "http://127.0.0.1/callback",
            "http://127.0.0.1:43119/callback",
            "http://localhost:8080/callback",
            "http://[::1]:65535/callback",
        ] {
            assert!(mcp_loopback_redirect_matches(&t, uri), "must match {uri}");
        }
    }

    #[test]
    fn loopback_matcher_rejects_unregistered_shapes() {
        let t = templates();
        for uri in [
            // path drift
            "http://127.0.0.1:43119/other",
            "http://127.0.0.1:43119/callback/extra",
            // non-loopback hosts (incl. loopback subdomains)
            "http://evil.example/callback",
            "http://sub.localhost/callback",
            "http://127.0.0.2/callback",
            // scheme drift
            "https://127.0.0.1/callback",
            "http+unix:///run/socket",
            // extra URL parts
            "http://127.0.0.1:43119/callback?x=1",
            "http://127.0.0.1:43119/callback#frag",
            "http://user@127.0.0.1:43119/callback",
            "not a url",
        ] {
            assert!(!mcp_loopback_redirect_matches(&t, uri), "must reject {uri}");
        }
    }

    // A port-pinned loopback entry is a reachable declaration (fetcher gate), but the template
    // matcher refuses port-bearing templates, making it exact-match; dropping the port check
    // would kill every port-pinned loopback callback.
    #[test]
    fn cimd_loopback_template_predicate_requires_port_free_entry() {
        for template in [
            "http://127.0.0.1/callback",
            "http://localhost/cb",
            "http://[::1]/cb",
        ] {
            assert!(
                cimd_entry_is_loopback_template(template),
                "port-free loopback entry must act as a template: {template}"
            );
        }
        for exact in [
            "http://127.0.0.1:8377/callback",
            "http://localhost:8080/callback",
            "https://app.example.com/cb",
        ] {
            assert!(
                !cimd_entry_is_loopback_template(exact),
                "port-pinned loopback / https entries must be exact-match: {exact}"
            );
        }
    }
}
