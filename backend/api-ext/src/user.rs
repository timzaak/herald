// User Management API for Third-Party Integration
//
// Allows third-party apps to manage users within a realm using API Key authentication.

use axum::{
    Json,
    extract::{Extension, Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use herald_api_base::application::http::auth::util::{
    ClientIp, normalize_email, user_agent_from_headers,
};
use herald_api_base::application::http::common::error_codes::ErrorCode;
use herald_api_base::application::http::common::error_helpers::json_error;
use herald_api_base::application::http::server::api_entities::{ApiError, ErrorResponse};
use herald_api_base::application::http::state::AppState;
use herald_core::domain::audit::AuditContext;
use herald_core::domain::authentication::Identity;
use herald_core::domain::user::AdminUserService;
use herald_core::domain::user::admin_dtos::CreateUserWithRolesRequest;
use herald_core::domain::user::admin_errors::UserAdminError;
use herald_core::domain::user::ports::UserService;
use herald_core::domain::user_attributes::AttributeSurface;
use herald_core::domain::webhook_outbound::{
    OutboundEventInput, OutboundEventPublisher, OutboundEventType,
};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::authz::{require_principal_permission, require_realm_membership};

/// Request body for creating a user via the ext API
#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateUserExtRequest {
    pub email: String,
    pub password: String,
    pub nickname: Option<String>,
}

pub(crate) fn is_valid_email(email: &str) -> bool {
    let trimmed = email.trim();
    let Some((local, domain)) = trimmed.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !domain.contains("..")
}

/// Query parameters for listing users via the ext API
#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ListUsersExtQuery {
    pub page: Option<u64>,
    pub page_size: Option<u64>,
}

/// User info returned in responses
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UserInfoResponse {
    pub id: String,
    pub email: String,
    pub nickname: Option<String>,
    pub status: herald_core::domain::user::UserStatus,
    pub created_at: String,
}

/// Paginated list of users in a realm
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UserListResponse {
    pub items: Vec<UserInfoResponse>,
    pub page: u64,
    pub page_size: u64,
    pub total: i64,
}

/// Create a new user in a realm
///
/// Creates a user in the specified realm. Only principals with `users.create` permission
/// in the target realm may invoke this endpoint.
///
/// # Authentication
/// Requires valid API Key via X-API-Key header
///
/// # Authorization
/// The caller must have `users.create` permission in the target realm.
#[utoipa::path(
    post,
    path = "/api/ext/realms/{realmId}/users",
    tag = "ext",
    params(
        ("realmId" = String, Path, description = "Realm ID")
    ),
    request_body = CreateUserExtRequest,
    responses(
        (status = 201, description = "User created successfully", body = UserInfoResponse),
        (status = 400, description = "Validation error", body = ErrorResponse),
        (status = 401, description = "Unauthorized - Invalid or missing API Key", body = ErrorResponse),
        (status = 403, description = "Forbidden - Cross-realm access or permission denied", body = ErrorResponse),
        (status = 409, description = "Email already exists", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    ),
    security(("api_key" = []))
)]
pub async fn create_user(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path(realm_id): Path<String>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(req): Json<CreateUserExtRequest>,
) -> Response {
    // 1. Authorization: requires users.create in the target realm
    if let Err(resp) =
        require_principal_permission(&state, &identity, &realm_id, "users", "create").await
    {
        return resp.into_response();
    }

    // 2. Cross-realm ownership check
    if let Err(resp) = require_realm_membership(&identity, &realm_id, "user creation") {
        return resp.into_response();
    }

    // 3. Validate input
    if !is_valid_email(&req.email) {
        return json_error(StatusCode::BAD_REQUEST, ErrorCode::ValidationError);
    }
    if req.password.len() < 8 || req.password.len() > 100 {
        return json_error(StatusCode::BAD_REQUEST, ErrorCode::ValidationError);
    }

    tracing::info!(
        realm_id = %realm_id,
        email = %req.email,
        "User creation requested via ext API"
    );

    // 4. Build domain request. Email goes through the same trim + lowercase
    // normalization as signup/admin-create: the account unique index is
    // case-sensitive, so skipping it here would mint shadow accounts that
    // differ from a self-registered one only by case.
    let create_req = CreateUserWithRolesRequest {
        email: normalize_email(&req.email),
        password: req.password,
        nickname: req.nickname,
        role_ids: vec![],
        status: Some(1),
    };

    // 5. Call domain service. The pre-authorized entry skips the domain
    // users.manage re-check: this ext face is gated by users.create at the
    // handler (its own permission tier), so the admin-face requirement must
    // not double-gate API keys provisioned with only users.create.
    let ctx = AuditContext::admin(&identity, ip, user_agent_from_headers(&headers));
    match state
        .admin_user_service
        .create_user_with_roles_pre_authorized(identity, ctx, &realm_id, create_req)
        .await
    {
        Ok(admin_user) => {
            tracing::info!(user_id = %admin_user.id, "User created successfully via ext API");
            // user.created covers every creation source equally —
            // admin, ext API, and self-service registration.
            state
                .webhook_outbound
                .emit(vec![OutboundEventInput::user_event(
                    realm_id.clone(),
                    OutboundEventType::UserCreated,
                    chrono::Utc::now(),
                    admin_user.id,
                )])
                .await;
            (
                StatusCode::CREATED,
                Json(admin_user_to_response(admin_user)),
            )
                .into_response()
        }
        Err(UserAdminError::DuplicateEmail(_)) => {
            json_error(StatusCode::CONFLICT, ErrorCode::EmailAlreadyExists)
        }
        Err(e) => {
            tracing::error!("Failed to create user: {}", e);
            ApiError::from(herald_core::domain::common::entities::app_errors::CoreError::from(e))
                .into_response()
        }
    }
}

