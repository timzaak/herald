mod types;
use axum::{
    Extension, Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{delete, get, post, put},
};
use herald_api_base::application::http::{
    common::auth_utils::AdminIdentity,
    server::api_entities::{ApiError, ApiResult},
    state::AppState,
    valid::Valid,
};
use herald_core::domain::{
    audit::{AuditAction, AuditTargetType},
    authentication::Identity,
    client::is_system_builtin_client,
    user::UserStatus,
};
use herald_core::infrastructure::identity_center::{AppAccess, access_rows, reconcile};
use serde_json::{Value, json};
use sqlx::{PgConnection, Postgres, Row, Transaction};
use types::*;
use uuid::Uuid;

type Tx = Transaction<'static, Postgres>;
type ResultApi<T> = Result<ApiResult<T>, ApiError>;
fn db(e: sqlx::Error) -> ApiError {
    if matches!(e, sqlx::Error::RowNotFound) {
        return ApiError::not_found("Resource not found");
    }
    if let Some(err) = e.as_database_error()
        && err.is_unique_violation()
    {
        let code = match err.table() {
            Some("eic_employee_groups") => "EIC_GROUP_NAME_CONFLICT",
            Some("eic_scim_user_links") => "EIC_SCIM_REMOTE_ALREADY_LINKED",
            Some("eic_saml_sp_apps") => "EIC_SAML_SP_ENTITY_CONFLICT",
            _ => "conflict",
        };
        return conflict(code);
    }
    tracing::error!(code=?e.as_database_error().and_then(|e|e.code()),"Identity center database operation failed");
    ApiError::internal("Identity center operation failed")
}
fn conflict(code: &str) -> ApiError {
    ApiError::with_error_code(StatusCode::CONFLICT, code, code)
}
fn invalid(code: &str) -> ApiError {
    ApiError::with_error_code(StatusCode::BAD_REQUEST, code, code)
}
async fn authorize(
    state: &AppState,
    identity: Identity,
    permissions: &[&str],
    action: &str,
) -> Result<AdminIdentity, ApiError> {
    let admin = AdminIdentity::require(identity, "identity center")?;
    for permission in permissions {
        admin.require_permission(state, permission, action).await?;
    }
    Ok(admin)
}
async fn audit(
    tx: &mut PgConnection,
    a: &AdminIdentity,
    action: AuditAction,
    id: Uuid,
    target: AuditTargetType,
    details: Value,
) -> Result<(), ApiError> {
    let category = match target {
        AuditTargetType::EmployeeGroup | AuditTargetType::User | AuditTargetType::ScimUserLink => {
            "user_management"
        }
        AuditTargetType::SamlIdpCertificate => "realm_management",
        _ => "o_auth",
    };
    sqlx::query("INSERT INTO audit_events(realm_id,category,action,actor_id,actor_type,target_type,target_id,
        result,details)
        VALUES($1,$2,$3,$4,'admin',$5,$6,'success',$7)")
        .bind(a.realm_id())
        .bind(category)
        .bind(json!(action).as_str())
        .bind(a.user_id_string())
        .bind(json!(target).as_str())
        .bind(id.to_string())
        .bind(details)
        .execute(tx)
        .await
        .map_err(db)?;
    Ok(())
}
/// Search patterns wrap the bound value in `'%'||$n||'%'`: escaping keeps
/// admin search matching literal text.
fn escape_ilike(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}
async fn lock_app(tx: &mut PgConnection, r: &str, id: Uuid) -> Result<bool, ApiError> {
    let (client, managed): (String, bool) = sqlx::query_as("SELECT client_id,assignment_required FROM client_app WHERE realm_id=$1 AND id=$2 FOR UPDATE")
        .bind(r)
        .bind(id)
        .fetch_one(tx)
        .await
        .map_err(db)?;
    if is_system_builtin_client(&client) {
        return Err(invalid("EIC_BUILTIN_CLIENT_IMMUTABLE"));
    }
    Ok(managed)
}
async fn lock_group(tx: &mut PgConnection, r: &str, id: Uuid) -> Result<(), ApiError> {
    sqlx::query("SELECT id FROM eic_employee_groups WHERE realm_id=$1 AND id=$2 FOR UPDATE")
        .bind(r)
        .bind(id)
        .fetch_one(tx)
        .await
        .map_err(db)?;
    Ok(())
}

async fn groups(
    state: &AppState,
    r: &str,
    id: Option<Uuid>,
    user: Option<Uuid>,
    search: Option<&str>,
    page: u32,
    size: u32,
) -> Result<Vec<EmployeeGroupSummary>, ApiError> {
    sqlx::query_as(
        "SELECT g.*,(SELECT count(*)
        FROM eic_employee_group_members m
        WHERE m.group_id=g.id) member_count,(SELECT count(*)
        FROM eic_app_assignments x
        WHERE x.group_id=g.id) assigned_app_count
        FROM eic_employee_groups g
        WHERE g.realm_id=$1 AND ($2::uuid IS NULL OR id=$2) AND ($3::uuid IS NULL OR EXISTS(SELECT 1
        FROM eic_employee_group_members
        WHERE group_id=g.id AND user_id=$3)) AND ($4::text IS NULL OR g.name ILIKE '%'||$4||'%')
        ORDER BY g.name,id OFFSET $5
        LIMIT $6",
    )
    .bind(r)
    .bind(id)
    .bind(user)
    .bind(search.map(escape_ilike))
    .bind(i64::from(page.saturating_sub(1)).saturating_mul(i64::from(size)))
    .bind(i64::from(size))
    .fetch_all(&state.pool)
    .await
    .map_err(db)
}
async fn summary(state: &AppState, r: &str, id: Uuid) -> Result<EmployeeGroupSummary, ApiError> {
    groups(state, r, Some(id), None, None, 1, 1)
        .await?
        .pop()
        .ok_or_else(|| ApiError::not_found("Group not found"))
}
async fn save_group(
    state: &AppState,
    a: &AdminIdentity,
    id: Option<Uuid>,
    body: UpsertEmployeeGroupRequest,
) -> ResultApi<EmployeeGroupSummary> {
    let name = body.name.trim();
    if name.is_empty() {
        return Err(ApiError::bad_request("Group name required"));
    }
    let mut tx = state.pool.begin().await.map_err(db)?;
    let (sql, action) = if id.is_some() {
        (
            "UPDATE eic_employee_groups
            SET name=$2,description=$3,updated_at=NOW()
            WHERE id=$4 AND realm_id=$1
            RETURNING id",
            AuditAction::EicGroupUpdate,
        )
    } else {
        (
            "INSERT INTO eic_employee_groups(realm_id,name,description,id) VALUES($1,$2,$3,$4) RETURNING id",
            AuditAction::EicGroupCreate,
        )
    };
    let key = sqlx::query_scalar(sql)
        .bind(a.realm_id())
        .bind(name)
        .bind(body.description)
        .bind(id.unwrap_or_else(Uuid::now_v7))
        .fetch_one(&mut *tx)
        .await
        .map_err(db)?;
    audit(
        &mut tx,
        a,
        action,
        key,
        AuditTargetType::EmployeeGroup,
        json!({"group_name":name}),
    )
    .await?;
    tx.commit().await.map_err(db)?;
    let item = summary(state, a.realm_id(), key).await?;
    Ok(if id.is_some() {
        ApiResult::ok(item)
    } else {
        ApiResult::created(item)
    })
}
async fn source_users(tx: &mut PgConnection, r: &str, app: Uuid) -> Result<Vec<Uuid>, ApiError> {
    sqlx::query_scalar(
        "SELECT DISTINCT user_id
        FROM eic_assignment_sources
        WHERE realm_id=$1 AND client_app_id=$2
        ORDER BY user_id",
    )
    .bind(r)
    .bind(app)
    .fetch_all(tx)
    .await
    .map_err(db)
}
async fn group_apps(tx: &mut PgConnection, r: &str, g: Uuid) -> Result<Vec<Uuid>, ApiError> {
    sqlx::query_scalar(
        "SELECT c.id
        FROM client_app c
        JOIN eic_app_assignments a ON a.client_app_id=c.id
        WHERE c.realm_id=$1 AND a.realm_id=$1 AND a.group_id=$2
        ORDER BY c.id
        FOR UPDATE OF c",
    )
    .bind(r)
    .bind(g)
    .fetch_all(tx)
    .await
    .map_err(db)
}
async fn finish_removal(
    state: &AppState,
    mut tx: Tx,
    a: &AdminIdentity,
    before: Vec<(Uuid, Vec<Uuid>)>,
    id: Uuid,
    action: AuditAction,
    details: Value,
) -> ResultApi<()> {
    let batch = Uuid::now_v7();
    let mut revoked = Vec::new();
    for (app, users) in before {
        let after = source_users(&mut tx, a.realm_id(), app).await?;
        for user in users {
            if after.binary_search(&user).is_err() {
                reconcile(&mut tx, a.realm_id(), app, user)
                    .await
                    .map_err(db)?;
                sqlx::query("INSERT INTO eic_session_revocations(batch_id,user_id,client_app_id,next_run_at) VALUES($1,$2,$3,now()+interval '30 seconds')")
                    .bind(batch).bind(user).bind(app).execute(&mut *tx).await.map_err(db)?;
                revoked.push((user, app));
            }
        }
    }
    audit(
        &mut tx,
        a,
        action,
        id,
        if action == AuditAction::EicAppAssignmentDelete {
            AuditTargetType::ClientApp
        } else {
            AuditTargetType::EmployeeGroup
        },
        json!({"removed":details,"revoked":revoked}),
    )
    .await?;
    tx.commit().await.map_err(db)?;
    if !revoked.is_empty() {
        herald_core::infrastructure::identity_center::revoke_pending_sessions(
            &state.pool,
            &*state.browser_token_service,
            Some(batch),
        )
        .await
        .map_err(|_| {
            ApiError::with_error_code(
                StatusCode::SERVICE_UNAVAILABLE,
                "EIC_REVOCATION_PENDING",
                "Assignment removed, session revocation queued",
            )
        })?;
    }
    Ok(ApiResult::no_content())
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/saml-idp", get(get_realm_saml_idp_config))
        .route(
            "/saml-idp/certificates/standby",
            post(generate_standby_saml_idp_cert),
        )
        .route(
            "/saml-idp/certificates/activate-standby",
            post(activate_standby_saml_idp_cert),
        )
        .route(
            "/saml-idp/certificates/{certId}",
            delete(retire_saml_idp_cert),
        )
        .route("/apps/{clientAppId}/saml-sp", get(get_app_saml_sp_config))
        .route("/saml-sp/parse-metadata", post(parse_saml_sp_metadata_xml))
        .route(
            "/apps/{clientAppId}/saml-sp",
            put(upsert_app_saml_sp_config),
        )
        .route(
            "/apps/{clientAppId}/saml-sp",
            delete(delete_app_saml_sp_config),
        )
        .route(
            "/users/{userId}/restore-preview",
            get(get_user_restore_preview),
        )
        .route("/users/{userId}/restore", post(confirm_user_restore))
        .route(
            "/users/{userId}/offboarding-summary",
            get(get_user_offboarding_summary),
        )
        .route(
            "/apps/{clientAppId}/scim-outbound",
            get(get_app_scim_outbound_config),
        )
        .route(
            "/apps/{clientAppId}/scim-outbound",
            put(upsert_app_scim_outbound_config),
        )
        .route(
            "/apps/{clientAppId}/scim-outbound/links",
            get(list_app_scim_provisioning_links),
        )
        .route(
            "/apps/{clientAppId}/scim-outbound/links/{linkId}/retry",
            post(retry_scim_provisioning_link),
        )
        .route(
            "/apps/{clientAppId}/scim-outbound/links/{linkId}/confirm-conflict",
            post(confirm_scim_conflict_link),
        )
        .route(
            "/apps/{clientAppId}/scim-outbound/links/{linkId}/cancel-conflict",
            post(cancel_scim_conflict_link),
        )
        .route("/users/{userId}/apps", get(list_user_app_assignments))
        .route("/groups/{groupId}/apps", get(list_group_app_assignments))
        .route("/groups", get(list_employee_groups))
        .route("/groups", post(create_employee_group))
        .route("/groups/{groupId}", put(update_employee_group))
        .route("/groups/{groupId}", get(get_employee_group))
        .route("/users/{userId}/groups", get(list_user_groups))
        .route("/groups/{groupId}", delete(delete_employee_group))
        .route(
            "/groups/{groupId}/members",
            post(add_employee_group_members),
        )
        .route(
            "/groups/{groupId}/members/{userId}",
            delete(remove_employee_group_member),
        )
        .route(
            "/apps/{clientAppId}/assignments",
            post(create_app_assignments),
        )
        .route(
            "/apps/{clientAppId}/assignments/{assignmentId}",
            delete(delete_app_assignment),
        )
        .route("/apps/{clientAppId}/assignments", get(list_app_assignments))
}

