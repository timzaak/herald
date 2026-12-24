//! High-level webhook processing with idempotency handling and transaction management.

pub mod service;

pub use service::{WebhookContext, WebhookProcessResult, WebhookService};
