// Lint ratchet: fixed to zero in non-test code; test exempt (no allow-in-tests switch).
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
