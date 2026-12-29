use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header::LOCATION},
    response::{IntoResponse, Response},
};
use herald_api_base::application::http::valid::Valid;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use validator::Validate;

use herald_api_base::application::http::auth::util::{
    ClientIp, normalize_email, rate_limit_hit, store_email_code_debug_echo,
    verify_turnstile_for_client_app,
};
use herald_api_base::application::http::common::public_helper::realm_public_url;
pub use herald_api_base::application::http::server::api_entities::ErrorResponse;
use herald_api_base::application::http::server::api_entities::{ApiError, ApiResult};
use herald_api_base::application::http::state::AppState;
use herald_core::domain::authentication::BrowserTokenService;
use herald_core::domain::security_constants::{
    RESET_PASSWORD_CONFIRM_IP_RATE_LIMIT, RESET_PASSWORD_REQUEST_EMAIL_RATE_LIMIT,
    RESET_PASSWORD_REQUEST_IP_RATE_LIMIT,
};
use herald_core::domain::user::ports::UserService;
use herald_core::third::email::{EmailService, EmailTemplateKind};

use crate::mailflow::{self, MailflowType};

#[derive(Serialize, Deserialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase")]
pub struct ResetPasswordRequestRequest {
    #[validate(length(min = 1, max = 255))]
    pub client_id: String,
    #[validate(email)]
    pub email: String,
    pub turnstile_token: Option<String>, // Optional: required only if Turnstile is enabled for realm
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct ResetPasswordRequestResponse {
    pub message: String,
}

/// Request password reset
///
/// Initiates a password reset process by sending a verification code to user's email address.
/// Always returns success to prevent email enumeration.
#[utoipa::path(
  post,
  path = "/api/auth/{realmId}/reset_password/request",
  tag = "auth",
  operation_id = "reset_password_request",
  params(
    ("realmId" = String, Path, description = "Realm ID")
  ),
  request_body = ResetPasswordRequestRequest,
  responses(
    (status = 200, description = "Request accepted (always ok).", body = ResetPasswordRequestResponse),
    (status = 400, description = "Bad request", body = ErrorResponse),
    (status = 429, description = "Too many requests", body = ErrorResponse),
    (status = 500, description = "Internal server error", body = ErrorResponse)
  )
)]
pub async fn request(
    Path(realm_id): Path<String>,
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Valid(Json(payload)): Valid<Json<ResetPasswordRequestRequest>>,
) -> Result<ApiResult<ResetPasswordRequestResponse>, ApiError> {
    let email = normalize_email(&payload.email);

    // Client App resolved before Turnstile so its Turnstile config is readable (D-PROTECT-01).
    let client_app =
        mailflow::require_enabled_client(&state, &realm_id, &payload.client_id).await?;

    verify_turnstile_for_client_app(&state, &client_app, payload.turnstile_token.as_deref(), &ip)
        .await?;

    rate_limit_hit(
        &state,
        format!("rl:reset_password:req:ip:{ip}"),
        RESET_PASSWORD_REQUEST_IP_RATE_LIMIT.0,
        RESET_PASSWORD_REQUEST_IP_RATE_LIMIT.1,
    )
    .await?;
    rate_limit_hit(
        &state,
        format!("rl:reset_password:req:email:{email}"),
        RESET_PASSWORD_REQUEST_EMAIL_RATE_LIMIT.0,
        RESET_PASSWORD_REQUEST_EMAIL_RATE_LIMIT.1,
    )
    .await?;

    let code = state
        .service
        .user_service()
        .reset_password_request(&realm_id, &email, "reset_password")
        .await
        .map_err(|e| {
            tracing::error!("Failed to create reset password code: {}", e);
            ApiError::internal("Failed to store reset password code".to_string())
        })?;

    // Row stores only the digest; raw code mirrored under the non-production debug echo (demo/E2E), never in production.
    store_email_code_debug_echo(&state, &realm_id, "reset_password", &email, &code).await;

    mailflow::store(
        &state,
        &code,
        &realm_id,
        &payload.client_id,
        MailflowType::ResetPassword,
    )
    .await?;

    // Best-effort send: don't expose email failure to the caller. Link targets the
    // frontend reset-password page, which POSTs the code to the confirm endpoint.
    let link = realm_public_url(
        &state,
        &realm_id,
        &format!("auth/reset-password?code={code}"),
    )
    .await?;
    let locale =
        mailflow::resolve_email_locale_for_email(&state, &realm_id, &email, &headers).await;
    if let Err(e) = EmailService::send_templated_email(
        &state.pool,
        &realm_id,
        &email,
        EmailTemplateKind::ResetPassword,
        &link,
        Some(&locale),
    )
    .await
    {
        tracing::error!("Failed to send reset password email: {e}");
    }

    Ok(ApiResult::ok(ResetPasswordRequestResponse {
        message: "ok".to_string(),
    }))
}

