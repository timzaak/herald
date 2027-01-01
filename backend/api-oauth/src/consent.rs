//! SPA consent backend half: the /authorize redirect carries no Herald credential (Bearer sessions
//! live in the SPA). `GET /consent` probes a pending transaction without consuming it; `POST /consent`
//! records the decision (approve mints the code, deny propagates `error=access_denied`), consuming
//! the one-time state either way. Grants are remembered at /token, so a completed authorization
//! makes the next authorize silent.

// serde_json::Value indexing is panic-free (missing/wrong-type reads yield Null, mapped to
// absence paths); clippy cannot see that contract, so it is silenced file-wide.
// Slice/array/str indexing must still use .get()/.first().
#![allow(clippy::indexing_slicing)]

use axum::{
    Extension, Json,
    extract::{Path, Query, State},
};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use herald_api_auth::consent_gate::evaluate_login_consent_gate;
use herald_api_base::application::http::auth::util::ClientIp;
use herald_api_base::application::http::rate_limit::rate_limit_hit;
use herald_api_base::application::http::server::api_entities::{ApiError, ErrorResponse};
use herald_api_base::application::http::state::AppState;
use herald_core::domain::audit::{
    ActorType, AuditAction, AuditCategory, AuditEventRepository, AuditResult, AuditTargetType,
    NewAuditEvent,
};
use herald_core::domain::authentication::{
    AuthMethod, Identity, TargetOperation, TokenCredentialContext,
};
use herald_core::domain::client::ports::ClientService;
use herald_core::domain::legal::LegalAgreementSummary;
use herald_core::domain::security_constants::DEFAULT_OAUTH_CODE_TTL_SECONDS;
use herald_core::domain::user::ports::UserRepository;