#[utoipa::path(get,path="/api/identity-center/groups",operation_id="listEmployeeGroups",params(("page"=Option<u32>,Query),("pageSize"=Option<u32>,Query),("search"=Option<String>,Query)),responses((status=200,body=PaginatedEmployeeGroupsResponse)),security(("bearer_auth"=[])))]
pub async fn list_employee_groups(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Query(q): Query<ListEmployeeGroupsQuery>,
) -> ResultApi<PaginatedEmployeeGroupsResponse> {
    let a = authorize(&state, identity, &["users"], "view").await?;
    let r = a.realm_id();
    let page = q.page.unwrap_or(1).max(1);
    let page_size = q.page_size.unwrap_or(20).clamp(1, 100);
    let items = groups(&state, r, None, None, q.search.as_deref(), page, page_size).await?;
    let total = sqlx::query_scalar(
        "SELECT count(*)
        FROM eic_employee_groups
        WHERE realm_id=$1 AND ($2::text IS NULL OR name ILIKE '%'||$2||'%')",
    )
    .bind(r)
    .bind(q.search.as_deref().map(escape_ilike))
    .fetch_one(&state.pool)
    .await
    .map_err(db)?;
    Ok(ApiResult::ok(PaginatedEmployeeGroupsResponse {
        items,
        total,
        page,
        page_size,
    }))
}

#[utoipa::path(post,path="/api/identity-center/groups",operation_id="createEmployeeGroup",request_body=UpsertEmployeeGroupRequest,responses((status=201,body=EmployeeGroupSummary)),security(("bearer_auth"=[])))]
pub async fn create_employee_group(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Valid(Json(q)): Valid<Json<UpsertEmployeeGroupRequest>>,
) -> ResultApi<EmployeeGroupSummary> {
    let a = authorize(&state, identity, &["users"], "manage").await?;
    save_group(&state, &a, None, q).await
}

#[utoipa::path(put,path="/api/identity-center/groups/{groupId}",operation_id="updateEmployeeGroup",params(("groupId"=Uuid,Path)),request_body=UpsertEmployeeGroupRequest,responses((status=200,body=EmployeeGroupSummary)),security(("bearer_auth"=[])))]
pub async fn update_employee_group(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path(id): Path<Uuid>,
    Valid(Json(q)): Valid<Json<UpsertEmployeeGroupRequest>>,
) -> ResultApi<EmployeeGroupSummary> {
    let a = authorize(&state, identity, &["users"], "manage").await?;
    save_group(&state, &a, Some(id), q).await
}

#[utoipa::path(get,path="/api/identity-center/groups/{groupId}",operation_id="getEmployeeGroup",params(("groupId"=Uuid,Path),("page"=Option<u32>,Query),("pageSize"=Option<u32>,Query)),responses((status=200,body=EmployeeGroupDetailResponse)),security(("bearer_auth"=[])))]
pub async fn get_employee_group(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path(id): Path<Uuid>,
    Query(q): Query<ListEmployeeGroupsQuery>,
) -> ResultApi<EmployeeGroupDetailResponse> {
    let a = authorize(&state, identity, &["users"], "view").await?;
    let r = a.realm_id();
    let group = summary(&state, r, id).await?;
    let page = q.page.unwrap_or(1).max(1);
    let page_size = q.page_size.unwrap_or(20).clamp(1, 100);
    let members = sqlx::query(
        "SELECT a.id,a.email,p.nickname,a.status,m.created_at
        FROM eic_employee_group_members m
        JOIN account a ON a.id=m.user_id AND a.realm_id=m.realm_id LEFT JOIN profile p ON p.id=a.id
        WHERE m.realm_id=$1 AND m.group_id=$2
        ORDER BY m.created_at,a.id OFFSET $3
        LIMIT $4",
    )
    .bind(r)
    .bind(id)
    .bind(i64::from(page.saturating_sub(1)).saturating_mul(i64::from(page_size)))
    .bind(i64::from(page_size))
    .fetch_all(&state.pool)
    .await
    .map_err(db)?
    .into_iter()
    .map(|x| EmployeeGroupMemberDto {
        user_id: x.get("id"),
        email: x.get("email"),
        nickname: x.get("nickname"),
        status: UserStatus::from(x.get::<i16, _>("status")),
        joined_at: x.get("created_at"),
    })
    .collect();
    Ok(ApiResult::ok(EmployeeGroupDetailResponse {
        total_members: group.member_count,
        group,
        members,
        page,
        page_size,
    }))
}

#[utoipa::path(get,path="/api/identity-center/users/{userId}/groups",operation_id="listUserGroups",params(("userId"=Uuid,Path)),responses((status=200,body=Vec<EmployeeGroupSummary>)),security(("bearer_auth"=[])))]
pub async fn list_user_groups(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path(id): Path<Uuid>,
) -> ResultApi<Vec<EmployeeGroupSummary>> {
    let a = authorize(&state, identity, &["users"], "view").await?;
    let r = a.realm_id();
    account(&state, r, id).await?;
    Ok(ApiResult::ok(
        groups(&state, r, None, Some(id), None, 1, u32::MAX).await?,
    ))
}

#[utoipa::path(delete,path="/api/identity-center/groups/{groupId}",operation_id="deleteEmployeeGroup",params(("groupId"=Uuid,Path)),responses((status=204,body=())),security(("bearer_auth"=[])))]
pub async fn delete_employee_group(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path(id): Path<Uuid>,
) -> ResultApi<()> {
    let a = authorize(&state, identity, &["users"], "manage").await?;
    let r = a.realm_id();
    let mut tx = state.pool.begin().await.map_err(db)?;
    lock_group(&mut tx, r, id).await?;
    let mut before = vec![];
    for app in group_apps(&mut tx, r, id).await? {
        before.push((app, source_users(&mut tx, r, app).await?));
    }
    let name: String = sqlx::query_scalar(
        "DELETE FROM eic_employee_groups WHERE id=$1 AND realm_id=$2 RETURNING name",
    )
    .bind(id)
    .bind(r)
    .fetch_one(&mut *tx)
    .await
    .map_err(db)?;
    finish_removal(
        &state,
        tx,
        &a,
        before,
        id,
        AuditAction::EicGroupDelete,
        json!(name),
    )
    .await
}

