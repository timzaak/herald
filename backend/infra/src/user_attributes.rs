// Postgres repository for user attributes: definition CRUD with the
// in-transaction stored-value conflict check, per-user value reads, and the
// single-transaction merge write. Raw sqlx over the shared pool (flat-module
// style, same as webhook_outbound.rs).
//
// Lock protocol: value writes hold FOR SHARE on the
// involved definition rows for the whole merge transaction; definition
// updates take FOR UPDATE first — waiting for every in-flight value write
// to commit — so the conflict check that follows runs on a READ COMMITTED
// snapshot that includes those writes. This is what guarantees "a saved
// definition never leaves non-compliant stored values behind".

use std::collections::HashMap;
use std::sync::Arc;

use sqlx::PgPool;
use sqlx::Row;
use uuid::Uuid;

use herald_domain::user::UserStatus;
use herald_domain::user_attributes::{
    ATTRIBUTE_CONFLICT_SAMPLES, AttributeSurface, AttributeValueType, ConflictSample,
    DefinitionInput, DefinitionPatch, StoredAttributeValue, UserAttributeDefinition,
    UserAttributeError, UserAttributeRepository, compile_anchored_pattern, plan_value_writes,
    validate_values_with,
};

fn db_err(e: sqlx::Error) -> UserAttributeError {
    UserAttributeError::Database(e.to_string())
}

fn row_to_definition(
    row: &sqlx::postgres::PgRow,
) -> Result<UserAttributeDefinition, UserAttributeError> {
    let value_type_raw: String = row.try_get("value_type").map_err(db_err)?;
    let value_type = AttributeValueType::try_from_str(&value_type_raw).ok_or_else(|| {
        UserAttributeError::Database(format!(
            "unknown user_attribute value_type: {value_type_raw}"
        ))
    })?;
    Ok(UserAttributeDefinition {
        id: row.try_get("id").map_err(db_err)?,
        realm_id: row.try_get("realm_id").map_err(db_err)?,
        name: row.try_get("name").map_err(db_err)?,
        display_name: row.try_get("display_name").map_err(db_err)?,
        value_type,
        required: row.try_get("required").map_err(db_err)?,
        max_length: row.try_get("max_length").map_err(db_err)?,
        enum_options: row.try_get("enum_options").map_err(db_err)?,
        regex: row.try_get("regex").map_err(db_err)?,
        multi_value: row.try_get("multi_value").map_err(db_err)?,
        self_editable: row.try_get("self_editable").map_err(db_err)?,
        third_party_visible: row.try_get("third_party_visible").map_err(db_err)?,
        created_at: row.try_get("created_at").map_err(db_err)?,
        updated_at: row.try_get("updated_at").map_err(db_err)?,
    })
}

const DEFINITION_COLUMNS: &str = "id, realm_id, name, display_name, value_type, required, \
     max_length, enum_options, regex, multi_value, self_editable, third_party_visible, \
     created_at, updated_at";

/// 23505 on (realm_id, name) — the definition table's only unique key —
/// means a concurrent same-name declaration won the race.
fn is_unique_violation(e: &sqlx::Error) -> bool {
    if let sqlx::Error::Database(db) = e {
        return db.code().as_deref() == Some("23505");
    }
    false
}

/// Conflict check of a candidate definition against stored values, run
/// inside the save transaction AFTER the row lock. Users with no stored
/// value do not appear here at all (rows exist only for set values), which
/// is the DEC-user-attributes-007 "no value is not a conflict" rule.
fn collect_conflicts(
    candidate: &UserAttributeDefinition,
    stored: &[StoredAttributeValue],
) -> Option<(i64, Vec<ConflictSample>)> {
    // Compile the candidate's anchored regex once — every row is validated
    // against the same definition, and this runs inside the FOR UPDATE
    // row lock (a recompile per row would stretch the lock for nothing).
    let compiled = candidate
        .regex
        .as_ref()
        .and_then(|p| compile_anchored_pattern(p));
    let mut conflicting_users: i64 = 0;
    let mut samples: Vec<ConflictSample> = Vec::new();
    for row in stored {
        if !validate_values_with(candidate, &row.values, compiled.as_ref()).is_empty() {
            conflicting_users = conflicting_users.saturating_add(1);
            if samples.len() < ATTRIBUTE_CONFLICT_SAMPLES {
                samples.push(ConflictSample {
                    user_id: row.user_id,
                    values: row.values.clone(),
                });
            }
        }
    }
    if conflicting_users > 0 {
        Some((conflicting_users, samples))
    } else {
        None
    }
}

