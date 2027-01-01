// serde_json::Value indexing is panic-free (missing/wrong-type reads yield Null, mapped to
// absence paths); clippy cannot see that contract, so it is silenced file-wide.
// Slice/array/str indexing must still use .get()/.first().
#![allow(clippy::indexing_slicing)]

use axum::{
    Json,
    extract::{Path, State},
    http::HeaderMap,
    response::IntoResponse,
};
use herald_api_base::application::http::valid::Valid;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;
use validator::Validate;

use herald_api_base::application::http::auth::util::{
    ClientIp, rate_limit_hit, user_agent_from_headers,
};
use herald_api_base::application::http::server::api_entities::ApiError;
pub use herald_api_base::application::http::server::api_entities::ErrorResponse;
use herald_api_base::application::http::state::AppState;
use herald_core::domain::audit::{
    ActorType, AuditAction, AuditCategory, AuditEventRepository, AuditResult, AuditTargetType,
    NewAuditEvent,
};
use herald_core::domain::authentication::{AuthMethod, BrowserTokenService};
use herald_core::domain::client::ports::ClientService;
use herald_core::domain::common::entities::app_errors::CoreError;
use herald_core::domain::security_constants::{
    DEFAULT_OAUTH_CODE_TTL_SECONDS, TOTP_VERIFY_IP_RATE_LIMIT, TOTP_VERIFY_USER_RATE_LIMIT,
};
use herald_core::domain::user::ports::UserRepository;
use herald_core::domain::user_totp::{
    TotpVerificationResultWithBackup, UserTotpRepository, UserTotpService,
};
use herald_core::infrastructure::user_totp::PostgresUserTotpRepository;

use crate::browser_token::BrowserTokenResponse;
use crate::consent_gate::AuthConsentAgreement;

#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct VerifyTotpRequest {
    pub temp_token: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(required = false)]
    pub agreements: Option<Vec<AuthConsentAgreement>>,
}

impl Validate for VerifyTotpRequest {
    fn validate(&self) -> Result<(), validator::ValidationErrors> {
        let mut errors = validator::ValidationErrors::new();

        if self.temp_token.is_empty() {
            errors.add("temp_token", validator::ValidationError::new("required"));
        }

        if self.code.is_none() && self.backup_code.is_none() {
            errors.add(
                "",
                validator::ValidationError::new("either_code_or_backup_code_required"),
            );
        }

        if let Some(code) = &self.code
            && (code.len() != 6 || !code.chars().all(|c| c.is_ascii_digit()))
        {
            errors.add("code", validator::ValidationError::new("invalid_format"));
        }

        if let Some(backup_code) = &self.backup_code
            && (backup_code.len() != 6 || !backup_code.chars().all(|c| c.is_ascii_digit()))
        {
            errors.add(
                "backup_code",
                validator::ValidationError::new("invalid_format"),
            );
        }

        if self.agreements.as_ref().is_some_and(|a| a.len() > 2) {
            errors.add("agreements", validator::ValidationError::new("length"));
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }
}

#[derive(Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct VerifyTotpResponse {
    pub message: String,
    pub user_id: String,
    pub token: String,
    pub expires_in_seconds: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub redirect_to: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub consent_required: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agreements: Option<Vec<herald_core::domain::legal::LegalAgreementSummary>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub restricted_session: Option<BrowserTokenResponse>,
}

use crate::temp_session::{TempSessionData, temp_session_key};

async fn record_totp_login_audit(
    state: &AppState,
    session: &TempSessionData,
    client_ip: &str,
    user_agent: Option<String>,
    result: AuditResult,
    reason: Option<&str>,
) {
    let action = if result == AuditResult::Success {
        AuditAction::AuthLogin
    } else {
        AuditAction::AuthLoginFailed
    };
    if let Err(error) = state
        .audit_event_repository
        .create(NewAuditEvent {
            realm_id: session.realm_id.clone(),
            category: AuditCategory::Auth,
            action,
            actor_id: session.user_id.clone(),
            actor_type: Some(ActorType::User),
            actor_name: None,
            target_type: AuditTargetType::User,
            target_id: session.user_id.clone(),
            target_name: None,
            result,
            details: Some(serde_json::json!({
                "method": "password_totp",
                "client_id": session.client_id,
                "reason": reason,
            })),
            ip_address: Some(client_ip.to_string()),
            user_agent,
            trace_id: None,
        })
        .await
    {
        tracing::warn!(%error, "Failed to record TOTP login audit event");
    }
}

