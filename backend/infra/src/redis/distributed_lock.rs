use std::sync::Arc;
use std::time::Duration;

use crate::redis::RedisConnectionManager;
use herald_domain::common::entities::app_errors::CoreError;

const DEFAULT_TTL: Duration = Duration::from_secs(30); // 30 second default lock timeout
const LOCK_RETRY_DELAY: Duration = Duration::from_millis(50); // 50ms between retries

/// SET NX EX acquisition; Lua-script atomic release.
pub struct DistributedLock {
    redis: Arc<RedisConnectionManager>,
}

impl DistributedLock {
    pub fn new(redis: Arc<RedisConnectionManager>) -> Self {
        Self { redis }
    }

    async fn get_conn(&self) -> Result<redis::aio::ConnectionManager, CoreError> {
        self.redis
            .get()
            .await
            .map_err(|e| CoreError::DatabaseError(format!("Failed to get Redis connection: {}", e)))
    }

    /// `None` when the lock is already held.
    pub async fn try_acquire(
        &self,
        key: &str,
        ttl: Option<Duration>,
    ) -> Result<Option<LockGuard>, CoreError> {
        let lock_ttl = ttl.unwrap_or(DEFAULT_TTL);
        let lock_value = uuid::Uuid::now_v7().to_string(); // Unique value for this lock attempt

        let mut conn = self.get_conn().await?;

        let acquired: bool = redis::cmd("SET")
            .arg(key)
            .arg(&lock_value)
            .arg("NX")
            .arg("EX")
            .arg(lock_ttl.as_secs())
            .query_async(&mut conn)
            .await
            .map_err(|e| CoreError::DatabaseError(format!("Failed to acquire lock: {}", e)))?;

        if acquired {
            tracing::debug!(key = %key, ttl_secs = lock_ttl.as_secs(), "Distributed lock acquired");
            Ok(Some(LockGuard::new(
                Arc::clone(&self.redis),
                key.to_string(),
                lock_value,
            )))
        } else {
            tracing::debug!(key = %key, "Distributed lock already held");
            Ok(None)
        }
    }

    pub async fn acquire_with_retry(
        &self,
        key: &str,
        ttl: Option<Duration>,
        max_retries: usize,
        retry_delay: Option<Duration>,
    ) -> Result<LockGuard, CoreError> {
        let delay = retry_delay.unwrap_or(LOCK_RETRY_DELAY);

        for attempt in 1..=max_retries {
            match self.try_acquire(key, ttl).await? {
                Some(guard) => {
                    if attempt > 1 {
                        tracing::info!(
                            key = %key,
                            attempt,
                            "Distributed lock acquired after retries"
                        );
                    }
                    return Ok(guard);
                }
                None => {
                    if attempt == max_retries {
                        tracing::warn!(
                            key = %key,
                            max_retries,
                            "Failed to acquire distributed lock after retries"
                        );
                        return Err(CoreError::Conflict(format!(
                            "Failed to acquire lock for key '{}' after {} attempts",
                            key, max_retries
                        )));
                    }

                    tracing::debug!(
                        key = %key,
                        attempt,
                        "Lock acquisition failed, retrying..."
                    );

                    tokio::time::sleep(delay).await;
                }
            }
        }

        Err(CoreError::Conflict(format!(
            "Failed to acquire lock for key '{}'",
            key
        )))
    }
}

/// Lua check-and-release prevents releasing someone else's lock.
pub struct LockGuard {
    redis: Arc<RedisConnectionManager>,
    key: String,
    value: String,
}

impl LockGuard {
    fn new(redis: Arc<RedisConnectionManager>, key: String, value: String) -> Self {
        Self { redis, key, value }
    }

    pub async fn release(&mut self) -> Result<bool, CoreError> {
        let mut conn = self.redis.get().await.map_err(|e| {
            CoreError::DatabaseError(format!("Failed to get Redis connection: {}", e))
        })?;

        let lua_script = r#"
            if redis.call("GET", KEYS[1]) == ARGV[1] then
                return redis.call("DEL", KEYS[1])
            else
                return 0
            end
        "#;

        let released: u32 = redis::cmd("EVAL")
            .arg(lua_script)
            .arg(1) // Number of keys
            .arg(&self.key)
            .arg(&self.value)
            .query_async(&mut conn)
            .await
            .map_err(|e| CoreError::DatabaseError(format!("Failed to release lock: {}", e)))?;

        if released > 0 {
            tracing::debug!(key = %self.key, "Distributed lock released");
            Ok(true)
        } else {
            tracing::debug!(key = %self.key, "Lock already released or held by another process");
            Ok(false)
        }
    }
}

impl Drop for LockGuard {
    fn drop(&mut self) {
        // Best-effort: on failure the TTL expires the lock naturally.
        let redis = Arc::clone(&self.redis);
        let key = self.key.clone();
        let value = self.value.clone();

        tokio::spawn(async move {
            if let Ok(mut conn) = redis.get().await {
                let lua_script = r#"
                    if redis.call("GET", KEYS[1]) == ARGV[1] then
                        return redis.call("DEL", KEYS[1])
                    else
                        return 0
                    end
                "#;

                if let Err(e) = redis::cmd("EVAL")
                    .arg(lua_script)
                    .arg(1)
                    .arg(&key)
                    .arg(&value)
                    .query_async::<()>(&mut conn)
                    .await
                {
                    tracing::warn!(
                        key = %key,
                        error = %e,
                        "Failed to release lock in Drop, will expire naturally"
                    );
                }
            } else {
                tracing::warn!(
                    key = %key,
                    "Failed to get Redis connection in Drop, lock will expire naturally"
                );
            }
        });
    }
}