/// Stored values of one attribute name across the realm (hidden values of
/// deleted definitions included — same table, no FK), stable order so
/// conflict samples are deterministic.
async fn load_values_by_name(
    executor: impl sqlx::Executor<'_, Database = sqlx::Postgres>,
    realm_id: &str,
    attribute_name: &str,
) -> Result<Vec<StoredAttributeValue>, UserAttributeError> {
    let rows = sqlx::query(
        "SELECT user_id, values FROM user_attribute_value \
         WHERE realm_id = $1 AND attribute_name = $2 ORDER BY user_id",
    )
    .bind(realm_id)
    .bind(attribute_name)
    .fetch_all(executor)
    .await
    .map_err(db_err)?;
    rows.iter()
        .map(|row| {
            Ok(StoredAttributeValue {
                user_id: row.try_get("user_id").map_err(db_err)?,
                values: row.try_get("values").map_err(db_err)?,
            })
        })
        .collect()
}

pub struct PostgresUserAttributeRepository {
    pool: Arc<PgPool>,
}

impl PostgresUserAttributeRepository {
    pub fn new(pool: Arc<PgPool>) -> Self {
        Self { pool }
    }
}

impl UserAttributeRepository for PostgresUserAttributeRepository {
    async fn list_definitions(
        &self,
        realm_id: &str,
    ) -> Result<Vec<UserAttributeDefinition>, UserAttributeError> {
        let sql = format!(
            "SELECT {DEFINITION_COLUMNS} FROM user_attribute_definition \
             WHERE realm_id = $1 ORDER BY created_at, id"
        );
        let rows = sqlx::query(&sql)
            .bind(realm_id)
            .fetch_all(&*self.pool)
            .await
            .map_err(db_err)?;
        rows.iter().map(row_to_definition).collect()
    }

    async fn create_definition(
        &self,
        realm_id: &str,
        input: &DefinitionInput,
    ) -> Result<UserAttributeDefinition, UserAttributeError> {
        // No row exists to lock on create (a same-name re-declaration only
        // runs when the old definition row is gone, and in-flight value
        // writes are impossible for a name with no valid definition row),
        // so the check-then-insert pair inside one transaction plus the
        // unique key is the whole protocol.
        let mut tx = self.pool.begin().await.map_err(db_err)?;

        let exists: Option<i32> = sqlx::query_scalar(
            "SELECT 1 FROM user_attribute_definition WHERE realm_id = $1 AND name = $2",
        )
        .bind(realm_id)
        .bind(&input.name)
        .fetch_optional(&mut *tx)
        .await
        .map_err(db_err)?;
        if exists.is_some() {
            return Err(UserAttributeError::AttributeNameExists(input.name.clone()));
        }

        // Stored values of a previously deleted same-name definition
        // (hidden state) must satisfy the new rules before the declaration
        // is accepted (DEC-user-attributes-005).
        let stored = load_values_by_name(&mut *tx, realm_id, &input.name).await?;
        if let Some((conflicting_users, samples)) = collect_conflicts(&input.draft(), &stored) {
            return Err(UserAttributeError::AttributeConflict {
                attribute: input.name.clone(),
                conflicting_users,
                samples,
            });
        }

        let DefinitionInput { name, patch } = input;
        let insert_sql = format!(
            "INSERT INTO user_attribute_definition \
             (realm_id, name, display_name, value_type, required, max_length, enum_options, \
              regex, multi_value, self_editable, third_party_visible) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) \
             RETURNING {DEFINITION_COLUMNS}"
        );
        let row = sqlx::query(&insert_sql)
            .bind(realm_id)
            .bind(name)
            .bind(&patch.display_name)
            .bind(patch.value_type.as_str())
            .bind(patch.required)
            .bind(patch.max_length)
            .bind(&patch.enum_options)
            .bind(&patch.regex)
            .bind(patch.multi_value)
            .bind(patch.self_editable)
            .bind(patch.third_party_visible)
            .fetch_one(&mut *tx)
            .await;
        let row = match row {
            Ok(row) => row,
            Err(e) if is_unique_violation(&e) => {
                return Err(UserAttributeError::AttributeNameExists(input.name.clone()));
            }
            Err(e) => return Err(db_err(e)),
        };
        let definition = row_to_definition(&row)?;
        tx.commit().await.map_err(db_err)?;
        Ok(definition)
    }

