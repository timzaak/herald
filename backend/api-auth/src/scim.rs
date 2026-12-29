use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{any, get},
};
use herald_api_base::application::http::state::AppState;
use herald_core::domain::audit::{
    ActorType, AuditAction, AuditCategory, AuditEventRepository, AuditResult, AuditTargetType,
    NewAuditEvent,
};
use herald_core::domain::enterprise_identity::{
    EnterpriseIdentityError, EnterpriseProtocol, ScimAuthContext, ScimGroupRecord, ScimUserRecord,
    parse_scim_group_filter, parse_scim_user_filter,
};
use herald_core::infrastructure::enterprise_identity::ScimUserInput;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

const SCIM_CONTENT_TYPE: &str = "application/scim+json";
const SCIM_USER_SCHEMA: &str = "urn:ietf:params:scim:schemas:core:2.0:User";
const SCIM_GROUP_SCHEMA: &str = "urn:ietf:params:scim:schemas:core:2.0:Group";
const SCIM_LIST_SCHEMA: &str = "urn:ietf:params:scim:api:messages:2.0:ListResponse";
const SCIM_ERROR_SCHEMA: &str = "urn:ietf:params:scim:api:messages:2.0:Error";

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/Users", get(list_users).post(create_user))
        .route(
            "/Users/{id}",
            get(get_user)
                .put(replace_user)
                .patch(patch_user)
                .delete(delete_user),
        )
        .route("/Groups", get(list_groups).post(create_group))
        .route(
            "/Groups/{id}",
            get(get_group)
                .put(replace_group)
                .patch(patch_group)
                .delete(delete_group),
        )
        .route("/Bulk", any(reject_bulk))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScimListQuery {
    #[serde(default)]
    pub filter: Option<String>,
    #[serde(default = "default_start_index")]
    pub start_index: i64,
    #[serde(default = "default_count")]
    pub count: i64,
}

fn default_start_index() -> i64 {
    1
}

fn default_count() -> i64 {
    100
}

fn scim_response(status: StatusCode, body: Value) -> Response {
    (
        status,
        [(header::CONTENT_TYPE, SCIM_CONTENT_TYPE)],
        Json(body),
    )
        .into_response()
}

fn scim_error(status: StatusCode, scim_type: Option<&str>, detail: &str) -> Response {
    let mut body = json!({
        "schemas": [SCIM_ERROR_SCHEMA],
        "status": status.as_u16().to_string(),
        "detail": detail,
    });
    if let (Some(t), Some(obj)) = (scim_type, body.as_object_mut()) {
        obj.insert("scimType".to_string(), json!(t));
    }
    scim_response(status, body)
}

fn map_repo_error(err: EnterpriseIdentityError) -> Response {
    match err {
        EnterpriseIdentityError::VersionConflict => {
            scim_error(StatusCode::CONFLICT, None, "Resource changed, retry PATCH")
        }
        EnterpriseIdentityError::NotFound => {
            scim_error(StatusCode::NOT_FOUND, None, "Resource not found")
        }
        EnterpriseIdentityError::UniquenessConflict(msg) => {
            scim_error(StatusCode::CONFLICT, Some("uniqueness"), &msg)
        }
        EnterpriseIdentityError::OrgAdminProtectionViolated => scim_error(
            StatusCode::CONFLICT,
            Some("mutability"),
            "org_admin_protection_violated: cannot deactivate or delete the organization owner or last admin",
        ),
        EnterpriseIdentityError::ScimPaused => scim_error(
            StatusCode::FORBIDDEN,
            None,
            "scim_paused: SCIM directory is paused or disabled",
        ),
        EnterpriseIdentityError::InvalidInput(msg) => {
            scim_error(StatusCode::BAD_REQUEST, Some("invalidValue"), &msg)
        }
        _ => {
            tracing::error!(error = %err, "scim repository error");
            scim_error(StatusCode::INTERNAL_SERVER_ERROR, None, "Internal error")
        }
    }
}

