// serde_json Value indexing (`stripe_response["id"]`) is panic-free (missing key
// -> Null -> absence paths below); clippy cannot see that, hence the file-wide allow.
#![allow(clippy::indexing_slicing)]

use crate::models::{
    CancelSubscriptionRequest, CancelSubscriptionResponse, CheckoutSession, CreateCheckoutRequest,
    CreatePaymentIntentRequest, ListEventsParams, PaymentIntent, StripeEventList,
};
use herald_domain::common::entities::app_errors::CoreError;
use herald_domain::telemetry::external_http::timed_external_http_span;
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use std::time::Duration;

type HmacSha256 = Hmac<Sha256>;

/// Maps an app locale to Stripe's checkout `locale` value; unknown locales yield
/// `None` so the param is omitted and Stripe auto-detects from the browser
/// (Stripe has no `zh-CN` — simplified Chinese is plain `zh`).
fn stripe_checkout_locale(app_locale: Option<&str>) -> Option<&'static str> {
    match app_locale? {
        "en" => Some("en"),
        "zh-CN" | "zh" => Some("zh"),
        _ => None,
    }
}

#[derive(Clone)]
pub struct StripeClient {
    pub(crate) http: reqwest::Client,
    pub(crate) api_key: String,
    pub(crate) base_url: String,
}

