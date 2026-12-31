use herald_domain::common::entities::app_errors::CoreError;
use herald_domain::totp_key_management::ports::{RealmTotpKey, RealmTotpKeyRepository};
use sea_orm::DatabaseConnection;
use sqlx;
use std::sync::Arc;

use crate::totp_key_management::sealing::TotpRealmDekSealing;

fn derive_sealing(realm_id: &str) -> Result<TotpRealmDekSealing, CoreError> {
    TotpRealmDekSealing::from_env().map_err(|e| {
        tracing::error!(
            realm_id = %realm_id,
            error = %e,
            "Failed to derive TOTP realm DEK sealing KEK"
        );
        CoreError::InternalServerError(e.to_string())
    })
}

pub struct PostgresRealmTotpKeyRepository {
    db: Arc<DatabaseConnection>,
}

impl PostgresRealmTotpKeyRepository {
    pub fn new(db: Arc<DatabaseConnection>) -> Self {
        Self { db }
    }
}

impl RealmTotpKeyRepository for PostgresRealmTotpKeyRepository {
    async fn get_active_key(&self, realm_id: &str) -> Result<Option<RealmTotpKey>, CoreError> {
        // Deterministic highest-version selection: numeric metadata.version
        // (a config_key string sort would order 'version_10' before 'version_9');
        // malformed versions sort NULLS LAST and fail loud below if selected;
        // config_key is the final tie-breaker.
        let row: Option<(Option<i32>, String)> = sqlx::query_as(
            r#"
            SELECT (CASE WHEN metadata ->> 'version' ~ '^[0-9]{1,4}$'
                         THEN (metadata ->> 'version')::int END) AS version, config_value
            FROM realm_config
            WHERE realm_id = $1
              AND config_type = 'totp_key'
              AND enabled = true
            ORDER BY (CASE WHEN metadata ->> 'version' ~ '^[0-9]{1,4}$'
                           THEN (metadata ->> 'version')::int END) DESC NULLS LAST,
                     created_at DESC,
                     config_key DESC
            LIMIT 1
            "#,
        )
        .bind(realm_id)
        .fetch_optional(self.db.get_postgres_connection_pool())
        .await
        .map_err(|e| {
            tracing::error!(
                realm_id = %realm_id,
                error = %e,
                "Failed to get active realm TOTP key"
            );
            CoreError::InternalServerError(e.to_string())
        })?;

        match row {
            Some((Some(version), config_value)) => {
                let sealing = derive_sealing(realm_id)?;
                let key = sealing.unwrap_dek(&config_value).map_err(|e| {
                    tracing::error!(
                        realm_id = %realm_id,
                        error = %e,
                        "Failed to unwrap realm TOTP DEK"
                    );
                    CoreError::InternalServerError("Failed to decode realm key".to_string())
                })?;

                Ok(Some(RealmTotpKey { version, key }))
            }
            Some((None, _)) => {
                // Externally written row with missing/non-numeric version
                // metadata: fail loud rather than guessing a version.
                tracing::error!(
                    realm_id = %realm_id,
                    "Realm TOTP key row has missing or non-integer version metadata"
                );
                Err(CoreError::InternalServerError(
                    "Failed to decode realm key".to_string(),
                ))
            }
            None => {
                tracing::debug!(
                    realm_id = %realm_id,
                    "No active realm TOTP key found"
                );
                Ok(None)
            }
        }
    }

    async fn create_key(&self, realm_id: &str, key: [u8; 32]) -> Result<(), CoreError> {
        let config_id = herald_domain::common::generate_uuid_v7();

        // Sealing-class secret — sealed with the dedicated TOTP DEK KEK
        // (dek1: domain), never stored as plaintext base64.
        let sealing = derive_sealing(realm_id)?;
        let sealed_key = sealing.wrap_dek(&key).map_err(|e| {
            tracing::error!(
                realm_id = %realm_id,
                error = %e,
                "Failed to seal realm TOTP key"
            );
            CoreError::InternalServerError(e.to_string())
        })?;

        sqlx::query(
            r#"
            INSERT INTO realm_config
                (id, realm_id, config_type, config_key, config_value, is_secret, enabled, metadata, created_at, updated_at)
            VALUES ($1, $2, 'totp_key', 'version_1', $3, true, true, $4, NOW(), NOW())
            ON CONFLICT (realm_id, config_type, config_key) DO NOTHING
            "#
        )
        .bind(config_id)
        .bind(realm_id)
        .bind(sealed_key)
        .bind(serde_json::json!({ "version": 1 }))
        .execute(self.db.get_postgres_connection_pool())
        .await
        .map_err(|e| {
            tracing::error!(
                realm_id = %realm_id,
                error = %e,
                "Failed to create realm TOTP key"
            );
            CoreError::InternalServerError(e.to_string())
        })?;

        tracing::debug!(
            realm_id = %realm_id,
            "TOTP realm key created successfully (version: 1)"
        );

        Ok(())
    }
}
