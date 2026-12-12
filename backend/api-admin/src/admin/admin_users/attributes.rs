// Admin user-attribute value face (user-attributes, US-UA-002):
// GET/PUT '/api/users/{userId}/attributes'. Reads need users.view, writes
// users.manage; the target-user guards (realm boundary + Deleted state)
// live in the domain service. The DTO shapes here are the wire contract
// mirrored by the ext face (api-ext/src/user.rs) and the self face (api's
// user/profile_attributes.rs) — all three pinned by scenario tests.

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
use herald_core::domain::user_attributes::AttributeSurface;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

/// One declared attribute with the target user's values, embedding every
/// rendering field the caller needs (no second definitions round-trip —
/// and no dependency on the settings.view-gated definition list).
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UserAttributeEntryDto {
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
pub struct UserAttributesDto {
    pub attributes: Vec<UserAttributeEntryDto>,
}

/// Wire union of one value in a merge write: a plain string (single
/// value), an array of strings (multi value), or null (clear). An empty
/// array clears too — same semantics as null.
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
#[serde(untagged)]
pub enum AttributeValueWire {
    Single(String),
    Multiple(Vec<String>),
    Clear,
    /// Type-mismatched JSON (number/bool/object), matching last. Without
    /// this variant serde's untagged failure would surface as axum's 422
    /// plain-text rejection, breaking the documented standard error
    /// envelope; routing it here rejects with the standard 400 instead.
    Unsupported(serde_json::Value),
}

impl AttributeValueWire {
    /// Normalize to the domain write op: Some(values) = set, None = clear.
    pub fn into_write(
        self,
        name: &str,
    ) -> Result<Option<Vec<String>>, herald_core::domain::user_attributes::UserAttributeError> {
        match self {
            AttributeValueWire::Single(value) => Ok(Some(vec![value])),
            AttributeValueWire::Multiple(values) => Ok(Some(values)),
            AttributeValueWire::Clear => Ok(None),
            AttributeValueWire::Unsupported(_) => Err(
                herald_core::domain::user_attributes::UserAttributeError::InvalidValueType {
                    attribute: name.to_string(),
                },
            ),
        }
    }
}

#[derive(Debug, Deserialize, ToSchema, validator::Validate)]
#[serde(rename_all = "camelCase")]
pub struct SetUserAttributesRequest {
    /// Merge semantics: each provided key replaces that attribute's values
    /// (null / empty array clears), omitted keys stay untouched,
    /// all-or-nothing on the server.
    pub attributes: std::collections::BTreeMap<String, AttributeValueWire>,
}

/// Read a user's attributes (admin face)
///
/// Returns every declared attribute of the realm with the target user's
/// values — including attributes marked not third-party-visible (this is
/// a permission-granted face, DEC-user-attributes-006).
#[utoipa::path(
    get,
    path = "/api/users/{userId}/attributes",
    tag = "users",
    operation_id = "get_user_attributes",
    params(
        ("userId" = Uuid, Path, description = "User ID"),
    ),
    responses(
        (status = 200, description = "Every declared attribute with the user's values", body = UserAttributesDto),
        (status = 401, description = "Unauthorized", body = herald_api_base::application::http::server::api_entities::ErrorResponse),
        (status = 403, description = "Missing users.view", body = herald_api_base::application::http::server::api_entities::ErrorResponse),
        (status = 404, description = "User not found (unknown or cross-realm are indistinguishable)", body = herald_api_base::application::http::server::api_entities::ErrorResponse),
        (status = 500, description = "Internal server error", body = herald_api_base::application::http::server::api_entities::ErrorResponse)
    )
)]
pub async fn get_user_attributes(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path(user_id): Path<Uuid>,
) -> Result<ApiResult<UserAttributesDto>, ApiError> {
    let admin = AdminIdentity::require(identity, "user attributes")?;
    let realm_id = admin.realm_id().to_string();
    admin.require_permission(&state, "users", "view").await?;

    let entries = state
        .user_attribute_service
        .read_user_attributes(&realm_id, user_id, AttributeSurface::Admin)
        .await
        .map_err(ApiError::from)?;

    Ok(ApiResult::ok(to_dto(entries)))
}

/// Merge-write a user's attributes (admin face)
///
/// Each provided key replaces that attribute's values (null / [] clears,
/// required attributes refuse to clear), omitted keys stay untouched, and
/// the whole call is all-or-nothing. Writing an undeclared attribute is a
/// 400 whose message names the attribute.
#[utoipa::path(
    put,
    path = "/api/users/{userId}/attributes",
    tag = "users",
    operation_id = "set_user_attributes",
    params(
        ("userId" = Uuid, Path, description = "User ID"),
    ),
    request_body = SetUserAttributesRequest,
    responses(
        (status = 200, description = "Post-write state (same shape as the GET)", body = UserAttributesDto),
        (status = 400, description = "Undeclared attribute or validation failure", body = herald_api_base::application::http::server::api_entities::ErrorResponse),
        (status = 401, description = "Unauthorized", body = herald_api_base::application::http::server::api_entities::ErrorResponse),
        (status = 403, description = "Missing users.manage", body = herald_api_base::application::http::server::api_entities::ErrorResponse),
        (status = 404, description = "User not found (unknown or cross-realm are indistinguishable)", body = herald_api_base::application::http::server::api_entities::ErrorResponse),
        (status = 409, description = "Target user is deleted", body = herald_api_base::application::http::server::api_entities::ErrorResponse),
        (status = 500, description = "Internal server error", body = herald_api_base::application::http::server::api_entities::ErrorResponse)
    )
)]
pub async fn set_user_attributes(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Path(user_id): Path<Uuid>,
    Valid(Json(payload)): Valid<Json<SetUserAttributesRequest>>,
) -> Result<ApiResult<UserAttributesDto>, ApiError> {
    let admin = AdminIdentity::require(identity.clone(), "user attributes")?;
    let realm_id = admin.realm_id().to_string();
    admin.require_permission(&state, "users", "manage").await?;

    let writes: Vec<(String, Option<Vec<String>>)> = payload
        .attributes
        .into_iter()
        .map(|(name, value)| value.into_write(&name).map(|op| (name, op)))
        .collect::<Result<_, _>>()
        .map_err(ApiError::from)?;
    let audit = AuditContext::admin(&identity, ip, user_agent_from_headers(&headers));
    let entries = state
        .user_attribute_service
        .set_user_attributes(&realm_id, user_id, AttributeSurface::Admin, writes, &audit)
        .await
        .map_err(ApiError::from)?;

    Ok(ApiResult::ok(to_dto(entries)))
}

pub(crate) fn to_dto(
    entries: Vec<herald_core::domain::user_attributes::UserAttributeEntry>,
) -> UserAttributesDto {
    UserAttributesDto {
        attributes: entries
            .into_iter()
            .map(|entry| UserAttributeEntryDto {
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