async fn authenticate(
    state: &AppState,
    realm_id: &str,
    org_id: Uuid,
    headers: &HeaderMap,
) -> Result<ScimAuthContext, Response> {
    if !state.enterprise_identity_enabled {
        return Err(scim_error(
            StatusCode::NOT_FOUND,
            None,
            "enterprise_identity_disabled",
        ));
    }
    let raw_auth = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| {
            scim_error(
                StatusCode::UNAUTHORIZED,
                None,
                "Missing Authorization: Bearer token",
            )
        })?;
    let token = raw_auth
        .strip_prefix("Bearer ")
        .or_else(|| raw_auth.strip_prefix("bearer "))
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .ok_or_else(|| {
            scim_error(
                StatusCode::UNAUTHORIZED,
                None,
                "Invalid Authorization header scheme; Bearer token required",
            )
        })?;

    let ctx = state
        .enterprise_identity_repo
        .authenticate_scim_bearer(realm_id, org_id, token)
        .await
        .map_err(map_repo_error)?
        .ok_or_else(|| {
            scim_error(
                StatusCode::UNAUTHORIZED,
                None,
                "Invalid or revoked SCIM Bearer token",
            )
        })?;

    if !ctx.enabled || ctx.paused {
        return Err(scim_error(
            StatusCode::FORBIDDEN,
            None,
            "scim_paused: SCIM directory is disabled or paused",
        ));
    }

    let repo = state.enterprise_identity_repo.clone();
    let token_id = ctx.token_id;
    tokio::spawn(async move {
        repo.touch_scim_token_last_used(token_id).await;
    });

    Ok(ctx)
}

fn user_to_scim_json(u: &ScimUserRecord, group_ids: &[Uuid]) -> Value {
    let emails = u
        .directory_email
        .as_ref()
        .map(|e| json!([{ "value": e, "primary": true }]))
        .unwrap_or_else(|| json!([]));
    let groups: Vec<Value> = group_ids
        .iter()
        .map(|gid| json!({ "value": gid.to_string(), "type": "direct" }))
        .collect();
    let mut obj = json!({
        "schemas": [SCIM_USER_SCHEMA],
        "id": u.id.to_string(),
        "userName": u.user_name,
        "displayName": u.display_name,
        "emails": emails,
        "active": u.active,
        "groups": groups,
        "meta": {
            "resourceType": "User",
            "created": u.created_at.to_rfc3339(),
            "lastModified": u.updated_at.to_rfc3339(),
        }
    });
    if let (Some(ext), Some(map)) = (&u.external_id, obj.as_object_mut()) {
        map.insert("externalId".to_string(), json!(ext));
    }
    obj
}

fn group_to_scim_json(g: &ScimGroupRecord, member_ids: &[Uuid]) -> Value {
    let members: Vec<Value> = member_ids
        .iter()
        .map(|mid| json!({ "value": mid.to_string(), "type": "User" }))
        .collect();
    let mut obj = json!({
        "schemas": [SCIM_GROUP_SCHEMA],
        "id": g.id.to_string(),
        "displayName": g.display_name,
        "members": members,
        "meta": {
            "resourceType": "Group",
            "created": g.created_at.to_rfc3339(),
            "lastModified": g.updated_at.to_rfc3339(),
        }
    });
    if let (Some(ext), Some(map)) = (&g.external_id, obj.as_object_mut()) {
        map.insert("externalId".to_string(), json!(ext));
    }
    obj
}

