use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseBackend, DatabaseConnection, EntityTrait,
    PaginatorTrait, QueryFilter, QueryOrder, QuerySelect, Set, Statement, TransactionTrait,
};
use sha2::Digest;
use std::sync::Arc;
use uuid::Uuid;

use herald_domain::common::code_digest::hash_verification_code;
use herald_domain::common::entities::app_errors::CoreError;
use herald_domain::user::{
    entities::{Profile, User, UserStatus},
    ports::{
        LoginIdentifierKind, LoginIdentifierLookup, UserRepository, UserVerificationRepository,
    },
    value_objects::{CreateUserRequest, UpdateUserRequest},
};
use herald_entity::{
    account, profile, user_passkey_credential, user_totp_backup_codes, user_totp_config,
};

pub struct PostgresUserRepository {
    db: Arc<DatabaseConnection>,
}

/// Detects the phone-index 23505 behind `set_user_phone` (sea-orm wraps the sqlx error).
fn is_phone_unique_violation(err: &sea_orm::DbErr) -> bool {
    let runtime = match err {
        sea_orm::DbErr::Query(r) | sea_orm::DbErr::Exec(r) | sea_orm::DbErr::Conn(r) => r,
        _ => return false,
    };
    match runtime {
        sea_orm::RuntimeErr::SqlxError(err) => match err.as_ref() {
            sqlx::error::Error::Database(db) => db
                .try_downcast_ref::<sqlx::postgres::PgDatabaseError>()
                .map(|pg| pg.code() == "23505")
                .unwrap_or(false),
            _ => false,
        },
        _ => false,
    }
}

impl PostgresUserRepository {
    pub fn new(db: Arc<DatabaseConnection>) -> Self {
        Self { db }
    }

    fn to_domain_user(model: &account::Model, nickname: Option<String>) -> User {
        let id_str = model.id.to_string();
        if id_str.len() != 36 {
            tracing::error!(
                id = %id_str,
                length = id_str.len(),
                "Invalid UUID length in to_domain_user conversion"
            );
        }

        if uuid::Uuid::parse_str(&id_str).is_err() {
            tracing::error!(
                id = %id_str,
                "Invalid UUID format in to_domain_user conversion"
            );
        }

        User {
            id: model.id,
            realm_id: model.realm_id.clone().unwrap_or_default(),
            email: model.email.clone(),
            nickname,
            password_hash: model.password.clone(),
            provider_ids: model.provider_ids.clone(),
            status: UserStatus::from(model.status),
            phone: model.phone.clone(),
            phone_version: model.phone_version,
            locale: model.locale.clone(),
            created_at: model.created_at.into(),
            updated_at: model.updated_at.into(),
        }
    }

    fn to_domain_profile(model: &profile::Model) -> Profile {
        Profile {
            id: model.id,
            realm_id: model.realm_id.clone().unwrap_or_default(),
            nickname: model.nickname.clone(),
            created_at: model.created_at.into(),
            updated_at: model.updated_at.into(),
        }
    }
}

impl UserRepository for PostgresUserRepository {
    async fn create_user(
        &self,
        request: CreateUserRequest,
        password_hash: Option<String>,
    ) -> Result<User, CoreError> {
        self.create_user_with_email_verified(request, password_hash, true)
            .await
    }

    async fn create_user_with_email_verified(
        &self,
        request: CreateUserRequest,
        password_hash: Option<String>,
        email_verified: bool,
    ) -> Result<User, CoreError> {
        let now = chrono::Utc::now();
        let user_id = herald_domain::common::entities::generate_uuid_v7();

        let active_model = account::ActiveModel {
            id: sea_orm::Set(user_id),
            realm_id: sea_orm::Set(Some(request.realm_id)),
            email: sea_orm::Set(request.email),
            username: sea_orm::Set(None), // Explicitly set username to None
            password: sea_orm::Set(password_hash),
            phone: sea_orm::Set(None),
            phone_version: sea_orm::Set(0),
            locale: sea_orm::Set(None),
            provider_ids: sea_orm::Set(request.provider_ids.unwrap_or_default()),
            status: sea_orm::Set(UserStatus::WaitVerified.into()),
            email_verified: sea_orm::Set(email_verified),
            deleted_original_email_hash: sea_orm::Set(None),
            created_at: sea_orm::Set(now.into()),
            updated_at: sea_orm::Set(now.into()),
        };

        let result = active_model.insert(&*self.db).await?;
        Ok(Self::to_domain_user(&result, None))
    }

