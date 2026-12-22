// External MCP resource whitelist management face: '/api/mcp-resources'
// CRUD over realm-level trusted external MCP server resource entries,
// guarded by the settings.view / settings.manage permissions.

use axum::{
    Extension, Json,
    extract::{Path, State},
    http::HeaderMap,
};
use herald_api_base::application::http::auth::util::{ClientIp, user_agent_from_headers};
use herald_api_base::application::http::common::auth_utils::AdminIdentity;
use herald_api_base::application::http::server::api_entities::{ApiError, ApiResult};
use herald_api_base::application::http::state::AppState;
use herald_core::domain::audit::{
    ActorType, AuditAction, AuditCategory, AuditContext, AuditEventRepository, AuditResult,
    AuditTargetType, NewAuditEvent,
};
use herald_core::domain::authentication::Identity;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ExternalMcpResourceItem {
    pub id: Uuid,
    pub realm_id: String,
    /// Exact-match https resource URI (RFC 8707 audience); immutable after
    /// creation — changing the address means delete + create.
    pub resource_uri: String,
    pub display_name: String,
    /// Maximal scope tokens authorizable for this resource (empty =
    /// strictest, scope-less authorizations only).
    pub scopes: Vec<String>,
    pub enabled: bool,
    /// Monotonic disable counter (bumped on every disable, never on
    /// re-enable); stale vs a token family's recorded generation = that
    /// family can never refresh again.
    pub generation: i64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ExternalMcpResourcesDto {
    pub items: Vec<ExternalMcpResourceItem>,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateExternalMcpResourceRequest {
    /// https resource URI of the external MCP server (RFC 8707 audience).
    pub resource_uri: String,
    /// 1-100 characters, shown on the consent page and the session list.
    pub display_name: String,
    /// Maximal authorizable scope tokens; omitted = empty = strictest.
    pub scopes: Option<Vec<String>>,
    /// Omitted = enabled.
    pub enabled: Option<bool>,
}

/// `resourceUri` is deliberately absent — it is immutable after creation
/// (changing the address = delete + create).
#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateExternalMcpResourceRequest {
    pub display_name: Option<String>,
    pub scopes: Option<Vec<String>>,
    /// Setting to false atomically bumps `generation`, invalidating refresh
    /// for every issued token family; re-enabling does not restore them.
    pub enabled: Option<bool>,
}

fn to_dto(
    model: &herald_entity::external_mcp_resource::Model,
    scopes: Vec<String>,
) -> ExternalMcpResourceItem {
    ExternalMcpResourceItem {
        id: model.id,
        realm_id: model.realm_id.clone(),
        resource_uri: model.resource_uri.clone(),
        display_name: model.display_name.clone(),
        scopes,
        enabled: model.enabled,
        generation: model.generation,
        created_at: model.created_at.to_rfc3339(),
        updated_at: model.updated_at.to_rfc3339(),
    }
}

/// https-only resource URI shape: parseable, has a host, no userinfo /
/// query / fragment, within the byte cap. The sub-checks are the shared
/// `https_url_shape_violation` rule (same hygiene the CIMD client_id gate
/// enforces); exact-match is enforced by the whitelist lookup itself (no
/// wildcard/prefix semantics).
fn validate_resource_uri(uri: &str) -> Result<(), ApiError> {
    if uri.len() > herald_core::domain::security_constants::EXTERNAL_MCP_RESOURCE_URI_MAX_BYTES {
        return Err(ApiError::bad_request(format!(
            "resourceUri exceeds {} bytes",
            herald_core::domain::security_constants::EXTERNAL_MCP_RESOURCE_URI_MAX_BYTES
        )));
    }
    let url = url::Url::parse(uri)
        .map_err(|_| ApiError::bad_request("resourceUri must be a valid https URL"))?;
    match herald_core::domain::client::https_url_shape_violation(&url) {
        None => Ok(()),
        Some(herald_core::domain::client::HttpsUrlShapeViolation::NotHttps) => {
            Err(ApiError::bad_request("resourceUri must be an https URL"))
        }
        Some(herald_core::domain::client::HttpsUrlShapeViolation::NoHost) => {
            Err(ApiError::bad_request("resourceUri must have a host"))
        }
        Some(herald_core::domain::client::HttpsUrlShapeViolation::HasUserInfo) => Err(
            ApiError::bad_request("resourceUri must not contain user info"),
        ),
        Some(herald_core::domain::client::HttpsUrlShapeViolation::HasQueryOrFragment) => Err(
            ApiError::bad_request("resourceUri must not contain a query or fragment"),
        ),
    }
}

fn validate_display_name(name: &str) -> Result<(), ApiError> {
    let len = name.chars().count();
    if !(1..=100).contains(&len) {
        return Err(ApiError::bad_request(
            "displayName must be 1-100 characters",
        ));
    }
    Ok(())
}

/// RFC 6749 §3.3 scope-token charset (%x21 / %x23-5B / %x5D-7E): excludes
/// space, quote and backslash — tokens ride state records, JWT claims and
/// whitelist storage verbatim.
fn is_scope_token(token: &str) -> bool {
    !token.is_empty()
        && token.len()
            <= herald_core::domain::security_constants::EXTERNAL_MCP_RESOURCE_SCOPE_TOKEN_MAX_BYTES
        && token
            .bytes()
            .all(|byte| (0x21..=0x7e).contains(&byte) && byte != b'"' && byte != b'\\')
}

fn validate_scopes(scopes: &[String]) -> Result<Vec<String>, ApiError> {
    if scopes.len() > herald_core::domain::security_constants::EXTERNAL_MCP_RESOURCE_SCOPE_MAX_COUNT
    {
        return Err(ApiError::bad_request(format!(
            "scopes must contain at most {} entries",
            herald_core::domain::security_constants::EXTERNAL_MCP_RESOURCE_SCOPE_MAX_COUNT
        )));
    }
    for token in scopes {
        if !is_scope_token(token) {
            return Err(ApiError::bad_request(format!(
                "scope '{token}' must be 1-128 bytes of scope-token characters (no spaces, quotes or backslashes)"
            )));
        }
    }
    // Order-preserving dedup: a duplicated token carries no extra meaning.
    let mut seen = std::collections::HashSet::new();
    Ok(scopes
        .iter()
        .filter(|token| seen.insert((*token).clone()))
        .cloned()
        .collect())
}

async fn write_audit(
    state: &AppState,
    realm_id: &str,
    action: AuditAction,
    resource_id: Uuid,
    resource_uri: &str,
    details: serde_json::Value,
    audit: &AuditContext,
) {
    if let Err(error) = state
        .audit_event_repository
        .create(NewAuditEvent {
            realm_id: realm_id.to_string(),
            category: AuditCategory::RealmManagement,
            action,
            actor_id: audit.actor_id.clone(),
            actor_type: Some(ActorType::Admin),
            actor_name: audit.actor_name.clone(),
            target_type: AuditTargetType::Realm,
            target_id: resource_id.to_string(),
            target_name: Some(resource_uri.to_string()),
            result: AuditResult::Success,
            details: Some(details),
            ip_address: audit.ip_address.clone(),
            user_agent: audit.user_agent.clone(),
            trace_id: None,
        })
        .await
    {
        tracing::warn!(error = %error, "Failed to record external MCP resource audit event");
    }
}

/// List the realm's external MCP resource whitelist entries
#[utoipa::path(
    get,
    path = "/api/mcp-resources",
    tag = "mcp-resources",
    operation_id = "listExternalMcpResources",
    responses(
        (status = 200, description = "Whitelist entries in stable creation order", body = ExternalMcpResourcesDto),
        (status = 401, description = "Unauthorized", body = herald_api_base::application::http::server::api_entities::ErrorResponse),
        (status = 403, description = "Missing settings.view", body = herald_api_base::application::http::server::api_entities::ErrorResponse),
        (status = 500, description = "Internal server error", body = herald_api_base::application::http::server::api_entities::ErrorResponse)
    )
)]
pub async fn list_external_mcp_resources(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<ApiResult<ExternalMcpResourcesDto>, ApiError> {
    let admin = AdminIdentity::require(identity, "external MCP resources")?;
    let realm_id = admin.realm_id().to_string();
    admin.require_permission(&state, "settings", "view").await?;

    let models = state
        .external_mcp_resource_repo
        .list(&realm_id)
        .await
        .map_err(api_error_from_core)?;
    let mut items = Vec::with_capacity(models.len());
    for model in &models {
        let scopes = herald_core::infrastructure::mcp_resources::parse_scopes(&model.scopes)
            .map_err(api_error_from_core)?;
        items.push(to_dto(model, scopes));
    }
    Ok(ApiResult::ok(ExternalMcpResourcesDto { items }))
}

/// Create a whitelist entry (immediately usable by this realm's authorize
/// flows when enabled)
#[utoipa::path(
    post,
    path = "/api/mcp-resources",
    tag = "mcp-resources",
    operation_id = "createExternalMcpResource",
    request_body = CreateExternalMcpResourceRequest,
    responses(
        (status = 201, description = "Entry created", body = ExternalMcpResourceItem),
        (status = 400, description = "Non-https resourceUri or duplicate within the realm", body = herald_api_base::application::http::server::api_entities::ErrorResponse),
        (status = 401, description = "Unauthorized", body = herald_api_base::application::http::server::api_entities::ErrorResponse),
        (status = 403, description = "Missing settings.manage", body = herald_api_base::application::http::server::api_entities::ErrorResponse),
        (status = 500, description = "Internal server error", body = herald_api_base::application::http::server::api_entities::ErrorResponse)
    )
)]
pub async fn create_external_mcp_resource(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(payload): Json<CreateExternalMcpResourceRequest>,
) -> Result<ApiResult<ExternalMcpResourceItem>, ApiError> {
    let admin = AdminIdentity::require(identity.clone(), "external MCP resources")?;
    let realm_id = admin.realm_id().to_string();
    admin
        .require_permission(&state, "settings", "manage")
        .await?;

    validate_resource_uri(&payload.resource_uri)?;
    validate_display_name(&payload.display_name)?;
    let scopes = validate_scopes(payload.scopes.as_deref().unwrap_or(&[]))?;
    let enabled = payload.enabled.unwrap_or(true);

    let model = state
        .external_mcp_resource_repo
        .create(
            &realm_id,
            &payload.resource_uri,
            &payload.display_name,
            &scopes,
            enabled,
        )
        .await
        .map_err(api_error_from_core)?;
    write_audit(
        &state,
        &realm_id,
        AuditAction::McpResourceCreate,
        model.id,
        &model.resource_uri,
        serde_json::json!({
            "resourceUri": model.resource_uri,
            "displayName": model.display_name,
            "scopeCount": scopes.len(),
            "enabled": model.enabled,
        }),
        &AuditContext::admin(&identity, ip, user_agent_from_headers(&headers)),
    )
    .await;
    Ok(ApiResult::created(to_dto(&model, scopes)))
}

