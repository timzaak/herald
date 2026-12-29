use chrono::{DateTime, Utc};
use herald_domain::client_api_keys::entities::ClientApiKey;
use herald_entity::client_api_key;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseConnection, EntityTrait, PaginatorTrait, QueryFilter,
    QuerySelect, Set,
};
use std::sync::Arc;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ClientApiKeyRepositoryError {
    #[error("Database error: {0}")]
    DatabaseError(#[from] sea_orm::DbErr),

    #[error("API key not found: {0}")]
    NotFound(String),

    #[error("API key already exists: {0}")]
    AlreadyExists(String),
}

pub struct ClientApiKeyRepository {
    db: Arc<DatabaseConnection>,
}

impl ClientApiKeyRepository {
    pub fn new(db: Arc<DatabaseConnection>) -> Self {
        Self { db }
    }

    pub async fn create(
        &self,
        api_key: &ClientApiKey,
    ) -> Result<ClientApiKey, ClientApiKeyRepositoryError> {
        let active_model = client_api_key::ActiveModel {
            id: Set(api_key.id.clone()),
            name: Set(api_key.name.clone()),
            api_key_hash: Set(api_key.api_key_hash.clone()),
            realm_id: Set(api_key.realm_id.clone()),
            client_app_id: Set(api_key.client_app_id),
            enabled: Set(api_key.enabled),
            expires_at: Set(api_key.expires_at.map(|dt| dt.into())),
            created_at: Set(api_key.created_at.into()),
            last_used_at: Set(api_key.last_used_at.map(|dt| dt.into())),
        };

        let inserted = active_model.insert(self.db.as_ref()).await?;

        Ok(Self::model_to_entity(inserted))
    }

    pub async fn find_by_id(
        &self,
        id: &str,
    ) -> Result<Option<ClientApiKey>, ClientApiKeyRepositoryError> {
        let result = client_api_key::Entity::find_by_id(id.to_string())
            .one(self.db.as_ref())
            .await?;

        Ok(result.map(Self::model_to_entity))
    }

    /// O(1) indexed lookup by hash (deterministic salt enables this).
    pub async fn find_by_hash(
        &self,
        hash: &str,
    ) -> Result<Option<ClientApiKey>, ClientApiKeyRepositoryError> {
        let result = client_api_key::Entity::find()
            .filter(client_api_key::Column::ApiKeyHash.eq(hash))
            .one(self.db.as_ref())
            .await?;

        Ok(result.map(Self::model_to_entity))
    }

    pub async fn list(
        &self,
        realm_id: &str,
        offset: u64,
        limit: u64,
    ) -> Result<Vec<ClientApiKey>, ClientApiKeyRepositoryError> {
        let results = client_api_key::Entity::find()
            .filter(client_api_key::Column::RealmId.eq(realm_id))
            .offset(offset)
            .limit(limit)
            .all(self.db.as_ref())
            .await?;

        Ok(results.into_iter().map(Self::model_to_entity).collect())
    }

    /// Throttled write: at most one DB write per minute per key; `Ok(())` always
    /// (`rows_affected == 0` = throttled or key absent; caller is fire-and-forget).
    pub async fn update_usage_stats(
        &self,
        id: &str,
        last_used_at: DateTime<Utc>,
    ) -> Result<(), ClientApiKeyRepositoryError> {
        use sea_orm::sea_query::Expr;

        let threshold = last_used_at
            .checked_sub_signed(chrono::Duration::minutes(1))
            .expect("1-minute lookback fits the DateTime range");
        let _ = client_api_key::Entity::update_many()
            .col_expr(client_api_key::Column::LastUsedAt, Expr::val(last_used_at))
            .filter(client_api_key::Column::Id.eq(id))
            .filter(
                sea_orm::Condition::any()
                    .add(client_api_key::Column::LastUsedAt.is_null())
                    .add(client_api_key::Column::LastUsedAt.lt(threshold)),
            )
            .exec(self.db.as_ref())
            .await?;

        Ok(())
    }

    pub async fn update_enabled(
        &self,
        id: &str,
        enabled: bool,
    ) -> Result<(), ClientApiKeyRepositoryError> {
        let api_key = self
            .find_by_id(id)
            .await?
            .ok_or_else(|| ClientApiKeyRepositoryError::NotFound(id.to_string()))?;

        let mut active_model = Self::entity_to_active_model(api_key);
        active_model.enabled = Set(enabled);

        active_model.update(self.db.as_ref()).await?;

        Ok(())
    }

    pub async fn count(&self, realm_id: &str) -> Result<u64, ClientApiKeyRepositoryError> {
        let count = client_api_key::Entity::find()
            .filter(client_api_key::Column::RealmId.eq(realm_id))
            .count(self.db.as_ref())
            .await?;

        Ok(count)
    }

    /// Updates only the caller-supplied metadata fields (`name`, `enabled`, `expires_at`)
    /// without touching `api_key_hash`, so a concurrent rotate or disable cannot be reverted
    /// by a stale full-row write.
    pub async fn update_metadata(
        &self,
        id: &str,
        name: Option<String>,
        enabled: Option<bool>,
        expires_at: Option<Option<chrono::DateTime<chrono::Utc>>>,
    ) -> Result<ClientApiKey, ClientApiKeyRepositoryError> {
        use sea_orm::sea_query::Expr;

        let mut query =
            client_api_key::Entity::update_many().filter(client_api_key::Column::Id.eq(id));

        let mut has_changes = false;
        if let Some(name) = name {
            query = query.col_expr(client_api_key::Column::Name, Expr::value(name));
            has_changes = true;
        }
        if let Some(enabled) = enabled {
            query = query.col_expr(client_api_key::Column::Enabled, Expr::value(enabled));
            has_changes = true;
        }
        if let Some(expires_at) = expires_at {
            let value: Option<sea_orm::prelude::DateTimeWithTimeZone> = expires_at.map(Into::into);
            query = query.col_expr(client_api_key::Column::ExpiresAt, Expr::value(value));
            has_changes = true;
        }

        if !has_changes {
            return self
                .find_by_id(id)
                .await?
                .ok_or_else(|| ClientApiKeyRepositoryError::NotFound(id.to_string()));
        }

        let updated = query.exec_with_returning(self.db.as_ref()).await?;
        let model = updated
            .into_iter()
            .next()
            .ok_or_else(|| ClientApiKeyRepositoryError::NotFound(id.to_string()))?;
        Ok(Self::model_to_entity(model))
    }

    /// Updates name, enabled, expires_at, and api_key_hash (rotation).
    pub async fn update(
        &self,
        api_key: &ClientApiKey,
    ) -> Result<ClientApiKey, ClientApiKeyRepositoryError> {
        let existing = self
            .find_by_id(&api_key.id)
            .await?
            .ok_or_else(|| ClientApiKeyRepositoryError::NotFound(api_key.id.clone()))?;

        let mut active_model = Self::entity_to_active_model(existing);
        active_model.name = Set(api_key.name.clone());
        active_model.enabled = Set(api_key.enabled);
        active_model.expires_at = Set(api_key.expires_at.map(|dt| dt.into()));
        active_model.api_key_hash = Set(api_key.api_key_hash.clone());

        let updated = active_model.update(self.db.as_ref()).await?;
        Ok(Self::model_to_entity(updated))
    }

    pub async fn delete(&self, id: &str) -> Result<(), ClientApiKeyRepositoryError> {
        client_api_key::Entity::delete_by_id(id.to_string())
            .exec(self.db.as_ref())
            .await?;

        Ok(())
    }

    /// Most recently used keys, for startup cache warmup.
    pub async fn list_hot_keys(
        &self,
        limit: u64,
    ) -> Result<Vec<ClientApiKey>, ClientApiKeyRepositoryError> {
        let results = client_api_key::Entity::find()
            .filter(client_api_key::Column::Enabled.eq(true))
            .limit(limit)
            .all(self.db.as_ref())
            .await?;

        Ok(results.into_iter().map(Self::model_to_entity).collect())
    }

    fn model_to_entity(model: client_api_key::Model) -> ClientApiKey {
        ClientApiKey {
            id: model.id,
            name: model.name,
            api_key_hash: model.api_key_hash,
            realm_id: model.realm_id,
            client_app_id: model.client_app_id,
            enabled: model.enabled,
            expires_at: model.expires_at.map(|dt| dt.into()),
            created_at: model.created_at.into(),
            last_used_at: model.last_used_at.map(|dt| dt.into()),
        }
    }

    /// Convert domain entity to Sea-ORM ActiveModel for updates
    fn entity_to_active_model(api_key: ClientApiKey) -> client_api_key::ActiveModel {
        client_api_key::ActiveModel {
            id: Set(api_key.id),
            name: Set(api_key.name),
            api_key_hash: Set(api_key.api_key_hash),
            realm_id: Set(api_key.realm_id),
            client_app_id: Set(api_key.client_app_id),
            enabled: Set(api_key.enabled),
            expires_at: Set(api_key.expires_at.map(|dt| dt.into())),
            created_at: Set(api_key.created_at.into()),
            last_used_at: Set(api_key.last_used_at.map(|dt| dt.into())),
        }
    }
}

#[cfg(test)]
mod tests {

    // Note: Integration tests should be in a separate test file
    // that sets up a test database using testcontainers
}