#[derive(Debug, Deserialize, ToSchema)]
pub struct ConsentProbeQueryParams {
    pub oauth_client_id: String,
    pub redirect_uri: String,
    pub state: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ConsentProbeResponse {
    /// True when the user must see the consent UI: no remembered grant (and not first-party).
    /// External-resource flows compare the requested scope set against the remembered grant — a larger ask re-asks.
    pub consent_required: bool,
    pub client_app_name: String,
    pub client_app_icon_url: Option<String>,
    /// How the client asserted its identity: `registered` (a client_app row) or `cimd` (self-asserted https metadata document).
    #[serde(rename = "clientKind")]
    pub client_kind: String,
    /// RFC 8707 target of the pending flow; `null` for browser flows.
    #[serde(rename = "resourceUri")]
    pub resource_uri: Option<String>,
    /// Normalized scope set the flow asks for; `null` for browser flows.
    #[serde(rename = "requestedScopes")]
    pub requested_scopes: Option<Vec<String>>,
    /// Remembered grant scopes; `null` when nothing is remembered yet (or for boolean-memory flows).
    #[serde(rename = "grantedScopes")]
    pub granted_scopes: Option<Vec<String>>,
    /// True when the current session's `auth_method` does not satisfy the target Client App's
    /// `phone_policy`; the client must complete `/api/user/reauth` (`sso_reauth`) before approval (US-SP-008).
    #[serde(rename = "reauthRequired")]
    pub reauth_required: bool,
    #[serde(rename = "mfaRequired")]
    pub mfa_required: bool,
    #[serde(rename = "mfaEnrollmentRequired")]
    pub mfa_enrollment_required: bool,
    #[serde(rename = "allowedReauthFactors")]
    pub allowed_reauth_factors: Vec<String>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct ConsentDecisionRequest {
    pub oauth_client_id: String,
    pub redirect_uri: String,
    pub state: String,
    pub approved: bool,
    /// Optional one-time `sso_reauth` ticket required when `reauthRequired` is true.
    #[serde(default, alias = "reauthToken")]
    #[schema(required = false)]
    pub reauth_token: Option<String>,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ConsentTicketExchangeRequest {
    pub ticket: String,
    #[serde(alias = "oauth_client_id")]
    pub oauth_client_id: String,
    #[serde(alias = "redirect_uri")]
    pub redirect_uri: String,
    pub state: String,
}

#[utoipa::path(
    post,
    path = "/api/oauth/{realmId}/consent/ticket",
    tag = "oauth",
    params(
        ("realmId" = String, Path, description = "Realm ID")
    ),
    request_body = ConsentTicketExchangeRequest,
    responses(
        (status = 200, description = "Browser token set issued for the consent flow", body = herald_core::domain::authentication::BrowserTokenSet),
        (status = 400, description = "Ticket does not match pending authorization", body = ErrorResponse),
        (status = 401, description = "Ticket missing, expired, or already used", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    )
)]
pub async fn oauth_consent_ticket_exchange(
    State(state): State<AppState>,
    Path(realm_id): Path<String>,
    Json(body): Json<ConsentTicketExchangeRequest>,
) -> Result<Json<herald_core::domain::authentication::BrowserTokenSet>, ApiError> {
    let payload = herald_api_auth::oauth_oidc::consume_consent_ticket(
        &state.cache,
        &realm_id,
        body.ticket.trim(),
        body.oauth_client_id.trim(),
        body.redirect_uri.trim(),
        body.state.trim(),
    )
    .await?;
    Ok(Json(payload.tokens))
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ConsentDecisionResponse {
    /// "authorized" (code issued), "denied" (`error=access_denied`), "consent_required"
    /// (legal gate blocked), or "reauth_required" (target client phone policy requires reauth;
    /// state NOT consumed).
    pub status: String,
    pub redirect_to: Option<String>,
    pub agreements: Option<Vec<LegalAgreementSummary>>,
}

/// Best-effort: the grant only decides whether the NEXT authorize shows the consent page, so a
/// failed write degrades to one extra confirmation, never to a skipped one.
pub async fn record_user_client_grant(
    state: &AppState,
    realm_id: &str,
    user_id: Uuid,
    client_app_id: Uuid,
) {
    let result = sqlx::query(
        "INSERT INTO user_client_grant (realm_id, user_id, client_app_id)
         VALUES ($1, $2, $3)
         ON CONFLICT (user_id, client_app_id) DO NOTHING",
    )
    .bind(realm_id)
    .bind(user_id)
    .bind(client_app_id)
    .execute(&state.pool)
    .await;
    if let Err(error) = result {
        tracing::warn!(
            %error,
            realm_id,
            %user_id,
            %client_app_id,
            "Failed to record OAuth client grant; next authorize will re-ask consent"
        );
    }
}

async fn user_has_client_grant(
    state: &AppState,
    user_id: Uuid,
    client_app_id: Uuid,
) -> Result<bool, ApiError> {
    let granted: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM user_client_grant WHERE user_id = $1 AND client_app_id = $2",
    )
    .bind(user_id)
    .bind(client_app_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|e| {
        tracing::error!(error = %e, "Database query failed: user_client_grant lookup");
        ApiError::internal("Database query failed".to_string())
    })?;
    Ok(granted.is_some())
}

fn parse_identity_user(identity: &Identity) -> Result<Uuid, ApiError> {
    Uuid::parse_str(&identity.user_id())
        .map_err(|_| ApiError::unauthorized("Invalid session identity".to_string()))
}

/// Realm guard + per-user rate limit + identity parse; both entrances share one
/// 20-per-5-min `rl:oauth-consent:user:{}` bucket.
async fn consent_prelude(
    state: &AppState,
    identity: &Identity,
    realm_id: &str,
) -> Result<Uuid, ApiError> {
    if identity.realm_id() != realm_id {
        return Err(ApiError::forbidden(
            "Access denied: cannot consent for a different realm".to_string(),
        ));
    }
    rate_limit_hit(
        state,
        format!("rl:oauth-consent:user:{}", identity.user_id()),
        20,
        300,
    )
    .await?;
    parse_identity_user(identity)
}

/// Probe a pending third-party authorize transaction for the session user.
///
/// Returns whether consent is still required (no remembered grant) plus the
/// client app's display fields for the consent UI. Does not consume the
/// one-time state.
#[utoipa::path(
    get,
    path = "/api/oauth/{realmId}/consent",
    tag = "oauth",
    params(
        ("realmId" = String, Path, description = "Realm ID"),
        ("oauth_client_id" = String, Query, description = "OAuth Client ID the authorize flow is for"),
        ("redirect_uri" = String, Query, description = "Redirect URI of the pending authorize flow (must match the stored state)"),
        ("state" = String, Query, description = "State token of the pending authorize flow"),
    ),
    responses(
        (status = 200, description = "Consent status for this user and client", body = ConsentProbeResponse),
        (status = 400, description = "State missing/expired or field mismatch", body = ErrorResponse),
        (status = 401, description = "Missing or invalid bearer token", body = ErrorResponse),
        (status = 403, description = "Session belongs to a different realm / client disabled", body = ErrorResponse),
    )
)]
pub async fn oauth_consent_probe(
    headers: axum::http::HeaderMap,
    Path(realm_id): Path<String>,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Extension(credential): Extension<TokenCredentialContext>,
    ClientIp(ip): ClientIp,
    Query(params): Query<ConsentProbeQueryParams>,
) -> Result<Json<ConsentProbeResponse>, ApiError> {
    let user_id = consent_prelude(&state, &identity, &realm_id).await?;

    // State (Redis) and client (DB) lookups are independent — /authorize validated the client
    // before writing the state — so fetch concurrently instead of two serial round-trips.
    let (state_result, client_result) = tokio::join!(
        herald_api_auth::oauth_oidc::load_and_match_state(
            &state.cache,
            &params.oauth_client_id,
            &params.redirect_uri,
            &params.state,
            &realm_id,
            false,
        ),
        async {
            // CIMD clients have no client_app row; identity resolves through the (usually cache-warm) metadata document.
            if herald_core::domain::client::is_cimd_client_id(&params.oauth_client_id) {
                return Ok(None);
            }
            state
                .service
                .client_service()
                .get_client_app_by_client_id(&realm_id, &params.oauth_client_id)
                .await
                .map(Some)
                .map_err(|e| match e {
                    herald_core::domain::common::entities::app_errors::CoreError::NotFound => {
                        ApiError::not_found(format!(
                            "Client app with client_id '{}' not found in realm '{}'",
                            params.oauth_client_id, realm_id
                        ))
                    }
                    error => {
                        tracing::error!(error = %error, "Client app lookup failed: OAuth consent probe");
                        ApiError::internal("Internal server error".to_string())
                    }
                })
        }
    );
    // join! (not try_join!) so both I/Os overlap yet error precedence stays the serial contract's:
    // an unknown/consumed state must always read as the restartable 400, never race the client 404.
    let state_data = state_result?;
    let client_app = client_result?;
    if let Some(client_app) = &client_app
        && !client_app.enabled
    {
        return Err(ApiError::forbidden("Client app is disabled".to_string()));
    }

    let stored_resource = state_data["resource"].as_str().map(str::to_string);
    let stored_scope = state_data["scope"].as_str().map(str::to_string);
    let requested_scopes = stored_scope
        .as_ref()
        .map(|scope| crate::mcp_metadata::normalized_scope_tokens(scope));

    // Consent memory: registered clients keep the boolean `user_client_grant` for browser and
    // own-canonical flows; every external-resource dimension — including CIMD's own-canonical
    // grants — lives in the external grant table.
    let is_cimd_client = herald_core::domain::client::is_cimd_client_id(&params.oauth_client_id);
    let (client_kind, client_name, icon_url, has_grant, granted_scopes) = if is_cimd_client {
        let resolved =
            crate::cimd::resolve_cimd_client(&state, &realm_id, &params.oauth_client_id, &ip)
                .await?;
        let remembered = external_grant_memory(
            &state,
            &realm_id,
            user_id,
            &params.oauth_client_id,
            stored_resource.as_deref(),
            None,
        )
        .await?;
        let silent = matches!(
            (&stored_resource, &remembered, &requested_scopes),
            (Some(_), Some(granted), Some(requested))
                if requested.iter().all(|token| granted.contains(token))
        );
        (
            "cimd".to_string(),
            resolved.display_name,
            None,
            silent,
            remembered,
        )
    } else {
        let client_app = client_app.as_ref().expect("registered client resolved");
        // The canonical URI matters only for resource-bound flows; browser flows skip the origin lookup.
        let own_canonical = if stored_resource.is_some() {
            Some(own_canonical_uri(&state, &realm_id).await?)
        } else {
            None
        };
        let remembered = external_grant_memory(
            &state,
            &realm_id,
            user_id,
            &params.oauth_client_id,
            stored_resource.as_deref(),
            own_canonical.as_deref(),
        )
        .await?;
        // First-party clients are Herald's own browser UIs — logging in IS the authorization.
        let boolean_grant = !client_app.is_first_party
            && user_has_client_grant(&state, user_id, client_app.id).await?;
        // An external resource's memory is exclusively the per-(client, resource) grant: a first
        // authorization on a new resource must re-confirm even when a boolean grant exists —
        // approval never transfers across resources (PRD §4.1, US-MSA-003 scenario 3).
        let external_flow_without_memory = stored_resource.is_some()
            && stored_resource.as_deref() != own_canonical.as_deref()
            && remembered.is_none();
        let silent = match (&stored_resource, &remembered, &requested_scopes) {
            // External-resource flow: the remembered scope set must cover everything asked for.
            (Some(_), Some(granted), Some(requested)) => {
                requested.iter().all(|token| granted.contains(token))
            }
            _ if external_flow_without_memory => false,
            // Browser and own-canonical flows: the boolean grant memory governs.
            _ => boolean_grant,
        };
        (
            "registered".to_string(),
            client_app.name.clone(),
            client_app.icon_url.clone(),
            silent,
            remembered,
        )
    };

    let family = state
        .browser_token_service
        .family_auth_state(credential.family_id)
        .await?
        .ok_or_else(|| ApiError::unauthorized("Session expired"))?;
    let mfa_required = if let Some(app) = &client_app {
        herald_api_auth::eic_access_gate::enforce_client_app_access(&state, &realm_id, user_id, app)
            .await?
            && !family.mfa_verified
    } else {
        false
    };
    let reauth_required = match client_app.as_ref() {
        Some(app) => {
            !herald_api_base::application::http::auth::util::client_allows_session_auth_method(
                &state,
                &realm_id,
                app.phone_policy,
                credential.auth_method,
            )
            .await?
        }
        // CIMD clients have no client_app row / phone_policy override; require
        // step-up reauth for phone-method sessions.
        None => credential.auth_method.is_phone_auth(),
    };

    let mut allowed_reauth_factors: Vec<String> = if mfa_required || reauth_required {
        herald_api_auth::eic_access_gate::strong_factors(
            &state,
            &realm_id,
            user_id,
            &headers,
            Some(credential.client_app_id),
        )
        .await?
        .into_iter()
        .map(String::from)
        .collect()
    } else {
        vec![]
    };
    if !mfa_required
        && reauth_required
        && identity
            .as_user()
            .is_some_and(|u| u.password_hash.is_some())
    {
        allowed_reauth_factors.push("password".into())
    }
    Ok(Json(ConsentProbeResponse {
        mfa_required,
        mfa_enrollment_required: mfa_required && allowed_reauth_factors.is_empty(),
        allowed_reauth_factors,
        consent_required: !has_grant,
        client_app_name: client_name,
        client_app_icon_url: icon_url,
        client_kind,
        resource_uri: stored_resource,
        requested_scopes,
        granted_scopes,
        reauth_required,
    }))
}

