use sea_orm::entity::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, DeriveEntityModel, Serialize, Deserialize)]
#[sea_orm(table_name = "email_templates")]
pub struct Model {
    #[sea_orm(primary_key)]
    pub id: Uuid,
    pub realm_id: Option<String>,
    pub r#type: String,
    pub content: String,
    pub created_at: DateTimeWithTimeZone,
    // Naive on purpose: the column is `timestamp` (0001_core.sql), unlike every other
    // table's timestamptz — DateTimeWithTimeZone here would fail sqlx decoding on the
    // first real consumer.
    pub updated_at: DateTime,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}