    async fn update_definition(
        &self,
        realm_id: &str,
        name: &str,
        patch: &DefinitionPatch,
    ) -> Result<Option<UserAttributeDefinition>, UserAttributeError> {
        let mut tx = self.pool.begin().await.map_err(db_err)?;

        // FOR UPDATE first: wait for every in-flight value write (they hold
        // FOR SHARE) to commit, so the conflict check below runs on a
        // snapshot that includes them.
        let select_sql = format!(
            "SELECT {DEFINITION_COLUMNS} FROM user_attribute_definition \
             WHERE realm_id = $1 AND name = $2 FOR UPDATE"
        );
        let existing = sqlx::query(&select_sql)
            .bind(realm_id)
            .bind(name)
            .fetch_optional(&mut *tx)
            .await
            .map_err(db_err)?;
        if existing.is_none() {
            return Ok(None);
        }

        let stored = load_values_by_name(&mut *tx, realm_id, name).await?;
        if let Some((conflicting_users, samples)) = collect_conflicts(&patch.draft(name), &stored) {
            return Err(UserAttributeError::AttributeConflict {
                attribute: name.to_string(),
                conflicting_users,
                samples,
            });
        }

        let update_sql = format!(
            "UPDATE user_attribute_definition \
             SET display_name = $3, value_type = $4, required = $5, max_length = $6, \
                 enum_options = $7, regex = $8, multi_value = $9, self_editable = $10, \
                 third_party_visible = $11, updated_at = NOW() \
             WHERE realm_id = $1 AND name = $2 \
             RETURNING {DEFINITION_COLUMNS}"
        );
        let row = sqlx::query(&update_sql)
            .bind(realm_id)
            .bind(name)
            .bind(&patch.display_name)
            .bind(patch.value_type.as_str())
            .bind(patch.required)
            .bind(patch.max_length)
            .bind(&patch.enum_options)
            .bind(&patch.regex)
            .bind(patch.multi_value)
            .bind(patch.self_editable)
            .bind(patch.third_party_visible)
            .fetch_one(&mut *tx)
            .await
            .map_err(db_err)?;
        let definition = row_to_definition(&row)?;
        tx.commit().await.map_err(db_err)?;
        Ok(Some(definition))
    }

    async fn delete_definition(
        &self,
        realm_id: &str,
        name: &str,
    ) -> Result<Option<UserAttributeDefinition>, UserAttributeError> {
        // DELETE takes the exclusive row lock, so in-flight value writes
        // (FOR SHARE) block it until they commit — a delete never races a
        // write on the same definition row. Stored values are untouched
        // (hidden state, DEC-user-attributes-005).
        let sql = format!(
            "DELETE FROM user_attribute_definition WHERE realm_id = $1 AND name = $2 \
             RETURNING {DEFINITION_COLUMNS}"
        );
        let row = sqlx::query(&sql)
            .bind(realm_id)
            .bind(name)
            .fetch_optional(&*self.pool)
            .await
            .map_err(db_err)?;
        row.map(|row| row_to_definition(&row)).transpose()
    }

    async fn read_user_values(
        &self,
        realm_id: &str,
        user_id: Uuid,
    ) -> Result<HashMap<String, Vec<String>>, UserAttributeError> {
        let rows = sqlx::query(
            "SELECT attribute_name, values FROM user_attribute_value \
             WHERE realm_id = $1 AND user_id = $2",
        )
        .bind(realm_id)
        .bind(user_id)
        .fetch_all(&*self.pool)
        .await
        .map_err(db_err)?;
        let mut map = HashMap::with_capacity(rows.len());
        for row in &rows {
            let name: String = row.try_get("attribute_name").map_err(db_err)?;
            let values: Vec<String> = row.try_get("values").map_err(db_err)?;
            map.insert(name, values);
        }
        Ok(map)
    }

