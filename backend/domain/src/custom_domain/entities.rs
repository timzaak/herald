use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

/// Read shape of a `custom_domain_mapping` row. `enabled` is the sole request-time effectiveness
/// signal (design §5.1); `cname_verified`/`tls_ready`/`status_checked_at` are surface-only for the
/// admin config page, NOT part of host→realm resolution.
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema, PartialEq, Eq)]
pub struct MappingRow {
    pub id: Uuid,
    #[serde(rename = "realmId")]
    pub realm_id: String,
    pub hostname: String,
    pub enabled: bool,
    #[serde(rename = "cnameVerified")]
    pub cname_verified: bool,
    #[serde(rename = "tlsReady")]
    pub tls_ready: bool,
    #[serde(rename = "statusCheckedAt")]
    pub status_checked_at: Option<chrono::DateTime<chrono::Utc>>,
    #[serde(rename = "createdAt")]
    pub created_at: chrono::DateTime<chrono::Utc>,
    #[serde(rename = "updatedAt")]
    pub updated_at: chrono::DateTime<chrono::Utc>,
}