/// Verify TOTP code for two-factor authentication
///
/// Completes the login process for users with TOTP enabled. Accepts either a TOTP code
/// from an authenticator app or a backup code. Creates a permanent session on success.
#[utoipa::path(
    post,
    path = "/api/auth/{realmId}/login/verify-totp",
    tag = "auth",
    params(
        ("realmId" = String, Path, description = "Realm ID")
    ),
    request_body = VerifyTotpRequest,
    responses(
        (status = 200, description = "TOTP verification successful", body = BrowserTokenResponse),
        (status = 400, description = "Bad request", body = ErrorResponse),
        (status = 401, description = "Invalid TOTP code or backup code", body = ErrorResponse),
        (status = 429, description = "Too many attempts", body = ErrorResponse),
    )
)]
pub async fn handle_verify_totp(
    Path(realm_id): Path<String>,
    State(state): State<AppState>,
    ClientIp(client_ip): ClientIp,
    headers: HeaderMap,
    Valid(Json(req)): Valid<Json<VerifyTotpRequest>>,
) -> Result<impl IntoResponse, ApiError> {
    let user_agent = user_agent_from_headers(&headers);

    let temp_key = temp_session_key(&req.temp_token);

    let temp_session_json: Option<String> = state.cache.get(&temp_key).await.map_err(|e| {
        tracing::error!("Failed to get temp session from the cache backend: {}", e);
        ApiError::internal("Redis operation error".to_string())
    })?;

    let temp_session_json = temp_session_json.ok_or(ApiError::unauthorized(
        "Invalid or expired temporary token".to_string(),
    ))?;

    let temp_session: TempSessionData = serde_json::from_str(&temp_session_json).map_err(|e| {
        tracing::error!("Failed to parse temp session JSON: {}", e);
        ApiError::internal("Redis operation error".to_string())
    })?;

    if temp_session.realm_id != realm_id {
        return Err(ApiError::bad_request(
            "Path realm_id does not match temporary session realm".to_string(),
        ));
    }

    let client_app = state
        .service
        .client_service()
        .get_client_app_by_client_id(&temp_session.realm_id, &temp_session.client_id)
        .await
        .map_err(|_| ApiError::internal("Client app lookup failed".to_string()))?;
    if !client_app.enabled
        || client_app.id != temp_session.client_app_id
        || !matches!(temp_session.flow.as_str(), "custom_user_ui" | "enterprise")
    {
        return Err(ApiError::unauthorized("Invalid temporary token"));
    }

    rate_limit_hit(
        &state,
        format!("totp:verify:user:{}", temp_session.user_id),
        TOTP_VERIFY_USER_RATE_LIMIT.0,
        TOTP_VERIFY_USER_RATE_LIMIT.1,
    )
    .await?;
    rate_limit_hit(
        &state,
        format!("totp:verify:ip:{}", client_ip),
        TOTP_VERIFY_IP_RATE_LIMIT.0,
        TOTP_VERIFY_IP_RATE_LIMIT.1,
    )
    .await?;

    if crate::totp_lockout::totp_lockout_active(&state.cache, &temp_session.user_id).await? {
        return Err(ApiError::too_many_requests(
            "Too many failed attempts. Please try again in 15 minutes.".to_string(),
        ));
    }

    let user_id = Uuid::parse_str(&temp_session.user_id).map_err(|_| {
        tracing::error!(
            "Invalid user_id format in temp session: {}",
            temp_session.user_id
        );
        ApiError::internal("Redis operation error".to_string())
    })?;

    let totp_repo = PostgresUserTotpRepository::new(state.db.clone());
    let totp_config =
        totp_repo
            .get_config_by_user_id(user_id)
            .await?
            .ok_or(ApiError::unauthorized(
                "TOTP not configured for this user".to_string(),
            ))?;

    if !totp_config.enabled {
        return Err(ApiError::unauthorized("TOTP is not enabled".to_string()));
    }

    let _using_totp_code = req.code.is_some();

    let backup_codes = if req.backup_code.is_some() {
        totp_repo.get_backup_codes(totp_config.id).await?
    } else {
        Vec::new()
    };

    // Both reads serve only the TOTP-code branch — the backup branch (bcrypt)
    // must keep working without TOTP_SECRET_KEY or a keystore row (the cutover
    // recovery lifeline), and errors must surface before the GETDEL ceremony
    // claim so a failed decrypt leaves the temp session usable by a backup code.
    let (last_code_res, code_with_key_res) = tokio::join!(
        async {
            if req.code.is_some() {
                crate::totp_replay::load_last_code(&state.cache, &temp_session.user_id).await
            } else {
                Ok(None)
            }
        },
        async {
            match req.code.clone() {
                Some(code) => {
                    let dek =
                        crate::totp_secret_keys::ensure_realm_dek(&state, &totp_config.realm_id)
                            .await?;
                    Ok::<_, ApiError>(Some((code, dek.key)))
                }
                None => Ok(None),
            }
        },
    );
    let last_code_data: Option<String> = last_code_res?;
    let code_with_key: Option<(String, [u8; 32])> = code_with_key_res?;

    let verification_result = UserTotpService::verify_totp_or_backup_code(
        &totp_config,
        code_with_key,
        req.backup_code.clone(),
        backup_codes,
        last_code_data.as_deref(),
    )?;

    // Atomic ceremony claim: for verification-shaped credentials the temp session is consumed (GETDEL)
    // BEFORE the credential is spent — of two concurrent completions sharing one temp token, only the
    // claim winner reaches session issuance and the loser's cleanup cannot invalidate the winner's mint.
    if matches!(
        verification_result,
        TotpVerificationResultWithBackup::Valid
            | TotpVerificationResultWithBackup::BackupCodeUsed(_)
    ) {
        let claimed_temp: Option<String> = state
            .cache
            .get_del(&temp_key)
            .await
            .map_err(|e| {
                tracing::error!("Failed to consume temp token: {}", e);
                ApiError::internal("Redis operation error".to_string())
            })?
            .and_then(|bytes| String::from_utf8(bytes).ok());
        if claimed_temp.is_none() {
            record_totp_login_audit(
                &state,
                &temp_session,
                &client_ip,
                user_agent,
                AuditResult::Failure,
                Some("temp_token_consumed_concurrently"),
            )
            .await;
            return Err(ApiError::unauthorized(
                "Invalid or expired temporary token".to_string(),
            ));
        }
    }

    let mut verification_result = verification_result;
    match verification_result {
        TotpVerificationResultWithBackup::Valid => {
            // Atomic check-and-set: two concurrent submissions of one still-valid code cannot both
            // record it — the racing loser is rejected as a replay instead of minting a second session.
            match crate::totp_replay::consume_last_code(
                &state.cache,
                &temp_session.user_id,
                // Valid is only produced in the Some(code) branch, so the unwrap is infallible.
                req.code.as_deref().expect("Valid implies req.code is Some"),
            )
            .await?
            {
                crate::totp_replay::CodeConsume::Consumed => {}
                crate::totp_replay::CodeConsume::Replay => {
                    tracing::warn!(
                        user_id = %temp_session.user_id,
                        "TOTP code reuse detected (replay attack)"
                    );
                    verification_result = TotpVerificationResultWithBackup::Replay;
                }
            }
        }
        TotpVerificationResultWithBackup::BackupCodeUsed(code_id) => {
            // The claim is conditional on used = false, so a concurrent submission of the same
            // backup code loses and surfaces Conflict here. Any other error means the burn was
            // never recorded — issuing a session would leave the code replayable, so reject.
            match totp_repo.mark_backup_code_used(code_id).await {
                Ok(_) => {}
                Err(error @ CoreError::Conflict(_)) => {
                    tracing::warn!(
                        user_id = %temp_session.user_id,
                        %error,
                        "Backup code already consumed by a concurrent submission"
                    );
                    verification_result = TotpVerificationResultWithBackup::Expired;
                }
                Err(error) => return Err(error.into()),
            }
        }
        TotpVerificationResultWithBackup::Expired => {
            tracing::debug!(
                user_id = %temp_session.user_id,
                "TOTP code expired (outside valid time window)"
            );
        }
        TotpVerificationResultWithBackup::Replay => {
            tracing::warn!(
                user_id = %temp_session.user_id,
                "TOTP code reuse detected (replay attack)"
            );
        }
    }

    if !matches!(
        verification_result,
        TotpVerificationResultWithBackup::Valid
            | TotpVerificationResultWithBackup::BackupCodeUsed(_)
    ) {
        crate::totp_lockout::record_totp_failure(&state.cache, &temp_session.user_id).await?;

        state.cache.del(&temp_key).await.map_err(|e| {
            tracing::error!("Failed to delete temp token: {}", e);
            ApiError::internal("Redis operation error".to_string())
        })?;

        let error_message = "验证码已过期或无效".to_string();

        record_totp_login_audit(
            &state,
            &temp_session,
            &client_ip,
            user_agent.clone(),
            AuditResult::Failure,
            Some("invalid_totp"),
        )
        .await;

        return Err(ApiError::unauthorized(error_message));
    }

    // The temp token was already claimed (GETDEL) above; clear the failure count.
    crate::totp_lockout::clear_totp_failures(&state.cache, &temp_session.user_id).await?;

    totp_repo
        .update_last_used(totp_config.id, chrono::Utc::now())
        .await?;

    let user = state.user_repository.get_user_by_id(user_id).await?;
    if user.status.is_disabled() {
        return Err(ApiError::unauthorized("Account is disabled".to_string()));
    }
    crate::eic_access_gate::enforce_issuance(&state, &user.realm_id, user.id, &client_app, true)
        .await?;

    if temp_session.flow == "enterprise" {
        use crate::enterprise_pending::EnterpriseCompletion;
        return crate::enterprise_pending::finish_mfa(
            &state,
            &req.temp_token,
            user_id,
            &realm_id,
            temp_session.client_app_id,
            "totp",
        )
        .await
        .map(|done| match done {
            EnterpriseCompletion::Redirect(url) => Json(VerifyTotpResponse {
                message: "ok".into(),
                user_id: user_id.to_string(),
                token: String::new(),
                expires_in_seconds: 0,
                redirect_to: Some(url),
                consent_required: None,
                agreements: None,
                restricted_session: None,
            })
            .into_response(),
            EnterpriseCompletion::Tokens(tokens) => Json(tokens).into_response(),
            EnterpriseCompletion::DeferredConsent {
                tokens,
                redirect_url,
            } => crate::oauth_oidc::deferred_consent_token_response(tokens, &redirect_url),
        });
    }
    if let Some(ref link) = temp_session.pending_ldap_link {
        crate::ldap_login::persist_pending_ldap_link(&state, &temp_session.realm_id, link, user_id)
            .await?;
    }
    let effective_auth_method = temp_session.auth_method.unwrap_or(AuthMethod::Password);

    if let Some(summaries) = crate::consent_gate::evaluate_login_consent_gate(
        &state,
        &user,
        &temp_session.realm_id,
        req.agreements.as_deref(),
        Some(client_ip.clone()),
        None,
    )
    .await
    {
        if effective_auth_method == AuthMethod::Oauth {
            crate::consent_gate::record_oauth_callback_consent(
                &state,
                &user,
                &temp_session.realm_id,
                &summaries,
                Some(client_ip.clone()),
                user_agent.clone(),
            )
            .await;
        } else {
            let restricted_session = crate::consent_gate::mint_consent_restricted_session(
                &state,
                &user,
                &client_app,
                user_agent.clone(),
                Some(client_ip.clone()),
                effective_auth_method,
            )
            .await?;
            crate::eic_access_gate::mark_issued_family(&state, &restricted_session.access_token)
                .await?;
            let response = Json(VerifyTotpResponse {
                message: "consent required".to_string(),
                user_id: temp_session.user_id,
                token: String::new(),
                expires_in_seconds: 0,
                redirect_to: None,
                consent_required: Some(true),
                agreements: Some(summaries),
                restricted_session: Some(restricted_session.into()),
            })
            .into_response();

            return Ok(response);
        }
    }

    let has_oauth = temp_session.oauth_client_id.is_some()
        && temp_session.redirect_uri.is_some()
        && temp_session.state.is_some();

    if has_oauth {
        let oauth_client_id = temp_session
            .oauth_client_id
            .as_ref()
            .expect("checked above");
        let redirect_uri = temp_session.redirect_uri.as_ref().expect("checked above");
        let state_param = temp_session.state.as_ref().expect("checked above");

        crate::oauth_oidc::ensure_oauth_client_allows_auth_method(
            &state,
            &temp_session.realm_id,
            oauth_client_id,
            effective_auth_method,
        )
        .await?;

        if let Some(consent_url) = crate::oauth_oidc::oauth_consent_redirect_if_needed(
            &state,
            &temp_session.realm_id,
            user.id,
            &client_app.client_id,
            oauth_client_id,
            redirect_uri,
            state_param,
        )
        .await?
        {
            let tokens = state
                .browser_token_service
                .create_token_family_with_auth_method(
                    &user,
                    &client_app,
                    user_agent.clone(),
                    Some(client_ip.clone()),
                    effective_auth_method,
                )
                .await?;
            crate::eic_access_gate::mark_issued_family(&state, &tokens.access_token).await?;
            record_totp_login_audit(
                &state,
                &temp_session,
                &client_ip,
                user_agent.clone(),
                AuditResult::Success,
                None,
            )
            .await;
            return Ok(crate::oauth_oidc::deferred_consent_token_response(
                tokens,
                &consent_url,
            ));
        }

        // Atomic GET+DEL: one-time use.
        let state_key = format!("oauth:state:{}", state_param);
        let state_json: Option<String> = state
            .cache
            .get_del(&state_key)
            .await
            .map_err(|e| {
                tracing::error!(error = %e, "GETDEL failed for OAuth state");
                ApiError::internal("Redis operation error".to_string())
            })?
            .and_then(|bytes| String::from_utf8(bytes).ok());

        let state_json = state_json.ok_or_else(|| {
            ApiError::bad_request(
                "OAuth state not found or already used. Please restart the authorization flow."
                    .to_string(),
            )
        })?;

        let state_data: serde_json::Value = serde_json::from_str(&state_json).map_err(|e| {
            tracing::error!(error = %e, "Failed to parse OAuth state JSON");
            ApiError::internal("Redis operation error".to_string())
        })?;

        let stored_client_id = state_data["client_id"].as_str().unwrap_or("");
        let stored_realm_id = state_data["realm_id"].as_str().unwrap_or("");
        let stored_redirect_uri = state_data["redirect_uri"].as_str().unwrap_or("");

        if stored_client_id != oauth_client_id {
            return Err(ApiError::bad_request(
                "OAuth state client_id mismatch".to_string(),
            ));
        }
        if stored_realm_id != temp_session.realm_id {
            return Err(ApiError::bad_request(
                "OAuth state realm_id mismatch".to_string(),
            ));
        }
        if stored_redirect_uri != redirect_uri {
            return Err(ApiError::bad_request(
                "OAuth state redirect_uri mismatch".to_string(),
            ));
        }

        // Pending state can outlive a client disable; re-check before minting any code.
        crate::oauth_oidc::ensure_mcp_client_still_enabled(
            &state,
            &temp_session.realm_id,
            oauth_client_id,
        )
        .await?;

        let auth_code = format!("ac_{}", Uuid::now_v7());
        let code_challenge = state_data["code_challenge"]
            .as_str()
            .unwrap_or("")
            .to_string();

        let code_key = format!("oauth:code:{}", auth_code);
        let code_value = crate::oauth_oidc::build_oauth_code_record_from_state(
            &code_challenge,
            oauth_client_id,
            redirect_uri,
            &temp_session.user_id,
            &temp_session.realm_id,
            &state_data,
            Some(effective_auth_method.as_str()),
        );

        state
            .cache
            .set_ex(
                &code_key,
                crate::eic_access_gate::strong_code(&code_value, true, None)?.into_bytes(),
                DEFAULT_OAUTH_CODE_TTL_SECONDS,
            )
            .await
            .map_err(|e| {
                tracing::error!(error = %e, "Failed to store OAuth authorization code");
                ApiError::internal("Redis operation error".to_string())
            })?;

        let redirect_to = crate::oauth_oidc::append_code_and_state(
            redirect_uri,
            &auth_code,
            state_param,
            crate::oauth_oidc::state_iss(&state_data),
        );

        tracing::debug!("OAuth authorization code generated via TOTP verification");

        let response = Json(VerifyTotpResponse {
            message: "ok".to_string(),
            user_id: temp_session.user_id.clone(),
            token: String::new(),
            expires_in_seconds: 0,
            redirect_to: Some(redirect_to),
            consent_required: None,
            agreements: None,
            restricted_session: None,
        })
        .into_response();

        record_totp_login_audit(
            &state,
            &temp_session,
            &client_ip,
            user_agent.clone(),
            AuditResult::Success,
            None,
        )
        .await;

        return Ok(response);
    }

    if !herald_api_base::application::http::auth::util::client_allows_session_auth_method(
        &state,
        &temp_session.realm_id,
        client_app.phone_policy,
        effective_auth_method,
    )
    .await?
    {
        return Err(crate::sms_otp::phone_login_disabled_for_client_error());
    }

    let tokens = state
        .browser_token_service
        .create_token_family_with_auth_method(
            &user,
            &client_app,
            user_agent.clone(),
            Some(client_ip.clone()),
            effective_auth_method,
        )
        .await?;
    crate::eic_access_gate::mark_issued_family(&state, &tokens.access_token).await?;
    record_totp_login_audit(
        &state,
        &temp_session,
        &client_ip,
        user_agent,
        AuditResult::Success,
        None,
    )
    .await;
    Ok(Json(BrowserTokenResponse::from(tokens)).into_response())
}
