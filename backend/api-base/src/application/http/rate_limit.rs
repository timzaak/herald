//! Atomic Redis-based rate limiting via Redis Functions (7.0+).

use serde::{Deserialize, Serialize};

use crate::application::http::server::api_entities::ApiError;
use crate::application::http::state::AppState;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct RateLimitConfig {
    pub max_requests: i64,

    pub window_secs: usize,

    /// When false (default), rate limiting is skipped in dev/test.
    pub enforce_in_dev: bool,
}

impl Default for RateLimitConfig {
    fn default() -> Self {
        Self {
            max_requests: 10,
            window_secs: 60,
            enforce_in_dev: false,
        }
    }
}

impl RateLimitConfig {
    pub fn new(max_requests: i64, window_secs: usize) -> Self {
        Self {
            max_requests,
            window_secs,
            enforce_in_dev: false,
        }
    }

    pub fn with_enforce_in_dev(mut self) -> Self {
        self.enforce_in_dev = true;
        self
    }
}

const RATE_LIMIT_FUNCTION_LIBRARY: &str = "herald_rate_limit";

/// INCR+EXPIRE run atomically, so concurrent requests cannot all see count == 1 and compete to set
/// expiration. Loaded once, called repeatedly (Redis Functions, 7.0+).
const RATE_LIMIT_FUNCTION_CODE: &str = "#!lua name=herald_rate_limit\n\
\n\
local function rate_limit_check(keys, args)\n\
    local key = keys[1]\n\
    local limit = tonumber(args[1])\n\
    local window = tonumber(args[2])\n\
\n\
    local current = redis.call('incr', key)\n\
    if current == 1 then\n\
        redis.call('expire', key, window)\n\
    end\n\
\n\
    if current > limit then\n\
        return {0, current}\n\
    else\n\
        return {1, current}\n\
    end\n\
end\n\
\n\
redis.register_function('rate_limit_check', rate_limit_check)\n\
";

/// Load the rate-limit function library at startup; idempotent (REPLACE).
pub async fn init_rate_limit_function(state: &AppState) -> Result<(), ApiError> {
    // Memory mode has no Redis: the Lua library has nothing to load into and
    // the checks run the in-process fixed-window implementation instead.
    let Some(manager) = state.cache.redis_manager() else {
        tracing::info!("Cache backend is memory; skipping rate-limit Redis Function load");
        return Ok(());
    };
    let mut conn = manager
        .get()
        .await
        .map_err(|_| ApiError::internal("Internal server error"))?;

    redis::cmd("FUNCTION")
        .arg("LOAD")
        .arg("REPLACE")
        .arg(RATE_LIMIT_FUNCTION_CODE)
        .query_async::<String>(&mut conn)
        .await
        .map_err(|e| {
            tracing::error!("Failed to load rate limit function library: {e}");
            ApiError::internal("Internal server error")
        })?;

    tracing::info!(
        "Redis Function library '{}' loaded successfully",
        RATE_LIMIT_FUNCTION_LIBRARY
    );

    Ok(())
}

/// Errors when the limit is exceeded. Always enforced in production; skipped in non-production
/// unless `enforce_in_dev` is set.
pub async fn rate_limit(
    state: &AppState,
    key: String,
    config: RateLimitConfig,
) -> Result<(), ApiError> {
    if !herald_core::config::is_production(&state.app_env) && !config.enforce_in_dev {
        return Ok(());
    }

    // The Lua/EVAL surface never leaks past the semantic cache operation.
    let (allowed, current_count) = state
        .cache
        .check_rate_limit(&key, config.max_requests, config.window_secs)
        .await
        .map_err(|e| {
            tracing::error!("Failed to execute rate limit check: {e}");
            ApiError::internal("Internal server error")
        })?;

    if allowed == 0 {
        tracing::warn!(
            "Rate limit exceeded for key '{}': {} requests (limit: {})",
            key,
            current_count,
            config.max_requests
        );
        return Err(ApiError::too_many_requests(format!(
            "Rate limit exceeded: {} requests per {} seconds",
            config.max_requests, config.window_secs
        )));
    }

    tracing::debug!(
        "Rate limit check passed for key '{}': {}/{} requests",
        key,
        current_count,
        config.max_requests
    );

    Ok(())
}

pub async fn rate_limit_hit(
    state: &AppState,
    key: String,
    limit: i64,
    window_secs: usize,
) -> Result<(), ApiError> {
    rate_limit(state, key, RateLimitConfig::new(limit, window_secs)).await
}

