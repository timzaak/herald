// `totp:fail_count:{user}` is the brute-force lockout contract shared ACROSS ceremonies —
// login verify_totp.rs and reauth step-up police the same per-user record, so step-up
// cannot bypass login lockout. Failure policy: verify_totp fails closed (500), reauth logs on.

use herald_api_base::application::http::server::api_entities::ApiError;
use herald_core::domain::security_constants::{TOTP_LOCKOUT_SECONDS, TOTP_MAX_FAILURES};
use herald_core::infrastructure::cache::CacheBackend;

pub(crate) fn fail_count_key(user_id: &impl std::fmt::Display) -> String {
    format!("totp:fail_count:{user_id}")
}

pub(crate) async fn totp_lockout_active(
    cache: &CacheBackend,
    user_id: &impl std::fmt::Display,
) -> Result<bool, ApiError> {
    let key = fail_count_key(user_id);
    let fail_count: Option<i64> = cache
        .get(&key)
        .await
        .map_err(|e| {
            tracing::error!("Failed to get fail count from the cache backend: {}", e);
            ApiError::internal("Redis operation error".to_string())
        })?
        .and_then(|v| v.parse().ok());
    Ok(fail_count.is_some_and(|count| count >= TOTP_MAX_FAILURES))
}

pub(crate) async fn record_totp_failure(
    cache: &CacheBackend,
    user_id: &impl std::fmt::Display,
) -> Result<(), ApiError> {
    let key = fail_count_key(user_id);
    let failure_count = cache.incr(&key, 1).await.map_err(|e| {
        tracing::error!("Failed to increment fail count: {}", e);
        ApiError::internal("Redis operation error".to_string())
    })?;
    if failure_count == 1 || failure_count == TOTP_MAX_FAILURES {
        cache
            .expire(&key, TOTP_LOCKOUT_SECONDS)
            .await
            .map_err(|e| {
                tracing::error!("Failed to set expiry on fail count: {}", e);
                ApiError::internal("Redis operation error".to_string())
            })?;
    }
    Ok(())
}

pub(crate) async fn clear_totp_failures(
    cache: &CacheBackend,
    user_id: &impl std::fmt::Display,
) -> Result<(), ApiError> {
    let key = fail_count_key(user_id);
    cache.del(&key).await.map_err(|e| {
        tracing::error!("Failed to delete fail count: {}", e);
        ApiError::internal("Redis operation error".to_string())
    })
}
