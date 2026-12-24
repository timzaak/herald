use crate::cache::CacheBackend;
use herald_domain::common::entities::app_errors::CoreError;
use herald_domain::user_passkey::ports::PasskeyChallengeStore;

/// Passkey challenge store over the [`CacheBackend`] abstraction (Redis by
/// default; in-process moka in memory mode).
pub struct CachedPasskeyChallengeStore {
    cache: CacheBackend,
}

impl CachedPasskeyChallengeStore {
    pub fn new(cache: CacheBackend) -> Self {
        Self { cache }
    }
}

impl PasskeyChallengeStore for CachedPasskeyChallengeStore {
    async fn store(&self, token: &str, payload: &[u8], ttl_secs: u64) -> Result<(), CoreError> {
        self.cache
            .set_ex(token, payload.to_vec(), ttl_secs)
            .await
            .map_err(|e| {
                tracing::error!(error = %e, "Failed to store passkey challenge");
                CoreError::InternalServerError(format!("cache error: {}", e))
            })
    }

    async fn load(&self, token: &str) -> Result<Option<Vec<u8>>, CoreError> {
        self.cache.get_bytes(token).await.map_err(|e| {
            tracing::error!(error = %e, "Failed to load passkey challenge");
            CoreError::InternalServerError(format!("cache error: {}", e))
        })
    }

    async fn consume(&self, token: &str) -> Result<Option<Vec<u8>>, CoreError> {
        self.cache.get_del(token).await.map_err(|e| {
            tracing::error!(error = %e, "Failed to consume passkey challenge");
            CoreError::InternalServerError(format!("cache error: {}", e))
        })
    }

    async fn delete(&self, token: &str) -> Result<(), CoreError> {
        self.cache.del(token).await.map_err(|e| {
            tracing::error!(error = %e, "Failed to delete passkey challenge");
            CoreError::InternalServerError(format!("cache error: {}", e))
        })
    }
}
