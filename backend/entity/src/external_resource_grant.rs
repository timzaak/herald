use sea_orm::entity::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use uuid::Uuid;

/// Per-user consent memory with resource+scope dimensions for external
/// resource and CIMD own-resource flows. `client_id` is the CIMD https
/// identity or a registered ClientApp client_id — deliberately no FK to
/// `client_app` because CIMD clients have no local row. `granted_scopes`
/// grows monotonically (old UNION new); a repeat authorization is silent
/// only when its requested set is a subset.
#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Serialize, Deserialize)]
#[sea_orm(table_name = "external_resource_grant")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: Uuid,
    pub realm_id: String,
    pub user_id: Uuid,
    pub client_id: String,
    pub resource_uri: String,
    pub granted_scopes: JsonValue,
    pub granted_at: DateTimeWithTimeZone,
    pub updated_at: DateTimeWithTimeZone,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    #[sea_orm(
        belongs_to = "super::account::Entity",
        from = "Column::UserId",
        to = "super::account::Column::Id",
        on_delete = "Cascade"
    )]
    Account,
}

impl Related<super::account::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::Account.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}
