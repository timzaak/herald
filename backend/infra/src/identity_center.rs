use herald_domain::identity_center::{Access, Eligibility, evaluate_app_access_eligibility};
use sqlx::{Executor, FromRow, Postgres};
use uuid::Uuid;

#[derive(FromRow, Clone)]
pub struct AppAccess {
    pub id: Uuid,
    pub client_id: String,
    pub name: String,
    pub description: Option<String>,
    pub icon_url: Option<String>,
    pub login_url: Option<String>,
    pub enabled: bool,
    pub require_mfa: bool,
    pub assignment_required: bool,
    pub saml: bool,
    pub active: bool,
    pub assigned: bool,
    pub scim: bool,
    pub desired_active: bool,
    pub link_status: Option<String>,
    pub link_id: Option<Uuid>,
    pub task_status: Option<String>,
    pub outcome_unknown: bool,
}
impl AppAccess {
    pub fn eligibility(&self) -> Access {
        evaluate_app_access_eligibility(&Eligibility {
            active: self.active && self.enabled,
            managed: self.assignment_required,
            assigned: self.assigned,
            scim: self.scim,
            desired_active: self.desired_active,
            link_status: self.link_status.as_deref(),
            task_status: self.task_status.as_deref(),
            outcome_unknown: self.outcome_unknown,
        })
    }
}

/// One row per app: assignments, the current intent and its latest task (terminal tasks included).
/// An account counts as active while not Forbidden/Deleted — WaitVerified (0) stays usable
/// because social/OAuth logins proceed before email verification completes.
pub async fn access_rows<'a>(
    pool: impl Executor<'a, Database = Postgres>,
    realm: &str,
    user: Uuid,
    app: Option<Uuid>,
) -> Result<Vec<AppAccess>, sqlx::Error> {
    sqlx::query_as(r#"SELECT c.id,c.client_id,c.name,c.description,c.icon_url,c.login_url,c.enabled,c.require_mfa,c.assignment_required,
        a.status IN (0,1) active,COALESCE(sp.enabled,false) saml,COALESCE(cfg.enabled,false) scim,
        EXISTS(SELECT 1 FROM eic_assignment_sources s WHERE s.realm_id=c.realm_id AND s.client_app_id=c.id AND s.user_id=a.id) assigned,
        COALESCE(l.desired_active,false) desired_active,l.link_status,l.id link_id,t.status task_status,COALESCE(t.outcome_unknown,false) outcome_unknown
        FROM client_app c JOIN account a ON a.realm_id=c.realm_id AND a.id=$2
        LEFT JOIN eic_saml_sp_apps sp ON sp.client_app_id=c.id AND sp.realm_id=c.realm_id
        LEFT JOIN eic_scim_outbound_configs cfg ON cfg.client_app_id=c.id AND cfg.realm_id=c.realm_id
        LEFT JOIN eic_scim_user_links l ON l.client_app_id=c.id AND l.user_id=a.id AND l.realm_id=c.realm_id
        LEFT JOIN LATERAL (SELECT status,outcome_unknown FROM eic_scim_outbound_tasks WHERE link_id=l.id AND intent_version=l.intent_version ORDER BY created_at DESC,id DESC LIMIT 1) t ON true
        WHERE c.realm_id=$1 AND ($3::uuid IS NULL OR c.id=$3) ORDER BY c.name,c.id"#)
        .bind(realm)
        .bind(user)
        .bind(app)
        .fetch_all(pool)
        .await
}

/// Assignment writers lock the app. Disable already holds the account lock.
pub async fn reconcile(
    tx: &mut sqlx::PgConnection,
    realm: &str,
    app: Uuid,
    user: Uuid,
) -> Result<usize, sqlx::Error> {
    let link: Option<(Uuid, bool, Option<String>, i64, String)> = sqlx::query_as(
        "SELECT id,desired_active,remote_user_id,intent_version,link_status
        FROM eic_scim_user_links
        WHERE realm_id=$1 AND client_app_id=$2 AND user_id=$3 FOR UPDATE",
    )
    .bind(realm)
    .bind(app)
    .bind(user)
    .fetch_optional(&mut *tx)
    .await?;
    if link.is_none() {
        // No link yet to serialize against a concurrent account disable.
        sqlx::query("SELECT id FROM account WHERE id=$1 AND realm_id=$2 FOR SHARE")
            .bind(user)
            .bind(realm)
            .fetch_one(&mut *tx)
            .await?;
    }
    // Re-read after taking the link lock: a pre-lock snapshot can lag committed
    // disable/assignment changes under READ COMMITTED and mint an intent opposite
    // to reality (e.g. provisioning a just-disabled account, which can never terminate).
    let (assigned, enabled): (bool, bool) = sqlx::query_as(
        "SELECT a.status IN (0,1) AND EXISTS(SELECT 1
        FROM eic_assignment_sources
        WHERE realm_id=$1 AND client_app_id=$2 AND user_id=$3), EXISTS(SELECT 1
        FROM eic_scim_outbound_configs
        WHERE realm_id=$1 AND client_app_id=$2 AND enabled)
        FROM account a
        WHERE a.realm_id=$1 AND a.id=$3",
    )
    .bind(realm)
    .bind(app)
    .bind(user)
    .fetch_one(&mut *tx)
    .await?;
    if assigned && !enabled {
        return Ok(0);
    }
    let (id, version, remote, unknown) = if let Some((id, want, remote, version, state)) = link {
        let task = sqlx::query_as::<_, (String, bool)>(
            "SELECT status,outcome_unknown OR status='in_progress'
            FROM eic_scim_outbound_tasks
            WHERE link_id=$1 AND intent_version=$2
            ORDER BY created_at DESC,id DESC
            LIMIT 1 FOR UPDATE",
        )
        .bind(id)
        .bind(version)
        .fetch_optional(&mut *tx)
        .await?;
        let unknown = task.as_ref().is_some_and(|(_, unknown)| *unknown);
        if want == assigned {
            let status = task.as_ref().map(|(s, _)| s.as_str());
            if matches!(
                status,
                Some("pending" | "in_progress" | "paused_conflict" | "failed_permanent")
            ) || (!unknown
                && matches!(
                    (want, state.as_str(), status),
                    (true, "ready", Some("succeeded"))
                        | (false, "deactivated", Some("succeeded") | None)
                ))
            {
                return Ok(0);
            }
        }
        sqlx::query(
            "UPDATE eic_scim_outbound_tasks
            SET status='superseded',updated_at=now()
            WHERE link_id=$1 AND status IN ('in_progress','pending')",
        )
        .bind(id)
        .execute(&mut *tx)
        .await?;
        (id, version.saturating_add(1), remote.is_some(), unknown)
    } else if assigned {
        let id = sqlx::query_scalar("INSERT INTO eic_scim_user_links(realm_id,client_app_id,user_id,external_id,link_status)
            VALUES($1,$2,$3,$4,'provisioning')
            RETURNING id")
            .bind(realm)
            .bind(app)
            .bind(user)
            .bind(format!("herald:{realm}:{app}:{user}"))
            .fetch_one(&mut *tx)
            .await?;
        (id, 1, false, false)
    } else {
        return Ok(0);
    };
    let (status, op) = match (assigned, remote, unknown) {
        (true, true, _) => ("reactivating", "reactivate"),
        (true, false, _) => ("provisioning", "provision"),
        (false, false, false) => ("deactivated", ""),
        _ => ("deactivating", "deactivate"),
    };
    sqlx::query(
        "UPDATE eic_scim_user_links
        SET desired_active=$2,intent_version=$3,link_status=$4,updated_at=now(),
        downstream_session_note=CASE WHEN $4='deactivating' THEN 'unverified_independent_session'
        ELSE downstream_session_note END
        WHERE id=$1",
    )
    .bind(id)
    .bind(assigned)
    .bind(version)
    .bind(status)
    .execute(&mut *tx)
    .await?;
    if op.is_empty() {
        return Ok(0);
    }
    sqlx::query(
        "INSERT INTO eic_scim_outbound_tasks(realm_id,client_app_id,user_id,link_id,operation,
        intent_version,status,outcome_unknown)
        VALUES($1,$2,$3,$4,$5,$6,'pending',$7)",
    )
    .bind(realm)
    .bind(app)
    .bind(user)
    .bind(id)
    .bind(op)
    .bind(version)
    .bind(unknown)
    .execute(tx)
    .await?;
    Ok(1)
}

