use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

use herald_domain::user::{
    AdminUserEntity, AdminUserRepository, GrantRoleOutcome, PolicyEntity, RevokeRoleOutcome,
    RoleEntity, RolePolicyRepository, UserAdminError, UserAdminResult, UserRoleRepository,
};

use herald_domain::authorization::principal_types;
use herald_domain::common::entities::generate_uuid_v7;

pub struct PostgresAdminUserRepository {
    pool: PgPool,
}

impl PostgresAdminUserRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    fn row_to_user_entity(
        id: Uuid,
        realm_id: String,
        email: String,
        nickname: Option<String>,
        status: i16,
        created_at: DateTime<Utc>,
        updated_at: DateTime<Utc>,
    ) -> AdminUserEntity {
        AdminUserEntity {
            id,
            realm_id,
            email,
            nickname,
            status: i32::from(status),
            created_at,
            updated_at,
        }
    }
}

impl AdminUserRepository for PostgresAdminUserRepository {
    async fn create_user_with_profile(
        &self,
        realm_id: &str,
        email: &str,
        password_hash: &str,
        nickname: Option<&str>,
        status: i32,
    ) -> UserAdminResult<Uuid> {
        let mut tx = self.pool.begin().await.map_err(|e| {
            tracing::error!("Failed to begin transaction: {}", e);
            UserAdminError::DatabaseError(format!("Failed to begin transaction: {}", e))
        })?;

        let user_id: Uuid = sqlx::query_scalar(
            r#"
            INSERT INTO account (realm_id, email, password, status, provider_ids)
            VALUES ($1, $2, $3, $4, ARRAY[]::UUID[])
            RETURNING id
            "#,
        )
        .bind(realm_id)
        .bind(email)
        .bind(password_hash)
        .bind(status)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| {
            if e.to_string().contains("account_email_key") {
                tracing::debug!("Email already exists: {}", email);
                UserAdminError::DuplicateEmail(email.to_string())
            } else {
                tracing::error!("Failed to create user: {}", e);
                UserAdminError::DatabaseError(format!("Failed to create user: {}", e))
            }
        })?;

        if let Some(nick) = nickname {
            sqlx::query(
                r#"
                INSERT INTO profile (id, realm_id, nickname)
                VALUES ($1, $2, $3)
                "#,
            )
            .bind(user_id)
            .bind(realm_id)
            .bind(nick)
            .execute(&mut *tx)
            .await
            .map_err(|e| {
                tracing::error!("Failed to create profile: {}", e);
                UserAdminError::DatabaseError(format!("Failed to create profile: {}", e))
            })?;
        }

        tx.commit().await.map_err(|e| {
            tracing::error!("Failed to commit transaction: {}", e);
            UserAdminError::DatabaseError(format!("Failed to commit transaction: {}", e))
        })?;