fn extract_user_email(body: &Value) -> Option<String> {
    let emails = body.get("emails")?.as_array()?;
    if let Some(primary) = emails
        .iter()
        .find(|e| e.get("primary").and_then(|p| p.as_bool()).unwrap_or(false))
        && let Some(val) = primary.get("value").and_then(|v| v.as_str())
    {
        return Some(val.trim().to_string()).filter(|s| !s.is_empty());
    }
    emails
        .first()
        .and_then(|e| e.get("value"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn parse_user_input(body: &Value) -> Result<ScimUserInput, Response> {
    let user_name = body
        .get("userName")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            scim_error(
                StatusCode::BAD_REQUEST,
                Some("invalidValue"),
                "userName is required",
            )
        })?
        .to_string();
    let external_id = body
        .get("externalId")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let display_name = body
        .get("displayName")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let directory_email = extract_user_email(body);
    let active = body.get("active").and_then(|v| v.as_bool()).unwrap_or(true);
    Ok(ScimUserInput {
        external_id,
        user_name,
        directory_email,
        display_name,
        active,
    })
}

fn parse_group_members(body: &Value) -> Result<Vec<Uuid>, Response> {
    let Some(members_val) = body.get("members") else {
        return Ok(Vec::new());
    };
    let members = members_val.as_array().ok_or_else(|| {
        scim_error(
            StatusCode::BAD_REQUEST,
            Some("invalidValue"),
            "members must be an array",
        )
    })?;
    parse_member_array(members)
}

fn parse_member_array(members: &[Value]) -> Result<Vec<Uuid>, Response> {
    let mut ids = Vec::with_capacity(members.len());
    for m in members {
        if let Some(kind) = m.get("type")
            && !kind
                .as_str()
                .is_some_and(|v| v.eq_ignore_ascii_case("User"))
        {
            return Err(scim_error(
                StatusCode::BAD_REQUEST,
                Some("invalidValue"),
                "only direct User members are supported",
            ));
        }
        let val = m.get("value").and_then(|v| v.as_str()).ok_or_else(|| {
            scim_error(
                StatusCode::BAD_REQUEST,
                Some("invalidValue"),
                "member value must be a UUID string",
            )
        })?;
        let uuid = Uuid::parse_str(val).map_err(|_| {
            scim_error(
                StatusCode::BAD_REQUEST,
                Some("invalidValue"),
                "member value must be a valid UUID",
            )
        })?;
        if !ids.contains(&uuid) {
            ids.push(uuid);
        }
    }
    Ok(ids)
}

async fn emit_scim_audit(
    state: &AppState,
    ctx: &ScimAuthContext,
    operation: &str,
    target_scim_id: Option<Uuid>,
    result: AuditResult,
    reason_code: Option<&str>,
) {
    let mut details = json!({
        "org_id": ctx.org_id,
        "client_app_id": ctx.client_app_id,
        "protocol": EnterpriseProtocol::Scim.as_str(),
        "action": operation,
    });
    if let Some(id) = target_scim_id
        && let Some(obj) = details.as_object_mut()
    {
        obj.insert("target_scim_id".to_string(), json!(id));
    }
    if let Some(code) = reason_code
        && let Some(obj) = details.as_object_mut()
    {
        obj.insert("reason_code".to_string(), json!(code));
    }
    let event = NewAuditEvent {
        realm_id: ctx.realm_id.clone(),
        category: AuditCategory::OAuth,
        action: AuditAction::EnterpriseIdentityScimSync,
        actor_id: ctx.connection_id.to_string(),
        actor_type: Some(ActorType::System),
        actor_name: None,
        target_type: AuditTargetType::Organization,
        target_id: ctx.org_id.to_string(),
        target_name: None,
        result,
        details: Some(details),
        ip_address: None,
        user_agent: None,
        trace_id: None,
    };
    let _ = state.audit_event_repository.create(event).await;
}

async fn reject_bulk() -> Response {
    scim_error(
        StatusCode::NOT_IMPLEMENTED,
        Some("notImplemented"),
        "SCIM /Bulk operations are not supported",
    )
}

async fn list_users(
    State(state): State<AppState>,
    Path((realm_id, org_id)): Path<(String, Uuid)>,
    headers: HeaderMap,
    Query(query): Query<ScimListQuery>,
) -> Response {
    let ctx = match authenticate(&state, &realm_id, org_id, &headers).await {
        Ok(c) => c,
        Err(r) => return r,
    };

    let filter = match query
        .filter
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => match parse_scim_user_filter(raw) {
            Ok(f) => Some(f),
            Err(e) => {
                return scim_error(
                    StatusCode::BAD_REQUEST,
                    Some("invalidFilter"),
                    &e.to_string(),
                );
            }
        },
        None => None,
    };

    let (users, total) = match state
        .enterprise_identity_repo
        .list_scim_users(ctx.org_id, filter.as_ref(), query.start_index, query.count)
        .await
    {
        Ok(res) => res,
        Err(e) => return map_repo_error(e),
    };

    let resources: Vec<Value> = users.iter().map(|u| user_to_scim_json(u, &[])).collect();
    scim_response(
        StatusCode::OK,
        json!({
            "schemas": [SCIM_LIST_SCHEMA],
            "totalResults": total,
            "startIndex": query.start_index.max(1),
            "itemsPerPage": resources.len(),
            "Resources": resources,
        }),
    )
}

