use axum::{
    Extension, Json,
    extract::{Path, State},
};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use herald_api_auth::consent_gate::evaluate_login_consent_gate;
use herald_api_base::application::http::rate_limit::rate_limit_hit;
use herald_api_base::application::http::server::api_entities::ApiError;
use herald_api_base::application::http::state::AppState;
use herald_core::domain::authentication::Identity;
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

    // Legal consent gate (PRD §4.1 covers every login entrance, device code included): the poll
    // endpoint mints a full token family, so a stale-consent session must not pass. The gate runs
    // on the session identity only; the device state stays "verified" for retry. Denials issue
    // nothing and are not gated.
    if payload.approved {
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
    }

    // The FCALL is the single validation authority: status/realm/user checked atomically with the
    // write, so a concurrent confirm cannot overwrite a terminal state (transitions are
    // irreversible) — the losing caller gets already_used.
    let device_key = format!("device:{}", device_code);
    let parsed = crate::device_functions::device_confirm_transition(
        &state.cache,
        &device_key,
        &realm_id,
        &identity.user_id(),
        payload.approved,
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
