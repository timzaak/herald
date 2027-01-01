use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, EntityTrait, PaginatorTrait, QueryFilter,
    QueryOrder, QuerySelect, Statement, TransactionTrait,
};
use std::sync::Arc;

use herald_domain::common::entities::app_errors::CoreError;
use herald_domain::realm::validate_realm_id;
use herald_domain::realm::{
    CreateRealmRequest, ListRealmsFilters, PaginatedRealmsResponse, PaginationResponse, Realm,
    RealmRepository,
};
use herald_entity::realm;

pub struct PostgresRealmRepository {
    db: Arc<sea_orm::DatabaseConnection>,
}

impl PostgresRealmRepository {
    pub fn new(db: Arc<sea_orm::DatabaseConnection>) -> Self {
        Self { db }
    }

    fn to_domain(model: &realm::Model) -> Realm {
        Realm {
            id: model.id.clone(),
            name: model.name.clone(),
            description: model.description.clone(),
            created_at: model.created_at.into(),
            updated_at: model.updated_at.into(),
            // Reserved field: creation flows surface the initial admin via their own response shapes.
            admin_user: None,
        }
    }
}

impl RealmRepository for PostgresRealmRepository {
    async fn create_realm(&self, request: CreateRealmRequest) -> Result<Realm, CoreError> {
        let now = chrono::Utc::now();

        let realm_id = if let Some(custom_id) = &request.id {
            validate_realm_id(custom_id)?;

            match self.get_realm_by_id(custom_id).await {
                Ok(_) => {
                    return Err(CoreError::BadRequest(format!(
                        "Realm with ID '{}' already exists",
                        custom_id
                    )));
                }
                Err(CoreError::NotFound) => {}
                Err(e) => return Err(e),
            }

            custom_id.clone()
        } else {
            herald_domain::common::entities::generate_uuid_v7().to_string()
        };

        tracing::info!(
            realm_id_before_insert = ?realm_id,
            realm_name = %request.name,
            "realm_repository: About to insert into database"
        );

        let active_model = realm::ActiveModel {
            id: sea_orm::Set(realm_id.clone()),
            name: sea_orm::Set(request.name),
            description: sea_orm::Set(request.description),
            created_at: sea_orm::Set(now.into()),
            updated_at: sea_orm::Set(now.into()),
        };

        let result = active_model.insert(&*self.db).await?;

        tracing::info!(
            realm_id_after_insert = ?result.id,
            "realm_repository: Inserted into database"
        );

        Ok(Self::to_domain(&result))
    }

    async fn get_realm_by_id(&self, id: &str) -> Result<Realm, CoreError> {
        let result = realm::Entity::find_by_id(id.to_string())
            .one(&*self.db)
            .await?
            .ok_or(CoreError::NotFound)?;

        Ok(Self::to_domain(&result))
    }

    async fn get_realm_by_name(&self, name: &str) -> Result<Realm, CoreError> {
        let result = realm::Entity::find()
            .filter(realm::Column::Name.eq(name))
            .one(&*self.db)
            .await?
            .ok_or(CoreError::NotFound)?;

        Ok(Self::to_domain(&result))
    }

    async fn list_realms(&self) -> Result<Vec<Realm>, CoreError> {
        let results = realm::Entity::find().all(&*self.db).await?;

        Ok(results.iter().map(Self::to_domain).collect())
    }

    async fn list_realms_paginated(
        &self,
        filters: ListRealmsFilters,
    ) -> Result<PaginatedRealmsResponse, CoreError> {
        let page = filters.page;
        let page_size = filters.page_size.clamp(1, 100);
        let offset = page.saturating_mul(page_size);

        let mut query = realm::Entity::find();

        if let Some(realm_id) = &filters.accessible_realm_id {
            query = query.filter(realm::Column::Id.eq(realm_id));
        }

        if let Some(search_term) = &filters.search {
            use sea_orm::ExprTrait;
            let search_pattern = format!("%{}%", search_term);
            query = query.filter(
                realm::Column::Id
                    .like(&search_pattern)
                    .or(realm::Column::Name.like(&search_pattern)),
            );
        }

        let total = query.clone().count(&*self.db).await? as i64;

        let sort_by = filters.sort_by.as_deref().unwrap_or("created_at");
        let sort_order = filters.sort_order.as_deref().unwrap_or("desc");

        query = match sort_by {
            "id" | "realm_id" => {
                if sort_order == "asc" {
                    query.order_by_asc(realm::Column::Id)
                } else {
                    query.order_by_desc(realm::Column::Id)
                }
            }
            "name" => {
                if sort_order == "asc" {
                    query.order_by_asc(realm::Column::Name)
                } else {
                    query.order_by_desc(realm::Column::Name)
                }
            }
            "created_at" => {
                if sort_order == "asc" {
                    query.order_by_asc(realm::Column::CreatedAt)
                } else {
                    query.order_by_desc(realm::Column::CreatedAt)
                }
            }
            "updated_at" => {
                if sort_order == "asc" {
                    query.order_by_asc(realm::Column::UpdatedAt)
                } else {
                    query.order_by_desc(realm::Column::UpdatedAt)
                }
            }
            _ => query.order_by_desc(realm::Column::CreatedAt),
        };

        let results = query.limit(page_size).offset(offset).all(&*self.db).await?;

        let realms = results.iter().map(Self::to_domain).collect();

        let total_pages = if total == 0 {
            0
        } else {
            (total as u64).div_ceil(page_size)
        };

        Ok(PaginatedRealmsResponse {
            realms,
            pagination: PaginationResponse {
                page,
                page_size,
                total,
                total_pages,
            },
        })
    }

