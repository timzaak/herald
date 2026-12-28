use axum::{
    Extension, Json,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
};
use herald_api_base::application::http::valid::Valid;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;
use validator::Validate;

use crate::admin::admin_users::types::ErrorResponse;
use herald_api_base::application::http::auth::util::{
    ClientIp, ScopedSmsOtp, SmsOtpFailure, SmsOtpPurpose, claim_sms_otp_code,
    load_phone_login_settings, map_sms_send_error, mask_phone, parse_phone, phone_in_use_conflict,
    rate_limit_hit, store_otp_debug_echo, store_scoped_sms_otp_code, user_agent_from_headers,
};
use herald_api_base::application::http::common::auth_utils::AdminIdentity;
use herald_api_base::application::http::server::api_entities::{ApiError, ApiResult};
use herald_api_base::application::http::state::AppState;
use herald_core::domain::audit::{AuditAction, AuditContext};
use herald_core::domain::authentication::Identity;
use herald_core::domain::client::ADMIN_WEB_CONSOLE_CLIENT_ID;
use herald_core::domain::common::entities::app_errors::CoreError;
use herald_core::domain::oauth::is_placeholder_email;
use herald_core::domain::security_constants::{
    SMS_ADMIN_REBIND_CONFIRM_IP_RATE_LIMIT, SMS_ADMIN_REBIND_SEND_IP_RATE_LIMIT,
    SMS_OTP_CODE_TTL_SECONDS, SMS_OTP_SEND_PHONE_RATE_LIMIT, unified_sms_budget_key,
};
use herald_core::domain::user::AdminUserService;
use herald_core::domain::user::UserStatus;
use herald_core::domain::user::admin_errors::UserAdminError;
use herald_core::domain::user::entities::User;
use herald_core::domain::user::ports::UserRepository;
use herald_core::third::email::{AdminPhoneChangeKind, EmailService};
use herald_core::third::sms::{SmsLocalePreference, SmsService};