#[utoipa::path(post,path="/api/identity-center/groups/{groupId}/members",operation_id="addEmployeeGroupMembers",params(("groupId"=Uuid,Path)),request_body=AddEmployeeGroupMembersRequest,responses((status=200,body=GroupMemberMutationResponse)),security(("bearer_auth"=[])))]
pub async fn add_employee_group_members(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path(id): Path<Uuid>,
    Valid(Json(q)): Valid<Json<AddEmployeeGroupMembersRequest>>,
) -> ResultApi<GroupMemberMutationResponse> {
    let a = authorize(&state, identity, &["users"], "manage").await?;
    let r = a.realm_id();
    let mut tx = state.pool.begin().await.map_err(db)?;
    lock_group(&mut tx, r, id).await?;
    let affected_app_ids = group_apps(&mut tx, r, id).await?;
    let mut added_count: usize = 0;
    let mut enqueued_scim_tasks: usize = 0;
    for &uid in &q.user_ids {
        check_user(&mut tx, r, uid).await?;
        if sqlx::query(
            "INSERT INTO eic_employee_group_members(realm_id,group_id,user_id,created_by)
            VALUES($1,$2,$3,$4)
            ON CONFLICT DO NOTHING",
        )
        .bind(r)
        .bind(id)
        .bind(uid)
        .bind(a.user_id())
        .execute(&mut *tx)
        .await
        .map_err(db)?
        .rows_affected()
            > 0
        {
            added_count = added_count.saturating_add(1);
            for &app in &affected_app_ids {
                enqueued_scim_tasks = enqueued_scim_tasks
                    .saturating_add(reconcile(&mut tx, r, app, uid).await.map_err(db)?);
            }
        }
    }
    audit(
        &mut tx,
        &a,
        AuditAction::EicGroupMemberAdd,
        id,
        AuditTargetType::EmployeeGroup,
        json!({"added_count":added_count,"user_ids":q.user_ids}),
    )
    .await?;
    tx.commit().await.map_err(db)?;
    Ok(ApiResult::ok(GroupMemberMutationResponse {
        group_id: id,
        added_count,
        skipped_existing_count: q.user_ids.len().saturating_sub(added_count),
        affected_app_ids,
        enqueued_scim_tasks,
    }))
}

#[utoipa::path(delete,path="/api/identity-center/groups/{groupId}/members/{userId}",operation_id="removeEmployeeGroupMember",params(("groupId"=Uuid,Path),("userId"=Uuid,Path)),responses((status=204,body=())),security(("bearer_auth"=[])))]
pub async fn remove_employee_group_member(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path((id, other)): Path<(Uuid, Uuid)>,
) -> ResultApi<()> {
    let a = authorize(&state, identity, &["users"], "manage").await?;
    let r = a.realm_id();
    let mut tx = state.pool.begin().await.map_err(db)?;
    lock_group(&mut tx, r, id).await?;
    let before = group_apps(&mut tx, r, id)
        .await?
        .into_iter()
        .map(|app| (app, vec![other]))
        .collect();
    sqlx::query(
        "DELETE
        FROM eic_employee_group_members
        WHERE group_id=$1 AND user_id=$2 AND realm_id=$3
        RETURNING id",
    )
    .bind(id)
    .bind(other)
    .bind(r)
    .fetch_one(&mut *tx)
    .await
    .map_err(db)?;
    finish_removal(
        &state,
        tx,
        &a,
        before,
        id,
        AuditAction::EicGroupMemberRemove,
        json!(other),
    )
    .await
}

#[utoipa::path(post,path="/api/identity-center/apps/{clientAppId}/assignments",operation_id="createAppAssignments",params(("clientAppId"=Uuid,Path)),request_body=CreateAppAssignmentsRequest,responses((status=200,body=AppAssignmentsResponse)),security(("bearer_auth"=[])))]
pub async fn create_app_assignments(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path(id): Path<Uuid>,
    Valid(Json(q)): Valid<Json<CreateAppAssignmentsRequest>>,
) -> ResultApi<AppAssignmentsResponse> {
    let a = authorize(&state, identity, &["users", "clients"], "manage").await?;
    let r = a.realm_id();
    let mut tx = state.pool.begin().await.map_err(db)?;
    if q.user_ids.is_empty() && q.group_ids.is_empty() {
        return Err(ApiError::bad_request("Missing principals"));
    }
    let mut gs = q.group_ids.clone();
    gs.sort();
    for &g in &gs {
        lock_group(&mut tx, r, g).await?;
    }
    lock_app(&mut tx, r, id).await?;
    let before = source_users(&mut tx, r, id).await?;
    for &user in &q.user_ids {
        check_user(&mut tx, r, user).await?;
    }
    for (kind, u, g) in q
        .user_ids
        .iter()
        .map(|u| ("user", Some(*u), None))
        .chain(gs.iter().map(|g| ("group", None, Some(*g))))
    {
        sqlx::query("INSERT INTO eic_app_assignments(realm_id,client_app_id,principal_type,user_id,group_id,
            created_by)
            VALUES($1,$2,$3,$4,$5,$6)
            ON CONFLICT DO NOTHING")
            .bind(r)
            .bind(id)
            .bind(kind)
            .bind(u)
            .bind(g)
            .bind(a.user_id())
            .execute(&mut *tx)
            .await
            .map_err(db)?;
    }
    for user in source_users(&mut tx, r, id).await? {
        if before.binary_search(&user).is_err() {
            reconcile(&mut tx, r, id, user).await.map_err(db)?;
        }
    }
    audit(
        &mut tx,
        &a,
        AuditAction::EicAppAssignmentCreate,
        id,
        AuditTargetType::ClientApp,
        json!({"user_ids":q.user_ids,"group_ids":gs}),
    )
    .await?;
    tx.commit().await.map_err(db)?;
    assignments(&state, r, id).await
}

#[utoipa::path(delete,path="/api/identity-center/apps/{clientAppId}/assignments/{assignmentId}",operation_id="deleteAppAssignment",params(("clientAppId"=Uuid,Path),("assignmentId"=Uuid,Path)),responses((status=204,body=())),security(("bearer_auth"=[])))]
pub async fn delete_app_assignment(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path((id, other)): Path<(Uuid, Uuid)>,
) -> ResultApi<()> {
    let a = authorize(&state, identity, &["users", "clients"], "manage").await?;
    let r = a.realm_id();
    let mut tx = state.pool.begin().await.map_err(db)?;
    lock_app(&mut tx, r, id).await?;
    let before = vec![(id, source_users(&mut tx, r, id).await?)];
    let principal: Uuid = sqlx::query_scalar(
        "DELETE
        FROM eic_app_assignments
        WHERE realm_id=$1 AND client_app_id=$2 AND id=$3
        RETURNING COALESCE(user_id,group_id)",
    )
    .bind(r)
    .bind(id)
    .bind(other)
    .fetch_one(&mut *tx)
    .await
    .map_err(db)?;
    finish_removal(
        &state,
        tx,
        &a,
        before,
        id,
        AuditAction::EicAppAssignmentDelete,
        json!(principal),
    )
    .await
}

#[utoipa::path(get,path="/api/identity-center/apps/{clientAppId}/assignments",operation_id="listAppAssignments",params(("clientAppId"=Uuid,Path)),responses((status=200,body=AppAssignmentsResponse)),security(("bearer_auth"=[])))]
pub async fn list_app_assignments(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path(id): Path<Uuid>,
) -> ResultApi<AppAssignmentsResponse> {
    let a = authorize(&state, identity, &["users", "clients"], "view").await?;
    let r = a.realm_id();
    assignments(&state, r, id).await
}
async fn account(state: &AppState, r: &str, id: Uuid) -> Result<(String, i16, bool), ApiError> {
    sqlx::query_as("SELECT email,status,sessions_revoked FROM account WHERE realm_id=$1 AND id=$2")
        .bind(r)
        .bind(id)
        .fetch_one(&state.pool)
        .await
        .map_err(db)
}
async fn check_user(tx: &mut PgConnection, r: &str, id: Uuid) -> Result<(), ApiError> {
    sqlx::query("SELECT id FROM account WHERE realm_id=$1 AND id=$2 AND status<>3")
        .bind(r)
        .bind(id)
        .fetch_one(tx)
        .await
        .map_err(db)?;
    Ok(())
}
async fn sources(
    tx: &mut PgConnection,
    r: &str,
    id: Uuid,
    user: Uuid,
) -> Result<Vec<AssignmentSourceDto>, ApiError> {
    sqlx::query_as("SELECT CASE WHEN group_id IS NULL THEN 'direct' ELSE 'group' END source_type,assignment_id,
        group_id,group_name,assigned_at
        FROM eic_assignment_sources
        WHERE realm_id=$1 AND client_app_id=$2 AND user_id=$3
        ORDER BY assignment_id")
        .bind(r)
        .bind(id)
        .bind(user)
        .fetch_all(tx)
        .await
        .map_err(db)
}
fn status(access: &herald_core::domain::identity_center::Access) -> (String, String) {
    use herald_core::domain::identity_center::Access;
    (
        match access {
            Access::Ready => "ready",
            Access::Pending => "provisioning",
            _ => "blocked",
        }
        .into(),
        access.error_code().unwrap_or("READY").into(),
    )
}
async fn assignments(state: &AppState, r: &str, id: Uuid) -> ResultApi<AppAssignmentsResponse> {
    let (assignment_required, outbound_scim_enabled) = sqlx::query_as(
        "SELECT c.assignment_required,COALESCE(cfg.enabled,false)
        FROM client_app c LEFT JOIN eic_scim_outbound_configs cfg ON c.id=cfg.client_app_id
        WHERE c.realm_id=$1 AND c.id=$2",
    )
    .bind(r)
    .bind(id)
    .fetch_one(&state.pool)
    .await
    .map_err(db)?;
    let direct_and_group_assignments = sqlx::query(
        "SELECT x.*,a.email,p.nickname,a.status,g.name,(SELECT count(*)
        FROM eic_employee_group_members
        WHERE group_id=g.id) members
        FROM eic_app_assignments x LEFT JOIN account a ON a.id=x.user_id AND a.realm_id=x.realm_id
        LEFT JOIN profile p ON p.id=a.id LEFT JOIN eic_employee_groups g ON g.id=x.group_id AND
        g.realm_id=x.realm_id
        WHERE x.realm_id=$1 AND x.client_app_id=$2
        ORDER BY x.id",
    )
    .bind(r)
    .bind(id)
    .fetch_all(&state.pool)
    .await
    .map_err(db)?
    .into_iter()
    .map(|x| {
        let group_id: Option<Uuid> = x.get("group_id");
        DirectOrGroupAssignmentDto {
            assignment_id: x.get("id"),
            principal_type: if group_id.is_some() {
                AssignmentPrincipalType::Group
            } else {
                AssignmentPrincipalType::User
            },
            user_id: x.get("user_id"),
            user_email: x.get("email"),
            user_nickname: x.get("nickname"),
            user_status: x.get::<Option<i16>, _>("status").map(UserStatus::from),
            group_id,
            group_name: x.get("name"),
            group_member_count: group_id.map(|_| x.get("members")),
            created_at: x.get("created_at"),
        }
    })
    .collect();
    let mut effective_employees = vec![];
    let rows = sqlx::query(
        "SELECT a.id,a.email,p.nickname,a.status,l.id link_id,l.downstream_session_note
        FROM account a LEFT JOIN profile p ON p.id=a.id LEFT JOIN eic_scim_user_links l ON
        l.user_id=a.id AND l.client_app_id=$2
        WHERE a.realm_id=$1 AND EXISTS(SELECT 1
        FROM eic_assignment_sources s
        WHERE s.realm_id=$1 AND s.user_id=a.id AND s.client_app_id=$2)
        ORDER BY a.id",
    )
    .bind(r)
    .bind(id)
    .fetch_all(&state.pool)
    .await
    .map_err(db)?;
    for x in rows {
        let user_id = x.get("id");
        let Some(row) = access_rows(&state.pool, r, user_id, Some(id))
            .await
            .map_err(db)?
            .pop()
        else {
            continue;
        };
        let (access_status, access_reason_code) = status(&row.eligibility());
        let mut conn = state.pool.acquire().await.map_err(db)?;
        effective_employees.push(EffectiveAssignedEmployeeDto {
            user_id,
            email: x.get("email"),
            nickname: x.get("nickname"),
            user_status: UserStatus::from(x.get::<i16, _>("status")),
            sources: sources(&mut conn, r, id, user_id).await?,
            access_status,
            access_reason_code,
            scim_link_id: x.get("link_id"),
            scim_link_status: row.link_status,
            downstream_session_note: x
                .get::<Option<String>, _>("downstream_session_note")
                .unwrap_or_else(|| "not_applicable".into()),
        });
    }
    Ok(ApiResult::ok(AppAssignmentsResponse {
        client_app_id: id,
        assignment_required,
        outbound_scim_enabled,
        direct_and_group_assignments,
        effective_employees,
    }))
}

