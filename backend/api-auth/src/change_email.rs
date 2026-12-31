use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
};
use chrono::Utc;
use herald_api_base::application::http::valid::Valid;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use validator::Validate;

use crate::reauth::consume_reauth;
use herald_api_base::application::http::auth::identity_middleware::authenticate_bearer;
use herald_api_base::application::http::auth::util::{
    ClientIp, epoch_seconds, hash_otp_code, is_email_configured, normalize_email, rate_limit_hit,
    store_email_code_debug_echo, user_agent_from_headers,
};
use herald_api_base::application::http::common::auth_utils::require_token_scope;
use herald_api_base::application::http::common::public_helper::realm_public_url;
pub use herald_api_base::application::http::server::api_entities::ErrorResponse;
use herald_api_base::application::http::server::api_entities::{ApiError, ApiResult};
use herald_api_base::application::http::state::AppState;
use herald_core::domain::audit::{
    ActorType, AuditAction, AuditCategory, AuditEventRepository, AuditResult, AuditTargetType,
    NewAuditEvent,
};
use herald_core::domain::authentication::{
    CredentialScope, TargetOperation, TokenCredentialContext,
};
use herald_core::domain::oauth::is_placeholder_email;
use herald_core::domain::security_constants::{
    CHANGE_EMAIL_CONFIRM_IP_RATE_LIMIT, CHANGE_EMAIL_REQUEST_EMAIL_RATE_LIMIT,
    CHANGE_EMAIL_REQUEST_IP_RATE_LIMIT, EMAIL_VERIFICATION_CODE_TTL_SECONDS,
    PLACEHOLDER_EMAIL_BIND_SESSION_MAX_AGE_SECONDS,
};
use herald_core::domain::user::User;
use herald_core::third::email::{EmailService, EmailTemplateKind};

#[derive(Serialize, Deserialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase")]
pub struct ChangeEmailRequest {
    #[validate(email)]
    #[validate(length(max = 254))]
    pub new_email: String,

    /// Required except on the placeholder-bind path (see `require_fresh_login_session`).
    pub reauth_token: Option<String>,
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct ChangeEmailResponse {
    pub message: String,
}

/// Request to change the email address for the authenticated user
///
/// Sends a confirmation link to the new email address. The link points to the
/// first-party frontend confirm page, which the user must open in their
/// logged-in browser so the frontend can call the confirm endpoint with the
/// current session. Returns 400 when the realm has no usable email channel.
/// Accounts whose current email is a provider placeholder may omit
/// `reauth_token` and instead pass a fresh-session gate (login within the
/// last 15 minutes), binding their first real mailbox.
#[utoipa::path(
  post,
  path = "/api/auth/{realmId}/change_email/request",
  tag = "auth",
  operation_id = "change_email_request",
  params(
    ("realmId" = String, Path, description = "Realm ID")
  ),
  request_body = ChangeEmailRequest,
  responses(
    (status = 200, description = "Change email request accepted.", body = ChangeEmailResponse),
    (status = 400, description = "Bad request", body = ErrorResponse),
    (status = 401, description = "Unauthorized", body = ErrorResponse),
    (status = 409, description = "Reauth ticket already consumed or bound to a different operation", body = ErrorResponse),
    (status = 429, description = "Too many requests", body = ErrorResponse),
    (status = 500, description = "Internal server error", body = ErrorResponse)
  )
)]
pub async fn request(
    Path(realm_id): Path<String>,
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Valid(Json(payload)): Valid<Json<ChangeEmailRequest>>,
) -> Result<ApiResult<ChangeEmailResponse>, ApiError> {
    let (identity, context) = authenticate_bearer(&state, &headers).await?;
    require_token_scope(&identity, &context, CredentialScope::ChangeEmail)?;
    if identity.realm_id() != realm_id {
        return Err(ApiError::forbidden(
            "cannot request email change for a different realm",
        ));
    }
    let user = identity
        .as_user()
        .ok_or_else(|| ApiError::forbidden("authenticated user token required"))?;

    let new_email = normalize_email(&payload.new_email);

    // A placeholder target would recreate the exact state this flow eliminates.
    if is_any_placeholder_email(&new_email) {
        return Err(ApiError::bad_request(
            "New email must be a real address".to_string(),
        ));
    }

    // Runs ahead of cheaper early exits so the 400 path cannot bypass the limiter.
    rate_limit_hit(
        &state,
        format!("rl:change_email:req:ip:{ip}"),
        CHANGE_EMAIL_REQUEST_IP_RATE_LIMIT.0,
        CHANGE_EMAIL_REQUEST_IP_RATE_LIMIT.1,
    )
    .await?;
    rate_limit_hit(
        &state,
        format!("rl:change_email:req:email:{new_email}"),
        CHANGE_EMAIL_REQUEST_EMAIL_RATE_LIMIT.0,
        CHANGE_EMAIL_REQUEST_EMAIL_RATE_LIMIT.1,
    )
    .await?;

    // Reject before the single-use reauth ticket is consumed; a missing mail
    // channel would otherwise turn the send skip into a fake success.
    if !is_email_configured(&state, &realm_id).await? {
        return Err(ApiError::bad_request(
            "Email is not configured for this realm".to_string(),
        ));
    }

    // Placeholder mailboxes own no reauth factor; a fresh login session is the compensating control.
    if is_any_placeholder_email(&user.email) {
        require_fresh_login_session(&state, &context).await?;
        audit_placeholder_bind_requested(&state, user, &ip, &headers, &new_email).await;
    } else {
        let reauth_token = payload
            .reauth_token
            .as_deref()
            .ok_or_else(|| ApiError::bad_request("reauth_token is required".to_string()))?;
        consume_reauth(
            &state,
            &identity,
            &context,
            reauth_token,
            TargetOperation::ChangeEmail,
        )
        .await?;
    }

    let code =
        request_email_change_internal(&state, &realm_id, &identity.user_id(), &new_email).await?;

    let locale =
        crate::mailflow::resolve_email_locale_for_user(&state, &identity.user_id(), &headers).await;
    store_change_email_locale(&state, &code, &locale).await;

    send_confirmation_email(&state, &realm_id, &new_email, &code, &locale).await?;

    Ok(ApiResult::ok(ChangeEmailResponse {
        message: "ok".to_string(),
    }))
}

