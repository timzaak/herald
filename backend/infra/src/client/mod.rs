use sea_orm::{ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter};
use std::sync::Arc;
use uuid::Uuid;

pub mod cimd_fetcher;

use herald_domain::client::{
    MCP_CLIENT_ID,
    entities::{ClientApp, ClientPhonePolicy},
    is_builtin_first_party_client,
    ports::ClientRepository,
    value_objects::{CreateClientAppRequest, UpdateClientAppRequest},
};
use herald_domain::client_api_keys::ADMIN_API_CLIENT_ID;
use herald_domain::common::entities::app_errors::CoreError;
use herald_entity::{client_api_key, client_app};

/// Loopback `/callback` templates for the built-in MCP client, port left
/// unspecified for the MCP-only dynamic-port matcher (backend.md §9.6); frozen
/// by the real-client verification gate.
pub const MCP_LOOPBACK_REDIRECT_TEMPLATES: &[&str] = &[
    "http://127.0.0.1/callback",
    "http://localhost/callback",
    "http://[::1]/callback",
];

pub struct PostgresClientRepository {
    db: Arc<sea_orm::DatabaseConnection>,
}

impl PostgresClientRepository {
    pub fn new(db: Arc<sea_orm::DatabaseConnection>) -> Self {
        Self { db }
    }

    fn to_domain(model: &client_app::Model) -> Result<ClientApp, CoreError> {
        let redirect_uris: Vec<String> = serde_json::from_value(model.redirect_uris.clone())
            .map_err(|e| CoreError::DatabaseError(format!("Invalid redirect_uris JSON: {e}")))?;
        let allowed_origins: Vec<String> = serde_json::from_value(model.allowed_origins.clone())
            .map_err(|e| CoreError::DatabaseError(format!("Invalid allowed_origins JSON: {e}")))?;

        let phone_policy =
            ClientPhonePolicy::from_db_str(&model.phone_policy).ok_or_else(|| {
                CoreError::DatabaseError(format!(
                    "Invalid client_app.phone_policy value: {}",
                    model.phone_policy
                ))
            })?;

        Ok(ClientApp {
            id: model.id,
            realm_id: model.realm_id.clone(),
            client_id: model.client_id.clone(),
            name: model.name.clone(),
            description: model.description.clone(),
            redirect_uris,
            allowed_origins,
            email_verify_return_url: model.email_verify_return_url.clone(),
            password_reset_return_url: model.password_reset_return_url.clone(),
            browser_refresh_absolute_ttl_seconds: model.browser_refresh_absolute_ttl_seconds,
            is_first_party: model.is_first_party,
            enabled: model.enabled,
            icon_url: model.icon_url.clone(),
            client_secret: model.client_secret.clone(),
            device_code_grant_enabled: model.device_code_grant_enabled,
            turnstile_enabled: model.turnstile_enabled,
            turnstile_site_key: model.turnstile_site_key.clone(),
            turnstile_secret_key: model.turnstile_secret_key.clone(),
            mcp_token_generation: model.mcp_token_generation,
            phone_policy,
            allow_phone_read: model.allow_phone_read,
            assignment_required: model.assignment_required,
            require_mfa: model.require_mfa,
            login_url: model.login_url.clone(),
            default_locale: model.default_locale.clone(),
            created_at: model.created_at.into(),
            updated_at: model.updated_at.into(),
        })
    }
}

