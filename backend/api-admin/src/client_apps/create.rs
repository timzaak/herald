use axum::{
    Json,
    extract::{Extension, State},
};
use herald_api_base::application::http::valid::Valid;
use herald_core::domain::authentication::Identity;

use crate::client_apps::types::{ClientAppCreateRequest, ClientAppItem};
use herald_api_base::application::http::common::auth_utils::AdminIdentity;
use herald_api_base::application::http::server::api_entities::{ApiError, ApiResult};
use herald_api_base::application::http::state::AppState;
use herald_core::domain::client::ports::ClientService;
use herald_core::domain::client::value_objects::CreateClientAppRequest;

/// Create a new client app
///
/// Creates a new OAuth client application with the specified configuration.
#[utoipa::path(
    post,
    path = "/api/client",
    tag = "client",
        request_body = ClientAppCreateRequest,
    responses(
        (status = 201, description = "ClientApp created", body = ClientAppItem),
        (status = 400, description = "Bad request", body = herald_api_base::application::http::server::api_entities::ErrorResponse),
        (status = 403, description = "Reserved client id (built-in system clients, incl. the built-in MCP client) or insufficient permissions", body = herald_api_base::application::http::server::api_entities::ErrorResponse),
        (status = 409, description = "A client app with this client_id already exists in the realm", body = herald_api_base::application::http::server::api_entities::ErrorResponse),
        (status = 500, description = "Internal server error", body = herald_api_base::application::http::server::api_entities::ErrorResponse)
    )
)]
pub async fn create_client_app(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Valid(Json(payload)): Valid<Json<ClientAppCreateRequest>>,
) -> Result<ApiResult<ClientAppItem>, ApiError> {
    let admin = AdminIdentity::require(identity, "client applications")?;
    let realm_id = admin.realm_id().to_string();
    admin
        .require_permission(&state, "clients", "manage")
        .await?;

    tracing::debug!(
        realm_id = %realm_id,
        user_id = %admin.user_id_string(),
        "Creating client app"
    );

    let service_request = CreateClientAppRequest {
        realm_id: realm_id.clone(),
        client_id: payload.client_id.clone(),
        name: payload.name.clone(),
        description: payload.description.clone(),
        redirect_uris: payload.redirect_uris.clone(),
        allowed_origins: payload.allowed_origins.clone(),
        email_verify_return_url: payload.email_verify_return_url.clone(),
        password_reset_return_url: payload.password_reset_return_url.clone(),
        browser_refresh_absolute_ttl_seconds: payload.browser_refresh_absolute_ttl_seconds,
        enabled: payload.enabled,
        icon_url: payload.icon_url.clone(),
        device_code_grant_enabled: payload.device_code_grant_enabled,
        turnstile_enabled: payload.turnstile_enabled,
        turnstile_site_key: payload.turnstile_site_key.clone(),
        turnstile_secret_key: payload.turnstile_secret_key.clone(),
        phone_policy: payload.phone_policy,
        allow_phone_read: payload.allow_phone_read,
        assignment_required: payload.assignment_required,
        require_mfa: payload.require_mfa,
        login_url: payload.login_url.clone(),
        default_locale: payload.default_locale.clone(),
    };

    let client_service = state.service.client_service();
    let client_app = client_service
        .create_client_app(admin.identity().clone(), service_request)
        .await
        .map_err(|e| match e {
            herald_core::domain::common::entities::app_errors::CoreError::Conflict(msg) => {
                tracing::error!("Client app conflict: {}", msg);
                ApiError::conflict(msg)
            }
            herald_core::domain::common::entities::app_errors::CoreError::BadRequest(msg) => {
                super::map_client_app_bad_request(msg)
            }
            herald_core::domain::common::entities::app_errors::CoreError::Forbidden(msg) => {
                ApiError::forbidden(msg)
            }
            e => {
                tracing::error!("Failed to create client app: {}", e);
                ApiError::internal(format!("Failed to create client app: {e}"))
            }
        })?;

    // Create is the one path that echoes the client_secret back.
    let client_secret = client_app.client_secret.clone();
    let mut response: ClientAppItem = client_app.into();
    response.client_secret = client_secret;

    Ok(ApiResult::created(response))
}