/// Fresh-session gate for placeholder accounts that own no reauth factor.
/// Age counts from the family's login ceremony (not the refresh-rotated token);
/// unknown age fails closed with 401 `session_stale`.
async fn require_fresh_login_session(
    state: &AppState,
    context: &TokenCredentialContext,
) -> Result<(), ApiError> {
    let token_service = &state.browser_token_service;
    let ceremony_at = token_service
        .family_auth_ceremony_at(context.family_id)
        .await
        .map_err(|e| {
            tracing::error!(%e, "Failed to read session ceremony time for placeholder bind");
            ApiError::internal("Failed to verify session freshness")
        })?;
    let fresh = ceremony_at.is_some_and(|created| {
        Utc::now().signed_duration_since(created).num_seconds()
            <= PLACEHOLDER_EMAIL_BIND_SESSION_MAX_AGE_SECONDS
    });
    if !fresh {
        return Err(ApiError::with_error_code(
            StatusCode::UNAUTHORIZED,
            "session_stale",
            "Your session is no longer fresh enough to bind an email; sign in again and retry",
        ));
    }
    Ok(())
}

/// Best-effort audit so the reauth-exempt bind is distinguishable from an
/// ordinary change-email; a write failure never blocks the bind.
async fn audit_placeholder_bind_requested(
    state: &AppState,
    user: &User,
    ip: &str,
    headers: &HeaderMap,
    new_email: &str,
) {
    if let Err(error) = state
        .audit_event_repository
        .create(NewAuditEvent {
            realm_id: user.realm_id.clone(),
            category: AuditCategory::UserManagement,
            action: AuditAction::UserUpdate,
            actor_id: user.id.to_string(),
            actor_type: Some(ActorType::User),
            actor_name: Some(user.email.clone()),
            target_type: AuditTargetType::User,
            target_id: user.id.to_string(),
            target_name: Some(new_email.to_string()),
            result: AuditResult::Success,
            details: Some(serde_json::json!({
                "method": "bind_email",
                "from_placeholder": true,
            })),
            ip_address: Some(ip.to_string()),
            user_agent: user_agent_from_headers(headers),
            trace_id: None,
        })
        .await
    {
        tracing::warn!(%error, "Failed to record placeholder bind-email audit event");
    }
}

