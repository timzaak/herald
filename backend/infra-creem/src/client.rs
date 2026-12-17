use crate::models::{
    CheckoutSession, CreateCheckoutRequest, CreemCancelMode, CreemCancelSubscriptionRequest,
    CreemCancelSubscriptionResponse, CreemSubscriptionList, CreemTransactionList,
    SearchSubscriptionsParams, SearchTransactionsParams,
};
use herald_domain::common::entities::app_errors::CoreError;
use herald_domain::telemetry::external_http::timed_external_http_span;
use std::time::Duration;

/// Map an app locale tag to Creem's checkout language value, sent as the
/// `X-Creem-Language` request header (observed in the wild; not part of the
/// documented request body). Only locales we know a value for are forwarded;
/// everything else returns `None` so the header is omitted and Creem keeps its
/// automatic customer-language localization (fail-open — an unknown app locale
/// must never break checkout, and an unmapped value must never reach a header).
fn creem_checkout_language(app_locale: Option<&str>) -> Option<&'static str> {
    match app_locale? {
        "en" => Some("en"),
        "zh-CN" | "zh" => Some("zh"),
        _ => None,
    }
}

/// Format the `created_after` unix-seconds filter for Creem's query string.
///
/// Creem rejects raw unix timestamps with 400 ("created_after must be a date
/// (YYYY-MM-DD) or a date-time with a UTC offset"); `to_rfc3339_opts(..., true)`
/// emits the trailing-`Z` form so the offset needs no `+`-as-space URL encoding.
///
/// Out-of-range timestamps yield `None` so the filter is omitted — falling
/// back to the epoch would silently turn a windowed sweep into a
/// full-history scan.
pub(crate) fn created_after_param(created_after: Option<i64>) -> Option<String> {
    created_after.and_then(|ts| {
        chrono::DateTime::from_timestamp(ts, 0)
            .map(|dt| dt.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
    })
}

#[derive(Clone)]
pub struct CreemClient {
    pub(crate) http: reqwest::Client,
    pub(crate) api_key: String,
    pub(crate) base_url: String,
}

impl CreemClient {
    /// Create a new Creem API client
    ///
    /// # Arguments
    ///
    /// * `api_key` - Creem API key
    /// * `timeout_seconds` - HTTP request timeout in seconds
    ///
    /// # Note
    ///
    /// Test keys (`ck_test_*` or `creem_test_*`) automatically route to the test endpoint
    /// (`https://test-api.creem.io`). All other keys use the production endpoint.
    pub fn new(api_key: String, timeout_seconds: u64) -> Result<Self, CoreError> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(timeout_seconds))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| {
                CoreError::InternalServerError(format!("Failed to create HTTP client: {e}"))
            })?;

        let base_url = if api_key.starts_with("ck_test_") || api_key.starts_with("creem_test_") {
            "https://test-api.creem.io".to_string()
        } else {
            "https://api.creem.io".to_string()
        };

        Ok(Self {
            http,
            api_key,
            base_url,
        })
    }

    /// Create a Creem API client reusing an existing `reqwest::Client`.
    ///
    /// Avoids per-realm `reqwest::Client` reconstruction in batch jobs that
    /// iterate over many realms with different API keys but can share the
    /// underlying connection pool.
    pub fn with_http_client(
        http: reqwest::Client,
        api_key: String,
        base_url: String,
    ) -> Result<Self, CoreError> {
        // Label-independent client-side backstop (audit run-2:
        // unvalidated-provider-base-url-credential-transmission): the raw
        // x-api-key this client transmits on every request must never be
        // sent to a non-HTTPS destination (loopback HTTP is local-test
        // only). The write-time/boot-time guards are production-gated;
        // this is not.
        herald_domain::common::entities::provider_url::validate_provider_base_url(&base_url)?;
        Ok(Self {
            http,
            api_key,
            base_url,
        })
    }

    /// Create a checkout session for a product
    ///
    /// # Arguments
    ///
    /// * `request` - Checkout session creation request
    ///
    /// # Errors
    ///
    /// Returns an error if:
    /// - The API request fails
    /// - Invalid API key
    /// - Network connectivity issues
    pub async fn create_checkout_session(
        &self,
        request: &CreateCheckoutRequest,
    ) -> Result<CheckoutSession, CoreError> {
        let url = format!("{}/v1/checkouts", self.base_url);

        // external.http span + duration histogram. Host-only attribute
        // (no path/query, no api key, no body) per governance.
        let timing = timed_external_http_span(&self.base_url, "POST");
        let _span_enter = timing.span().enter();

        let mut request_builder = self.http.post(&url).header("x-api-key", &self.api_key);
        if let Some(language) = creem_checkout_language(request.locale.as_deref()) {
            request_builder = request_builder.header("X-Creem-Language", language);
        }

        let response = request_builder.json(request).send().await?;

        if !response.status().is_success() {
            let status = response.status();
            let text = response.text().await.unwrap_or_default();
            tracing::error!("Creem API error: {} - {}", status, text);
            // Format error message to include status code as expected by tests
            return Err(CoreError::InternalServerError(format!(
                "{} - {}",
                status.as_u16(),
                text
            )));
        }

        response.json::<CheckoutSession>().await.map_err(|e| {
            tracing::error!("Failed to parse Creem response: {}", e);
            CoreError::InternalServerError(format!("Invalid Creem response: {}", e))
        })
    }

    /// Search Creem transactions (paginated)
    pub async fn search_transactions(
        &self,
        params: &SearchTransactionsParams,
    ) -> Result<CreemTransactionList, CoreError> {
        let url = format!(
            "{}/v1/transactions/search?page_number={}&page_size={}",
            self.base_url, params.page_number, params.page_size
        );
        let url = match created_after_param(params.created_after) {
            Some(dt) => format!("{url}&created_after={dt}"),
            None => url,
        };

        // external.http span + duration histogram.
        let timing = timed_external_http_span(&self.base_url, "GET");
        let _span_enter = timing.span().enter();

        let response = self
            .http
            .get(&url)
            .header("x-api-key", &self.api_key)
            .send()
            .await?;

        if !response.status().is_success() {
            let status = response.status();
            let text = response.text().await.unwrap_or_default();
            tracing::error!("Creem API error: {} - {}", status, text);
            return Err(CoreError::InternalServerError(format!(
                "{} - {}",
                status.as_u16(),
                text
            )));
        }

        response.json::<CreemTransactionList>().await.map_err(|e| {
            tracing::error!("Failed to parse Creem transaction list: {}", e);
            CoreError::InternalServerError(format!("Invalid Creem response: {}", e))
        })
    }

    /// Search Creem subscriptions (paginated)
    pub async fn search_subscriptions(
        &self,
        params: &SearchSubscriptionsParams,
    ) -> Result<CreemSubscriptionList, CoreError> {
        let url = format!(
            "{}/v1/subscriptions/search?page_number={}&page_size={}",
            self.base_url, params.page_number, params.page_size
        );
        let url = match created_after_param(params.created_after) {
            Some(dt) => format!("{url}&created_after={dt}"),
            None => url,
        };

        // external.http span + duration histogram.
        let timing = timed_external_http_span(&self.base_url, "GET");
        let _span_enter = timing.span().enter();

        let response = self
            .http
            .get(&url)
            .header("x-api-key", &self.api_key)
            .send()
            .await?;

        if !response.status().is_success() {
            let status = response.status();
            let text = response.text().await.unwrap_or_default();
            tracing::error!("Creem API error: {} - {}", status, text);
            return Err(CoreError::InternalServerError(format!(
                "{} - {}",
                status.as_u16(),
                text
            )));
        }

        response.json::<CreemSubscriptionList>().await.map_err(|e| {
            tracing::error!("Failed to parse Creem subscription list: {}", e);
            CoreError::InternalServerError(format!("Invalid Creem response: {}", e))
        })
    }

    /// Cancel a Creem subscription.
    ///
    /// Issues `POST /v1/subscriptions/{id}/cancel` with a JSON body selecting
    /// immediate vs scheduled (period-end) cancellation. Only the provider side
    /// is touched; local subscription state is expected to be updated by the
    /// subsequent Creem webhook (`subscription.canceled`).
    pub async fn cancel_subscription(
        &self,
        subscription_id: &str,
        mode: CreemCancelMode,
    ) -> Result<CreemCancelSubscriptionResponse, CoreError> {
        let url = format!(
            "{}/v1/subscriptions/{}/cancel",
            self.base_url, subscription_id
        );
        let body = CreemCancelSubscriptionRequest {
            mode,
            // For scheduled cancels we always request a terminal cancel, never pause.
            on_execute: (mode == CreemCancelMode::Scheduled).then(|| "cancel".to_string()),
        };

        // external.http span + duration histogram.
        let timing = timed_external_http_span(&self.base_url, "POST");
        let _span_enter = timing.span().enter();

        let response = self
            .http
            .post(&url)
            .header("x-api-key", &self.api_key)
            .json(&body)
            .send()
            .await?;

        if !response.status().is_success() {
            let status = response.status();
            let text = response.text().await.unwrap_or_default();
            tracing::error!("Creem cancel subscription API error: {} - {}", status, text);
            return Err(CoreError::InternalServerError(format!(
                "{} - {}",
                status.as_u16(),
                text
            )));
        }

        response
            .json::<CreemCancelSubscriptionResponse>()
            .await
            .map_err(|e| {
                tracing::error!("Failed to parse Creem cancel subscription response: {}", e);
                CoreError::InternalServerError(format!("Invalid Creem response: {}", e))
            })
    }
}
