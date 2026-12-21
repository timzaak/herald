use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
};
use axum_valid::Valid;
use chrono::Utc;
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
    BrowserTokenService, CredentialScope, TargetOperation, TokenCredentialContext,
};
use herald_core::domain::oauth::is_placeholder_email;
use herald_core::domain::security_constants::{
    CHANGE_EMAIL_CONFIRM_IP_RATE_LIMIT, CHANGE_EMAIL_REQUEST_EMAIL_RATE_LIMIT,
    CHANGE_EMAIL_REQUEST_IP_RATE_LIMIT, EMAIL_VERIFICATION_CODE_TTL_SECONDS,
    PLACEHOLDER_EMAIL_BIND_SESSION_MAX_AGE_SECONDS,
};
use herald_core::domain::user::User;
use herald_core::infrastructure::authentication::RedisBrowserTokenService;
use herald_core::third::email::{EmailService, EmailTemplateKind};

#[derive(Serialize, Deserialize, ToSchema, Validate)]
#[serde(rename_all = "camelCase")]
pub struct ChangeEmailRequest {
    #[validate(email)]
    pub new_email: String,

    /// Fresh re-authentication ticket obtained from `/api/user/reauth/verify`.
    /// Required for accounts that already hold a real mailbox. Omitted only
    /// on the placeholder-bind path: an account whose current email is a
    /// provider placeholder (`*.placeholder`) owns no reauth factor, and
    /// binds its FIRST real mailbox under a fresh-session gate instead (see
    /// `require_fresh_login_session`).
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

    // The bind exists to REPLACE a placeholder with a real, deliverable
    // mailbox — a placeholder target would recreate the exact state the
    // flow is designed to eliminate.
    if is_placeholder_email(&new_email) {
        return Err(ApiError::bad_request(
            "New email must be a real address".to_string(),
        ));
    }

    // Apply rate limiting: 1 request per minute per IP and email. Runs ahead of
    // every cheaper early exit below so realms without a mail channel cannot
    // bypass the limiter by spamming the 400 rejection path.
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

    // Email change is a dead end without a mail channel: the confirmation mail
    // would never arrive, and the send would be silently skipped into a fake
    // success. Reject before the single-use reauth ticket is consumed (same
    // precedence as the change_password byte-length gate) and before any code
    // is issued.
    if !is_email_configured(&state, &realm_id).await? {
        return Err(ApiError::bad_request(
            "Email is not configured for this realm".to_string(),
        ));
    }