/// Stores `hash_otp_code(code)` (hash at rest, OTP-family invariant); the raw
/// code is mirrored only under the non-production debug echo.
async fn request_email_change_internal(
    state: &AppState,
    realm_id: &str,
    user_id: &str,
    new_email: &str,
) -> Result<String, ApiError> {
    let code = ChangeEmailCode::generate(realm_id, user_id);

    // Newest code wins: older unconsumed codes are invalidated, not left usable for the TTL.
    sqlx::query(
        "DELETE FROM email_verification_code WHERE realm_id = $1 AND email = $2 AND type = 'change_email'",
    )
    .bind(realm_id)
    .bind(new_email)
    .execute(&state.pool)
    .await
    .map_err(|e| {
        tracing::error!("Failed to invalidate previous change-email code: {}", e);
        ApiError::internal("Failed to create verification code")
    })?;

    sqlx::query(
        "INSERT INTO email_verification_code (realm_id, email, type, verification_code) VALUES ($1, $2, $3, $4)",
    )
    .bind(realm_id)
    .bind(new_email)
    .bind("change_email")
    .bind(hash_otp_code(&code))
    .execute(&state.pool)
    .await
    .map_err(|e| {
        tracing::error!("Failed to create email verification code: {}", e);
        ApiError::internal("Failed to create verification code")
    })?;

    store_email_code_debug_echo(state, realm_id, "change_email", new_email, &code).await;

    Ok(code)
}

fn change_email_locale_key(code: &str) -> String {
    format!("change_email_locale:{}", hash_otp_code(code))
}

async fn store_change_email_locale(state: &AppState, code: &str, locale: &str) {
    if let Err(error) = state
        .cache
        .set_ex(
            &change_email_locale_key(code),
            locale.as_bytes().to_vec(),
            EMAIL_VERIFICATION_CODE_TTL_SECONDS,
        )
        .await
    {
        tracing::warn!(%error, "Failed to store change-email locale in cache");
    }
}

async fn take_change_email_locale(state: &AppState, code: &str) -> Option<String> {
    let raw = match state.cache.get_del(&change_email_locale_key(code)).await {
        Ok(value) => value.and_then(|bytes| String::from_utf8(bytes).ok()),
        Err(error) => {
            tracing::warn!(%error, "Failed to take change-email locale from cache");
            None
        }
    };
    raw.and_then(|value| {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    })
}

async fn send_confirmation_email(
    state: &AppState,
    realm_id: &str,
    new_email: &str,
    code: &str,
    locale: &str,
) -> Result<(), ApiError> {
    // Link must land on the frontend confirm page: the confirm endpoint accepts a Bearer credential only.
    let link = realm_public_url(
        state,
        realm_id,
        &format!("user/change-email/confirm?code={code}"),
    )
    .await?;
    EmailService::send_templated_email(
        &state.pool,
        realm_id,
        new_email,
        EmailTemplateKind::ChangeEmail,
        &link,
        Some(locale),
    )
    .await
    .map_err(|e| {
        tracing::error!("Failed to send confirmation email: {}", e);
        ApiError::internal("Failed to send confirmation email")
    })?;
    Ok(())
}

