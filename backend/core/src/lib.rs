// Lint ratchet (2026-12 cleanup): both lints are fixed to zero in this
// crate's non-test code; test code is exempt because clippy has no
// allow-in-tests switch for them. CI's -D warnings now blocks regressions.
#![cfg_attr(
    not(test),
    warn(clippy::indexing_slicing, clippy::arithmetic_side_effects)
)]
// Inline #[cfg(test)] modules legitimately println! diagnostics.
#![cfg_attr(test, allow(clippy::print_stdout, clippy::print_stderr))]

// Core modules
pub mod admin; // Only admin::user module remains, admin::api moved to api crate
pub mod config;
#[cfg(test)]
mod tests;
pub mod third;

// Hexagonal architecture modules
pub mod application;
pub use herald_domain as domain;
pub use herald_entity as entity;
pub use herald_infra as infrastructure;

// Re-export commonly used types
pub use config::PermissionConfig;
pub use infrastructure::billing::{
    IronPressInvoicePdfGenerator, PostgresBillingRepository, PostgresInvoiceRepository,
};
pub use infrastructure::creem::CreemClient;
pub use infrastructure::oauth::ReqwestHttpClient;
pub use infrastructure::payment_attempt::PostgresPaymentAttemptRepository;
pub use infrastructure::points::PostgresPointsRepository;
pub use infrastructure::purchase::PostgresFulfillmentService;
pub use infrastructure::stripe::StripeClient;
pub use infrastructure::webhook::{IdempotencyResult, WebhookEventRepository};
pub use third::email::{EmailConfigStatus, EmailService, EmailTemplateKind};