/// Update an entry's display name, scope list and/or enabled state
/// (`resourceUri` is immutable)
#[utoipa::path(
    put,
    path = "/api/mcp-resources/{resourceId}",
    tag = "mcp-resources",
    operation_id = "updateExternalMcpResource",
    params(
        ("resourceId" = uuid::Uuid, Path, description = "Whitelist entry id"),
    ),
    request_body = UpdateExternalMcpResourceRequest,
    responses(
        (status = 200, description = "Entry updated", body = ExternalMcpResourceItem),
        (status = 400, description = "Invalid field values", body = herald_api_base::application::http::server::api_entities::ErrorResponse),
        (status = 401, description = "Unauthorized", body = herald_api_base::application::http::server::api_entities::ErrorResponse),
        (status = 403, description = "Missing settings.manage", body = herald_api_base::application::http::server::api_entities::ErrorResponse),
        (status = 404, description = "Unknown entry for this realm", body = herald_api_base::application::http::server::api_entities::ErrorResponse),
        (status = 500, description = "Internal server error", body = herald_api_base::application::http::server::api_entities::ErrorResponse)
    )
)]
pub async fn update_external_mcp_resource(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Path(resource_id): Path<Uuid>,
    Json(payload): Json<UpdateExternalMcpResourceRequest>,
) -> Result<ApiResult<ExternalMcpResourceItem>, ApiError> {
    let admin = AdminIdentity::require(identity.clone(), "external MCP resources")?;
    let realm_id = admin.realm_id().to_string();
    admin
        .require_permission(&state, "settings", "manage")
        .await?;

    if let Some(display_name) = &payload.display_name {
        validate_display_name(display_name)?;
    }
    let scopes = match &payload.scopes {
        Some(scopes) => Some(validate_scopes(scopes)?),
        None => None,
    };

    let mut changed_fields: Vec<&str> = Vec::new();
    let mut model = if payload.display_name.is_some() || payload.scopes.is_some() {
        changed_fields.extend(payload.display_name.is_some().then_some("displayName"));
        changed_fields.extend(payload.scopes.is_some().then_some("scopes"));
        state
            .external_mcp_resource_repo
            .update_display_or_scopes(
                &realm_id,
                resource_id,
                payload.display_name.clone(),
                scopes.clone(),
            )
            .await
            .map_err(api_error_from_core)?
    } else {
        // Enable/disable-only updates still need the row (for the 404 and
        // the response); fetch through the same realm-scoped path.
        state
            .external_mcp_resource_repo
            .find_by_id(&realm_id, resource_id)
            .await
            .map_err(api_error_from_core)?
            .ok_or(ApiError::not_found("External MCP resource not found"))?
    };

    if let Some(enabled) = payload.enabled {
        changed_fields.push("enabled");
        model = state
            .external_mcp_resource_repo
            .update_enabled_with_generation(&realm_id, resource_id, enabled)
            .await
            .map_err(api_error_from_core)?;
    }

    let model_scopes = herald_core::infrastructure::mcp_resources::parse_scopes(&model.scopes)
        .map_err(api_error_from_core)?;
    write_audit(
        &state,
        &realm_id,
        AuditAction::McpResourceUpdate,
        model.id,
        &model.resource_uri,
        serde_json::json!({
            "resourceUri": model.resource_uri,
            "changed": changed_fields,
            "enabled": model.enabled,
            "generation": model.generation,
        }),
        &AuditContext::admin(&identity, ip, user_agent_from_headers(&headers)),
    )
    .await;
    Ok(ApiResult::ok(to_dto(&model, model_scopes)))
}