        tracing::info!(
            "Created user with profile: user_id={}, email={}",
            user_id,
            email
        );
        Ok(user_id)
    }

    async fn confirm_session_revocation(
        &self,
        user_id: Uuid,
        attempt: Uuid,
    ) -> UserAdminResult<()> {
        sqlx::query("UPDATE account SET sessions_revoked=true WHERE id=$1 AND status=2 AND disable_attempt=$2")
        .bind(user_id).bind(attempt).execute(&self.pool).await.map_err(|e| UserAdminError::DatabaseError(e.to_string()))?;
        Ok(())
    }

    async fn update_user_fields(
        &self,
        user_id: Uuid,
        email: Option<&str>,
        nickname: Option<&str>,
        status: Option<i32>,
        disable_attempt: Option<Uuid>,
    ) -> UserAdminResult<()> {
        let mut tx = self.pool.begin().await.map_err(|e| {
            tracing::error!("Failed to begin transaction: {}", e);
            UserAdminError::DatabaseError(format!("Failed to begin transaction: {}", e))
        })?;

        if email.is_some() || status.is_some() {
            let mut query = String::from("UPDATE account SET updated_at = NOW()");
            let mut param_count: usize = 0;

            if email.is_some() {
                param_count = param_count.saturating_add(1);
                query.push_str(&format!(", email = ${}", param_count));
            }

            if status.is_some() {
                param_count = param_count.saturating_add(1);
                query.push_str(&format!(", status = ${}", param_count));
            }

            param_count = param_count.saturating_add(1);
            query.push_str(&format!(" WHERE id = ${} AND status <> 3", param_count));

            // A concurrent disable after the restore check must not let an
            // ordinary profile update bypass assignment confirmation.
            if status == Some(1) {
                query.push_str(" AND status <> 2");
            }
            let mut query_builder = sqlx::query(sqlx::AssertSqlSafe(query));

            if let Some(e) = email {
                query_builder = query_builder.bind(e);
            }
            if let Some(s) = status {
                query_builder = query_builder.bind(s);
            }
            query_builder = query_builder.bind(user_id);

            let updated = query_builder.execute(&mut *tx).await.map_err(|e| {
                if e.to_string().contains("account_email_key") {
                    tracing::debug!("Email already exists on update");
                    UserAdminError::DuplicateEmail("Email already exists".to_string())
                } else {
                    tracing::error!("Failed to update user: {}", e);
                    UserAdminError::DatabaseError(format!("Failed to update user: {}", e))
                }
            })?;
            if status == Some(1) && updated.rows_affected() == 0 {
                return Err(UserAdminError::InvalidOperation(
                    "User status changed".into(),
                ));
            }
        }

        if status == Some(2) {
            sqlx::query("UPDATE account SET sessions_revoked=false,disable_attempt=$2 WHERE id=$1 AND status=2")
                .bind(user_id).bind(disable_attempt).execute(&mut *tx).await.map_err(|e| UserAdminError::DatabaseError(e.to_string()))?;
            let links: Vec<(String, Uuid)> = sqlx::query_as(
                "SELECT c.realm_id,c.id
                FROM client_app c
                JOIN account a ON a.realm_id=c.realm_id
                WHERE a.id=$1 AND a.status=2 AND (EXISTS(SELECT 1
                FROM eic_scim_user_links l
                WHERE l.client_app_id=c.id AND l.user_id=a.id) OR EXISTS(SELECT 1
                FROM eic_assignment_sources s
                WHERE s.client_app_id=c.id AND s.user_id=a.id))
                ORDER BY c.id",
            )
            .bind(user_id)
            .fetch_all(&mut *tx)
            .await
            .map_err(|e| UserAdminError::DatabaseError(e.to_string()))?;
            for (realm, app) in links {
                crate::identity_center::reconcile(&mut tx, &realm, app, user_id)
                    .await
                    .map_err(|e| UserAdminError::DatabaseError(e.to_string()))?;
            }
        }
        if let Some(nick) = nickname {
            sqlx::query(
                r#"
                INSERT INTO profile (id, realm_id, nickname, updated_at)
                SELECT id, realm_id, $2, NOW() FROM account WHERE id = $1 AND status <> 3
                ON CONFLICT (id, realm_id) DO UPDATE SET nickname = $2, updated_at = NOW()
                "#,
            )
            .bind(user_id)
            .bind(nick)
            .execute(&mut *tx)
            .await
            .map_err(|e| {
                tracing::error!("Failed to update profile: {}", e);
                UserAdminError::DatabaseError(format!("Failed to update profile: {}", e))
            })?;
        }

        tx.commit().await.map_err(|e| {
            tracing::error!("Failed to commit transaction: {}", e);
            UserAdminError::DatabaseError(format!("Failed to commit transaction: {}", e))
        })?;

        tracing::info!("Updated user fields: user_id={}", user_id);
        Ok(())
    }

    async fn get_user_with_profile(
        &self,
        user_id: Uuid,
    ) -> UserAdminResult<Option<AdminUserEntity>> {
        let row = sqlx::query_as::<
            _,
            (
                Uuid,
                String,
                String,
                Option<String>,
                i16,
                DateTime<Utc>,
                DateTime<Utc>,
            ),
        >(
            r#"
            SELECT a.id, a.realm_id, a.email, p.nickname, a.status, a.created_at, a.updated_at
            FROM account a
            LEFT JOIN profile p ON a.id = p.id
            WHERE a.id = $1
            "#,
        )
        .bind(user_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| {
            tracing::error!("Failed to fetch user: {}", e);
            UserAdminError::DatabaseError(format!("Failed to fetch user: {}", e))
        })?;

        Ok(row.map(
            |(id, realm_id, email, nickname, status, created_at, updated_at)| {
                Self::row_to_user_entity(
                    id, realm_id, email, nickname, status, created_at, updated_at,
                )
            },
        ))
    }

    async fn email_exists(&self, realm_id: &str, email: &str) -> UserAdminResult<bool> {
        let exists = sqlx::query_scalar::<_, bool>(
            r#"
            SELECT EXISTS(SELECT 1 FROM account WHERE realm_id = $1 AND email = $2)
            "#,
        )
        .bind(realm_id)
        .bind(email)
        .fetch_one(&self.pool)
        .await
        .map_err(|e| {
            tracing::error!("Failed to check email existence: {}", e);
            UserAdminError::DatabaseError(format!("Failed to check email existence: {}", e))
        })?;

        Ok(exists)
    }

    async fn get_user_by_email(
        &self,
        realm_id: &str,
        email: &str,
    ) -> UserAdminResult<Option<AdminUserEntity>> {
        let row = sqlx::query_as::<
            _,
            (
                Uuid,
                String,
                String,
                Option<String>,
                i16,
                DateTime<Utc>,
                DateTime<Utc>,
            ),
        >(
            r#"
            SELECT a.id, a.realm_id, a.email, p.nickname, a.status, a.created_at, a.updated_at
            FROM account a
            LEFT JOIN profile p ON a.id = p.id
            WHERE a.realm_id = $1 AND a.email = $2
            "#,
        )
        .bind(realm_id)
        .bind(email)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| {
            tracing::error!("Failed to fetch user by email: {}", e);
            UserAdminError::DatabaseError(format!("Failed to fetch user by email: {}", e))
        })?;

        Ok(row.map(
            |(id, realm_id, email, nickname, status, created_at, updated_at)| {
                Self::row_to_user_entity(
                    id, realm_id, email, nickname, status, created_at, updated_at,
                )
            },
        ))
    }

    async fn delete_user(&self, realm_id: &str, user_id: Uuid) -> UserAdminResult<bool> {
        let mut tx = self.pool.begin().await.map_err(|e| {
            tracing::error!("Failed to begin transaction: {}", e);
            UserAdminError::DatabaseError(format!("Failed to begin transaction: {}", e))
        })?;

        sqlx::query("SELECT id FROM account WHERE id=$1 AND realm_id=$2 FOR UPDATE")
            .bind(user_id)
            .bind(realm_id)
            .execute(&mut *tx)
            .await
            .map_err(|e| UserAdminError::DatabaseError(e.to_string()))?;
        let unsafe_delete: bool = sqlx::query_scalar(
            "SELECT EXISTS (
            SELECT 1 FROM eic_scim_user_links l WHERE l.realm_id=$1 AND l.user_id=$2 AND
            (l.desired_active OR l.link_status <> 'deactivated' OR EXISTS (
                SELECT 1 FROM eic_scim_outbound_tasks t WHERE t.link_id=l.id AND
                (t.status IN ('pending','in_progress') OR t.locked_until>now() OR
                (t.intent_version=l.intent_version AND t.outcome_unknown)))))",
        )
        .bind(realm_id)
        .bind(user_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| UserAdminError::DatabaseError(e.to_string()))?;
        if unsafe_delete {
            return Err(UserAdminError::InvalidOperation(
                "Disable the user and wait for SCIM deactivation before deleting".into(),
            ));
        }

        sqlx::query("DELETE FROM user_roles WHERE user_id = $1")
            .bind(user_id)
            .execute(&mut *tx)
            .await
            .map_err(|e| {
                tracing::error!("Failed to delete user_roles: {}", e);
                UserAdminError::DatabaseError(format!("Failed to delete user_roles: {}", e))
            })?;

        sqlx::query("DELETE FROM profile WHERE id = $1")
            .bind(user_id)
            .execute(&mut *tx)
            .await
            .map_err(|e| {
                tracing::error!("Failed to delete profile: {}", e);
                UserAdminError::DatabaseError(format!("Failed to delete profile: {}", e))
            })?;

        // Realm-scoped: the account DELETE gates the txn — a realm mismatch
        // yields 0 rows and the uncommitted txn is dropped, discarding the
        // user_roles/profile deletes above (no cross-realm erase).
        let result = sqlx::query("DELETE FROM account WHERE id = $1 AND realm_id = $2")
            .bind(user_id)
            .bind(realm_id)
            .execute(&mut *tx)
            .await
            .map_err(|e| {
                tracing::error!("Failed to delete account: {}", e);
                UserAdminError::DatabaseError(format!("Failed to delete account: {}", e))
            })?;

        if result.rows_affected() == 0 {
            tracing::info!(
                "User delete skipped (not in realm or already gone): user_id={}, realm_id={}",
                user_id,
                realm_id
            );
            return Ok(false);
        }

        // Attribute values are deleted AFTER the account row (no FK/cascade;
        // hidden values of deleted definitions included, DEC-user-attributes-009):
        // merge_write_values guards on the account row, so account-first blocks a
        // concurrent attribute write that would otherwise leave orphaned rows.
        sqlx::query("DELETE FROM user_attribute_value WHERE user_id = $1")
            .bind(user_id)
            .execute(&mut *tx)
            .await
            .map_err(|e| {
                tracing::error!("Failed to delete user_attribute_value: {}", e);
                UserAdminError::DatabaseError(format!(
                    "Failed to delete user_attribute_value: {}",
                    e
                ))
            })?;

        tx.commit().await.map_err(|e| {
            tracing::error!("Failed to commit transaction: {}", e);
            UserAdminError::DatabaseError(format!("Failed to commit transaction: {}", e))
        })?;

        let deleted = result.rows_affected() > 0;
        tracing::info!("Deleted user: user_id={}, deleted={}", user_id, deleted);

        Ok(deleted)
    }

    async fn update_user_password(
        &self,
        user_id: Uuid,
        password_hash: &str,
    ) -> UserAdminResult<bool> {
        let result = sqlx::query(
            "UPDATE account SET password = $1, updated_at = CURRENT_TIMESTAMP WHERE id = $2",
        )
        .bind(password_hash)
        .bind(user_id)
        .execute(&self.pool)
        .await
        .map_err(|e| {
            tracing::error!("Failed to update password: {}", e);
            UserAdminError::DatabaseError(format!("Failed to update password: {}", e))
        })?;

        let updated = result.rows_affected() > 0;
        tracing::info!(
            "Updated user password: user_id={}, updated={}",
            user_id,
            updated
        );

        Ok(updated)
    }

    async fn get_user_phone(
        &self,
        realm_id: &str,
        user_id: Uuid,
    ) -> UserAdminResult<Option<String>> {
        let phone = sqlx::query_scalar::<_, Option<String>>(
            "SELECT phone FROM account WHERE id = $1 AND realm_id = $2",
        )
        .bind(user_id)
        .bind(realm_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| {
            tracing::error!("Failed to load user phone: {}", e);
            UserAdminError::DatabaseError(format!("Failed to load user phone: {}", e))
        })?
        .flatten();
        Ok(phone)
    }

    async fn update_user_phone(
        &self,
        realm_id: &str,
        user_id: Uuid,
        phone: Option<&str>,
        expected_phone_version: Option<i64>,
    ) -> UserAdminResult<()> {
        let result = match expected_phone_version {
            Some(expected) => {
                sqlx::query(
                    "UPDATE account SET phone = $1, phone_version = phone_version + 1, updated_at = CURRENT_TIMESTAMP
                     WHERE id = $2 AND realm_id = $3 AND phone_version = $4",
                )
                .bind(phone)
                .bind(user_id)
                .bind(realm_id)
                .bind(expected)
                .execute(&self.pool)
                .await
            }
            None => {
                sqlx::query(
                    "UPDATE account SET phone = $1, phone_version = phone_version + 1, updated_at = CURRENT_TIMESTAMP
                     WHERE id = $2 AND realm_id = $3",
                )
                .bind(phone)
                .bind(user_id)
                .bind(realm_id)
                .execute(&self.pool)
                .await
            }
        };

        match result {
            // 0 rows = either stale phone_version (optimistic lock) or target vanished.
            Ok(res) if res.rows_affected() == 0 => {
                if expected_phone_version.is_some() {
                    Err(UserAdminError::InvalidOperation(
                        "Invalid or expired verification code".to_string(),
                    ))
                } else {
                    Err(UserAdminError::UserNotFound(user_id.to_string()))
                }
            }
            Ok(_) => Ok(()),
            Err(e) => {
                // Phone partial unique index — a concurrent bind lost the race.
                if let sqlx::Error::Database(db) = &e
                    && db.code().as_deref() == Some("23505")
                {
                    tracing::debug!("Phone already in use on admin phone update");
                    return Err(UserAdminError::DuplicatePhone(
                        "Phone number is already in use".to_string(),
                    ));
                }
                tracing::error!("Failed to update user phone: {}", e);
                Err(UserAdminError::DatabaseError(format!(
                    "Failed to update user phone: {}",
                    e
                )))
            }
        }
    }
}

