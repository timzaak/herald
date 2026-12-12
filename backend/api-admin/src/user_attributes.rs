// User-attribute definition management face (user-attributes, US-UA-001):
// '/api/user-attributes' — list/create/update/delete of realm-level
// attribute declarations. Settings-face permissions (settings.view /
// settings.manage), single-file router + DTO (webhooks.rs precedent).
// The value surfaces live in admin_users/attributes.rs (admin),
// api-ext/src/user.rs (ext) and api's user/profile_attributes.rs (self);
// all of them share the domain service and the ApiError::from
// UserAttributeError mapping in api-base.

use axum::{
    Json,
    extract::{Extension, Path, State},
    http::HeaderMap,
};
use axum_valid::Valid;
use herald_api_base::application::http::auth::util::{ClientIp, user_agent_from_headers};
use herald_api_base::application::http::common::auth_utils::AdminIdentity;
use herald_api_base::application::http::server::api_entities::{ApiError, ApiResult};
use herald_api_base::application::http::state::AppState;
use herald_core::domain::audit::AuditContext;
use herald_core::domain::authentication::Identity;
use herald_core::domain::user_attributes::{
    AttributeValueType, DefinitionInput, DefinitionPatch, UserAttributeDefinition,
};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UserAttributeDefinitionDto {
    /// Identity of already-stored values; immutable after creation.
    pub name: String,
    pub display_name: String,
    /// "string" | "integer" | "decimal"
    pub value_type: String,
    /// Required means writes must not leave this attribute empty.
    pub required: bool,
    /// Declared per-value length cap; null = server default.
    pub max_length: Option<i32>,
    /// Declared enum options; null = not an enum.
    pub enum_options: Option<Vec<String>>,
    /// Declared regex (RE2, fully anchored server-side); null = none.
    pub regex: Option<String>,
    pub multi_value: bool,
    pub self_editable: bool,
    /// Only gates the OIDC passive-exposure face; permission-granted
    /// surfaces return every declared attribute regardless of this flag.
    pub third_party_visible: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UserAttributeDefinitionsDto {
    /// All valid definitions of the realm, stable creation order.
    pub definitions: Vec<UserAttributeDefinitionDto>,
}

#[derive(Debug, Deserialize, ToSchema, validator::Validate)]
#[serde(rename_all = "camelCase")]
pub struct CreateUserAttributeDefinitionRequest {
    /// 1-64 chars from letters, digits, '.', '_', '-'; must not collide
    /// with built-in fields or standard claims. Every rule (shape, reserved
    /// names, definition validity) is judged in the handler via the domain
    /// engine so the contract's specific 400 codes come back — a DTO-level
    /// validator would answer a generic 422 first (webhooks.rs precedent).
    pub name: String,
    pub display_name: String,
    /// "string" | "integer" | "decimal"
    pub value_type: String,
    #[serde(default)]
    pub required: bool,
    /// Optional per-value length cap (1-1024); omitted = server default.
    pub max_length: Option<i32>,
    /// Optional enum options; each non-empty, unique.
    pub enum_options: Option<Vec<String>>,
    /// Optional RE2 pattern, fully anchored at match time.
    pub regex: Option<String>,
    #[serde(default)]
    pub multi_value: bool,
    #[serde(default)]
    pub self_editable: bool,
    #[serde(default)]
    pub third_party_visible: bool,
}

/// The name is immutable and comes from the path — the body cannot change
/// it (renaming = delete + re-declare; values are not migrated).
#[derive(Debug, Deserialize, ToSchema, validator::Validate)]
#[serde(rename_all = "camelCase")]
pub struct UpdateUserAttributeDefinitionRequest {
    /// All definition rules are judged in the handler (domain engine) for
    /// the contract's specific 400 codes.
    pub display_name: String,
    pub value_type: String,
    #[serde(default)]
    pub required: bool,
    pub max_length: Option<i32>,
    pub enum_options: Option<Vec<String>>,
    pub regex: Option<String>,
    #[serde(default)]
    pub multi_value: bool,
    #[serde(default)]
    pub self_editable: bool,
    #[serde(default)]
    pub third_party_visible: bool,
}

fn to_dto(definition: &UserAttributeDefinition) -> UserAttributeDefinitionDto {
    UserAttributeDefinitionDto {
        name: definition.name.clone(),
        display_name: definition.display_name.clone(),
        value_type: definition.value_type.as_str().to_string(),
        required: definition.required,
        max_length: definition.max_length,
        enum_options: definition.enum_options.clone(),
        regex: definition.regex.clone(),
        multi_value: definition.multi_value,
        self_editable: definition.self_editable,
        third_party_visible: definition.third_party_visible,
        created_at: definition.created_at.to_rfc3339(),
        updated_at: definition.updated_at.to_rfc3339(),
    }
}

fn parse_value_type(raw: &str) -> Result<AttributeValueType, ApiError> {
    AttributeValueType::try_from_str(raw).ok_or_else(|| {
        ApiError::with_error_code_details(
            axum::http::StatusCode::BAD_REQUEST,
            "invalid_attribute_definition",
            "valueType must be one of string, integer, decimal",
            None,
        )
    })
}

/// List the realm's attribute definitions
#[utoipa::path(
    get,
    path = "/api/user-attributes",
    tag = "user-attributes",
    operation_id = "list_user_attribute_definitions",
    responses(
        (status = 200, description = "Definitions in stable creation order", body = UserAttributeDefinitionsDto),
        (status = 401, description = "Unauthorized", body = herald_api_base::application::http::server::api_entities::ErrorResponse),
        (status = 403, description = "Missing settings.view", body = herald_api_base::application::http::server::api_entities::ErrorResponse),
        (status = 500, description = "Internal server error", body = herald_api_base::application::http::server::api_entities::ErrorResponse)
    )
)]
pub async fn list_user_attribute_definitions(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<ApiResult<UserAttributeDefinitionsDto>, ApiError> {
    let admin = AdminIdentity::require(identity, "user attribute definitions")?;
    let realm_id = admin.realm_id().to_string();
    admin.require_permission(&state, "settings", "view").await?;

    let definitions = state
        .user_attribute_service
        .list_definitions(&realm_id)
        .await
        .map_err(ApiError::from)?;

    Ok(ApiResult::ok(UserAttributeDefinitionsDto {
        definitions: definitions.iter().map(to_dto).collect(),
    }))
}

/// Create an attribute definition
///
/// Name shape, reserved names, definition validity, same-name collisions
/// and stored-value conflicts (hidden values of a deleted same-name
/// definition included) are all checked; a rejected save changes nothing.
#[utoipa::path(
    post,
    path = "/api/user-attributes",
    tag = "user-attributes",
    operation_id = "create_user_attribute_definition",
    request_body = CreateUserAttributeDefinitionRequest,
    responses(
        (status = 201, description = "Definition created", body = UserAttributeDefinitionDto),
        (status = 400, description = "Invalid name / reserved name / invalid definition", body = herald_api_base::application::http::server::api_entities::ErrorResponse),
        (status = 401, description = "Unauthorized", body = herald_api_base::application::http::server::api_entities::ErrorResponse),
        (status = 403, description = "Missing settings.manage", body = herald_api_base::application::http::server::api_entities::ErrorResponse),
        (status = 409, description = "Same name exists, or stored values conflict with the new rules", body = herald_api_base::application::http::server::api_entities::ErrorResponse),
        (status = 500, description = "Internal server error", body = herald_api_base::application::http::server::api_entities::ErrorResponse)
    )
)]
pub async fn create_user_attribute_definition(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Valid(Json(payload)): Valid<Json<CreateUserAttributeDefinitionRequest>>,
) -> Result<ApiResult<UserAttributeDefinitionDto>, ApiError> {
    let admin = AdminIdentity::require(identity.clone(), "user attribute definitions")?;
    let realm_id = admin.realm_id().to_string();
    admin
        .require_permission(&state, "settings", "manage")
        .await?;

    let value_type = parse_value_type(&payload.value_type)?;
    let input = DefinitionInput {
        name: payload.name,
        patch: DefinitionPatch {
            display_name: payload.display_name,
            value_type,
            required: payload.required,
            max_length: payload.max_length,
            enum_options: payload.enum_options,
            regex: payload.regex,
            multi_value: payload.multi_value,
            self_editable: payload.self_editable,
            third_party_visible: payload.third_party_visible,
        },
    };
    let audit = AuditContext::admin(&identity, ip, user_agent_from_headers(&headers));
    let definition = state
        .user_attribute_service
        .save_definition(&realm_id, input, &audit)
        .await
        .map_err(ApiError::from)?;

    Ok(ApiResult::created(to_dto(&definition)))
}

