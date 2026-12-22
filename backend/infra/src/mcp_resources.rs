// External MCP resource whitelist repository.
//
// Realm-scoped CRUD over `external_mcp_resource` plus the per-user consent
// memory over `external_resource_grant`. Held as a concrete AppState field
// (`custom_domain_mapping_repo` pattern) — the api-oauth authorize/token hot
// path and the api-admin CRUD face share the same queries so the whitelist
// semantics can never drift between them.

use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, QueryFilter,
    QueryOrder, Set,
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

    /// All whitelist entries of the realm, stable creation order.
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

    /// The enabled entry matching a resource URI exactly — the single hot
    /// query authorize/token/probe use to decide a resource flow. Realm
    /// filtered, so a cross-tenant hit is structurally impossible.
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

    /// The entry with this id in the realm, if any — the single-row read for
    /// the admin handlers that need a row before writing (404 face, audit
    /// URI) without pulling the whole whitelist.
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

    /// Create a whitelist entry. The `(realm_id, resource_uri)` unique
    /// constraint is the duplicate authority; the caller maps a violation to
    /// its 400 face.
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

    /// Update displayName/scopes. `resourceUri` is deliberately absent — it
    /// is immutable after creation (change = delete + create).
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

    /// Enable/disable with the monotonic generation bump: a single atomic
    /// UPDATE derives the increment from the row's pre-update `enabled`
    /// (`CASE WHEN enabled AND NOT $2`), so a disable bumps in the same
    /// write that flips the flag and a concurrent re-enable can never lose
    /// the bump. Re-enables never touch the generation, so families issued
    /// before a disable stay dead after re-enable (US-MSA-002 scenario 2) —
    /// the exact semantics of `client_app.mcp_token_generation`.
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

    /// Delete a whitelist row (effect = disable + remove configuration).
    /// Consent-memory rows are kept: without an enabled entry, authorize
    /// can no longer seed state for the resource, so stale rows are
    /// unreachable and history survives re-registration.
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

    /// All scope lists of the realm's ENABLED entries — the discovery
    /// documents' `scopes_supported` union source (single query, index on
    /// `(realm_id, enabled)`). Called per discovery request by design: the
    /// endpoint is per-IP limited and publicly cached (`max-age=300`), so a
    /// dedicated cache layer would be complexity without a payoff.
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

    /// The remembered grant scopes for (user, client, resource), if any —
    /// the consent-probe "silent reauthorization" source.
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

    /// Monotonic union-upsert of the consent memory: the stored set grows to
    /// include everything the user has ever approved for this (client,
    /// resource); it never shrinks (US-MSA-003 scenario 3 — a scope-larger
    /// repeat authorization must re-confirm, which only holds while the
    /// memory keeps the superset). The union runs in SQL on the conflicting
    /// row, so concurrent exchanges cannot lose an approval.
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
        let row = self.db.query_one(stmt).await?.ok_or_else(|| {
            CoreError::InternalServerError("grant upsert returned no row".to_string())
        })?;
        let stored: serde_json::Value = row.try_get("", "granted_scopes")?;
        parse_scopes(&stored)
    }
}

/// Serialize a scope list into the jsonb array shape the two tables store.
pub fn scopes_json(scopes: &[String]) -> Result<serde_json::Value, CoreError> {
    serde_json::to_value(scopes).map_err(|error| {
        CoreError::InternalServerError(format!("scope list serialization failed: {error}"))
    })
}

/// Parse a stored jsonb scope array. A non-array (impossible via the CHECK
/// constraints, but cheap to guard) is an integrity error, not an empty set
/// — silently treating corruption as "no scopes" would widen authorization.
pub fn parse_scopes(value: &serde_json::Value) -> Result<Vec<String>, CoreError> {
    serde_json::from_value(value.clone()).map_err(|error| {
        CoreError::InternalServerError(format!("stored scope array is invalid: {error}"))
    })
}