/// The realm's canonical MCP resource URI, needed only to tell own-canonical from external resources.
async fn own_canonical_uri(state: &AppState, realm_id: &str) -> Result<String, ApiError> {
    let origin = crate::oidc_discovery::build_realm_oauth_origin(state, realm_id).await?;
    Ok(crate::mcp_metadata::build_mcp_resource_uri(
        &origin, realm_id,
    ))
}

/// The remembered per-(client, resource) grant, shared by the CIMD and registered probe arms.
/// `exclude` is the own canonical URI: registered own-canonical grants keep the boolean memory.
async fn external_grant_memory(
    state: &AppState,
    realm_id: &str,
    user_id: uuid::Uuid,
    client_id: &str,
    stored_resource: Option<&str>,
    exclude: Option<&str>,
) -> Result<Option<Vec<String>>, ApiError> {
    match stored_resource {
        Some(resource) if Some(resource) != exclude => state
            .external_mcp_resource_repo
            .grant_find(realm_id, user_id, client_id, resource)
            .await
            .map_err(|_| ApiError::internal("Internal server error".to_string())),
        _ => Ok(None),
    }
}

/// Record the user's approve/deny decision for a pending third-party
/// authorize transaction and consume its one-time state.
///
/// Approve mints the authorization code (identical state-validation and
/// code-record semantics to the login entrances) and returns the redirect URL
/// carrying `code` + `state`; deny returns the redirect URL carrying
/// `error=access_denied` + `state` (RFC 6749 §4.1.2.1).
#[utoipa::path(
    post,
    path = "/api/oauth/{realmId}/consent",
    tag = "oauth",
    params(
        ("realmId" = String, Path, description = "Realm ID"),
    ),
    request_body = ConsentDecisionRequest,
    responses(
        (status = 200, description = "Decision recorded; redirect_to carries the outcome", body = ConsentDecisionResponse),
        (status = 400, description = "State missing/expired or field mismatch", body = ErrorResponse),
        (status = 401, description = "Missing or invalid bearer token", body = ErrorResponse),
        (status = 403, description = "Session belongs to a different realm", body = ErrorResponse),
    )
)]
pub async fn oauth_consent_decision(
    headers: axum::http::HeaderMap,
    Path(realm_id): Path<String>,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Extension(credential): Extension<TokenCredentialContext>,
    Json(payload): Json<ConsentDecisionRequest>,
) -> Result<Json<ConsentDecisionResponse>, ApiError> {
    let user_id = consent_prelude(&state, &identity, &realm_id).await?;

    // Validate OAuth state non-destructively BEFORE any client_app lookup, policy check,
    // or legal consent check so an invalid/expired state always returns 400 (matching probe)
    // and retryable gates leave the state pending.
    let _precheck_state = herald_api_auth::oauth_oidc::load_and_match_state(
        &state.cache,
        &payload.oauth_client_id,
        &payload.redirect_uri,
        &payload.state,
        &realm_id,
        false,
    )
    .await?;

    let family = state
        .browser_token_service
        .family_auth_state(credential.family_id)
        .await?
        .ok_or_else(|| ApiError::unauthorized("Session expired"))?;
    let mut code_auth_method = family.auth_method;
    let strong = family.mfa_verified;
    let mut fresh_mfa = false;
    let mut mfa_required = false;

    // The reauth & legal consent gates run BEFORE the state is consumed: a blocked approval must
    // be retryable without restarting /authorize (US-SP-008).
    if payload.approved {
        let reauth_required = if herald_core::domain::client::is_cimd_client_id(
            &payload.oauth_client_id,
        ) {
            credential.auth_method.is_phone_auth()
        } else {
            let target_app = state
                    .service
                    .client_service()
                    .get_client_app_by_client_id(&realm_id, &payload.oauth_client_id)
                    .await
                    .map_err(|e| match e {
                        herald_core::domain::common::entities::app_errors::CoreError::NotFound => {
                            ApiError::not_found(format!(
                                "Client app with client_id '{}' not found in realm '{}'",
                                payload.oauth_client_id, realm_id
                            ))
                        }
                        error => {
                            tracing::error!(error = %error, "Client app lookup failed: OAuth consent decision");
                            ApiError::internal("Internal server error".to_string())
                        }
                    })?;
            mfa_required = herald_api_auth::eic_access_gate::enforce_client_app_access(
                &state,
                &realm_id,
                user_id,
                &target_app,
            )
            .await?
                && !strong;
            if mfa_required
                && herald_api_auth::eic_access_gate::strong_factors(
                    &state,
                    &realm_id,
                    user_id,
                    &headers,
                    Some(credential.client_app_id),
                )
                .await?
                .is_empty()
            {
                return Err(herald_api_auth::eic_access_gate::denied(
                    "EIC_MFA_ENROLLMENT_REQUIRED",
                ));
            }
            if !target_app.enabled {
                return Err(ApiError::forbidden("Client app is disabled".to_string()));
            }
            !herald_api_base::application::http::auth::util::client_allows_session_auth_method(
                &state,
                &realm_id,
                target_app.phone_policy,
                credential.auth_method,
            )
            .await?
        };

        let pending_reauth_token = if reauth_required || mfa_required {
            let Some(token) = payload
                .reauth_token
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                if mfa_required {
                    return Err(herald_api_auth::eic_access_gate::denied(
                        "EIC_MFA_STEP_UP_REQUIRED",
                    ));
                }
                tracing::info!(
                    realm_id = %realm_id,
                    %user_id,
                    client_id = %payload.oauth_client_id,
                    "OAuth consent approval requires SSO re-authentication; state left pending"
                );
                return Ok(Json(ConsentDecisionResponse {
                    status: "reauth_required".to_string(),
                    redirect_to: None,
                    agreements: None,
                }));
            };
            Some(token)
        } else {
            None
        };

        let user = state
            .user_repository
            .get_user_by_id(user_id)
            .await
            .map_err(|_| ApiError::unauthorized("Session user no longer exists".to_string()))?;
        if let Some(summaries) =
            evaluate_login_consent_gate(&state, &user, &realm_id, None, None, None).await
        {
            tracing::info!(
                realm_id = %realm_id,
                %user_id,
                client_id = %payload.oauth_client_id,
                "OAuth consent approval blocked at legal consent gate; state left pending"
            );
            return Ok(Json(ConsentDecisionResponse {
                status: "consent_required".to_string(),
                redirect_to: None,
                agreements: Some(summaries),
            }));
        }

        if let Some(token) = pending_reauth_token {
            let meta = herald_api_auth::reauth::consume_reauth(
                &state,
                &identity,
                &credential,
                token,
                TargetOperation::SsoReauth,
            )
            .await?;
            fresh_mfa = herald_api_auth::eic_access_gate::apply_step_up(
                &state,
                credential.family_id,
                &meta,
                mfa_required,
            )
            .await?;
            code_auth_method = AuthMethod::Reauth;
        }
    }

    let state_data = herald_api_auth::oauth_oidc::load_and_match_state(
        &state.cache,
        &payload.oauth_client_id,
        &payload.redirect_uri,
        &payload.state,
        &realm_id,
        true,
    )
    .await?;

    // Pending state can outlive a client disable; re-check before minting any code (same guard as the login entrances).
    herald_api_auth::oauth_oidc::ensure_mcp_client_still_enabled(
        &state,
        &realm_id,
        &payload.oauth_client_id,
    )
    .await?;

    // Mirror guard: the whitelist entry the flow binds to must still be enabled at completion
    // (US-MSA-002 — disabling cuts off in-flight authorizations too). Own-canonical has no entry.
    if let Some(resource) = state_data["resource"].as_str() {
        let canonical = own_canonical_uri(&state, &realm_id).await?;
        if resource != canonical {
            let entry = state
                .external_mcp_resource_repo
                .find_enabled_by_uri(&realm_id, resource)
                .await
                .map_err(|_| ApiError::internal("Internal server error".to_string()))?;
            if entry.is_none() {
                tracing::info!(
                    realm_id = %realm_id,
                    resource = %resource,
                    "OAuth consent decision refused: external resource no longer enabled"
                );
                return Err(ApiError::forbidden(
                    "The external MCP resource is no longer enabled".to_string(),
                ));
            }
        }
    }

    let iss = herald_api_auth::oauth_oidc::state_iss(&state_data);

    if !payload.approved {
        let redirect_to = herald_api_auth::oauth_oidc::append_error_and_state(
            &payload.redirect_uri,
            "access_denied",
            &payload.state,
            iss,
        );
        tracing::info!(
            realm_id = %realm_id,
            %user_id,
            client_id = %payload.oauth_client_id,
            "OAuth consent denied by user"
        );
        return Ok(Json(ConsentDecisionResponse {
            status: "denied".to_string(),
            redirect_to: Some(redirect_to),
            agreements: None,
        }));
    }

    let auth_code = format!("ac_{}", Uuid::now_v7());
    let code_challenge = state_data["code_challenge"]
        .as_str()
        .unwrap_or("")
        .to_string();
    let code_value = herald_api_auth::oauth_oidc::build_oauth_code_record_from_state(
        &code_challenge,
        &payload.oauth_client_id,
        &payload.redirect_uri,
        &user_id.to_string(),
        &realm_id,
        &state_data,
        Some(code_auth_method.as_str()),
    );
    let code_value = if strong || fresh_mfa {
        herald_api_auth::eic_access_gate::strong_code(
            &code_value,
            fresh_mfa,
            family.auth_ceremony_at,
        )?
    } else {
        code_value
    };
    let code_key = format!("oauth:code:{}", auth_code);
    state
        .cache
        .set_ex(
            &code_key,
            code_value.into_bytes(),
            DEFAULT_OAUTH_CODE_TTL_SECONDS,
        )
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "Failed to store OAuth authorization code");
            ApiError::internal("Internal server error".to_string())
        })?;

    let redirect_to = herald_api_auth::oauth_oidc::append_code_and_state(
        &payload.redirect_uri,
        &auth_code,
        &payload.state,
        iss,
    );

    if let Err(audit_err) = state
        .audit_event_repository
        .create(NewAuditEvent {
            realm_id: realm_id.clone(),
            category: AuditCategory::Auth,
            action: AuditAction::AuthLogin,
            actor_id: user_id.to_string(),
            actor_type: Some(ActorType::User),
            actor_name: identity_email(&identity),
            target_type: AuditTargetType::User,
            target_id: user_id.to_string(),
            target_name: identity_email(&identity),
            result: AuditResult::Success,
            details: Some(serde_json::json!({
                "method": "oauth-consent",
                "client_id": payload.oauth_client_id,
                "oauth": true,
            })),
            ip_address: None,
            user_agent: None,
            trace_id: None,
        })
        .await
    {
        tracing::warn!(error = %audit_err, "Failed to record audit event");
    }

    tracing::info!(
        realm_id = %realm_id,
        %user_id,
        client_id = %payload.oauth_client_id,
        "OAuth authorization code generated via consent approval"
    );

    Ok(Json(ConsentDecisionResponse {
        status: "authorized".to_string(),
        redirect_to: Some(redirect_to),
        agreements: None,
    }))
}