impl StripeClient {
    pub fn new(api_key: String, timeout_seconds: u64) -> Result<Self, CoreError> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(timeout_seconds))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| {
                CoreError::InternalServerError(format!("Failed to create HTTP client: {e}"))
            })?;

        Ok(Self {
            http,
            api_key,
            base_url: "https://api.stripe.com".to_string(),
        })
    }

    /// Custom base URL — primarily for tests with mock servers.
    pub fn with_base_url(
        api_key: String,
        base_url: String,
        timeout_seconds: u64,
    ) -> Result<Self, CoreError> {
        let http = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(timeout_seconds))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| {
                CoreError::InternalServerError(format!("Failed to create HTTP client: {e}"))
            })?;

        // Client-side backstop (audit: unvalidated-provider-base-url-credential-transmission):
        // the bearer key must never be sent to a non-HTTPS destination; this guard
        // is not production-gated (the write-time/boot-time guards are).
        herald_domain::common::entities::provider_url::validate_provider_base_url(&base_url)?;

        Ok(Self {
            http,
            api_key,
            base_url,
        })
    }

    /// Reuses an existing `reqwest::Client` so batch jobs over many realms share
    /// one connection pool.
    pub fn with_http_client(
        http: reqwest::Client,
        api_key: String,
        base_url: String,
    ) -> Result<Self, CoreError> {
        herald_domain::common::entities::provider_url::validate_provider_base_url(&base_url)?;
        Ok(Self {
            http,
            api_key,
            base_url,
        })
    }

    pub async fn create_checkout_session(
        &self,
        request: &CreateCheckoutRequest,
    ) -> Result<CheckoutSession, CoreError> {
        let is_payment_mode = request.mode.as_deref() == Some("payment");

        let url = format!("{}/v1/checkout/sessions", self.base_url);

        let mode_value = if is_payment_mode {
            "payment"
        } else {
            "subscription"
        };

        // Stripe requires application/x-www-form-urlencoded.
        let mut form_fields: Vec<(String, String)> = vec![
            ("success_url".to_string(), request.success_url.clone()),
            ("cancel_url".to_string(), request.cancel_url.clone()),
            ("mode".to_string(), mode_value.to_owned()),
            (
                "metadata[herald_realm_id]".to_string(),
                request.realm_id.clone(),
            ),
            (
                "metadata[herald_mapping_id]".to_string(),
                request.mapping_id.to_string(),
            ),
            (
                "metadata[herald_billing_period]".to_string(),
                request.billing_period.clone(),
            ),
            (
                "metadata[herald_plan_name]".to_string(),
                request.plan_name.clone(),
            ),
        ];

        if let Some(user_id) = request.user_id {
            form_fields.push(("metadata[herald_user_id]".to_string(), user_id.to_string()));
        }

        if let Some(extra_metadata) = &request.metadata {
            for (key, value) in extra_metadata {
                form_fields.push((format!("metadata[{key}]"), value.clone()));
            }
        }

        if let Some(customer_email) = &request.customer_email {
            form_fields.push(("customer_email".to_string(), customer_email.clone()));
        }

        if let Some(locale) = stripe_checkout_locale(request.locale.as_deref()) {
            form_fields.push(("locale".to_string(), locale.to_string()));
        }

        // Real-price semantics: reference the configured Stripe Price when available;
        // otherwise rebuild an ad-hoc Price via price_data (price-less providers —
        // explicit semantics, not a compatibility layer).
        if let Some(pid) = request.price_id.as_deref().filter(|s| !s.is_empty()) {
            form_fields.push(("line_items[0][price]".to_string(), pid.to_string()));
            form_fields.push(("line_items[0][quantity]".to_string(), "1".to_string()));
        } else {
            form_fields.push((
                "line_items[0][price_data][currency]".to_string(),
                request.currency.clone(),
            ));
            form_fields.push((
                "line_items[0][price_data][product_data][name]".to_string(),
                request.plan_name.clone(),
            ));
            form_fields.push((
                "line_items[0][price_data][product_data][metadata][herald_mapping_id]".to_string(),
                request.mapping_id.to_string(),
            ));
            form_fields.push((
                "line_items[0][price_data][unit_amount]".to_string(),
                request.price_amount.to_string(),
            ));

            // Recurring interval only for subscription mode
            if !is_payment_mode {
                let interval = if request.billing_period == "monthly" {
                    "month"
                } else {
                    "year"
                };
                form_fields.push((
                    "line_items[0][price_data][recurring][interval]".to_string(),
                    interval.to_string(),
                ));
            }

            form_fields.push(("line_items[0][quantity]".to_string(), "1".to_string()));
        }

        if is_payment_mode {
            // Propagate metadata to payment_intent_data so the PaymentIntent carries it.
            form_fields.push((
                "payment_intent_data[metadata][herald_realm_id]".to_string(),
                request.realm_id.clone(),
            ));
            form_fields.push((
                "payment_intent_data[metadata][herald_mapping_id]".to_string(),
                request.mapping_id.to_string(),
            ));
            if let Some(user_id) = request.user_id {
                form_fields.push((
                    "payment_intent_data[metadata][herald_user_id]".to_string(),
                    user_id.to_string(),
                ));
            }
            if let Some(extra_metadata) = &request.metadata {
                for (key, value) in extra_metadata {
                    form_fields.push((
                        format!("payment_intent_data[metadata][{key}]"),
                        value.clone(),
                    ));
                }
            }

            // Invoice creation so one-time payments produce an `in_*` invoice (and
            // `invoice.*` webhooks) instead of just a Charge — without it the invoices
            // table never records stripe one-time payments. Ref: docs.stripe.com/api/checkout/sessions/create
            form_fields.push(("invoice_creation[enabled]".to_string(), "true".to_string()));
            form_fields.push((
                "invoice_creation[invoice_data][metadata][herald_realm_id]".to_string(),
                request.realm_id.clone(),
            ));
            form_fields.push((
                "invoice_creation[invoice_data][metadata][herald_mapping_id]".to_string(),
                request.mapping_id.to_string(),
            ));
            // The webhook handler reads `metadata.userId` to resolve account_id.
            if let Some(user_id) = request.user_id {
                form_fields.push((
                    "invoice_creation[invoice_data][metadata][herald_user_id]".to_string(),
                    user_id.to_string(),
                ));
                form_fields.push((
                    "invoice_creation[invoice_data][metadata][userId]".to_string(),
                    user_id.to_string(),
                ));
            }
            if let Some(extra_metadata) = &request.metadata {
                for (key, value) in extra_metadata {
                    form_fields.push((
                        format!("invoice_creation[invoice_data][metadata][{key}]"),
                        value.clone(),
                    ));
                }
            }
        } else {
            // Propagate metadata to subscription_data[metadata]; without it
            // customer.subscription.created events carry empty metadata and the
            // webhook handler cannot resolve userId.
            form_fields.push((
                "subscription_data[metadata][herald_realm_id]".to_string(),
                request.realm_id.clone(),
            ));
            form_fields.push((
                "subscription_data[metadata][herald_mapping_id]".to_string(),
                request.mapping_id.to_string(),
            ));
            if let Some(user_id) = request.user_id {
                form_fields.push((
                    "subscription_data[metadata][herald_user_id]".to_string(),
                    user_id.to_string(),
                ));
            }
            if let Some(extra_metadata) = &request.metadata {
                for (key, value) in extra_metadata {
                    form_fields
                        .push((format!("subscription_data[metadata][{key}]"), value.clone()));
                }
            }

            if let Some(trial_days) = request.trial_days
                && trial_days > 0
            {
                form_fields.push((
                    "subscription_data[trial_period_days]".to_string(),
                    trial_days.to_string(),
                ));
            }
        }

        tracing::info!(
            "Creating Stripe checkout session for mapping: {}",
            request.mapping_id
        );

        // Host-only span attribute (no path/query, no api key, no body) per governance.
        let timing = timed_external_http_span(&self.base_url, "POST");
        let _span_enter = timing.span().enter();

        let response = self
            .http
            .post(&url)
            .bearer_auth(&self.api_key)
            .form(&form_fields)
            .send()
            .await?;

        if !response.status().is_success() {
            let status = response.status();
            let text = response.text().await.unwrap_or_default();
            tracing::error!("Stripe API error: {} - {}", status, text);
            return Err(CoreError::InternalServerError(format!(
                "Stripe API error: {} - {}",
                status.as_u16(),
                text
            )));
        }

        let stripe_response: serde_json::Value = response.json().await.map_err(|e| {
            tracing::error!("Failed to parse Stripe response: {}", e);
            CoreError::InternalServerError(format!("Invalid Stripe response: {}", e))
        })?;

        Ok(CheckoutSession {
            id: stripe_response["id"]
                .as_str()
                .ok_or_else(|| {
                    CoreError::InternalServerError(
                        "Missing 'id' in Stripe checkout session response".to_string(),
                    )
                })?
                .to_string(),
            url: stripe_response["url"]
                .as_str()
                .ok_or_else(|| {
                    CoreError::InternalServerError(
                        "Missing 'url' in Stripe checkout session response".to_string(),
                    )
                })?
                .to_string(),
            customer: stripe_response["customer"].as_str().map(|s| s.to_string()),
            status: stripe_response["status"].as_str().map(|s| s.to_string()),
            payment_intent: stripe_response["payment_intent"]
                .as_str()
                .map(|s| s.to_string()),
            subscription: stripe_response["subscription"]
                .as_str()
                .map(|s| s.to_string()),
            metadata: serde_json::from_value(stripe_response["metadata"].clone())
                .unwrap_or_default(),
        })
    }

    /// Create a payment intent for one-off payments such as points package purchases.
    pub async fn create_payment_intent(
        &self,
        request: &CreatePaymentIntentRequest,
    ) -> Result<PaymentIntent, CoreError> {
        if request.amount <= 0 {
            return Err(CoreError::BadRequest(
                "Payment intent amount must be greater than 0".to_string(),
            ));
        }

        if request.currency.len() != 3 {
            return Err(CoreError::BadRequest(
                "Payment intent currency must be a 3-letter ISO code".to_string(),
            ));
        }

        let url = format!("{}/v1/payment_intents", self.base_url);

        let mut form_fields = vec![
            ("amount".to_string(), request.amount.to_string()),
            ("currency".to_string(), request.currency.clone()),
            (
                "automatic_payment_methods[enabled]".to_string(),
                "true".to_string(),
            ),
        ];
        if let Some(receipt_email) = &request.receipt_email {
            form_fields.push(("receipt_email".to_string(), receipt_email.clone()));
        }
        form_fields.extend(
            request
                .metadata
                .iter()
                .map(|(key, value)| (format!("metadata[{key}]"), value.clone())),
        );

        let timing = timed_external_http_span(&self.base_url, "POST");
        let _span_enter = timing.span().enter();

        let response = self
            .http
            .post(&url)
            .bearer_auth(&self.api_key)
            .form(&form_fields)
            .send()
            .await?;

        if !response.status().is_success() {
            let status = response.status();
            let text = response.text().await.unwrap_or_default();
            tracing::error!("Stripe payment intent API error: {} - {}", status, text);
            return Err(CoreError::InternalServerError(format!(
                "Stripe payment intent API error: {} - {}",
                status.as_u16(),
                text
            )));
        }

        let stripe_response: serde_json::Value = response.json().await.map_err(|e| {
            tracing::error!("Failed to parse Stripe payment intent response: {}", e);
            CoreError::InternalServerError(format!("Invalid Stripe response: {}", e))
        })?;

        Ok(PaymentIntent {
            id: stripe_response["id"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            client_secret: stripe_response["client_secret"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            amount: stripe_response["amount"].as_i64().unwrap_or_default(),
            currency: stripe_response["currency"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            status: stripe_response["status"].as_str().map(str::to_string),
            metadata: stripe_response["metadata"].clone(),
        })
    }

    /// `cancel_at_period_end = false` → immediate `DELETE`; `true` → `POST` with
    /// `cancel_at_period_end=true` (active until period end). Only the provider side
    /// is touched; local state is updated by the `customer.subscription.deleted` webhook.
    pub async fn cancel_subscription(
        &self,
        request: &CancelSubscriptionRequest,
    ) -> Result<CancelSubscriptionResponse, CoreError> {
        if request.subscription_id.is_empty() {
            return Err(CoreError::BadRequest(
                "Stripe subscription id is required".to_string(),
            ));
        }

        let url = format!(
            "{}/v1/subscriptions/{}",
            self.base_url, request.subscription_id
        );

        // Verb differs by mode but the span label only carries the host; both branches share one timing site.
        let timing = timed_external_http_span(&self.base_url, "POST");
        let _span_enter = timing.span().enter();

        let response = if request.cancel_at_period_end {
            self.http
                .post(&url)
                .bearer_auth(&self.api_key)
                .form(&[("cancel_at_period_end".to_string(), "true".to_string())])
                .send()
                .await?
        } else {
            self.http
                .delete(&url)
                .bearer_auth(&self.api_key)
                .send()
                .await?
        };

        if !response.status().is_success() {
            let status = response.status();
            let text = response.text().await.unwrap_or_default();
            tracing::error!(
                "Stripe cancel subscription API error: {} - {}",
                status,
                text
            );
            return Err(CoreError::InternalServerError(format!(
                "Stripe cancel subscription API error: {} - {}",
                status.as_u16(),
                text
            )));
        }

        let stripe_response: serde_json::Value = response.json().await.map_err(|e| {
            tracing::error!("Failed to parse Stripe cancel response: {}", e);
            CoreError::InternalServerError(format!("Invalid Stripe response: {}", e))
        })?;

        Ok(CancelSubscriptionResponse {
            id: stripe_response["id"]
                .as_str()
                .unwrap_or(&request.subscription_id)
                .to_string(),
            status: stripe_response["status"].as_str().map(str::to_string),
            cancel_at_period_end: stripe_response["cancel_at_period_end"].as_bool(),
            canceled_at: stripe_response["canceled_at"].as_i64(),
        })
    }

    /// Webhook compensation — polls Stripe for events possibly missed by webhook delivery.
    pub async fn list_events(
        &self,
        params: &ListEventsParams,
    ) -> Result<StripeEventList, CoreError> {
        let url = format!("{}/v1/events", self.base_url);

        // /v1/events takes repeated `types[]=...` keys, max 20 per request. The old
        // `type[]` key parsed as scalar `type` and was rejected with 400 when multiple
        // values arrived (zero events fetched by the compensation job).
        const STRIPE_TYPES_MAX: usize = 20;
        let types_to_send: Vec<&String> =
            params.event_types.iter().take(STRIPE_TYPES_MAX).collect();
        if params.event_types.len() > STRIPE_TYPES_MAX {
            tracing::warn!(
                requested = params.event_types.len(),
                sent = STRIPE_TYPES_MAX,
                "Stripe /v1/events accepts at most {} event types per request; \
                 extra types dropped — callers should chunk requests to cover them",
                STRIPE_TYPES_MAX
            );
        }

        let mut query: Vec<(&str, String)> = vec![
            ("created[gte]", params.created_gte.to_string()),
            ("created[lte]", params.created_lte.to_string()),
            ("limit", params.limit.to_string()),
        ];
        for et in &types_to_send {
            query.push(("types[]", (*et).clone()));
        }
        if let Some(sa) = &params.starting_after {
            query.push(("starting_after", sa.clone()));
        }

        tracing::info!(
            "Listing Stripe events: {} types, limit {}, range {}-{}",
            types_to_send.len(),
            params.limit,
            params.created_gte,
            params.created_lte
        );

        let timing = timed_external_http_span(&self.base_url, "GET");
        let _span_enter = timing.span().enter();

        let response = self
            .http
            .get(&url)
            .bearer_auth(&self.api_key)
            .query(&query)
            .send()
            .await?;

        if !response.status().is_success() {
            let status = response.status();
            let text = response.text().await.unwrap_or_default();
            tracing::error!("Stripe list events API error: {} - {}", status, text);
            return Err(CoreError::InternalServerError(format!(
                "Stripe list events API error: {} - {}",
                status.as_u16(),
                text
            )));
        }

        let event_list: StripeEventList = response.json().await.map_err(|e| {
            tracing::error!("Failed to parse Stripe events response: {}", e);
            CoreError::InternalServerError(format!("Invalid Stripe events response: {}", e))
        })?;

        Ok(event_list)
    }

    /// Static (no client state) so per-realm webhook verification needs no client
    /// instance. Stripe signs with HMAC-SHA256; header format `t=...,v1=...`.
    pub fn verify_webhook_signature(
        payload: &[u8],
        signature: &str,
        secret: &str,
    ) -> Result<(), CoreError> {
        let signature_elements: Vec<&str> = signature.split(',').collect();
        let mut timestamp = None;
        let mut expected_signature = None;

        for element in signature_elements {
            // Exactly one '=' per element; anything else is skipped.
            let mut parts = element.split('=');
            let (Some(key), Some(value), None) = (parts.next(), parts.next(), parts.next()) else {
                continue;
            };
            match key {
                "t" => timestamp = Some(value),
                "v1" => expected_signature = Some(value),
                _ => {}
            }
        }

        let timestamp = timestamp.ok_or_else(|| {
            CoreError::BadRequest("Missing timestamp in webhook signature".to_string())
        })?;

        let expected_signature = expected_signature.ok_or_else(|| {
            CoreError::BadRequest("Missing signature in webhook signature".to_string())
        })?;

        // Replay protection: ±15-minute window.
        let timestamp_i64: i64 = timestamp.parse().map_err(|_| {
            CoreError::BadRequest("Invalid timestamp in webhook signature".to_string())
        })?;

        let now = chrono::Utc::now().timestamp();
        // Saturating: the ±900s window checks below reject absurd values.
        let age_seconds = now.saturating_sub(timestamp_i64);

        if age_seconds > 900 {
            // 401 (WebhookTimestampExpired), matching the utoipa contract and
            // the Creem handler's InvalidWebhookSignature mapping.
            return Err(CoreError::WebhookTimestampExpired);
        }

        if age_seconds < -900 {
            return Err(CoreError::BadRequest(
                "Webhook timestamp is in the future".to_string(),
            ));
        }

        let signed_payload = format!("{}.{}", timestamp, String::from_utf8_lossy(payload));

        let mut mac = HmacSha256::new_from_slice(secret.as_bytes())
            .map_err(|_| CoreError::InternalServerError("Invalid webhook secret".to_string()))?;

        mac.update(signed_payload.as_bytes());
        let computed_signature = hex::encode(mac.finalize().into_bytes());

        // Constant-time compare — byte-wise `==` would leak the matching prefix length.
        if constant_time_eq(computed_signature.as_bytes(), expected_signature.as_bytes()) {
            Ok(())
        } else {
            // 401 (InvalidWebhookSignature), matching the utoipa contract and
            // the Creem handler's mapping; a forged signature is an auth
            // failure, not a malformed request.
            Err(CoreError::InvalidWebhookSignature)
        }
    }
}

/// XOR-accumulates instead of short-circuiting so timing does not leak the first
/// mismatch position; only the length check returns early (no secret material).
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut result = 0u8;
    for (byte_a, byte_b) in a.iter().zip(b.iter()) {
        result |= byte_a ^ byte_b;
    }
    result == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::any;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn test_verify_webhook_signature_valid() {
        let payload = b"test_payload";
        let secret = "whsec_test_secret";

        let timestamp = chrono::Utc::now().timestamp().to_string();
        let signed_payload = format!("{}.{}", timestamp, String::from_utf8_lossy(payload));

        let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).unwrap();
        mac.update(signed_payload.as_bytes());
        let signature = hex::encode(mac.finalize().into_bytes());

        let signature_header = format!("t={},v1={}", timestamp, signature);

        let result = StripeClient::verify_webhook_signature(payload, &signature_header, secret);
        assert!(result.is_ok());
    }

    #[test]
    fn test_verify_webhook_signature_invalid() {
        let payload = b"test_payload";
        let secret = "whsec_test_secret";

        let timestamp = chrono::Utc::now().timestamp().to_string();
        let signature_header = format!("t={},v1=invalid_signature", timestamp);

        let result = StripeClient::verify_webhook_signature(payload, &signature_header, secret);
        // A forged signature is an auth failure (401 via InvalidWebhookSignature),
        // not a malformed request — matches the handler's utoipa contract.
        assert!(matches!(result, Err(CoreError::InvalidWebhookSignature)));
    }

    #[test]
    fn test_verify_webhook_signature_old_timestamp() {
        let payload = b"test_payload";
        let secret = "whsec_test_secret";

        let old_timestamp = (chrono::Utc::now().timestamp() - 1200).to_string();
        let signature_header = format!("t={},v1=some_signature", old_timestamp);

        let result = StripeClient::verify_webhook_signature(payload, &signature_header, secret);
        // Replayed/expired signatures map to 401 (WebhookTimestampExpired), like Creem.
        assert!(matches!(result, Err(CoreError::WebhookTimestampExpired)));
    }

    #[tokio::test]
    async fn test_create_payment_intent_sends_form_encoded_metadata() {
        let mock_server = MockServer::start().await;
        let client =
            StripeClient::with_base_url("sk_test_123".to_string(), mock_server.uri(), 30).unwrap();

        Mock::given(any())
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "pi_test_123",
                "client_secret": "pi_test_123_secret_abc",
                "amount": 1299,
                "currency": "usd",
                "status": "requires_payment_method",
                "metadata": {
                    "attemptId": "attempt-123",
                    "targetType": "points_package"
                }
            })))
            .mount(&mock_server)
            .await;

        let result = client
            .create_payment_intent(&CreatePaymentIntentRequest {
                amount: 1299,
                currency: "usd".to_string(),
                receipt_email: Some("buyer@example.com".to_string()),
                metadata: std::collections::HashMap::from([
                    ("attemptId".to_string(), "attempt-123".to_string()),
                    ("targetType".to_string(), "points_package".to_string()),
                ]),
            })
            .await
            .expect("payment intent should be created");

        assert_eq!(result.id, "pi_test_123");
        assert_eq!(result.client_secret, "pi_test_123_secret_abc");
        assert_eq!(result.amount, 1299);
        assert_eq!(result.currency, "usd");
        assert_eq!(result.metadata["attemptId"], "attempt-123");

        let requests = mock_server
            .received_requests()
            .await
            .expect("request recording should be enabled");
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].method.as_str(), "POST");
        assert_eq!(requests[0].url.path(), "/v1/payment_intents");
        let form: std::collections::HashMap<_, _> = url::form_urlencoded::parse(&requests[0].body)
            .into_owned()
            .collect();

        assert_eq!(
            requests[0]
                .headers
                .get("authorization")
                .and_then(|value| value.to_str().ok()),
            Some("Bearer sk_test_123")
        );
        assert_eq!(form.get("amount"), Some(&"1299".to_string()));
        assert_eq!(form.get("currency"), Some(&"usd".to_string()));
        assert_eq!(
            form.get("receipt_email"),
            Some(&"buyer@example.com".to_string())
        );
        assert_eq!(
            form.get("automatic_payment_methods[enabled]"),
            Some(&"true".to_string())
        );
        assert_eq!(
            form.get("metadata[attemptId]"),
            Some(&"attempt-123".to_string())
        );
        assert_eq!(
            form.get("metadata[targetType]"),
            Some(&"points_package".to_string())
        );
    }

    /// Verifies that create_checkout_session sends form-encoded data (not JSON),
    /// matching Stripe's requirement for application/x-www-form-urlencoded.
    #[tokio::test]
    async fn test_create_checkout_session_sends_form_encoded() {
        let mock_server = MockServer::start().await;
        let client =
            StripeClient::with_base_url("sk_test_123".to_string(), mock_server.uri(), 30).unwrap();

        Mock::given(any())
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "cs_test_123",
                "url": "https://checkout.stripe.com/test",
                "customer": null,
                "status": "open",
                "payment_intent": "pi_test_123",
                "subscription": null,
                "metadata": { "realm_id": "realm-1", "source": "web" }
            })))
            .mount(&mock_server)
            .await;

        let mapping_id = uuid::Uuid::now_v7();
        let result = client
            .create_checkout_session(&CreateCheckoutRequest {
                mapping_id,
                user_id: Some(uuid::Uuid::now_v7()),
                customer_email: Some("buyer@example.com".to_string()),
                success_url: "https://example.com/success".to_string(),
                cancel_url: "https://example.com/cancel".to_string(),
                billing_period: "monthly".to_string(),
                trial_days: Some(14),
                price_amount: 1999,
                currency: "usd".to_string(),
                plan_name: "Pro Plan".to_string(),
                price_id: None, // price-less fallback -> price_data
                realm_id: "realm-1".to_string(),
                webhook_url: None,
                locale: None,
                metadata: Some(std::collections::HashMap::from([(
                    "source".to_string(),
                    "web".to_string(),
                )])),
                mode: None, // subscription mode (default)
            })
            .await
            .expect("checkout session should be created");

        assert_eq!(result.id, "cs_test_123");
        assert_eq!(result.url, "https://checkout.stripe.com/test");
        assert_eq!(result.status.as_deref(), Some("open"));

        let requests = mock_server
            .received_requests()
            .await
            .expect("request recording should be enabled");
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].method.as_str(), "POST");
        assert_eq!(requests[0].url.path(), "/v1/checkout/sessions");

        let form: std::collections::HashMap<_, _> = url::form_urlencoded::parse(&requests[0].body)
            .into_owned()
            .collect();

        assert_eq!(
            requests[0]
                .headers
                .get("authorization")
                .and_then(|value| value.to_str().ok()),
            Some("Bearer sk_test_123")
        );
        assert_eq!(form.get("mode"), Some(&"subscription".to_string()));
        assert_eq!(
            form.get("success_url"),
            Some(&"https://example.com/success".to_string())
        );
        assert_eq!(
            form.get("cancel_url"),
            Some(&"https://example.com/cancel".to_string())
        );
        assert_eq!(
            form.get("customer_email"),
            Some(&"buyer@example.com".to_string())
        );
        assert_eq!(
            form.get("metadata[herald_realm_id]"),
            Some(&"realm-1".to_string())
        );
        assert_eq!(
            form.get("metadata[herald_plan_name]"),
            Some(&"Pro Plan".to_string())
        );
        assert_eq!(
            form.get("metadata[herald_mapping_id]"),
            Some(&mapping_id.to_string())
        );
        assert_eq!(form.get("metadata[source]"), Some(&"web".to_string()));
        assert_eq!(
            form.get("line_items[0][price_data][product_data][metadata][herald_mapping_id]"),
            Some(&mapping_id.to_string())
        );
        assert_eq!(
            form.get("line_items[0][price_data][currency]"),
            Some(&"usd".to_string())
        );
        assert_eq!(
            form.get("line_items[0][price_data][unit_amount]"),
            Some(&"1999".to_string())
        );
        assert_eq!(
            form.get("line_items[0][price_data][recurring][interval]"),
            Some(&"month".to_string())
        );
        assert_eq!(form.get("line_items[0][quantity]"), Some(&"1".to_string()));
        assert_eq!(
            form.get("subscription_data[trial_period_days]"),
            Some(&"14".to_string())
        );
        // No app locale on the request -> no locale field: Stripe must keep
        // its browser-locale auto-detection (fail-open).
        assert!(
            !form.contains_key("locale"),
            "locale must be omitted when the request carries none"
        );
    }

    /// The hosted checkout page must follow the app locale the user picked,
    /// not their browser language: the request locale is mapped to Stripe's
    /// own tag (`zh-CN` -> `zh`; Stripe has no `zh-CN`). Locales without a
    /// known Stripe equivalent are dropped so checkout never breaks on an
    /// unmapped app locale (fail-open to browser auto-detection).
    #[tokio::test]
    async fn test_create_checkout_session_locale_mapping() {
        let mock_server = MockServer::start().await;
        let client =
            StripeClient::with_base_url("sk_test_123".to_string(), mock_server.uri(), 30).unwrap();

        Mock::given(any())
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "cs_test_locale",
                "url": "https://checkout.stripe.com/test",
                "customer": null,
                "status": "open",
                "payment_intent": null,
                "subscription": null,
                "metadata": {}
            })))
            .expect(3)
            .mount(&mock_server)
            .await;

        let base_request = || CreateCheckoutRequest {
            mapping_id: uuid::Uuid::now_v7(),
            user_id: None,
            customer_email: None,
            success_url: "https://example.com/success".to_string(),
            cancel_url: "https://example.com/cancel".to_string(),
            billing_period: "monthly".to_string(),
            trial_days: None,
            price_amount: 1999,
            currency: "usd".to_string(),
            plan_name: "Pro Plan".to_string(),
            price_id: None,
            realm_id: "realm-1".to_string(),
            webhook_url: None,
            metadata: None,
            mode: None,
            locale: None,
        };

        for app_locale in [Some("zh-CN"), Some("en"), Some("klingon")] {
            let mut request = base_request();
            request.locale = app_locale.map(|l| l.to_string());
            client
                .create_checkout_session(&request)
                .await
                .expect("checkout session should be created");
        }

        let requests = mock_server
            .received_requests()
            .await
            .expect("request recording should be enabled");
        assert_eq!(requests.len(), 3);
        for (request, expected) in requests.iter().zip([Some("zh"), Some("en"), None]) {
            let form: std::collections::HashMap<_, _> = url::form_urlencoded::parse(&request.body)
                .into_owned()
                .collect();
            assert_eq!(
                form.get("locale").map(|s| s.as_str()),
                expected,
                "app locale must map to Stripe's locale or be omitted entirely"
            );
        }
    }

    #[tokio::test]
    async fn test_create_payment_intent_rejects_invalid_amount_before_request() {
        let mock_server = MockServer::start().await;
        let client =
            StripeClient::with_base_url("sk_test_123".to_string(), mock_server.uri(), 30).unwrap();

        let result = client
            .create_payment_intent(&CreatePaymentIntentRequest {
                amount: 0,
                currency: "usd".to_string(),
                receipt_email: None,
                metadata: std::collections::HashMap::new(),
            })
            .await;

        assert!(matches!(result, Err(CoreError::BadRequest(_))));
    }

    /// Immediate cancel issues `DELETE /v1/subscriptions/{id}`.
    #[tokio::test]
    async fn test_cancel_subscription_immediate_uses_delete() {
        let mock_server = MockServer::start().await;
        let client =
            StripeClient::with_base_url("sk_test_123".to_string(), mock_server.uri(), 30).unwrap();

        Mock::given(any())
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "sub_test_123",
                "status": "canceled",
                "cancel_at_period_end": false,
                "canceled_at": 1700000000
            })))
            .mount(&mock_server)
            .await;

        let result = client
            .cancel_subscription(&CancelSubscriptionRequest {
                subscription_id: "sub_test_123".to_string(),
                cancel_at_period_end: false,
            })
            .await
            .expect("immediate cancel should succeed");

        assert_eq!(result.id, "sub_test_123");
        assert_eq!(result.status.as_deref(), Some("canceled"));
        assert_eq!(result.cancel_at_period_end, Some(false));
        assert_eq!(result.canceled_at, Some(1700000000));

        let requests = mock_server
            .received_requests()
            .await
            .expect("request recording should be enabled");
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].method.as_str(), "DELETE");
        assert_eq!(requests[0].url.path(), "/v1/subscriptions/sub_test_123");
        assert_eq!(
            requests[0]
                .headers
                .get("authorization")
                .and_then(|value| value.to_str().ok()),
            Some("Bearer sk_test_123")
        );
    }

    /// Scheduled cancel issues `POST /v1/subscriptions/{id}` with form
    /// `cancel_at_period_end=true`.
    #[tokio::test]
    async fn test_cancel_subscription_at_period_end_uses_post_with_form() {
        let mock_server = MockServer::start().await;
        let client =
            StripeClient::with_base_url("sk_test_123".to_string(), mock_server.uri(), 30).unwrap();

        Mock::given(any())
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "sub_test_456",
                "status": "active",
                "cancel_at_period_end": true,
                "canceled_at": null
            })))
            .mount(&mock_server)
            .await;

        let result = client
            .cancel_subscription(&CancelSubscriptionRequest {
                subscription_id: "sub_test_456".to_string(),
                cancel_at_period_end: true,
            })
            .await
            .expect("scheduled cancel should succeed");

        assert_eq!(result.id, "sub_test_456");
        assert_eq!(result.status.as_deref(), Some("active"));
        assert_eq!(result.cancel_at_period_end, Some(true));
        assert!(result.canceled_at.is_none());

        let requests = mock_server
            .received_requests()
            .await
            .expect("request recording should be enabled");
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].method.as_str(), "POST");
        assert_eq!(requests[0].url.path(), "/v1/subscriptions/sub_test_456");
        let form: std::collections::HashMap<_, _> = url::form_urlencoded::parse(&requests[0].body)
            .into_owned()
            .collect();
        assert_eq!(form.get("cancel_at_period_end"), Some(&"true".to_string()));
    }

    /// Provider error (non-2xx) is surfaced as InternalServerError and not swallowed.
    #[tokio::test]
    async fn test_cancel_subscription_surfaces_provider_error() {
        let mock_server = MockServer::start().await;
        let client =
            StripeClient::with_base_url("sk_test_123".to_string(), mock_server.uri(), 30).unwrap();

        Mock::given(any())
            .respond_with(ResponseTemplate::new(402).set_body_string("no such subscription"))
            .mount(&mock_server)
            .await;

        let result = client
            .cancel_subscription(&CancelSubscriptionRequest {
                subscription_id: "sub_missing".to_string(),
                cancel_at_period_end: false,
            })
            .await;

        assert!(
            matches!(result, Err(CoreError::InternalServerError(_))),
            "provider error must surface, got {:?}",
            result
        );
    }

    /// Verify that payment mode sends payment_intent_data[metadata] and skips
    /// recurring interval and subscription_data.
    #[tokio::test]
    async fn test_create_checkout_session_payment_mode_uses_payment_intent_data() {
        let mock_server = MockServer::start().await;
        let client =
            StripeClient::with_base_url("sk_test_123".to_string(), mock_server.uri(), 30).unwrap();

        Mock::given(any())
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "cs_test_payment",
                "url": "https://checkout.stripe.com/payment",
                "customer": null,
                "status": "open",
                "payment_intent": "pi_test_payment",
                "subscription": null,
                "metadata": { "realm_id": "realm-2", "source": "one-time" }
            })))
            .mount(&mock_server)
            .await;

        let mapping_id = uuid::Uuid::now_v7();
        let user_id = uuid::Uuid::now_v7();
        let result = client
            .create_checkout_session(&CreateCheckoutRequest {
                mapping_id,
                user_id: Some(user_id),
                customer_email: Some("buyer@example.com".to_string()),
                success_url: "https://example.com/success".to_string(),
                cancel_url: "https://example.com/cancel".to_string(),
                billing_period: "monthly".to_string(), // irrelevant for payment mode
                trial_days: None,
                price_amount: 500,
                currency: "usd".to_string(),
                plan_name: "Points Pack 100".to_string(),
                price_id: None, // price-less fallback -> price_data
                realm_id: "realm-2".to_string(),
                webhook_url: None,
                locale: None,
                metadata: Some(std::collections::HashMap::from([(
                    "source".to_string(),
                    "one-time".to_string(),
                )])),
                mode: Some("payment".to_string()),
            })
            .await
            .expect("checkout session should be created in payment mode");

        assert_eq!(result.id, "cs_test_payment");

        let requests = mock_server
            .received_requests()
            .await
            .expect("request recording should be enabled");
        assert_eq!(requests.len(), 1);

        let form: std::collections::HashMap<_, _> = url::form_urlencoded::parse(&requests[0].body)
            .into_owned()
            .collect();

        assert_eq!(form.get("mode"), Some(&"payment".to_string()));

        assert!(
            !form.contains_key("line_items[0][price_data][recurring][interval]"),
            "payment mode should not include recurring interval"
        );

        assert!(
            form.keys().all(|k| !k.starts_with("subscription_data[")),
            "payment mode should not include subscription_data fields"
        );

        assert_eq!(
            form.get("payment_intent_data[metadata][herald_realm_id]"),
            Some(&"realm-2".to_string())
        );
        assert_eq!(
            form.get("payment_intent_data[metadata][herald_mapping_id]"),
            Some(&mapping_id.to_string())
        );
        assert_eq!(
            form.get("payment_intent_data[metadata][herald_user_id]"),
            Some(&user_id.to_string())
        );
        assert_eq!(
            form.get("payment_intent_data[metadata][source]"),
            Some(&"one-time".to_string())
        );

        assert_eq!(
            form.get("line_items[0][price_data][currency]"),
            Some(&"usd".to_string())
        );
        assert_eq!(
            form.get("line_items[0][price_data][unit_amount]"),
            Some(&"500".to_string())
        );

        assert_eq!(
            form.get("invoice_creation[enabled]"),
            Some(&"true".to_string()),
            "payment mode should enable invoice_creation"
        );
        assert_eq!(
            form.get("invoice_creation[invoice_data][metadata][herald_realm_id]"),
            Some(&"realm-2".to_string()),
            "invoice_creation metadata should include herald_realm_id"
        );
        assert_eq!(
            form.get("invoice_creation[invoice_data][metadata][herald_mapping_id]"),
            Some(&mapping_id.to_string()),
            "invoice_creation metadata should include herald_mapping_id"
        );
        assert_eq!(
            form.get("invoice_creation[invoice_data][metadata][herald_user_id]"),
            Some(&user_id.to_string()),
            "invoice_creation metadata should include herald_user_id"
        );
        assert_eq!(
            form.get("invoice_creation[invoice_data][metadata][userId]"),
            Some(&user_id.to_string()),
            "invoice_creation metadata should include userId for webhook handler"
        );
        assert_eq!(
            form.get("invoice_creation[invoice_data][metadata][source]"),
            Some(&"one-time".to_string()),
            "invoice_creation metadata should include extra metadata"
        );
    }

    /// Verify that subscription mode (default/None) still includes
    /// subscription_data and recurring interval.
    #[tokio::test]
    async fn test_create_checkout_session_subscription_mode_includes_subscription_data() {
        let mock_server = MockServer::start().await;
        let client =
            StripeClient::with_base_url("sk_test_123".to_string(), mock_server.uri(), 30).unwrap();

        Mock::given(any())
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "cs_test_sub",
                "url": "https://checkout.stripe.com/sub",
                "customer": null,
                "status": "open",
                "payment_intent": null,
                "subscription": "sub_test_sub",
                "metadata": {}
            })))
            .mount(&mock_server)
            .await;

        let mapping_id = uuid::Uuid::now_v7();
        let user_id = uuid::Uuid::now_v7();
        let result = client
            .create_checkout_session(&CreateCheckoutRequest {
                mapping_id,
                user_id: Some(user_id),
                customer_email: Some("buyer@example.com".to_string()),
                success_url: "https://example.com/success".to_string(),
                cancel_url: "https://example.com/cancel".to_string(),
                billing_period: "yearly".to_string(),
                trial_days: None,
                price_amount: 9999,
                currency: "usd".to_string(),
                plan_name: "Annual Plan".to_string(),
                price_id: None, // price-less fallback -> price_data
                realm_id: "realm-3".to_string(),
                webhook_url: None,
                locale: None,
                metadata: None,
                mode: None, // subscription mode (default)
            })
            .await
            .expect("checkout session should be created");

        assert_eq!(result.id, "cs_test_sub");

        let requests = mock_server
            .received_requests()
            .await
            .expect("request recording should be enabled");
        assert_eq!(requests.len(), 1);

        let form: std::collections::HashMap<_, _> = url::form_urlencoded::parse(&requests[0].body)
            .into_owned()
            .collect();

        assert_eq!(form.get("mode"), Some(&"subscription".to_string()));

        assert_eq!(
            form.get("line_items[0][price_data][recurring][interval]"),
            Some(&"year".to_string())
        );

        assert_eq!(
            form.get("subscription_data[metadata][herald_realm_id]"),
            Some(&"realm-3".to_string())
        );
        assert_eq!(
            form.get("subscription_data[metadata][herald_mapping_id]"),
            Some(&mapping_id.to_string())
        );
        assert_eq!(
            form.get("subscription_data[metadata][herald_user_id]"),
            Some(&user_id.to_string())
        );

        assert!(
            form.keys().all(|k| !k.starts_with("payment_intent_data[")),
            "subscription mode should not include payment_intent_data fields"
        );

        assert!(
            !form.contains_key("invoice_creation[enabled]"),
            "subscription mode should not include invoice_creation fields"
        );
    }

    // Real-price vs price-less semantics: price_id=Some references the real Stripe
    // Price and must not emit price_data; None rebuilds an ad-hoc Price via
    // price_data (explicit price-less-provider semantics, not a compat layer).
    // Each test fails if a branch is removed or inverted.

    // US-EM-009
    #[tokio::test]
    async fn create_checkout_session_with_price_id_references_real_price() {
        let mock_server = MockServer::start().await;

        Mock::given(any())
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "cs_test_price",
                "url": "https://checkout.stripe.com/price",
                "customer": null,
                "status": "open",
                "payment_intent": null,
                "subscription": "sub_test_price",
                "metadata": {}
            })))
            .mount(&mock_server)
            .await;

        let client =
            StripeClient::with_base_url("sk_test_123".to_string(), mock_server.uri(), 30).unwrap();

        let request = CreateCheckoutRequest {
            mapping_id: uuid::Uuid::now_v7(),
            user_id: Some(uuid::Uuid::now_v7()),
            customer_email: Some("buyer@example.com".to_string()),
            success_url: "https://example.com/success".to_string(),
            cancel_url: "https://example.com/cancel".to_string(),
            billing_period: "monthly".to_string(),
            trial_days: None,
            price_amount: 1999,
            currency: "usd".to_string(),
            plan_name: "Pro Plan".to_string(),
            price_id: Some("price_real_abc".to_string()), // real Price reference
            realm_id: "realm-x".to_string(),
            webhook_url: None,
            locale: None,
            metadata: None,
            mode: None, // subscription mode
        };

        client
            .create_checkout_session(&request)
            .await
            .expect("checkout with real price_id should succeed");

        let requests = mock_server
            .received_requests()
            .await
            .expect("request recording should be enabled");
        assert_eq!(requests.len(), 1, "exactly one checkout call");
        let form: std::collections::HashMap<_, _> = url::form_urlencoded::parse(&requests[0].body)
            .into_owned()
            .collect();

        // Mutual exclusivity is load-bearing: price_data alongside a real Price
        // would let Stripe silently override the catalog Price.
        assert_eq!(
            form.get("line_items[0][price]"),
            Some(&"price_real_abc".to_string()),
            "Some(price_id) must populate line_items[0][price] with the real Price ID"
        );
        assert_eq!(
            form.get("line_items[0][quantity]"),
            Some(&"1".to_string()),
            "Some(price_id) must set line_items[0][quantity]=1"
        );
        assert!(
            !form
                .keys()
                .any(|k| k.starts_with("line_items[0][price_data]")),
            "Some(price_id) must NOT emit any price_data fields; got: {:?}",
            form.keys()
                .filter(|k| k.starts_with("line_items[0][price_data]"))
                .collect::<Vec<_>>()
        );
    }

    // A2 price-less provider
    #[tokio::test]
    async fn create_checkout_session_without_price_id_falls_back_to_price_data() {
        let mock_server = MockServer::start().await;

        Mock::given(any())
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "cs_test_priceless",
                "url": "https://checkout.stripe.com/priceless",
                "customer": null,
                "status": "open",
                "payment_intent": null,
                "subscription": "sub_test_priceless",
                "metadata": {}
            })))
            .mount(&mock_server)
            .await;

        let client =
            StripeClient::with_base_url("sk_test_123".to_string(), mock_server.uri(), 30).unwrap();

        let request = CreateCheckoutRequest {
            mapping_id: uuid::Uuid::now_v7(),
            user_id: Some(uuid::Uuid::now_v7()),
            customer_email: Some("buyer@example.com".to_string()),
            success_url: "https://example.com/success".to_string(),
            cancel_url: "https://example.com/cancel".to_string(),
            billing_period: "monthly".to_string(),
            trial_days: None,
            price_amount: 1999,
            currency: "usd".to_string(),
            plan_name: "Pro Plan".to_string(),
            price_id: None, // price-less fallback -> price_data
            realm_id: "realm-x".to_string(),
            webhook_url: None,
            locale: None,
            metadata: None,
            mode: None, // subscription mode
        };

        client
            .create_checkout_session(&request)
            .await
            .expect("checkout with price_id=None should succeed");

        let requests = mock_server
            .received_requests()
            .await
            .expect("request recording should be enabled");
        assert_eq!(requests.len(), 1, "exactly one checkout call");
        let form: std::collections::HashMap<_, _> = url::form_urlencoded::parse(&requests[0].body)
            .into_owned()
            .collect();

        // price_data fallback is present (amount-based price-less checkout).
        assert_eq!(
            form.get("line_items[0][price_data][currency]"),
            Some(&"usd".to_string()),
            "None price_id must fall back to price_data[currency]"
        );
        assert_eq!(
            form.get("line_items[0][price_data][product_data][name]"),
            Some(&"Pro Plan".to_string()),
            "None price_id must fall back to price_data[product_data][name]"
        );
        assert_eq!(
            form.get("line_items[0][price_data][unit_amount]"),
            Some(&"1999".to_string()),
            "None price_id must fall back to price_data[unit_amount]"
        );
        // A real-Price reference when none was configured would point checkout at
        // an undefined Stripe object and break price-less providers.
        assert!(
            !form.contains_key("line_items[0][price]"),
            "None price_id must NOT emit line_items[0][price]; got: {:?}",
            form.get("line_items[0][price]")
        );
    }

    /// Regression guard: the legacy `type[]` key was parsed by Stripe as the scalar
    /// `type` parameter and rejected with 400 when multiple values arrived; each
    /// event type must be its own repeated `types[]=` key, never a JSON-array literal.
    #[tokio::test]
    async fn test_list_events_sends_correct_query_params() {
        let mock_server = MockServer::start().await;
        let client =
            StripeClient::with_base_url("sk_test_123".to_string(), mock_server.uri(), 30).unwrap();

        let event_types = vec![
            "checkout.session.completed".to_string(),
            "customer.subscription.*".to_string(),
        ];

        Mock::given(any())
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [],
                "has_more": false
            })))
            .mount(&mock_server)
            .await;

        let result = client
            .list_events(&ListEventsParams {
                created_gte: 1_700_000_000,
                created_lte: 1_700_001_000,
                event_types: event_types.clone(),
                limit: 100,
                starting_after: None,
            })
            .await
            .expect("list_events should succeed");

        assert!(result.data.is_empty());
        assert!(!result.has_more);

        let requests = mock_server
            .received_requests()
            .await
            .expect("request recording should be enabled");
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].method.as_str(), "GET");
        assert_eq!(requests[0].url.path(), "/v1/events");

        assert_eq!(
            requests[0]
                .headers
                .get("authorization")
                .and_then(|value| value.to_str().ok()),
            Some("Bearer sk_test_123")
        );

        // Raw-string assertion: if reqwest collapsed repeated keys into a single
        // JSON-array literal (the observed production failure mode), query_pairs()
        // would paper over the difference.
        let raw_query = requests[0].url.query().unwrap_or("");
        assert!(
            !raw_query.contains("%5B%22") && !raw_query.contains("%5D%22"),
            "raw query must not embed event types as a JSON-array string literal: {}",
            raw_query
        );
        for et in &event_types {
            // Plain alphanumeric event types are emitted verbatim by reqwest, so
            // look for the literal `types%5B%5D=<value>` segment in the raw query.
            let expected = format!("types%5B%5D={et}");
            assert!(
                raw_query.contains(&expected),
                "raw query should contain a separate `types[]={}` key; got: {}",
                et,
                raw_query
            );
        }
        assert!(
            !raw_query.contains("type%5B%5D=")
                && !raw_query.contains("&type=")
                && !raw_query.starts_with("type="),
            "legacy scalar `type` / unsupported `type[]` keys must not appear; got: {}",
            raw_query
        );

        let query_pairs: std::collections::HashMap<String, String> = requests[0]
            .url
            .query_pairs()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();

        assert_eq!(
            query_pairs.get("created[gte]"),
            Some(&"1700000000".to_string()),
            "created[gte] query param"
        );
        assert_eq!(
            query_pairs.get("created[lte]"),
            Some(&"1700001000".to_string()),
            "created[lte] query param"
        );
        assert_eq!(
            query_pairs.get("limit"),
            Some(&"100".to_string()),
            "limit query param"
        );

        let type_values: Vec<String> = requests[0]
            .url
            .query_pairs()
            .filter(|(k, _)| k == "types[]")
            .map(|(_, v)| v.to_string())
            .collect();
        assert_eq!(
            type_values.len(),
            event_types.len(),
            "should have one types[] query param per event type"
        );
        for et in &event_types {
            assert!(type_values.contains(et), "types[] should contain {}", et);
        }
        assert!(
            !query_pairs.contains_key("type") && !query_pairs.contains_key("type[]"),
            "scalar `type` / unsupported `type[]` keys must not be present"
        );

        assert!(
            !query_pairs.contains_key("starting_after"),
            "starting_after should not be present when None"
        );
    }

    /// Stripe documents max 20 `types[]` values per request; production supplies 23,
    /// so the client must cap at 20 (callers chunk the remainder).
    #[tokio::test]
    async fn test_list_events_caps_types_at_stripe_maximum() {
        let mock_server = MockServer::start().await;
        let client =
            StripeClient::with_base_url("sk_test_123".to_string(), mock_server.uri(), 30).unwrap();

        Mock::given(any())
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [],
                "has_more": false
            })))
            .mount(&mock_server)
            .await;

        // 23 types — mirrors the production webhook-compensation configuration.
        let event_types: Vec<String> = (0..23).map(|i| format!("event.type.{i}")).collect();

        client
            .list_events(&ListEventsParams {
                created_gte: 1_700_000_000,
                created_lte: 1_700_001_000,
                event_types,
                limit: 100,
                starting_after: None,
            })
            .await
            .expect("list_events should succeed");

        let requests = mock_server
            .received_requests()
            .await
            .expect("request recording should be enabled");
        assert_eq!(requests.len(), 1);

        let type_values: Vec<String> = requests[0]
            .url
            .query_pairs()
            .filter(|(k, _)| k == "types[]")
            .map(|(_, v)| v.to_string())
            .collect();
        assert_eq!(
            type_values.len(),
            20,
            "Stripe /v1/events accepts at most 20 types[] values; client must cap the array"
        );
        for i in 0..20 {
            assert!(
                type_values.contains(&format!("event.type.{i}")),
                "expected event.type.{} to be sent",
                i
            );
        }
    }
}