async fn create_user(
    State(state): State<AppState>,
    Path((realm_id, org_id)): Path<(String, Uuid)>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let ctx = match authenticate(&state, &realm_id, org_id, &headers).await {
        Ok(c) => c,
        Err(r) => return r,
    };
    let input = match parse_user_input(&body) {
        Ok(i) => i,
        Err(r) => return r,
    };
    let res = match state
        .enterprise_identity_repo
        .create_or_update_scim_user(&ctx.realm_id, ctx.client_app_id, ctx.org_id, input)
        .await
    {
        Ok(r) => r,
        Err(e) => {
            emit_scim_audit(
                &state,
                &ctx,
                "user.create",
                None,
                AuditResult::Failure,
                Some(e.error_code()),
            )
            .await;
            return map_repo_error(e);
        }
    };

    if let Some(uid) = res.user.linked_user_id {
        let key = format!("org_membership:{}:{}:{uid}", ctx.realm_id, ctx.org_id);
        let _ = state.cache.del(&key).await;
    }

    emit_scim_audit(
        &state,
        &ctx,
        if res.created {
            "user.create"
        } else {
            "user.upsert"
        },
        Some(res.user.id),
        AuditResult::Success,
        None,
    )
    .await;

    let status = if res.created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    scim_response(status, user_to_scim_json(&res.user, &res.group_ids))
}

async fn get_user(
    State(state): State<AppState>,
    Path((realm_id, org_id, user_id)): Path<(String, Uuid, Uuid)>,
    headers: HeaderMap,
) -> Response {
    let ctx = match authenticate(&state, &realm_id, org_id, &headers).await {
        Ok(c) => c,
        Err(r) => return r,
    };
    match state
        .enterprise_identity_repo
        .get_scim_user(ctx.org_id, user_id)
        .await
    {
        Ok(Some((u, gids))) => scim_response(StatusCode::OK, user_to_scim_json(&u, &gids)),
        Ok(None) => scim_error(StatusCode::NOT_FOUND, None, "User not found"),
        Err(e) => map_repo_error(e),
    }
}

async fn replace_user(
    State(state): State<AppState>,
    Path((realm_id, org_id, user_id)): Path<(String, Uuid, Uuid)>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let ctx = match authenticate(&state, &realm_id, org_id, &headers).await {
        Ok(c) => c,
        Err(r) => return r,
    };
    let input = match parse_user_input(&body) {
        Ok(i) => i,
        Err(r) => return r,
    };
    let (user, group_ids) = match state
        .enterprise_identity_repo
        .update_scim_user(
            &ctx.realm_id,
            ctx.client_app_id,
            ctx.org_id,
            user_id,
            input,
            None,
        )
        .await
    {
        Ok(r) => r,
        Err(e) => return map_repo_error(e),
    };

    if let Some(uid) = user.linked_user_id {
        let key = format!("org_membership:{}:{}:{uid}", ctx.realm_id, ctx.org_id);
        let _ = state.cache.del(&key).await;
    }

    emit_scim_audit(
        &state,
        &ctx,
        if user.active {
            "user.update"
        } else {
            "user.deactivate"
        },
        Some(user.id),
        AuditResult::Success,
        None,
    )
    .await;

    scim_response(StatusCode::OK, user_to_scim_json(&user, &group_ids))
}

fn apply_user_field(input: &mut ScimUserInput, path: &str, value: &Value) -> bool {
    let text = value.as_str().map(str::trim).filter(|v| !v.is_empty());
    match path.to_ascii_lowercase().as_str() {
        "active" if value.is_boolean() => input.active = value == &Value::Bool(true),
        "username" if text.is_some() => input.user_name = text.unwrap_or_default().to_string(),
        "displayname" if value.is_string() => input.display_name = text.map(str::to_owned),
        "externalid" if text.is_some() => input.external_id = text.map(str::to_owned),
        _ => return false,
    }
    true
}