/// Display name for audit rows; the user identity carries the account email.
fn identity_email(identity: &Identity) -> Option<String> {
    identity.as_user().map(|user| user.email.clone())
}

/// Revoke a user's remembered OAuth consent grant for a client. Removes both
/// `user_client_grant` (registered clients) and `external_resource_grant` (CIMD external
/// MCP resource grants) for the authenticated caller in this realm.
#[utoipa::path(
    delete,
    path = "/api/oauth/{realmId}/consent/{clientId}",
    tag = "oauth",
    params(
        ("realmId" = String, Path, description = "Realm ID"),
        ("clientId" = String, Path, description = "OAuth client ID")
    ),
    responses(
        (status = 204, description = "Remembered grant revoked"),
        (status = 401, description = "Unauthorized"),
        (status = 403, description = "Forbidden"),
    )
)]
pub async fn oauth_consent_revoke(
    Path((realm_id, client_id)): Path<(String, String)>,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<axum::http::StatusCode, ApiError> {
    if identity.realm_id() != realm_id {
        return Err(ApiError::forbidden("Realm mismatch"));
    }
    let user_id = uuid::Uuid::parse_str(&identity.user_id())
        .map_err(|_| ApiError::unauthorized("Invalid user ID"))?;

    sqlx::query(
        "DELETE FROM user_client_grant
         WHERE realm_id = $1 AND user_id = $2
           AND client_app_id IN (
               SELECT id FROM client_app WHERE realm_id = $1 AND client_id = $3
           )",
    )
    .bind(&realm_id)
    .bind(user_id)
    .bind(&client_id)
    .execute(&state.pool)
    .await
    .map_err(|e| {
        tracing::error!(error = %e, %realm_id, %user_id, %client_id, "Failed to revoke user_client_grant");
        ApiError::internal("Failed to revoke consent grant")
    })?;

    sqlx::query(
        "DELETE FROM external_resource_grant
         WHERE realm_id = $1 AND user_id = $2 AND client_id = $3",
    )
    .bind(&realm_id)
    .bind(user_id)
    .bind(&client_id)
    .execute(&state.pool)
    .await
    .map_err(|e| {
        tracing::error!(error = %e, %realm_id, %user_id, %client_id, "Failed to revoke external_resource_grant");
        ApiError::internal("Failed to revoke consent grant")
    })?;

    tracing::info!(%realm_id, %user_id, %client_id, "Revoked remembered OAuth consent grant");
    Ok(axum::http::StatusCode::NO_CONTENT)
}