#[utoipa::path(get,path="/api/identity-center/apps/{clientAppId}/scim-outbound",operation_id="getAppScimOutboundConfig",params(("clientAppId"=Uuid,Path)),responses((status=200,body=AppScimOutboundConfigResponse)),security(("bearer_auth"=[])))]
pub async fn get_app_scim_outbound_config(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path(id): Path<Uuid>,
) -> ResultApi<AppScimOutboundConfigResponse> {
    let a = authorize(&state, identity, &["clients"], "view").await?;
    let r = a.realm_id();
    Ok(ApiResult::ok(scim_config(&state, r, id).await?))
}

#[utoipa::path(put,path="/api/identity-center/apps/{clientAppId}/scim-outbound",operation_id="upsertAppScimOutboundConfig",params(("clientAppId"=Uuid,Path)),request_body=UpsertAppScimOutboundConfigRequest,responses((status=200,body=AppScimOutboundConfigResponse)),security(("bearer_auth"=[])))]
pub async fn upsert_app_scim_outbound_config(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path(id): Path<Uuid>,
    Valid(Json(q)): Valid<Json<UpsertAppScimOutboundConfigRequest>>,
) -> ResultApi<AppScimOutboundConfigResponse> {
    let a = authorize(&state, identity, &["clients"], "manage").await?;
    save_scim(&state, &a, id, q).await
}

#[utoipa::path(get,path="/api/identity-center/apps/{clientAppId}/scim-outbound/links",operation_id="listAppScimProvisioningLinks",params(("clientAppId"=Uuid,Path),("page"=Option<u32>,Query),("pageSize"=Option<u32>,Query),("status"=Option<String>,Query),("search"=Option<String>,Query)),responses((status=200,body=PaginatedScimProvisioningLinksResponse)),security(("bearer_auth"=[])))]
pub async fn list_app_scim_provisioning_links(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path(id): Path<Uuid>,
    Query(q): Query<ListScimProvisioningLinksQuery>,
) -> ResultApi<PaginatedScimProvisioningLinksResponse> {
    let a = authorize(&state, identity, &["clients"], "view").await?;
    let r = a.realm_id();
    scim_config(&state, r, id).await?;
    let page = q.page.unwrap_or(1).max(1);
    let page_size = q.page_size.unwrap_or(20).clamp(1, 100);
    let total: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)
        FROM eic_scim_user_links l
        JOIN account a ON a.id=l.user_id
        WHERE l.realm_id=$1 AND l.client_app_id=$2 AND ($3::text IS NULL OR l.link_status=$3) AND
        ($4::text IS NULL OR a.email ILIKE '%'||$4||'%')",
    )
    .bind(r)
    .bind(id)
    .bind(q.status.clone())
    .bind(q.search.clone().as_deref().map(escape_ilike))
    .fetch_one(&state.pool)
    .await
    .map_err(db)?;
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT l.id
        FROM eic_scim_user_links l
        JOIN account a ON a.id=l.user_id
        WHERE l.realm_id=$1 AND l.client_app_id=$2 AND ($3::text IS NULL OR l.link_status=$3) AND
        ($4::text IS NULL OR a.email ILIKE '%'||$4||'%')
        ORDER BY l.updated_at DESC,l.id
        LIMIT $5 OFFSET $6",
    )
    .bind(r)
    .bind(id)
    .bind(q.status)
    .bind(q.search.as_deref().map(escape_ilike))
    .bind(page_size as i64)
    .bind(page.saturating_sub(1).saturating_mul(page_size) as i64)
    .fetch_all(&state.pool)
    .await
    .map_err(db)?;
    let mut items = vec![];
    for link in ids {
        items.push(link_info(&state, r, id, link, None).await?)
    }
    Ok(ApiResult::ok(PaginatedScimProvisioningLinksResponse {
        items,
        total,
        page,
        page_size,
    }))
}

#[utoipa::path(post,path="/api/identity-center/apps/{clientAppId}/scim-outbound/links/{linkId}/retry",operation_id="retryScimProvisioningLink",params(("clientAppId"=Uuid,Path),("linkId"=Uuid,Path)),responses((status=200,body=ScimProvisioningLinkDto)),security(("bearer_auth"=[])))]
pub async fn retry_scim_provisioning_link(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path((id, other)): Path<(Uuid, Uuid)>,
) -> ResultApi<ScimProvisioningLinkDto> {
    let a = authorize(&state, identity, &["clients"], "manage").await?;
    change_link(
        &state,
        &a,
        id,
        other,
        AuditAction::EicScimTaskTransition,
        None,
    )
    .await
}

#[utoipa::path(post,path="/api/identity-center/apps/{clientAppId}/scim-outbound/links/{linkId}/confirm-conflict",operation_id="confirmScimConflictLink",params(("clientAppId"=Uuid,Path),("linkId"=Uuid,Path)),request_body=ConfirmScimConflictRequest,responses((status=200,body=ScimProvisioningLinkDto)),security(("bearer_auth"=[])))]
pub async fn confirm_scim_conflict_link(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path((id, other)): Path<(Uuid, Uuid)>,
    Json(q): Json<ConfirmScimConflictRequest>,
) -> ResultApi<ScimProvisioningLinkDto> {
    let a = authorize(&state, identity, &["clients"], "manage").await?;
    if !q.confirmed {
        return Err(conflict("EIC_SCIM_CONFLICT_STATE_INVALID"));
    }
    change_link(
        &state,
        &a,
        id,
        other,
        AuditAction::EicScimConflictConfirm,
        Some(q.expected_remote_id),
    )
    .await
}

#[utoipa::path(post,path="/api/identity-center/apps/{clientAppId}/scim-outbound/links/{linkId}/cancel-conflict",operation_id="cancelScimConflictLink",params(("clientAppId"=Uuid,Path),("linkId"=Uuid,Path)),responses((status=200,body=ScimProvisioningLinkDto)),security(("bearer_auth"=[])))]
pub async fn cancel_scim_conflict_link(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path((id, other)): Path<(Uuid, Uuid)>,
) -> ResultApi<ScimProvisioningLinkDto> {
    let a = authorize(&state, identity, &["clients"], "manage").await?;
    change_link(
        &state,
        &a,
        id,
        other,
        AuditAction::EicScimConflictCancel,
        None,
    )
    .await
}

#[utoipa::path(get,path="/api/identity-center/users/{userId}/apps",operation_id="listUserAppAssignments",params(("userId"=Uuid,Path)),responses((status=200,body=UserAppAssignmentsResponse)),security(("bearer_auth"=[])))]
pub async fn list_user_app_assignments(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path(id): Path<Uuid>,
) -> ResultApi<UserAppAssignmentsResponse> {
    let a = authorize(&state, identity, &["users", "clients"], "view").await?;
    let r = a.realm_id();
    let (_, st, _) = account(&state, r, id).await?;
    let mut apps = vec![];
    for row in access_rows(&state.pool, r, id, None)
        .await
        .map_err(db)?
        .into_iter()
        .filter(|x| x.assigned)
    {
        let (herald_access_status, access_reason_code) = status(&row.eligibility());
        let scim_link = if let Some(link) = row.link_id {
            Some(link_info(&state, r, row.id, link, Some(row.clone())).await?)
        } else {
            None
        };
        let mut conn = state.pool.acquire().await.map_err(db)?;
        apps.push(UserAssignedAppDto {
            client_app_id: row.id,
            client_id: row.client_id,
            client_name: row.name,
            enabled: row.enabled,
            protocol: if row.saml {
                EicAppProtocol::Saml
            } else {
                EicAppProtocol::Oidc
            },
            assignment_required: row.assignment_required,
            require_mfa: row.require_mfa,
            sources: sources(&mut conn, r, row.id, id).await?,
            herald_access_status,
            access_reason_code,
            outbound_scim_enabled: row.scim,
            scim_link,
        })
    }
    Ok(ApiResult::ok(UserAppAssignmentsResponse {
        user_id: id,
        user_status: UserStatus::from(st),
        groups: groups(&state, r, None, Some(id), None, 1, u32::MAX).await?,
        apps,
    }))
}

