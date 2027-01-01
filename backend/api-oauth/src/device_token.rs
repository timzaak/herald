use axum::{
    Form, Json,
    extract::{Path, State},
};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::helper::{audit_oauth_login_failure, audit_oauth_login_success};
use herald_api_base::application::http::server::api_entities::ApiError;
use herald_api_base::application::http::state::AppState;
use herald_core::domain::authentication::{AuthMethod, BrowserTokenService};
use herald_core::domain::client::ports::ClientService;
use herald_core::domain::user::ports::UserRepository;

#[derive(Debug, Deserialize, ToSchema)]
pub struct DeviceTokenRequest {
    pub grant_type: String,
    pub device_code: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct DeviceTokenResponse {
    pub access_token: String,
    /// Present so CLI consumers can rotate; the access token alone cannot be refreshed.
    pub refresh_token: String,
    pub token_type: String,
    pub expires_in: u64,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct DeviceTokenErrorResponse {
    pub error: String,
    pub error_description: String,
}

/// Poll for device-grant tokens until the user approves the request
#[utoipa::path(
    post,
    path = "/api/device/{realmId}/token",
    tag = "device",
    params(
        ("realmId" = String, Path, description = "Realm ID"),
    ),
    request_body(content = DeviceTokenRequest, content_type = "application/x-www-form-urlencoded"),
    responses(
        (status = 200, description = "Access token issued", body = DeviceTokenResponse),
        (status = 400, description = "Bad request / pending / slow_down / expired", body = DeviceTokenErrorResponse),
        (status = 403, description = "Access denied", body = DeviceTokenErrorResponse),
    )
)]
pub async fn device_token(
    Path(realm_id): Path<String>,
    State(state): State<AppState>,
    Form(payload): Form<DeviceTokenRequest>,
) -> Result<Json<DeviceTokenResponse>, ApiError> {
    if payload.grant_type != "urn:ietf:params:oauth:grant-type:device_code" {
        return Err(ApiError::bad_request_json(DeviceTokenErrorResponse {
            error: "invalid_request".to_string(),
            error_description: "grant_type must be 'urn:ietf:params:oauth:grant-type:device_code'"
                .to_string(),
        }));
    }

    if payload.device_code.is_empty() {
        return Err(ApiError::bad_request_json(DeviceTokenErrorResponse {
            error: "invalid_request".to_string(),
            error_description: "device_code is required".to_string(),
        }));
    }

    let now = chrono::Utc::now().timestamp();
    let key = format!("device:{}", payload.device_code);

    let parsed =
        crate::device_functions::device_token_poll(&state.cache, &key, now, &realm_id).await?;

    let ok = parsed.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);

    if ok {
        // Issue a REAL browser-token family (PRD §2.3/§8.1: reuse the Session Token mechanism)
        // so the CLI's Bearer token is accepted by the standard middleware — a self-signed JWT is not.
        let user_id: uuid::Uuid = parsed
            .get("user_id")
            .and_then(|v| v.as_str())
            .and_then(|s| uuid::Uuid::parse_str(s).ok())
            .ok_or_else(|| {
                ApiError::internal("Device state carries an invalid user id".to_string())
            })?;
        let client_id = parsed
            .get("client_id")
            .and_then(|v| v.as_str())
            .unwrap_or("");

        let user = state
            .user_repository
            .get_user_by_id(user_id)
            .await
            .map_err(|e| {
                tracing::error!(error = %e, %user_id, "Device token user lookup failed");
                ApiError::bad_request("device code user is invalid")
            })?;
        if user.realm_id != realm_id {
            audit_oauth_login_failure(
                &state,
                &realm_id,
                &user.id.to_string(),
                "oauth.device",
                "realm_mismatch",
                None,
                None,
            )
            .await;
            return Err(ApiError::bad_request_json(DeviceTokenErrorResponse {
                error: "invalid_request".to_string(),
                error_description: "Realm mismatch".to_string(),
            }));
        }

        // Consent gate, defense in depth (PRD §4.1): the confirm endpoint already refuses
        // stale-consent users, but the issuance point must never mint a full family either
        // (e.g. an agreement published in the confirm→poll window). Fail closed: 403, restart.
        if herald_api_auth::consent_gate::evaluate_login_consent_gate(
            &state, &user, &realm_id, None, None, None,
        )
        .await
        .is_some()
        {
            audit_oauth_login_failure(
                &state,
                &realm_id,
                &user.id.to_string(),
                "oauth.device",
                "consent_required",
                None,
                None,
            )
            .await;
            return Err(ApiError::with_json(
                axum::http::StatusCode::FORBIDDEN,
                DeviceTokenErrorResponse {
                    error: "consent_required".to_string(),
                    error_description:
                        "The user must accept the current agreements before this device can be authorized"
                            .to_string(),
                },
            ));
        }

        let client_app = state
            .service
            .client_service()
            .get_client_app_by_client_id(&realm_id, client_id)
            .await
            .map_err(|e| {
                tracing::error!(error = %e, %client_id, "Device token client lookup failed");
                ApiError::bad_request("device code client is invalid")
            })?;

        if !client_app.enabled || !client_app.device_code_grant_enabled {
            return Err(ApiError::with_json(
                axum::http::StatusCode::FORBIDDEN,
                DeviceTokenErrorResponse {
                    error: "access_denied".to_string(),
                    error_description:
                        "Client application is disabled or device authorization is not enabled"
                            .to_string(),
                },
            ));
        }

        let strong = parsed
            .get("mfa_verified")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        herald_api_auth::eic_access_gate::enforce_issuance(
            &state,
            &realm_id,
            user.id,
            &client_app,
            strong,
        )
        .await?;
        let effective_auth_method = parsed
            .get("auth_method")
            .and_then(|v| v.as_str())
            .map(AuthMethod::from_str_or_unknown)
            .unwrap_or(AuthMethod::DeviceCode);

        // Defense-in-depth policy recheck at poll time (guards against TOCTOU tightening).
        if !herald_api_base::application::http::auth::util::client_allows_session_auth_method(
            &state,
            &realm_id,
            client_app.phone_policy,
            effective_auth_method,
        )
        .await?
        {
            return Err(ApiError::with_json(
                axum::http::StatusCode::FORBIDDEN,
                DeviceTokenErrorResponse {
                    error: "access_denied".to_string(),
                    error_description: "Phone login is disabled for this client application"
                        .to_string(),
                },
            ));
        }

        let token_service = &state.browser_token_service;
        let tokens = if client_app.is_first_party {
            // Device-grant polling is not a direct login ceremony on this client; leave
            // `auth_ceremony_at` unset so it cannot bypass the fresh-session placeholder bind gate.
            token_service
                .create_first_party_token_family_with_ceremony_at(
                    &user,
                    &client_app,
                    None,
                    None,
                    effective_auth_method,
                    None,
                )
                .await
                .map_err(|e| {
                    tracing::error!(error = %e, "Device token family creation failed");
                    ApiError::internal("Internal server error")
                })?
        } else {
            token_service
                .create_token_family_with_auth_method(
                    &user,
                    &client_app,
                    None,
                    None,
                    effective_auth_method,
                )
                .await
                .map_err(|e| {
                    tracing::error!(error = %e, "Device token family creation failed");
                    ApiError::internal("Internal server error")
                })?
        };

        if strong {
            let access = token_service
                .lookup_access_token(&tokens.access_token)
                .await?
                .ok_or_else(|| ApiError::unauthorized("Session expired"))?;
            token_service.inherit_family_mfa(access.family_id).await?;
        }
        audit_oauth_login_success(
            &state,
            &realm_id,
            &user,
            "oauth.device",
            Some(client_id),
            None,
            None,
        )
        .await;

        Ok(Json(DeviceTokenResponse {
            access_token: tokens.access_token,
            refresh_token: tokens.refresh_token,
            token_type: tokens.token_type,
            expires_in: tokens.expires_in,
        }))
    } else {
        let error = parsed
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("invalid_request");
        let (status, description) = match error {
            "authorization_pending" => (
                axum::http::StatusCode::BAD_REQUEST,
                "The authorization request is still pending",
            ),
            "slow_down" => (
                axum::http::StatusCode::BAD_REQUEST,
                "Polling too fast; increase interval by 5 seconds",
            ),
            "expired_token" => (
                axum::http::StatusCode::BAD_REQUEST,
                "The device code has expired",
            ),
            "access_denied" => (
                axum::http::StatusCode::FORBIDDEN,
                "The user denied the authorization request",
            ),
            _ => (axum::http::StatusCode::BAD_REQUEST, "Invalid request"),
        };

        Err(ApiError::with_json(
            status,
            DeviceTokenErrorResponse {
                error: error.to_string(),
                error_description: description.to_string(),
            },
        ))
    }
}