    async fn get_user_by_id(&self, id: Uuid) -> Result<User, CoreError> {
        tracing::debug!("Querying user by ID: {}", id);

        let result = account::Entity::find_by_id(id)
            .one(&*self.db)
            .await?
            .ok_or(CoreError::NotFound)?;

        tracing::debug!("Found user: id={}, email={}", result.id, result.email);

        if result.id != id {
            tracing::error!(
                query_id = %id,
                result_id = %result.id,
                "User ID mismatch in database query result"
            );
            return Err(CoreError::NotFound);
        }

        Ok(Self::to_domain_user(&result, None))
    }

    async fn get_user_by_email(&self, realm_id: &str, email: &str) -> Result<User, CoreError> {
        let result = account::Entity::find()
            .filter(account::Column::RealmId.eq(realm_id))
            .filter(account::Column::Email.eq(email))
            .one(&*self.db)
            .await?
            .ok_or(CoreError::NotFound)?;

        Ok(Self::to_domain_user(&result, None))
    }

    async fn get_user_by_login_identifier(
        &self,
        realm_id: &str,
        email: Option<String>,
        phone: Option<String>,
        username: Option<String>,
    ) -> Result<Option<LoginIdentifierLookup>, CoreError> {
        use sea_orm::{ConnectionTrait, Statement};
        if email.is_none() && phone.is_none() && username.is_none() {
            return Ok(None);
        }
        // Email → phone → username priority in one round trip; Deleted rows are
        // excluded so the phone branch never resurrects an anonymized identifier.
        let row = self
            .db
            .query_one_raw(Statement::from_sql_and_values(
                sea_orm::DatabaseBackend::Postgres,
                r#"
                SELECT id, password, status,
                       CASE WHEN $2::text IS NOT NULL AND email = $2 THEN 1
                            WHEN $3::text IS NOT NULL AND phone = $3 THEN 2
                            ELSE 3 END AS matched_kind
                FROM account
                WHERE realm_id = $1 AND status <> 3
                  AND (($2::text IS NOT NULL AND email = $2)
                    OR ($3::text IS NOT NULL AND phone = $3)
                    OR ($4::text IS NOT NULL AND username = $4))
                ORDER BY matched_kind
                LIMIT 1
                "#,
                [realm_id.into(), email.into(), phone.into(), username.into()],
            ))
            .await?;
        row.map(|r| {
            let user_id: Uuid = r.try_get("", "id")?;
            let password_hash: Option<String> = r.try_get("", "password")?;
            let status: i16 = r.try_get("", "status")?;
            let matched_kind: i32 = r.try_get("", "matched_kind")?;
            let matched_by = match matched_kind {
                1 => LoginIdentifierKind::Email,
                2 => LoginIdentifierKind::Phone,
                _ => LoginIdentifierKind::Username,
            };
            Ok(LoginIdentifierLookup {
                user_id,
                password_hash,
                status,
                matched_by,
            })
        })
        .transpose()
    }

    async fn get_user_by_phone(
        &self,
        realm_id: &str,
        phone: &str,
    ) -> Result<Option<User>, CoreError> {
        let result = account::Entity::find()
            .filter(account::Column::RealmId.eq(realm_id))
            .filter(account::Column::Phone.eq(phone))
            .one(&*self.db)
            .await?;

        Ok(result.map(|model| Self::to_domain_user(&model, None)))
    }