    // Two assurance paths into the same confirmation flow:
    // - real mailbox today → the existing high-assurance reauth ticket;
    // - placeholder mailbox (OAuth-only account) → no reauth factor exists to
    //   present, so a FRESH login session is the compensating control.
    if is_placeholder_email(&user.email) {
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

    // Generate verification code and create email change request
    let code =
        request_email_change_internal(&state, &realm_id, &identity.user_id(), &new_email).await?;

    // Send confirmation email
    send_confirmation_email(&state, &realm_id, &new_email, &code).await?;

    Ok(ApiResult::ok(ChangeEmailResponse {
        message: "ok".to_string(),
    }))
}

/// Session-freshness gate for the placeholder-bind path.
///
/// Placeholder accounts are created by provider logins that returned no
/// address, so they typically own none of the reauth factors (password /
/// TOTP / passkey) — the ordinary ticket gate would make first-mailbox
/// binding impossible. The compensating control: the browser family must
/// have logged in within [`PLACEHOLDER_EMAIL_BIND_SESSION_MAX_AGE_SECONDS`].
/// The age is measured from the family's login ceremony, NOT the
/// refresh-rotated access token (rotation hands a long-lived session a young
/// token forever). Families of unknown age (pre-metadata-index, or the
/// best-effort login write failed) fail closed: 401 `session_stale`, the
/// caller must sign in again and retry.
async fn require_fresh_login_session(
    state: &AppState,
    context: &TokenCredentialContext,
) -> Result<(), ApiError> {
    let token_service = RedisBrowserTokenService::new(state.redis_manager.clone());
    let created_at = token_service
        .family_created_at(context.family_id)
        .await
        .map_err(|e| {
            tracing::error!(%e, "Failed to read session creation time for placeholder bind");
            ApiError::internal("Failed to verify session freshness")
        })?;
    let fresh = created_at.is_some_and(|created| {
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

/// Best-effort audit marker for the reauth-exempt bind path: attaching a
/// mailbox without presenting a second factor is a security-relevant
/// decision, and the log must be able to tell it apart from an ordinary
/// change-email (`method: bind_email`, `from_placeholder: true`). A write
/// failure is logged, never surfaced — the bind itself must proceed.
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

/// Internal function to create email change request
/// This contains the business logic for generating and storing verification codes
///
/// Digest at rest: the row stores `hash_otp_code(code)` — same
/// invariant as the OTP family; the confirm path hashes the presented code.
/// The raw code is mirrored under the non-production debug echo so demo/E2E
/// suites without a readable mailbox can complete the flow; production never
/// writes it.
async fn request_email_change_internal(
    state: &AppState,
    realm_id: &str,
    user_id: &str,
    new_email: &str,
) -> Result<String, ApiError> {
    let code = ChangeEmailCode::generate(realm_id, user_id);

    // Newest code wins (mirrors the verification-code repository): the confirm
    // path reads the latest row, so older unconsumed change-email codes are
    // invalidated instead of staying usable for the full TTL.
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

/// Internal function to send confirmation email
async fn send_confirmation_email(
    state: &AppState,
    realm_id: &str,
    new_email: &str,
    code: &str,
) -> Result<(), ApiError> {
    // The mailed link must land on the frontend confirm page: the confirm
    // endpoint accepts a Bearer credential only, so a backend API link opened
    // from a mail client can never succeed.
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
        None,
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

    // Use the current authenticated session as the source of truth so a stolen
    // confirmation code cannot be replayed across users or sessions.
    if let Some(previous_email) =
        confirm_email_change_internal(&state, &realm_id, &identity.user_id(), &code).await?
    {
        // A displaced placeholder is provider-synthesized and undeliverable:
        // notifying it would only feed SMTP failures and noise. This is the
        // normal arm of the bind path (old = placeholder, new = real).
        if !is_placeholder_email(&previous_email) {
            notify_previous_email(&state, &realm_id, &previous_email).await;
        }
    }

    Ok(ApiResult::ok(ChangeEmailResponse {
        message: "ok".to_string(),
    }))
}

/// Best-effort notification to the displaced mailbox after a committed email
/// change: a send failure is logged and swallowed — the change itself must not
/// be rolled back or reported as failed.
async fn notify_previous_email(state: &AppState, realm_id: &str, old_email: &str) {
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
        None,
    )
    .await
    {
        tracing::error!("Failed to send email-change notification: {e}");
    }
}

/// Internal function to handle email change confirmation with transaction management
/// This function contains the business logic that should ideally be in a service layer
///
/// Returns the displaced email address when a notification is warranted
/// (`None` when the new address equals the old one — nothing actually changed).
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

    // Begin transaction for atomic code lookup + email update
    let mut tx = state.pool.begin().await.map_err(|e| {
        tracing::error!("Failed to begin transaction: {}", e);
        ApiError::internal("Failed to begin transaction")
    })?;

    // Retrieve the new email from verification code (inside tx for atomicity).
    // Codes older than the TTL are rejected — the emailed link must not stay
    // usable forever.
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

    // Capture the displaced address before the UPDATE so the post-commit
    // notification can reach the previous mailbox. FOR UPDATE serializes
    // concurrent confirms on the account row: without it, read-committed
    // snapshots can race (two codes for different addresses confirming at
    // once) and the second notify would target an already-displaced mailbox.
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

    // Update user email
    let update_result = sqlx::query(
        "UPDATE account SET email = $1, updated_at = NOW() WHERE realm_id = $2 AND id = $3",
    )
    .bind(&new_email)
    .bind(current_realm_id)
    .bind(user_id)
    .execute(&mut *tx)
    .await;

    match update_result {
        Ok(_) => {
            // Delete the verification code after successful update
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

            // Commit transaction
            tx.commit().await.map_err(|e| {
                tracing::error!("Failed to commit transaction: {}", e);
                ApiError::internal("Failed to commit transaction")
            })?;
            // The stored address may predate normalization (e.g. a bootstrap
            // admin seeded from a mixed-case env var), so compare through the
            // same normalize the new address went through — a case-only change
            // is a no-op for the mailbox and must not raise a notification.
            Ok((normalize_email(&old_email) != new_email).then_some(old_email))
        }
        Err(e) => {
            // Handle unique constraint violation (email already exists)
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

/// Verification code for email change: `realmId_userId_uuid_ts`
///
/// realm_id may contain underscores; user_id is a UUID (hyphens, no underscores);
/// uuid and timestamp are always underscore-free.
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
