// Self-service user-attribute face (user-attributes, US-UA-005):
// GET/PUT '/api/user/profile/attributes'. Read requires ProfileRead; the
// write requires the dedicated ProfileWriteAttributes scope (granted to
// first-party and CustomUserUi sessions, never to consent-restricted
// ones). The server filters to selfEditable attributes — a
// not-self-editable name is indistinguishable from an unknown one, so
// custom user UIs cannot probe definition existence. DTO shapes mirror the
// admin value face (pinned by scenario tests).

use std::collections::BTreeMap;

use axum::{
    Json,
    extract::{Extension, State},
};
use axum_valid::Valid;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::application::http::common::auth_utils::require_token_scope;
use crate::application::http::server::api_entities::{ApiError, ApiResult};
use crate::application::http::state::AppState;
use herald_core::domain::audit::AuditContext;
use herald_core::domain::authentication::{CredentialScope, Identity, TokenCredentialContext};
use herald_core::domain::user_attributes::{
    AttributeSurface, UserAttributeEntry, UserAttributeError,
};

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UserAttributeEntrySelfDto {
    pub name: String,
    pub display_name: String,
    /// "string" | "integer" | "decimal"
    pub value_type: String,
    pub required: bool,
    /// Declared per-value length cap; null = server default.
    pub max_length: Option<i32>,
    /// Declared enum options; null = not an enum.
    pub enum_options: Option<Vec<String>>,
    /// Declared regex (server-side only, never mirrored client-side);
    /// null = none.
    pub regex: Option<String>,
    pub multi_value: bool,
    /// Always true on this face — the server already filtered.
    pub self_editable: bool,
    /// Metadata only; the self face ignores it.
    pub third_party_visible: bool,
    /// The user's current values; empty array = unset.
    pub values: Vec<String>,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UserAttributesSelfDto {
    /// Only self-editable attributes (server-filtered); empty when the
    /// realm declares none — the caller renders nothing.
    pub attributes: Vec<UserAttributeEntrySelfDto>,
}

/// Wire union of one value in a merge write: string (single value), array
/// of strings (multi value), or null (clear). An empty array clears too.
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(untagged)]
pub enum AttributeValueSelfWire {
    Single(String),
    Multiple(Vec<String>),
    Clear,
    /// Type-mismatched JSON (number/bool/object), matching last. Without
    /// this variant serde's untagged failure would surface as axum's 422
    /// plain-text rejection, breaking the documented standard error
    /// envelope; routing it here rejects with the standard 400 instead.
    Unsupported(serde_json::Value),
}

impl AttributeValueSelfWire {
    fn into_write(self, name: &str) -> Result<Option<Vec<String>>, UserAttributeError> {
        match self {
            AttributeValueSelfWire::Single(value) => Ok(Some(vec![value])),
            AttributeValueSelfWire::Multiple(values) => Ok(Some(values)),
            AttributeValueSelfWire::Clear => Ok(None),
            AttributeValueSelfWire::Unsupported(_) => Err(UserAttributeError::InvalidValueType {
                attribute: name.to_string(),
            }),
        }
    }
}

#[derive(Debug, Deserialize, ToSchema, validator::Validate)]
#[serde(rename_all = "camelCase")]
pub struct SetMyAttributesRequest {
    /// Merge semantics: each provided key replaces that attribute's values
    /// (null / empty array clears — required attributes refuse to clear),
    /// omitted keys stay untouched, all-or-nothing on the server.
    pub attributes: BTreeMap<String, AttributeValueSelfWire>,
}

fn to_dto(entries: Vec<UserAttributeEntry>) -> UserAttributesSelfDto {
    UserAttributesSelfDto {
        attributes: entries
            .into_iter()
            .map(|entry| UserAttributeEntrySelfDto {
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

/// Read my self-service attributes
#[utoipa::path(
    get,
    path = "/api/user/profile/attributes",
    tag = "user",
    operation_id = "get_my_attributes",
    responses(
        (status = 200, description = "Self-editable attributes with the caller's values", body = UserAttributesSelfDto),
        (status = 401, description = "Unauthorized", body = crate::application::http::server::api_entities::ErrorResponse),
        (status = 403, description = "Token scope insufficient (MCP credentials are rejected by this face)", body = crate::application::http::server::api_entities::ErrorResponse),
        (status = 500, description = "Internal server error", body = crate::application::http::server::api_entities::ErrorResponse)
    )
)]
pub async fn get_my_attributes(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Extension(context): Extension<TokenCredentialContext>,
) -> Result<ApiResult<UserAttributesSelfDto>, ApiError> {
    require_token_scope(&identity, &context, CredentialScope::ProfileRead)?;

    let user_id = uuid::Uuid::parse_str(&identity.user_id()).map_err(|e| {
        tracing::error!("Invalid user_id format: {}", e);
        ApiError::internal("Invalid user_id format")
    })?;
    let realm_id = identity.realm_id();

    let entries = state
        .user_attribute_service
        .read_user_attributes(&realm_id, user_id, AttributeSurface::SelfFace)
        .await
        .map_err(ApiError::from)?;

    Ok(ApiResult::ok(to_dto(entries)))
}

/// Merge-write my self-service attributes
///
/// Only self-editable attributes are writable; an unknown name and a
/// declared-but-not-self-editable name are indistinguishable in the error
/// body. Same security tier as nickname editing — no reauth.
#[utoipa::path(
    put,
    path = "/api/user/profile/attributes",
    tag = "user",
    operation_id = "set_my_attributes",
    request_body = SetMyAttributesRequest,
    responses(
        (status = 200, description = "Post-write state (same shape as the GET)", body = UserAttributesSelfDto),
        (status = 400, description = "Undeclared (or not self-editable) attribute, or validation failure", body = crate::application::http::server::api_entities::ErrorResponse),
        (status = 401, description = "Unauthorized", body = crate::application::http::server::api_entities::ErrorResponse),
        (status = 403, description = "Missing the profile attribute write scope", body = crate::application::http::server::api_entities::ErrorResponse),
        (status = 500, description = "Internal server error", body = crate::application::http::server::api_entities::ErrorResponse)
    )
)]
pub async fn set_my_attributes(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Extension(context): Extension<TokenCredentialContext>,
    Valid(Json(payload)): Valid<Json<SetMyAttributesRequest>>,
) -> Result<ApiResult<UserAttributesSelfDto>, ApiError> {
    require_token_scope(&identity, &context, CredentialScope::ProfileWriteAttributes)?;

    let user_id = uuid::Uuid::parse_str(&identity.user_id()).map_err(|e| {
        tracing::error!("Invalid user_id format: {}", e);
        ApiError::internal("Invalid user_id format")
    })?;
    let realm_id = identity.realm_id();

    let writes: Vec<(String, Option<Vec<String>>)> = payload
        .attributes
        .into_iter()
        .map(|(name, value)| value.into_write(&name).map(|op| (name, op)))
        .collect::<Result<_, _>>()
        .map_err(ApiError::from)?;
    // The session identity is the actor; the target user is the same
    // person (no ip/user_agent capture on this face — the audit carries
    // the actor identity, values are never recorded).
    let audit = AuditContext::user(&identity, String::new(), None);

    let entries = state
        .user_attribute_service
        .set_user_attributes(
            &realm_id,
            user_id,
            AttributeSurface::SelfFace,
            writes,
            &audit,
        )
        .await
        .map_err(ApiError::from)?;

    Ok(ApiResult::ok(to_dto(entries)))
}