pub struct PostgresUserRoleRepository {
    pool: PgPool,
}

impl PostgresUserRoleRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

impl UserRoleRepository for PostgresUserRoleRepository {
    async fn get_user_realm(&self, user_id: Uuid) -> UserAdminResult<Option<String>> {
        sqlx::query_scalar::<_, String>("SELECT realm_id FROM account WHERE id = $1")
            .bind(user_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| {
                tracing::error!("Failed to fetch user realm: {}", e);
                UserAdminError::DatabaseError(format!("Failed to fetch user realm: {}", e))
            })
    }

    async fn replace_user_roles(
        &self,
        user_id: Uuid,
        realm_id: &str,
        client_id: &str,
        role_ids: &[Uuid],
    ) -> UserAdminResult<()> {
        let mut tx = self.pool.begin().await.map_err(|e| {
            tracing::error!("Failed to begin transaction: {}", e);
            UserAdminError::DatabaseError(format!("Failed to begin transaction: {}", e))
        })?;

        // MANUAL roles only (payment grants survive re-assignment); NOT scoped
        // by client_id — the manual unique index treats it as provenance, so
        // scoping would let another surface's rows survive the replace.
        sqlx::query(
            r#"
            DELETE FROM user_roles
            WHERE user_id = $1 AND realm_id = $2 AND source = 'manual'
            "#,
        )
        .bind(user_id)
        .bind(realm_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            tracing::error!("Failed to delete existing roles: {}", e);
            UserAdminError::DatabaseError(format!("Failed to delete existing roles: {}", e))
        })?;

