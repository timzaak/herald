// Realm-scoped whitelist + per-user consent memory. The api-oauth hot path and
// the api-admin CRUD face share these queries so whitelist semantics cannot drift.

use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, ExprTrait,
    QueryFilter, QueryOrder, Set,
};
use std::sync::Arc;
use uuid::Uuid;

use herald_domain::common::entities::app_errors::CoreError;
use herald_entity::{external_mcp_resource, external_resource_grant};

use crate::client::is_unique_constraint_violation;

pub struct PostgresExternalMcpResourceRepository {
    db: Arc<DatabaseConnection>,
}

impl PostgresExternalMcpResourceRepository {
    pub fn new(db: Arc<DatabaseConnection>) -> Self {
        Self { db }
    }

    pub async fn list(
        &self,
        realm_id: &str,
    ) -> Result<Vec<external_mcp_resource::Model>, CoreError> {
        let rows = external_mcp_resource::Entity::find()
            .filter(external_mcp_resource::Column::RealmId.eq(realm_id))
            .order_by_asc(external_mcp_resource::Column::CreatedAt)
            .all(&*self.db)
            .await?;
        Ok(rows)
    }

    /// Single hot query of authorize/token/probe; realm-filtered.
    pub async fn find_enabled_by_uri(
        &self,
        realm_id: &str,
        resource_uri: &str,
    ) -> Result<Option<external_mcp_resource::Model>, CoreError> {
        let row = external_mcp_resource::Entity::find()
            .filter(
                external_mcp_resource::Column::RealmId
                    .eq(realm_id)
                    .and(external_mcp_resource::Column::ResourceUri.eq(resource_uri))
                    .and(external_mcp_resource::Column::Enabled.eq(true)),
            )
            .one(&*self.db)
            .await?;
        Ok(row)
    }

    pub async fn find_by_id(
        &self,
        realm_id: &str,
        id: Uuid,
    ) -> Result<Option<external_mcp_resource::Model>, CoreError> {
        let row = external_mcp_resource::Entity::find()
            .filter(
                external_mcp_resource::Column::Id
                    .eq(id)
                    .and(external_mcp_resource::Column::RealmId.eq(realm_id)),
            )
            .one(&*self.db)
            .await?;
        Ok(row)
    }

    pub async fn create(
        &self,
        realm_id: &str,
        resource_uri: &str,
        display_name: &str,
        scopes: &[String],
        enabled: bool,
    ) -> Result<external_mcp_resource::Model, CoreError> {
        let active = external_mcp_resource::ActiveModel {
            id: Set(Uuid::now_v7()),
            realm_id: Set(realm_id.to_string()),
            resource_uri: Set(resource_uri.to_string()),
            display_name: Set(display_name.to_string()),
            scopes: Set(scopes_json(scopes)?),
            enabled: Set(enabled),
            generation: Set(0),
            created_at: Set(chrono::Utc::now().into()),
            updated_at: Set(chrono::Utc::now().into()),
        };
        let inserted = active.insert(&*self.db).await.map_err(|error| {
            if is_unique_constraint_violation(&error, "uq_external_mcp_resource_realm_uri") {
                return CoreError::Conflict(
                    "an external MCP resource with this URI already exists in the realm"
                        .to_string(),
                );
            }
            CoreError::from(error)
        })?;
        Ok(inserted)
    }

    /// `resourceUri` is immutable after creation (change = delete + create).
    pub async fn update_display_or_scopes(
        &self,
        realm_id: &str,
        id: Uuid,
        display_name: Option<String>,
        scopes: Option<Vec<String>>,
    ) -> Result<external_mcp_resource::Model, CoreError> {
        let existing = external_mcp_resource::Entity::find()
            .filter(
                external_mcp_resource::Column::Id
                    .eq(id)
                    .and(external_mcp_resource::Column::RealmId.eq(realm_id)),
            )
            .one(&*self.db)
            .await?
            .ok_or(CoreError::NotFound)?;
        let mut active: external_mcp_resource::ActiveModel = existing.into();
        if let Some(display_name) = display_name {
            active.display_name = Set(display_name);
        }
        if let Some(scopes) = scopes {
            active.scopes = Set(scopes_json(&scopes)?);
        }
        active.updated_at = Set(chrono::Utc::now().into());
        let updated = active.update(&*self.db).await?;
        Ok(updated)
    }

