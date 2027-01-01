use chrono::{DateTime, Utc};
use herald_core::{
    domain::{audit::AuditAction, identity_center::OutboundScimConfig},
    infrastructure::{
        scim_outbound_client::{Failure, ScimClient},
        secret_sealing::{SecretScope, unseal_scoped_secret},
    },
};
use serde_json::{Value, json};
use sqlx::{PgPool, Row};
use uuid::Uuid;

pub struct ScimOutboundJob {
    pub config: OutboundScimConfig,
    pool: PgPool,
    secret: String,
    tokens: std::sync::Arc<herald_core::infrastructure::authentication::BrowserTokenStore>,
}
#[derive(sqlx::FromRow)]
struct Work {
    id: Uuid,
    realm_id: String,
    client_app_id: Uuid,
    user_id: Uuid,
    link_id: Uuid,
    operation: String,
    intent_version: i64,
    attempt_count: i32,
    max_attempts: i32,
    outcome_unknown: bool,
    locked_until: DateTime<Utc>,
    remote_user_id: Option<String>,
    external_id: String,
    email: String,
    nickname: Option<String>,
    base_url: String,
    bearer_token_ciphertext: String,
}
enum Outcome {
    Conflict(Value),
    Confirmed(Value),
    Stale,
}

impl ScimOutboundJob {
    pub fn new(
        pool: PgPool,
        secret: String,
        config: OutboundScimConfig,
        tokens: std::sync::Arc<herald_core::infrastructure::authentication::BrowserTokenStore>,
    ) -> Self {
        Self {
            pool,
            secret,
            config,
            tokens,
        }
    }
    pub async fn retry_revocations(&self) -> anyhow::Result<()> {
        herald_core::infrastructure::identity_center::revoke_pending_sessions(
            &self.pool,
            &*self.tokens,
            None,
        )
        .await
    }
    pub async fn run_batch(&self, limit: usize) -> anyhow::Result<usize> {
        // The scheduler also drives billing and revocation. Yield between claims
        // when a slow downstream has consumed the sweep interval.
        let started = tokio::time::Instant::now();
        let budget = std::time::Duration::from_secs(self.config.sweep_interval_secs.max(1));
        let mut processed = 0usize;
        let mut failure = None;
        for _ in 0..limit {
            match self.run_once().await {
                Ok(false) => break,
                Ok(true) => processed = processed.saturating_add(1),
                Err(error) => failure = Some(error),
            }
            if started.elapsed() >= budget {
                break;
            }
        }
        match failure {
            Some(error) => Err(error),
            None => Ok(processed),
        }
    }