impl ClientRepository for PostgresClientRepository {
    async fn create_client_app(
        &self,
        request: CreateClientAppRequest,
    ) -> Result<ClientApp, CoreError> {
        let now = chrono::Utc::now();
        let id = herald_domain::common::entities::generate_uuid_v7();

        let redirect_uris = request.redirect_uris.unwrap_or_default();
        let redirect_uris_json = serde_json::to_value(&redirect_uris)
            .map_err(|e| CoreError::BadRequest(format!("Invalid redirect URIs: {}", e)))?;
        let allowed_origins_json =
            serde_json::to_value(request.allowed_origins.unwrap_or_default())
                .map_err(|e| CoreError::BadRequest(format!("Invalid allowed origins: {e}")))?;

        let client_secret = Some(herald_domain::common::entities::generate_uuid_v7().to_string());

        let enabled = request.enabled.unwrap_or(true);
        let active_model = client_app::ActiveModel {
            id: sea_orm::Set(id),
            realm_id: sea_orm::Set(request.realm_id),
            client_id: sea_orm::Set(request.client_id),
            name: sea_orm::Set(request.name),
            description: sea_orm::Set(request.description),
            redirect_uris: sea_orm::Set(redirect_uris_json),
            allowed_origins: sea_orm::Set(allowed_origins_json),
            email_verify_return_url: sea_orm::Set(request.email_verify_return_url),
            password_reset_return_url: sea_orm::Set(request.password_reset_return_url),
            browser_refresh_absolute_ttl_seconds: sea_orm::Set(
                request
                    .browser_refresh_absolute_ttl_seconds
                    .unwrap_or(2_592_000),
            ),
            is_first_party: sea_orm::Set(false),
            enabled: sea_orm::Set(enabled),
            icon_url: sea_orm::Set(request.icon_url),
            client_secret: sea_orm::Set(client_secret),
            device_code_grant_enabled: sea_orm::Set(
                request.device_code_grant_enabled.unwrap_or(false),
            ),
            turnstile_enabled: sea_orm::Set(request.turnstile_enabled.unwrap_or(false)),
            turnstile_site_key: sea_orm::Set(request.turnstile_site_key),
            turnstile_secret_key: sea_orm::Set(request.turnstile_secret_key),
            mcp_token_generation: sea_orm::Set(0),
            phone_policy: sea_orm::Set(
                request
                    .phone_policy
                    .unwrap_or_default()
                    .as_str()
                    .to_string(),
            ),
            allow_phone_read: sea_orm::Set(request.allow_phone_read.unwrap_or(false)),
            assignment_required: sea_orm::Set(request.assignment_required.unwrap_or(false)),
            require_mfa: sea_orm::Set(request.require_mfa.unwrap_or(false)),
            login_url: sea_orm::Set(request.login_url.filter(|s| !s.is_empty())),
            default_locale: sea_orm::Set(request.default_locale.filter(|s| !s.is_empty())),
            created_at: sea_orm::Set(now.into()),
            updated_at: sea_orm::Set(now.into()),
        };

        // Duplicate (realm_id, client_id) → Conflict, not a 500.
        let result = active_model
            .insert(&*self.db)
            .await
            .map_err(|e| unique_violation_or(e, "client_app_realm_client_idx"))?;
        Self::to_domain(&result)
    }

    async fn get_client_app_by_id(&self, id: Uuid) -> Result<ClientApp, CoreError> {
        let result = client_app::Entity::find_by_id(id)
            .one(&*self.db)
            .await?
            .ok_or(CoreError::NotFound)?;

        Self::to_domain(&result)
    }

    async fn get_client_app_by_client_id(
        &self,
        realm_id: &str,
        client_id: &str,
    ) -> Result<ClientApp, CoreError> {
        let result = client_app::Entity::find()
            .filter(client_app::Column::RealmId.eq(realm_id))
            .filter(client_app::Column::ClientId.eq(client_id))
            .one(&*self.db)
            .await?
            .ok_or(CoreError::NotFound)?;

        Self::to_domain(&result)
    }

    async fn list_client_apps(&self, realm_id: &str) -> Result<Vec<ClientApp>, CoreError> {
        let results = client_app::Entity::find()
            .filter(client_app::Column::RealmId.eq(realm_id))
            .all(&*self.db)
            .await?;

        results.iter().map(Self::to_domain).collect()
    }

