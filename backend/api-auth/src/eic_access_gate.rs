use axum::http::StatusCode;
use herald_api_base::application::http::{server::api_entities::ApiError, state::AppState};
use herald_core::{domain::client::ClientApp, infrastructure::identity_center::access_rows};
use uuid::Uuid;
pub fn denied(code: &str) -> ApiError {
    ApiError::with_error_code(StatusCode::FORBIDDEN, code, code)
}

/// Returns the live `require_mfa` policy; consent probes offer step-up once eligibility passes.
pub async fn enforce_client_app_access(
    state: &AppState,
    realm: &str,
    user: Uuid,
    app: &ClientApp,
) -> Result<bool, ApiError> {
    // The eligibility snapshot folds `enabled` into `active`: a disabled app must
    // report `client_app_disabled`, not a user-disabled code.
    if !app.enabled {
        return Err(ApiError::with_error_code(
            StatusCode::FORBIDDEN,
            "client_app_disabled",
            "client_app_disabled",
        ));
    }
    let row = access_rows(&state.pool, realm, user, Some(app.id))
        .await
        .map_err(|_| ApiError::internal("Cannot verify application access"))?
        .pop()
        .ok_or_else(|| denied("EIC_USER_DISABLED"))?;
    if let Some(code) = row.eligibility().error_code() {
        return Err(denied(code));
    }
    Ok(row.require_mfa)
}

pub async fn require_mfa_or_enrollment(
    state: &AppState,
    realm: &str,
    user: Uuid,
    app: &ClientApp,
    has_second_factor: bool,
) -> Result<(), ApiError> {
    if enforce_client_app_access(state, realm, user, app).await? && !has_second_factor {
        return Err(denied("EIC_MFA_ENROLLMENT_REQUIRED"));
    }
    Ok(())
}

pub async fn strong_factors(
    state: &AppState,
    realm: &str,
    user: Uuid,
    source: Option<(&axum::http::HeaderMap, Uuid)>,
) -> Result<Vec<&'static str>, ApiError> {
    let (rp, realm_wide) = if let Some((headers, client)) = source {
        (
            crate::reauth::reauth_probe_rp(state, realm, headers, Some(client)).await?,
            false,
        )
    } else {
        (
            None,
            crate::passkey_rp::is_passkey_enabled(state, realm).await?,
        )
    };
    let (totp, passkey): (bool, bool) = sqlx::query_as(
        "SELECT EXISTS(SELECT 1
        FROM user_totp_config
        WHERE user_id=$2 AND enabled),EXISTS(SELECT 1
        FROM user_passkey_credential
        WHERE realm_id=$1 AND user_id=$2 AND ($4 OR rp_id=$3))",
    )
    .bind(realm)
    .bind(user)
    .bind(rp.map(|p| p.id))
    .bind(realm_wide)
    .fetch_one(&state.pool)
    .await
    .map_err(|_| ApiError::internal("Cannot verify enrollment"))?;
    let mut factors = Vec::new();
    if totp {
        factors.push("totp")
    }
    if passkey {
        factors.push("passkey")
    }
    Ok(factors)
}

pub async fn enforce_issuance(
    state: &AppState,
    realm: &str,
    user: Uuid,
    app: &ClientApp,
    strong: bool,
) -> Result<(), ApiError> {
    let require_mfa = enforce_client_app_access(state, realm, user, app).await?;
    if require_mfa && !strong {
        return Err(mfa_denial(state, realm, user, None).await);
    }
    Ok(())
}

pub async fn mfa_denial(
    state: &AppState,
    realm: &str,
    user: Uuid,
    source: Option<(&axum::http::HeaderMap, Uuid)>,
) -> ApiError {
    match strong_factors(state, realm, user, source).await {
        Err(error) => error,
        Ok(factors) if factors.is_empty() => denied("EIC_MFA_ENROLLMENT_REQUIRED"),
        Ok(_) => denied("EIC_MFA_STEP_UP_REQUIRED"),
    }
}

pub async fn mark_issued_family(state: &AppState, token: &str) -> Result<(), ApiError> {
    mark_issued_family_at(state, token, Some(chrono::Utc::now())).await
}

/// `None` keeps the family's (absent) MFA-ceremony timestamp instead of fabricating one.
pub async fn mark_issued_family_at(
    state: &AppState,
    token: &str,
    verified_at: Option<chrono::DateTime<chrono::Utc>>,
) -> Result<(), ApiError> {
    use herald_core::domain::authentication::BrowserTokenService;
    let data = state
        .browser_token_service
        .lookup_access_token(token)
        .await?
        .ok_or_else(|| ApiError::unauthorized("Session expired"))?;
    state
        .browser_token_service
        .mark_family_mfa_verified(data.family_id, verified_at)
        .await?;
    Ok(())
}
pub fn strong_code(
    code: &str,
    fresh: bool,
    inherited: Option<chrono::DateTime<chrono::Utc>>,
) -> Result<String, ApiError> {
    let mut record: serde_json::Value = serde_json::from_str(code)
        .map_err(|_| ApiError::internal("Invalid authorization code record"))?;
    let Some(record_obj) = record.as_object_mut() else {
        return Err(ApiError::internal("Invalid authorization code record"));
    };
    record_obj.insert("mfa_verified".to_string(), true.into());
    record_obj.insert("mfa_fresh".to_string(), fresh.into());
    if !fresh && let Some(at) = inherited {
        record_obj.insert("inherited_ceremony".to_string(), at.timestamp().into());
    }
    Ok(record.to_string())
}

pub async fn apply_step_up(
    state: &AppState,
    family: Uuid,
    meta: &herald_core::domain::authentication::ReauthResult,
    required: bool,
) -> Result<bool, ApiError> {
    use herald_core::domain::authentication::ReauthFactor;
    if matches!(meta.factor, ReauthFactor::Totp | ReauthFactor::Passkey) {
        state
            .browser_token_service
            .mark_family_mfa_verified(family, Some(meta.verified_at))
            .await?;
        Ok(true)
    } else if required {
        Err(denied("EIC_MFA_STEP_UP_REQUIRED"))
    } else {
        Ok(false)
    }
}