fn invalid_patch() -> Response {
    scim_error(
        StatusCode::BAD_REQUEST,
        Some("invalidValue"),
        "Invalid or unsupported PATCH operation",
    )
}

async fn patch_user(
    State(state): State<AppState>,
    Path((realm_id, org_id, user_id)): Path<(String, Uuid, Uuid)>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let ctx = match authenticate(&state, &realm_id, org_id, &headers).await {
        Ok(c) => c,
        Err(r) => return r,
    };
    let (existing, _gids) = match state
        .enterprise_identity_repo
        .get_scim_user(ctx.org_id, user_id)
        .await
    {
        Ok(Some(r)) => r,
        Ok(None) => return scim_error(StatusCode::NOT_FOUND, None, "User not found"),
        Err(e) => return map_repo_error(e),
    };

    let mut input = ScimUserInput {
        external_id: existing.external_id.clone(),
        user_name: existing.user_name.clone(),
        directory_email: existing.directory_email.clone(),
        display_name: existing.display_name.clone(),
        active: existing.active,
    };

    let ops = match body.get("Operations").and_then(|v| v.as_array()) {
        Some(o) if !o.is_empty() => o,
        _ => {
            return scim_error(
                StatusCode::BAD_REQUEST,
                Some("invalidSyntax"),
                "PATCH Operations array is required",
            );
        }
    };

    for op in ops {
        let op_name = op
            .get("op")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let path = op
            .get("path")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let val = op.get("value");

        if !matches!(op_name.as_str(), "replace" | "add") {
            return invalid_patch();
        }
        let Some(value) = val else {
            return invalid_patch();
        };
        if path.is_empty() {
            let Some(fields) = value.as_object() else {
                return invalid_patch();
            };
            if fields.is_empty()
                || !fields
                    .iter()
                    .all(|(key, v)| apply_user_field(&mut input, key, v))
            {
                return invalid_patch();
            }
        } else if !apply_user_field(&mut input, &path, value) {
            return invalid_patch();
        }
    }

    let (user, group_ids) = match state
        .enterprise_identity_repo
        .update_scim_user(
            &ctx.realm_id,
            ctx.client_app_id,
            ctx.org_id,
            user_id,
            input,
            Some(existing.updated_at),
        )
        .await
    {
        Ok(r) => r,
        Err(e) => return map_repo_error(e),
    };

    if let Some(uid) = user.linked_user_id {
        let key = format!("org_membership:{}:{}:{uid}", ctx.realm_id, ctx.org_id);
        let _ = state.cache.del(&key).await;
    }

    emit_scim_audit(
        &state,
        &ctx,
        if user.active {
            "user.patch"
        } else {
            "user.deactivate"
        },
        Some(user.id),
        AuditResult::Success,
        None,
    )
    .await;

    scim_response(StatusCode::OK, user_to_scim_json(&user, &group_ids))
}

async fn delete_user(
    State(state): State<AppState>,
    Path((realm_id, org_id, user_id)): Path<(String, Uuid, Uuid)>,
    headers: HeaderMap,
) -> Response {
    let ctx = match authenticate(&state, &realm_id, org_id, &headers).await {
        Ok(c) => c,
        Err(r) => return r,
    };
    let linked_uid = match state
        .enterprise_identity_repo
        .delete_scim_user(&ctx.realm_id, ctx.client_app_id, ctx.org_id, user_id)
        .await
    {
        Ok(uid) => uid,
        Err(e) => return map_repo_error(e),
    };

    if let Some(uid) = linked_uid {
        let key = format!("org_membership:{}:{}:{uid}", ctx.realm_id, ctx.org_id);
        let _ = state.cache.del(&key).await;
    }

    emit_scim_audit(
        &state,
        &ctx,
        "user.delete",
        Some(user_id),
        AuditResult::Success,
        None,
    )
    .await;

    StatusCode::NO_CONTENT.into_response()
}