#[utoipa::path(get,path="/api/identity-center/groups/{groupId}/apps",operation_id="listGroupAppAssignments",params(("groupId"=Uuid,Path)),responses((status=200,body=Vec<GroupAppAssignmentDto>)),security(("bearer_auth"=[])))]
pub async fn list_group_app_assignments(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path(id): Path<Uuid>,
) -> ResultApi<Vec<GroupAppAssignmentDto>> {
    let a = authorize(&state, identity, &["users", "clients"], "view").await?;
    let r = a.realm_id();
    summary(&state, r, id).await?;
    let items = sqlx::query_as(
        "SELECT c.id client_app_id,c.client_id,c.name client_name,x.id assignment_id,CASE WHEN
        sp.enabled THEN 'saml' ELSE 'oidc' END protocol,c.assignment_required,COALESCE(cfg.enabled,
        false) outbound_scim_enabled
        FROM eic_app_assignments x
        JOIN client_app c ON c.id=x.client_app_id LEFT JOIN eic_saml_sp_apps sp ON
        sp.client_app_id=c.id LEFT JOIN eic_scim_outbound_configs cfg ON cfg.client_app_id=c.id
        WHERE x.realm_id=$1 AND c.realm_id=$1 AND x.group_id=$2
        ORDER BY c.name,c.id",
    )
    .bind(r)
    .bind(id)
    .fetch_all(&state.pool)
    .await
    .map_err(db)?;
    Ok(ApiResult::ok(items))
}

async fn scim_config(
    state: &AppState,
    r: &str,
    id: Uuid,
) -> Result<AppScimOutboundConfigResponse, ApiError> {
    let x = sqlx::query(
        "SELECT c.client_id,s.*
        FROM client_app c LEFT JOIN eic_scim_outbound_configs s ON c.id=s.client_app_id AND
        c.realm_id=s.realm_id
        WHERE c.id=$1 AND c.realm_id=$2",
    )
    .bind(id)
    .bind(r)
    .fetch_one(&state.pool)
    .await
    .map_err(db)?;
    if is_system_builtin_client(x.get("client_id")) {
        return Err(invalid("EIC_BUILTIN_CLIENT_IMMUTABLE"));
    }
    let base_url: Option<String> = x.get("base_url");
    Ok(AppScimOutboundConfigResponse {
        client_app_id: id,
        configured: base_url.is_some(),
        enabled: x.get::<Option<bool>, _>("enabled").unwrap_or(false),
        has_bearer_token: base_url.is_some(),
        base_url,
        credentials_updated_at: x.get("credentials_updated_at"),
        updated_at: x.get("updated_at"),
    })
}
async fn save_scim(
    state: &AppState,
    a: &AdminIdentity,
    id: Uuid,
    q: UpsertAppScimOutboundConfigRequest,
) -> ResultApi<AppScimOutboundConfigResponse> {
    use herald_core::infrastructure::{
        scim_outbound_client::endpoint,
        secret_sealing::{SecretScope, seal_scoped_secret},
    };
    let r = a.realm_id();
    let url = endpoint(
        &q.base_url,
        state.outbound_scim_config.allow_loopback_in_non_prod,
    )
    .ok_or_else(|| invalid("EIC_SCIM_INVALID_ENDPOINT"))?
    .to_string();
    let mut tx = state.pool.begin().await.map_err(db)?;
    if !lock_app(&mut tx, r, id).await? && q.enabled {
        return Err(ApiError::bad_request(
            "Assignments required before enabling SCIM",
        ));
    }
    let previous: Option<String> =
        sqlx::query_scalar("SELECT base_url FROM eic_scim_outbound_configs WHERE client_app_id=$1")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(db)?;
    let changed = previous.as_deref() != Some(&url);
    if changed
        && sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM eic_scim_user_links WHERE client_app_id=$1)",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await
        .map_err(db)?
    {
        return Err(invalid("EIC_SCIM_INVALID_ENDPOINT"));
    }
    let secret = q.bearer_token.filter(|s| !s.trim().is_empty());
    if let Some(secret) = &secret {
        let sealed = seal_scoped_secret(&state.jwt_secret, SecretScope::Scim(r, id), secret)
            .map_err(|_| ApiError::internal("Cannot seal SCIM token"))?;
        sqlx::query(
            "INSERT INTO eic_scim_outbound_configs(realm_id,client_app_id,base_url,enabled,
            bearer_token_ciphertext)
            VALUES($1,$2,$3,$4,$5) ON CONFLICT(client_app_id) DO UPDATE
            SET enabled=$4,base_url=$3,bearer_token_ciphertext=$5,credentials_updated_at=now(),
            updated_at=now()",
        )
        .bind(r)
        .bind(id)
        .bind(&url)
        .bind(q.enabled)
        .bind(sealed)
        .execute(&mut *tx)
        .await
        .map_err(db)?;
    } else {
        if changed {
            return Err(invalid("EIC_SCIM_TOKEN_REQUIRED"));
        }
        sqlx::query("UPDATE eic_scim_outbound_configs SET enabled=$2,updated_at=now() WHERE client_app_id=$1")
            .bind(id)
            .bind(q.enabled)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
    }
    if q.enabled {
        for user in source_users(&mut tx, r, id).await? {
            reconcile(&mut tx, r, id, user).await.map_err(db)?;
        }
    }
    audit(
        &mut tx,
        a,
        AuditAction::EicScimConfigUpsert,
        id,
        AuditTargetType::ClientApp,
        json!({"enabled":q.enabled,"base_url":url,"token_rotated":secret.is_some()}),
    )
    .await?;
    tx.commit().await.map_err(db)?;
    Ok(ApiResult::ok(scim_config(state, r, id).await?))
}
async fn link_info(
    state: &AppState,
    r: &str,
    id: Uuid,
    link: Uuid,
    access: Option<AppAccess>,
) -> Result<ScimProvisioningLinkDto, ApiError> {
    let x = sqlx::query(
        "SELECT l.*,a.email,p.nickname,a.status user_status,t.status task_status,t.operation,
        t.next_run_at,COALESCE(t.attempt_count,0) attempts, COALESCE(t.outcome_unknown,false)
        unknown,EXISTS(SELECT 1
        FROM eic_scim_user_links y
        WHERE y.client_app_id=l.client_app_id AND y.remote_user_id=l.conflict_remote_id AND
        y.user_id<>l.user_id) taken
        FROM eic_scim_user_links l
        JOIN account a ON a.id=l.user_id AND a.realm_id=l.realm_id LEFT JOIN profile p ON p.id=a.id
        LEFT JOIN LATERAL (SELECT *
        FROM eic_scim_outbound_tasks
        WHERE link_id=l.id AND intent_version=l.intent_version
        ORDER BY created_at DESC,id DESC
        LIMIT 1)t ON true
        WHERE l.realm_id=$1 AND l.client_app_id=$2 AND l.id=$3",
    )
    .bind(r)
    .bind(id)
    .bind(link)
    .fetch_one(&state.pool)
    .await
    .map_err(db)?;
    let user_id = x.get("user_id");
    let access = match access {
        Some(access) => access,
        None => access_rows(&state.pool, r, user_id, Some(id))
            .await
            .map_err(db)?
            .pop()
            .ok_or_else(|| ApiError::not_found("Employee not found"))?,
    };
    let mut conflict_summary: Option<ScimConflictSummaryDto> = x
        .get::<Option<Value>, _>("conflict_summary_json")
        .map(serde_json::from_value)
        .transpose()
        .map_err(|_| ApiError::internal("Invalid conflict record"))?;
    if let Some(item) = &mut conflict_summary {
        item.already_linked_to_another_user = x.get("taken")
    }
    let link_status: String = x.get("link_status");
    let outcome_unknown = x.get("unknown");
    let task_status: Option<String> = x.get("task_status");
    Ok(ScimProvisioningLinkDto {
        link_id: link,
        client_app_id: id,
        user_id,
        herald_email: x.get("email"),
        herald_nickname: x.get("nickname"),
        herald_user_status: UserStatus::from(x.get::<i16, _>("user_status")),
        has_effective_assignment: access.assigned,
        herald_access_status: status(&access.eligibility()).0,
        external_id: x.get("external_id"),
        remote_user_id: x.get("remote_user_id"),
        remote_user_name: x.get("remote_user_name"),
        remote_active: x.get("remote_active"),
        can_retry: retryable(&link_status, task_status.as_deref(), outcome_unknown),
        can_resolve_conflict: link_status.starts_with("conflict_"),
        link_status,
        task_status,
        task_operation: x.get("operation"),
        attempt_count: x.get("attempts"),
        outcome_unknown,
        next_run_at: x.get("next_run_at"),
        downstream_session_note: x.get("downstream_session_note"),
        conflict_summary,
        last_error_code: x.get("last_error_code"),
        last_error_message: x.get("last_error_message"),
        last_synced_at: x.get("last_synced_at"),
        updated_at: x.get("updated_at"),
    })
}
fn retryable(link: &str, task: Option<&str>, unknown: bool) -> bool {
    !matches!(task, Some("pending" | "in_progress"))
        && (link.ends_with("_failed")
            || link == "conflict_cancelled"
            || unknown
            || task == Some("superseded"))
}

