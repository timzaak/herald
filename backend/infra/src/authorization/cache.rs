//
// Generic get/set cache over the [`CacheBackend`] abstraction: Redis-backed
// by default, moka-backed in memory mode.
//

use serde::{Deserialize, Serialize};

use crate::cache::CacheBackend;

/// Cache for permission checking system
#[derive(Debug)]
pub struct PermissionCache {
    cache: CacheBackend,
}

impl PermissionCache {
    /// Create a new cache instance
    ///
    /// # Arguments
    /// * `cache` — cache backend (Redis or in-process memory)
    pub fn new(cache: CacheBackend) -> Self {
        Self { cache }
    }

    /// Get a cached value
    ///
    /// # Type Parameters
    /// * `T` - Type to deserialize into (must implement Deserialize)
    ///
    /// # Returns
    /// * `Ok(Some(T))` if value exists in cache
    /// * `Ok(None)` if key doesn't exist or the backend is unavailable
    /// * `Err(CoreError)` if deserialization fails
    pub async fn get<T>(
        &self,
        key: &str,
    ) -> Result<Option<T>, herald_domain::common::entities::app_errors::CoreError>
    where
        T: for<'de> Deserialize<'de>,
    {
        let value = match self.cache.get(key).await {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!(error = %e, key = %key, "Cache unavailable, returning cache miss");
                return Ok(None);
            }
        };

        match value {
            Some(v) => {
                let decoded = serde_json::from_str(&v).map_err(|e| {
                    tracing::error!(error = %e, key = %key, "Failed to deserialize cached value");
                    herald_domain::common::entities::app_errors::CoreError::InternalServerError(
                        format!("Deserialization error: {}", e),
                    )
                })?;
                Ok(Some(decoded))
            }
            None => Ok(None),
        }
    }

    /// Set a cached value with TTL
    ///
    /// # Type Parameters
    /// * `T` - Type to serialize (must implement Serialize)
    ///
    /// # Arguments
    /// * `key` - Cache key
    /// * `value` - Value to cache
    /// * `ttl` - Time to live in seconds
    pub async fn set<T>(
        &self,
        key: &str,
        value: &T,
        ttl: u64,
    ) -> Result<(), herald_domain::common::entities::app_errors::CoreError>
    where
        T: Serialize,
    {
        let serialized = serde_json::to_string(value).map_err(|e| {
            tracing::error!(error = %e, key = %key, "Failed to serialize value");
            herald_domain::common::entities::app_errors::CoreError::InternalServerError(format!(
                "Serialization error: {}",
                e
            ))
        })?;

        // Skip the write (with a warning) when the backend fails so
        // operations continue without cache.
        if let Err(e) = self.cache.set_ex(key, serialized.into_bytes(), ttl).await {
            tracing::warn!(error = %e, key = %key, "Failed to set value in cache, continuing without cache");
        }
        Ok(())
    }

    /// Delete a cached value
    ///
    /// # Arguments
    /// * `key` - Cache key to delete
    pub async fn delete(
        &self,
        key: &str,
    ) -> Result<(), herald_domain::common::entities::app_errors::CoreError> {
        if let Err(e) = self.cache.del(key).await {
            tracing::warn!(error = %e, key = %key, "Failed to delete value from cache, continuing");
        }
        Ok(())
    }

    /// Find keys matching a pattern.
    pub async fn find_keys(
        &self,
        pattern: &str,
    ) -> Result<Vec<String>, herald_domain::common::entities::app_errors::CoreError> {
        match self.cache.scan_keys(pattern).await {
            Ok(keys) => Ok(keys),
            Err(e) => {
                tracing::warn!(error = %e, pattern = %pattern, "Cache unavailable, skipping find_keys");
                Ok(Vec::new())
            }
        }
    }

    pub async fn delete_keys(
        &self,
        keys: &[String],
    ) -> Result<(), herald_domain::common::entities::app_errors::CoreError> {
        if keys.is_empty() {
            return Ok(());
        }

        if let Err(e) = self.cache.delete_keys(keys).await {
            tracing::warn!(error = %e, count = keys.len(), "Failed to delete keys, continuing");
        }

        Ok(())
    }

    /// Delete multiple keys matching a pattern.
    ///
    /// # Arguments
    /// * `pattern` - Key pattern (e.g., "user_roles:realm1:*")
    pub async fn delete_pattern(
        &self,
        pattern: &str,
    ) -> Result<(), herald_domain::common::entities::app_errors::CoreError> {
        let keys = self.find_keys(pattern).await?;

        if keys.is_empty() {
            tracing::debug!(pattern = %pattern, "No keys matched pattern");
            return Ok(());
        }

        self.delete_keys(&keys).await
    }
}

// Note: Comprehensive tests for this cache are in:
// - backend/core/src/tests/scenarios/permission_cache_test.rs
//
// The old inline tests have been removed in favor of scenario-based testing