async fn list_groups(
    State(state): State<AppState>,
    Path((realm_id, org_id)): Path<(String, Uuid)>,
    headers: HeaderMap,
    Query(query): Query<ScimListQuery>,
) -> Response {
    let ctx = match authenticate(&state, &realm_id, org_id, &headers).await {
        Ok(c) => c,
        Err(r) => return r,
    };

    let filter = match query
        .filter
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => match parse_scim_group_filter(raw) {
            Ok(f) => Some(f),
            Err(e) => {
                return scim_error(
                    StatusCode::BAD_REQUEST,
                    Some("invalidFilter"),
                    &e.to_string(),
                );
            }
        },
        None => None,
    };

    let (groups, total) = match state
        .enterprise_identity_repo
        .list_scim_groups(ctx.org_id, filter.as_ref(), query.start_index, query.count)
        .await
    {
        Ok(res) => res,
        Err(e) => return map_repo_error(e),
    };

    let resources: Vec<Value> = groups
        .iter()
        .map(|(g, members)| group_to_scim_json(g, members))
        .collect();
    scim_response(
        StatusCode::OK,
        json!({
            "schemas": [SCIM_LIST_SCHEMA],
            "totalResults": total,
            "startIndex": query.start_index.max(1),
            "itemsPerPage": resources.len(),
            "Resources": resources,
        }),
    )
}

async fn create_group(
    State(state): State<AppState>,
    Path((realm_id, org_id)): Path<(String, Uuid)>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let ctx = match authenticate(&state, &realm_id, org_id, &headers).await {
        Ok(c) => c,
        Err(r) => return r,
    };
    let display_name = match body
        .get("displayName")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(n) => n.to_string(),
        None => {
            return scim_error(
                StatusCode::BAD_REQUEST,
                Some("invalidValue"),
                "displayName is required",
            );
        }
    };
    let external_id = body
        .get("externalId")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let member_ids = match parse_group_members(&body) {
        Ok(m) => m,
        Err(r) => return r,
    };

    let res = match state
        .enterprise_identity_repo
        .create_or_upsert_scim_group(
            &ctx.realm_id,
            ctx.client_app_id,
            ctx.org_id,
            external_id,
            display_name,
            member_ids,
        )
        .await
    {
        Ok(r) => r,
        Err(e) => return map_repo_error(e),
    };

    for uid in res.affected_user_ids {
        let key = format!("org_membership:{}:{}:{uid}", ctx.realm_id, ctx.org_id);
        let _ = state.cache.del(&key).await;
    }

    emit_scim_audit(
        &state,
        &ctx,
        "group.create",
        Some(res.group.id),
        AuditResult::Success,
        None,
    )
    .await;

    let status = if res.created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    scim_response(status, group_to_scim_json(&res.group, &res.member_ids))
}

async fn get_group(
    State(state): State<AppState>,
    Path((realm_id, org_id, group_id)): Path<(String, Uuid, Uuid)>,
    headers: HeaderMap,
) -> Response {
    let ctx = match authenticate(&state, &realm_id, org_id, &headers).await {
        Ok(c) => c,
        Err(r) => return r,
    };
    match state
        .enterprise_identity_repo
        .get_scim_group(ctx.org_id, group_id)
        .await
    {
        Ok(Some((g, members))) => scim_response(StatusCode::OK, group_to_scim_json(&g, &members)),
        Ok(None) => scim_error(StatusCode::NOT_FOUND, None, "Group not found"),
        Err(e) => map_repo_error(e),
    }
}

async fn replace_group(
    State(state): State<AppState>,
    Path((realm_id, org_id, group_id)): Path<(String, Uuid, Uuid)>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let ctx = match authenticate(&state, &realm_id, org_id, &headers).await {
        Ok(c) => c,
        Err(r) => return r,
    };
    let display_name = match body
        .get("displayName")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(n) => n.to_string(),
        None => {
            return scim_error(
                StatusCode::BAD_REQUEST,
                Some("invalidValue"),
                "displayName is required",
            );
        }
    };
    let external_id = body
        .get("externalId")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let member_ids = match parse_group_members(&body) {
        Ok(m) => m,
        Err(r) => return r,
    };

    let (group, members, affected) = match state
        .enterprise_identity_repo
        .update_scim_group(
            &ctx.realm_id,
            ctx.client_app_id,
            ctx.org_id,
            group_id,
            external_id,
            display_name,
            member_ids,
            None,
        )
        .await
    {
        Ok(r) => r,
        Err(e) => return map_repo_error(e),
    };

    for uid in affected {
        let key = format!("org_membership:{}:{}:{uid}", ctx.realm_id, ctx.org_id);
        let _ = state.cache.del(&key).await;
    }

    scim_response(StatusCode::OK, group_to_scim_json(&group, &members))
}