/// List users in a realm
///
/// Returns a paginated list of users in the specified realm.
/// Default page_size is 20, maximum is 100.
///
/// # Authentication
/// Requires valid API Key via X-API-Key header
///
/// # Authorization
/// The caller must have `users.view` permission in the target realm.
#[utoipa::path(
    get,
    path = "/api/ext/realms/{realmId}/users",
    tag = "ext",
    params(
        ("realmId" = String, Path, description = "Realm ID"),
        ("page" = Option<u64>, Query, description = "Page number (1-based, default 1)"),
        ("pageSize" = Option<u64>, Query, description = "Page size (default 20, max 100)")
    ),
    responses(
        (status = 200, description = "Users listed successfully", body = UserListResponse),
        (status = 401, description = "Unauthorized - Invalid or missing API Key", body = ErrorResponse),
        (status = 403, description = "Forbidden - Cross-realm access or permission denied", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    ),
    security(("api_key" = []))
)]
pub async fn list_users(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path(realm_id): Path<String>,
    Query(query): Query<ListUsersExtQuery>,
) -> Response {
    // 1. Authorization: requires users.view in the target realm
    if let Err(resp) =
        require_principal_permission(&state, &identity, &realm_id, "users", "view").await
    {
        return resp.into_response();
    }

    // 2. Cross-realm ownership check
    if let Err(resp) = require_realm_membership(&identity, &realm_id, "user list") {
        return resp.into_response();
    }

    // 3. Normalize pagination: default page=1, page_size=20, max 100
    let page = query.page.unwrap_or(1).max(1);
    let page_size = query.page_size.unwrap_or(20).clamp(1, 100);

    tracing::info!(
        realm_id = %realm_id,
        page,
        page_size,
        "User list requested via ext API"
    );

    // 4. Call domain service with pagination
    match state
        .service
        .user_service()
        .list_users(
            identity,
            realm_id.clone(),
            page,
            page_size,
            None,
            None,
            None,
        )
        .await
    {
        Ok((users, total)) => {
            let user_responses: Vec<UserInfoResponse> =
                users.into_iter().map(user_to_response).collect();
            tracing::info!(
                realm_id = %realm_id,
                user_count = user_responses.len(),
                total,
                "Users listed successfully via ext API"
            );
            Json(UserListResponse {
                items: user_responses,
                page,
                page_size,
                total,
            })
            .into_response()
        }
        Err(e) => {
            tracing::error!("Failed to list users: {}", e);
            ApiError::from(e).into_response()
        }
    }
}

