pub use herald_domain::oauth::http_client::{
    HttpClient, HttpClientError, HttpClientRequest, HttpClientResponse, HttpMethod,
};
use herald_domain::security_constants::{
    DEFAULT_HTTP_CLIENT_CONNECT_TIMEOUT_SECS, DEFAULT_HTTP_CLIENT_TIMEOUT_SECS,
};
use herald_domain::telemetry::external_http::timed_external_http_span;
use std::time::Duration;

pub struct ReqwestHttpClient {
    client: reqwest::Client,
}

impl ReqwestHttpClient {
    pub fn new() -> Result<Self, HttpClientError> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(DEFAULT_HTTP_CLIENT_TIMEOUT_SECS))
            .connect_timeout(Duration::from_secs(
                DEFAULT_HTTP_CLIENT_CONNECT_TIMEOUT_SECS,
            ))
            .build()
            .map_err(|e| {
                HttpClientError::Network(format!("Failed to create HTTP client: {}", e))
            })?;

        Ok(Self { client })
    }

    pub fn with_timeout(timeout_secs: u64) -> Result<Self, HttpClientError> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(timeout_secs))
            .connect_timeout(Duration::from_secs(timeout_secs / 3))
            .build()
            .map_err(|e| {
                HttpClientError::Network(format!("Failed to create HTTP client: {}", e))
            })?;

        Ok(Self { client })
    }

    /// Reuses the shared connection pool instead of a fresh client per handler.
    pub fn from_client(client: reqwest::Client) -> Self {
        Self { client }
    }
}

/// Maps reqwest send errors by kind without calling `Display`, which embeds the
/// full request URL (including query parameters such as WeChat `secret` and `access_token`).
fn map_reqwest_send_error(e: reqwest::Error) -> HttpClientError {
    if e.is_timeout() {
        HttpClientError::Timeout
    } else if e.is_builder() {
        HttpClientError::InvalidUrl("Invalid request URL".to_string())
    } else if e.is_connect() {
        HttpClientError::Network("Failed to connect to remote host".to_string())
    } else if e.is_request() {
        HttpClientError::Network("HTTP request failed".to_string())
    } else {
        HttpClientError::Network("HTTP transport error".to_string())
    }
}

fn map_reqwest_body_error(e: reqwest::Error) -> HttpClientError {
    if e.is_timeout() {
        HttpClientError::Timeout
    } else {
        HttpClientError::Network("Failed to read response body".to_string())
    }
}

impl HttpClient for ReqwestHttpClient {
    // impl Future (not async fn): trait-object compatible.
    #[allow(clippy::manual_async_fn)]
    fn get(
        &self,
        url: &str,
    ) -> impl Future<Output = Result<HttpClientResponse, HttpClientError>> + Send {
        let url = url.to_string();
        async move {
            // sanitize_host strips path/query (`code=`/`state=` params) — bare host only.
            let timing = timed_external_http_span(&url, "GET");
            let _span_enter = timing.span().enter();

            let response = self
                .client
                .get(&url)
                .send()
                .await
                .map_err(map_reqwest_send_error)?;

            let status_code = response.status().as_u16();

            let mut headers = std::collections::HashMap::new();
            for (key, value) in response.headers().iter() {
                let key_str = key.to_string();
                if let Ok(value_str) = value.to_str() {
                    headers.insert(key_str, value_str.to_string());
                }
            }

            let body = response.bytes().await.map_err(map_reqwest_body_error)?;

            Ok(HttpClientResponse::new(status_code, body.to_vec()).with_headers(headers))
        }
    }

    // impl Future (not async fn): trait-object compatible.
    #[allow(clippy::manual_async_fn)]
    fn post(
        &self,
        url: &str,
        body: Vec<u8>,
    ) -> impl Future<Output = Result<HttpClientResponse, HttpClientError>> + Send {
        let url = url.to_string();
        async move {
            // Host-only (token-exchange bodies are not recorded).
            let timing = timed_external_http_span(&url, "POST");
            let _span_enter = timing.span().enter();

            let response = self
                .client
                .post(&url)
                .body(body)
                .send()
                .await
                .map_err(map_reqwest_send_error)?;

            let status_code = response.status().as_u16();

            let mut headers = std::collections::HashMap::new();
            for (key, value) in response.headers().iter() {
                let key_str = key.to_string();
                if let Ok(value_str) = value.to_str() {
                    headers.insert(key_str, value_str.to_string());
                }
            }

            let body = response.bytes().await.map_err(map_reqwest_body_error)?;

            Ok(HttpClientResponse::new(status_code, body.to_vec()).with_headers(headers))
        }
    }

    // impl Future (not async fn): trait-object compatible.
    #[allow(clippy::manual_async_fn)]
    fn request(
        &self,
        request: HttpClientRequest,
    ) -> impl Future<Output = Result<HttpClientResponse, HttpClientError>> + Send {
        async move {
            let mut url = request.url.clone();
            if !request.query_params.is_empty() {
                let query_string: Vec<String> = request
                    .query_params
                    .iter()
                    .map(|(k, v)| format!("{}={}", urlencoding::encode(k), urlencoding::encode(v)))
                    .collect();

                let separator = if url.contains('?') { "&" } else { "?" };
                url = format!("{}{}{}", url, separator, query_string.join("&"));
            }

            let mut reqwest_req = match request.method {
                HttpMethod::Get => self.client.get(&url),
                HttpMethod::Post => self.client.post(&url),
                HttpMethod::Put => self.client.put(&url),
                HttpMethod::Delete => self.client.delete(&url),
                HttpMethod::Patch => self.client.patch(&url),
            };

            for (key, value) in request.headers.iter() {
                reqwest_req = reqwest_req.header(key, value);
            }

            if let Some(body) = request.body {
                reqwest_req = reqwest_req.body(body);
            }

            // Host-only (query params / headers / body not recorded).
            let method_str = match request.method {
                HttpMethod::Get => "GET",
                HttpMethod::Post => "POST",
                HttpMethod::Put => "PUT",
                HttpMethod::Delete => "DELETE",
                HttpMethod::Patch => "PATCH",
            };
            let timing = timed_external_http_span(&url, method_str);
            let _span_enter = timing.span().enter();

            let response = reqwest_req.send().await.map_err(map_reqwest_send_error)?;

            let status_code = response.status().as_u16();

            let mut headers = std::collections::HashMap::new();
            for (key, value) in response.headers().iter() {
                let key_str = key.to_string();
                if let Ok(value_str) = value.to_str() {
                    headers.insert(key_str, value_str.to_string());
                }
            }

            let body = response.bytes().await.map_err(map_reqwest_body_error)?;

            Ok(HttpClientResponse::new(status_code, body.to_vec()).with_headers(headers))
        }
    }
}
