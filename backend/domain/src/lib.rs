// Lint ratchet: fixed to zero in non-test code (test exempt: no clippy allow-in-tests); CI -D warnings blocks regressions.
#![cfg_attr(
    not(test),
    warn(clippy::indexing_slicing, clippy::arithmetic_side_effects)
)]

// Domain layer: zero external dependencies (no sea_orm, no redis, no http clients)

pub mod audit;
pub mod authentication;
pub mod authorization;
pub mod billing;
pub mod billing_statistics;
pub mod client;
pub mod client_api_keys;
pub mod client_app;
pub mod common;
pub mod custom_domain;
pub mod dashboard;
pub mod enterprise_identity;
pub mod ldap;
pub mod legal;
pub mod oauth;
pub mod organization;
pub mod payment_attempt;
pub mod points;
pub mod purchase;
pub mod rbac_init;
pub mod realm;
pub mod realm_config;
pub mod security_constants;
pub mod telemetry;
pub mod totp_key_management;
pub mod user;
pub mod user_attributes;
pub mod user_passkey;
pub mod user_totp;
pub mod webhook_outbound;

pub use audit::{
    ActorType, AuditAction, AuditCategory, AuditContext, AuditEvent, AuditEventFilters,
    AuditEventRepository, AuditResult, AuditTargetType, NewAuditEvent, PaginatedAuditEvents,
};
pub use authentication::Identity;
pub use custom_domain::{CustomDomainMappingRepository, MappingRow};
pub use totp_key_management::{RealmTotpKeyRepository, RealmTotpKeyService};
pub mod identity_center;