#[cfg(test)]
mod tests {
    // The handlers extract `Form(...)`, so the wire contract is form-encoded only — a
    // JSON-rendered requestBody makes OpenAPI-generated clients submit JSON and get rejected.
    #[test]
    fn openapi_device_request_bodies_declare_form_urlencoded() {
        use utoipa::OpenApi as _;
        let doc = crate::ApiDoc::openapi();
        for path in [
            "/api/device/{realmId}/authorize",
            "/api/device/{realmId}/token",
        ] {
            let item = doc
                .paths
                .paths
                .get(path)
                .unwrap_or_else(|| panic!("{path} must be registered in ApiDoc"));
            let post = item
                .post
                .as_ref()
                .unwrap_or_else(|| panic!("{path} must have a POST operation"));
            let request_body = post
                .request_body
                .as_ref()
                .unwrap_or_else(|| panic!("{path} must declare a request body"));
            let content = match request_body {
                utoipa::openapi::RefOr::T(body) => &body.content,
                utoipa::openapi::RefOr::Ref(_) => panic!("{path} requestBody must be inline"),
            };
            assert!(
                content.contains_key("application/x-www-form-urlencoded"),
                "{path} requestBody must declare application/x-www-form-urlencoded; declared: {:?}",
                content.keys().collect::<Vec<_>>()
            );
        }
    }
}
