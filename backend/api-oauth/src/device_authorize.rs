use axum::{
    Form, Json,
    extract::{Path, State},
};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use herald_api_base::application::http::auth::util::{ClientIp, constant_time_eq, rate_limit_hit};
use herald_api_base::application::http::common::public_helper::realm_public_url;
use herald_api_base::application::http::server::api_entities::ApiError;
use herald_api_base::application::http::state::AppState;
use herald_core::domain::security_constants::{
    DEVICE_AUTHORIZE_IP_RATE_LIMIT, DEVICE_CODE_DEFAULT_INTERVAL_SECONDS, DEVICE_CODE_TTL_SECONDS,
    DEVICE_CODE_USER_CODE_ALPHABET, DEVICE_CODE_USER_CODE_LENGTH,
};

#[derive(Debug, Deserialize, ToSchema)]
pub struct DeviceAuthorizationRequest {
    pub client_id: String,
    #[serde(default)]
    pub client_secret: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct DeviceAuthorizationResponse {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub verification_uri_complete: String,
    pub expires_in: i64,
    pub interval: i64,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct DeviceAuthorizationErrorResponse {
    pub error: String,
    pub error_description: String,
}

fn generate_user_code() -> String {
    let alphabet = DEVICE_CODE_USER_CODE_ALPHABET.as_bytes();
    let len = DEVICE_CODE_USER_CODE_LENGTH;
    // The user_code is a bearer secret: OS RNG (UUIDv4), never UUIDv7 whose leading
    // timestamp bytes are predictable.
    let uuid_bytes = uuid::Uuid::new_v4();
    let bytes = uuid_bytes.as_bytes();
    let mut chars = String::with_capacity(len + 1);
    for i in 0..len {
        if i == 4 {
            chars.push('-');
        }
        let byte = *bytes
            .get(i.rem_euclid(bytes.len()))
            .expect("UUID bytes are non-empty") as usize;
        chars.push(
            *alphabet
                .get(byte.rem_euclid(alphabet.len()))
                .expect("alphabet is non-empty") as char,
        );
    }
    chars
}

/// Start an OAuth 2.0 Device Authorization Grant (RFC 8628)
#[utoipa::path(
    post,
    path = "/api/device/{realmId}/authorize",
    tag = "device",
    params(
        ("realmId" = String, Path, description = "Realm ID"),
    ),
    request_body(content = DeviceAuthorizationRequest, content_type = "application/x-www-form-urlencoded"),
    responses(
        (status = 200, description = "Device authorization created", body = DeviceAuthorizationResponse),
        (status = 400, description = "Bad request", body = DeviceAuthorizationErrorResponse),
        (status = 401, description = "Invalid client", body = DeviceAuthorizationErrorResponse),
        (status = 403, description = "Forbidden", body = DeviceAuthorizationErrorResponse),
    )
)]
pub async fn device_authorize(
    Path(realm_id): Path<String>,
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    Form(payload): Form<DeviceAuthorizationRequest>,
) -> Result<Json<DeviceAuthorizationResponse>, ApiError> {
    if payload.client_id.is_empty() {
        return Err(ApiError::bad_request_json(
            DeviceAuthorizationErrorResponse {
                error: "invalid_request".to_string(),
                error_description: "client_id is required".to_string(),
            },
        ));
    }

    // Per-IP cap: each request writes device_code/user_code state to Redis.
    rate_limit_hit(
        &state,
        format!("rl:device-authorize:ip:{ip}"),
        DEVICE_AUTHORIZE_IP_RATE_LIMIT.0,
        DEVICE_AUTHORIZE_IP_RATE_LIMIT.1,
    )
    .await?;

    let client_row = sqlx::query_as::<_, (bool, bool, Option<String>)>(
        "SELECT enabled, device_code_grant_enabled, client_secret FROM client_app WHERE realm_id = $1 AND client_id = $2",
    )
    .bind(&realm_id)
    .bind(&payload.client_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|e| {
        tracing::error!(
            realm_id = %realm_id,
            client_id = %payload.client_id,
            error = %e,
            "Database query failed: client_app lookup"
        );
        ApiError::internal("Database query failed".to_string())
    })?;

    let Some((enabled, device_code_grant_enabled, client_secret)) = client_row else {
        return Err(ApiError::with_json(
            axum::http::StatusCode::UNAUTHORIZED,
            DeviceAuthorizationErrorResponse {
                error: "invalid_client".to_string(),
                error_description: format!(
                    "Client app with client_id '{}' not found in realm '{}'",
                    payload.client_id, realm_id
                ),
            },
        ));
    };

    // Confidential clients must authenticate with their client_secret (RFC 8628 §3.1).
    if let Some(expected_secret) = client_secret.as_deref().filter(|s| !s.is_empty()) {
        let provided = payload.client_secret.as_deref().unwrap_or("");
        if provided.is_empty() || !constant_time_eq(provided, expected_secret) {
            return Err(ApiError::with_json(
                axum::http::StatusCode::UNAUTHORIZED,
                DeviceAuthorizationErrorResponse {
                    error: "invalid_client".to_string(),
                    error_description: "Client authentication failed".to_string(),
                },
            ));
        }
    }

    if !enabled {
        return Err(ApiError::with_json(
            axum::http::StatusCode::FORBIDDEN,
            DeviceAuthorizationErrorResponse {
                error: "client_app_disabled".to_string(),
                error_description: "Client app is disabled".to_string(),
            },
        ));
    }

    if !device_code_grant_enabled {
        return Err(ApiError::with_json(
            axum::http::StatusCode::FORBIDDEN,
            DeviceAuthorizationErrorResponse {
                error: "unauthorized_client".to_string(),
                error_description: "Device code grant is not enabled for this client".to_string(),
            },
        ));
    }

    // device_code is the polled secret — fully random UUIDv4, not time-ordered v7.
    let device_code = uuid::Uuid::new_v4().to_string();
    let mut user_code = generate_user_code();
    for _ in 0..5 {
        let exists = state
            .cache
            .exists(&format!("deviceUserCode:{}", user_code))
            .await
            .map_err(|e| {
                tracing::error!(error = %e, "EXISTS failed: user code collision check");
                ApiError::internal("Internal server error".to_string())
            })?;
        if !exists {
            break;
        }
        user_code = generate_user_code();
    }

    let user_code_key = format!("deviceUserCode:{}", user_code);
    let exists = state.cache.exists(&user_code_key).await.map_err(|e| {
        tracing::error!(error = %e, "EXISTS failed: final user code collision check");
        ApiError::internal("Internal server error".to_string())
    })?;
    if exists {
        return Err(ApiError::internal(
            "Failed to allocate unique device user code".to_string(),
        ));
    }

    let now = chrono::Utc::now().timestamp();
    let state_json = serde_json::json!({
        "user_code": user_code,
        "client_id": payload.client_id,
        "realm_id": realm_id,
        "status": "pending",
        "user_id": null,
        "interval": DEVICE_CODE_DEFAULT_INTERVAL_SECONDS,
        "last_poll_at": 0,
        "created_at": now,
    })
    .to_string();

    state
        .cache
        .set_batch_ex(&[
            (
                format!("device:{}", device_code),
                state_json.into_bytes(),
                DEVICE_CODE_TTL_SECONDS,
            ),
            (
                user_code_key,
                device_code.as_bytes().to_vec(),
                DEVICE_CODE_TTL_SECONDS,
            ),
        ])
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "Device code storage failed");
            ApiError::internal("Internal server error".to_string())
        })?;

    let verification_uri = realm_public_url(&state, &realm_id, "device").await?;
    let verification_uri_complete =
        realm_public_url(&state, &realm_id, &format!("device/{user_code}")).await?;

    Ok(Json(DeviceAuthorizationResponse {
        device_code,
        user_code,
        verification_uri,
        verification_uri_complete,
        expires_in: DEVICE_CODE_TTL_SECONDS as i64,
        interval: DEVICE_CODE_DEFAULT_INTERVAL_SECONDS,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_generate_user_code_format() {
        let code = generate_user_code();
        assert_eq!(code.len(), DEVICE_CODE_USER_CODE_LENGTH + 1);
        assert_eq!(code.chars().filter(|c| *c == '-').count(), 1);
        assert!(code.contains('-'));
    }

    #[test]
    fn test_generate_user_code_uses_valid_alphabet() {
        let code = generate_user_code();
        let valid_chars: std::collections::HashSet<char> =
            DEVICE_CODE_USER_CODE_ALPHABET.chars().collect();
        for c in code.chars() {
            if c != '-' {
                assert!(
                    valid_chars.contains(&c),
                    "Invalid char '{}' in user code",
                    c
                );
            }
        }
    }

    #[test]
    fn test_generate_user_code_dash_position() {
        let code = generate_user_code();
        assert_eq!(code.chars().nth(4), Some('-'));
    }

    #[test]
    fn test_generate_user_code_is_random_not_timestamp_derived() {
        // Timestamp-derived codes (UUIDv7) collapse to identical values in a same-millisecond
        // loop; the bearer-secret user_code must stay unique under OS randomness.
        let mut seen = std::collections::HashSet::new();
        for _ in 0..1000 {
            assert!(seen.insert(generate_user_code()));
        }
    }
}