    async fn update_realm(
        &self,
        id: &str,
        name: String,
        description: Option<String>,
    ) -> Result<Realm, CoreError> {
        let mut active_model: realm::ActiveModel = realm::Entity::find_by_id(id.to_string())
            .one(&*self.db)
            .await?
            .ok_or(CoreError::NotFound)?
            .into();

        active_model.name = sea_orm::Set(name);
        active_model.description = sea_orm::Set(description);
        active_model.updated_at = sea_orm::Set(chrono::Utc::now().into());

        let result = active_model.update(&*self.db).await?;
        Ok(Self::to_domain(&result))
    }

    async fn delete_realm(&self, id: &str) -> Result<(), CoreError> {
        // Full wipe in one transaction, children before ON DELETE RESTRICT
        // parents — the per-table comments below carry the FK audit. Tables
        // without a realm_id column follow their parents via FK CASCADE.
        let txn = self.db.begin().await?;
        let backend = self.db.get_database_backend();

        for &sql in WIPE_TABLE_STATEMENTS {
            txn.execute_raw(Statement::from_sql_and_values(
                backend,
                sql,
                [id.to_string().into()],
            ))
            .await
            .map_err(|e| {
                tracing::error!(realm_id = %id, table_sql = %sql, error = %e, "realm wipe step failed");
                CoreError::InternalServerError(format!("Failed to delete realm data ({e})"))
            })?;
        }

        // The realm row last: FK cascades for the six realm-referencing
        // tables fire here (their rows are already gone — no-ops).
        realm::Entity::delete_by_id(id.to_string())
            .exec(&txn)
            .await
            .map_err(|e| {
                tracing::error!(realm_id = %id, error = %e, "realm row delete failed");
                CoreError::InternalServerError(format!("Failed to delete realm row ({e})"))
            })?;

        txn.commit().await?;
        tracing::info!(
            realm_id = %id,
            tables = WIPE_TOTAL_TABLES,
            "realm and all realm-scoped data deleted"
        );
        Ok(())
    }
}

