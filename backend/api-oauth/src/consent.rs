//! OAuth consent endpoints for third-party Authorization Code + PKCE flows.
//!
//! `/authorize` redirects authenticated and anonymous browsers alike to the
//! SPA consent route — the navigation itself carries no Herald credential
//! (sessions are Bearer tokens held by the SPA, not cookies), so the SPA is
//! the only place that can see whether a session exists. These two endpoints
//! are the SPA's backend half:
//!
//! * `GET /consent` probes a pending authorize transaction without consuming
//!   it: does this user still need to consent, and which client is asking?
//! * `POST /consent` is the user's decision. Approve mints the authorization
//!   code (same state-validation and code-record semantics as the login
//!   entrances); deny redirects back with the RFC 6749 §4.1.2.1
//!   `error=access_denied` propagation. The decision consumes the one-time
//!   state either way.
//!
//! Grants are remembered at the `/token` exchange (see `token.rs`), the single
//! choke point every entrance's codes pass through, so a completed
//! authorization — via password login, a second factor, a social entrance, or
//! this consent page — makes the next authorize silent.

// serde_json::Value indexing (`state_data["key"]` reads and
// `data["key"] = ...` writes) is panic-free by serde_json's design: reads of
// a missing key or wrong type yield `Value::Null`, which the `as_str`/
// `unwrap_or` chains below map to their absence paths; writes insert into the
// JSON object this module builds itself. clippy's indexing_slicing cannot
// see that contract, so it is silenced file-wide; slice/array/str indexing
// must still use `.get()`/`.first()`.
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
use herald_core::domain::authentication::Identity;
use herald_core::domain::client::ports::ClientService;
use herald_core::domain::legal::LegalAgreementSummary;
use herald_core::domain::security_constants::DEFAULT_OAUTH_CODE_TTL_SECONDS;
use herald_core::domain::user::ports::UserRepository;
use redis::AsyncCommands;

