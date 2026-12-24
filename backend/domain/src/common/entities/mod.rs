pub mod app_errors;
pub mod provider_url;

pub use app_errors::CoreError;

use chrono::{DateTime, Utc};
use uuid::Uuid;

pub trait Entity {
    fn id(&self) -> Uuid;
    fn created_at(&self) -> DateTime<Utc>;
    fn updated_at(&self) -> DateTime<Utc>;
}

/// UUID v7 — time-ordered, better for database indexing
pub fn generate_uuid_v7() -> Uuid {
    Uuid::now_v7()
}

pub fn now_utc() -> DateTime<Utc> {
    Utc::now()
}