/// FK-safe ordered wipes for every realm-scoped table (regenerate from
/// `app/migrations/*.sql`; table names static — only `realm_id` is bound).
/// `oidc_signing_key` is platform-level and deliberately untouched.
const WIPE_TABLE_STATEMENTS: &[&str] = &[
    // Enterprise Identity Center (0017): tasks -> links -> configs; SAML runtime -> SP/IdP certs; assignments -> group members -> groups
    "DELETE FROM eic_scim_outbound_tasks WHERE realm_id = $1",
    "DELETE FROM eic_scim_user_links WHERE realm_id = $1",
    "DELETE FROM eic_scim_outbound_configs WHERE realm_id = $1",
    "DELETE FROM eic_saml_request_replays WHERE realm_id = $1",
    "DELETE FROM eic_saml_authn_transactions WHERE realm_id = $1",
    "DELETE FROM eic_saml_disclosure_grants WHERE realm_id = $1",
    "DELETE FROM eic_saml_subjects WHERE realm_id = $1",
    "DELETE FROM eic_saml_sp_apps WHERE realm_id = $1",
    "DELETE FROM eic_saml_idp_certificates WHERE realm_id = $1",
    "DELETE FROM eic_app_assignments WHERE realm_id = $1",
    "DELETE FROM eic_employee_group_members WHERE realm_id = $1",
    "DELETE FROM eic_employee_groups WHERE realm_id = $1",
    // Outbound webhooks: delivery → event → subscription (delivery RESTRICTs both)
    "DELETE FROM outbound_delivery WHERE realm_id = $1",
    "DELETE FROM outbound_event WHERE realm_id = $1",
    "DELETE FROM webhook_subscription WHERE realm_id = $1",
    // External MCP resources: grants before resources
    "DELETE FROM external_resource_grant WHERE realm_id = $1",
    "DELETE FROM external_mcp_resource WHERE realm_id = $1",
    // Realm-scoped audit history (compliance wipe)
    "DELETE FROM audit_events WHERE realm_id = $1",
    // Realm configuration surfaces
    "DELETE FROM custom_domain_mapping WHERE realm_id = $1",
    "DELETE FROM email_verification_code WHERE realm_id = $1",
    "DELETE FROM email_templates WHERE realm_id = $1",
    "DELETE FROM oauth_provider_config WHERE realm_id = $1",
    "DELETE FROM idempotency_keys WHERE realm_id = $1",
    "DELETE FROM realm_config WHERE realm_id = $1",
    // Billing core (payment rows before attempts parents cascade fine; RESTRICT targets are account-facing)
    "DELETE FROM payment_event WHERE realm_id = $1",
    "DELETE FROM payment_refunds WHERE realm_id = $1",
    "DELETE FROM payment_attempts WHERE realm_id = $1",
    "DELETE FROM invoice_number_counter WHERE realm_id = $1",
    // Legal: consent RESTRICTs agreement_version
    "DELETE FROM user_agreement_consent WHERE realm_id = $1",
    "DELETE FROM legal_agreement_draft WHERE realm_id = $1",
    "DELETE FROM legal_agreement_version WHERE realm_id = $1",
    // User-scoped data
    "DELETE FROM user_attribute_value WHERE realm_id = $1",
    "DELETE FROM user_attribute_definition WHERE realm_id = $1",
    "DELETE FROM user_client_grant WHERE realm_id = $1",
    "DELETE FROM user_passkey_credential WHERE realm_id = $1",
    "DELETE FROM profile WHERE realm_id = $1",
    // Points: RESTRICT chain bottom-up (records→ledger, allocations/quota/
    // schedules/transactions→events/rules→buckets+pem, wallets→buckets).
    "DELETE FROM points_grant_records WHERE realm_id = $1",
    "DELETE FROM points_consumption_allocations WHERE realm_id = $1",
    "DELETE FROM points_quota_entitlements WHERE realm_id = $1",
    "DELETE FROM points_grant_schedules WHERE realm_id = $1",
    "DELETE FROM points_transactions WHERE realm_id = $1",
    "DELETE FROM points_revocation_records WHERE realm_id = $1",
    "DELETE FROM points_credit_ledger WHERE realm_id = $1",
    "DELETE FROM points_distribution_events WHERE realm_id = $1",
    "DELETE FROM points_distribution_rules WHERE realm_id = $1",
    "DELETE FROM points_wallets WHERE realm_id = $1",
    "DELETE FROM credit_bucket_client_apps WHERE realm_id = $1",
    "DELETE FROM credit_buckets WHERE realm_id = $1",
    // Subscriptions RESTRICT account; rules/events RESTRICT provider_entitlement_mappings
    "DELETE FROM subscription_history WHERE realm_id = $1",
    "DELETE FROM subscription WHERE realm_id = $1",
    "DELETE FROM provider_entitlement_mappings WHERE realm_id = $1",
    "DELETE FROM provider WHERE realm_id = $1",
    // Invoices cascade from realm, deleted explicitly for a visible wipe set
    "DELETE FROM invoice WHERE realm_id = $1",
    "DELETE FROM invoice_seller_config WHERE realm_id = $1",
    "DELETE FROM credit_note WHERE realm_id = $1",
    // Organizations RESTRICT client_app; org_memberships.role_id NO ACTION roles → orgs before both
    "DELETE FROM organizations WHERE realm_id = $1",
    // client_api_keys RESTRICT client_app
    "DELETE FROM client_api_keys WHERE realm_id = $1",
    "DELETE FROM role_policies WHERE realm_id = $1",
    "DELETE FROM user_roles WHERE realm_id = $1",
    "DELETE FROM permissions WHERE realm_id = $1",
    "DELETE FROM roles WHERE realm_id = $1",
    "DELETE FROM user_totp_config WHERE realm_id = $1",
    // account after its RESTRICT children (subscription, points_distribution_events) and scope rows
    "DELETE FROM account WHERE realm_id = $1",
    // client_app last among tables (RESTRICTed by organizations/client_api_keys/credit_bucket_client_apps)
    "DELETE FROM client_app WHERE realm_id = $1",
];

const WIPE_TOTAL_TABLES: usize = WIPE_TABLE_STATEMENTS.len() + 1;