        for role_id in role_ids {
            let user_role_id = generate_uuid_v7();
            sqlx::query(
                r#"
                INSERT INTO user_roles (id, user_id, role_id, realm_id, client_id, principal_type, principal_id)
                VALUES ($1, $2, $3, $4, $5, $6, $2::text)
                "#,
            )
            .bind(user_role_id)
            .bind(user_id)
            .bind(role_id)
            .bind(realm_id)
            .bind(client_id)
            .bind(principal_types::USER)
            .execute(&mut *tx)
            .await
            .map_err(|e| {
                tracing::error!("Failed to insert user role: {}", e);
                UserAdminError::DatabaseError(format!("Failed to insert user role: {}", e))
            })?;
        }

        tx.commit().await.map_err(|e| {
            tracing::error!("Failed to commit transaction: {}", e);
            UserAdminError::DatabaseError(format!("Failed to commit transaction: {}", e))
        })?;

        tracing::info!(
            "Replaced roles for user: user_id={}, role_count={}",
            user_id,
            role_ids.len()
        );
        Ok(())
    }

    async fn get_user_role_ids(&self, user_id: Uuid) -> UserAdminResult<Vec<Uuid>> {
        let role_ids = sqlx::query_scalar::<_, Uuid>(
            r#"
            SELECT role_id
            FROM user_roles
            WHERE user_id = $1
            "#,
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| {
            tracing::error!("Failed to fetch user role IDs: {}", e);
            UserAdminError::DatabaseError(format!("Failed to fetch user role IDs: {}", e))
        })?;

        Ok(role_ids)
    }

    async fn get_user_roles(&self, user_id: Uuid) -> UserAdminResult<Vec<RoleEntity>> {
        let rows = sqlx::query_as::<
            _,
            (
                Uuid,
                String,
                String,
                Option<String>,
                bool,
                DateTime<Utc>,
                DateTime<Utc>,
                String,
                Option<String>,
                Option<DateTime<Utc>>,
            ),
        >(
            r#"
            SELECT r.id, r.realm_id, r.name, r.description, r.is_builtin,
                   r.created_at, r.updated_at,
                   ur.source, ur.source_id, ur.expires_at
            FROM roles r
            INNER JOIN user_roles ur ON r.id = ur.role_id
            WHERE ur.user_id = $1
            "#,
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| {
            tracing::error!("Failed to fetch user roles: {}", e);
            UserAdminError::DatabaseError(format!("Failed to fetch user roles: {}", e))
        })?;

        let roles = rows
            .into_iter()
            .map(
                |(
                    id,
                    realm_id,
                    name,
                    description,
                    is_builtin,
                    created_at,
                    updated_at,
                    source,
                    source_id,
                    expires_at,
                )| {
                    RoleEntity {
                        id,
                        realm_id,
                        name,
                        description,
                        is_builtin,
                        created_at,
                        updated_at,
                        source,
                        source_id,
                        expires_at,
                    }
                },
            )
            .collect();

        Ok(roles)
    }

    async fn add_user_role(
        &self,
        user_id: Uuid,
        role_id: Uuid,
        realm_id: &str,
        client_id: &str,
    ) -> UserAdminResult<()> {
        let user_role_id = generate_uuid_v7();

        sqlx::query(
            r#"
            INSERT INTO user_roles (id, user_id, role_id, realm_id, client_id, principal_type, principal_id)
            VALUES ($1, $2, $3, $4, $5, $6, $2::text)
            "#,
        )
        .bind(user_role_id)
        .bind(user_id)
        .bind(role_id)
        .bind(realm_id)
        .bind(client_id)
        .bind(principal_types::USER)
        .execute(&self.pool)
        .await
        .map_err(|e| {
            tracing::error!("Failed to add user role: {}", e);
            UserAdminError::DatabaseError(format!("Failed to add user role: {}", e))
        })?;

        tracing::info!(
            "Added user role: user_id={}, role_id={}, client_id={}",
            user_id,
            role_id,
            client_id
        );
        Ok(())
    }

    async fn remove_user_role(
        &self,
        user_id: Uuid,
        role_id: Uuid,
        client_id: &str,
    ) -> UserAdminResult<bool> {
        let result = sqlx::query(
            r#"
            DELETE FROM user_roles
            WHERE user_id = $1 AND role_id = $2 AND client_id = $3
            "#,
        )
        .bind(user_id)
        .bind(role_id)
        .bind(client_id)
        .execute(&self.pool)
        .await
        .map_err(|e| {
            tracing::error!("Failed to remove user role: {}", e);
            UserAdminError::DatabaseError(format!("Failed to remove user role: {}", e))
        })?;

        let removed = result.rows_affected() > 0;
        tracing::info!(
            "Removed user role: user_id={}, role_id={}, removed={}",
            user_id,
            role_id,
            removed
        );
        Ok(removed)
    }

    async fn grant_role_by_payment(
        &self,
        realm_id: &str,
        user_id: Uuid,
        role_id: Uuid,
        client_id: Option<&str>,
        source_id: &str,
        expires_at: Option<DateTime<Utc>>,
    ) -> UserAdminResult<GrantRoleOutcome> {
        let already_exists: bool = sqlx::query_scalar(
            r#"
            SELECT EXISTS(
                SELECT 1 FROM user_roles
                WHERE source = 'payment'
                  AND source_id = $1
                  AND user_id = $2
                  AND role_id = $3
            )
            "#,
        )
        .bind(source_id)
        .bind(user_id)
        .bind(role_id)
        .fetch_one(&self.pool)
        .await
        .map_err(|e| {
            tracing::error!("Failed to check existing payment role: {}", e);
            UserAdminError::DatabaseError(format!("Failed to check existing payment role: {}", e))
        })?;

        if already_exists {
            tracing::info!(
                user_id = %user_id,
                role_id = %role_id,
                source_id = %source_id,
                "Payment role already granted (idempotent skip)"
            );
            return Ok(GrantRoleOutcome::AlreadyExists);
        }

        let user_role_id = generate_uuid_v7();

        let insert_result = sqlx::query(
            r#"
            INSERT INTO user_roles
                (id, user_id, role_id, realm_id, client_id, principal_type, principal_id,
                 source, source_id, expires_at)
            VALUES ($1, $2, $3, $4, $5, $6, $7, 'payment', $8, $9)
            "#,
        )
        .bind(user_role_id)
        .bind(user_id)
        .bind(role_id)
        .bind(realm_id)
        .bind(client_id)
        .bind(principal_types::USER)
        .bind(user_id.to_string())
        .bind(source_id)
        .bind(expires_at)
        .execute(&self.pool)
        .await;

        match insert_result {
            Ok(_) => {
                tracing::info!(
                    user_id = %user_id,
                    role_id = %role_id,
                    source_id = %source_id,
                    expires_at = ?expires_at,
                    "Payment role granted"
                );
                Ok(GrantRoleOutcome::Granted)
            }
            Err(e) => {
                // A duplicate-key hit on the payment-source partial unique index
                // means the row is now present — idempotent skip; other errors propagate.
                let msg = e.to_string();
                if msg.contains("idx_user_roles_principal_role_payment")
                    || msg.contains(
                        "user_roles_realm_id_principal_type_principal_id_role_id_source_id_key",
                    )
                    || msg.contains("duplicate key value")
                {
                    tracing::info!(
                        user_id = %user_id,
                        role_id = %role_id,
                        source_id = %source_id,
                        "Payment role concurrently granted (idempotent skip)"
                    );
                    Ok(GrantRoleOutcome::AlreadyExists)
                } else {
                    tracing::error!("Failed to grant payment role: {}", e);
                    Err(UserAdminError::DatabaseError(format!(
                        "Failed to grant payment role: {}",
                        e
                    )))
                }
            }
        }
    }

    async fn revoke_roles_by_payment_source(
        &self,
        realm_id: &str,
        user_id: Uuid,
        source_id: &str,
    ) -> UserAdminResult<RevokeRoleOutcome> {
        let deleted: Vec<Uuid> = sqlx::query_scalar(
            r#"
            DELETE FROM user_roles
            WHERE source = 'payment'
              AND source_id = $1
              AND user_id = $2
              AND realm_id = $3
            RETURNING role_id
            "#,
        )
        .bind(source_id)
        .bind(user_id)
        .bind(realm_id)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| {
            tracing::error!("Failed to revoke payment roles: {}", e);
            UserAdminError::DatabaseError(format!("Failed to revoke payment roles: {}", e))
        })?;

        if deleted.is_empty() {
            tracing::info!(
                user_id = %user_id,
                source_id = %source_id,
                "No payment roles found to revoke"
            );
            Ok(RevokeRoleOutcome::NotFound)
        } else {
            tracing::info!(
                user_id = %user_id,
                source_id = %source_id,
                revoked = deleted.len(),
                "Payment roles revoked"
            );
            Ok(RevokeRoleOutcome::Revoked(deleted))
        }
    }

    async fn user_has_any_role(
        &self,
        realm_id: &str,
        user_id: Uuid,
        role_ids: &[Uuid],
    ) -> UserAdminResult<bool> {
        if role_ids.is_empty() {
            return Ok(false);
        }

        let exists: bool = sqlx::query_scalar(
            r#"
            SELECT EXISTS(
                SELECT 1 FROM user_roles
                WHERE realm_id = $1
                  AND user_id = $2
                  AND role_id = ANY($3)
            )
            "#,
        )
        .bind(realm_id)
        .bind(user_id)
        .bind(role_ids)
        .fetch_one(&self.pool)
        .await
        .map_err(|e| {
            tracing::error!("Failed to check payment role ownership: {}", e);
            UserAdminError::DatabaseError(format!("Failed to check payment role ownership: {}", e))
        })?;

        Ok(exists)
    }

    async fn replace_api_key_roles(
        &self,
        api_key_id: &str,
        realm_id: &str,
        client_id: &str,
        role_ids: &[Uuid],
    ) -> UserAdminResult<()> {
        let mut tx = self.pool.begin().await.map_err(|e| {
            tracing::error!("Failed to begin transaction: {}", e);
            UserAdminError::DatabaseError(format!("Failed to begin transaction: {}", e))
        })?;

        sqlx::query(
            r#"
            DELETE FROM user_roles
            WHERE principal_type = 'api_key' AND principal_id = $1 AND realm_id = $2 AND client_id = $3
            "#,
        )
        .bind(api_key_id)
        .bind(realm_id)
        .bind(client_id)
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            tracing::error!("Failed to delete existing API key roles: {}", e);
            UserAdminError::DatabaseError(format!("Failed to delete existing API key roles: {}", e))
        })?;

        for role_id in role_ids {
            let user_role_id = generate_uuid_v7();
            sqlx::query(
                r#"
                INSERT INTO user_roles (id, user_id, role_id, realm_id, client_id, principal_type, principal_id)
                VALUES ($1, NULL, $2, $3, $4, 'api_key', $5)
                "#,
            )
            .bind(user_role_id)
            .bind(role_id)
            .bind(realm_id)
            .bind(client_id)
            .bind(api_key_id)
            .execute(&mut *tx)
            .await
            .map_err(|e| {
                tracing::error!("Failed to insert API key role: {}", e);
                UserAdminError::DatabaseError(format!("Failed to insert API key role: {}", e))
            })?;
        }

        tx.commit().await.map_err(|e| {
            tracing::error!("Failed to commit transaction: {}", e);
            UserAdminError::DatabaseError(format!("Failed to commit transaction: {}", e))
        })?;

        tracing::info!(
            "Replaced roles for API key: api_key_id={}, role_count={}",
            api_key_id,
            role_ids.len()
        );
        Ok(())
    }

    async fn get_api_key_roles(&self, api_key_id: &str) -> UserAdminResult<Vec<RoleEntity>> {
        let rows = sqlx::query_as::<
            _,
            (
                Uuid,
                String,
                String,
                Option<String>,
                bool,
                DateTime<Utc>,
                DateTime<Utc>,
            ),
        >(
            r#"
            SELECT r.id, r.realm_id, r.name, r.description, r.is_builtin, r.created_at, r.updated_at
            FROM roles r
            INNER JOIN user_roles ur ON r.id = ur.role_id
            WHERE ur.principal_type = 'api_key' AND ur.principal_id = $1
            "#,
        )
        .bind(api_key_id)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| {
            tracing::error!("Failed to fetch API key roles: {}", e);
            UserAdminError::DatabaseError(format!("Failed to fetch API key roles: {}", e))
        })?;

        let roles = rows
            .into_iter()
            .map(
                |(id, realm_id, name, description, is_builtin, created_at, updated_at)| {
                    RoleEntity {
                        id,
                        realm_id,
                        name,
                        description,
                        is_builtin,
                        created_at,
                        updated_at,
                        source: "manual".to_string(),
                        source_id: None,
                        expires_at: None,
                    }
                },
            )
            .collect();

        Ok(roles)
    }

    async fn get_api_key_role_summaries_batch(
        &self,
        api_key_ids: &[String],
    ) -> UserAdminResult<Vec<(String, Vec<(Uuid, String)>)>> {
        if api_key_ids.is_empty() {
            return Ok(Vec::new());
        }

        let placeholders = api_key_ids
            .iter()
            .enumerate()
            .map(|(i, _)| format!("${}", i.saturating_add(1)))
            .collect::<Vec<_>>()
            .join(", ");

        let query = format!(
            r#"
            SELECT ur.principal_id, r.id, r.name
            FROM user_roles ur
            INNER JOIN roles r ON ur.role_id = r.id
            WHERE ur.principal_type = 'api_key' AND ur.principal_id IN ({})
            "#,
            placeholders
        );

        let mut query_builder =
            sqlx::query_as::<_, (String, Uuid, String)>(sqlx::AssertSqlSafe(query));

        for api_key_id in api_key_ids {
            query_builder = query_builder.bind(api_key_id);
        }

        let rows = query_builder.fetch_all(&self.pool).await.map_err(|e| {
            tracing::error!("Failed to fetch API key role summaries: {}", e);
            UserAdminError::DatabaseError(format!("Failed to fetch API key role summaries: {}", e))
        })?;

        let mut result: Vec<(String, Vec<(Uuid, String)>)> = Vec::new();
        for api_key_id in api_key_ids {
            let roles: Vec<(Uuid, String)> = rows
                .iter()
                .filter(|(pid, _, _)| pid == api_key_id)
                .map(|(_, role_id, role_name)| (*role_id, role_name.clone()))
                .collect();
            if !roles.is_empty() {
                result.push((api_key_id.clone(), roles));
            }
        }

        Ok(result)
    }
}

