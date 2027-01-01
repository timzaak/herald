use axum::{
    Json,
    extract::{Extension, State},
    http::{HeaderMap, StatusCode},
};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use herald_api_base::application::http::auth::util::{ClientIp, user_agent_from_headers};
use herald_api_base::application::http::common::auth_utils::require_first_party_credential;
use herald_api_base::application::http::server::api_entities::{ApiError, ApiResult};
use herald_api_base::application::http::state::AppState;
use herald_core::domain::audit::{
    ActorType, AuditAction, AuditCategory, AuditEventRepository, AuditResult, AuditTargetType,
    NewAuditEvent,
};
use herald_core::domain::authentication::{
    AuthMethod, BrowserTokenService, Identity, RefreshError, TargetOperation,
    TokenCredentialContext,
};
use herald_core::domain::authorization::permission_service::PermissionService;
use herald_core::domain::client::{
    ADMIN_WEB_CONSOLE_CLIENT_ID, USER_ACCOUNT_CENTER_CLIENT_ID, ports::ClientService,
};

#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct BrowserTokenResponse {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_in: u64,
    pub refresh_expires_in: u64,
    pub token_type: String,
}

impl From<herald_core::domain::authentication::BrowserTokenSet> for BrowserTokenResponse {
    fn from(tokens: herald_core::domain::authentication::BrowserTokenSet) -> Self {
        Self {
            access_token: tokens.access_token,
            refresh_token: tokens.refresh_token,
            expires_in: tokens.expires_in,
            refresh_expires_in: tokens.refresh_expires_in,
            token_type: tokens.token_type,
        }
    }
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RefreshBrowserTokenRequest {
    pub refresh_token: String,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SwitchClientRequest {
    pub target_client_id: String,
    /// Current session's refresh token. Required so a stolen short-lived access token alone
    /// cannot mint a new refreshable token family.
    #[serde(default)]
    #[schema(required = false)]
    pub refresh_token: Option<String>,
    /// Optional one-time `sso_reauth` ticket required when the current session's `auth_method`
    /// does not satisfy the target Client App's `phone_policy` (US-SP-008).
    #[serde(default)]
    #[schema(required = false)]
    pub reauth_token: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SwitchClientResponse {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_in: u64,
    pub refresh_expires_in: u64,
    pub token_type: String,
    pub client_id: String,
}

/// Refresh a browser token pair using the refresh token
#[utoipa::path(
    post,
    path = "/api/auth/browser-token/refresh",
    tag = "auth",
    request_body = RefreshBrowserTokenRequest,
    responses((status = 200, body = BrowserTokenResponse), (status = 401))
)]
pub async fn refresh(
    State(state): State<AppState>,
    Json(request): Json<RefreshBrowserTokenRequest>,
) -> Result<ApiResult<BrowserTokenResponse>, ApiError> {
    let service = &state.browser_token_service;

    // Enforce current client enabled state, phone_policy, and allow_phone_read BEFORE
    // rotating the refresh token so transient DB outages never consume a valid refresh token
    // and policy rejections never mint fresh tokens.
    let refresh_ctx = service
        .lookup_refresh_context(&request.refresh_token)
        .await
        .map_err(|error| {
            tracing::error!(%error, "Failed to inspect refresh token before rotation");
            ApiError::internal("Failed to refresh token")
        })?;
    if let Some(current) = refresh_ctx {
        let family_ctx = service
            .lookup_refresh_family(current.family_id)
            .await
            .map_err(|error| {
                tracing::error!(%error, "Failed to inspect token family before rotation");
                ApiError::internal("Failed to refresh token")
            })?;
        if let Some(family) = family_ctx
            && family.cimd_client_id.is_none()
        {
            use herald_api_base::application::http::common::auth_utils::{
                TokenClientAppLookup, lookup_token_client_app,
            };
            use herald_core::domain::authentication::CredentialScope;

            let client_id =
                match lookup_token_client_app(&state, family.client_app_id, &family.realm_id)
                    .await?
                {
                    TokenClientAppLookup::Active { client_id, .. } => client_id,
                    TokenClientAppLookup::Disabled | TokenClientAppLookup::Missing => {
                        if let Err(error) = service.revoke_family(current.family_id).await {
                            tracing::error!(
                                %error,
                                family_id = %current.family_id,
                                "Failed to revoke disabled-client token family during refresh"
                            );
                            return Err(ApiError::internal("Failed to refresh token"));
                        }
                        return Err(ApiError::unauthorized("Client application is disabled"));
                    }
                };

            let client_app = state
                .service
                .client_service()
                .get_client_app_by_client_id(&family.realm_id, &client_id)
                .await
                .map_err(|error| {
                    tracing::error!(
                        %error,
                        client_id = %client_id,
                        "Failed to load client app on refresh"
                    );
                    ApiError::internal("Failed to refresh token")
                })?;

            let method_allowed =
                herald_api_base::application::http::auth::util::client_allows_session_auth_method(
                    &state,
                    &family.realm_id,
                    client_app.phone_policy,
                    family.auth_method,
                )
                .await?;
            let phone_scope_revoked = family.allowed_scopes.contains(&CredentialScope::PhoneRead)
                && !client_app.allow_phone_read;

            let uid = uuid::Uuid::parse_str(&current.user_id)
                .map_err(|_| ApiError::unauthorized("Invalid session"))?;
            let access = crate::eic_access_gate::enforce_issuance(
                &state,
                &family.realm_id,
                uid,
                &client_app,
                family.mfa_verified,
            )
            .await;
            if let Err(error) = &access
                && error.status().is_server_error()
            {
                return Err(error.clone());
            }
            if access.is_err() || !client_app.enabled || !method_allowed || phone_scope_revoked {
                if let Err(error) = service.revoke_family(current.family_id).await {
                    tracing::error!(
                        %error,
                        family_id = %current.family_id,
                        "Failed to revoke policy-invalidated token family during refresh"
                    );
                    return Err(ApiError::internal("Failed to refresh token"));
                }
                return Err(ApiError::unauthorized(
                    "Session is no longer valid for this client policy",
                ));
            }
        }
    }

    let tokens = service
        .refresh(&request.refresh_token)
        .await
        .map_err(map_refresh_error)?;

    Ok(ApiResult::ok(tokens.into()))
}

const ADMIN_PERMISSIONS: &[&str] = &[
    "realm.view",
    "dashboard.view",
    "realm.manage",
    "users.view",
    "users.manage",
    "clients.view",
    "clients.manage",
    "roles.view",
    "roles.manage",
    "permissions.view",
    "permissions.manage",
    "policies.view",
    "policies.manage",
    "settings.view",
    "settings.manage",
    "audit.view",
    "api_keys.view",
    "api_keys.manage",
    "billing.view",
    "billing.manage",
    "points.view",
    "points.manage",
];

/// Switch the current browser session to a different client app
#[utoipa::path(
    post,
    path = "/api/auth/browser-token/switch-client",
    tag = "auth",
    request_body = SwitchClientRequest,
    responses(
        (status = 200, body = SwitchClientResponse),
        (status = 400),
        (status = 401),
        (status = 403)
    ),
    security(("bearer_auth" = []))
)]
pub async fn switch_client(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Extension(context): Extension<TokenCredentialContext>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(request): Json<SwitchClientRequest>,
) -> Result<ApiResult<SwitchClientResponse>, ApiError> {
    validate_switch_request(&context, &request.target_client_id)?;

    let user = identity
        .as_user()
        .ok_or_else(|| ApiError::forbidden("authenticated user token required"))?;
    if request.target_client_id == ADMIN_WEB_CONSOLE_CLIENT_ID {
        let permissions = state
            .permission_checker
            .get_user_permissions(&user.realm_id, &user.id.to_string())
            .await
            .map_err(|error| {
                tracing::error!(%error, "Failed to check admin-console eligibility");
                ApiError::internal("Failed to check permissions")
            })?;
        let eligible = permissions.iter().any(|permission| {
            let normalized = permission.replace(':', ".");
            ADMIN_PERMISSIONS.contains(&normalized.as_str())
        });
        if !eligible {
            return Err(ApiError::forbidden("admin console access denied"));
        }
    }

    let target = state
        .service
        .client_service()
        .get_client_app_by_client_id(&user.realm_id, &request.target_client_id)
        .await
        .map_err(|_| ApiError::bad_request("target client is unavailable"))?;
    if !target.enabled || !target.is_first_party {
        return Err(ApiError::bad_request("target client is unavailable"));
    }

    let mut strong = context.mfa_verified;
    let require_mfa =
        crate::eic_access_gate::enforce_client_app_access(&state, &user.realm_id, user.id, &target)
            .await?;
    let mfa_required = require_mfa && !strong;
    if mfa_required && request.reauth_token.is_none() {
        return Err(crate::eic_access_gate::mfa_denial(
            &state,
            &user.realm_id,
            user.id,
            Some((&headers, context.client_app_id)),
        )
        .await);
    }
    // US-SP-008: check whether the current session's auth_method satisfies the target
    // app's phone_policy. If not, require a valid `sso_reauth` ticket without revoking
    // the source session.
    let reauth_required = mfa_required
        || !herald_api_base::application::http::auth::util::client_allows_session_auth_method(
            &state,
            &user.realm_id,
            target.phone_policy,
            context.auth_method,
        )
        .await?;
    let reauth_ticket = if reauth_required {
        let Some(token) = request
            .reauth_token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return Err(ApiError::with_error_code(
                StatusCode::FORBIDDEN,
                "reauth_required",
                "Re-authentication is required to access this client application",
            ));
        };
        Some(token)
    } else {
        None
    };

    // Enforce the realm legal consent gate before minting a new first-party session family
    // so a stale-consent user cannot bypass agreement re-consent via client switch.
    let consent_pending = crate::consent_gate::evaluate_login_consent_gate(
        &state,
        user,
        &user.realm_id,
        None,
        None,
        user_agent_from_headers(&headers),
    )
    .await;
    if consent_pending.is_some() {
        return Err(ApiError::with_error_code(
            StatusCode::FORBIDDEN,
            "consent_required",
            "Agreement consent is required before switching clients",
        ));
    }

    let token_service = &state.browser_token_service;
    // Require the current session's active refresh token bound to this exact family so a stolen
    // short-lived access token alone cannot mint a new refreshable family.
    let provided_refresh = request
        .refresh_token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ApiError::unauthorized("refresh token required to switch client"))?;
    let refresh_ctx = token_service
        .lookup_refresh_context(provided_refresh)
        .await
        .map_err(|error| {
            tracing::error!(%error, "Failed to verify refresh token during client switch");
            ApiError::internal("Failed to switch client")
        })?;
    let Some(refresh_ctx) = refresh_ctx else {
        return Err(ApiError::unauthorized("invalid refresh token"));
    };
    if refresh_ctx.family_id != context.family_id {
        return Err(ApiError::unauthorized(
            "refresh token does not match active session",
        ));
    }
    let source_abs_exp = token_service
        .family_absolute_expires_at(context.family_id)
        .await
        .map_err(|error| {
            tracing::error!(%error, "Failed to read source session expiry");
            ApiError::internal("Failed to switch client")
        })?
        .ok_or_else(|| ApiError::unauthorized("source session is no longer active"))?;
    let now_ts = chrono::Utc::now().timestamp();
    if source_abs_exp <= now_ts {
        return Err(ApiError::unauthorized("source session has expired"));
    }
    // Consume the one-time `sso_reauth` ticket only after every other check has
    // passed: burning it earlier wastes the user's step-up on a request that
    // could not switch anyway (a retry would then demand a fresh step-up).
    if let Some(token) = reauth_ticket {
        let meta = crate::reauth::consume_reauth(
            &state,
            &identity,
            &context,
            token,
            TargetOperation::SsoReauth,
        )
        .await?;
        strong |=
            crate::eic_access_gate::apply_step_up(&state, context.family_id, &meta, mfa_required)
                .await?;
    }
    let next_auth_method = if reauth_required {
        AuthMethod::Reauth
    } else {
        context.auth_method
    };
    // Inherit the source family's remaining absolute TTL so switching never resets the 30-day clock.
    let remaining_ttl_seconds = source_abs_exp.saturating_sub(now_ts).max(1) as u64;

    // Preserve the source family's login-ceremony timestamp across client-switch so a
    // stale stolen session cannot mint a "fresh" session to bypass placeholder-email bind.
    // A switch that just consumed an SsoReauth ticket counts as a fresh ceremony.
    let auth_ceremony_at = if reauth_required {
        Some(chrono::Utc::now())
    } else {
        token_service
            .family_auth_ceremony_at(context.family_id)
            .await
            .map_err(|error| {
                tracing::error!(%error, "Failed to read source session ceremony timestamp");
                ApiError::internal("Failed to switch client")
            })?
    };
    let tokens = token_service
        .create_first_party_token_family_with_ceremony_and_ttl(
            user,
            &target,
            user_agent_from_headers(&headers),
            Some(ip.clone()),
            next_auth_method,
            auth_ceremony_at,
            Some(remaining_ttl_seconds),
        )
        .await
        .map_err(|error| {
            tracing::error!(%error, "Failed to create target product token family");
            ApiError::internal("Failed to switch client")
        })?;

    if strong {
        crate::eic_access_gate::mark_issued_family_at(
            &state,
            &tokens.access_token,
            auth_ceremony_at,
        )
        .await?;
    }
    if let Err(error) = token_service.revoke_family(context.family_id).await {
        if let Ok(Some(created)) = token_service
            .lookup_access_token(&tokens.access_token)
            .await
        {
            let _ = token_service.revoke_family(created.family_id).await;
        }
        tracing::error!(%error, "Failed to revoke source product token family");
        return Err(ApiError::internal("Failed to switch client"));
    }

    let user_agent = user_agent_from_headers(&headers);
    if let Err(error) = state
        .audit_event_repository
        .create(NewAuditEvent {
            realm_id: user.realm_id.clone(),
            category: AuditCategory::Auth,
            action: AuditAction::AuthClientSwitch,
            actor_id: user.id.to_string(),
            actor_type: Some(ActorType::User),
            actor_name: Some(user.email.clone()),
            target_type: AuditTargetType::Session,
            target_id: context.family_id.to_string(),
            target_name: None,
            result: AuditResult::Success,
            details: Some(serde_json::json!({
                "source_client_id": context.client_id,
                "target_client_id": request.target_client_id,
            })),
            ip_address: Some(ip),
            user_agent,
            trace_id: None,
        })
        .await
    {
        tracing::warn!(%error, "Failed to record client-switch audit event");
    }

    Ok(ApiResult::ok(SwitchClientResponse {
        access_token: tokens.access_token,
        refresh_token: tokens.refresh_token,
        expires_in: tokens.expires_in,
        refresh_expires_in: tokens.refresh_expires_in,
        token_type: tokens.token_type,
        client_id: request.target_client_id,
    }))
}