    async fn set_user_phone(
        &self,
        realm_id: &str,
        user_id: Uuid,
        phone: Option<String>,
    ) -> Result<(), CoreError> {
        use sea_orm::ConnectionTrait;
        let result = self
            .db
            .execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "UPDATE account SET phone = $1, phone_version = phone_version + 1, updated_at = NOW() WHERE realm_id = $2 AND id = $3",
                [phone.into(), realm_id.into(), user_id.into()],
            ))
            .await;

        match result {
            Ok(res) if res.rows_affected() == 0 => Err(CoreError::NotFound),
            Ok(_) => Ok(()),
            // The partial unique index serializes phone binds that race past the 409 pre-check.
            Err(e) if is_phone_unique_violation(&e) => Err(CoreError::Conflict(
                "Phone number is already in use".to_string(),
            )),
            Err(e) => Err(e.into()),
        }
    }

    async fn set_user_phone_if_version(
        &self,
        realm_id: &str,
        user_id: Uuid,
        phone: Option<String>,
        expected_phone_version: i64,
    ) -> Result<(), CoreError> {
        use sea_orm::ConnectionTrait;
        let result = self
            .db
            .execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "UPDATE account SET phone = $1, phone_version = phone_version + 1, updated_at = NOW() WHERE realm_id = $2 AND id = $3 AND phone_version = $4",
                [
                    phone.into(),
                    realm_id.into(),
                    user_id.into(),
                    expected_phone_version.into(),
                ],
            ))
            .await;

        match result {
            Ok(res) if res.rows_affected() == 0 => Err(CoreError::BadRequest(
                "Invalid or expired verification code".to_string(),
            )),
            Ok(_) => Ok(()),
            Err(e) if is_phone_unique_violation(&e) => Err(CoreError::Conflict(
                "Phone number is already in use".to_string(),
            )),
            Err(e) => Err(e.into()),
        }
    }

    async fn set_user_locale(
        &self,
        realm_id: &str,
        user_id: Uuid,
        locale: Option<String>,
    ) -> Result<(), CoreError> {
        let update = account::ActiveModel {
            locale: sea_orm::Set(locale),
            updated_at: sea_orm::Set(chrono::Utc::now().into()),
            ..Default::default()
        };
        let result = account::Entity::update_many()
            .set(update)
            .filter(account::Column::RealmId.eq(realm_id))
            .filter(account::Column::Id.eq(user_id))
            .exec(&*self.db)
            .await;

        match result {
            Ok(res) if res.rows_affected == 0 => Err(CoreError::NotFound),
            Ok(_) => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    async fn is_email_verified(&self, user_id: Uuid) -> Result<bool, CoreError> {
        use sea_orm::QuerySelect;
        let result: Option<bool> = account::Entity::find_by_id(user_id)
            .select_only()
            .column(account::Column::EmailVerified)
            .into_tuple()
            .one(&*self.db)
            .await?;
        result.ok_or(CoreError::NotFound)
    }

    async fn set_email_verified(&self, user_id: Uuid, verified: bool) -> Result<(), CoreError> {
        let update = account::ActiveModel {
            email_verified: sea_orm::Set(verified),
            updated_at: sea_orm::Set(chrono::Utc::now().into()),
            ..Default::default()
        };
        let result = account::Entity::update_many()
            .set(update)
            .filter(account::Column::Id.eq(user_id))
            .exec(&*self.db)
            .await?;
        if result.rows_affected == 0 {
            return Err(CoreError::NotFound);
        }
        Ok(())
    }

    async fn find_deleted_user_by_email_hash(
        &self,
        realm_id: &str,
        email_hash: &str,
    ) -> Result<Option<(Uuid, i16)>, CoreError> {
        let result = account::Entity::find()
            .filter(account::Column::RealmId.eq(realm_id))
            .filter(account::Column::DeletedOriginalEmailHash.eq(email_hash))
            .filter(account::Column::Status.eq(i16::from(UserStatus::Deleted)))
            .one(&*self.db)
            .await?;

        Ok(result.map(|model| (model.id, model.status)))
    }

    async fn change_password(
        &self,
        realm_id: &str,
        user_id: Uuid,
        new_password_hash: String,
    ) -> Result<(), CoreError> {
        let mut active_model: account::ActiveModel = account::Entity::find()
            .filter(account::Column::RealmId.eq(realm_id))
            .filter(account::Column::Id.eq(user_id))
            .one(&*self.db)
            .await?
            .ok_or(CoreError::NotFound)?
            .into();

        active_model.password = sea_orm::Set(Some(new_password_hash));
        active_model.updated_at = sea_orm::Set(chrono::Utc::now().into());

        active_model.update(&*self.db).await?;
        Ok(())
    }

    async fn update_user_status(&self, user_id: Uuid, status: i16) -> Result<(), CoreError> {
        let mut active_model: account::ActiveModel = account::Entity::find_by_id(user_id)
            .one(&*self.db)
            .await?
            .ok_or(CoreError::NotFound)?
            .into();

        active_model.status = sea_orm::Set(status);
        active_model.updated_at = sea_orm::Set(chrono::Utc::now().into());

        active_model.update(&*self.db).await?;
        Ok(())
    }

    async fn activate_user_if_not_disabled(&self, user_id: Uuid) -> Result<bool, CoreError> {
        let now: sea_orm::prelude::DateTimeWithTimeZone = chrono::Utc::now().into();
        let res = account::Entity::update_many()
            .col_expr(
                account::Column::Status,
                sea_orm::sea_query::Expr::value(i16::from(UserStatus::Normal)),
            )
            .col_expr(
                account::Column::UpdatedAt,
                sea_orm::sea_query::Expr::value(now),
            )
            .filter(account::Column::Id.eq(user_id))
            .filter(account::Column::Status.is_not_in([
                i16::from(UserStatus::Forbidden),
                i16::from(UserStatus::Deleted),
            ]))
            .exec(&*self.db)
            .await?;
        Ok(res.rows_affected > 0)
    }

    async fn list_users(
        &self,
        realm_id: &str,
        page: u64,
        page_size: u64,
        email: Option<String>,
        status: Option<i16>,
        phone: Option<String>,
    ) -> Result<(Vec<User>, i64), CoreError> {
        let page = page.max(1);
        let page_size = page_size.min(100);
        let offset = page.saturating_sub(1).saturating_mul(page_size);

        let mut query = account::Entity::find().filter(account::Column::RealmId.eq(realm_id));

        if let Some(email_filter) = email {
            query = query.filter(account::Column::Email.contains(email_filter));
        }
        if let Some(status) = status {
            query = query.filter(account::Column::Status.eq(status));
        }
        // Phone search is exact-match on normalized E.164; masked partial matches would be worthless.
        if let Some(phone_filter) = phone {
            query = query.filter(account::Column::Phone.eq(phone_filter));
        }

        let total = query.clone().count(&*self.db).await?;

        let results = query
            .order_by_desc(account::Column::CreatedAt)
            .limit(page_size)
            .offset(offset)
            .all(&*self.db)
            .await?;

        let users = results
            .iter()
            .map(|model| Self::to_domain_user(model, None))
            .collect();
        Ok((users, total as i64))
    }

    async fn update_user(&self, id: Uuid, request: UpdateUserRequest) -> Result<User, CoreError> {
        let mut active_model: account::ActiveModel = account::Entity::find_by_id(id)
            .one(&*self.db)
            .await?
            .ok_or(CoreError::NotFound)?
            .into();

        if let Some(status) = request.status {
            active_model.status = sea_orm::Set(status);
        }

        active_model.updated_at = sea_orm::Set(chrono::Utc::now().into());

        let result = active_model.update(&*self.db).await?;
        Ok(Self::to_domain_user(&result, None))
    }

    async fn delete_user(&self, id: Uuid) -> Result<(), CoreError> {
        account::Entity::delete_by_id(id).exec(&*self.db).await?;

        Ok(())
    }

    async fn create_profile(&self, profile: Profile) -> Result<Profile, CoreError> {
        let active_model = profile::ActiveModel {
            id: sea_orm::Set(profile.id),
            realm_id: sea_orm::Set(Some(profile.realm_id.clone())),
            nickname: sea_orm::Set(profile.nickname.clone()),
            created_at: sea_orm::Set(profile.created_at.into()),
            updated_at: sea_orm::Set(profile.updated_at.into()),
        };

        active_model.insert(&*self.db).await?;
        Ok(profile)
    }

    async fn get_profile(&self, user_id: Uuid) -> Result<Profile, CoreError> {
        let result = profile::Entity::find_by_id(user_id)
            .one(&*self.db)
            .await?
            .ok_or(CoreError::NotFound)?;

        Ok(Self::to_domain_profile(&result))
    }

    async fn update_profile(
        &self,
        user_id: Uuid,
        nickname: Option<Option<String>>,
    ) -> Result<Profile, CoreError> {
        let mut active_model: profile::ActiveModel = profile::Entity::find_by_id(user_id)
            .one(&*self.db)
            .await?
            .ok_or(CoreError::NotFound)?
            .into();

        if let Some(nickname) = nickname {
            active_model.nickname = sea_orm::Set(nickname);
        }

        active_model.updated_at = sea_orm::Set(chrono::Utc::now().into());

        let result = active_model.update(&*self.db).await?;
        Ok(Self::to_domain_profile(&result))
    }

    async fn anonymize_user_for_deletion(
        &self,
        realm_id: &str,
        user_id: Uuid,
    ) -> Result<(), CoreError> {
        // Single transaction; the anonymized email derives from the account id,
        // staying unique within `(realm_id, email)`.
        let txn = self.db.begin().await?;
        let now = chrono::Utc::now();

        let account_model = account::Entity::find()
            .filter(account::Column::RealmId.eq(realm_id))
            .filter(account::Column::Id.eq(user_id))
            .lock_exclusive()
            .one(&txn)
            .await?
            .ok_or(CoreError::NotFound)?;
        let original_email = account_model.email.clone();
        let next_phone_version = account_model.phone_version.saturating_add(1);
        let mut acc_model: account::ActiveModel = account_model.into();
        let mut hasher = sha2::Sha256::new();
        hasher.update(original_email.as_bytes());
        // digest 0.11 output no longer implements LowerHex; hex-encode explicitly.
        let email_hash = hex::encode(hasher.finalize());
        let anonymized_email = format!("deleted+{}@anonymized.local", user_id);
        acc_model.status = Set(i16::from(UserStatus::Deleted));
        acc_model.email = Set(anonymized_email);
        acc_model.password = Set(None);
        acc_model.username = Set(None);
        acc_model.phone = Set(None);
        acc_model.phone_version = Set(next_phone_version);
        acc_model.provider_ids = Set(Vec::new());
        acc_model.deleted_original_email_hash = Set(Some(email_hash));
        acc_model.updated_at = Set(now.into());
        acc_model.update(&txn).await?;

        // Lock links before tasks as in reconcile. Preserve uncertainty when a
        // creator has already claimed the task but has not recorded a remote id.
        txn.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT id FROM eic_scim_user_links
             WHERE realm_id=$1 AND user_id=$2 AND desired_active FOR UPDATE",
            [realm_id.into(), user_id.into()],
        ))
        .await?;
        txn.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "UPDATE eic_scim_outbound_tasks t SET status='superseded',updated_at=now(),
                outcome_unknown=t.outcome_unknown OR t.status='in_progress'
            FROM eic_scim_user_links l WHERE l.realm_id=$1 AND l.user_id=$2 AND l.desired_active
                AND t.link_id=l.id AND t.status IN ('pending','in_progress')",
            [realm_id.into(), user_id.into()],
        ))
        .await?;
        txn.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "WITH links AS (
                UPDATE eic_scim_user_links l SET desired_active=false,intent_version=intent_version+1,
                    link_status=CASE WHEN remote_user_id IS NOT NULL OR COALESCE((
                        SELECT outcome_unknown FROM eic_scim_outbound_tasks
                        WHERE link_id=l.id AND intent_version=l.intent_version
                        ORDER BY created_at DESC,id DESC LIMIT 1
                    ),false) THEN 'deactivating' ELSE 'deactivated' END,
                    downstream_session_note='unverified_independent_session',updated_at=now()
                WHERE realm_id=$1 AND user_id=$2 AND desired_active RETURNING *
            )
            INSERT INTO eic_scim_outbound_tasks(realm_id,client_app_id,user_id,link_id,operation,intent_version,status,outcome_unknown)
            SELECT realm_id,client_app_id,user_id,id,'deactivate',intent_version,'pending',remote_user_id IS NULL
            FROM links WHERE link_status='deactivating'",
            [realm_id.into(), user_id.into()],
        )).await?;

        // Purge attribute values including hidden values of deleted definitions (DEC-user-attributes-009).
        txn.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "DELETE FROM user_attribute_value WHERE realm_id = $1 AND user_id = $2",
            [realm_id.into(), user_id.into()],
        ))
        .await?;

        txn.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "DELETE FROM email_verification_code WHERE realm_id = $1 AND email = $2",
            [realm_id.into(), original_email.into()],
        ))
        .await?;

        txn.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "DELETE FROM user_client_grant WHERE realm_id = $1 AND user_id = $2",
            [realm_id.into(), user_id.into()],
        ))
        .await?;
        txn.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "DELETE FROM external_resource_grant WHERE realm_id = $1 AND user_id = $2",
            [realm_id.into(), user_id.into()],
        ))
        .await?;

        profile::Entity::update_many()
            .col_expr(
                profile::Column::Nickname,
                sea_orm::sea_query::Expr::value(None::<String>),
            )
            .col_expr(
                profile::Column::UpdatedAt,
                sea_orm::sea_query::Expr::value(sea_orm::prelude::DateTimeWithTimeZone::from(now)),
            )
            .filter(profile::Column::Id.eq(user_id))
            .exec(&txn)
            .await?;

        let config_ids: Vec<Uuid> = user_totp_config::Entity::find()
            .filter(user_totp_config::Column::UserId.eq(user_id))
            .all(&txn)
            .await?
            .into_iter()
            .map(|c| c.id)
            .collect();
        if !config_ids.is_empty() {
            user_totp_backup_codes::Entity::delete_many()
                .filter(user_totp_backup_codes::Column::UserTotpConfigId.is_in(config_ids))
                .exec(&txn)
                .await?;
            user_totp_config::Entity::delete_many()
                .filter(user_totp_config::Column::UserId.eq(user_id))
                .exec(&txn)
                .await?;
        }

        // Passkey credentials: no FK cascade on soft delete — remove explicitly.
        user_passkey_credential::Entity::delete_many()
            .filter(user_passkey_credential::Column::UserId.eq(user_id))
            .filter(user_passkey_credential::Column::RealmId.eq(realm_id))
            .exec(&txn)
            .await?;

        // OAuth provider bindings: the soft delete never fires the FK cascade,
        // so provider rows (open_id/union_id/email PII) are removed explicitly.
        use sea_orm::{ConnectionTrait, ExprTrait};
        let delete_stmt = sea_orm::sea_query::Query::delete()
            .from_table(sea_orm::sea_query::Alias::new("provider"))
            .cond_where(
                sea_orm::sea_query::Expr::col(sea_orm::sea_query::Alias::new("user_id"))
                    .eq(user_id),
            )
            .to_owned();
        txn.execute(&delete_stmt).await?;

        txn.commit().await?;
        Ok(())
    }
}