pub struct PostgresRolePolicyRepository {
    pool: PgPool,
}

impl PostgresRolePolicyRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

impl RolePolicyRepository for PostgresRolePolicyRepository {
    async fn get_role_policies_for_user(
        &self,
        realm_id: &str,
        role_ids: &[Uuid],
    ) -> UserAdminResult<Vec<(Uuid, PolicyEntity)>> {
        if role_ids.is_empty() {
            return Ok(Vec::new());
        }

        let placeholders = role_ids
            .iter()
            .enumerate()
            .map(|(i, _)| format!("${}", i.saturating_add(2)))
            .collect::<Vec<_>>()
            .join(", ");

        let query = format!(
            r#"
            SELECT rp.role_id, rp.id, rp.realm_id, rp.resource, rp.action, NULL::text AS policy_json, rp.created_at, rp.updated_at
            FROM role_policies rp
            WHERE rp.realm_id = $1 AND rp.role_id IN ({}) AND rp.effect = true
            "#,
            placeholders
        );

        let mut query_builder = sqlx::query_as::<
            _,
            (
                Uuid,
                Uuid,
                String,
                String,
                String,
                Option<String>,
                DateTime<Utc>,
                DateTime<Utc>,
            ),
        >(sqlx::AssertSqlSafe(query));
        query_builder = query_builder.bind(realm_id);

        for role_id in role_ids {
            query_builder = query_builder.bind(role_id);
        }

        let rows = query_builder.fetch_all(&self.pool).await.map_err(|e| {
            tracing::error!("Failed to fetch role policies: {}", e);
            UserAdminError::DatabaseError(format!("Failed to fetch role policies: {}", e))
        })?;

        let policies = rows
            .into_iter()
            .map(
                |(role_id, id, realm_id, resource, action, policy_json, created_at, updated_at)| {
                    (
                        role_id,
                        PolicyEntity {
                            id,
                            realm_id,
                            resource,
                            action,
                            policy_json,
                            created_at,
                            updated_at,
                        },
                    )
                },
            )
            .collect();

        Ok(policies)
    }