async fn change_link(
    state: &AppState,
    a: &AdminIdentity,
    id: Uuid,
    link: Uuid,
    action: AuditAction,
    expected: Option<String>,
) -> ResultApi<ScimProvisioningLinkDto> {
    let r = a.realm_id();
    let mut tx = state.pool.begin().await.map_err(db)?;
    lock_app(&mut tx, r, id).await?;
    let l = sqlx::query(
        "SELECT l.*,t.operation,t.status task_status,t.outcome_unknown
        FROM eic_scim_user_links l LEFT JOIN LATERAL (SELECT *
        FROM eic_scim_outbound_tasks
        WHERE link_id=l.id AND intent_version=l.intent_version
        ORDER BY created_at DESC,id DESC
        LIMIT 1)t ON true
        WHERE l.realm_id=$1 AND l.client_app_id=$2 AND l.id=$3
        FOR UPDATE OF l",
    )
    .bind(r)
    .bind(id)
    .bind(link)
    .fetch_one(&mut *tx)
    .await
    .map_err(db)?;
    let st: &str = l.get("link_status");
    let user: Uuid = l.get("user_id");
    let want: bool = l.get("desired_active");
    let unknown = l.get::<Option<bool>, _>("outcome_unknown").unwrap_or(false);
    let bad = || conflict("EIC_SCIM_CONFLICT_STATE_INVALID");
    if action != AuditAction::EicScimTaskTransition
        && !matches!(st, "conflict_pending" | "conflict_cancelled")
    {
        return Err(bad());
    }
    if action == AuditAction::EicScimConflictCancel {
        sqlx::query("UPDATE eic_scim_user_links SET link_status='conflict_cancelled',updated_at=now() WHERE id=$1")
            .bind(link)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
    } else {
        if want
            && !sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1
                FROM eic_assignment_sources x
                JOIN account u ON u.id=x.user_id
                JOIN eic_scim_outbound_configs cfg ON cfg.client_app_id=x.client_app_id
                WHERE x.realm_id=$1 AND x.client_app_id=$2 AND x.user_id=$3 AND u.status IN (0,1) AND cfg.enabled)")
                .bind(r)
                .bind(id)
                .bind(user)
                .fetch_one(&mut *tx)
                .await
                .map_err(db)?
        {
            return Err(bad());
        }
        let (op, next) = if let Some(remote) = &expected {
            if !want || Some(remote.as_str()) != l.get::<Option<&str>, _>("conflict_remote_id") {
                return Err(bad());
            }
            sqlx::query("UPDATE eic_scim_user_links SET remote_user_id=$2,linked_by=$3,linked_at=now() WHERE id=$1")
                .bind(link)
                .bind(remote)
                .bind(a.user_id())
                .execute(&mut *tx)
                .await
                .map_err(db)?;
            ("confirm_link", "reactivating")
        } else {
            let task = l.get::<Option<&str>, _>("task_status");
            if !retryable(st, task, unknown) {
                return Err(bad());
            }
            match l.get::<Option<&str>, _>("operation") {
                Some("deactivate") => ("deactivate", "deactivating"),
                Some("reactivate") => ("reactivate", "reactivating"),
                Some("confirm_link") => ("confirm_link", "reactivating"),
                _ => ("provision", "provisioning"),
            }
        };
        sqlx::query("UPDATE eic_scim_outbound_tasks SET status='superseded' WHERE link_id=$1 AND status='pending'")
            .bind(link)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        let version: i64 = sqlx::query_scalar(
            "UPDATE eic_scim_user_links
            SET link_status=$2,intent_version=intent_version+1,updated_at=now()
            WHERE id=$1
            RETURNING intent_version",
        )
        .bind(link)
        .bind(next)
        .fetch_one(&mut *tx)
        .await
        .map_err(db)?;
        sqlx::query(
            "INSERT INTO eic_scim_outbound_tasks(realm_id,client_app_id,user_id,link_id,operation,
            intent_version,status,outcome_unknown)
            VALUES($1,$2,$3,$4,$5,$6,'pending',$7)",
        )
        .bind(r)
        .bind(id)
        .bind(user)
        .bind(link)
        .bind(op)
        .bind(version)
        .bind(unknown)
        .execute(&mut *tx)
        .await
        .map_err(db)?;
    }
    audit(
        &mut tx,
        a,
        action,
        link,
        AuditTargetType::ScimUserLink,
        json!({"client_app_id":id,"user_id":user,"remote_user_id":expected}),
    )
    .await?;
    tx.commit().await.map_err(db)?;
    Ok(ApiResult::ok(link_info(state, r, id, link, None).await?))
}

#[utoipa::path(get,path="/api/identity-center/users/{userId}/restore-preview",operation_id="getUserRestorePreview",params(("userId"=Uuid,Path)),responses((status=200,body=UserRestorePreviewResponse)),security(("bearer_auth"=[])))]
pub async fn get_user_restore_preview(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path(id): Path<Uuid>,
) -> ResultApi<UserRestorePreviewResponse> {
    let a = authorize(&state, identity, &["users"], "view").await?;
    let mut tx = state.pool.begin().await.map_err(db)?;
    let preview = preview(&mut tx, &a, id, &state.jwt_secret, None).await?;
    tx.commit().await.map_err(db)?;
    Ok(ApiResult::ok(preview))
}

#[utoipa::path(post,path="/api/identity-center/users/{userId}/restore",operation_id="confirmUserRestore",params(("userId"=Uuid,Path)),request_body=ConfirmUserRestoreRequest,responses((status=200,body=UserRestoreResponse)),security(("bearer_auth"=[])))]
pub async fn confirm_user_restore(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path(id): Path<Uuid>,
    Valid(Json(q)): Valid<Json<ConfirmUserRestoreRequest>>,
) -> ResultApi<UserRestoreResponse> {
    let a = authorize(&state, identity, &["users"], "manage").await?;
    if !q.confirmed {
        return Err(conflict("EIC_RESTORE_CONFIRMATION_REQUIRED"));
    }
    let result = restore(
        &state,
        &a,
        id,
        Some(&q.preview_version),
        q.nickname.as_deref(),
        true,
    )
    .await?
    .ok_or_else(|| conflict("EIC_USER_NOT_DISABLED"))?;
    Ok(ApiResult::ok(result))
}

#[utoipa::path(get,path="/api/identity-center/users/{userId}/offboarding-summary",operation_id="getUserOffboardingSummary",params(("userId"=Uuid,Path)),responses((status=200,body=UserOffboardingSummaryResponse)),security(("bearer_auth"=[])))]
pub async fn get_user_offboarding_summary(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path(id): Path<Uuid>,
) -> ResultApi<UserOffboardingSummaryResponse> {
    let a = authorize(&state, identity, &["users", "clients"], "view").await?;
    let r = a.realm_id();
    let (email, st, revoked) = account(&state, r, id).await?;
    let mut apps = vec![];
    for row in access_rows(&state.pool, r, id, None).await.map_err(db)? {
        if !row.assigned && row.link_status.is_none() {
            continue;
        }
        let x = sqlx::query(
            "SELECT l.*,COALESCE(t.outcome_unknown,false) unknown
            FROM eic_scim_user_links l LEFT JOIN LATERAL (SELECT outcome_unknown
            FROM eic_scim_outbound_tasks
            WHERE link_id=l.id AND intent_version=l.intent_version
            ORDER BY created_at DESC,id DESC
            LIMIT 1)t ON true
            WHERE l.realm_id=$1 AND l.user_id=$2 AND l.client_app_id=$3",
        )
        .bind(r)
        .bind(id)
        .bind(row.id)
        .fetch_optional(&state.pool)
        .await
        .map_err(db)?;
        let unknown = x.as_ref().is_some_and(|x| x.get("unknown"));
        let herald_access_status = status(&row.eligibility()).0;
        let st = row.link_status.unwrap_or_else(|| "not_applicable".into());
        apps.push(OffboardingAppResultItem {
            client_app_id: row.id,
            client_id: row.client_id,
            client_name: row.name,
            herald_access_status,
            outbound_scim_enabled: row.scim,
            scim_link_id: x.as_ref().map(|x| x.get("id")),
            can_retry: retryable(&st, row.task_status.as_deref(), unknown),
            downstream_account_status: st,
            outcome_unknown: unknown,
            downstream_session_note: x
                .as_ref()
                .map(|x| x.get("downstream_session_note"))
                .unwrap_or_else(|| "not_applicable".into()),
            last_error_code: x.as_ref().and_then(|x| x.get("last_error_code")),
            last_error_message: x.as_ref().and_then(|x| x.get("last_error_message")),
            updated_at: x.as_ref().map(|x| x.get("updated_at")),
        })
    }
    Ok(ApiResult::ok(UserOffboardingSummaryResponse {
        user_id: id,
        email,
        user_status: UserStatus::from(st),
        herald_sessions_revoked: st == 2 && revoked,
        apps,
    }))
}