pub struct PostgresVerificationRepository {
    db: Arc<DatabaseConnection>,
}

impl PostgresVerificationRepository {
    pub fn new(db: Arc<DatabaseConnection>) -> Self {
        Self { db }
    }
}

impl UserVerificationRepository for PostgresVerificationRepository {
    async fn create_verification_code(
        &self,
        realm_id: &str,
        email: &str,
        code_type: &str,
        code: &str,
    ) -> Result<(), CoreError> {
        use herald_domain::security_constants::EMAIL_VERIFICATION_CODE_TTL_SECONDS;
        use herald_entity::email_verification_code;

        let now = chrono::Utc::now();
        let id = herald_domain::common::entities::generate_uuid_v7();

        // Newest-wins: older unconsumed codes only widen the leaked-code validity window.
        email_verification_code::Entity::delete_many()
            .filter(email_verification_code::Column::RealmId.eq(realm_id))
            .filter(email_verification_code::Column::Email.eq(email))
            .filter(email_verification_code::Column::Type.eq(code_type))
            .exec(&*self.db)
            .await?;

        // Expired-row sweep piggybacked on issuance (the table is bounded by newest-wins).
        let expired_cutoff = now
            .checked_sub_signed(chrono::Duration::seconds(
                EMAIL_VERIFICATION_CODE_TTL_SECONDS as i64,
            ))
            .expect("TTL cutoff fits the DateTime range")
            .fixed_offset();
        email_verification_code::Entity::delete_many()
            .filter(email_verification_code::Column::CreatedAt.lt(expired_cutoff))
            .exec(&*self.db)
            .await?;

        let active_model = email_verification_code::ActiveModel {
            id: sea_orm::Set(id),
            realm_id: sea_orm::Set(realm_id.to_string()),
            email: sea_orm::Set(email.to_string()),
            r#type: sea_orm::Set(code_type.to_string()),
            verification_code: sea_orm::Set(hash_verification_code(code)),
            created_at: sea_orm::Set(now.into()),
        };

        active_model.insert(&*self.db).await?;
        Ok(())
    }