/// Get a single user by ID within a realm
///
/// Returns detailed information for the specified user.
///
/// # Authentication
/// Requires valid API Key via X-API-Key header
///
/// # Authorization
/// The caller must have `users.view` permission in the target realm.
#[utoipa::path(
    get,
    path = "/api/ext/realms/{realmId}/users/{userId}",
    tag = "ext",
    params(
        ("realmId" = String, Path, description = "Realm ID"),
        ("userId" = String, Path, description = "User ID")
    ),
    responses(
        (status = 200, description = "User retrieved successfully", body = UserInfoResponse),
        (status = 400, description = "Invalid user ID format", body = ErrorResponse),
        (status = 401, description = "Unauthorized - Invalid or missing API Key", body = ErrorResponse),
        (status = 403, description = "Forbidden - Cross-realm access or permission denied", body = ErrorResponse),
        (status = 404, description = "User not found", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    ),
    security(("api_key" = []))
)]
pub async fn get_user(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path((realm_id, user_id)): Path<(String, String)>,
) -> Response {
    // 1. Authorization: requires users.view in the target realm
    if let Err(resp) =
        require_principal_permission(&state, &identity, &realm_id, "users", "view").await
    {
        return resp.into_response();
    }

    // 2. Cross-realm ownership check
    if let Err(resp) = require_realm_membership(&identity, &realm_id, "user access") {
        return resp.into_response();
    }

    // 3. Parse user ID
    let user_uuid = match Uuid::parse_str(&user_id) {
        Ok(uuid) => uuid,
        Err(_) => {
            return json_error(StatusCode::BAD_REQUEST, ErrorCode::InvalidUserIdFormat);
        }
    };

    tracing::info!(
        realm_id = %realm_id,
        user_id = %user_uuid,
        "User detail requested via ext API"
    );

    // 4. Call domain service
    match state
        .admin_user_service
        .get_user_admin(identity, &realm_id, user_uuid)
        .await
    {
        Ok(admin_user) => {
            tracing::info!(user_id = %admin_user.id, "User retrieved successfully via ext API");
            Json(admin_user_to_response(admin_user)).into_response()
        }
        Err(UserAdminError::UserNotFound(_)) => {
            json_error(StatusCode::NOT_FOUND, ErrorCode::UserNotFound)
        }
        Err(e) => {
            tracing::error!("Failed to get user: {}", e);
            ApiError::from(herald_core::domain::common::entities::app_errors::CoreError::from(e))
                .into_response()
        }
    }
}

/// Map AdminUser (from admin service) to UserInfoResponse
fn admin_user_to_response(
    user: herald_core::domain::user::admin_dtos::AdminUser,
) -> UserInfoResponse {
    UserInfoResponse {
        id: user.id.to_string(),
        email: user.email,
        nickname: user.nickname,
        status: herald_core::domain::user::UserStatus::from(user.status),
        created_at: user.created_at,
    }
}

/// Map User entity (from user service) to UserInfoResponse
fn user_to_response(user: herald_core::domain::user::entities::User) -> UserInfoResponse {
    UserInfoResponse {
        id: user.id.to_string(),
        email: user.email,
        nickname: user.nickname,
        status: user.status,
        created_at: user.created_at.to_rfc3339(),
    }
}

