use crate::common::entities::app_errors::CoreError;
use crate::totp_key_management::ports::{
    RealmTotpKey, RealmTotpKeyRepository, RealmTotpKeyService,
};
use rand::TryRng;
use std::sync::Arc;

/// Realm TOTP key management Service implementation
/// This service manages realm-level TOTP encryption keys.
/// It generates random keys and stores them via the repository.
/// Note: Key rotation is NOT implemented. The key_version field is reserved for future extension.
pub struct RealmTotpKeyServiceImpl<RKR>
where
    RKR: RealmTotpKeyRepository,
{
    key_repository: Arc<RKR>,
}

impl<RKR> RealmTotpKeyServiceImpl<RKR>
where
    RKR: RealmTotpKeyRepository,
{
    /// * `key_repository` - Repository for storing/retrieving realm keys
    pub fn new(key_repository: Arc<RKR>) -> Self {
        Self { key_repository }
    }
}

impl<RKR> RealmTotpKeyService for RealmTotpKeyServiceImpl<RKR>
where
    RKR: RealmTotpKeyRepository,
{
    async fn init_realm_key(&self, realm_id: &str) -> Result<(), CoreError> {
        // Random-source failure must surface as a clean error, not a panic —
        // this runs on the user-facing enable/verify/reauth paths.
        let mut realm_key = [0u8; 32];
        rand::rngs::SysRng
            .try_fill_bytes(&mut realm_key)
            .map_err(|error| {
                tracing::error!(realm_id = %realm_id, error = %error, "OS random source failed");
                CoreError::InternalServerError("OS random source failed".to_string())
            })?;

        // Create the key (version fixed at 1)
        self.key_repository.create_key(realm_id, realm_key).await?;

        tracing::info!(
            realm_id = %realm_id,
            "TOTP realm key initialized (version: 1)"
        );

        Ok(())
    }

    async fn ensure_realm_key(&self, realm_id: &str) -> Result<RealmTotpKey, CoreError> {
        if let Some(key) = self.key_repository.get_active_key(realm_id).await? {
            return Ok(key);
        }

        self.init_realm_key(realm_id).await?;

        self.key_repository
            .get_active_key(realm_id)
            .await?
            .ok_or_else(|| {
                CoreError::InternalServerError(format!(
                    "TOTP realm key missing after initialization for realm {realm_id}"
                ))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::totp_key_management::ports::MockRealmTotpKeyRepository;
    use std::sync::Mutex;

    // Business intent: two instances provisioning the same realm concurrently
    // must converge on ONE key (the INSERT winner's). If ensure_realm_key ever
    // returned its locally generated key on a lost race, the two instances
    // would encrypt/decrypt with different keys — enable→login breaks.

    #[tokio::test]
    async fn ensure_realm_key_returns_existing_key_without_provisioning() {
        let existing = RealmTotpKey {
            version: 1,
            key: [5u8; 32],
        };
        let mut repo = MockRealmTotpKeyRepository::new();
        // No create_key expectation: provisioning on a hit is a defect.
        repo.expect_get_active_key().times(1).returning(|_| {
            Box::pin(async {
                Ok(Some(RealmTotpKey {
                    version: 1,
                    key: [5u8; 32],
                }))
            })
        });

        let service = RealmTotpKeyServiceImpl::new(Arc::new(repo));
        let got = service.ensure_realm_key("realm-1").await.unwrap();
        assert_eq!(got.key, existing.key);
        assert_eq!(got.version, existing.version);
    }

    #[tokio::test]
    async fn ensure_realm_key_adopts_concurrent_winner_on_reread() {
        let mut repo = MockRealmTotpKeyRepository::new();
        // First read misses (both instances race), create silently loses the
        // ON CONFLICT, re-read must adopt the winner's stored key.
        repo.expect_get_active_key()
            .times(1)
            .returning(|_| Box::pin(async { Ok(None) }));
        let created_key: Arc<Mutex<Option<[u8; 32]>>> = Arc::new(Mutex::new(None));
        let capture = created_key.clone();
        repo.expect_create_key().times(1).returning(move |_, key| {
            *capture.lock().unwrap() = Some(key);
            Box::pin(async { Ok(()) })
        });
        let winner = [9u8; 32];
        repo.expect_get_active_key().times(1).returning(move |_| {
            Box::pin(async move {
                Ok(Some(RealmTotpKey {
                    version: 1,
                    key: winner,
                }))
            })
        });

        let service = RealmTotpKeyServiceImpl::new(Arc::new(repo));
        let got = service.ensure_realm_key("realm-1").await.unwrap();
        assert_eq!(got.key, winner, "must return the stored winner's key");
        assert_ne!(
            got.key,
            created_key.lock().unwrap().expect("create was called"),
            "must NOT return the locally generated (lost-race) key"
        );
    }

    #[tokio::test]
    async fn ensure_realm_key_fails_closed_when_reread_still_missing() {
        let mut repo = MockRealmTotpKeyRepository::new();
        repo.expect_get_active_key()
            .times(2)
            .returning(|_| Box::pin(async { Ok(None) }));
        repo.expect_create_key()
            .times(1)
            .returning(|_, _| Box::pin(async { Ok(()) }));

        let service = RealmTotpKeyServiceImpl::new(Arc::new(repo));
        let result = service.ensure_realm_key("realm-1").await;
        assert!(
            result.is_err(),
            "a still-missing key after init must error (no re-seeding loop)"
        );
    }
}