    async fn verify_code(
        &self,
        realm_id: &str,
        email: &str,
        code_type: &str,
        code: &str,
    ) -> Result<bool, CoreError> {
        use herald_domain::security_constants::EMAIL_VERIFICATION_CODE_TTL_SECONDS;
        use herald_entity::email_verification_code;

        let cutoff = chrono::Utc::now()
            .checked_sub_signed(chrono::Duration::seconds(
                EMAIL_VERIFICATION_CODE_TTL_SECONDS as i64,
            ))
            .expect("TTL cutoff fits the DateTime range")
            .fixed_offset();
        // Digest-first; the plaintext arm only serves the deploy window (rows expire within the TTL).
        let result = email_verification_code::Entity::find()
            .filter(email_verification_code::Column::RealmId.eq(realm_id))
            .filter(email_verification_code::Column::Email.eq(email))
            .filter(email_verification_code::Column::Type.eq(code_type))
            .filter(
                sea_orm::Condition::any()
                    .add(
                        email_verification_code::Column::VerificationCode
                            .eq(hash_verification_code(code)),
                    )
                    .add(email_verification_code::Column::VerificationCode.eq(code)),
            )
            .filter(email_verification_code::Column::CreatedAt.gte(cutoff))
            .one(&*self.db)
            .await?;

        Ok(result.is_some())
    }