/// Confirm email change with verification code
///
/// Completes the email change using the code that arrived via the frontend
/// confirm-page link in the confirmation email; the frontend calls this
/// endpoint with the user's current session, which must be the code owner.
#[utoipa::path(
  get,
  path = "/api/auth/{realmId}/change_email/confirm/{changeCode}",
  tag = "auth",
  operation_id = "change_email_confirm",
  params(
    ("realmId" = String, Path, description = "Realm ID"),
    ("changeCode" = String, Path, description = "Change email confirmation code")
  ),
  responses(
    (status = 200, description = "Email changed.", body = ChangeEmailResponse),
    (status = 400, description = "Bad request", body = ErrorResponse),
    (status = 401, description = "Unauthorized", body = ErrorResponse),
    (status = 403, description = "Forbidden", body = ErrorResponse),
    (status = 409, description = "Email already in use", body = ErrorResponse),
    (status = 500, description = "Internal server error", body = ErrorResponse)
  )
)]
pub async fn confirm(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Path((realm_id, code)): Path<(String, String)>,
) -> Result<ApiResult<ChangeEmailResponse>, ApiError> {
    let (identity, context) = authenticate_bearer(&state, &headers).await?;
    require_token_scope(&identity, &context, CredentialScope::ChangeEmail)?;

    rate_limit_hit(
        &state,
        format!("rl:change_email:confirm:ip:{ip}"),
        CHANGE_EMAIL_CONFIRM_IP_RATE_LIMIT.0,
        CHANGE_EMAIL_CONFIRM_IP_RATE_LIMIT.1,
    )
    .await?;

    if identity.realm_id() != realm_id {
        return Err(ApiError::forbidden(
            "cannot confirm email change for a different realm",
        ));
    }

    // Session is the source of truth so a stolen code cannot be replayed across users or sessions.
    let previous_email =
        confirm_email_change_internal(&state, &realm_id, &identity.user_id(), &code).await?;
    let cached_locale = take_change_email_locale(&state, &code).await;
    if let Some(previous_email) = previous_email {
        // Provider-synthesized placeholder is undeliverable; skip notification.
        if !is_any_placeholder_email(&previous_email) {
            let locale =
                match crate::mailflow::load_user_locale(&state, &identity.user_id()).await {
                    Some(user_locale) => user_locale,
                    None => cached_locale
                        .unwrap_or_else(|| herald_core::DEFAULT_EMAIL_LOCALE.to_string()),
                };
            notify_previous_email(&state, &realm_id, &previous_email, &locale).await;
        }
    }

    Ok(ApiResult::ok(ChangeEmailResponse {
        message: "ok".to_string(),
    }))
}

/// Best-effort notification to the displaced mailbox; a send failure never
/// rolls back or fails the committed change.
fn is_any_placeholder_email(email: &str) -> bool {
    is_placeholder_email(email) || crate::ldap_login::is_ldap_placeholder_email(email)
}

async fn notify_previous_email(state: &AppState, realm_id: &str, old_email: &str, locale: &str) {
    let link = match realm_public_url(state, realm_id, "auth/login").await {
        Ok(link) => link,
        Err(e) => {
            tracing::error!("Failed to build login URL for email-change notification: {e}");
            return;
        }
    };
    if let Err(e) = EmailService::send_templated_email(
        &state.pool,
        realm_id,
        old_email,
        EmailTemplateKind::EmailChanged,
        &link,
        Some(locale),
    )
    .await
    {
        tracing::error!("Failed to send email-change notification: {e}");
    }
}

