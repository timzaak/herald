// Shared TOTP one-time-code replay tracking.
//
// The `totp:last_code:{user}` Redis record implements the one-time TOTP
// contract ACROSS ceremonies: a code consumed at login is rejected at
// re-authentication and vice versa, so the key format, value format
// (`"{code}:{epoch}"`) and TTL below are the single definition every
// ceremony must use.
//
// Consumption is a single atomic check-and-set (the Lua script below), in the
// spirit of the `reauth_consume` FCALL: the replay decision and the record
// write happen in one Redis call, so two concurrent submissions of one
// still-valid code cannot both be accepted.

use herald_api_base::application::http::server::api_entities::ApiError;
use herald_core::domain::security_constants::TOTP_REPLAY_WINDOW_SECONDS;
use herald_core::infrastructure::cache::CacheBackend;

pub(crate) fn last_code_key(user_id: &impl std::fmt::Display) -> String {
    format!("totp:last_code:{user_id}")
}

/// Load the last consumed code record (`"{code}:{epoch}"`), if any.
pub(crate) async fn load_last_code(
    cache: &CacheBackend,
    user_id: &impl std::fmt::Display,
) -> Result<Option<String>, ApiError> {
    let key = last_code_key(user_id);
    cache.get(&key).await.map_err(|e| {
        tracing::error!("Failed to get last TOTP code from the cache backend: {}", e);
        ApiError::internal("Redis operation error".to_string())
    })
}

/// Outcome of atomically consuming a TOTP code.
pub(crate) enum CodeConsume {
    /// This call recorded the code as consumed.
    Consumed,
    /// The exact code is already recorded within the replay window — a
    /// sequential or concurrent replay that must be rejected.
    Replay,
}

/// Atomically record `code` as consumed for the user.
///
/// The replay check and the record write are one Redis script invocation, so
/// the acceptance decision cannot interleave: of two racing submissions of the
/// same code, exactly one sees the empty (or different-code) record and wins.
pub(crate) async fn consume_last_code(
    cache: &CacheBackend,
    user_id: &impl std::fmt::Display,
    code: &str,
) -> Result<CodeConsume, ApiError> {
    let key = last_code_key(user_id);
    let consumed = cache
        .consume_replay_guard(&key, code, TOTP_REPLAY_WINDOW_SECONDS)
        .await
        .map_err(|e| {
            tracing::error!("Failed to consume TOTP code in the cache backend: {}", e);
            ApiError::internal("Redis operation error".to_string())
        })?;
    if consumed {
        Ok(CodeConsume::Consumed)
    } else {
        Ok(CodeConsume::Replay)
    }
}
