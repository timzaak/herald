use axum::extract::{Extension, Path, State};
use herald_api_base::application::http::common::api_key_utils::API_KEY_CACHE_TTL_SECONDS;
use herald_api_base::application::http::common::auth_utils::AdminIdentity;
use herald_api_base::application::http::server::api_entities::{ApiError, ApiResult};
use herald_api_base::application::http::state::AppState;
use herald_core::domain::authentication::Identity;
use herald_core::infrastructure::client_api_keys::cache::ApiKeyCacheValue;

/// Delete an API Key
///
/// Permanently deletes an API key.
#[utoipa::path(
    delete,
    path = "/api/api-keys/{apiKeyId}",
    tag = "api-keys",
    params(
        ("apiKeyId" = String, Path, description = "API Key ID"),
    ),
    responses(
        (status = 204, description = "API Key deleted"),
        (status = 403, description = "Forbidden", body = herald_api_base::application::http::server::api_entities::ErrorResponse),
        (status = 404, description = "API Key not found", body = herald_api_base::application::http::server::api_entities::ErrorResponse),
        (status = 500, description = "Internal server error", body = herald_api_base::application::http::server::api_entities::ErrorResponse)
    )
)]
pub async fn delete_api_key(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path(api_key_id): Path<String>,
) -> Result<ApiResult<()>, ApiError> {
    let admin = AdminIdentity::require(identity, "api keys")?;
    let realm_id = admin.realm_id().to_string();
    admin
        .require_permission(&state, "api_keys", "manage")
        .await?;

    let api_key = state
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

    state.api_key_repo.delete(&api_key_id).await.map_err(|e| {
        tracing::error!("Failed to delete API key: {e}");
        ApiError::internal("Failed to delete API key")
    })?;

    // The API-key cache is keyed by the key's SHA-256 digest, which the DB
    // record carries. Audit F-12: instead of deleting the entry (a racing
    // validation request could repopulate the pre-delete state after the
    // eviction and resurrect the deleted key for the full TTL), overwrite the
    // entry with a disabled tombstone — a cache hit now fails fast with
    // ApiKeyDisabled, and racing `set_if_absent` writes are rejected. The
    // failure is explicit (audit F-12): a stale enabled cache here means the
    // deleted key keeps authenticating for up to the TTL.
    let mut tombstone = ApiKeyCacheValue::from(&api_key);
    tombstone.enabled = false;
    if let Err(e) = state
        .api_key_cache
        .overwrite(&api_key.api_key_hash, &tombstone, API_KEY_CACHE_TTL_SECONDS)
        .await
    {
        tracing::error!("Failed to write deleted-key tombstone to cache: {e}");
        return Err(ApiError::internal(
            "API key was deleted but its authentication cache could not be invalidated",
        ));
    }

    Ok(ApiResult::no_content())
}