/// Returns the displaced email when a notification is warranted (`None` when
/// the new address equals the old one).
async fn confirm_email_change_internal(
    state: &AppState,
    current_realm_id: &str,
    current_user_id: &str,
    code: &str,
) -> Result<Option<String>, ApiError> {
    let parsed = ChangeEmailCode::parse(code)?;

    let user_id = uuid::Uuid::parse_str(parsed.user_id)
        .map_err(|_| ApiError::bad_request("invalid user_id in change code".to_string()))?;

    if parsed.realm_id != current_realm_id || parsed.user_id != current_user_id {
        return Err(ApiError::forbidden(
            "cannot confirm email change for a different user",
        ));
    }

    let mut tx = state.pool.begin().await.map_err(|e| {
        tracing::error!("Failed to begin transaction: {}", e);
        ApiError::internal("Failed to begin transaction")
    })?;

    // TTL cutoff: the emailed link must not stay usable forever.
    let code_cutoff = chrono::Utc::now()
        .checked_sub_signed(chrono::Duration::seconds(
            EMAIL_VERIFICATION_CODE_TTL_SECONDS as i64,
        ))
        .expect("TTL cutoff fits the DateTime range");
    let new_email: Option<String> = sqlx::query_scalar(
        "SELECT email FROM email_verification_code WHERE realm_id = $1 AND (verification_code = $2 OR verification_code = $3) AND type = 'change_email' AND created_at >= $4 ORDER BY id DESC LIMIT 1 FOR UPDATE",
    )
    .bind(current_realm_id)
    .bind(hash_otp_code(code))
    .bind(code)
    .bind(code_cutoff)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| {
        tracing::error!("Failed to retrieve email verification code: {}", e);
        ApiError::internal("Failed to retrieve verification code")
    })?;

    let new_email =
        new_email.ok_or_else(|| ApiError::bad_request("change code not found".to_string()))?;

    // FOR UPDATE serializes concurrent confirms: without it, read-committed
    // snapshots can race and the second notify would target an already-displaced mailbox.
    let old_email: String =
        sqlx::query_scalar("SELECT email FROM account WHERE realm_id = $1 AND id = $2 FOR UPDATE")
            .bind(current_realm_id)
            .bind(user_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| {
                tracing::error!("Failed to load previous email: {}", e);
                ApiError::internal("Failed to change email")
            })?;

    let update_result = sqlx::query(
        "UPDATE account SET email = $1, email_verified = TRUE, updated_at = NOW() WHERE realm_id = $2 AND id = $3",
    )
    .bind(&new_email)
    .bind(current_realm_id)
    .bind(user_id)
    .execute(&mut *tx)
    .await;

    match update_result {
        Ok(_) => {
            sqlx::query("DELETE FROM email_verification_code WHERE realm_id = $1 AND (verification_code = $2 OR verification_code = $3) AND type = 'change_email'")
                .bind(current_realm_id)
                .bind(hash_otp_code(code))
                .bind(code)
                .execute(&mut *tx)
                .await
                .map_err(|e| {
                    tracing::error!("Failed to delete verification code: {}", e);
                    ApiError::internal("Failed to delete verification code")
                })?;

            // Invalidate any pending reset/verify codes bound to the released address
            // so they cannot rebind to a future account that registers old_email.
            if old_email != new_email {
                sqlx::query(
                    "DELETE FROM email_verification_code WHERE realm_id = $1 AND email = $2",
                )
                .bind(current_realm_id)
                .bind(&old_email)
                .execute(&mut *tx)
                .await
                .map_err(|e| {
                    tracing::error!("Failed to invalidate codes for released email: {}", e);
                    ApiError::internal("Failed to invalidate verification codes")
                })?;
            }

            tx.commit().await.map_err(|e| {
                tracing::error!("Failed to commit transaction: {}", e);
                ApiError::internal("Failed to commit transaction")
            })?;
            // Stored addresses may predate normalization (e.g. mixed-case bootstrap
            // admin); a case-only change must not raise a notification.
            Ok((normalize_email(&old_email) != new_email).then_some(old_email))
        }
        Err(e) => {
            if let sqlx::Error::Database(db_err) = &e
                && db_err.code().as_deref() == Some("23505")
            {
                return Err(ApiError::conflict("email already in use".to_string()));
            }
            tracing::error!("Failed to change email: {}", e);
            Err(ApiError::internal("Failed to change email".to_string()))
        }
    }
}

/// Code format `realmId_userId_uuid_ts`: realm_id may contain underscores while
/// the UUID/timestamp never do, so parsing splits from the right.
struct ChangeEmailCode<'a> {
    realm_id: &'a str,
    user_id: &'a str,
    _uuid: &'a str,
    _ts: &'a str,
}

impl<'a> ChangeEmailCode<'a> {
    fn generate(realm_id: &str, user_id: &str) -> String {
        let ts = epoch_seconds();
        format!("{}_{}_{}_{}", realm_id, user_id, uuid::Uuid::now_v7(), ts)
    }

    fn parse(code: &'a str) -> Result<Self, ApiError> {
        let mut parts = code.rsplitn(3, '_');
        let _ts = parts
            .next()
            .ok_or_else(|| ApiError::bad_request("invalid change code".to_string()))?;
        let _uuid = parts
            .next()
            .ok_or_else(|| ApiError::bad_request("invalid change code".to_string()))?;
        let remainder = parts
            .next()
            .ok_or_else(|| ApiError::bad_request("invalid change code".to_string()))?;

        let mut rp = remainder.rsplitn(2, '_');
        let user_id = rp
            .next()
            .ok_or_else(|| ApiError::bad_request("invalid change code".to_string()))?;
        let realm_id = rp
            .next()
            .ok_or_else(|| ApiError::bad_request("invalid change code".to_string()))?;

        Ok(Self {
            realm_id,
            user_id,
            _uuid,
            _ts,
        })
    }
}