/// Update an attribute definition
///
/// The name is immutable (path identity); narrowing rules that conflict
/// with stored values is rejected with per-user samples.
#[utoipa::path(
    put,
    path = "/api/user-attributes/{attributeName}",
    tag = "user-attributes",
    operation_id = "update_user_attribute_definition",
    params(
        ("attributeName" = String, Path, description = "Attribute name (immutable identity)"),
    ),
    request_body = UpdateUserAttributeDefinitionRequest,
    responses(
        (status = 200, description = "Definition updated", body = UserAttributeDefinitionDto),
        (status = 400, description = "Invalid definition", body = herald_api_base::application::http::server::api_entities::ErrorResponse),
        (status = 401, description = "Unauthorized", body = herald_api_base::application::http::server::api_entities::ErrorResponse),
        (status = 403, description = "Missing settings.manage", body = herald_api_base::application::http::server::api_entities::ErrorResponse),
        (status = 404, description = "Unknown attribute name", body = herald_api_base::application::http::server::api_entities::ErrorResponse),
        (status = 409, description = "Stored values conflict with the new rules", body = herald_api_base::application::http::server::api_entities::ErrorResponse),
        (status = 500, description = "Internal server error", body = herald_api_base::application::http::server::api_entities::ErrorResponse)
    )
)]
pub async fn update_user_attribute_definition(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Path(attribute_name): Path<String>,
    Valid(Json(payload)): Valid<Json<UpdateUserAttributeDefinitionRequest>>,
) -> Result<ApiResult<UserAttributeDefinitionDto>, ApiError> {
    let admin = AdminIdentity::require(identity.clone(), "user attribute definitions")?;
    let realm_id = admin.realm_id().to_string();
    admin
        .require_permission(&state, "settings", "manage")
        .await?;

    let value_type = parse_value_type(&payload.value_type)?;
    let patch = DefinitionPatch {
        display_name: payload.display_name,
        value_type,
        required: payload.required,
        max_length: payload.max_length,
        enum_options: payload.enum_options,
        regex: payload.regex,
        multi_value: payload.multi_value,
        self_editable: payload.self_editable,
        third_party_visible: payload.third_party_visible,
    };
    let audit = AuditContext::admin(&identity, ip, user_agent_from_headers(&headers));
    let definition = state
        .user_attribute_service
        .update_definition(&realm_id, &attribute_name, patch, &audit)
        .await
        .map_err(ApiError::from)?;

    Ok(ApiResult::ok(to_dto(&definition)))
}