// User attribute values (user-attributes, US-UA-003)
//
// GET/PUT '/api/ext/realms/{realmId}/users/{userId}/attributes'. Same
// guard order as get_user above (permission → realm membership → uuid);
// read needs users.view, write users.manage. This is a permission-granted
// face: every declared attribute is returned regardless of
// thirdPartyVisible (DEC-user-attributes-006). DTO shapes mirror the admin
// value face (api-admin admin_users/attributes.rs) — pinned by tests.

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UserAttributeEntryExtDto {
    pub name: String,
    pub display_name: String,
    /// "string" | "integer" | "decimal"
    pub value_type: String,
    pub required: bool,
    /// Declared per-value length cap; null = server default.
    pub max_length: Option<i32>,
    /// Declared enum options; null = not an enum.
    pub enum_options: Option<Vec<String>>,
    /// Declared regex (RE2, fully anchored server-side); null = none.
    pub regex: Option<String>,
    pub multi_value: bool,
    pub self_editable: bool,
    pub third_party_visible: bool,
    /// The user's current values; empty array = unset.
    pub values: Vec<String>,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UserAttributesExtDto {
    pub attributes: Vec<UserAttributeEntryExtDto>,
}

/// Wire union of one value in a merge write: string (single value),
/// array of strings (multi value), or null (clear). An empty array clears
/// too — same semantics as null.
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(untagged)]
pub enum AttributeValueExtWire {
    Single(String),
    Multiple(Vec<String>),
    Clear,
    /// Type-mismatched JSON (number/bool/object), matching last. Without
    /// this variant serde's untagged failure would surface as axum's 422
    /// plain-text rejection, breaking the documented standard error
    /// envelope; routing it here rejects with the standard 400 instead.
    Unsupported(serde_json::Value),
}

impl AttributeValueExtWire {
    fn into_write(
        self,
        name: &str,
    ) -> Result<Option<Vec<String>>, herald_core::domain::user_attributes::UserAttributeError> {
        match self {
            AttributeValueExtWire::Single(value) => Ok(Some(vec![value])),
            AttributeValueExtWire::Multiple(values) => Ok(Some(values)),
            AttributeValueExtWire::Clear => Ok(None),
            AttributeValueExtWire::Unsupported(_) => Err(
                herald_core::domain::user_attributes::UserAttributeError::InvalidValueType {
                    attribute: name.to_string(),
                },
            ),
        }
    }
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SetUserAttributesExtRequest {
    /// Merge semantics: each provided key replaces that attribute's values
    /// (null / empty array clears), omitted keys stay untouched,
    /// all-or-nothing on the server.
    pub attributes: std::collections::BTreeMap<String, AttributeValueExtWire>,
}

fn attributes_to_dto(
    entries: Vec<herald_core::domain::user_attributes::UserAttributeEntry>,
) -> UserAttributesExtDto {
    UserAttributesExtDto {
        attributes: entries
            .into_iter()
            .map(|entry| UserAttributeEntryExtDto {
                name: entry.name,
                display_name: entry.display_name,
                value_type: entry.value_type.as_str().to_string(),
                required: entry.required,
                max_length: entry.max_length,
                enum_options: entry.enum_options,
                regex: entry.regex,
                multi_value: entry.multi_value,
                self_editable: entry.self_editable,
                third_party_visible: entry.third_party_visible,
                values: entry.values,
            })
            .collect(),
    }
}

/// Audit actor for the ext face: the Client App the key is bound to; an
/// unbound key falls back to the key itself as the acting client.
async fn ext_attribute_audit_context(
    state: &AppState,
    identity: &Identity,
    ip: String,
    user_agent: Option<String>,
) -> AuditContext {
    let bound_app_id = identity.as_third_party().and_then(|key| key.client_app_id);
    if let Some(app_id) = bound_app_id
        && let Ok(Some(app)) = crate::client_app_scope::load_bound_client_app(state, app_id).await
    {
        return AuditContext::ext_client(&app.client_id, Some(app.name), ip, user_agent);
    }
    let key = identity.as_third_party();
    AuditContext {
        actor_id: key.map(|k| k.id.clone()).unwrap_or_default(),
        actor_type: Some(herald_core::domain::audit::ActorType::Client),
        actor_name: key.map(|k| k.name.clone()),
        ip_address: Some(ip),
        user_agent,
        trace_id: None,
    }
}

/// Read a user's attributes (ext face)
#[utoipa::path(
    get,
    path = "/api/ext/realms/{realmId}/users/{userId}/attributes",
    tag = "ext",
    operation_id = "get_user_attributes_ext",
    params(
        ("realmId" = String, Path, description = "Realm ID"),
        ("userId" = String, Path, description = "User ID")
    ),
    responses(
        (status = 200, description = "Every declared attribute with the user's values (permission face: includes not-third-party-visible attributes)", body = UserAttributesExtDto),
        (status = 400, description = "Invalid user ID format", body = ErrorResponse),
        (status = 401, description = "Unauthorized - Invalid or missing API Key", body = ErrorResponse),
        (status = 403, description = "Forbidden - Cross-realm access or permission denied", body = ErrorResponse),
        (status = 404, description = "User not found", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    ),
    security(("api_key" = []))
)]
pub async fn get_user_attributes_ext(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path((realm_id, user_id)): Path<(String, String)>,
) -> Response {
    // 1. Authorization: requires users.view in the target realm
    if let Err(resp) =
        require_principal_permission(&state, &identity, &realm_id, "users", "view").await
    {
        return resp.into_response();
    }

    // 2. Cross-realm ownership check
    if let Err(resp) = require_realm_membership(&identity, &realm_id, "user attribute access") {
        return resp.into_response();
    }

    // 3. Parse user ID
    let user_uuid = match Uuid::parse_str(&user_id) {
        Ok(uuid) => uuid,
        Err(_) => {
            return json_error(StatusCode::BAD_REQUEST, ErrorCode::InvalidUserIdFormat);
        }
    };

    tracing::debug!(
        realm_id = %realm_id,
        user_id = %user_uuid,
        "User attributes requested via ext API"
    );

    // 4. Domain service (target guards live there)
    match state
        .user_attribute_service
        .read_user_attributes(&realm_id, user_uuid, AttributeSurface::Ext)
        .await
    {
        Ok(entries) => Json(attributes_to_dto(entries)).into_response(),
        Err(e) => ApiError::from(e).into_response(),
    }
}