    async fn get_direct_user_policies(&self, user_id: Uuid) -> UserAdminResult<Vec<PolicyEntity>> {
        let rows = sqlx::query_as::<
            _,
            (
                Uuid,
                String,
                String,
                String,
                Option<String>,
                DateTime<Utc>,
                DateTime<Utc>,
            ),
        >(
            r#"
            SELECT rp.id, rp.realm_id, rp.resource, rp.action, NULL::text AS policy_json, rp.created_at, rp.updated_at
            FROM role_policies rp
            WHERE rp.role_id = $1 AND rp.effect = true
            "#,
        )
        .bind(user_id)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| {
            tracing::error!("Failed to fetch direct user policies: {}", e);
            UserAdminError::DatabaseError(format!("Failed to fetch direct user policies: {}", e))
        })?;

        let policies = rows
            .into_iter()
            .map(
                |(id, realm_id, resource, action, policy_json, created_at, updated_at)| {
                    PolicyEntity {
                        id,
                        realm_id,
                        resource,
                        action,
                        policy_json,
                        created_at,
                        updated_at,
                    }
                },
            )
            .collect();

        Ok(policies)
    }

    async fn get_roles_by_ids(&self, role_ids: &[Uuid]) -> UserAdminResult<Vec<RoleEntity>> {
        if role_ids.is_empty() {
            return Ok(Vec::new());
        }

        let placeholders = role_ids
            .iter()
            .enumerate()
            .map(|(i, _)| format!("${}", i.saturating_add(1)))
            .collect::<Vec<_>>()
            .join(", ");

        let query = format!(
            r#"
            SELECT id, realm_id, name, description, is_builtin, created_at, updated_at
            FROM roles
            WHERE id IN ({})
            "#,
            placeholders
        );

        let mut query_builder = sqlx::query_as::<
            _,
            (
                Uuid,
                String,
                String,
                Option<String>,
                bool,
                DateTime<Utc>,
                DateTime<Utc>,
            ),
        >(sqlx::AssertSqlSafe(query));

        for role_id in role_ids {
            query_builder = query_builder.bind(role_id);
        }

        let rows = query_builder.fetch_all(&self.pool).await.map_err(|e| {
            tracing::error!("Failed to fetch roles by IDs: {}", e);
            UserAdminError::DatabaseError(format!("Failed to fetch roles by IDs: {}", e))
        })?;

        let roles = rows
            .into_iter()
            .map(
                |(id, realm_id, name, description, is_builtin, created_at, updated_at)| {
                    RoleEntity {
                        id,
                        realm_id,
                        name,
                        description,
                        is_builtin,
                        created_at,
                        updated_at,
                        source: "manual".to_string(),
                        source_id: None,
                        expires_at: None,
                    }
                },
            )
            .collect();

        Ok(roles)
    }
    async fn assign_direct_permission(
        &self,
        _user_id: Uuid,
        _realm_id: &str,
        _policy_id: Uuid,
    ) -> UserAdminResult<()> {
        tracing::warn!("assign_direct_permission called but user_policies table doesn't exist yet");
        Err(UserAdminError::InternalError(
            "Direct user permission assignment is not yet supported".to_string(),
        ))
    }

    async fn remove_direct_permission(
        &self,
        _user_id: Uuid,
        _policy_id: Uuid,
    ) -> UserAdminResult<()> {
        tracing::warn!("remove_direct_permission called but user_policies table doesn't exist yet");
        Err(UserAdminError::InternalError(
            "Direct user permission assignment is not yet supported".to_string(),
        ))
    }

    async fn create_role_policy(
        &self,
        role_id: Uuid,
        realm_id: &str,
        resource: &str,
        action: &str,
    ) -> UserAdminResult<()> {
        let policy_id = generate_uuid_v7();

        sqlx::query(
            r#"
            INSERT INTO role_policies (id, role_id, realm_id, resource, action)
            VALUES ($1, $2, $3, $4, $5)
            "#,
        )
        .bind(policy_id)
        .bind(role_id)
        .bind(realm_id)
        .bind(resource)
        .bind(action)
        .execute(&self.pool)
        .await
        .map_err(|e| {
            tracing::error!("Failed to create role policy: {}", e);
            UserAdminError::DatabaseError(format!("Failed to create role policy: {}", e))
        })?;

        tracing::info!(
            "Created role policy: role_id={}, resource={}, action={}",
            role_id,
            resource,
            action
        );
        Ok(())
    }

    async fn delete_role_policy(
        &self,
        role_id: Uuid,
        resource: &str,
        action: &str,
    ) -> UserAdminResult<bool> {
        let protected: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM roles r JOIN permissions p ON p.realm_id = r.realm_id \
             WHERE r.id = $1 AND r.is_builtin AND p.is_builtin \
             AND p.resource = $2 AND p.action = $3)",
        )
        .bind(role_id)
        .bind(resource)
        .bind(action)
        .fetch_one(&self.pool)
        .await
        .map_err(|e| UserAdminError::DatabaseError(e.to_string()))?;
        if protected {
            return Err(UserAdminError::PermissionDenied(
                "Cannot remove built-in permission from built-in role".to_string(),
            ));
        }
        let result = sqlx::query(
            r#"
            DELETE FROM role_policies
            WHERE role_id = $1 AND resource = $2 AND action = $3
            "#,
        )
        .bind(role_id)
        .bind(resource)
        .bind(action)
        .execute(&self.pool)
        .await
        .map_err(|e| {
            tracing::error!("Failed to delete role policy: {}", e);
            UserAdminError::DatabaseError(format!("Failed to delete role policy: {}", e))
        })?;

        let deleted = result.rows_affected() > 0;
        tracing::info!(
            "Deleted role policy: role_id={}, resource={}, action={}, deleted={}",
            role_id,
            resource,
            action,
            deleted
        );
        Ok(deleted)
    }
}
