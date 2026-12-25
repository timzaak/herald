// Lint ratchet: fixed to zero in non-test code; tests exempt (no allow-in-tests switch); CI -D warnings blocks regressions.
#![cfg_attr(
    not(test),
    warn(clippy::indexing_slicing, clippy::arithmetic_side_effects)
)]
// Inline #[cfg(test)] modules legitimately println! diagnostics.
#![cfg_attr(test, allow(clippy::print_stdout, clippy::print_stderr))]

pub mod admin;
pub mod config;
#[cfg(test)]
mod tests;
pub mod third;

pub mod application;
pub use herald_domain as domain;
pub use herald_entity as entity;
pub use herald_infra as infrastructure;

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
pub use third::email::{
    AdminPhoneChangeKind, DEFAULT_EMAIL_LOCALE, EmailConfigStatus, EmailService,
    EmailTemplateContent, EmailTemplateKind, EmailTemplateSource, ZH_CN_EMAIL_LOCALE,
    default_email_template, render_admin_phone_changed_notice, resolve_email_locale,
    validate_template_variables,
};
pub use third::sms::{
    ResolvedSmsRoute, SMS_CHANNEL_SECRET_PREFIX, SMS_ROUTING_CONFIG_KEY, SmsChannelStored,
    SmsConfigStatus, SmsDispatchResult, SmsError, SmsLocalePreference, SmsRegionRouteStored,
    SmsRoutingConfigStored, SmsService, resolve_channel_template, sms_channel_secret_key,
};
