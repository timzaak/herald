// Device verify endpoint (user enters user_code on verification page)
//
// The user visits the verification page, enters their user_code, and this
// endpoint validates the code, marks the device state as "verified", and
// returns the client app name/icon for the confirmation page.

use axum::{
    Extension, Json,
    extract::{Path, State},
};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use herald_api_base::application::http::rate_limit::rate_limit_hit;
use herald_api_base::application::http::server::api_entities::ApiError;
use herald_api_base::application::http::state::AppState;
use herald_core::domain::authentication::Identity;
use herald_core::domain::security_constants::DEVICE_CODE_USER_CODE_ALPHABET;

#[derive(Debug, Serialize, ToSchema)]
pub struct DeviceVerifyErrorResponse {
    pub error: String,
    pub error_description: String,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct DeviceVerifyRequest {
    pub user_code: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct DeviceVerifyResponse {
    pub client_app_name: String,
    pub client_app_icon_url: Option<String>,
}

/// Validate user_code format: XXXX-XXXX using BCDFGHJKMNPQRSTVWXYZ alphabet.
fn validate_user_code(code: &str) -> Result<(), ApiError> {
    // Format: 4 chars, dash, 4 chars = 9 total
    if code.len() != 9 {
        return Err(ApiError::bad_request_json(DeviceVerifyErrorResponse {
            error: "invalid_request".to_string(),
            error_description: "user_code must be in XXXX-XXXX format".to_string(),
        }));
    }

    let bytes = code.as_bytes();
    if bytes.get(4) != Some(&b'-') {
        return Err(ApiError::bad_request_json(DeviceVerifyErrorResponse {
            error: "invalid_request".to_string(),
            error_description: "user_code must be in XXXX-XXXX format".to_string(),
        }));
    }

    let valid_chars: std::collections::HashSet<u8> =
        DEVICE_CODE_USER_CODE_ALPHABET.bytes().collect();
    for (i, &b) in bytes.iter().enumerate() {
        if i == 4 {
            continue;
        }
        if !valid_chars.contains(&b) {
            return Err(ApiError::bad_request_json(DeviceVerifyErrorResponse {
                error: "invalid_request".to_string(),
                error_description: format!(
                    "user_code contains invalid character '{}' at position {}",
                    b as char, i
                ),
            }));
        }
    }

    Ok(())
}

/// Verify the user code shown on the requesting device
#[utoipa::path(
    post,
    path = "/api/device/{realmId}/verify",
    tag = "device",
    params(
        ("realmId" = String, Path, description = "Realm ID"),
    ),
    request_body = DeviceVerifyRequest,
    responses(
        (status = 200, description = "Device code verified", body = DeviceVerifyResponse),
        (status = 400, description = "Invalid request", body = DeviceVerifyErrorResponse),
        (status = 404, description = "Not found", body = DeviceVerifyErrorResponse),
        (status = 409, description = "Conflict", body = DeviceVerifyErrorResponse),
    )
)]
pub async fn device_verify(
    Path(realm_id): Path<String>,
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Json(payload): Json<DeviceVerifyRequest>,
) -> Result<Json<DeviceVerifyResponse>, ApiError> {
    if identity.realm_id() != realm_id {
        return Err(ApiError::forbidden(
            "Access denied: cannot verify device code for a different realm",
        ));
    }

    // Brute-force protection: guessing a live user_code binds the guesser to
    // the device grant (the code becomes verified as this user), so attempts
    // must be throttled per authenticated user.
    rate_limit_hit(
        &state,
        format!("rl:device-verify:user:{}", identity.user_id()),
        20,
        300,
    )
    .await?;

    let user_code = payload.user_code.to_uppercase();

    // Validate user_code format
    validate_user_code(&user_code)?;

    // Lookup device_code from user_code index (immutable for the code's
    // lifetime, so reading it outside the function cannot race).
    let user_code_key = format!("deviceUserCode:{}", user_code);
    let device_code: Option<String> = state.cache.get(&user_code_key).await.map_err(|e| {
        tracing::error!(error = %e, "GET failed: user code lookup");
        ApiError::internal("Internal server error")
    })?;

    let Some(device_code) = device_code else {
        return Err(ApiError::with_json(
            axum::http::StatusCode::NOT_FOUND,
            DeviceVerifyErrorResponse {
                error: "not_found".to_string(),
                error_description: "Device code not found or expired".to_string(),
            },
        ));
    };

    // Atomic pending -> verified transition (device-code PRD: state
    // transitions are irreversible; a different user verifying an already
    // verified code gets already_used). One FCALL closes the GET -> decide
    // -> SET race between concurrent verifies of the same pending code.
    let device_key = format!("device:{}", device_code);
    let parsed = crate::device_functions::device_verify_transition(
        &state.cache,
        &device_key,
        &realm_id,
        &identity.user_id(),
    )
    .await?;

    let client_id = if parsed.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) {
        parsed
            .get("client_id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    } else {
        let error = parsed
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("not_found");
        return Err(match error {
            "already_confirmed" => ApiError::conflict_json(DeviceVerifyErrorResponse {
                error: "already_confirmed".to_string(),
                error_description: "Device code has already been confirmed or denied".to_string(),
            }),
            "already_used" => ApiError::conflict_json(DeviceVerifyErrorResponse {
                error: "already_used".to_string(),
                error_description: "Device code has already been used by another user".to_string(),
            }),
            "realm_mismatch" => ApiError::bad_request_json(DeviceVerifyErrorResponse {
                error: "invalid_request".to_string(),
                error_description: "Realm mismatch".to_string(),
            }),
            _ => ApiError::with_json(
                axum::http::StatusCode::NOT_FOUND,
                DeviceVerifyErrorResponse {
                    error: "not_found".to_string(),
                    error_description: "Device code not found or expired".to_string(),
                },
            ),
        });
    };

    // Query client app for name and icon_url
    let client_row = sqlx::query_as::<_, (String, Option<String>)>(
        "SELECT name, icon_url FROM client_app WHERE realm_id = $1 AND client_id = $2",
    )
    .bind(&realm_id)
    .bind(&client_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|e| {
        tracing::error!(
            realm_id = %realm_id,
            client_id = %client_id,
            error = %e,
            "Database query failed: client_app lookup"
        );
        ApiError::internal("Database query failed")
    })?;

    let Some((client_app_name, client_app_icon_url)) = client_row else {
        return Err(ApiError::with_json(
            axum::http::StatusCode::NOT_FOUND,
            DeviceVerifyErrorResponse {
                error: "not_found".to_string(),
                error_description: "Client app not found".to_string(),
            },
        ));
    };

    Ok(Json(DeviceVerifyResponse {
        client_app_name,
        client_app_icon_url,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_validate_user_code_valid() {
        assert!(validate_user_code("BCDF-BDFG").is_ok());
    }

    #[test]
    fn test_validate_user_code_too_short() {
        let result = validate_user_code("BCD-BDF");
        assert!(result.is_err());
    }

    #[test]
    fn test_validate_user_code_no_dash() {
        let result = validate_user_code("BCDFBCDF");
        assert!(result.is_err());
    }

    #[test]
    fn test_validate_user_code_invalid_char() {
        let result = validate_user_code("ABCD-EFGH");
        assert!(result.is_err());
    }

    #[test]
    fn test_validate_user_code_lowercase() {
        let result = validate_user_code("bcdf-bcgh");
        assert!(result.is_err());
    }

    #[test]
    fn test_validate_user_code_dash_at_wrong_position() {
        let result = validate_user_code("BCD-FBCD");
        assert!(result.is_err());
    }

    #[test]
    fn test_validate_user_code_all_valid_chars() {
        // Every character from the alphabet should work
        for c in DEVICE_CODE_USER_CODE_ALPHABET.chars() {
            let code = format!(
                "{cccc}-{cccc}",
                cccc = std::iter::repeat_n(c, 4).collect::<String>()
            );
            assert!(validate_user_code(&code).is_ok(), "Failed for char: {}", c);
        }
    }
}
