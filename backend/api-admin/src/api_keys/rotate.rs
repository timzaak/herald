use axum::extract::{Extension, Path, State};
use herald_api_base::application::http::common::api_key_utils::API_KEY_CACHE_TTL_SECONDS;
use herald_api_base::application::http::common::auth_utils::AdminIdentity;
use herald_api_base::application::http::server::api_entities::{ApiError, ApiResult};
use herald_api_base::application::http::state::AppState;
use herald_core::domain::authentication::Identity;
use herald_core::domain::client_api_keys::services::ClientApiKeyService;
use herald_core::infrastructure::client_api_keys::cache::ApiKeyCacheValue;

use crate::api_keys::client_app_info::client_app_name_and_enabled;
use crate::api_keys::types::RotateApiKeyResponse;

/// Rotate an API Key
///
/// Generates a new key for the API key, replacing the old hash.
/// The old key is immediately invalidated. Returns the new plaintext key (shown once).
#[utoipa::path(
    post,
    path = "/api/api-keys/{apiKeyId}/rotate",
    tag = "api-keys",
    params(
        ("apiKeyId" = String, Path, description = "API Key ID"),
    ),
    responses(
        (status = 200, description = "API Key rotated", body = RotateApiKeyResponse),
        (status = 403, description = "Forbidden", body = herald_api_base::application::http::server::api_entities::ErrorResponse),
        (status = 404, description = "API Key not found", body = herald_api_base::application::http::server::api_entities::ErrorResponse),
        (status = 500, description = "Internal server error", body = herald_api_base::application::http::server::api_entities::ErrorResponse)
    )
)]
pub async fn rotate_api_key(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path(api_key_id): Path<String>,
) -> Result<ApiResult<RotateApiKeyResponse>, ApiError> {
    let admin = AdminIdentity::require(identity, "api keys")?;
    let realm_id = admin.realm_id().to_string();
    admin
        .require_permission(&state, "api_keys", "manage")
        .await?;

    let mut api_key = state
        .api_key_repo
        .find_by_id(&api_key_id)
        .await
        .map_err(|e| {
            tracing::error!("Failed to find API key: {e}");
            ApiError::internal("Failed to find API key")
        })?
        .ok_or_else(|| ApiError::not_found("API key not found"))?;

    if api_key.realm_id != realm_id {
        return Err(ApiError::not_found("API key not found"));
    }

    // Generate new key and hash
    let old_hash = api_key.api_key_hash.clone();
    if let Err(e) = state.api_key_cache.delete(&old_hash).await {
        tracing::warn!("Failed to pre-evict rotating API key from cache: {e}");
    }
    let plaintext_key = ClientApiKeyService::generate_api_key();
    let new_hash = ClientApiKeyService::hash_api_key(&plaintext_key);
    api_key.api_key_hash = new_hash;

    let saved = state.api_key_repo.update(&api_key).await.map_err(|e| {
        tracing::error!("Failed to rotate API key: {e}");
        ApiError::internal("Failed to rotate API key")
    })?;

    // Delete after the database update so a request racing the rotation
    // cannot repopulate the old digest after an early eviction. Audit F-12:
    // instead of deleting (a racing validation request could repopulate the
    // old enabled state after the eviction), overwrite with a disabled
    // tombstone so racing `set_if_absent` writes are rejected and a cache
    // hit fails fast with ApiKeyDisabled.
    let mut old_hash_tombstone = ApiKeyCacheValue::from(&saved);
    old_hash_tombstone.api_key_hash = old_hash.clone();
    old_hash_tombstone.enabled = false;
    if let Err(e) = state
        .api_key_cache
        .overwrite(&old_hash, &old_hash_tombstone, API_KEY_CACHE_TTL_SECONDS)
        .await
    {
        tracing::error!("Failed to write rotated-key tombstone to cache: {e}");
        // The new plaintext credential must still be returned exactly once;
        // turning this into a 500 would strand the caller with an unknown new
        // key. Authentication itself fails closed while Redis is unavailable.
    }

    let (client_app_name, client_app_enabled) =
        client_app_name_and_enabled(&state, saved.client_app_id).await?;

    let response = RotateApiKeyResponse {
        client_app_name,
        // Legacy unbound keys skip the app gate on auth, so they report as
        // not blocked rather than as a disabled-app warning.
        client_app_enabled: client_app_enabled.unwrap_or(true),
        id: saved.id,
        name: saved.name,
        key: plaintext_key,
        realm_id: saved.realm_id,
        client_app_id: saved.client_app_id,
        enabled: saved.enabled,
        expires_at: saved.expires_at.map(|dt| dt.to_rfc3339()),
        created_at: saved.created_at.to_rfc3339(),
        role_binding_error: None,
    };

    Ok(ApiResult::ok(response))
}