/// Merge-write a user's attributes (ext face)
#[utoipa::path(
    put,
    path = "/api/ext/realms/{realmId}/users/{userId}/attributes",
    tag = "ext",
    operation_id = "set_user_attributes_ext",
    params(
        ("realmId" = String, Path, description = "Realm ID"),
        ("userId" = String, Path, description = "User ID")
    ),
    request_body = SetUserAttributesExtRequest,
    responses(
        (status = 200, description = "Post-write state (same shape as the GET)", body = UserAttributesExtDto),
        (status = 400, description = "Undeclared attribute, validation failure, or invalid user ID", body = ErrorResponse),
        (status = 401, description = "Unauthorized - Invalid or missing API Key", body = ErrorResponse),
        (status = 403, description = "Forbidden - Cross-realm access or permission denied", body = ErrorResponse),
        (status = 404, description = "User not found", body = ErrorResponse),
        (status = 409, description = "Target user is deleted", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    ),
    security(("api_key" = []))
)]
pub async fn set_user_attributes_ext(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Path((realm_id, user_id)): Path<(String, String)>,
    Json(payload): Json<SetUserAttributesExtRequest>,
) -> Response {
    // 1. Authorization: requires users.manage in the target realm
    if let Err(resp) =
        require_principal_permission(&state, &identity, &realm_id, "users", "manage").await
    {
        return resp.into_response();
    }

    // 2. Cross-realm ownership check
    if let Err(resp) = require_realm_membership(&identity, &realm_id, "user attribute write") {
        return resp.into_response();
    }

    // 3. Parse user ID
    let user_uuid = match Uuid::parse_str(&user_id) {
        Ok(uuid) => uuid,
        Err(_) => {
            return json_error(StatusCode::BAD_REQUEST, ErrorCode::InvalidUserIdFormat);
        }
    };

    // 4. Build the merge-write ops (BTreeMap keeps a stable key order)
    let writes: Vec<(String, Option<Vec<String>>)> = match payload
        .attributes
        .into_iter()
        .map(|(name, value)| value.into_write(&name).map(|op| (name, op)))
        .collect::<Result<_, _>>()
    {
        Ok(writes) => writes,
        Err(e) => return ApiError::from(e).into_response(),
    };

    // 5. Domain service (single validation gate + audit, names only)
    let audit =
        ext_attribute_audit_context(&state, &identity, ip, user_agent_from_headers(&headers)).await;
    match state
        .user_attribute_service
        .set_user_attributes(&realm_id, user_uuid, AttributeSurface::Ext, writes, &audit)
        .await
    {
        Ok(entries) => Json(attributes_to_dto(entries)).into_response(),
        Err(e) => ApiError::from(e).into_response(),
    }
}
