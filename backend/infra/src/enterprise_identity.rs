use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Utc};
use herald_domain::enterprise_identity::{
    DenialReason, EnterpriseIdentityError, EnterpriseProtocol, IssuedScimToken,
    OrgIdentityConnection, OrgIdentityLink, ScimAuthContext, ScimConnectionConfig,
    ScimEqualityFilter, ScimGroupRecord, ScimTokenMetadata, ScimUserRecord,
    ensure_login_method_exclusive, normalize_email,
};
use herald_domain::organization::{ORG_TIER_ADMIN, ORG_TIER_MEMBER, ORG_TIER_OWNER};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct EnterpriseAppSummary {
    pub client_app_id: Uuid,
    pub client_id: String,
    pub name: String,
    pub enabled: bool,
    pub org_count: i64,
}

#[derive(Debug, Clone)]
pub struct EnterpriseOrgSummary {
    pub org_id: Uuid,
    pub external_id: String,
    pub name: Option<String>,
    pub client_id: String,
}

#[derive(Debug, Clone)]
pub struct ScimUserUpsertResult {
    pub user: ScimUserRecord,
    pub created: bool,
    pub group_ids: Vec<Uuid>,
}

#[derive(Debug, Clone)]
pub struct ScimGroupUpsertResult {
    pub group: ScimGroupRecord,
    pub created: bool,
    pub member_ids: Vec<Uuid>,
    pub affected_user_ids: Vec<Uuid>,
}

#[derive(Debug, Clone)]
pub struct ScimUserInput {
    pub external_id: Option<String>,
    pub user_name: String,
    pub directory_email: Option<String>,
    pub display_name: Option<String>,
    pub active: bool,
}

#[derive(Clone)]
pub struct PostgresEnterpriseIdentityRepository {
    pool: PgPool,
    token_pepper: String,
}

impl PostgresEnterpriseIdentityRepository {
    pub fn new(pool: PgPool, token_pepper: String) -> Self {
        Self { pool, token_pepper }
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    fn hash_scim_token(&self, token: &str) -> Vec<u8> {
        let mut hasher = Sha256::new();
        hasher.update(self.token_pepper.as_bytes());
        hasher.update(b":scim:");
        hasher.update(token.as_bytes());
        hasher.finalize().to_vec()
    }

    fn generate_scim_token() -> Result<(String, String), EnterpriseIdentityError> {
        let mut buf = [0u8; 32];
        getrandom::fill(&mut buf)
            .map_err(|e| EnterpriseIdentityError::Database(format!("rng failed: {e}")))?;
        let token = format!("hld_scim_{}", URL_SAFE_NO_PAD.encode(buf));
        let prefix = token.chars().take(16).collect::<String>();
        Ok((token, prefix))
    }

    pub async fn list_apps(
        &self,
        realm_id: &str,
    ) -> Result<Vec<EnterpriseAppSummary>, EnterpriseIdentityError> {
        let rows: Vec<(Uuid, String, String, bool, i64)> = sqlx::query_as(
            r#"
            SELECT c.id, c.client_id, c.name, c.enabled,
                   COUNT(o.id)::bigint AS org_count
            FROM client_app c
            LEFT JOIN organizations o
              ON o.client_app_id = c.id AND o.realm_id = c.realm_id
            WHERE c.realm_id = $1
            GROUP BY c.id, c.client_id, c.name, c.enabled
            ORDER BY c.created_at ASC
            "#,
        )
        .bind(realm_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_db_err)?;

        Ok(rows
            .into_iter()
            .map(
                |(client_app_id, client_id, name, enabled, org_count)| EnterpriseAppSummary {
                    client_app_id,
                    client_id,
                    name,
                    enabled,
                    org_count,
                },
            )
            .collect())
    }

    pub async fn list_orgs(
        &self,
        realm_id: &str,
        client_app_id: Uuid,
    ) -> Result<Option<Vec<EnterpriseOrgSummary>>, EnterpriseIdentityError> {
        let app: Option<(String,)> =
            sqlx::query_as("SELECT client_id FROM client_app WHERE id = $1 AND realm_id = $2")
                .bind(client_app_id)
                .bind(realm_id)
                .fetch_optional(&self.pool)
                .await
                .map_err(map_db_err)?;
        let Some((client_id,)) = app else {
            return Ok(None);
        };

        let rows: Vec<(Uuid, String, Option<String>)> = sqlx::query_as(
            r#"
            SELECT id, external_id, name
            FROM organizations
            WHERE realm_id = $1 AND client_app_id = $2
            ORDER BY created_at ASC
            "#,
        )
        .bind(realm_id)
        .bind(client_app_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_db_err)?;

        Ok(Some(
            rows.into_iter()
                .map(|(org_id, external_id, name)| EnterpriseOrgSummary {
                    org_id,
                    external_id,
                    name,
                    client_id: client_id.clone(),
                })
                .collect(),
        ))
    }

    pub async fn find_org_scope(
        &self,
        realm_id: &str,
        client_app_id: Uuid,
        org_id: Uuid,
    ) -> Result<Option<EnterpriseOrgSummary>, EnterpriseIdentityError> {
        let row: Option<(Uuid, String, Option<String>, String)> = sqlx::query_as(
            r#"
            SELECT o.id, o.external_id, o.name, c.client_id
            FROM organizations o
            JOIN client_app c ON c.id = o.client_app_id
            WHERE o.id = $1 AND o.realm_id = $2 AND o.client_app_id = $3 AND c.enabled = TRUE
            "#,
        )
        .bind(org_id)
        .bind(realm_id)
        .bind(client_app_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_db_err)?;

        Ok(row.map(
            |(org_id, external_id, name, client_id)| EnterpriseOrgSummary {
                org_id,
                external_id,
                name,
                client_id,
            },
        ))
    }

    pub async fn find_org_for_login(
        &self,
        realm_id: &str,
        org_id: Uuid,
        oauth_client_id: Option<&str>,
    ) -> Result<Option<(Uuid, String, Option<String>, String)>, EnterpriseIdentityError> {
        let row: Option<(Uuid, String, Option<String>, String)> = if let Some(cid) = oauth_client_id
        {
            sqlx::query_as(
                r#"
                SELECT o.client_app_id, o.external_id, o.name, c.client_id
                FROM organizations o
                JOIN client_app c ON c.id = o.client_app_id
                WHERE o.id = $1 AND o.realm_id = $2 AND c.client_id = $3 AND c.enabled = TRUE
                "#,
            )
            .bind(org_id)
            .bind(realm_id)
            .bind(cid)
            .fetch_optional(&self.pool)
            .await
            .map_err(map_db_err)?
        } else {
            sqlx::query_as(
                r#"
                SELECT o.client_app_id, o.external_id, o.name, c.client_id
                FROM organizations o
                JOIN client_app c ON c.id = o.client_app_id
                WHERE o.id = $1 AND o.realm_id = $2 AND c.enabled = TRUE
                "#,
            )
            .bind(org_id)
            .bind(realm_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(map_db_err)?
        };
        Ok(row)
    }

    pub async fn list_connections(
        &self,
        realm_id: &str,
        client_app_id: Uuid,
        org_id: Uuid,
    ) -> Result<Vec<OrgIdentityConnection>, EnterpriseIdentityError> {
        let rows: Vec<ConnectionRow> = sqlx::query_as(
            r#"
            SELECT id, realm_id, client_app_id, org_id, protocol, enabled, paused,
                   config_json, secret_ciphertext, secret_key_version, version,
                   created_at, updated_at
            FROM org_identity_connections
            WHERE realm_id = $1 AND client_app_id = $2 AND org_id = $3
            ORDER BY protocol ASC
            "#,
        )
        .bind(realm_id)
        .bind(client_app_id)
        .bind(org_id)
        .fetch_all(&self.pool)
        .await
        .map_err(map_db_err)?;

        rows.into_iter().map(row_to_connection).collect()
    }

    pub async fn get_connection(
        &self,
        realm_id: &str,
        org_id: Uuid,
        protocol: EnterpriseProtocol,
    ) -> Result<Option<OrgIdentityConnection>, EnterpriseIdentityError> {
        let row: Option<ConnectionRow> = sqlx::query_as(
            r#"
            SELECT id, realm_id, client_app_id, org_id, protocol, enabled, paused,
                   config_json, secret_ciphertext, secret_key_version, version,
                   created_at, updated_at
            FROM org_identity_connections
            WHERE realm_id = $1 AND org_id = $2 AND protocol = $3
            "#,
        )
        .bind(realm_id)
        .bind(org_id)
        .bind(protocol.as_str())
        .fetch_optional(&self.pool)
        .await
        .map_err(map_db_err)?;

        row.map(row_to_connection).transpose()
    }

    pub async fn upsert_connection(
        &self,
        realm_id: &str,
        client_app_id: Uuid,
        org_id: Uuid,
        protocol: EnterpriseProtocol,
        config_json: serde_json::Value,
        secret_ciphertext: Option<Vec<u8>>,
        keep_existing_secret_if_none: bool,
        expected_version: Option<i32>,
    ) -> Result<OrgIdentityConnection, EnterpriseIdentityError> {
        let mut tx = self.pool.begin().await.map_err(map_db_err)?;
        lock_org(&mut tx, realm_id, client_app_id, org_id).await?;

        let existing: Option<ExistingConnectionRow> = sqlx::query_as(
            r#"
                SELECT id, version, enabled, paused, config_json, secret_ciphertext
                FROM org_identity_connections
                WHERE org_id = $1 AND protocol = $2
                "#,
        )
        .bind(org_id)
        .bind(protocol.as_str())
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_db_err)?;

        let row: ConnectionRow =
            if let Some((id, version, _enabled, _paused, old_cfg, old_secret)) = existing {
                if let Some(expected) = expected_version
                    && expected != version
                {
                    return Err(EnterpriseIdentityError::VersionConflict);
                }
                let merged_cfg = if protocol == EnterpriseProtocol::Scim {
                    let ever_enabled = old_cfg
                        .get("everEnabled")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let mut next = config_json;
                    if let Some(obj) = next.as_object_mut() {
                        obj.insert(
                            "everEnabled".to_string(),
                            serde_json::Value::Bool(ever_enabled),
                        );
                    }
                    next
                } else {
                    config_json
                };
                let next_secret = if keep_existing_secret_if_none && secret_ciphertext.is_none() {
                    old_secret
                } else {
                    secret_ciphertext
                };
                sqlx::query_as(
                    r#"
                UPDATE org_identity_connections
                SET config_json = $1,
                    secret_ciphertext = $2,
                    version = version + 1,
                    updated_at = CURRENT_TIMESTAMP
                WHERE id = $3
                RETURNING id, realm_id, client_app_id, org_id, protocol, enabled, paused,
                          config_json, secret_ciphertext, secret_key_version, version,
                          created_at, updated_at
                "#,
                )
                .bind(merged_cfg)
                .bind(next_secret)
                .bind(id)
                .fetch_one(&mut *tx)
                .await
                .map_err(map_db_err)?
            } else {
                if let Some(expected) = expected_version
                    && expected != 0
                {
                    return Err(EnterpriseIdentityError::VersionConflict);
                }
                sqlx::query_as(
                    r#"
                INSERT INTO org_identity_connections (
                    realm_id, client_app_id, org_id, protocol, enabled, paused,
                    config_json, secret_ciphertext
                )
                VALUES ($1, $2, $3, $4, FALSE, FALSE, $5, $6)
                RETURNING id, realm_id, client_app_id, org_id, protocol, enabled, paused,
                          config_json, secret_ciphertext, secret_key_version, version,
                          created_at, updated_at
                "#,
                )
                .bind(realm_id)
                .bind(client_app_id)
                .bind(org_id)
                .bind(protocol.as_str())
                .bind(config_json)
                .bind(secret_ciphertext)
                .fetch_one(&mut *tx)
                .await
                .map_err(map_db_err)?
            };

        tx.commit().await.map_err(map_db_err)?;
        row_to_connection(row)
    }

    pub async fn set_connection_enabled(
        &self,
        realm_id: &str,
        client_app_id: Uuid,
        org_id: Uuid,
        protocol: EnterpriseProtocol,
        enabled: bool,
    ) -> Result<OrgIdentityConnection, EnterpriseIdentityError> {
        let mut tx = self.pool.begin().await.map_err(map_db_err)?;
        lock_org(&mut tx, realm_id, client_app_id, org_id).await?;

        if enabled && let Some(other) = protocol.conflicting_login_method() {
            let other_enabled: Option<(bool,)> = sqlx::query_as(
                "SELECT enabled FROM org_identity_connections WHERE org_id = $1 AND protocol = $2",
            )
            .bind(org_id)
            .bind(other.as_str())
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_db_err)?;
            ensure_login_method_exclusive(protocol, other_enabled.is_some_and(|(is_en,)| is_en))?;
        }

        let current: Option<(Uuid, serde_json::Value)> = sqlx::query_as(
            "SELECT id, config_json FROM org_identity_connections WHERE org_id = $1 AND protocol = $2",
        )
        .bind(org_id)
        .bind(protocol.as_str())
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_db_err)?;