/// Delete an attribute definition
///
/// Stored user values are NOT deleted — they stay hidden until the same
/// name is re-declared (DEC-user-attributes-005). Values are only cleared
/// by account anonymization or physical user deletion.
#[utoipa::path(
    delete,
    path = "/api/user-attributes/{attributeName}",
    tag = "user-attributes",
    operation_id = "delete_user_attribute_definition",
    params(
        ("attributeName" = String, Path, description = "Attribute name"),
    ),
    responses(
        (status = 204, description = "Definition deleted; stored values kept (hidden)"),
        (status = 401, description = "Unauthorized", body = herald_api_base::application::http::server::api_entities::ErrorResponse),
        (status = 403, description = "Missing settings.manage", body = herald_api_base::application::http::server::api_entities::ErrorResponse),
        (status = 404, description = "Unknown attribute name", body = herald_api_base::application::http::server::api_entities::ErrorResponse),
        (status = 500, description = "Internal server error", body = herald_api_base::application::http::server::api_entities::ErrorResponse)
    )
)]
pub async fn delete_user_attribute_definition(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Path(attribute_name): Path<String>,
) -> Result<ApiResult<()>, ApiError> {
    let admin = AdminIdentity::require(identity.clone(), "user attribute definitions")?;
    let realm_id = admin.realm_id().to_string();
    admin
        .require_permission(&state, "settings", "manage")
        .await?;

    let audit = AuditContext::admin(&identity, ip, user_agent_from_headers(&headers));
    state
        .user_attribute_service
        .delete_definition(&realm_id, &attribute_name, &audit)
        .await
        .map_err(ApiError::from)?;

    Ok(ApiResult::no_content())
}

pub fn router() -> axum::Router<AppState> {
    axum::Router::new()
        .route(
            "/",
            axum::routing::get(list_user_attribute_definitions)
                .post(create_user_attribute_definition),
        )
        .route(
            "/{attributeName}",
            axum::routing::put(update_user_attribute_definition)
                .delete(delete_user_attribute_definition),
        )
}