    async fn consume_code(&self, realm_id: &str, code: &str) -> Result<(), CoreError> {
        use herald_entity::email_verification_code;

        email_verification_code::Entity::delete_many()
            .filter(email_verification_code::Column::RealmId.eq(realm_id))
            .filter(
                sea_orm::Condition::any()
                    .add(
                        email_verification_code::Column::VerificationCode
                            .eq(hash_verification_code(code)),
                    )
                    .add(email_verification_code::Column::VerificationCode.eq(code)),
            )
            .exec(&*self.db)
            .await?;

        Ok(())
    }

    async fn consume_code_and_get_email(
        &self,
        realm_id: &str,
        code: &str,
    ) -> Result<Option<String>, CoreError> {
        use herald_domain::security_constants::EMAIL_VERIFICATION_CODE_TTL_SECONDS;
        use sea_orm::ConnectionTrait;

        let cutoff = chrono::Utc::now()
            .checked_sub_signed(chrono::Duration::seconds(
                EMAIL_VERIFICATION_CODE_TTL_SECONDS as i64,
            ))
            .expect("TTL cutoff fits the DateTime range");
        let row = self
            .db
            .query_one_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "DELETE FROM email_verification_code \
                 WHERE realm_id = $1 \
                   AND (verification_code = $2 OR verification_code = $3) \
                   AND created_at >= $4 \
                 RETURNING email",
                [
                    realm_id.into(),
                    hash_verification_code(code).into(),
                    code.into(),
                    cutoff.into(),
                ],
            ))
            .await?;
        match row {
            Some(r) => Ok(Some(r.try_get("", "email")?)),
            None => Ok(None),
        }
    }

    async fn get_email_by_code(
        &self,
        realm_id: &str,
        code: &str,
    ) -> Result<Option<String>, CoreError> {
        use herald_domain::security_constants::EMAIL_VERIFICATION_CODE_TTL_SECONDS;
        use herald_entity::email_verification_code;

        let cutoff = chrono::Utc::now()
            .checked_sub_signed(chrono::Duration::seconds(
                EMAIL_VERIFICATION_CODE_TTL_SECONDS as i64,
            ))
            .expect("TTL cutoff fits the DateTime range")
            .fixed_offset();
        let result = email_verification_code::Entity::find()
            .filter(email_verification_code::Column::RealmId.eq(realm_id))
            .filter(
                sea_orm::Condition::any()
                    .add(
                        email_verification_code::Column::VerificationCode
                            .eq(hash_verification_code(code)),
                    )
                    .add(email_verification_code::Column::VerificationCode.eq(code)),
            )
            .filter(email_verification_code::Column::CreatedAt.gte(cutoff))
            .one(&*self.db)
            .await?;

        Ok(result.map(|r| r.email))
    }

    async fn delete_code_by_type(
        &self,
        realm_id: &str,
        email: &str,
        code_type: &str,
    ) -> Result<(), CoreError> {
        use herald_entity::email_verification_code;

        email_verification_code::Entity::delete_many()
            .filter(email_verification_code::Column::RealmId.eq(realm_id))
            .filter(email_verification_code::Column::Email.eq(email))
            .filter(email_verification_code::Column::Type.eq(code_type))
            .exec(&*self.db)
            .await?;

        Ok(())
    }
}