        let Some((id, mut cfg)) = current else {
            return Err(EnterpriseIdentityError::NotFound);
        };

        if protocol == EnterpriseProtocol::Scim && enabled {
            if let Some(obj) = cfg.as_object_mut() {
                obj.insert("everEnabled".to_string(), serde_json::Value::Bool(true));
            } else {
                cfg = serde_json::json!({ "everEnabled": true, "stableIdSource": "externalId" });
            }
        }

        let row: ConnectionRow = sqlx::query_as(
            r#"
            UPDATE org_identity_connections
            SET enabled = $1,
                paused = CASE WHEN $1 = TRUE THEN paused ELSE paused END,
                config_json = $2,
                version = version + 1,
                updated_at = CURRENT_TIMESTAMP
            WHERE id = $3
            RETURNING id, realm_id, client_app_id, org_id, protocol, enabled, paused,
                      config_json, secret_ciphertext, secret_key_version, version,
                      created_at, updated_at
            "#,
        )
        .bind(enabled)
        .bind(cfg)
        .bind(id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_db_err)?;

        tx.commit().await.map_err(map_db_err)?;
        row_to_connection(row)
    }

    pub async fn set_scim_paused(
        &self,
        realm_id: &str,
        client_app_id: Uuid,
        org_id: Uuid,
        paused: bool,
    ) -> Result<OrgIdentityConnection, EnterpriseIdentityError> {
        let mut tx = self.pool.begin().await.map_err(map_db_err)?;
        lock_org(&mut tx, realm_id, client_app_id, org_id).await?;

        let row: Option<ConnectionRow> = sqlx::query_as(
            r#"
            UPDATE org_identity_connections
            SET paused = $1,
                version = version + 1,
                updated_at = CURRENT_TIMESTAMP
            WHERE org_id = $2 AND protocol = 'scim'
            RETURNING id, realm_id, client_app_id, org_id, protocol, enabled, paused,
                      config_json, secret_ciphertext, secret_key_version, version,
                      created_at, updated_at
            "#,
        )
        .bind(paused)
        .bind(org_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_db_err)?;

        let Some(row) = row else {
            return Err(EnterpriseIdentityError::NotFound);
        };
        tx.commit().await.map_err(map_db_err)?;
        row_to_connection(row)
    }

    pub async fn delete_connection(
        &self,
        realm_id: &str,
        client_app_id: Uuid,
        org_id: Uuid,
        protocol: EnterpriseProtocol,
    ) -> Result<Vec<Uuid>, EnterpriseIdentityError> {
        let mut tx = self.pool.begin().await.map_err(map_db_err)?;
        let owner_user_id = lock_org(&mut tx, realm_id, client_app_id, org_id).await?;

        let exists: Option<(Uuid,)> = sqlx::query_as(
            "SELECT id FROM org_identity_connections WHERE org_id = $1 AND protocol = $2",
        )
        .bind(org_id)
        .bind(protocol.as_str())
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_db_err)?;
        if exists.is_none() {
            return Err(EnterpriseIdentityError::NotFound);
        }

        let mut affected_users = Vec::new();
        if protocol == EnterpriseProtocol::Scim {
            let protected_violated: (bool,) = sqlx::query_as(
                r#"
                SELECT EXISTS (
                    SELECT 1
                    FROM org_memberships m
                    JOIN roles r ON r.id = m.role_id
                    WHERE m.org_id = $1
                      AND m.scim_source = TRUE
                      AND m.manual_source = FALSE
                      AND (m.user_id = $2 OR r.name IN ($3, $4))
                )
                "#,
            )
            .bind(org_id)
            .bind(owner_user_id)
            .bind(ORG_TIER_OWNER)
            .bind(ORG_TIER_ADMIN)
            .fetch_one(&mut *tx)
            .await
            .map_err(map_db_err)?;
            if protected_violated.0 {
                return Err(EnterpriseIdentityError::OrgAdminProtectionViolated);
            }

            let withdrawn: Vec<(Uuid,)> = sqlx::query_as(
                r#"
                DELETE FROM org_memberships
                WHERE org_id = $1 AND scim_source = TRUE AND manual_source = FALSE
                RETURNING user_id
                "#,
            )
            .bind(org_id)
            .fetch_all(&mut *tx)
            .await
            .map_err(map_db_err)?;
            affected_users.extend(withdrawn.into_iter().map(|(uid,)| uid));

            let cleared: Vec<(Uuid,)> = sqlx::query_as(
                r#"
                UPDATE org_memberships
                SET scim_source = FALSE, updated_at = CURRENT_TIMESTAMP
                WHERE org_id = $1 AND scim_source = TRUE AND manual_source = TRUE
                RETURNING user_id
                "#,
            )
            .bind(org_id)
            .fetch_all(&mut *tx)
            .await
            .map_err(map_db_err)?;
            affected_users.extend(cleared.into_iter().map(|(uid,)| uid));
        }

        sqlx::query("DELETE FROM org_identity_connections WHERE org_id = $1 AND protocol = $2")
            .bind(org_id)
            .bind(protocol.as_str())
            .execute(&mut *tx)
            .await
            .map_err(map_db_err)?;

        tx.commit().await.map_err(map_db_err)?;
        Ok(affected_users)
    }

    pub async fn is_scim_ever_enabled(
        &self,
        org_id: Uuid,
    ) -> Result<bool, EnterpriseIdentityError> {
        let row: Option<(bool, serde_json::Value)> = sqlx::query_as(
            "SELECT enabled, config_json FROM org_identity_connections WHERE org_id = $1 AND protocol = 'scim'",
        )
        .bind(org_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_db_err)?;

        if let Some((enabled, cfg)) = row {
            if enabled {
                return Ok(true);
            }
            if cfg
                .get("everEnabled")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub async fn get_enabled_login_connection(
        &self,
        realm_id: &str,
        org_id: Uuid,
    ) -> Result<Option<OrgIdentityConnection>, EnterpriseIdentityError> {
        let row: Option<ConnectionRow> = sqlx::query_as(
            r#"
            SELECT id, realm_id, client_app_id, org_id, protocol, enabled, paused,
                   config_json, secret_ciphertext, secret_key_version, version,
                   created_at, updated_at
            FROM org_identity_connections
            WHERE realm_id = $1 AND org_id = $2
              AND enabled = TRUE AND protocol IN ('saml', 'ldap')
            "#,
        )
        .bind(realm_id)
        .bind(org_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_db_err)?;

        row.map(row_to_connection).transpose()
    }

    pub async fn get_active_scim_token_meta(
        &self,
        org_id: Uuid,
    ) -> Result<Option<ScimTokenMetadata>, EnterpriseIdentityError> {
        let row: Option<ScimTokenMetadataRow> = sqlx::query_as(
            r#"
            SELECT id, connection_id, token_prefix, status, last_used_at, revoked_at, created_at
            FROM org_scim_tokens
            WHERE org_id = $1 AND status = 'active'
            "#,
        )
        .bind(org_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_db_err)?;

        Ok(row.map(
            |(id, connection_id, token_prefix, status, last_used_at, revoked_at, created_at)| {
                ScimTokenMetadata {
                    id,
                    connection_id,
                    token_prefix,
                    status,
                    last_used_at,
                    revoked_at,
                    created_at,
                }
            },
        ))
    }

    pub async fn rotate_scim_token(
        &self,
        realm_id: &str,
        client_app_id: Uuid,
        org_id: Uuid,
        created_by: Option<Uuid>,
    ) -> Result<IssuedScimToken, EnterpriseIdentityError> {
        let mut tx = self.pool.begin().await.map_err(map_db_err)?;
        lock_org(&mut tx, realm_id, client_app_id, org_id).await?;

        let conn: Option<(Uuid,)> = sqlx::query_as(
            "SELECT id FROM org_identity_connections WHERE org_id = $1 AND protocol = 'scim'",
        )
        .bind(org_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_db_err)?;

        let connection_id = if let Some((id,)) = conn {
            id
        } else {
            let cfg = serde_json::to_value(ScimConnectionConfig::default())
                .unwrap_or_else(|_| serde_json::json!({}));
            let inserted: (Uuid,) = sqlx::query_as(
                r#"
                INSERT INTO org_identity_connections (realm_id, client_app_id, org_id, protocol, enabled, paused, config_json)
                VALUES ($1, $2, $3, 'scim', FALSE, FALSE, $4)
                RETURNING id
                "#,
            )
            .bind(realm_id)
            .bind(client_app_id)
            .bind(org_id)
            .bind(cfg)
            .fetch_one(&mut *tx)
            .await
            .map_err(map_db_err)?;
            inserted.0
        };

        sqlx::query(
            r#"
            UPDATE org_scim_tokens
            SET status = 'revoked', revoked_at = CURRENT_TIMESTAMP
            WHERE connection_id = $1 AND status = 'active'
            "#,
        )
        .bind(connection_id)
        .execute(&mut *tx)
        .await
        .map_err(map_db_err)?;

        let (plaintext, prefix) = Self::generate_scim_token()?;
        let digest = self.hash_scim_token(&plaintext);
        let (created_at,): (DateTime<Utc>,) = sqlx::query_as(
            r#"
            INSERT INTO org_scim_tokens (
                connection_id, realm_id, org_id, token_prefix, token_sha256, status, created_by
            )
            VALUES ($1, $2, $3, $4, $5, 'active', $6)
            RETURNING created_at
            "#,
        )
        .bind(connection_id)
        .bind(realm_id)
        .bind(org_id)
        .bind(&prefix)
        .bind(digest)
        .bind(created_by)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_db_err)?;

        tx.commit().await.map_err(map_db_err)?;
        Ok(IssuedScimToken {
            token: plaintext,
            token_prefix: prefix,
            created_at,
        })
    }

    pub async fn revoke_scim_token(
        &self,
        realm_id: &str,
        client_app_id: Uuid,
        org_id: Uuid,
    ) -> Result<bool, EnterpriseIdentityError> {
        let mut tx = self.pool.begin().await.map_err(map_db_err)?;
        lock_org(&mut tx, realm_id, client_app_id, org_id).await?;

        let result = sqlx::query(
            r#"
            UPDATE org_scim_tokens
            SET status = 'revoked', revoked_at = CURRENT_TIMESTAMP
            WHERE realm_id = $1 AND org_id = $2 AND status = 'active'
            "#,
        )
        .bind(realm_id)
        .bind(org_id)
        .execute(&mut *tx)
        .await
        .map_err(map_db_err)?;

        tx.commit().await.map_err(map_db_err)?;
        Ok(result.rows_affected() > 0)
    }

    pub async fn authenticate_scim_bearer(
        &self,
        realm_id: &str,
        org_id: Uuid,
        token: &str,
    ) -> Result<Option<ScimAuthContext>, EnterpriseIdentityError> {
        let digest = self.hash_scim_token(token);
        let row: Option<(Uuid, Uuid, String, Uuid, Uuid, bool, bool)> = sqlx::query_as(
            r#"
            SELECT t.id, t.connection_id, t.realm_id, c.client_app_id, t.org_id, c.enabled, c.paused
            FROM org_scim_tokens t
            JOIN org_identity_connections c ON c.id = t.connection_id
            WHERE t.token_sha256 = $1
              AND t.status = 'active'
              AND t.realm_id = $2
              AND t.org_id = $3
            "#,
        )
        .bind(digest)
        .bind(realm_id)
        .bind(org_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_db_err)?;

        Ok(row.map(
            |(token_id, connection_id, realm_id, client_app_id, org_id, enabled, paused)| {
                ScimAuthContext {
                    token_id,
                    connection_id,
                    realm_id,
                    client_app_id,
                    org_id,
                    enabled,
                    paused,
                }
            },
        ))
    }

    pub async fn touch_scim_token_last_used(&self, token_id: Uuid) {
        let _ = sqlx::query(
            "UPDATE org_scim_tokens SET last_used_at = CURRENT_TIMESTAMP WHERE id = $1",
        )
        .bind(token_id)
        .execute(&self.pool)
        .await;
    }

    pub async fn is_denied(
        &self,
        org_id: Uuid,
        external_subject: Option<&str>,
        user_id: Option<Uuid>,
    ) -> Result<bool, EnterpriseIdentityError> {
        let row: (bool,) = sqlx::query_as(
            r#"
            SELECT EXISTS (
                SELECT 1
                FROM org_identity_denials
                WHERE org_id = $1
                  AND (
                    ($2::text IS NOT NULL AND external_subject = $2)
                    OR ($3::uuid IS NOT NULL AND user_id = $3)
                  )
            )
            "#,
        )
        .bind(org_id)
        .bind(external_subject)
        .bind(user_id)
        .fetch_one(&self.pool)
        .await
        .map_err(map_db_err)?;
        Ok(row.0)
    }

    pub async fn has_any_denial_records(
        &self,
        org_id: Uuid,
    ) -> Result<bool, EnterpriseIdentityError> {
        let row: (bool,) =
            sqlx::query_as("SELECT EXISTS (SELECT 1 FROM org_identity_denials WHERE org_id = $1)")
                .bind(org_id)
                .fetch_one(&self.pool)
                .await
                .map_err(map_db_err)?;
        Ok(row.0)
    }

    pub async fn find_link_by_subject(
        &self,
        org_id: Uuid,
        protocol: EnterpriseProtocol,
        external_subject: &str,
    ) -> Result<Option<OrgIdentityLink>, EnterpriseIdentityError> {
        let row: Option<IdentityLinkRow> = sqlx::query_as(
            r#"
            SELECT id, realm_id, client_app_id, org_id, protocol, external_subject,
                   user_id, email_at_link, display_name, created_at, updated_at
            FROM org_identity_links
            WHERE org_id = $1 AND protocol = $2 AND external_subject = $3
            "#,
        )
        .bind(org_id)
        .bind(protocol.as_str())
        .bind(external_subject)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_db_err)?;

        row.map(row_to_identity_link).transpose()
    }

    pub async fn create_identity_link(
        &self,
        realm_id: &str,
        client_app_id: Uuid,
        org_id: Uuid,
        protocol: EnterpriseProtocol,
        external_subject: &str,
        user_id: Uuid,
        email_at_link: Option<&str>,
        display_name: Option<&str>,
    ) -> Result<OrgIdentityLink, EnterpriseIdentityError> {
        let mut tx = self.pool.begin().await.map_err(map_db_err)?;
        lock_org(&mut tx, realm_id, client_app_id, org_id).await?;

        let denied: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM org_identity_denials WHERE org_id = $1 AND (user_id = $2 OR external_subject = $3))",
        ).bind(org_id).bind(user_id).bind(external_subject).fetch_one(&mut *tx).await.map_err(map_db_err)?;
        if denied {
            return Err(EnterpriseIdentityError::IdentityLinkConflict);
        }

        let existing_subject: Option<(Uuid,)> = sqlx::query_as(
            "SELECT user_id FROM org_identity_links WHERE org_id = $1 AND protocol = $2 AND external_subject = $3",
        )
        .bind(org_id)
        .bind(protocol.as_str())
        .bind(external_subject)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_db_err)?;
        if let Some((linked_uid,)) = existing_subject
            && linked_uid != user_id
        {
            return Err(EnterpriseIdentityError::IdentityLinkConflict);
        }

        let existing_user: Option<(String,)> = sqlx::query_as(
            "SELECT external_subject FROM org_identity_links WHERE org_id = $1 AND protocol = $2 AND user_id = $3",
        )
        .bind(org_id)
        .bind(protocol.as_str())
        .bind(user_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_db_err)?;
        if let Some((linked_subj,)) = existing_user
            && linked_subj != external_subject
        {
            return Err(EnterpriseIdentityError::IdentityLinkConflict);
        }

        let row: IdentityLinkRow = sqlx::query_as(
            r#"
            INSERT INTO org_identity_links (
                realm_id, client_app_id, org_id, protocol, external_subject,
                user_id, email_at_link, display_name
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
            ON CONFLICT (org_id, protocol, external_subject)
            DO UPDATE SET updated_at = CURRENT_TIMESTAMP
            RETURNING id, realm_id, client_app_id, org_id, protocol, external_subject,
                      user_id, email_at_link, display_name, created_at, updated_at
            "#,
        )
        .bind(realm_id)
        .bind(client_app_id)
        .bind(org_id)
        .bind(protocol.as_str())
        .bind(external_subject)
        .bind(user_id)
        .bind(email_at_link)
        .bind(display_name)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_db_err)?;

        let directory_user = matching_scim_user(&mut *tx, org_id, external_subject).await?;
        if let Some(ref u) = directory_user
            && (!u.active
                || u.linked_user_id.is_some_and(|id| id != user_id)
                || (u.pending_link_conflict && u.directory_email.as_deref() != email_at_link))
        {
            return Err(EnterpriseIdentityError::IdentityLinkConflict);
        }
        if let Some(u) = directory_user.filter(|u| u.pending_link_conflict) {
            let scim_user_id = u.id;
            sqlx::query(
                r#"
                UPDATE org_scim_users
                SET linked_user_id = $1, pending_link_conflict = FALSE, updated_at = CURRENT_TIMESTAMP
                WHERE id = $2
                "#,
            )
            .bind(user_id)
            .bind(scim_user_id)
            .execute(&mut *tx)
            .await
            .map_err(map_db_err)?;

            let client_id: (String,) =
                sqlx::query_as("SELECT client_id FROM client_app WHERE id = $1")
                    .bind(client_app_id)
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(map_db_err)?;
            recompute_scim_membership_for_user(
                &mut tx,
                realm_id,
                &client_id.0,
                org_id,
                scim_user_id,
                user_id,
            )
            .await?;
        }

        tx.commit().await.map_err(map_db_err)?;
        row_to_identity_link(row)
    }

    pub async fn find_scim_user_for_login(
        &self,
        org_id: Uuid,
        external_subject: &str,
    ) -> Result<Option<ScimUserRecord>, EnterpriseIdentityError> {
        matching_scim_user(&self.pool, org_id, external_subject).await
    }

    pub async fn list_scim_users(
        &self,
        org_id: Uuid,
        filter: Option<&ScimEqualityFilter>,
        start_index: i64,
        count: i64,
    ) -> Result<(Vec<ScimUserRecord>, i64), EnterpriseIdentityError> {
        let offset = start_index.saturating_sub(1).max(0);
        let limit = count.clamp(0, 200);

        let (rows, total): (Vec<ScimUserRow>, (i64,)) = match filter {
            Some(ScimEqualityFilter::ExternalId(val)) => {
                let total = sqlx::query_as(
                    "SELECT COUNT(*)::bigint FROM org_scim_users WHERE org_id = $1 AND deleted_at IS NULL AND external_id = $2",
                )
                .bind(org_id)
                .bind(val)
                .fetch_one(&self.pool)
                .await
                .map_err(map_db_err)?;
                let rows = sqlx::query_as(
                    r#"
                    SELECT id, org_id, realm_id, external_id, user_name, directory_email,
                           display_name, active, deleted_at, linked_user_id,
                           pending_link_conflict, is_placeholder_account, created_at, updated_at
                    FROM org_scim_users
                    WHERE org_id = $1 AND deleted_at IS NULL AND external_id = $2
                    ORDER BY created_at ASC
                    LIMIT $3 OFFSET $4
                    "#,
                )
                .bind(org_id)
                .bind(val)
                .bind(limit)
                .bind(offset)
                .fetch_all(&self.pool)
                .await
                .map_err(map_db_err)?;
                (rows, total)
            }
            Some(ScimEqualityFilter::UserName(val)) => {
                let total = sqlx::query_as(
                    "SELECT COUNT(*)::bigint FROM org_scim_users WHERE org_id = $1 AND deleted_at IS NULL AND LOWER(user_name) = LOWER($2)",
                )
                .bind(org_id)
                .bind(val)
                .fetch_one(&self.pool)
                .await
                .map_err(map_db_err)?;
                let rows = sqlx::query_as(
                    r#"
                    SELECT id, org_id, realm_id, external_id, user_name, directory_email,
                           display_name, active, deleted_at, linked_user_id,
                           pending_link_conflict, is_placeholder_account, created_at, updated_at
                    FROM org_scim_users
                    WHERE org_id = $1 AND deleted_at IS NULL AND LOWER(user_name) = LOWER($2)
                    ORDER BY created_at ASC
                    LIMIT $3 OFFSET $4
                    "#,
                )
                .bind(org_id)
                .bind(val)
                .bind(limit)
                .bind(offset)
                .fetch_all(&self.pool)
                .await
                .map_err(map_db_err)?;
                (rows, total)
            }
            _ => {
                let total = sqlx::query_as(
                    "SELECT COUNT(*)::bigint FROM org_scim_users WHERE org_id = $1 AND deleted_at IS NULL",
                )
                .bind(org_id)
                .fetch_one(&self.pool)
                .await
                .map_err(map_db_err)?;
                let rows = sqlx::query_as(
                    r#"
                    SELECT id, org_id, realm_id, external_id, user_name, directory_email,
                           display_name, active, deleted_at, linked_user_id,
                           pending_link_conflict, is_placeholder_account, created_at, updated_at
                    FROM org_scim_users
                    WHERE org_id = $1 AND deleted_at IS NULL
                    ORDER BY created_at ASC
                    LIMIT $2 OFFSET $3
                    "#,
                )
                .bind(org_id)
                .bind(limit)
                .bind(offset)
                .fetch_all(&self.pool)
                .await
                .map_err(map_db_err)?;
                (rows, total)
            }
        };

        Ok((rows.into_iter().map(row_to_scim_user).collect(), total.0))
    }

    pub async fn get_scim_user(
        &self,
        org_id: Uuid,
        scim_user_id: Uuid,
    ) -> Result<Option<(ScimUserRecord, Vec<Uuid>)>, EnterpriseIdentityError> {
        let row: Option<ScimUserRow> = sqlx::query_as(
            r#"
            SELECT id, org_id, realm_id, external_id, user_name, directory_email,
                   display_name, active, deleted_at, linked_user_id,
                   pending_link_conflict, is_placeholder_account, created_at, updated_at
            FROM org_scim_users
            WHERE org_id = $1 AND id = $2 AND deleted_at IS NULL
            "#,
        )
        .bind(org_id)
        .bind(scim_user_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_db_err)?;

        let Some(row) = row else {
            return Ok(None);
        };
        let groups: Vec<(Uuid,)> =
            sqlx::query_as("SELECT group_id FROM org_scim_group_members WHERE scim_user_id = $1")
                .bind(scim_user_id)
                .fetch_all(&self.pool)
                .await
                .map_err(map_db_err)?;

        Ok(Some((
            row_to_scim_user(row),
            groups.into_iter().map(|(gid,)| gid).collect(),
        )))
    }

    pub async fn create_or_update_scim_user(
        &self,
        realm_id: &str,
        client_app_id: Uuid,
        org_id: Uuid,
        input: ScimUserInput,
    ) -> Result<ScimUserUpsertResult, EnterpriseIdentityError> {
        let mut tx = self.pool.begin().await.map_err(map_db_err)?;
        let owner_user_id = lock_org(&mut tx, realm_id, client_app_id, org_id).await?;
        let client_id: (String,) = sqlx::query_as("SELECT client_id FROM client_app WHERE id = $1")
            .bind(client_app_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(map_db_err)?;

        let norm_email = input.directory_email.as_deref().map(normalize_email);
        let subject_key = scim_subject(
            &mut tx,
            org_id,
            input.external_id.as_deref(),
            &input.user_name,
        )
        .await?;

        let by_ext: Option<ScimUserRow> = if let Some(ref ext_id) = input.external_id {
            sqlx::query_as(
                r#"
                SELECT id, org_id, realm_id, external_id, user_name, directory_email,
                       display_name, active, deleted_at, linked_user_id,
                       pending_link_conflict, is_placeholder_account, created_at, updated_at
                FROM org_scim_users
                WHERE org_id = $1 AND external_id = $2 AND deleted_at IS NULL
                "#,
            )
            .bind(org_id)
            .bind(ext_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_db_err)?
        } else {
            None
        };

        let by_name: Option<ScimUserRow> = sqlx::query_as(
            r#"
            SELECT id, org_id, realm_id, external_id, user_name, directory_email,
                   display_name, active, deleted_at, linked_user_id,
                   pending_link_conflict, is_placeholder_account, created_at, updated_at
            FROM org_scim_users
            WHERE org_id = $1 AND LOWER(user_name) = LOWER($2) AND deleted_at IS NULL
            "#,
        )
        .bind(org_id)
        .bind(&input.user_name)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_db_err)?;

        if let (Some(ext_row), Some(name_row)) = (&by_ext, &by_name)
            && ext_row.0 != name_row.0
        {
            return Err(EnterpriseIdentityError::UniquenessConflict(
                "externalId and userName refer to different directory users".to_string(),
            ));
        }

        let existing = by_ext.or(by_name);

        let (user_row, created) = if let Some(existing_row) = existing {
            let scim_user_id = existing_row.0;
            let linked_user_id = existing_row.9;
            if !input.active
                && let Some(uid) = linked_user_id
            {
                check_owner_admin_protection(&mut tx, org_id, owner_user_id, uid).await?;
            }

            let updated: ScimUserRow = sqlx::query_as(
                r#"
                UPDATE org_scim_users
                SET external_id = COALESCE($1, external_id),
                    user_name = $2,
                    directory_email = $3,
                    display_name = $4,
                    active = $5,
                    updated_at = CURRENT_TIMESTAMP
                WHERE id = $6
                RETURNING id, org_id, realm_id, external_id, user_name, directory_email,
                          display_name, active, deleted_at, linked_user_id,
                          pending_link_conflict, is_placeholder_account, created_at, updated_at
                "#,
            )
            .bind(&input.external_id)
            .bind(&input.user_name)
            .bind(&norm_email)
            .bind(&input.display_name)
            .bind(input.active)
            .bind(scim_user_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(map_db_err)?;

            if !input.active {
                upsert_denial(
                    &mut tx,
                    org_id,
                    realm_id,
                    linked_user_id,
                    Some(&subject_key),
                    DenialReason::ScimDeactivated,
                )
                .await?;
            } else {
                clear_denial(&mut tx, org_id, linked_user_id, Some(&subject_key)).await?;
                if let Some(uid) = linked_user_id {
                    recompute_scim_membership_for_user(
                        &mut tx,
                        realm_id,
                        &client_id.0,
                        org_id,
                        scim_user_id,
                        uid,
                    )
                    .await?;
                }
            }

            (updated, false)
        } else {
            let candidate_email = norm_email.clone();
            let existing_account: Option<(Uuid,)> = if let Some(ref email) = candidate_email {
                sqlx::query_as(
                    "SELECT id FROM account WHERE realm_id = $1 AND LOWER(email) = LOWER($2) LIMIT 1",
                )
                .bind(realm_id)
                .bind(email)
                .fetch_optional(&mut *tx)
                .await
                .map_err(map_db_err)?
            } else {
                None
            };

            // A rehire gets a new SCIM resource, but the previous account and
            // enterprise links survive deletion. Never infer that link from email.
            let previous: Option<(Uuid, bool)> = sqlx::query_as(
                r#"
                SELECT u.linked_user_id, u.is_placeholder_account
                FROM org_identity_denials d
                JOIN org_scim_users u ON u.org_id = d.org_id AND u.linked_user_id = d.user_id
                WHERE d.org_id = $1 AND d.realm_id = $2 AND d.external_subject = $3
                  AND d.reason = 'scim_deleted' AND u.deleted_at IS NOT NULL
                ORDER BY u.deleted_at DESC LIMIT 1
                "#,
            )
            .bind(org_id)
            .bind(realm_id)
            .bind(&subject_key)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_db_err)?;

            let (linked_user_id, pending_link_conflict, is_placeholder_account) =
                if let Some((uid, placeholder)) = previous {
                    if existing_account.is_some_and(|(other,)| other != uid) {
                        return Err(EnterpriseIdentityError::IdentityLinkConflict);
                    }
                    (Some(uid), false, placeholder)
                } else if existing_account.is_some() {
                    // Same-email existing account: do NOT auto-link or overwrite.
                    (None, true, false)
                } else {
                    let placeholder_email = candidate_email.unwrap_or_else(|| {
                        format!("scim-{}@placeholder.local", Uuid::now_v7().simple())
                    });
                    let account_id: (Uuid,) = sqlx::query_as(
                        r#"
                        INSERT INTO account (realm_id, email, password, status, email_verified)
                        VALUES ($1, $2, NULL, 1, FALSE)
                        RETURNING id
                        "#,
                    )
                    .bind(realm_id)
                    .bind(&placeholder_email)
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(map_db_err)?;

                    sqlx::query(
                        r#"
                        INSERT INTO org_identity_links (
                            realm_id, client_app_id, org_id, protocol, external_subject,
                            user_id, email_at_link, display_name
                        )
                        VALUES ($1, $2, $3, 'saml', $4, $5, $6, $7)
                        ON CONFLICT (org_id, protocol, external_subject) DO NOTHING
                        "#,
                    )
                    .bind(realm_id)
                    .bind(client_app_id)
                    .bind(org_id)
                    .bind(&subject_key)
                    .bind(account_id.0)
                    .bind(&norm_email)
                    .bind(&input.display_name)
                    .execute(&mut *tx)
                    .await
                    .map_err(map_db_err)?;

                    (Some(account_id.0), false, true)
                };

            let inserted: ScimUserRow = sqlx::query_as(
                r#"
                INSERT INTO org_scim_users (
                    org_id, realm_id, external_id, user_name, directory_email,
                    display_name, active, linked_user_id, pending_link_conflict,
                    is_placeholder_account
                )
                VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
                RETURNING id, org_id, realm_id, external_id, user_name, directory_email,
                          display_name, active, deleted_at, linked_user_id,
                          pending_link_conflict, is_placeholder_account, created_at, updated_at
                "#,
            )
            .bind(org_id)
            .bind(realm_id)
            .bind(&input.external_id)
            .bind(&input.user_name)
            .bind(&norm_email)
            .bind(&input.display_name)
            .bind(input.active)
            .bind(linked_user_id)
            .bind(pending_link_conflict)
            .bind(is_placeholder_account)
            .fetch_one(&mut *tx)
            .await
            .map_err(map_db_err)?;

            if !input.active {
                upsert_denial(
                    &mut tx,
                    org_id,
                    realm_id,
                    linked_user_id,
                    Some(&subject_key),
                    DenialReason::ScimDeactivated,
                )
                .await?;
            } else {
                clear_denial(&mut tx, org_id, linked_user_id, Some(&subject_key)).await?;
            }

            (inserted, true)
        };

        let group_rows: Vec<(Uuid,)> =
            sqlx::query_as("SELECT group_id FROM org_scim_group_members WHERE scim_user_id = $1")
                .bind(user_row.0)
                .fetch_all(&mut *tx)
                .await
                .map_err(map_db_err)?;

        tx.commit().await.map_err(map_db_err)?;
        Ok(ScimUserUpsertResult {
            user: row_to_scim_user(user_row),
            created,
            group_ids: group_rows.into_iter().map(|(g,)| g).collect(),
        })
    }

    pub async fn update_scim_user(
        &self,
        realm_id: &str,
        client_app_id: Uuid,
        org_id: Uuid,
        scim_user_id: Uuid,
        input: ScimUserInput,
        expected_update: Option<DateTime<Utc>>,
    ) -> Result<(ScimUserRecord, Vec<Uuid>), EnterpriseIdentityError> {
        let mut tx = self.pool.begin().await.map_err(map_db_err)?;
        let owner_user_id = lock_org(&mut tx, realm_id, client_app_id, org_id).await?;
        let client_id: (String,) = sqlx::query_as("SELECT client_id FROM client_app WHERE id = $1")
            .bind(client_app_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(map_db_err)?;

        let existing: Option<ScimUserRow> = sqlx::query_as(
            r#"
            SELECT id, org_id, realm_id, external_id, user_name, directory_email,
                   display_name, active, deleted_at, linked_user_id,
                   pending_link_conflict, is_placeholder_account, created_at, updated_at
            FROM org_scim_users
            WHERE org_id = $1 AND id = $2 AND deleted_at IS NULL
            "#,
        )
        .bind(org_id)
        .bind(scim_user_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_db_err)?;

        let Some(existing) = existing else {
            return Err(EnterpriseIdentityError::NotFound);
        };

        if expected_update.is_some_and(|v| v != existing.13) {
            return Err(EnterpriseIdentityError::VersionConflict);
        }
        let linked_user_id = existing.9;
        let subject_key = scim_subject(
            &mut tx,
            org_id,
            input.external_id.as_deref().or(existing.3.as_deref()),
            &input.user_name,
        )
        .await?;

        if !input.active
            && let Some(uid) = linked_user_id
        {
            check_owner_admin_protection(&mut tx, org_id, owner_user_id, uid).await?;
        }

        let norm_email = input.directory_email.as_deref().map(normalize_email);
        let updated: ScimUserRow = sqlx::query_as(
            r#"
            UPDATE org_scim_users
            SET external_id = COALESCE($1, external_id),
                user_name = $2,
                directory_email = $3,
                display_name = $4,
                active = $5,
                updated_at = CURRENT_TIMESTAMP
            WHERE id = $6
            RETURNING id, org_id, realm_id, external_id, user_name, directory_email,
                      display_name, active, deleted_at, linked_user_id,
                      pending_link_conflict, is_placeholder_account, created_at, updated_at
            "#,
        )
        .bind(&input.external_id)
        .bind(&input.user_name)
        .bind(&norm_email)
        .bind(&input.display_name)
        .bind(input.active)
        .bind(scim_user_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(map_db_err)?;

        if !input.active {
            upsert_denial(
                &mut tx,
                org_id,
                realm_id,
                linked_user_id,
                Some(&subject_key),
                DenialReason::ScimDeactivated,
            )
            .await?;
        } else {
            clear_denial(&mut tx, org_id, linked_user_id, Some(&subject_key)).await?;
            if let Some(uid) = linked_user_id {
                recompute_scim_membership_for_user(
                    &mut tx,
                    realm_id,
                    &client_id.0,
                    org_id,
                    scim_user_id,
                    uid,
                )
                .await?;
            }
        }

        let groups: Vec<(Uuid,)> =
            sqlx::query_as("SELECT group_id FROM org_scim_group_members WHERE scim_user_id = $1")
                .bind(scim_user_id)
                .fetch_all(&mut *tx)
                .await
                .map_err(map_db_err)?;

        tx.commit().await.map_err(map_db_err)?;
        Ok((
            row_to_scim_user(updated),
            groups.into_iter().map(|(g,)| g).collect(),
        ))
    }

    pub async fn delete_scim_user(
        &self,
        realm_id: &str,
        client_app_id: Uuid,
        org_id: Uuid,
        scim_user_id: Uuid,
    ) -> Result<Option<Uuid>, EnterpriseIdentityError> {
        let mut tx = self.pool.begin().await.map_err(map_db_err)?;
        let owner_user_id = lock_org(&mut tx, realm_id, client_app_id, org_id).await?;
        let client_id: (String,) = sqlx::query_as("SELECT client_id FROM client_app WHERE id = $1")
            .bind(client_app_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(map_db_err)?;

        let existing: Option<(Option<String>, String, Option<Uuid>)> = sqlx::query_as(
            "SELECT external_id, user_name, linked_user_id FROM org_scim_users WHERE org_id = $1 AND id = $2 AND deleted_at IS NULL",
        )
        .bind(org_id)
        .bind(scim_user_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_db_err)?;

        let Some((external_id, user_name, linked_user_id)) = existing else {
            return Err(EnterpriseIdentityError::NotFound);
        };

        if let Some(uid) = linked_user_id {
            check_owner_admin_protection(&mut tx, org_id, owner_user_id, uid).await?;
        }

        let subject_key = scim_subject(&mut tx, org_id, external_id.as_deref(), &user_name).await?;
        sqlx::query(
            "UPDATE org_scim_users SET deleted_at = CURRENT_TIMESTAMP, active = FALSE, updated_at = CURRENT_TIMESTAMP WHERE id = $1",
        )
        .bind(scim_user_id)
        .execute(&mut *tx)
        .await
        .map_err(map_db_err)?;

        sqlx::query("DELETE FROM org_scim_group_members WHERE scim_user_id = $1")
            .bind(scim_user_id)
            .execute(&mut *tx)
            .await
            .map_err(map_db_err)?;

        if let Some(uid) = linked_user_id {
            recompute_scim_membership_for_user(
                &mut tx,
                realm_id,
                &client_id.0,
                org_id,
                scim_user_id,
                uid,
            )
            .await?;
        }

        upsert_denial(
            &mut tx,
            org_id,
            realm_id,
            linked_user_id,
            Some(&subject_key),
            DenialReason::ScimDeleted,
        )
        .await?;

        tx.commit().await.map_err(map_db_err)?;
        Ok(linked_user_id)
    }

    pub async fn list_scim_groups(
        &self,
        org_id: Uuid,
        filter: Option<&ScimEqualityFilter>,
        start_index: i64,
        count: i64,
    ) -> Result<(Vec<(ScimGroupRecord, Vec<Uuid>)>, i64), EnterpriseIdentityError> {
        let offset = start_index.saturating_sub(1).max(0);
        let limit = count.clamp(0, 200);

        let (rows, total): (Vec<ScimGroupRow>, (i64,)) = match filter {
            Some(ScimEqualityFilter::DisplayName(val)) => {
                let total = sqlx::query_as(
                    "SELECT COUNT(*)::bigint FROM org_scim_groups WHERE org_id = $1 AND display_name = $2",
                )
                .bind(org_id)
                .bind(val)
                .fetch_one(&self.pool)
                .await
                .map_err(map_db_err)?;
                let rows = sqlx::query_as(
                    r#"
                    SELECT id, org_id, realm_id, external_id, display_name, created_at, updated_at
                    FROM org_scim_groups
                    WHERE org_id = $1 AND display_name = $2
                    ORDER BY created_at ASC
                    LIMIT $3 OFFSET $4
                    "#,
                )
                .bind(org_id)
                .bind(val)
                .bind(limit)
                .bind(offset)
                .fetch_all(&self.pool)
                .await
                .map_err(map_db_err)?;
                (rows, total)
            }
            _ => {
                let total = sqlx::query_as(
                    "SELECT COUNT(*)::bigint FROM org_scim_groups WHERE org_id = $1",
                )
                .bind(org_id)
                .fetch_one(&self.pool)
                .await
                .map_err(map_db_err)?;
                let rows = sqlx::query_as(
                    r#"
                    SELECT id, org_id, realm_id, external_id, display_name, created_at, updated_at
                    FROM org_scim_groups
                    WHERE org_id = $1
                    ORDER BY created_at ASC
                    LIMIT $2 OFFSET $3
                    "#,
                )
                .bind(org_id)
                .bind(limit)
                .bind(offset)
                .fetch_all(&self.pool)
                .await
                .map_err(map_db_err)?;
                (rows, total)
            }
        };

        let mut members = std::collections::HashMap::<Uuid, Vec<Uuid>>::new();
        if !rows.is_empty() {
            let ids: Vec<_> = rows.iter().map(|row| row.0).collect();
            let pairs: Vec<(Uuid, Uuid)> = sqlx::query_as(
                "SELECT group_id, scim_user_id FROM org_scim_group_members WHERE group_id = ANY($1)",
            )
            .bind(&ids)
            .fetch_all(&self.pool)
            .await
            .map_err(map_db_err)?;
            for (group_id, user_id) in pairs {
                members.entry(group_id).or_default().push(user_id);
            }
        }
        let results = rows
            .into_iter()
            .map(row_to_scim_group)
            .map(|group| {
                let users = members.remove(&group.id).unwrap_or_default();
                (group, users)
            })
            .collect();

        Ok((results, total.0))
    }

    pub async fn get_scim_group(
        &self,
        org_id: Uuid,
        group_id: Uuid,
    ) -> Result<Option<(ScimGroupRecord, Vec<Uuid>)>, EnterpriseIdentityError> {
        let row: Option<ScimGroupRow> = sqlx::query_as(
            r#"
            SELECT id, org_id, realm_id, external_id, display_name, created_at, updated_at
            FROM org_scim_groups
            WHERE org_id = $1 AND id = $2
            "#,
        )
        .bind(org_id)
        .bind(group_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_db_err)?;

        let Some(row) = row else {
            return Ok(None);
        };
        let members: Vec<(Uuid,)> =
            sqlx::query_as("SELECT scim_user_id FROM org_scim_group_members WHERE group_id = $1")
                .bind(group_id)
                .fetch_all(&self.pool)
                .await
                .map_err(map_db_err)?;
        Ok(Some((
            row_to_scim_group(row),
            members.into_iter().map(|(m,)| m).collect(),
        )))
    }

    pub async fn create_or_upsert_scim_group(
        &self,
        realm_id: &str,
        client_app_id: Uuid,
        org_id: Uuid,
        external_id: Option<String>,
        display_name: String,
        member_ids: Vec<Uuid>,
    ) -> Result<ScimGroupUpsertResult, EnterpriseIdentityError> {
        let mut tx = self.pool.begin().await.map_err(map_db_err)?;
        lock_org(&mut tx, realm_id, client_app_id, org_id).await?;
        let client_id: (String,) = sqlx::query_as("SELECT client_id FROM client_app WHERE id = $1")
            .bind(client_app_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(map_db_err)?;

        let by_ext: Option<ScimGroupRow> = if let Some(ref ext_id) = external_id {
            sqlx::query_as(
                "SELECT id, org_id, realm_id, external_id, display_name, created_at, updated_at FROM org_scim_groups WHERE org_id = $1 AND external_id = $2",
            )
            .bind(org_id)
            .bind(ext_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_db_err)?
        } else {
            None
        };

        let by_name: Option<ScimGroupRow> = sqlx::query_as(
            "SELECT id, org_id, realm_id, external_id, display_name, created_at, updated_at FROM org_scim_groups WHERE org_id = $1 AND display_name = $2",
        )
        .bind(org_id)
        .bind(&display_name)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_db_err)?;

        let (group_row, created) = if let Some(ext_row) = by_ext {
            let updated: ScimGroupRow = sqlx::query_as(
                r#"
                UPDATE org_scim_groups
                SET display_name = $1, updated_at = CURRENT_TIMESTAMP
                WHERE id = $2
                RETURNING id, org_id, realm_id, external_id, display_name, created_at, updated_at
                "#,
            )
            .bind(&display_name)
            .bind(ext_row.0)
            .fetch_one(&mut *tx)
            .await
            .map_err(map_db_err)?;
            (updated, false)
        } else if by_name.is_some() {
            return Err(EnterpriseIdentityError::UniquenessConflict(
                "group with the same displayName already exists".to_string(),
            ));
        } else {
            let inserted: ScimGroupRow = sqlx::query_as(
                r#"
                INSERT INTO org_scim_groups (org_id, realm_id, external_id, display_name)
                VALUES ($1, $2, $3, $4)
                RETURNING id, org_id, realm_id, external_id, display_name, created_at, updated_at
                "#,
            )
            .bind(org_id)
            .bind(realm_id)
            .bind(&external_id)
            .bind(&display_name)
            .fetch_one(&mut *tx)
            .await
            .map_err(map_db_err)?;
            (inserted, true)
        };

        let affected_user_ids = replace_group_members(
            &mut tx,
            realm_id,
            &client_id.0,
            org_id,
            group_row.0,
            &member_ids,
        )
        .await?;

        tx.commit().await.map_err(map_db_err)?;
        Ok(ScimGroupUpsertResult {
            group: row_to_scim_group(group_row),
            created,
            member_ids,
            affected_user_ids,
        })
    }

    pub async fn update_scim_group(
        &self,
        realm_id: &str,
        client_app_id: Uuid,
        org_id: Uuid,
        group_id: Uuid,
        external_id: Option<String>,
        display_name: String,
        member_ids: Vec<Uuid>,
        expected_update: Option<DateTime<Utc>>,
    ) -> Result<(ScimGroupRecord, Vec<Uuid>, Vec<Uuid>), EnterpriseIdentityError> {
        let mut tx = self.pool.begin().await.map_err(map_db_err)?;
        lock_org(&mut tx, realm_id, client_app_id, org_id).await?;
        if let Some(expected) = expected_update {
            let current: Option<DateTime<Utc>> = sqlx::query_scalar(
                "SELECT updated_at FROM org_scim_groups WHERE org_id = $1 AND id = $2",
            )
            .bind(org_id)
            .bind(group_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_db_err)?;
            if current != Some(expected) {
                return Err(EnterpriseIdentityError::VersionConflict);
            }
        }
        let client_id: (String,) = sqlx::query_as("SELECT client_id FROM client_app WHERE id = $1")
            .bind(client_app_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(map_db_err)?;

        let row: Option<ScimGroupRow> = sqlx::query_as(
            r#"
            UPDATE org_scim_groups
            SET external_id = COALESCE($1, external_id),
                display_name = $2,
                updated_at = CURRENT_TIMESTAMP
            WHERE org_id = $3 AND id = $4
            RETURNING id, org_id, realm_id, external_id, display_name, created_at, updated_at
            "#,
        )
        .bind(&external_id)
        .bind(&display_name)
        .bind(org_id)
        .bind(group_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_db_err)?;

        let Some(row) = row else {
            return Err(EnterpriseIdentityError::NotFound);
        };

        let affected_user_ids = replace_group_members(
            &mut tx,
            realm_id,
            &client_id.0,
            org_id,
            group_id,
            &member_ids,
        )
        .await?;

        tx.commit().await.map_err(map_db_err)?;
        Ok((row_to_scim_group(row), member_ids, affected_user_ids))
    }

    pub async fn delete_scim_group(
        &self,
        realm_id: &str,
        client_app_id: Uuid,
        org_id: Uuid,
        group_id: Uuid,
    ) -> Result<Vec<Uuid>, EnterpriseIdentityError> {
        let mut tx = self.pool.begin().await.map_err(map_db_err)?;
        lock_org(&mut tx, realm_id, client_app_id, org_id).await?;
        let client_id: (String,) = sqlx::query_as("SELECT client_id FROM client_app WHERE id = $1")
            .bind(client_app_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(map_db_err)?;

        let members: Vec<(Uuid, Option<Uuid>)> = sqlx::query_as(
            r#"
            SELECT gm.scim_user_id, u.linked_user_id
            FROM org_scim_group_members gm
            JOIN org_scim_users u ON u.id = gm.scim_user_id
            WHERE gm.group_id = $1 AND u.org_id = $2
            "#,
        )
        .bind(group_id)
        .bind(org_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(map_db_err)?;

        sqlx::query("DELETE FROM org_scim_group_members WHERE group_id = $1")
            .bind(group_id)
            .execute(&mut *tx)
            .await
            .map_err(map_db_err)?;

        let deleted = sqlx::query("DELETE FROM org_scim_groups WHERE org_id = $1 AND id = $2")
            .bind(org_id)
            .bind(group_id)
            .execute(&mut *tx)
            .await
            .map_err(map_db_err)?;
        if deleted.rows_affected() == 0 {
            return Err(EnterpriseIdentityError::NotFound);
        }

        let mut affected_users = Vec::new();
        for (scim_user_id, linked_user_id) in members {
            if let Some(uid) = linked_user_id {
                recompute_scim_membership_for_user(
                    &mut tx,
                    realm_id,
                    &client_id.0,
                    org_id,
                    scim_user_id,
                    uid,
                )
                .await?;
                affected_users.push(uid);
            }
        }

        tx.commit().await.map_err(map_db_err)?;
        Ok(affected_users)
    }
}

type ExistingConnectionRow = (Uuid, i32, bool, bool, serde_json::Value, Option<Vec<u8>>);

type ScimTokenMetadataRow = (
    Uuid,
    Uuid,
    String,
    String,
    Option<DateTime<Utc>>,
    Option<DateTime<Utc>>,
    DateTime<Utc>,
);

type ConnectionRow = (
    Uuid,
    String,
    Uuid,
    Uuid,
    String,
    bool,
    bool,
    serde_json::Value,
    Option<Vec<u8>>,
    i32,
    i32,
    DateTime<Utc>,
    DateTime<Utc>,
);

type IdentityLinkRow = (
    Uuid,
    String,
    Uuid,
    Uuid,
    String,
    String,
    Uuid,
    Option<String>,
    Option<String>,
    DateTime<Utc>,
    DateTime<Utc>,
);

type ScimUserRow = (
    Uuid,
    Uuid,
    String,
    Option<String>,
    String,
    Option<String>,
    Option<String>,
    bool,
    Option<DateTime<Utc>>,
    Option<Uuid>,
    bool,
    bool,
    DateTime<Utc>,
    DateTime<Utc>,
);

type ScimGroupRow = (
    Uuid,
    Uuid,
    String,
    Option<String>,
    String,
    DateTime<Utc>,
    DateTime<Utc>,
);

fn row_to_connection(row: ConnectionRow) -> Result<OrgIdentityConnection, EnterpriseIdentityError> {
    let protocol = EnterpriseProtocol::parse(&row.4).ok_or_else(|| {
        EnterpriseIdentityError::Database(format!("invalid protocol '{}' in db", row.4))
    })?;
    Ok(OrgIdentityConnection {
        id: row.0,
        realm_id: row.1,
        client_app_id: row.2,
        org_id: row.3,
        protocol,
        enabled: row.5,
        paused: row.6,
        config_json: row.7,
        secret_ciphertext: row.8,
        secret_key_version: row.9,
        version: row.10,
        created_at: row.11,
        updated_at: row.12,
    })
}

fn row_to_identity_link(row: IdentityLinkRow) -> Result<OrgIdentityLink, EnterpriseIdentityError> {
    let protocol = EnterpriseProtocol::parse(&row.4).ok_or_else(|| {
        EnterpriseIdentityError::Database(format!("invalid protocol '{}' in db", row.4))
    })?;
    Ok(OrgIdentityLink {
        id: row.0,
        realm_id: row.1,
        client_app_id: row.2,
        org_id: row.3,
        protocol,
        external_subject: row.5,
        user_id: row.6,
        email_at_link: row.7,
        display_name: row.8,
        created_at: row.9,
        updated_at: row.10,
    })
}

fn row_to_scim_user(row: ScimUserRow) -> ScimUserRecord {
    ScimUserRecord {
        id: row.0,
        org_id: row.1,
        realm_id: row.2,
        external_id: row.3,
        user_name: row.4,
        directory_email: row.5,
        display_name: row.6,
        active: row.7,
        deleted_at: row.8,
        linked_user_id: row.9,
        pending_link_conflict: row.10,
        is_placeholder_account: row.11,
        created_at: row.12,
        updated_at: row.13,
    }
}

fn row_to_scim_group(row: ScimGroupRow) -> ScimGroupRecord {
    ScimGroupRecord {
        id: row.0,
        org_id: row.1,
        realm_id: row.2,
        external_id: row.3,
        display_name: row.4,
        created_at: row.5,
        updated_at: row.6,
    }
}

async fn matching_scim_user<'e>(
    db: impl sqlx::Executor<'e, Database = Postgres>,
    org_id: Uuid,
    external_subject: &str,
) -> Result<Option<ScimUserRecord>, EnterpriseIdentityError> {
    let mut rows: Vec<ScimUserRow> = sqlx::query_as(
        r#"
        SELECT u.id, u.org_id, u.realm_id, u.external_id, u.user_name, u.directory_email,
               u.display_name, u.active, u.deleted_at, u.linked_user_id,
               u.pending_link_conflict, u.is_placeholder_account, u.created_at, u.updated_at
        FROM org_scim_users u JOIN org_identity_connections c ON c.org_id = u.org_id
        WHERE u.org_id = $1 AND u.deleted_at IS NULL AND c.protocol = 'scim'
          AND (c.enabled OR c.config_json->>'everEnabled' = 'true')
          AND CASE WHEN u.external_id IS NULL OR c.config_json->>'stableIdSource' = 'userName'
              THEN LOWER(u.user_name) = LOWER($2) ELSE u.external_id = $2 END
        LIMIT 2
        "#,
    )
    .bind(org_id)
    .bind(external_subject)
    .fetch_all(db)
    .await
    .map_err(map_db_err)?;
    // A username fallback can collide with another user's externalId.
    if rows.len() > 1 {
        return Err(EnterpriseIdentityError::IdentityLinkConflict);
    }
    Ok(rows.pop().map(row_to_scim_user))
}

async fn scim_subject(
    tx: &mut Transaction<'_, Postgres>,
    org_id: Uuid,
    external_id: Option<&str>,
    username: &str,
) -> Result<String, EnterpriseIdentityError> {
    let use_username: bool = sqlx::query_scalar(
        "SELECT COALESCE(config_json->>'stableIdSource' = 'userName', FALSE) FROM org_identity_connections WHERE org_id = $1 AND protocol = 'scim'"
    ).bind(org_id).fetch_one(&mut **tx).await.map_err(map_db_err)?;
    Ok(if use_username {
        username.to_ascii_lowercase()
    } else {
        external_id
            .map(str::to_owned)
            .unwrap_or_else(|| username.to_ascii_lowercase())
    })
}

async fn lock_org(
    tx: &mut Transaction<'_, Postgres>,
    realm_id: &str,
    client_app_id: Uuid,
    org_id: Uuid,
) -> Result<Uuid, EnterpriseIdentityError> {
    let row: Option<(Uuid,)> = sqlx::query_as(
        "SELECT owner_user_id FROM organizations WHERE id = $1 AND realm_id = $2 AND client_app_id = $3 FOR UPDATE",
    )
    .bind(org_id)
    .bind(realm_id)
    .bind(client_app_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(map_db_err)?;

    row.map(|(owner,)| owner)
        .ok_or(EnterpriseIdentityError::NotFound)
}

async fn check_owner_admin_protection(
    tx: &mut Transaction<'_, Postgres>,
    org_id: Uuid,
    owner_user_id: Uuid,
    target_user_id: Uuid,
) -> Result<(), EnterpriseIdentityError> {
    if target_user_id == owner_user_id {
        return Err(EnterpriseIdentityError::OrgAdminProtectionViolated);
    }

    let role_row: Option<(String,)> = sqlx::query_as(
        r#"
        SELECT r.name
        FROM org_memberships m
        JOIN roles r ON r.id = m.role_id
        WHERE m.org_id = $1 AND m.user_id = $2
        "#,
    )
    .bind(org_id)
    .bind(target_user_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(map_db_err)?;

    if let Some((role_name,)) = role_row
        && (role_name == ORG_TIER_OWNER || role_name == ORG_TIER_ADMIN)
    {
        let other_admins: (i64,) = sqlx::query_as(
            r#"
            SELECT COUNT(*)::bigint
            FROM org_memberships m
            JOIN roles r ON r.id = m.role_id
            WHERE m.org_id = $1
              AND m.user_id <> $2
              AND r.name IN ($3, $4)
            "#,
        )
        .bind(org_id)
        .bind(target_user_id)
        .bind(ORG_TIER_OWNER)
        .bind(ORG_TIER_ADMIN)
        .fetch_one(&mut **tx)
        .await
        .map_err(map_db_err)?;
        if other_admins.0 == 0 {
            return Err(EnterpriseIdentityError::OrgAdminProtectionViolated);
        }
    }

    Ok(())
}

async fn upsert_denial(
    tx: &mut Transaction<'_, Postgres>,
    org_id: Uuid,
    realm_id: &str,
    user_id: Option<Uuid>,
    external_subject: Option<&str>,
    reason: DenialReason,
) -> Result<(), EnterpriseIdentityError> {
    if let Some(uid) = user_id {
        sqlx::query(
            r#"
            INSERT INTO org_identity_denials (org_id, realm_id, user_id, external_subject, reason)
            VALUES ($1, $2, $3, $4, $5)
            ON CONFLICT (org_id, user_id) WHERE user_id IS NOT NULL
            DO UPDATE SET reason = EXCLUDED.reason,
                          external_subject = COALESCE(EXCLUDED.external_subject, org_identity_denials.external_subject),
                          denied_at = CURRENT_TIMESTAMP
            "#,
        )
        .bind(org_id)
        .bind(realm_id)
        .bind(uid)
        .bind(external_subject)
        .bind(reason.as_str())
        .execute(&mut **tx)
        .await
        .map_err(map_db_err)?;
    } else if let Some(subj) = external_subject {
        sqlx::query(
            r#"
            INSERT INTO org_identity_denials (org_id, realm_id, user_id, external_subject, reason)
            VALUES ($1, $2, NULL, $3, $4)
            ON CONFLICT (org_id, external_subject) WHERE external_subject IS NOT NULL
            DO UPDATE SET reason = EXCLUDED.reason, denied_at = CURRENT_TIMESTAMP
            "#,
        )
        .bind(org_id)
        .bind(realm_id)
        .bind(subj)
        .bind(reason.as_str())
        .execute(&mut **tx)
        .await
        .map_err(map_db_err)?;
    }
    Ok(())
}

async fn clear_denial(
    tx: &mut Transaction<'_, Postgres>,
    org_id: Uuid,
    user_id: Option<Uuid>,
    external_subject: Option<&str>,
) -> Result<(), EnterpriseIdentityError> {
    sqlx::query(
        r#"
        DELETE FROM org_identity_denials
        WHERE org_id = $1
          AND (
            ($2::uuid IS NOT NULL AND user_id = $2)
            OR ($3::text IS NOT NULL AND external_subject = $3)
          )
        "#,
    )
    .bind(org_id)
    .bind(user_id)
    .bind(external_subject)
    .execute(&mut **tx)
    .await
    .map_err(map_db_err)?;
    Ok(())
}

async fn replace_group_members(
    tx: &mut Transaction<'_, Postgres>,
    realm_id: &str,
    client_id: &str,
    org_id: Uuid,
    group_id: Uuid,
    next_member_ids: &[Uuid],
) -> Result<Vec<Uuid>, EnterpriseIdentityError> {
    let old_members: Vec<(Uuid,)> =
        sqlx::query_as("SELECT scim_user_id FROM org_scim_group_members WHERE group_id = $1")
            .bind(group_id)
            .fetch_all(&mut **tx)
            .await
            .map_err(map_db_err)?;

    sqlx::query("DELETE FROM org_scim_group_members WHERE group_id = $1")
        .bind(group_id)
        .execute(&mut **tx)
        .await
        .map_err(map_db_err)?;

    let mut all_scim_ids: Vec<Uuid> = old_members.into_iter().map(|(id,)| id).collect();

    for member_id in next_member_ids {
        let valid: Option<(Uuid,)> = sqlx::query_as(
            "SELECT id FROM org_scim_users WHERE id = $1 AND org_id = $2 AND deleted_at IS NULL",
        )
        .bind(member_id)
        .bind(org_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(map_db_err)?;
        if valid.is_none() {
            return Err(EnterpriseIdentityError::InvalidInput(format!(
                "member '{member_id}' not found in this organization"
            )));
        }

        sqlx::query(
            r#"
            INSERT INTO org_scim_group_members (group_id, scim_user_id)
            VALUES ($1, $2)
            ON CONFLICT (group_id, scim_user_id) DO NOTHING
            "#,
        )
        .bind(group_id)
        .bind(member_id)
        .execute(&mut **tx)
        .await
        .map_err(map_db_err)?;

        if !all_scim_ids.contains(member_id) {
            all_scim_ids.push(*member_id);
        }
    }

    let mut affected_users = Vec::new();
    for scim_user_id in all_scim_ids {
        let user_row: Option<(Option<Uuid>,)> =
            sqlx::query_as("SELECT linked_user_id FROM org_scim_users WHERE id = $1")
                .bind(scim_user_id)
                .fetch_optional(&mut **tx)
                .await
                .map_err(map_db_err)?;
        if let Some((Some(uid),)) = user_row {
            recompute_scim_membership_for_user(tx, realm_id, client_id, org_id, scim_user_id, uid)
                .await?;
            affected_users.push(uid);
        }
    }
    Ok(affected_users)
}

async fn recompute_scim_membership_for_user(
    tx: &mut Transaction<'_, Postgres>,
    realm_id: &str,
    client_id: &str,
    org_id: Uuid,
    scim_user_id: Uuid,
    user_id: Uuid,
) -> Result<(), EnterpriseIdentityError> {
    let eligible: (bool,) = sqlx::query_as(
        r#"
        SELECT EXISTS (
            SELECT 1
            FROM org_scim_users u
            JOIN org_scim_group_members gm ON gm.scim_user_id = u.id
            WHERE u.id = $1
              AND u.org_id = $2
              AND u.active = TRUE
              AND u.deleted_at IS NULL
              AND u.pending_link_conflict = FALSE
        )
        "#,
    )
    .bind(scim_user_id)
    .bind(org_id)
    .fetch_one(&mut **tx)
    .await
    .map_err(map_db_err)?;

    let existing: Option<(bool, bool)> = sqlx::query_as(
        "SELECT manual_source, scim_source FROM org_memberships WHERE org_id = $1 AND user_id = $2",
    )
    .bind(org_id)
    .bind(user_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(map_db_err)?;

    if eligible.0 {
        if existing.is_some() {
            // Preserve existing role (e.g. org-admin/org-owner) and manual_source.
            sqlx::query(
                "UPDATE org_memberships SET scim_source = TRUE, updated_at = CURRENT_TIMESTAMP WHERE org_id = $1 AND user_id = $2",
            )
            .bind(org_id)
            .bind(user_id)
            .execute(&mut **tx)
            .await
            .map_err(map_db_err)?;
        } else {
            let member_role_id: (Uuid,) = sqlx::query_as(
                "SELECT id FROM roles WHERE realm_id = $1 AND client_id = $2 AND name = $3 LIMIT 1",
            )
            .bind(realm_id)
            .bind(client_id)
            .bind(ORG_TIER_MEMBER)
            .fetch_one(&mut **tx)
            .await
            .map_err(map_db_err)?;

            sqlx::query(
                r#"
                INSERT INTO org_memberships (org_id, user_id, role_id, manual_source, scim_source)
                VALUES ($1, $2, $3, FALSE, TRUE)
                "#,
            )
            .bind(org_id)
            .bind(user_id)
            .bind(member_role_id.0)
            .execute(&mut **tx)
            .await
            .map_err(map_db_err)?;
        }
    } else if let Some((manual_source, scim_source)) = existing
        && scim_source
    {
        if manual_source {
            sqlx::query(
                "UPDATE org_memberships SET scim_source = FALSE, updated_at = CURRENT_TIMESTAMP WHERE org_id = $1 AND user_id = $2",
            )
            .bind(org_id)
            .bind(user_id)
            .execute(&mut **tx)
            .await
            .map_err(map_db_err)?;
        } else {
            sqlx::query("DELETE FROM org_memberships WHERE org_id = $1 AND user_id = $2")
                .bind(org_id)
                .bind(user_id)
                .execute(&mut **tx)
                .await
                .map_err(map_db_err)?;
        }
    }

    Ok(())
}

fn map_db_err(err: sqlx::Error) -> EnterpriseIdentityError {
    if let sqlx::Error::Database(ref db_err) = err
        && db_err.code().as_deref() == Some("23505")
    {
        let constraint = db_err.constraint().unwrap_or("");
        if constraint == "idx_org_single_enabled_login" {
            return EnterpriseIdentityError::LoginMethodConflict;
        }
        return EnterpriseIdentityError::UniquenessConflict(constraint.to_string());
    }
    EnterpriseIdentityError::Database(err.to_string())
}
