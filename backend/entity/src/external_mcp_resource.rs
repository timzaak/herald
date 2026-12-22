use sea_orm::entity::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use uuid::Uuid;

/// Realm-level whitelist row for a trusted external MCP server resource.
/// The own canonical MCP resource is implicit and never stored here.
/// `generation` mirrors `client_app.mcp_token_generation`: bumped by the
/// atomic disable UPDATE, never by re-enable.
#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Serialize, Deserialize)]
#[sea_orm(table_name = "external_mcp_resource")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: Uuid,
    pub realm_id: String,
    /// Exact-match https resource URI (RFC 8707 audience); immutable after
    /// creation (change = delete + create).
    pub resource_uri: String,
    pub display_name: String,
    /// Maximal scope tokens authorizable for this resource (jsonb string
    /// array; empty = strictest, scope-less authorizations only).
    pub scopes: JsonValue,
    pub enabled: bool,
    /// Bumped on every enabled->false transition; stale vs a token family's
    /// recorded generation = that family can never refresh again.
    pub generation: i64,
    pub created_at: DateTimeWithTimeZone,
    pub updated_at: DateTimeWithTimeZone,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
