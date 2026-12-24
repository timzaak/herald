// Lint ratchet (2026-12 cleanup): both lints are fixed to zero in this
// crate's non-test code; test code is exempt because clippy has no
// allow-in-tests switch for them. CI's -D warnings now blocks regressions.
#![cfg_attr(
    not(test),
    warn(clippy::indexing_slicing, clippy::arithmetic_side_effects)
)]
// Infrastructure layer - external adapters implementation
// Inline #[cfg(test)] modules legitimately println! diagnostics.
#![cfg_attr(test, allow(clippy::print_stdout, clippy::print_stderr))]

pub mod audit;
pub mod authentication;
pub mod authorization;
pub mod billing;
pub mod billing_statistics;
pub mod cache;
pub mod client;
pub mod client_api_keys;
pub mod creem;
pub mod custom_domain;
pub mod dashboard;
pub mod ldap;
pub mod legal;
pub mod mcp_resources;
pub mod oauth;
pub mod oidc_signing_key;
pub mod organization;
pub mod payment_attempt;
pub mod points;
pub mod purchase;
pub mod realm;
pub mod realm_config;
pub mod redis;
pub mod secret_sealing;
pub mod stripe;
pub mod totp_key_management;
pub mod user;
pub mod user_attributes;
pub mod user_passkey;
pub mod user_totp;
pub mod webhook_outbound;
pub mod wechatpay;

pub mod webhook;

// Re-export commonly used types
pub use audit::PostgresAuditEventRepository;
pub use custom_domain::PostgresCustomDomainMappingRepository;
pub use dashboard::PostgresDashboardRepository;
pub use mcp_resources::PostgresExternalMcpResourceRepository;
pub use realm_config::PostgresRealmConfigRepository;
pub use user::{
    PostgresAdminUserRepository, PostgresRolePolicyRepository, PostgresUserRepository,
    PostgresUserRoleRepository, PostgresVerificationRepository,
};