#[derive(Debug, Deserialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase")]
pub struct AdminPhoneRebindSendRequest {
    #[validate(length(min = 1, max = 32))]
    pub phone: String,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AdminPhoneRebindSendResponse {
    pub masked_new_phone: String,
    pub expires_in_seconds: u64,
}

#[derive(Debug, Deserialize, ToSchema, Validate)]
pub struct AdminPhoneRebindConfirmRequest {
    #[validate(length(min = 6, max = 6))]
    pub code: String,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AdminPhoneRebindConfirmResponse {
    pub masked_phone: String,
}

pub(crate) fn pending_key(realm_id: &str, user_id: Uuid) -> String {
    format!("smsotp:adminrebind:{realm_id}:{user_id}")
}

fn pending_attempts_key(realm_id: &str, user_id: Uuid) -> String {
    format!("smsotp:adminrebind:attempts:{realm_id}:{user_id}")
}

/// Masked NEW phone of the pending rebind; absent, expired, or invalidated by a
/// newer `phone_version` reads as `None` (US-SP-001).
pub(crate) async fn read_pending_rebind_phone(
    state: &AppState,
    realm_id: &str,
    user_id: Uuid,
    current_phone_version: i64,
) -> Option<String> {
    let raw: Option<String> = state
        .cache
        .get(&pending_key(realm_id, user_id))
        .await
        .ok()
        .flatten();
    raw.and_then(|json| serde_json::from_str::<ScopedSmsOtp>(&json).ok())
        .filter(|pending| {
            pending.matches_context(
                realm_id,
                ADMIN_WEB_CONSOLE_CLIENT_ID,
                Some(user_id),
                None,
                SmsOtpPurpose::AdminRebind,
                Some(current_phone_version),
            )
        })
        .and_then(|pending| mask_phone(&pending.phone_e164))
}

fn map_user_admin_error(e: UserAdminError) -> ApiError {
    match e {
        UserAdminError::UserNotFound(id) => ApiError::not_found(format!("User not found: {id}")),
        UserAdminError::UserDeleted(id) => ApiError::conflict(format!("User is deleted: {id}")),
        UserAdminError::PermissionDenied(msg) => ApiError::forbidden(msg),
        UserAdminError::InvalidOperation(msg) => ApiError::bad_request(msg),
        UserAdminError::DuplicatePhone(_) => phone_in_use_conflict(),
        other => {
            tracing::error!(error = %other, "Admin phone operation failed");
            ApiError::internal("Unexpected error")
        }
    }
}

/// 404 for cross-realm ids and Deleted targets — a send against a tombstone
/// would pay for an SMS that can never confirm.
async fn require_target_in_realm(
    state: &AppState,
    realm_id: &str,
    user_id: Uuid,
) -> Result<User, ApiError> {
    match state.user_repository.get_user_by_id(user_id).await {
        Ok(user) if user.realm_id == realm_id && user.status != UserStatus::Deleted => Ok(user),
        Ok(_) => Err(ApiError::not_found("User not found")),
        Err(CoreError::NotFound) => Err(ApiError::not_found("User not found")),
        Err(e) => Err(ApiError::from(e)),
    }
}

/// Best-effort localized security email notice to the target user after an admin
/// phone unbind or rebind succeeds (US-SP-002). Uses target user's `account.locale`
/// only (never the admin's `Accept-Language`), skips placeholder emails, and never
/// rolls back the committed change on mail delivery failure.
async fn notify_user_admin_phone_changed(
    state: &AppState,
    realm_id: &str,
    target: &User,
    kind: AdminPhoneChangeKind,
    masked_new_phone: Option<&str>,
) {
    if target.email.trim().is_empty() || is_placeholder_email(&target.email) {
        return;
    }
    if let Err(error) = EmailService::send_admin_phone_changed_notice(
        &state.pool,
        realm_id,
        &target.email,
        kind,
        masked_new_phone,
        target.locale.as_deref(),
    )
    .await
    {
        tracing::warn!(
            %error,
            realm_id = %realm_id,
            user_id = %target.id,
            "Failed to send best-effort admin phone-change email notice"
        );
    }
}

/// Remove a user's phone binding (admin disposition; privilege parity + audit + email notice).
#[utoipa::path(
    delete,
    path = "/api/users/{userId}/phone",
    operation_id = "admin_user_phone_unbind",
    tag = "users",
    params(
        ("userId" = Uuid, Path, description = "User ID")
    ),
    responses(
        (status = 204, description = "Phone unbound"),
        (status = 400, description = "No phone bound to the account", body = ErrorResponse),
        (status = 401, description = "Unauthorized", body = ErrorResponse),
        (status = 403, description = "Forbidden - Insufficient permissions or target privilege parity", body = ErrorResponse),
        (status = 404, description = "User not found (including cross-realm targets)", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    ),
    security(("bearer_auth" = []))
)]
pub async fn admin_user_phone_unbind(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path(user_id): Path<Uuid>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
) -> Result<StatusCode, ApiError> {
    let admin = AdminIdentity::require(identity.clone(), "user phone management")?;
    admin.require_permission(&state, "users", "manage").await?;
    let realm_id = admin.realm_id().to_string();

    let ctx = AuditContext::admin(admin.identity(), ip, user_agent_from_headers(&headers));
    state
        .admin_user_service
        .unbind_user_phone(identity, ctx, &realm_id, user_id)
        .await
        .map_err(map_user_admin_error)?;

    if let Ok(target) = state.user_repository.get_user_by_id(user_id).await
        && target.realm_id == realm_id
    {
        notify_user_admin_phone_changed(
            &state,
            &realm_id,
            &target,
            AdminPhoneChangeKind::Unbound,
            None,
        )
        .await;
    }

    Ok(StatusCode::NO_CONTENT)
}

/// DB write happens only at confirm; until then the old binding is untouched.
#[utoipa::path(
    post,
    path = "/api/users/{userId}/phone/rebind/send",
    operation_id = "admin_user_phone_rebind_send",
    tag = "users",
    params(
        ("userId" = Uuid, Path, description = "User ID")
    ),
    request_body = AdminPhoneRebindSendRequest,
    responses(
        (status = 200, description = "Code sent to the new phone; pending rebind registered", body = AdminPhoneRebindSendResponse),
        (status = 400, description = "SMS channel not configured / region not allowed / invalid phone", body = ErrorResponse),
        (status = 401, description = "Unauthorized", body = ErrorResponse),
        (status = 403, description = "Forbidden - Insufficient permissions or target privilege parity", body = ErrorResponse),
        (status = 404, description = "User not found (including cross-realm targets)", body = ErrorResponse),
        (status = 409, description = "Phone already in use (or already the target's binding)", body = ErrorResponse),
        (status = 429, description = "Rate limited", body = ErrorResponse),
        (status = 502, description = "SMS upstream send failed", body = ErrorResponse),
    ),
    security(("bearer_auth" = []))
)]
pub async fn admin_user_phone_rebind_send(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path(user_id): Path<Uuid>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Valid(Json(payload)): Valid<Json<AdminPhoneRebindSendRequest>>,
) -> Result<ApiResult<AdminPhoneRebindSendResponse>, ApiError> {
    let admin = AdminIdentity::require(identity.clone(), "user phone management")?;
    admin.require_permission(&state, "users", "manage").await?;
    let realm_id = admin.realm_id().to_string();

    let target = require_target_in_realm(&state, &realm_id, user_id).await?;

    // US-SP-002: enforce target privilege parity BEFORE any SMS channel/uniqueness check or send.
    let ctx = AuditContext::admin(
        admin.identity(),
        ip.clone(),
        user_agent_from_headers(&headers),
    );
    state
        .admin_user_service
        .verify_target_privilege_parity(
            identity,
            ctx,
            &realm_id,
            user_id,
            AuditAction::PhoneAdminRebind,
        )
        .await
        .map_err(map_user_admin_error)?;

    rate_limit_hit(
        &state,
        format!("rl:sms:adminrebind:send:ip:{ip}"),
        SMS_ADMIN_REBIND_SEND_IP_RATE_LIMIT.0,
        SMS_ADMIN_REBIND_SEND_IP_RATE_LIMIT.1,
    )
    .await?;

    let settings = load_phone_login_settings(&state, &realm_id).await?;
    let parsed = parse_phone(&payload.phone, &settings.default_country_code)
        .ok_or_else(|| ApiError::bad_request("Invalid phone number"))?;
    let e164 = parsed.e164;

    // Channel & region-routing gate (NOT the phone-login switch — account-data operation).
    let route = SmsService::resolve_route(&state.pool, &realm_id, &e164, &parsed.region)
        .await
        .map_err(map_sms_send_error)?;

    // 409 pre-check: another account's binding or the target's own (no-op rebind is a client error).
    match state
        .user_repository
        .get_user_by_phone(&realm_id, &e164)
        .await
    {
        Ok(Some(_)) => return Err(phone_in_use_conflict()),
        Ok(None) => {}
        Err(e) => return Err(ApiError::from(e)),
    }

    // The unified per-(realm, phone) budget is charged only when a paid SMS
    // will actually be minted — free 409s must not occupy the 1/min slot.
    rate_limit_hit(
        &state,
        unified_sms_budget_key(&realm_id, &e164),
        SMS_OTP_SEND_PHONE_RATE_LIMIT.0,
        SMS_OTP_SEND_PHONE_RATE_LIMIT.1,
    )
    .await?;

    let code = herald_core::third::sms::generate_sms_code();
    let key = pending_key(&realm_id, user_id);
    store_scoped_sms_otp_code(
        &state.cache,
        &key,
        &pending_attempts_key(&realm_id, user_id),
        &code,
        &realm_id,
        ADMIN_WEB_CONSOLE_CLIENT_ID,
        user_id,
        &e164,
        SmsOtpPurpose::AdminRebind,
        target.phone_version,
    )
    .await?;
    store_otp_debug_echo(
        &state.cache,
        &key,
        &code,
        SMS_OTP_CODE_TTL_SECONDS,
        &state.app_env,
    )
    .await?;

    // US-SP-006: admin rebind selects template strictly from target user's `account.locale`,
    // never from the administrator's `Accept-Language` header.
    SmsService::send_otp_with_route(
        &route,
        &e164,
        &code,
        SmsLocalePreference {
            user_locale: target.locale.as_deref(),
            request_accept_language: None,
            client_default_locale: None,
        },
    )
    .await
    .map_err(map_sms_send_error)?;

    Ok(ApiResult::ok(AdminPhoneRebindSendResponse {
        masked_new_phone: mask_phone(&e164).unwrap_or_else(|| "****".to_string()),
        expires_in_seconds: SMS_OTP_CODE_TTL_SECONDS,
    }))
}