async fn patch_group(
    State(state): State<AppState>,
    Path((realm_id, org_id, group_id)): Path<(String, Uuid, Uuid)>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let ctx = match authenticate(&state, &realm_id, org_id, &headers).await {
        Ok(c) => c,
        Err(r) => return r,
    };
    let (existing, mut members) = match state
        .enterprise_identity_repo
        .get_scim_group(ctx.org_id, group_id)
        .await
    {
        Ok(Some(r)) => r,
        Ok(None) => return scim_error(StatusCode::NOT_FOUND, None, "Group not found"),
        Err(e) => return map_repo_error(e),
    };

    let mut display_name = existing.display_name.clone();
    let ops = match body.get("Operations").and_then(|v| v.as_array()) {
        Some(o) if !o.is_empty() => o,
        _ => {
            return scim_error(
                StatusCode::BAD_REQUEST,
                Some("invalidSyntax"),
                "PATCH Operations array is required",
            );
        }
    };

    for op in ops {
        let op_name = op
            .get("op")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let path = op
            .get("path")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let val = op.get("value");

        if path == "displayname"
            && matches!(op_name.as_str(), "replace" | "add")
            && let Some(s) = val
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            display_name = s.to_string();
        } else if path == "members" {
            if op_name == "remove" && val.is_none() {
                members.clear();
                continue;
            }
            let Some(arr) = val.and_then(Value::as_array) else {
                return invalid_patch();
            };
            let ids = match parse_member_array(arr) {
                Ok(ids) => ids,
                Err(r) => return r,
            };
            match op_name.as_str() {
                "replace" => members = ids,
                "add" => {
                    for id in ids {
                        if !members.contains(&id) {
                            members.push(id);
                        }
                    }
                }
                "remove" => members.retain(|id| !ids.contains(id)),
                _ => return invalid_patch(),
            }
        } else if op_name == "remove"
            && let Some(id) = path
                .strip_prefix(r#"members[value eq ""#)
                .and_then(|s| s.strip_suffix(r#""]"#))
            && let Ok(uuid) = Uuid::parse_str(id)
        {
            members.retain(|id| *id != uuid);
        } else {
            return invalid_patch();
        }
    }

    let (group, updated_members, affected) = match state
        .enterprise_identity_repo
        .update_scim_group(
            &ctx.realm_id,
            ctx.client_app_id,
            ctx.org_id,
            group_id,
            existing.external_id,
            display_name,
            members,
            Some(existing.updated_at),
        )
        .await
    {
        Ok(r) => r,
        Err(e) => return map_repo_error(e),
    };

    for uid in affected {
        let key = format!("org_membership:{}:{}:{uid}", ctx.realm_id, ctx.org_id);
        let _ = state.cache.del(&key).await;
    }

    scim_response(StatusCode::OK, group_to_scim_json(&group, &updated_members))
}

async fn delete_group(
    State(state): State<AppState>,
    Path((realm_id, org_id, group_id)): Path<(String, Uuid, Uuid)>,
    headers: HeaderMap,
) -> Response {
    let ctx = match authenticate(&state, &realm_id, org_id, &headers).await {
        Ok(c) => c,
        Err(r) => return r,
    };
    let affected = match state
        .enterprise_identity_repo
        .delete_scim_group(&ctx.realm_id, ctx.client_app_id, ctx.org_id, group_id)
        .await
    {
        Ok(a) => a,
        Err(e) => return map_repo_error(e),
    };

    for uid in affected {
        let key = format!("org_membership:{}:{}:{uid}", ctx.realm_id, ctx.org_id);
        let _ = state.cache.del(&key).await;
    }

    emit_scim_audit(
        &state,
        &ctx,
        "group.delete",
        Some(group_id),
        AuditResult::Success,
        None,
    )
    .await;

    StatusCode::NO_CONTENT.into_response()
}