    pub async fn run_once(&self) -> anyhow::Result<bool> {
        let Some(w) = sqlx::query_as::<_, Work>(r#"WITH candidate AS (
 SELECT t.id FROM eic_scim_outbound_tasks t JOIN eic_scim_outbound_configs c ON c.client_app_id=t.client_app_id AND c.realm_id=t.realm_id
 WHERE (c.enabled OR t.operation='deactivate') AND ((t.status='pending' AND t.next_run_at<=now()) OR (t.status='in_progress' AND t.locked_until<=now()))
 ORDER BY t.next_run_at,t.id LIMIT 1 FOR UPDATE OF t SKIP LOCKED
 ), claimed AS (
 UPDATE eic_scim_outbound_tasks t SET outcome_unknown=t.outcome_unknown OR t.status='in_progress',status='in_progress',attempt_count=attempt_count+1,locked_until=now()+interval '90 seconds',updated_at=now()
 FROM candidate WHERE t.id=candidate.id RETURNING t.*)
 SELECT t.*,l.remote_user_id,l.external_id,lower(a.email) email,p.nickname,c.base_url,c.bearer_token_ciphertext
 FROM claimed t JOIN eic_scim_user_links l ON l.id=t.link_id AND l.realm_id=t.realm_id
 JOIN account a ON a.id=t.user_id AND a.realm_id=t.realm_id LEFT JOIN profile p ON p.id=a.id
 JOIN eic_scim_outbound_configs c ON c.client_app_id=t.client_app_id AND c.realm_id=t.realm_id"#)
    .fetch_optional(&self.pool)
    .await?
    else {
        return Ok(false);
    };
        let result = self.execute(&w).await;
        self.finish(w, result).await?;
        Ok(true)
    }
    async fn current(&self, w: &Work) -> Result<bool, Failure> {
        sqlx::query_scalar("SELECT EXISTS(SELECT 1
            FROM eic_scim_outbound_tasks t
            JOIN eic_scim_user_links l ON l.id=t.link_id
            JOIN account a ON a.id=l.user_id
            JOIN eic_scim_outbound_configs c ON c.client_app_id=l.client_app_id
            WHERE t.id=$1 AND t.status='in_progress' AND t.locked_until=$2 AND t.locked_until>now() AND
            t.intent_version=l.intent_version AND (t.operation='deactivate')=(NOT l.desired_active)
            AND (NOT l.desired_active OR (c.enabled AND a.status IN (0,1) AND EXISTS(SELECT 1
            FROM eic_assignment_sources s
            WHERE s.realm_id=l.realm_id AND s.client_app_id=l.client_app_id AND s.user_id=l.user_id))))")
            .bind(w.id)
            .bind(w.locked_until)
            .fetch_one(&self.pool)
            .await
            .map_err(|_| Failure {
                status: 0,
                unknown: false,
            })
    }
    async fn execute(&self, w: &Work) -> Result<Outcome, Failure> {
        let token = unseal_scoped_secret(
            &self.secret,
            SecretScope::Scim(&w.realm_id, w.client_app_id),
            &w.bearer_token_ciphertext,
        )
        .map_err(|_| Failure::invalid())?;
        let client = ScimClient::new(&w.base_url, token, self.config.allow_loopback_in_non_prod)?;
        let want = w.operation != "deactivate";
        // A competing creator can win between the initial search and POST.
        // Classify its result even on the final attempt. Never POST twice in one sweep.
        let mut raced = false;
        let mut row = loop {
            if let Some(id) = &w.remote_user_id {
                break client.get(id).await?;
            }
            if let Some(row) = client.find("externalId", &w.external_id).await? {
                break row;
            }
            if !want {
                return Err(Failure {
                    status: 0,
                    unknown: true,
                });
            }
            if let Some(row) = client.find("userName", &w.email).await? {
                if row
                    .get("id")
                    .and_then(Value::as_str)
                    .is_none_or(str::is_empty)
                {
                    return Err(Failure::invalid());
                }
                if row.get("externalId").and_then(Value::as_str) != Some(w.external_id.as_str()) {
                    return Ok(Outcome::Conflict(row));
                }
                break row;
            }
            if raced {
                return Err(Failure {
                    status: 409,
                    unknown: true,
                });
            }
            if !self.current(w).await? {
                return Ok(Outcome::Stale);
            }
            match client
                .create(&w.external_id, &w.email, w.nickname.as_deref())
                .await
            {
                Err(Failure { status: 409, .. }) => raced = true,
                result => break result?,
            }
        };
        let id = row
            .get("id")
            .and_then(Value::as_str)
            .filter(|v| !v.is_empty())
            .ok_or(Failure {
                status: 0,
                unknown: true,
            })?
            .to_owned();
        if row.get("externalId").and_then(Value::as_str) != Some(w.external_id.as_str())
            && w.operation != "confirm_link"
        {
            return Err(Failure::invalid());
        }
        if row.get("active").and_then(Value::as_bool) != Some(want)
            || row.get("externalId").and_then(Value::as_str) != Some(w.external_id.as_str())
        {
            if !self.current(w).await? {
                return Ok(Outcome::Stale);
            }
            row = match client.patch_active(&id, &w.external_id, want).await {
                Err(Failure {
                    status: 405 | 501, ..
                }) => {
                    let mut latest = client.get(&id).await?;
                    // A PUT replaces the resource. Neither the downstream owner nor
                    // our local authorization may have changed during the fallback.
                    if latest.get("externalId") != row.get("externalId")
                        || latest.get("userName") != row.get("userName")
                    {
                        return Err(Failure::invalid());
                    }
                    let Some(latest_obj) = latest.as_object_mut() else {
                        return Err(Failure::invalid());
                    };
                    latest_obj.insert("active".to_string(), want.into());
                    latest_obj.insert("externalId".to_string(), w.external_id.clone().into());
                    if !self.current(w).await? {
                        return Ok(Outcome::Stale);
                    }
                    client.replace(&id, latest).await?
                }
                result => result?,
            };
            if row.is_null() {
                row = client.get(&id).await?;
            }
        }
        if row.get("active").and_then(Value::as_bool) != Some(want)
            || row.get("id").and_then(Value::as_str) != Some(id.as_str())
            || row.get("externalId").and_then(Value::as_str) != Some(w.external_id.as_str())
        {
            return Err(Failure {
                status: 0,
                unknown: true,
            });
        }
        Ok(Outcome::Confirmed(row))
    }
    async fn finish(&self, w: Work, outcome: Result<Outcome, Failure>) -> anyhow::Result<()> {
        let mut tx = self.pool.begin().await?;
        let Some(l) = sqlx::query("SELECT l.desired_active,l.intent_version,t.status,t.locked_until=$2 AND t.locked_until>now()
            valid, (a.status IN (0,1) AND c.enabled AND EXISTS(SELECT 1
            FROM eic_assignment_sources s
            WHERE s.realm_id=l.realm_id AND s.user_id=l.user_id AND s.client_app_id=l.client_app_id))
            eligible
            FROM eic_scim_user_links l
            JOIN eic_scim_outbound_tasks t ON t.link_id=l.id
            JOIN account a ON a.id=l.user_id
            JOIN eic_scim_outbound_configs c ON c.client_app_id=l.client_app_id
            WHERE t.id=$1
            FOR UPDATE OF l,t")
            .bind(w.id)
            .bind(w.locked_until)
            .fetch_optional(&mut *tx)
            .await?
        else {
            return Ok(());
        };
        let want: bool = l.get("desired_active");
        let version: i64 = l.get("intent_version");
        if version != w.intent_version
            || l.get::<String, _>("status") != "in_progress"
            || !l.get::<Option<bool>, _>("valid").unwrap_or(false)
            || want && !l.get::<bool, _>("eligible")
        {
            // Terminate the claimed task first: nothing revisits in_progress tasks, so
            // leaving it wedges the link (admin retry is refused while the latest task
            // is in_progress); 'superseded' also frees the one-active-task slot below.
            sqlx::query(
                "UPDATE eic_scim_outbound_tasks
                SET status='superseded',locked_until=NULL,updated_at=now()
                WHERE id=$1 AND locked_until=$2 AND status IN ('in_progress','superseded')",
            )
            .bind(w.id)
            .bind(w.locked_until)
            .execute(&mut *tx)
            .await?;
            // A superseded write may race a completed compensation. Recheck the latest intent.
            if matches!(
                outcome,
                Ok(Outcome::Confirmed(_)) | Err(Failure { unknown: true, .. })
            ) {
                sqlx::query("INSERT INTO eic_scim_outbound_tasks(realm_id,client_app_id,user_id,link_id,operation,
                    intent_version,status,outcome_unknown)
                    VALUES($1,$2,$3,$4,$5,$6,'pending',true)
                    ON CONFLICT (link_id)
                    WHERE status IN ('pending','in_progress') DO UPDATE
                    SET outcome_unknown=true,next_run_at=now(),status='pending',locked_until=NULL")
                    .bind(&w.realm_id)
                    .bind(w.client_app_id)
                    .bind(w.user_id)
                    .bind(w.link_id)
                    .bind(if want { "reactivate" } else { "deactivate" })
                    .bind(version)
                    .execute(&mut *tx)
                    .await?;
            }
            tx.commit().await?;
            return Ok(());
        }
        let mut unknown = false;
        let mut delay = 0;
        let mut http = None;
        let mut error = None;
        let mut error_message = None;
        let (status, link) = match outcome {
            Ok(Outcome::Confirmed(row)) => {
                sqlx::query("UPDATE eic_scim_user_links
                    SET remote_user_id=$2,remote_user_name=$3,remote_active=$4,last_synced_at=now(),
                    downstream_session_note='unverified_independent_session',conflict_summary_json=NULL,
                    conflict_remote_id=NULL
                    WHERE id=$1")
                    .bind(w.link_id)
                    .bind(row.get("id").and_then(Value::as_str))
                    .bind(row.get("userName").and_then(Value::as_str))
                    .bind(want)
                    .execute(&mut *tx)
                    .await?;
                ("succeeded", if want { "ready" } else { "deactivated" })
            }
            Ok(Outcome::Conflict(row)) => {
                let summary = json!({"remoteId":row.get("id"),"remoteUserName":row.get("userName"),"remoteEmail":row.get("emails").and_then(Value::as_array).and_then(|a| a.first()).and_then(|v| v.get("value")),"remoteDisplayName":row.get("displayName"),"remoteExternalId":row.get("externalId"),"remoteActive":row.get("active"),"alreadyLinkedToAnotherUser":false,"detectedAt":Utc::now()});
                sqlx::query("UPDATE eic_scim_user_links SET conflict_remote_id=$2,conflict_summary_json=$3 WHERE id=$1")
                    .bind(w.link_id)
                    .bind(row.get("id").and_then(Value::as_str))
                    .bind(summary)
                    .execute(&mut *tx)
                    .await?;
                ("paused_conflict", "conflict_pending")
            }
            Ok(Outcome::Stale) => {
                // Eligibility returned before finish (e.g. SCIM was re-enabled).
                sqlx::query(
                    "UPDATE eic_scim_outbound_tasks
                    SET status='pending',locked_until=NULL,updated_at=now()
                    WHERE id=$1 AND status='in_progress'",
                )
                .bind(w.id)
                .execute(&mut *tx)
                .await?;
                tx.commit().await?;
                return Ok(());
            }
            Err(f) => {
                unknown = w.outcome_unknown || f.unknown;
                http = Some(i32::from(f.status));
                let (code, message) = match f.status {
                    401 | 403 => (
                        "SCIM_CREDENTIAL_REJECTED",
                        "Downstream rejected the SCIM credentials (HTTP 401/403)",
                    ),
                    0 => (
                        "SCIM_NETWORK_ERROR",
                        "Could not reach the downstream SCIM endpoint",
                    ),
                    _ => (
                        "SCIM_REQUEST_FAILED",
                        "Downstream SCIM request failed; see last_http_status",
                    ),
                };
                error = Some(code);
                error_message = Some(message);
                let retry = matches!(f.status, 0 | 408 | 409 | 429 | 500..=599)
                    && w.attempt_count < w.max_attempts;
                if retry {
                    delay = match w.attempt_count {
                        1 => 10,
                        2 => 30,
                        3 => 90,
                        4 => 300,
                        _ => 900,
                    };
                    (
                        "pending",
                        match w.operation.as_str() {
                            "deactivate" => "deactivating",
                            "provision" => "provisioning",
                            _ => "reactivating",
                        },
                    )
                } else {
                    (
                        "failed_permanent",
                        match w.operation.as_str() {
                            "deactivate" => "deactivate_failed",
                            "provision" => "provision_failed",
                            _ => "reactivate_failed",
                        },
                    )
                }
            }
        };
        sqlx::query("UPDATE eic_scim_outbound_tasks
            SET status=$2,outcome_unknown=$3,last_http_status=$4,last_error_code=$5,last_error_message=$6,
            next_run_at=now()+make_interval(secs=>$7::integer),locked_until=NULL,updated_at=now()
            WHERE id=$1")
            .bind(w.id)
            .bind(status)
            .bind(unknown)
            .bind(http)
            .bind(error)
            .bind(error_message)
            .bind(delay)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "UPDATE eic_scim_user_links
            SET link_status=$2,last_error_code=$3,last_error_message=$4,updated_at=now()
            WHERE id=$1",
        )
        .bind(w.link_id)
        .bind(link)
        .bind(error)
        .bind(error_message)
        .execute(&mut *tx)
        .await?;
        sqlx::query("INSERT INTO audit_events(realm_id,category,action,actor_id,actor_type,target_type,target_id,
            result,details)
            VALUES($1,'user_management',$2,'worker','system',
            'scim_user_link',$3,$4,$5)")
            .bind(w.realm_id)
            .bind(json!(AuditAction::EicScimTaskTransition).as_str())
            .bind(w.link_id.to_string())
            .bind(if error.is_some() { "failure" } else { "success" })
            .bind(json!({
                "client_app_id": w.client_app_id,
                "user_id": w.user_id,
                "operation": w.operation,
                "new_status": link,
                "error_code": error
            }))
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }
}