/// Enforces limits even in dev/test; primarily for testing.
pub async fn rate_limit_hit_forced(
    state: &AppState,
    key: String,
    limit: i64,
    window_secs: usize,
) -> Result<(), ApiError> {
    rate_limit(
        state,
        key,
        RateLimitConfig::new(limit, window_secs).with_enforce_in_dev(),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use herald_core::infrastructure::redis::{ManagerConfig, RedisConnectionManager};
    use redis::AsyncCommands;
    use tokio::sync::OnceCell;

    static SHARED_MANAGER: OnceCell<Option<RedisConnectionManager>> = OnceCell::const_new();

    async fn get_shared_manager() -> Option<&'static RedisConnectionManager> {
        SHARED_MANAGER
            .get_or_init(|| async {
                let config = ManagerConfig::default();
                RedisConnectionManager::new(config).await.ok()
            })
            .await
            .as_ref()
    }

    /// Load the rate limit function library into Redis for tests.
    async fn load_function_library(
        conn: &mut redis::aio::ConnectionManager,
    ) -> Result<String, redis::RedisError> {
        redis::cmd("FUNCTION")
            .arg("LOAD")
            .arg("REPLACE")
            .arg(RATE_LIMIT_FUNCTION_CODE)
            .query_async::<String>(conn)
            .await
    }

    /// Call the rate_limit_check Redis function directly.
    async fn fcall_rate_limit_check(
        conn: &mut redis::aio::ConnectionManager,
        key: &str,
        limit: i64,
        window_secs: i64,
    ) -> Result<(i64, i64), redis::RedisError> {
        redis::cmd("FCALL")
            .arg("rate_limit_check")
            .arg(1) // num_keys
            .arg(key)
            .arg(limit)
            .arg(window_secs)
            .query_async::<(i64, i64)>(conn)
            .await
    }

    // Redis-dependent tests (skip gracefully if unavailable)

    #[tokio::test]
    async fn test_function_library_load_is_idempotent() {
        let manager = match get_shared_manager().await {
            Some(m) => m,
            None => {
                println!("Redis not available, skipping test");
                return;
            }
        };
        let mut conn = manager.get().await.unwrap();

        let first = load_function_library(&mut conn).await;
        let second = load_function_library(&mut conn).await;

        assert!(first.is_ok(), "First load failed: {first:?}");
        assert!(
            second.is_ok(),
            "Second load (idempotent) failed: {second:?}"
        );
    }

    #[tokio::test]
    async fn test_basic_rate_limiting() {
        let manager = match get_shared_manager().await {
            Some(m) => m,
            None => {
                println!("Redis not available, skipping test");
                return;
            }
        };
        let mut conn = manager.get().await.unwrap();
        load_function_library(&mut conn).await.unwrap();

        let key = format!("test:rl:basic:{}", module_path!());
        let _: () = conn.del(&key).await.unwrap_or(());
        let (allowed, count) = fcall_rate_limit_check(&mut conn, &key, 3, 60)
            .await
            .unwrap();
        assert_eq!(allowed, 1);
        assert_eq!(count, 1);

        let (allowed, count) = fcall_rate_limit_check(&mut conn, &key, 3, 60)
            .await
            .unwrap();
        assert_eq!(allowed, 1);
        assert_eq!(count, 2);

        let (allowed, count) = fcall_rate_limit_check(&mut conn, &key, 3, 60)
            .await
            .unwrap();
        assert_eq!(allowed, 1);
        assert_eq!(count, 3);

        let (allowed, count) = fcall_rate_limit_check(&mut conn, &key, 3, 60)
            .await
            .unwrap();
        assert_eq!(allowed, 0);
        assert_eq!(count, 4);

        let (allowed, count) = fcall_rate_limit_check(&mut conn, &key, 3, 60)
            .await
            .unwrap();
        assert_eq!(allowed, 0);
        assert_eq!(count, 5);
        let _: () = conn.del(&key).await.unwrap();
    }

    #[tokio::test]
    async fn test_different_keys_are_independent() {
        let manager = match get_shared_manager().await {
            Some(m) => m,
            None => {
                println!("Redis not available, skipping test");
                return;
            }
        };
        let mut conn = manager.get().await.unwrap();

        load_function_library(&mut conn).await.unwrap();

        let key_a = format!("test:rl:indep_a:{}", module_path!());
        let key_b = format!("test:rl:indep_b:{}", module_path!());
        let _: () = conn.del(&key_a).await.unwrap_or(());
        let _: () = conn.del(&key_b).await.unwrap_or(());
        let (a1, _) = fcall_rate_limit_check(&mut conn, &key_a, 2, 60)
            .await
            .unwrap();
        assert_eq!(a1, 1);
        let (a2, _) = fcall_rate_limit_check(&mut conn, &key_a, 2, 60)
            .await
            .unwrap();
        assert_eq!(a2, 1);
        let (a3, _) = fcall_rate_limit_check(&mut conn, &key_a, 2, 60)
            .await
            .unwrap();
        assert_eq!(a3, 0); // exceeded

        let (b1, count_b) = fcall_rate_limit_check(&mut conn, &key_b, 2, 60)
            .await
            .unwrap();
        assert_eq!(b1, 1);
        assert_eq!(count_b, 1);
        let _: () = conn.del(&key_a).await.unwrap_or(());
        let _: () = conn.del(&key_b).await.unwrap_or(());
    }

    #[tokio::test]
    async fn test_rate_limit_expire_set_on_first_increment() {
        let manager = match get_shared_manager().await {
            Some(m) => m,
            None => {
                println!("Redis not available, skipping test");
                return;
            }
        };
        let mut conn = manager.get().await.unwrap();

        load_function_library(&mut conn).await.unwrap();

        let key = format!("test:rl:expire:{}", module_path!());
        let _: () = conn.del(&key).await.unwrap_or(());
        let (allowed, _) = fcall_rate_limit_check(&mut conn, &key, 5, 120)
            .await
            .unwrap();
        assert_eq!(allowed, 1);

        let ttl: i64 = redis::cmd("TTL")
            .arg(&key)
            .query_async(&mut conn)
            .await
            .unwrap();
        assert!(
            ttl > 0 && ttl <= 120,
            "TTL should be between 1 and 120, got {ttl}"
        );

        let _: () = conn.del(&key).await.unwrap();
    }
}