    async fn merge_write_values(
        &self,
        realm_id: &str,
        user_id: Uuid,
        surface: AttributeSurface,
        writes: &[(String, Option<Vec<String>>)],
    ) -> Result<(), UserAttributeError> {
        let mut tx = self.pool.begin().await.map_err(db_err)?;

        // Re-check the target user INSIDE the transaction. The face guards
        // (require_target_user / session middleware) read the account row
        // before this transaction starts, so a concurrent account deletion
        // (soft-delete + value purge in one transaction) could interleave:
        // its purge commits, then this merge re-INSERTs values for a
        // deleted user — no FK, no later cleanup (DEC-user-attributes-009).
        // FOR SHARE serializes us against the delete's account UPDATE:
        // either we commit first and the delete purges our rows, or we
        // observe Deleted and abort (hard delete: row gone → UserNotFound).
        let account_status: Option<i16> =
            sqlx::query_scalar("SELECT status FROM account WHERE id = $1 FOR SHARE")
                .bind(user_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(db_err)?;
        match account_status.map(UserStatus::from) {
            Some(UserStatus::Deleted) => return Err(UserAttributeError::UserDeleted),
            Some(_) => {}
            None => return Err(UserAttributeError::UserNotFound),
        }

        // FOR SHARE the involved definition rows for the whole transaction.
        // The Self face filters to selfEditable, so a declared-but-not-
        // self-editable name reads as undeclared — indistinguishable from
        // an unknown name (no definition-existence oracle).
        let names: Vec<String> = writes.iter().map(|(name, _)| name.clone()).collect();
        let select_sql = match surface {
            AttributeSurface::SelfFace => format!(
                "SELECT {DEFINITION_COLUMNS} FROM user_attribute_definition \
                 WHERE realm_id = $1 AND name = ANY($2) AND self_editable = TRUE FOR SHARE"
            ),
            _ => format!(
                "SELECT {DEFINITION_COLUMNS} FROM user_attribute_definition \
                 WHERE realm_id = $1 AND name = ANY($2) FOR SHARE"
            ),
        };
        let rows = sqlx::query(&select_sql)
            .bind(realm_id)
            .bind(&names)
            .fetch_all(&mut *tx)
            .await
            .map_err(db_err)?;
        let mut definitions: HashMap<String, UserAttributeDefinition> =
            HashMap::with_capacity(rows.len());
        for row in &rows {
            let definition = row_to_definition(row)?;
            definitions.insert(definition.name.clone(), definition);
        }

        // Validate everything before writing anything (all-or-nothing);
        // plan_value_writes reports missing names as attribute_undeclared.
        let ops = plan_value_writes(&definitions, writes)?;

        // Clear keys go out as one batched delete; set keys stay one
        // upsert per row (sqlx 0.8 cannot bind text[][] for a batched
        // INSERT..unnest, and a jsonb workaround costs more than the
        // round-trips it saves on a bounded attribute count).
        let clear_names: Vec<&str> = ops
            .iter()
            .filter_map(|(name, value)| value.is_none().then_some(name.as_str()))
            .collect();
        if !clear_names.is_empty() {
            sqlx::query(
                "DELETE FROM user_attribute_value \
                 WHERE realm_id = $1 AND user_id = $2 AND attribute_name = ANY($3)",
            )
            .bind(realm_id)
            .bind(user_id)
            .bind(&clear_names)
            .execute(&mut *tx)
            .await
            .map_err(db_err)?;
        }
        for (name, value) in ops {
            if let Some(values) = value {
                sqlx::query(
                    "INSERT INTO user_attribute_value \
                     (realm_id, user_id, attribute_name, values) \
                     VALUES ($1, $2, $3, $4) \
                     ON CONFLICT (realm_id, user_id, attribute_name) \
                     DO UPDATE SET values = EXCLUDED.values, updated_at = NOW()",
                )
                .bind(realm_id)
                .bind(user_id)
                .bind(&name)
                .bind(&values)
                .execute(&mut *tx)
                .await
                .map_err(db_err)?;
            }
        }
        tx.commit().await.map_err(db_err)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Lock-protocol regression: while a value
    // write holds FOR SHARE on the definition row, a concurrent definition
    // update must WAIT for it to commit before conflict-checking — and then
    // see the just-committed value. If either side degraded to a shared
    // lock, the update would check on a stale snapshot, miss the in-flight
    // write, and save a narrowed definition that leaves a non-compliant
    // stored value behind.
    #[tokio::test]
    async fn definition_update_waits_for_in_flight_value_write_and_conflicts() {
        let (_handle, pool, _conn) = herald_test_db::create_isolated_schema_database(4).await;
        let repo = Arc::new(PostgresUserAttributeRepository::new(Arc::new(pool.clone())));
        let realm = "ua-lock-protocol";

        // Declare an enum attribute wide enough to hold 'enterprise'.
        let input = DefinitionInput {
            name: "plan".to_string(),
            patch: DefinitionPatch {
                display_name: "Plan".to_string(),
                value_type: AttributeValueType::String,
                required: false,
                max_length: None,
                enum_options: Some(vec![
                    "free".to_string(),
                    "pro".to_string(),
                    "enterprise".to_string(),
                ]),
                regex: None,
                multi_value: false,
                self_editable: false,
                third_party_visible: false,
            },
        };
        repo.create_definition(realm, &input).await.unwrap();

        // tx1 = the in-flight value write: BEGIN, take FOR SHARE on the
        // definition row, then (while holding it) store 'enterprise'.
        let mut tx1 = pool.begin().await.unwrap();
        sqlx::query(
            "SELECT id FROM user_attribute_definition \
             WHERE realm_id = $1 AND name = 'plan' FOR SHARE",
        )
        .bind(realm)
        .execute(&mut *tx1)
        .await
        .unwrap();

        let user_id = Uuid::now_v7();
        let update_repo = Arc::clone(&repo);
        let update = tokio::spawn(async move {
            // Narrow the enum to free/pro — 'enterprise' conflicts.
            let patch = DefinitionPatch {
                display_name: "Plan".to_string(),
                value_type: AttributeValueType::String,
                required: false,
                max_length: None,
                enum_options: Some(vec!["free".to_string(), "pro".to_string()]),
                regex: None,
                multi_value: false,
                self_editable: false,
                third_party_visible: false,
            };
            update_repo.update_definition(realm, "plan", &patch).await
        });

        // Give the update a moment to reach the FOR UPDATE wait; it must
        // not finish while tx1 still holds the share lock.
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert!(
            !update.is_finished(),
            "definition update must block while a value write holds FOR SHARE"
        );

        // Complete the value write inside tx1 and commit — the lock is held
        // from the FOR SHARE until this commit.
        sqlx::query(
            "INSERT INTO user_attribute_value (realm_id, user_id, attribute_name, values) \
             VALUES ($1, $2, 'plan', $3)",
        )
        .bind(realm)
        .bind(user_id)
        .bind(vec!["enterprise".to_string()])
        .execute(&mut *tx1)
        .await
        .unwrap();
        tx1.commit().await.unwrap();

        // The update now acquires the row lock, re-reads committed values,
        // and must reject with a conflict that names the stored value.
        let outcome = update.await.unwrap();
        match outcome {
            Err(UserAttributeError::AttributeConflict {
                attribute,
                conflicting_users,
                samples,
            }) => {
                assert_eq!(attribute, "plan");
                assert_eq!(conflicting_users, 1);
                assert_eq!(samples.len(), 1);
                assert_eq!(samples[0].user_id, user_id);
                assert_eq!(samples[0].values, vec!["enterprise".to_string()]);
            }
            other => {
                panic!("expected AttributeConflict after the value write committed, got {other:?}")
            }
        }
    }

    // In-transaction account guard (DEC-user-attributes-009 closure): the
    // face guards read the account row outside the merge transaction, so a
    // concurrent deletion could interleave — its value purge commits, then
    // the merge re-INSERTs values for a deleted user with no FK and no
    // later cleanup. The guard inside the transaction must reject Deleted
    // (soft delete) and missing (hard delete) accounts.
    #[tokio::test]
    async fn merge_write_rejects_deleted_or_missing_user_in_transaction() {
        let (_handle, pool, _conn) = herald_test_db::create_isolated_schema_database(4).await;
        let repo = Arc::new(PostgresUserAttributeRepository::new(Arc::new(pool.clone())));
        let realm = "ua-merge-user-guard";

        let deleted_user = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO account (id, realm_id, email, status) VALUES ($1, $2, 'ua-guard@test', 3)",
        )
        .bind(deleted_user)
        .bind(realm)
        .execute(&pool)
        .await
        .unwrap();

        let writes = vec![("plan".to_string(), Some(vec!["free".to_string()]))];

        let err = repo
            .merge_write_values(realm, deleted_user, AttributeSurface::Admin, &writes)
            .await
            .unwrap_err();
        assert!(
            matches!(err, UserAttributeError::UserDeleted),
            "soft-deleted account must abort the merge inside the transaction, got {err:?}"
        );

        let err = repo
            .merge_write_values(realm, Uuid::now_v7(), AttributeSurface::Admin, &writes)
            .await
            .unwrap_err();
        assert!(
            matches!(err, UserAttributeError::UserNotFound),
            "hard-deleted (absent) account must abort the merge, got {err:?}"
        );
    }
}