    async fn list_client_apps_paginated(
        &self,
        realm_id: &str,
        page: u64,
        page_size: u64,
    ) -> Result<(Vec<ClientApp>, u64), CoreError> {
        use sea_orm::{
            ColumnTrait, EntityTrait, PaginatorTrait, QueryFilter, QueryOrder, QuerySelect,
        };

        let total_count = client_app::Entity::find()
            .filter(client_app::Column::RealmId.eq(realm_id))
            .count(&*self.db)
            .await?;

        let offset = page.saturating_mul(page_size);

        let results: Vec<client_app::Model> = client_app::Entity::find()
            .filter(client_app::Column::RealmId.eq(realm_id))
            .order_by(client_app::Column::CreatedAt, sea_orm::Order::Desc)
            .limit(page_size)
            .offset(offset)
            .all(&*self.db)
            .await?;

        let apps: Vec<ClientApp> = results
            .iter()
            .map(Self::to_domain)
            .collect::<Result<Vec<_>, _>>()?;
        Ok((apps, total_count))
    }

    async fn update_client_app(
        &self,
        id: Uuid,
        request: UpdateClientAppRequest,
    ) -> Result<ClientApp, CoreError> {
        use sea_orm::{ConnectionTrait, QuerySelect, TransactionTrait};
        let tx = self.db.begin().await?;
        let existing = client_app::Entity::find_by_id(id)
            .lock_exclusive()
            .one(&tx)
            .await?
            .ok_or(CoreError::NotFound)?;

        // MCP redirect whitelist / secret-free shape are the MCP authorization
        // contract — no caller can rewrite them here either. `enabled` must go
        // through update_enabled_with_mcp_generation.
        if existing.client_id == MCP_CLIENT_ID {
            return Err(CoreError::BadRequest(
                "Built-in MCP client only supports enabled updates".to_string(),
            ));
        }

        if request.assignment_required == Some(false)
            && tx
                .query_one_raw(sea_orm::Statement::from_sql_and_values(
                    sea_orm::DbBackend::Postgres,
                    "SELECT 1 FROM eic_scim_outbound_configs WHERE client_app_id=$1 AND enabled",
                    [id.into()],
                ))
                .await?
                .is_some()
        {
            return Err(CoreError::BadRequest(
                "Disable outbound SCIM before removing assignment requirements".into(),
            ));
        }
        let mut active_model: client_app::ActiveModel = existing.into();

        if let Some(v) = request.assignment_required {
            active_model.assignment_required = sea_orm::Set(v);
        }
        if let Some(v) = request.require_mfa {
            active_model.require_mfa = sea_orm::Set(v);
        }
        if let Some(v) = request.login_url {
            active_model.login_url = sea_orm::Set(Some(v).filter(|s| !s.is_empty()));
        }
        if let Some(name) = request.name {
            active_model.name = sea_orm::Set(name);
        }

        if let Some(description) = request.description {
            active_model.description = sea_orm::Set(Some(description));
        }

        if let Some(redirect_uris) = request.redirect_uris {
            let redirect_uris_json = serde_json::to_value(&redirect_uris)
                .map_err(|e| CoreError::BadRequest(format!("Invalid redirect URIs: {}", e)))?;
            active_model.redirect_uris = sea_orm::Set(redirect_uris_json);
        }
        if let Some(allowed_origins) = request.allowed_origins {
            active_model.allowed_origins = sea_orm::Set(
                serde_json::to_value(allowed_origins)
                    .map_err(|e| CoreError::BadRequest(format!("Invalid allowed origins: {e}")))?,
            );
        }
        if let Some(url) = request.email_verify_return_url {
            active_model.email_verify_return_url = sea_orm::Set(Some(url));
        }
        if let Some(url) = request.password_reset_return_url {
            active_model.password_reset_return_url = sea_orm::Set(Some(url));
        }
        if let Some(ttl) = request.browser_refresh_absolute_ttl_seconds {
            active_model.browser_refresh_absolute_ttl_seconds = sea_orm::Set(ttl);
        }

        if let Some(enabled) = request.enabled {
            active_model.enabled = sea_orm::Set(enabled);
        }

        if let Some(icon_url) = request.icon_url {
            active_model.icon_url = sea_orm::Set(Some(icon_url));
        }

        if let Some(v) = request.device_code_grant_enabled {
            active_model.device_code_grant_enabled = sea_orm::Set(v);
        }

        // Turnstile (D-PROTECT-01): empty string clears the stored key (NULL).
        if let Some(v) = request.turnstile_enabled {
            active_model.turnstile_enabled = sea_orm::Set(v);
        }
        if let Some(v) = request.turnstile_site_key {
            active_model.turnstile_site_key = sea_orm::Set(Some(v).filter(|s| !s.is_empty()));
        }
        if let Some(v) = request.turnstile_secret_key {
            active_model.turnstile_secret_key = sea_orm::Set(Some(v).filter(|s| !s.is_empty()));
        }

        if let Some(policy) = request.phone_policy {
            active_model.phone_policy = sea_orm::Set(policy.as_str().to_string());
        }
        if let Some(v) = request.allow_phone_read {
            active_model.allow_phone_read = sea_orm::Set(v);
        }
        if let Some(v) = request.default_locale {
            active_model.default_locale = sea_orm::Set(Some(v).filter(|s| !s.is_empty()));
        }

        if request.regenerate_secret.unwrap_or(false) {
            let new_secret = herald_domain::common::entities::generate_uuid_v7().to_string();
            active_model.client_secret = sea_orm::Set(Some(new_secret));
        }

        active_model.updated_at = sea_orm::Set(chrono::Utc::now().into());

        let result = active_model.update(&tx).await?;
        tx.commit().await?;
        Self::to_domain(&result)
    }