#[derive(Serialize, Deserialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase")]
pub struct ResetPasswordConfirmRequest {
    #[validate(length(min = 8, max = 100))]
    pub new_pass: String,
    pub turnstile_token: Option<String>, // Optional: required only if Turnstile is enabled for realm
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct ResetPasswordConfirmResponse {
    pub message: String,
}

/// Confirm password reset with verification code
///
/// Completes password reset process using verification code sent to user's email.
#[utoipa::path(
  post,
  path = "/api/auth/{realmId}/reset_password/confirm/{resetCode}",
  tag = "auth",
  operation_id = "reset_password_confirm",
  params(
    ("realmId" = String, Path, description = "Realm ID"),
    ("resetCode" = String, Path, description = "Reset password code")
  ),
  request_body = ResetPasswordConfirmRequest,
  responses(
    (status = 302, description = "Password reset successful; redirecting to the registered Client App URL."),
    (status = 400, description = "Bad request", body = ErrorResponse),
    (status = 429, description = "Too many requests", body = ErrorResponse),
    (status = 500, description = "Internal server error", body = ErrorResponse)
  )
)]
pub async fn confirm(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    Path((realm_id, code)): Path<(String, String)>,
    Valid(Json(payload)): Valid<Json<ResetPasswordConfirmRequest>>,
) -> Result<Response, ApiError> {
    // Rate-limit before code lookup so invalid-code probes are counted.
    rate_limit_hit(
        &state,
        format!("rl:reset_password:confirm:ip:{ip}"),
        RESET_PASSWORD_CONFIRM_IP_RATE_LIMIT.0,
        RESET_PASSWORD_CONFIRM_IP_RATE_LIMIT.1,
    )
    .await?;

    // Client App resolved via the mailflow code before Turnstile (D-PROTECT-01).
    let client =
        mailflow::load_client(&state, &code, &realm_id, MailflowType::ResetPassword).await?;

    verify_turnstile_for_client_app(&state, &client, payload.turnstile_token.as_deref(), &ip)
        .await?;

    let user_id = state
        .service
        .user_service()
        .reset_password_confirm(&code, payload.new_pass, &realm_id)
        .await
        .map_err(|e| {
            tracing::error!("Failed to confirm password reset: {}", e);
            match e {
                herald_core::domain::common::entities::app_errors::CoreError::BadRequest(msg) => {
                    ApiError::bad_request(msg)
                }
                _ => ApiError::internal("Failed to reset password".to_string()),
            }
        })?;

    // Best-effort post-reset session revocation: the password has already changed,
    // so a revocation failure is logged but does not undo the reset.
    let token_service = &state.browser_token_service;
    if let Err(e) = token_service
        .revoke_user_families(&user_id.to_string())
        .await
    {
        tracing::error!(error = %e, %user_id, "Failed to revoke sessions after password reset");
    }

    let fallback = realm_public_url(&state, &realm_id, "").await?;
    let location = mailflow::return_url(client.password_reset_return_url.as_deref(), fallback);
    Ok((StatusCode::FOUND, [(LOCATION, location)]).into_response())
}
