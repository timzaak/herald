use crate::models::{
    CheckoutSession, CreateCheckoutRequest, CreemCancelMode, CreemCancelSubscriptionRequest,
    CreemCancelSubscriptionResponse, CreemSubscriptionList, CreemTransactionList,
    SearchSubscriptionsParams, SearchTransactionsParams,
};
use herald_domain::common::entities::app_errors::CoreError;
use herald_domain::telemetry::external_http::timed_external_http_span;
use std::time::Duration;

/// Maps an app locale to Creem's undocumented `X-Creem-Language` header; unknown
/// locales yield `None` so the header is omitted (fail-open).
fn creem_checkout_language(app_locale: Option<&str>) -> Option<&'static str> {
    match app_locale? {
        "en" => Some("en"),
        "zh-CN" | "zh" => Some("zh"),
        _ => None,
    }
}

/// Formats `created_after` as RFC3339 with trailing `Z` — Creem rejects raw
/// unix timestamps with 400. Out-of-range values yield `None` (filter omitted;
/// falling back to the epoch would turn a windowed sweep into a full-history scan).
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
    /// Test keys (`ck_test_*` / `creem_test_*`) route to `https://test-api.creem.io`;
    /// all other keys use the production endpoint.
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

    /// Reuses an existing `reqwest::Client` so batch jobs over many realms share
    /// one connection pool.
    pub fn with_http_client(
        http: reqwest::Client,
        api_key: String,
        base_url: String,
    ) -> Result<Self, CoreError> {
        // Client-side backstop (audit: unvalidated-provider-base-url-credential-transmission):
        // the x-api-key must never be sent to a non-HTTPS destination; this guard is
        // not production-gated (the write-time/boot-time guards are).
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
        let url = format!("{}/v1/checkouts", self.base_url);

        // Host-only span attribute (no path/query, no api key, no body) per governance.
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

    /// Only touches the provider side; local subscription state is expected to be
    /// updated by the subsequent Creem webhook (`subscription.canceled`).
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