    async fn delete_client_app(&self, id: Uuid) -> Result<(), CoreError> {
        let client = client_app::Entity::find_by_id(id)
            .one(&*self.db)
            .await?
            .ok_or(CoreError::NotFound)?;

        if is_builtin_first_party_client(&client.client_id) {
            return Err(CoreError::BadRequest(
                "Cannot delete a built-in first-party client app".to_string(),
            ));
        }

        // The built-in MCP client is the realm's agent-access entry point; disabling it turns MCP access off.
        if client.client_id == MCP_CLIENT_ID {
            return Err(CoreError::BadRequest(
                "Cannot delete the built-in MCP client app".to_string(),
            ));
        }

        // The built-in API Key Client App is seeded only at realm creation; deleting
        // it permanently breaks default API key creation (no auto-recreation).
        if client.client_id == ADMIN_API_CLIENT_ID {
            return Err(CoreError::BadRequest(
                "Cannot delete the built-in API Key client app".to_string(),
            ));
        }

        let has_api_keys = client_api_key::Entity::find()
            .filter(client_api_key::Column::ClientAppId.eq(id))
            .one(&*self.db)
            .await?
            .is_some();
        if has_api_keys {
            return Err(CoreError::Conflict(
                "Cannot delete a client app while API keys are bound to it".to_string(),
            ));
        }

        client_app::Entity::delete_by_id(id).exec(&*self.db).await?;

        Ok(())
    }

    async fn set_first_party(&self, id: Uuid, is_first_party: bool) -> Result<(), CoreError> {
        let model = client_app::Entity::find_by_id(id)
            .one(&*self.db)
            .await?
            .ok_or(CoreError::NotFound)?;
        if is_first_party && !is_builtin_first_party_client(&model.client_id) {
            return Err(CoreError::Forbidden(
                "First-party flag is reserved for built-in Herald clients".to_string(),
            ));
        }
        let mut active_model: client_app::ActiveModel = model.into();
        active_model.is_first_party = sea_orm::Set(is_first_party);
        active_model.updated_at = sea_orm::Set(chrono::Utc::now().into());
        active_model.update(&*self.db).await?;
        Ok(())
    }