    /// Single atomic UPDATE derives the generation bump from the row's
    /// pre-update `enabled`; re-enables never bump, so token families issued
    /// before a disable stay dead after re-enable (US-MSA-002 scenario 2).
    pub async fn update_enabled_with_generation(
        &self,
        realm_id: &str,
        id: Uuid,
        enabled: bool,
    ) -> Result<external_mcp_resource::Model, CoreError> {
        let stmt = sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Postgres,
            r#"
            UPDATE external_mcp_resource
            SET enabled = $2,
                generation = CASE
                    WHEN enabled AND NOT $2
                    THEN generation + 1
                    ELSE generation
                END,
                updated_at = NOW()
            WHERE id = $1 AND realm_id = $3
            RETURNING *
            "#,
            [id.into(), enabled.into(), realm_id.into()],
        );
        let model = external_mcp_resource::Entity::find()
            .from_raw_sql(stmt)
            .one(&*self.db)
            .await?
            .ok_or(CoreError::NotFound)?;
        Ok(model)
    }

    /// Consent-memory rows are kept so history survives re-registration.
    pub async fn delete(&self, realm_id: &str, id: Uuid) -> Result<(), CoreError> {
        let result = external_mcp_resource::Entity::delete_many()
            .filter(
                external_mcp_resource::Column::Id
                    .eq(id)
                    .and(external_mcp_resource::Column::RealmId.eq(realm_id)),
            )
            .exec(&*self.db)
            .await?;
        if result.rows_affected == 0 {
            return Err(CoreError::NotFound);
        }
        Ok(())
    }

    /// `scopes_supported` union source for discovery docs; called per request
    /// by design (endpoint is per-IP limited and publicly cached).
    pub async fn list_enabled_scopes(&self, realm_id: &str) -> Result<Vec<Vec<String>>, CoreError> {
        let rows = external_mcp_resource::Entity::find()
            .filter(
                external_mcp_resource::Column::RealmId
                    .eq(realm_id)
                    .and(external_mcp_resource::Column::Enabled.eq(true)),
            )
            .all(&*self.db)
            .await?;
        rows.iter().map(|row| parse_scopes(&row.scopes)).collect()
    }

    pub async fn grant_find(
        &self,
        realm_id: &str,
        user_id: Uuid,
        client_id: &str,
        resource_uri: &str,
    ) -> Result<Option<Vec<String>>, CoreError> {
        let row = external_resource_grant::Entity::find()
            .filter(
                external_resource_grant::Column::RealmId
                    .eq(realm_id)
                    .and(external_resource_grant::Column::UserId.eq(user_id))
                    .and(external_resource_grant::Column::ClientId.eq(client_id))
                    .and(external_resource_grant::Column::ResourceUri.eq(resource_uri)),
            )
            .one(&*self.db)
            .await?;
        match row {
            Some(row) => Ok(Some(parse_scopes(&row.granted_scopes)?)),
            None => Ok(None),
        }
    }

    /// Monotonic union-upsert: the stored set never shrinks (US-MSA-003
    /// scenario 3), and the SQL-side union means concurrent exchanges cannot
    /// lose an approval.
    pub async fn grant_upsert_union(
        &self,
        realm_id: &str,
        user_id: Uuid,
        client_id: &str,
        resource_uri: &str,
        scopes: &[String],
    ) -> Result<Vec<String>, CoreError> {
        let proposed = scopes_json(scopes)?;
        let stmt = sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Postgres,
            r#"
            INSERT INTO external_resource_grant
                (id, realm_id, user_id, client_id, resource_uri, granted_scopes)
            VALUES ($1, $2, $3, $4, $5, $6)
            ON CONFLICT (user_id, client_id, resource_uri) DO UPDATE SET
                granted_scopes = (
                    SELECT COALESCE(jsonb_agg(s ORDER BY s), '[]'::jsonb)
                    FROM (
                        SELECT DISTINCT s
                        FROM jsonb_array_elements_text(
                            external_resource_grant.granted_scopes || $6
                        ) AS t(s)
                    ) merged
                ),
                updated_at = NOW()
            RETURNING granted_scopes
            "#,
            [
                Uuid::now_v7().into(),
                realm_id.into(),
                user_id.into(),
                client_id.into(),
                resource_uri.into(),
                proposed.into(),
            ],
        );
        let row = self.db.query_one_raw(stmt).await?.ok_or_else(|| {
            CoreError::InternalServerError("grant upsert returned no row".to_string())
        })?;
        let stored: serde_json::Value = row.try_get("", "granted_scopes")?;
        parse_scopes(&stored)
    }
}

pub fn scopes_json(scopes: &[String]) -> Result<serde_json::Value, CoreError> {
    serde_json::to_value(scopes).map_err(|error| {
        CoreError::InternalServerError(format!("scope list serialization failed: {error}"))
    })
}

/// A non-array value is an integrity error — treating corruption as "no
/// scopes" would widen authorization.
pub fn parse_scopes(value: &serde_json::Value) -> Result<Vec<String>, CoreError> {
    serde_json::from_value(value.clone()).map_err(|error| {
        CoreError::InternalServerError(format!("stored scope array is invalid: {error}"))
    })
}