fn validate_switch_request(
    context: &TokenCredentialContext,
    target_client_id: &str,
) -> Result<(), ApiError> {
    require_first_party_credential(context)?;
    if !matches!(
        target_client_id,
        ADMIN_WEB_CONSOLE_CLIENT_ID | USER_ACCOUNT_CENTER_CLIENT_ID
    ) {
        return Err(ApiError::bad_request("unsupported first-party client"));
    }
    if context.client_id == target_client_id {
        return Err(ApiError::bad_request("target client is already active"));
    }
    Ok(())
}

fn map_refresh_error(error: RefreshError) -> ApiError {
    match error {
        RefreshError::Invalid | RefreshError::ReuseDetected => {
            ApiError::unauthorized("invalid refresh token")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::response::IntoResponse;
    use herald_core::domain::authentication::CredentialClass;
    use std::collections::HashSet;
    use uuid::Uuid;

    fn credential_context(
        credential_class: CredentialClass,
        client_id: &str,
    ) -> TokenCredentialContext {
        TokenCredentialContext {
            client_app_id: Uuid::now_v7(),
            client_id: client_id.to_string(),
            family_id: Uuid::now_v7(),
            credential_class,
            allowed_scopes: HashSet::new(),
            auth_method: AuthMethod::Unknown,
            mfa_verified: false,
            user_client_epoch: 0,
            audience: None,
        }
    }

    #[test]
    fn browser_token_refresh_errors_are_all_unauthorized() {
        for error in [RefreshError::Invalid, RefreshError::ReuseDetected] {
            assert_eq!(
                map_refresh_error(error).into_response().status(),
                axum::http::StatusCode::UNAUTHORIZED
            );
        }
    }

    #[test]
    fn client_switch_only_accepts_cross_product_first_party_requests() {
        let personal =
            credential_context(CredentialClass::FirstParty, USER_ACCOUNT_CENTER_CLIENT_ID);
        assert!(validate_switch_request(&personal, ADMIN_WEB_CONSOLE_CLIENT_ID).is_ok());
        assert!(validate_switch_request(&personal, USER_ACCOUNT_CENTER_CLIENT_ID).is_err());
        assert!(validate_switch_request(&personal, "third-party-client").is_err());

        let custom = credential_context(CredentialClass::CustomUserUi, "custom-user-ui");
        assert!(validate_switch_request(&custom, ADMIN_WEB_CONSOLE_CLIENT_ID).is_err());
    }
}