/// A wrong code costs one attempt; exhausting it invalidates the rebind.
#[utoipa::path(
    post,
    path = "/api/users/{userId}/phone/rebind/confirm",
    operation_id = "admin_user_phone_rebind_confirm",
    tag = "users",
    params(
        ("userId" = Uuid, Path, description = "User ID")
    ),
    request_body = AdminPhoneRebindConfirmRequest,
    responses(
        (status = 200, description = "Rebind applied", body = AdminPhoneRebindConfirmResponse),
        (status = 400, description = "No pending rebind / code wrong, expired or exhausted", body = ErrorResponse),
        (status = 401, description = "Unauthorized", body = ErrorResponse),
        (status = 403, description = "Forbidden - Insufficient permissions or target privilege parity", body = ErrorResponse),
        (status = 404, description = "User not found (including cross-realm targets)", body = ErrorResponse),
        (status = 409, description = "Phone already in use (concurrent race; resend required)", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse),
    ),
    security(("bearer_auth" = []))
)]
pub async fn admin_user_phone_rebind_confirm(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path(user_id): Path<Uuid>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Valid(Json(payload)): Valid<Json<AdminPhoneRebindConfirmRequest>>,
) -> Result<ApiResult<AdminPhoneRebindConfirmResponse>, ApiError> {
    let admin = AdminIdentity::require(identity.clone(), "user phone management")?;
    admin.require_permission(&state, "users", "manage").await?;
    let realm_id = admin.realm_id().to_string();

    let target = require_target_in_realm(&state, &realm_id, user_id).await?;

    // Check target privilege parity BEFORE touching the rate-limit bucket or consuming
    // the pending OTP so a lower-privileged admin cannot exhaust/destroy or probe
    // another admin's pending rebind.
    let ctx = AuditContext::admin(
        admin.identity(),
        ip.clone(),
        user_agent_from_headers(&headers),
    );
    state
        .admin_user_service
        .verify_target_privilege_parity(
            identity.clone(),
            ctx.clone(),
            &realm_id,
            user_id,
            AuditAction::PhoneAdminRebind,
        )
        .await
        .map_err(map_user_admin_error)?;

    // Bounds code guessing independent of the resend budget.
    rate_limit_hit(
        &state,
        format!("rl:sms:adminrebind:confirm:ip:{ip}"),
        SMS_ADMIN_REBIND_CONFIRM_IP_RATE_LIMIT.0,
        SMS_ADMIN_REBIND_CONFIRM_IP_RATE_LIMIT.1,
    )
    .await?;

    // Failure wording is family-specific ("rebind"), so the variants map here.
    let pending: ScopedSmsOtp = match claim_sms_otp_code(
        &state.cache,
        &pending_key(&realm_id, user_id),
        &pending_attempts_key(&realm_id, user_id),
        &payload.code,
        &state.app_env,
    )
    .await?
    {
        Ok(pending) => pending,
        Err(SmsOtpFailure::Expired) => {
            return Err(ApiError::bad_request(
                "No pending phone rebind for this user; send a new code first",
            ));
        }
        Err(SmsOtpFailure::Exhausted) => {
            return Err(ApiError::bad_request(
                "Too many attempts, please send a new code",
            ));
        }
        Err(SmsOtpFailure::Invalid) => {
            return Err(ApiError::bad_request(
                "Invalid or expired verification code",
            ));
        }
    };

    if !pending.matches_context(
        &realm_id,
        ADMIN_WEB_CONSOLE_CLIENT_ID,
        Some(user_id),
        None,
        SmsOtpPurpose::AdminRebind,
        Some(target.phone_version),
    ) {
        return Err(ApiError::bad_request(
            "Invalid or expired verification code",
        ));
    }

    state
        .admin_user_service
        .rebind_user_phone(
            identity,
            ctx,
            &realm_id,
            user_id,
            &pending.phone_e164,
            Some(pending.phone_version),
        )
        .await
        .map_err(map_user_admin_error)?;

    let masked = mask_phone(&pending.phone_e164).unwrap_or_else(|| "****".to_string());
    notify_user_admin_phone_changed(
        &state,
        &realm_id,
        &target,
        AdminPhoneChangeKind::Rebound,
        Some(&masked),
    )
    .await;

    Ok(ApiResult::ok(AdminPhoneRebindConfirmResponse {
        masked_phone: masked,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_keys_are_user_scoped() {
        let user = Uuid::nil();
        assert_eq!(
            pending_key("r1", user),
            "smsotp:adminrebind:r1:00000000-0000-0000-0000-000000000000"
        );
        assert!(pending_attempts_key("r1", user).starts_with("smsotp:adminrebind:attempts:r1:"));
    }
}