#[derive(Debug, Deserialize, ToSchema)]
pub struct ConsentProbeQueryParams {
    pub oauth_client_id: String,
    pub redirect_uri: String,
    pub state: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ConsentProbeResponse {
    /// True when the user must see the consent UI before a code is minted:
    /// no remembered grant for this client (and not a first-party client,
    /// which the login itself authorizes). External-resource flows compare
    /// the requested scope set against the remembered per-(client, resource)
    /// grant; a larger ask re-asks.
    pub consent_required: bool,
    pub client_app_name: String,
    pub client_app_icon_url: Option<String>,
    /// How the client asserted its identity: `registered` (a client_app
    /// row) or `cimd` (self-asserted https metadata document).
    #[serde(rename = "clientKind")]
    pub client_kind: String,
    /// RFC 8707 target of the pending flow; `null` for browser flows.
    #[serde(rename = "resourceUri")]
    pub resource_uri: Option<String>,
    /// Normalized scope set the flow asks for; `null` for browser flows.
    #[serde(rename = "requestedScopes")]
    pub requested_scopes: Option<Vec<String>>,
    /// Remembered grant scopes for this (client, resource); `null` when
    /// nothing is remembered yet (or for flows whose memory is the
    /// registered-client boolean).
    #[serde(rename = "grantedScopes")]
    pub granted_scopes: Option<Vec<String>>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct ConsentDecisionRequest {
    pub oauth_client_id: String,
    pub redirect_uri: String,
    pub state: String,
    pub approved: bool,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ConsentDecisionResponse {
    /// "authorized" (code issued, `redirect_to` carries it), "denied"
    /// (`redirect_to` carries `error=access_denied`), or "consent_required"
    /// (the legal consent gate blocked the approval; record consent for the
    /// listed agreements and re-submit — the state was NOT consumed).
    pub status: String,
    pub redirect_to: Option<String>,
    pub agreements: Option<Vec<LegalAgreementSummary>>,
}

/// Remember that `user_id` authorized `client_app_id`, best-effort: the grant
/// only decides whether the NEXT authorize shows the consent page, so a failed
/// write degrades to one extra confirmation, never to a skipped one.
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

/// Realm guard + per-user rate limit + identity parse shared by the probe
/// and decision handlers; both draw on the same `rl:oauth-consent:user:{}`
/// bucket, so the two entrances share one 20-per-5-min budget per user.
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
    Path(realm_id): Path<String>,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    ClientIp(ip): ClientIp,
    Query(params): Query<ConsentProbeQueryParams>,
) -> Result<Json<ConsentProbeResponse>, ApiError> {
    let user_id = consent_prelude(&state, &identity, &realm_id).await?;

    // The state lookup (Redis) and the client lookup (DB) are independent —
    // /authorize wrote the state only after validating the client — so fetch
    // them concurrently instead of paying two serial round-trips on the path
    // between the authorize redirect and the consent UI.
    let mut conn = state
        .redis_manager
        .get()
        .await
        .map_err(|_| ApiError::internal("Internal server error".to_string()))?;
    let (state_result, client_result) = tokio::join!(
        herald_api_auth::oauth_oidc::load_and_match_state(
            &mut conn,
            &params.oauth_client_id,
            &params.redirect_uri,
            &params.state,
            &realm_id,
            false,
        ),
        async {
            // CIMD clients have no client_app row: their identity resolves
            // through the (usually cache-warm) metadata document instead.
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
    // join! (not try_join!) so both I/Os overlap yet the error precedence
    // stays the serial contract's: an unknown or consumed state must always
    // read as the restartable 400, never race the client lookup's 404.
    let state_data = state_result?;
    let client_app = client_result?;
    if let Some(client_app) = &client_app
        && !client_app.enabled
    {
        return Err(ApiError::forbidden("Client app is disabled".to_string()));
    }

    // The flow's resource/scope dimensions (absent for browser flows).
    let stored_resource = state_data["resource"].as_str().map(str::to_string);
    let stored_scope = state_data["scope"].as_str().map(str::to_string);
    let requested_scopes = stored_scope
        .as_ref()
        .map(|scope| crate::mcp_metadata::normalized_scope_tokens(scope));

    // Consent memory and the silence decision. Registered clients keep the
    // boolean `user_client_grant` for browser and own-canonical flows; every
    // external-resource dimension — including CIMD's own-canonical grants —
    // lives in the external grant table.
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
        // The canonical URI matters only for resource-bound flows — browser
        // flows skip the origin lookup entirely.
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
        // First-party clients are Herald's own browser UIs — logging in IS
        // the authorization, so they never see the consent UI.
        let boolean_grant = !client_app.is_first_party
            && user_has_client_grant(&state, user_id, client_app.id).await?;
        // An external resource's memory is exclusively the per-(client,
        // resource) grant: a first authorization on a new external resource
        // must re-confirm even when a boolean browser-flow grant exists —
        // that approval never transfers across resources (PRD §4.1,
        // US-MSA-003 scenario 3).
        let external_flow_without_memory = stored_resource.is_some()
            && stored_resource.as_deref() != own_canonical.as_deref()
            && remembered.is_none();
        let silent = match (&stored_resource, &remembered, &requested_scopes) {
            // External-resource flow: the remembered per-(client, resource)
            // scope set must cover everything the flow asks for.
            (Some(_), Some(granted), Some(requested)) => {
                requested.iter().all(|token| granted.contains(token))
            }
            _ if external_flow_without_memory => false,
            // Browser and own-canonical flows: the boolean grant memory
            // governs.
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

    Ok(Json(ConsentProbeResponse {
        consent_required: !has_grant,
        client_app_name: client_name,
        client_app_icon_url: icon_url,
        client_kind,
        resource_uri: stored_resource,
        requested_scopes,
        granted_scopes,
    }))
}

/// The realm's canonical MCP resource URI (origin-dependent), needed only
/// to tell own-canonical from external resources.
async fn own_canonical_uri(state: &AppState, realm_id: &str) -> Result<String, ApiError> {
    let origin = crate::oidc_discovery::build_realm_oauth_origin(state, realm_id).await?;
    Ok(crate::mcp_metadata::build_mcp_resource_uri(
        &origin, realm_id,
    ))
}

/// The remembered per-(client, resource) grant, shared by the CIMD and
/// registered probe arms. `exclude` is the own canonical URI: registered
/// own-canonical grants keep the boolean memory; CIMD always reads.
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
    Path(realm_id): Path<String>,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Json(payload): Json<ConsentDecisionRequest>,
) -> Result<Json<ConsentDecisionResponse>, ApiError> {
    let user_id = consent_prelude(&state, &identity, &realm_id).await?;

    // The legal consent gate runs BEFORE the state is consumed: a blocked
    // approval must be retryable after the user records consent, mirroring
    // device_confirm's "stays verified" contract.
    if payload.approved {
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
    }

    let mut conn = state
        .redis_manager
        .get()
        .await
        .map_err(|_| ApiError::internal("Internal server error".to_string()))?;

    let state_data = herald_api_auth::oauth_oidc::load_and_match_state(
        &mut conn,
        &payload.oauth_client_id,
        &payload.redirect_uri,
        &payload.state,
        &realm_id,
        true,
    )
    .await?;

    // The authorize endpoint checked the client when the flow started; the
    // pending state can outlive a disable, so re-check at completion before
    // any code is minted (same guard as the login entrances).
    herald_api_auth::oauth_oidc::ensure_mcp_client_still_enabled(
        &state,
        &realm_id,
        &payload.oauth_client_id,
    )
    .await?;

    // Mirror guard for resource flows: the whitelist entry the flow binds
    // to must still be enabled at completion (US-MSA-002 — disabling an
    // entry cuts off in-flight authorizations too). The own-canonical
    // resource has no entry to guard.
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

    // Mint the authorization code with the exact semantics of the login
    // entrances' completion block.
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
    );
    let code_key = format!("oauth:code:{}", auth_code);
    let _: () = conn
        .set_ex(&code_key, code_value, DEFAULT_OAUTH_CODE_TTL_SECONDS)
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