    async fn update_enabled_with_mcp_generation(
        &self,
        id: Uuid,
        enabled: bool,
    ) -> Result<ClientApp, CoreError> {
        // Single atomic UPDATE: generation bumps derive from the row itself
        // (`CASE WHEN ... enabled`), so a concurrent disable cannot be lost
        // between statements. Re-enables never touch the generation —
        // pre-disable credentials stay dead (DEC-mcp-server-006).
        let stmt = sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Postgres,
            r#"
            UPDATE client_app
            SET enabled = $1,
                mcp_token_generation = CASE
                    WHEN client_id = $2 AND enabled AND NOT $1
                    THEN mcp_token_generation + 1
                    ELSE mcp_token_generation
                END,
                updated_at = NOW()
            WHERE id = $3
            RETURNING *
            "#,
            [enabled.into(), MCP_CLIENT_ID.into(), id.into()],
        );
        let model = client_app::Entity::find()
            .from_raw_sql(stmt)
            .one(&*self.db)
            .await?
            .ok_or(CoreError::NotFound)?;
        Self::to_domain(&model)
    }

    async fn seed_mcp_client_app(&self, realm_id: &str) -> Result<ClientApp, CoreError> {
        let now = chrono::Utc::now();
        let redirect_uris = serde_json::to_value(MCP_LOOPBACK_REDIRECT_TEMPLATES)
            .map_err(|e| CoreError::BadRequest(format!("Invalid MCP redirect URIs: {e}")))?;
        let active_model = client_app::ActiveModel {
            id: sea_orm::Set(herald_domain::common::entities::generate_uuid_v7()),
            realm_id: sea_orm::Set(realm_id.to_string()),
            client_id: sea_orm::Set(MCP_CLIENT_ID.to_string()),
            name: sea_orm::Set("Herald MCP".to_string()),
            description: sea_orm::Set(Some(
                "Built-in read-only AI agent access client".to_string(),
            )),
            redirect_uris: sea_orm::Set(redirect_uris),
            allowed_origins: sea_orm::Set(serde_json::json!([])),
            email_verify_return_url: sea_orm::Set(None),
            password_reset_return_url: sea_orm::Set(None),
            browser_refresh_absolute_ttl_seconds: sea_orm::Set(2_592_000),
            is_first_party: sea_orm::Set(false),
            // AI agent access is opt-in: seeded disabled, enabled by the realm admin.
            enabled: sea_orm::Set(false),
            icon_url: sea_orm::Set(None),
            client_secret: sea_orm::Set(None),
            device_code_grant_enabled: sea_orm::Set(false),
            turnstile_enabled: sea_orm::Set(false),
            turnstile_site_key: sea_orm::Set(None),
            turnstile_secret_key: sea_orm::Set(None),
            mcp_token_generation: sea_orm::Set(0),
            phone_policy: sea_orm::Set(ClientPhonePolicy::Inherit.as_str().to_string()),
            allow_phone_read: sea_orm::Set(false),
            assignment_required: sea_orm::Set(false),
            require_mfa: sea_orm::Set(false),
            login_url: sea_orm::Set(None),
            default_locale: sea_orm::Set(None),
            created_at: sea_orm::Set(now.into()),
            updated_at: sea_orm::Set(now.into()),
        };
        let result = active_model
            .insert(&*self.db)
            .await
            .map_err(|e| unique_violation_or(e, "client_app_realm_client_idx"))?;
        Self::to_domain(&result)
    }
}

/// Maps a `(realm_id, client_id)` unique violation to Conflict (SQLSTATE 23505,
/// message fallback otherwise); other errors pass through.
fn unique_violation_or(error: sea_orm::DbErr, constraint: &str) -> CoreError {
    match &error {
        sea_orm::DbErr::Query(_) | sea_orm::DbErr::Exec(_) | sea_orm::DbErr::Conn(_) => {}
        _ => return CoreError::from(error),
    };
    if is_unique_constraint_violation(&error, constraint) {
        return CoreError::Conflict(
            "A client app with this client_id already exists in the realm".to_string(),
        );
    }
    CoreError::from(error)
}

/// SQLSTATE-23505 detection: driver error code, constraint-name/message fallback.
pub(crate) fn is_unique_constraint_violation(error: &sea_orm::DbErr, constraint: &str) -> bool {
    let sqlstate_hit = match error {
        sea_orm::DbErr::Query(runtime)
        | sea_orm::DbErr::Exec(runtime)
        | sea_orm::DbErr::Conn(runtime) => match runtime {
            sea_orm::RuntimeErr::SqlxError(err) => match err.as_ref() {
                sqlx::error::Error::Database(db) => db.code().as_deref() == Some("23505"),
                _ => false,
            },
            _ => false,
        },
        _ => false,
    };
    sqlstate_hit || error.to_string().contains(constraint)
}