async fn preview(
    tx: &mut PgConnection,
    a: &AdminIdentity,
    id: Uuid,
    secret: &str,
    provided: Option<&str>,
) -> Result<UserRestorePreviewResponse, ApiError> {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    use hmac::{Hmac, KeyInit, Mac};
    use sha2::{Digest, Sha256};
    let r = a.realm_id();
    let (email, st, updated): (String, i16, chrono::DateTime<chrono::Utc>) = sqlx::query_as(
        "SELECT email,status,updated_at FROM account WHERE realm_id=$1 AND id=$2 FOR UPDATE",
    )
    .bind(r)
    .bind(id)
    .fetch_one(&mut *tx)
    .await
    .map_err(db)?;
    if st != 2 {
        return Err(conflict("EIC_USER_NOT_DISABLED"));
    }
    let rows = sqlx::query("SELECT c.id,c.client_id,c.name,c.enabled,c.assignment_required,COALESCE(cfg.enabled,false) scim,
        COALESCE(sp.enabled,false) saml,l.remote_user_id
        FROM client_app c LEFT JOIN eic_scim_outbound_configs cfg ON cfg.client_app_id=c.id LEFT JOIN
        eic_saml_sp_apps sp ON sp.client_app_id=c.id LEFT JOIN eic_scim_user_links l ON
        l.client_app_id=c.id AND l.user_id=$2
        WHERE c.realm_id=$1 AND (c.enabled OR l.id IS NOT NULL) AND EXISTS(SELECT 1
        FROM eic_assignment_sources s
        WHERE s.realm_id=c.realm_id AND s.client_app_id=c.id AND s.user_id=$2)
        ORDER BY c.id
        FOR UPDATE OF c")
        .bind(r)
        .bind(id)
        .fetch_all(&mut *tx)
        .await
        .map_err(db)?;
    let mut retained_apps = vec![];
    for x in rows {
        let app = x.get("id");
        let scim: bool = x.get("scim");
        let remote: Option<String> = x.get("remote_user_id");
        let action = if !x.get::<bool, _>("enabled") && !scim {
            "app_disabled"
        } else if !scim {
            "immediate_access"
        } else if remote.is_some() {
            "scim_reactivate_required"
        } else {
            "scim_provision_required"
        };
        retained_apps.push(RestorePreviewAppItem {
            client_app_id: app,
            client_id: x.get("client_id"),
            client_name: x.get("name"),
            protocol: if x.get("saml") {
                EicAppProtocol::Saml
            } else {
                EicAppProtocol::Oidc
            },
            assignment_required: x.get("assignment_required"),
            sources: sources(tx, r, app, id).await?,
            outbound_scim_enabled: scim,
            existing_remote_user_id: remote,
            restore_action: action.into(),
        });
    }
    let linked: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM eic_scim_user_links WHERE realm_id=$1 AND user_id=$2)",
    )
    .bind(r)
    .bind(id)
    .fetch_one(&mut *tx)
    .await
    .map_err(db)?;
    let requires_confirmation = linked || retained_apps.iter().any(|item| item.assignment_required);
    let bad = || conflict("EIC_RESTORE_CONFIRMATION_REQUIRED");
    let now = chrono::Utc::now().timestamp();
    let expires = if let Some(token) = provided {
        token
            .split_once('.')
            .and_then(|(e, _)| e.parse::<i64>().ok())
            .filter(|e| *e > now)
            .ok_or_else(bad)?
    } else {
        now.saturating_add(300)
    };
    let key = Sha256::new()
        .chain_update("herald:v1:eic-restore:")
        .chain_update(secret)
        .finalize();
    let mut mac = Hmac::<Sha256>::new_from_slice(&key)
        .map_err(|_| ApiError::internal("Invalid restore key"))?;
    mac.update(
        json!([a.user_id(), r, id, updated, expires, retained_apps, linked])
            .to_string()
            .as_bytes(),
    );
    let preview_version = if let Some(token) = provided {
        let (_, encoded) = token.split_once('.').ok_or_else(bad)?;
        mac.verify_slice(&URL_SAFE_NO_PAD.decode(encoded).map_err(|_| bad())?)
            .map_err(|_| bad())?;
        token.to_owned()
    } else {
        format!(
            "{expires}.{}",
            URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
        )
    };
    Ok(UserRestorePreviewResponse {
        preview_version,
        user_id: id,
        email,
        current_status: UserStatus::Forbidden,
        requires_confirmation,
        retained_apps,
    })
}
pub(crate) async fn restore(
    state: &AppState,
    a: &AdminIdentity,
    id: Uuid,
    version: Option<&str>,
    nickname: Option<&str>,
    explicit: bool,
) -> Result<Option<UserRestoreResponse>, ApiError> {
    let r = a.realm_id();
    let mut tx = state.pool.begin().await.map_err(db)?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL SERIALIZABLE")
        .execute(&mut *tx)
        .await
        .map_err(db)?;
    let st: Option<i16> =
        sqlx::query_scalar("SELECT status FROM account WHERE realm_id=$1 AND id=$2 FOR UPDATE")
            .bind(r)
            .bind(id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(db)?;
    if st != Some(2) {
        if explicit || version.is_some() {
            return Err(conflict("EIC_USER_NOT_DISABLED"));
        }
        return Ok(None);
    }
    let p = preview(&mut tx, a, id, &state.jwt_secret, version).await?;
    if (explicit || p.requires_confirmation) && version.is_none() {
        return Err(conflict("EIC_RESTORE_CONFIRMATION_REQUIRED"));
    }
    sqlx::query("UPDATE account SET status=1,updated_at=now() WHERE id=$1 AND realm_id=$2")
        .bind(id)
        .bind(r)
        .execute(&mut *tx)
        .await
        .map_err(db)?;
    if let Some(nick) = nickname {
        sqlx::query(
            "INSERT INTO profile(id,realm_id,nickname)
            VALUES($1,$2,$3) ON CONFLICT(id,realm_id) DO UPDATE
            SET nickname=$3,updated_at=now()",
        )
        .bind(id)
        .bind(r)
        .bind(nick)
        .execute(&mut *tx)
        .await
        .map_err(db)?;
    }
    let mut scim: usize = 0;
    for item in &p.retained_apps {
        if item.outbound_scim_enabled {
            reconcile(&mut tx, r, item.client_app_id, id)
                .await
                .map_err(db)?;
            scim = scim.saturating_add(1);
        }
    }
    audit(&mut tx,a,AuditAction::EicUserRestore,id,AuditTargetType::User,json!({"restored_app_ids":p.retained_apps.iter().map(|i|i.client_app_id).collect::<Vec<_>>(),"scim_reactivating_count":scim})).await?;
    tx.commit().await.map_err(db)?;
    Ok(Some(UserRestoreResponse {
        user_id: id,
        status: UserStatus::Normal,
        immediate_ready_app_count: p
            .retained_apps
            .iter()
            .filter(|item| item.restore_action == "immediate_access")
            .count(),
        scim_reactivating_app_count: scim,
    }))
}

#[utoipa::path(get,path="/api/identity-center/saml-idp",operation_id="getRealmSamlIdpConfig",responses((status=200,body=RealmSamlIdpConfigResponse)),security(("bearer_auth"=[])))]
pub async fn get_realm_saml_idp_config(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> ResultApi<RealmSamlIdpConfigResponse> {
    let a = authorize(&state, identity, &["settings"], "view").await?;
    let r = a.realm_id();
    idp_config(&state, r).await
}

#[utoipa::path(post,path="/api/identity-center/saml-idp/certificates/standby",operation_id="generateStandbySamlIdpCert",responses((status=200,body=RealmSamlIdpConfigResponse)),security(("bearer_auth"=[])))]
pub async fn generate_standby_saml_idp_cert(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> ResultApi<RealmSamlIdpConfigResponse> {
    let a = authorize(&state, identity, &["settings"], "manage").await?;
    rotate(&state, &a, AuditAction::EicSamlIdpCertGenerate, None).await
}

#[utoipa::path(post,path="/api/identity-center/saml-idp/certificates/activate-standby",operation_id="activateStandbySamlIdpCert",request_body=ConfirmCertRotationRequest,responses((status=200,body=RealmSamlIdpConfigResponse)),security(("bearer_auth"=[])))]
pub async fn activate_standby_saml_idp_cert(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Json(q): Json<ConfirmCertRotationRequest>,
) -> ResultApi<RealmSamlIdpConfigResponse> {
    let a = authorize(&state, identity, &["settings"], "manage").await?;
    if !q.confirmed {
        return Err(invalid("Confirmation required"));
    }
    rotate(&state, &a, AuditAction::EicSamlIdpCertActivate, None).await
}

#[utoipa::path(delete,path="/api/identity-center/saml-idp/certificates/{certId}",operation_id="retireSamlIdpCert",params(("certId"=Uuid,Path)),request_body=ConfirmCertRotationRequest,responses((status=200,body=RealmSamlIdpConfigResponse)),security(("bearer_auth"=[])))]
pub async fn retire_saml_idp_cert(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path(id): Path<Uuid>,
    Json(q): Json<ConfirmCertRotationRequest>,
) -> ResultApi<RealmSamlIdpConfigResponse> {
    let a = authorize(&state, identity, &["settings"], "manage").await?;
    if !q.confirmed {
        return Err(invalid("Confirmation required"));
    }
    rotate(&state, &a, AuditAction::EicSamlIdpCertRetire, Some(id)).await
}

#[utoipa::path(get,path="/api/identity-center/apps/{clientAppId}/saml-sp",operation_id="getAppSamlSpConfig",params(("clientAppId"=Uuid,Path)),responses((status=200,body=AppSamlSpConfigResponse)),security(("bearer_auth"=[])))]
pub async fn get_app_saml_sp_config(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path(id): Path<Uuid>,
) -> ResultApi<AppSamlSpConfigResponse> {
    let a = authorize(&state, identity, &["clients"], "view").await?;
    let r = a.realm_id();
    sp_config(&state, r, id).await
}

#[utoipa::path(post,path="/api/identity-center/saml-sp/parse-metadata",operation_id="parseSamlSpMetadataXml",request_body=ParseSamlSpMetadataRequest,responses((status=200,body=ParseSamlSpMetadataResponse)),security(("bearer_auth"=[])))]
pub async fn parse_saml_sp_metadata_xml(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Valid(Json(q)): Valid<Json<ParseSamlSpMetadataRequest>>,
) -> ResultApi<ParseSamlSpMetadataResponse> {
    authorize(&state, identity, &["clients"], "manage").await?;
    let (sp_entity_id, candidate_acs_urls, certs) = crypto::parse_sp(&q.metadata_xml)
        .map_err(|_| ApiError::bad_request("Invalid SP metadata"))?;
    Ok(ApiResult::ok(ParseSamlSpMetadataResponse {
        sp_entity_id,
        selected_acs_url: candidate_acs_urls.first().cloned(),
        candidate_acs_urls,
        signing_certificates: cert_items(certs)?,
    }))
}

#[utoipa::path(put,path="/api/identity-center/apps/{clientAppId}/saml-sp",operation_id="upsertAppSamlSpConfig",params(("clientAppId"=Uuid,Path)),request_body=UpsertAppSamlSpConfigRequest,responses((status=200,body=AppSamlSpConfigResponse)),security(("bearer_auth"=[])))]
pub async fn upsert_app_saml_sp_config(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path(id): Path<Uuid>,
    Valid(Json(q)): Valid<Json<UpsertAppSamlSpConfigRequest>>,
) -> ResultApi<AppSamlSpConfigResponse> {
    let a = authorize(&state, identity, &["clients"], "manage").await?;
    let r = a.realm_id();
    let mut tx = state.pool.begin().await.map_err(db)?;
    lock_app(&mut tx, r, id).await?;
    if !crypto::valid_acs(&q.acs_url) {
        return Err(invalid("EIC_SAML_SP_INVALID_ACS_URL"));
    }
    if q.sp_entity_id.trim().is_empty() {
        return Err(ApiError::bad_request("Missing SP entity ID"));
    }
    cert_items(q.sp_signing_certificates_pem.clone())?;
    sqlx::query(
        "INSERT INTO eic_saml_sp_apps(realm_id,client_app_id,enabled,sp_entity_id,acs_url,
        sp_signing_certificates_pem,request_email,request_display_name,source_metadata_xml)
        VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9) ON CONFLICT(client_app_id) DO UPDATE
        SET enabled=$3,sp_entity_id=$4,acs_url=$5,sp_signing_certificates_pem=$6,request_email=$7,
        request_display_name=$8,source_metadata_xml=$9,updated_at=now()",
    )
    .bind(r)
    .bind(id)
    .bind(q.enabled)
    .bind(&q.sp_entity_id)
    .bind(&q.acs_url)
    .bind(json!(q.sp_signing_certificates_pem))
    .bind(q.request_email)
    .bind(q.request_display_name)
    .bind(q.source_metadata_xml)
    .execute(&mut *tx)
    .await
    .map_err(db)?;
    audit(&mut tx,&a,AuditAction::EicSamlSpUpsert,id,AuditTargetType::ClientApp,json!({"sp_entity_id":q.sp_entity_id,"acs_url":q.acs_url,"enabled":q.enabled,"request_email":q.request_email,"request_display_name":q.request_display_name})).await?;
    tx.commit().await.map_err(db)?;
    sp_config(&state, r, id).await
}

#[utoipa::path(delete,path="/api/identity-center/apps/{clientAppId}/saml-sp",operation_id="deleteAppSamlSpConfig",params(("clientAppId"=Uuid,Path)),responses((status=204,body=())),security(("bearer_auth"=[])))]
pub async fn delete_app_saml_sp_config(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path(id): Path<Uuid>,
) -> ResultApi<()> {
    let a = authorize(&state, identity, &["clients"], "manage").await?;
    let r = a.realm_id();
    let mut tx = state.pool.begin().await.map_err(db)?;
    lock_app(&mut tx, r, id).await?;
    let entity: String = sqlx::query_scalar("DELETE FROM eic_saml_sp_apps WHERE realm_id=$1 AND client_app_id=$2 RETURNING sp_entity_id")
        .bind(r)
        .bind(id)
        .fetch_one(&mut *tx)
        .await
        .map_err(db)?;
    audit(
        &mut tx,
        &a,
        AuditAction::EicSamlSpDelete,
        id,
        AuditTargetType::ClientApp,
        json!({"sp_entity_id":entity}),
    )
    .await?;
    tx.commit().await.map_err(db)?;
    Ok(ApiResult::no_content())
}

use herald_api_base::application::http::common::public_helper::saml_idp_urls;
use herald_core::infrastructure::saml_idp_crypto as crypto;
fn cert_items(certs: Vec<String>) -> Result<Vec<ParsedSpCertificateItem>, ApiError> {
    certs
        .into_iter()
        .map(|certificate_pem| {
            let (fingerprint_sha256, expiry) = crypto::parse_cert(&certificate_pem)
                .map_err(|_| invalid("EIC_SAML_SP_INVALID_CERTIFICATE"))?;
            Ok(ParsedSpCertificateItem {
                certificate_pem,
                fingerprint_sha256,
                not_after: Some(expiry),
            })
        })
        .collect()
}
async fn sp_config(state: &AppState, r: &str, id: Uuid) -> ResultApi<AppSamlSpConfigResponse> {
    let x = sqlx::query(
        "SELECT c.client_id,s.*
        FROM client_app c LEFT JOIN eic_saml_sp_apps s ON s.client_app_id=c.id AND
        s.realm_id=c.realm_id
        WHERE c.id=$1 AND c.realm_id=$2",
    )
    .bind(id)
    .bind(r)
    .fetch_one(&state.pool)
    .await
    .map_err(db)?;
    if is_system_builtin_client(x.get("client_id")) {
        return Err(invalid("EIC_BUILTIN_CLIENT_IMMUTABLE"));
    }
    let urls = saml_idp_urls(state, r).await?;
    let sp_entity_id: Option<String> = x.get("sp_entity_id");
    let certs = x
        .get::<Option<sqlx::types::Json<Vec<String>>>, _>("sp_signing_certificates_pem")
        .unwrap_or_default();
    Ok(ApiResult::ok(AppSamlSpConfigResponse {
        client_app_id: id,
        configured: sp_entity_id.is_some(),
        enabled: x.get::<Option<bool>, _>("enabled").unwrap_or(false),
        sp_entity_id,
        acs_url: x.get("acs_url"),
        signing_certificates: cert_items(certs.0)?,
        request_email: x.get::<Option<bool>, _>("request_email").unwrap_or(false),
        request_display_name: x
            .get::<Option<bool>, _>("request_display_name")
            .unwrap_or(false),
        idp_entity_id: urls.metadata.clone(),
        idp_sso_redirect_url: urls.sso,
        idp_metadata_url: urls.metadata,
        updated_at: x.get("updated_at"),
    }))
}
async fn idp_config(state: &AppState, r: &str) -> ResultApi<RealmSamlIdpConfigResponse> {
    crypto::ensure_active(&state.pool, r, &state.jwt_secret)
        .await
        .map_err(|_| ApiError::internal("Cannot initialize IdP"))?;
    let urls = saml_idp_urls(state, r).await?;
    let mut active = None;
    let mut standby = None;
    let mut previous = None;
    for x in sqlx::query("SELECT id,key_id,status,fingerprint_sha256,subject_dn,certificate_pem,not_before,not_after,
        activated_at,created_at
        FROM eic_saml_idp_certificates
        WHERE realm_id=$1 AND status<>'retired'")
        .bind(r)
        .fetch_all(&state.pool)
        .await
        .map_err(db)?
    {
        let (slot, status) = match x.get::<&str, _>("status") {
            "active" => (&mut active, SamlIdpCertStatus::Active),
            "standby" => (&mut standby, SamlIdpCertStatus::Standby),
            _ => (&mut previous, SamlIdpCertStatus::Previous),
        };
        *slot = Some(SamlIdpCertificateDto {
            id: x.get("id"),
            key_id: x.get("key_id"),
            status,
            fingerprint_sha256: x.get("fingerprint_sha256"),
            subject_dn: x.get("subject_dn"),
            certificate_pem: x.get("certificate_pem"),
            published_in_metadata: true,
            is_current_signer: status == SamlIdpCertStatus::Active,
            not_before: x.get("not_before"),
            not_after: x.get("not_after"),
            activated_at: x.get("activated_at"),
            created_at: x.get("created_at"),
        });
    }
    let affected_sp_apps = sqlx::query_as(
        "SELECT c.id client_app_id,c.client_id,c.name client_name,s.sp_entity_id,(c.enabled AND
        s.enabled) enabled
        FROM client_app c
        JOIN eic_saml_sp_apps s ON s.client_app_id=c.id AND s.realm_id=c.realm_id
        WHERE c.realm_id=$1
        ORDER BY c.name",
    )
    .bind(r)
    .fetch_all(&state.pool)
    .await
    .map_err(db)?;
    Ok(ApiResult::ok(RealmSamlIdpConfigResponse {
        realm_id: r.into(),
        idp_entity_id: urls.metadata.clone(),
        sso_redirect_url: urls.sso,
        metadata_url: urls.metadata,
        name_id_format: crypto::PERSISTENT.into(),
        rotation_stage: if standby.is_some() {
            "standby_published"
        } else if previous.is_some() {
            "switched_previous_retained"
        } else {
            "single_active"
        }
        .into(),
        active_certificate: active.ok_or_else(|| ApiError::internal("Missing signer"))?,
        standby_certificate: standby,
        previous_certificate: previous,
        affected_sp_app_count: affected_sp_apps.len(),
        affected_sp_apps,
    }))
}
async fn rotate(
    state: &AppState,
    a: &AdminIdentity,
    action: AuditAction,
    id: Option<Uuid>,
) -> ResultApi<RealmSamlIdpConfigResponse> {
    let r = a.realm_id();
    crypto::ensure_active(&state.pool, r, &state.jwt_secret)
        .await
        .map_err(|_| ApiError::internal("Cannot initialize IdP"))?;
    let mut tx = state.pool.begin().await.map_err(db)?;
    sqlx::query("SELECT id FROM realm WHERE id=$1 FOR UPDATE")
        .bind(r)
        .fetch_one(&mut *tx)
        .await
        .map_err(db)?;
    let bad = || conflict("EIC_SAML_CERT_ROTATION_INVALID_STATE");
    let cert = if let Some(key) = id {
        if sqlx::query(
            "UPDATE eic_saml_idp_certificates
            SET status='retired',private_key_ciphertext=NULL,retired_at=now(),updated_at=now()
            WHERE realm_id=$1 AND id=$2 AND status IN ('standby','previous')",
        )
        .bind(r)
        .bind(key)
        .execute(&mut *tx)
        .await
        .map_err(db)?
        .rows_affected()
            != 1
        {
            return Err(bad());
        }
        key
    } else if action == AuditAction::EicSamlIdpCertGenerate {
        if sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1
            FROM eic_saml_idp_certificates
            WHERE realm_id=$1 AND status IN ('standby','previous'))",
        )
        .bind(r)
        .fetch_one(&mut *tx)
        .await
        .map_err(db)?
        {
            return Err(bad());
        }
        crypto::generate(&mut tx, r, &state.jwt_secret, true, Some(a.user_id()))
            .await
            .map_err(|_| ApiError::internal("Cannot generate certificate"))?
    } else {
        sqlx::query(
            "UPDATE eic_saml_idp_certificates
            SET status='previous',updated_at=now()
            WHERE realm_id=$1 AND status='active'",
        )
        .bind(r)
        .execute(&mut *tx)
        .await
        .map_err(db)?;
        sqlx::query_scalar(
            "UPDATE eic_saml_idp_certificates
            SET status='active',updated_at=now(),activated_at=now()
            WHERE realm_id=$1 AND status='standby' AND not_after>now()
            RETURNING id",
        )
        .bind(r)
        .fetch_optional(&mut *tx)
        .await
        .map_err(db)?
        .ok_or_else(bad)?
    };
    audit(
        &mut tx,
        a,
        action,
        cert,
        AuditTargetType::SamlIdpCertificate,
        json!({"cert_id":cert}),
    )
    .await?;
    tx.commit().await.map_err(db)?;
    idp_config(state, r).await
}
