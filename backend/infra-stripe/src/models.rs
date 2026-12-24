use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CheckoutSession {
    pub id: String,
    pub url: String,
    pub customer: Option<String>,
    pub status: Option<String>,
    pub payment_intent: Option<String>,
    pub subscription: Option<String>,
    pub metadata: serde_json::Value,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CreateCheckoutRequest {
    #[serde(rename = "mappingId")]
    pub mapping_id: Uuid,
    #[serde(rename = "userId")]
    pub user_id: Option<Uuid>,
    #[serde(rename = "customerEmail", skip_serializing_if = "Option::is_none")]
    pub customer_email: Option<String>,
    #[serde(rename = "successUrl")]
    pub success_url: String,
    #[serde(rename = "cancelUrl")]
    pub cancel_url: String,
    #[serde(rename = "billingPeriod")]
    pub billing_period: String,
    #[serde(rename = "trialDays")]
    pub trial_days: Option<u32>,
    #[serde(rename = "priceAmount")]
    pub price_amount: i64,
    #[serde(rename = "currency")]
    pub currency: String,
    #[serde(rename = "planName")]
    pub plan_name: String,
    /// Some(non-empty) -> reference the existing Price (`line_items[0][price]`);
    /// None -> ad-hoc Price fallback via `line_items[0][price_data]`.
    #[serde(rename = "priceId", skip_serializing_if = "Option::is_none")]
    pub price_id: Option<String>,
    #[serde(rename = "realmId")]
    pub realm_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub webhook_url: Option<String>,
    /// Extra metadata merged into the checkout session metadata.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<std::collections::HashMap<String, String>>,
    /// "subscription" (default) or "payment" (one-time).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// App locale tag mapped by the client to Stripe's `locale` checkout
    /// parameter; unrecognized values are dropped (Stripe auto-detects).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CreatePaymentIntentRequest {
    /// Smallest currency unit (e.g. cents).
    pub amount: i64,
    /// ISO 4217 currency code.
    pub currency: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receipt_email: Option<String>,
    pub metadata: std::collections::HashMap<String, String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PaymentIntent {
    pub id: String,
    pub client_secret: String,
    pub amount: i64,
    pub currency: String,
    pub status: Option<String>,
    #[serde(default)]
    pub metadata: serde_json::Value,
}

/// `cancel_at_period_end = false` issues `DELETE /v1/subscriptions/{id}` (immediate);
/// `true` issues `POST /v1/subscriptions/{id}` with `cancel_at_period_end=true` (scheduled).
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CancelSubscriptionRequest {
    pub subscription_id: String,
    /// When true, the subscription stays active until period end then cancels.
    pub cancel_at_period_end: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CancelSubscriptionResponse {
    pub id: String,
    pub status: Option<String>,
    pub cancel_at_period_end: Option<bool>,
    pub canceled_at: Option<i64>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct StripeWebhookEvent {
    pub id: String,
    pub object: serde_json::Value,
    /// e.g. "checkout.session.completed".
    #[serde(rename = "type")]
    pub event_type: String,
    #[serde(rename = "api_version")]
    pub api_version: Option<String>,
    pub created: i64,
    /// Request ID (for idempotency).
    pub request: Option<serde_json::Value>,
}

/// Parameters for `GET /v1/events`.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ListEventsParams {
    /// Unix timestamp — only events created at or after this time.
    pub created_gte: i64,
    /// Unix timestamp — only events created at or before this time.
    pub created_lte: i64,
    pub event_types: Vec<String>,
    /// Per page, max 100.
    pub limit: i64,
    /// Pagination cursor — event ID to start after.
    pub starting_after: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct StripeEvent {
    pub id: String,
    #[serde(rename = "type")]
    pub event_type: String,
    /// Unix timestamp.
    pub created: i64,
    pub data: serde_json::Value,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct StripeEventList {
    pub data: Vec<StripeEvent>,
    /// More events available beyond this page.
    pub has_more: bool,
}
