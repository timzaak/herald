use axum::{
    Extension, Json,
    extract::{Path, State},
    http::StatusCode,
};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use herald_api_auth::consent_gate::evaluate_login_consent_gate;
use herald_api_base::application::http::rate_limit::rate_limit_hit;
use herald_api_base::application::http::server::api_entities::ApiError;
use herald_api_base::application::http::state::AppState;
use herald_core::domain::authentication::{
    AuthMethod, Identity, TargetOperation, TokenCredentialContext,
};
use herald_core::domain::client::ports::ClientService;
use herald_core::domain::legal::LegalAgreementSummary;
use herald_core::domain::user::ports::UserRepository;

#[derive(Debug, Serialize, ToSchema)]
pub struct DeviceConfirmErrorResponse {
    pub error: String,
    pub error_description: String,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct DeviceConfirmRequest {
    pub user_code: String,
    pub approved: bool,
    /// Optional one-time `sso_reauth` ticket required when the confirming session's `auth_method`
    /// does not satisfy the target device Client App's `phone_policy` (US-SP-008).
    #[serde(default, rename = "reauthToken", alias = "reauth_token")]
    #[schema(required = false)]
    pub reauth_token: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct DeviceConfirmResponse {
    pub status: String,
    /// Present when the legal consent gate blocked an approval: record consent for the listed
    /// agreements and re-confirm; the device state stays "verified" so the retry completes.
    pub consent_required: Option<bool>,
    pub agreements: Option<Vec<LegalAgreementSummary>>,
}

/// Confirm a device code on behalf of the authenticated user
#[utoipa::path(
    post,
    path = "/api/device/{realmId}/confirm",
    tag = "device",
    params(
        ("realmId" = String, Path, description = "Realm ID"),
    ),
    request_body = DeviceConfirmRequest,
    responses(
        (status = 200, description = "Device code confirmed", body = DeviceConfirmResponse),
        (status = 400, description = "Invalid request", body = DeviceConfirmErrorResponse),
        (status = 404, description = "Not found", body = DeviceConfirmErrorResponse),
        (status = 409, description = "Conflict", body = DeviceConfirmErrorResponse),
    )
)]
pub async fn device_confirm(
    Path(realm_id): Path<String>,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Extension(credential): Extension<TokenCredentialContext>,
    headers: axum::http::HeaderMap,
    Json(payload): Json<DeviceConfirmRequest>,
) -> Result<Json<DeviceConfirmResponse>, ApiError> {
    if identity.realm_id() != realm_id {
        return Err(ApiError::forbidden(
            "Access denied: cannot confirm device code for a different realm",
        ));
    }

    // Same per-user throttle as device_verify: an unthrottled confirm endpoint would be a second
    // brute-force channel against the live user_code space.
    rate_limit_hit(
        &state,
        format!("rl:device-confirm:user:{}", identity.user_id()),
        20,
        300,
    )
    .await?;

    // user_code is stored uppercased; normalize here or a lowercase confirm silently 404s.
    let user_code = payload.user_code.to_uppercase();

    let user_code_key = format!("deviceUserCode:{}", user_code);
    let device_code: Option<String> = state.cache.get(&user_code_key).await.map_err(|e| {
        tracing::error!(error = %e, "GET failed: user code lookup");
        ApiError::internal("Internal server error")
    })?;

    let Some(device_code) = device_code else {
        return Err(ApiError::with_json(
            axum::http::StatusCode::NOT_FOUND,
            DeviceConfirmErrorResponse {
                error: "not_found".to_string(),
                error_description: "Device code not found or expired".to_string(),
            },
        ));
    };

    let device_key = format!("device:{}", device_code);
    let mut strong = credential.mfa_verified;
    let mut mfa_required = false;
    let mut approved_auth_method = credential.auth_method;

    // Legal consent gate + target Client App phone_policy SSO reauth gate (US-SP-008):
    // both run BEFORE transitioning the device code so the device stays "verified" on retry
    // and phone sessions cannot launder into DeviceCode.
    if payload.approved {
        // Non-destructive read of the device record to check target client phone_policy.
        let mut reauth_required = false;
        if let Some(raw) = state.cache.get(&device_key).await.map_err(|e| {
            tracing::error!(error = %e, "GET failed: device state lookup");
            ApiError::internal("Internal server error")
        })? && let Ok(state_val) = serde_json::from_str::<serde_json::Value>(&raw)
            && state_val.get("realm_id").and_then(|v| v.as_str()) == Some(realm_id.as_str())
            && state_val.get("status").and_then(|v| v.as_str()) == Some("verified")
            && state_val.get("user_id").and_then(|v| v.as_str())
                == Some(identity.user_id().as_str())
            && let Some(target_client_id) = state_val.get("client_id").and_then(|v| v.as_str())
        {
            match state
                .service
                .client_service()
                .get_client_app_by_client_id(&realm_id, target_client_id)
                .await
            {
                Ok(target_client) => {
                    let user = identity
                        .as_user()
                        .ok_or_else(|| ApiError::unauthorized("Invalid session"))?;
                    let require_mfa = herald_api_auth::eic_access_gate::enforce_client_app_access(
                        &state,
                        &realm_id,
                        user.id,
                        &target_client,
                    )
                    .await?;
                    mfa_required = require_mfa && !strong;
                    if mfa_required && payload.reauth_token.is_none() {
                        return Err(herald_api_auth::eic_access_gate::mfa_denial(
                            &state,
                            &realm_id,
                            user.id,
                            Some((&headers, credential.client_app_id)),
                        )
                        .await);
                    }
                    reauth_required = mfa_required ||
                        !herald_api_base::application::http::auth::util::client_allows_session_auth_method(
                            &state,
                            &realm_id,
                            target_client.phone_policy,
                            credential.auth_method,
                        )
                        .await?;
                }
                Err(herald_core::domain::common::entities::app_errors::CoreError::NotFound) => {}
                Err(error) => {
                    tracing::error!(
                        %error,
                        realm_id = %realm_id,
                        client_id = %target_client_id,
                        "Client app lookup failed during device confirm phone_policy check"
                    );
                    return Err(ApiError::internal("Internal server error"));
                }
            }
        }

        let pending_reauth_token = if reauth_required {
            let Some(token) = payload
                .reauth_token
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return Err(ApiError::with_error_code(
                    StatusCode::FORBIDDEN,
                    "reauth_required",
                    "Re-authentication is required to authorize this device application",
                ));
            };
            Some(token)
        } else {
            None
        };

        let confirm_user_id = uuid::Uuid::parse_str(&identity.user_id())
            .map_err(|_| ApiError::unauthorized("Invalid session identity"))?;
        let user = state
            .user_repository
            .get_user_by_id(confirm_user_id)
            .await
            .map_err(|_| ApiError::unauthorized("Session user no longer exists"))?;
        if let Some(summaries) =
            evaluate_login_consent_gate(&state, &user, &realm_id, None, None, None).await
        {
            tracing::info!(
                realm_id = %realm_id,
                user_id = %confirm_user_id,
                user_code = %user_code,
                "device confirm blocked at consent gate; device stays verified"
            );
            return Ok(Json(DeviceConfirmResponse {
                status: "consent_required".to_string(),
                consent_required: Some(true),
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
            strong |= herald_api_auth::eic_access_gate::apply_step_up(
                &state,
                credential.family_id,
                &meta,
                mfa_required,
            )
            .await?;
            approved_auth_method = AuthMethod::Reauth;
        }
    }

    // The FCALL is the single validation authority: status/realm/user checked atomically with the
    // write, so a concurrent confirm cannot overwrite a terminal state (transitions are
    // irreversible) — the losing caller gets already_used.
    let parsed = crate::device_functions::device_confirm_transition(
        &state.cache,
        &device_key,
        &realm_id,
        &identity.user_id(),
        payload.approved,
        payload.approved.then_some(approved_auth_method.as_str()),
        strong,
    )
    .await?;

    if !parsed.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
        let error = parsed
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("not_found");
        return Err(match error {
            "not_verified" => ApiError::bad_request_json(DeviceConfirmErrorResponse {
                error: "invalid_request".to_string(),
                error_description: "Device code has not been verified yet".to_string(),
            }),
            "realm_mismatch" => ApiError::bad_request_json(DeviceConfirmErrorResponse {
                error: "invalid_request".to_string(),
                error_description: "Realm mismatch".to_string(),
            }),
            "already_used" => ApiError::conflict_json(DeviceConfirmErrorResponse {
                error: "already_used".to_string(),
                error_description: "Device code was verified by a different user, or has already been authorized, denied, or consumed"
                    .to_string(),
            }),
            _ => ApiError::with_json(
                axum::http::StatusCode::NOT_FOUND,
                DeviceConfirmErrorResponse {
                    error: "not_found".to_string(),
                    error_description: "Device code not found or expired".to_string(),
                },
            ),
        });
    }

    let new_status = parsed
        .get("status")
        .and_then(|v| v.as_str())
        .unwrap_or("authorized");

    Ok(Json(DeviceConfirmResponse {
        status: new_status.to_string(),
        consent_required: None,
        agreements: None,
    }))
}