/// Delete a whitelist entry (effect equals disabling + removing the
/// configuration: new authorizations and refreshes are refused immediately)
#[utoipa::path(
    delete,
    path = "/api/mcp-resources/{resourceId}",
    tag = "mcp-resources",
    operation_id = "deleteExternalMcpResource",
    params(
        ("resourceId" = uuid::Uuid, Path, description = "Whitelist entry id"),
    ),
    responses(
        (status = 204, description = "Entry deleted"),
        (status = 401, description = "Unauthorized", body = herald_api_base::application::http::server::api_entities::ErrorResponse),
        (status = 403, description = "Missing settings.manage", body = herald_api_base::application::http::server::api_entities::ErrorResponse),
        (status = 404, description = "Unknown entry for this realm", body = herald_api_base::application::http::server::api_entities::ErrorResponse),
        (status = 500, description = "Internal server error", body = herald_api_base::application::http::server::api_entities::ErrorResponse)
    )
)]
pub async fn delete_external_mcp_resource(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Path(resource_id): Path<Uuid>,
) -> Result<ApiResult<()>, ApiError> {
    let admin = AdminIdentity::require(identity.clone(), "external MCP resources")?;
    let realm_id = admin.realm_id().to_string();
    admin
        .require_permission(&state, "settings", "manage")
        .await?;

    // Read before delete so the audit row can carry the resource URI.
    let models = state
        .external_mcp_resource_repo
        .list(&realm_id)
        .await
        .map_err(api_error_from_core)?;
    let target = models
        .iter()
        .find(|model| model.id == resource_id)
        .ok_or(ApiError::not_found("External MCP resource not found"))?;
    let resource_uri = target.resource_uri.clone();

    state
        .external_mcp_resource_repo
        .delete(&realm_id, resource_id)
        .await
        .map_err(api_error_from_core)?;
    write_audit(
        &state,
        &realm_id,
        AuditAction::McpResourceDelete,
        resource_id,
        &resource_uri,
        serde_json::json!({ "resourceUri": resource_uri }),
        &AuditContext::admin(&identity, ip, user_agent_from_headers(&headers)),
    )
    .await;
    Ok(ApiResult::no_content())
}

fn api_error_from_core(
    error: herald_core::domain::common::entities::app_errors::CoreError,
) -> ApiError {
    use herald_core::domain::common::entities::app_errors::CoreError;
    match error {
        // The C1 contract maps duplicate and invalid URI both to 400.
        CoreError::Conflict(message) => ApiError::bad_request(message),
        CoreError::NotFound => ApiError::not_found("External MCP resource not found"),
        error => {
            tracing::error!(%error, "External MCP resource admin operation failed");
            ApiError::internal("Internal server error".to_string())
        }
    }
}

pub fn router() -> axum::Router<AppState> {
    axum::Router::new()
        .route(
            "/",
            axum::routing::get(list_external_mcp_resources).post(create_external_mcp_resource),
        )
        .route(
            "/{resourceId}",
            axum::routing::put(update_external_mcp_resource).delete(delete_external_mcp_resource),
        )
}
