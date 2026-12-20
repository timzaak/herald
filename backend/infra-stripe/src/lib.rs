// Lint ratchet (2026-12 cleanup): both lints are fixed to zero in this
// crate's non-test code; test code is exempt because clippy has no
// allow-in-tests switch for them. CI's -D warnings now blocks regressions.
#![cfg_attr(
    not(test),
    warn(clippy::indexing_slicing, clippy::arithmetic_side_effects)
)]

mod client;
mod models;

pub use client::StripeClient;
pub use models::{
    CancelSubscriptionRequest, CancelSubscriptionResponse, CheckoutSession, CreateCheckoutRequest,
    CreatePaymentIntentRequest, ListEventsParams, PaymentIntent, StripeEvent, StripeEventList,
    StripeWebhookEvent,
};