/// A crash after the epoch bump can repeat revocation, but cannot lose a pair.
pub async fn revoke_pending_sessions(
    pool: &sqlx::PgPool,
    tokens: &impl herald_domain::authentication::BrowserTokenService,
    batch: Option<Uuid>,
) -> anyhow::Result<()> {
    let mut tx = pool.begin().await?;
    let rows: Vec<(Uuid, Uuid, Uuid)> = if let Some(batch) = batch {
        // A synchronous 204 must include rows already claimed by the sweeper.
        sqlx::query_as(
            "SELECT id,user_id,client_app_id FROM eic_session_revocations
            WHERE batch_id=$1 ORDER BY next_run_at,id FOR UPDATE",
        )
        .bind(batch)
        .fetch_all(&mut *tx)
        .await?
    } else {
        sqlx::query_as(
            "SELECT id,user_id,client_app_id FROM eic_session_revocations
            WHERE next_run_at<=now() ORDER BY next_run_at,id LIMIT 50 FOR UPDATE SKIP LOCKED",
        )
        .fetch_all(&mut *tx)
        .await?
    };
    let mut failed = false;
    for (id, user, app) in rows {
        if let Err(error) = tokens
            .revoke_user_client_families(&user.to_string(), app)
            .await
        {
            tracing::error!(%error,%user,%app,"Assignment revocation pending");
            failed = true;
            sqlx::query("UPDATE eic_session_revocations SET next_run_at=now()+interval '30 seconds' WHERE id=$1").bind(id).execute(&mut *tx).await?;
        } else {
            sqlx::query("DELETE FROM eic_session_revocations WHERE id=$1")
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
    }
    tx.commit().await?;
    anyhow::ensure!(!failed, "Session revocation pending");
    Ok(())
}
