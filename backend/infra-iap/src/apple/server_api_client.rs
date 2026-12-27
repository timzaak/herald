//! Thin wrapper around the upstream `AppStoreServerApiClient`: plugs in a
//! Herald-owned `reqwest::Client` (the upstream transport cannot share a
//! connection pool) and maps the upstream error type into [`IapError`].
//! `signing_key` must be PEM bytes (`EncodingKey::from_ec_pem` requirement).

use crate::apple::models::{
    Environment, HistoryResponse, NotificationHistoryRequest, NotificationHistoryResponse, Status,
    StatusResponse, TransactionHistoryRequest,
};
use crate::error::IapError;
use app_store_server_library::api_client::error::ConfigurationError;
use app_store_server_library::api_client::transport::{Transport, TransportError};
use app_store_server_library::app_store_server_api_client::{
    AppStoreServerApiClient, AppStoreServerApiClientError, GetTransactionHistoryVersion,
};
use std::sync::Arc;

/// [`Transport`] over a caller-supplied shared `reqwest::Client`. `base_url_override`
/// swaps scheme+authority of outgoing URIs in `send()` (path + query preserved) —
/// the upstream `ApiClient` has no base-URL hook; test/staging affordance, `None` in production.
#[derive(Clone)]
pub struct HeraldReqwestTransport {
    client: reqwest::Client,
    base_url_override: Option<String>,
}

impl HeraldReqwestTransport {
    pub fn new(client: reqwest::Client) -> Self {
        Self {
            client,
            base_url_override: None,
        }
    }

    /// Rewrites every outgoing request's scheme+authority to `base_url` (test/staging only).
    pub fn with_base_url_override(client: reqwest::Client, base_url: String) -> Self {
        Self {
            client,
            base_url_override: Some(base_url),
        }
    }
}

impl Transport for HeraldReqwestTransport {
    async fn send(
        &self,
        req: http::Request<Vec<u8>>,
    ) -> Result<http::Response<Vec<u8>>, TransportError> {
        let (parts, body_bytes) = req.into_parts();

        let final_uri = match (&self.base_url_override, parts.uri.query()) {
            (Some(base), _) => rewrite_uri_with_base(base, &parts.uri),
            (None, _) => parts.uri.to_string(),
        };

        let mut reqwest_request = self.client.request(parts.method, final_uri);
        for (name, value) in parts.headers.iter() {
            reqwest_request = reqwest_request.header(name.as_str(), value.as_bytes());
        }
        reqwest_request = reqwest_request.body(body_bytes);

        let response = reqwest_request.send().await.map_err(map_reqwest_error)?;

        let status = http::StatusCode::from_u16(response.status().as_u16())
            .map_err(TransportError::InvalidStatusCode)?;

        let mut http_response_builder = http::Response::builder().status(status);
        for (name, value) in response.headers().iter() {
            http_response_builder = http_response_builder.header(name.as_str(), value.as_bytes());
        }

        let body_bytes = response.bytes().await.map_err(map_reqwest_error)?.to_vec();

        http_response_builder
            .body(body_bytes)
            .map_err(|e| TransportError::InvalidResponse(e.to_string()))
    }
}

fn rewrite_uri_with_base(base: &str, original: &http::Uri) -> String {
    let trimmed_base = base.trim_end_matches('/');
    let path_and_query = original
        .path_and_query()
        .map(|pq| pq.as_str())
        .unwrap_or("");
    format!("{trimmed_base}{path_and_query}")
}

fn map_reqwest_error(err: reqwest::Error) -> TransportError {
    if err.is_timeout() {
        TransportError::Timeout
    } else if err.is_connect() {
        TransportError::NetworkError(format!("Connection failed: {err}"))
    } else if err.is_request() {
        TransportError::RequestFailed(format!("Request error: {err}"))
    } else {
        TransportError::Other(err.to_string())
    }
}

/// Construct once per realm; the underlying `ApiClient` is not `Clone`, hence
/// the `Arc`. Each call mints a fresh ES256 JWT.
#[derive(Clone)]
pub struct AppleServerApiClient {
    inner: Arc<AppStoreServerApiClient<HeraldReqwestTransport>>,
}

impl AppleServerApiClient {
    /// `signing_key` must be **PEM** bytes. `environment`: `Sandbox` or
    /// `Production` (Xcode is rejected by the upstream; `LocalTesting` is test-only).
    pub fn new(
        signing_key: Vec<u8>,
        key_id: String,
        issuer_id: String,
        bundle_id: String,
        environment: Environment,
        http: reqwest::Client,
    ) -> Result<Self, IapError> {
        Self::with_transport(
            signing_key,
            &key_id,
            &issuer_id,
            &bundle_id,
            environment,
            HeraldReqwestTransport::new(http),
        )
    }

    /// Rewrites outgoing requests to `base_url` (test/staging wiremock). The
    /// `environment` is still required because the upstream derives its own
    /// internal base URL from it before the transport overrides it.
    pub fn with_base_url(
        signing_key: Vec<u8>,
        key_id: String,
        issuer_id: String,
        bundle_id: String,
        environment: Environment,
        http: reqwest::Client,
        base_url: String,
    ) -> Result<Self, IapError> {
        Self::with_transport(
            signing_key,
            &key_id,
            &issuer_id,
            &bundle_id,
            environment,
            HeraldReqwestTransport::with_base_url_override(http, base_url),
        )
    }

    fn with_transport(
        signing_key: Vec<u8>,
        key_id: &str,
        issuer_id: &str,
        bundle_id: &str,
        environment: Environment,
        transport: HeraldReqwestTransport,
    ) -> Result<Self, IapError> {
        let inner = AppStoreServerApiClient::new(
            signing_key,
            key_id,
            issuer_id,
            bundle_id,
            environment,
            transport,
        )
        .map_err(map_config_error)?;
        Ok(Self {
            inner: Arc::new(inner),
        })
    }

    /// Maps to Apple's `GET /inApps/v1/subscriptions/{transactionId}`; pass `None` for all statuses.
    pub async fn get_all_subscription_status(
        &self,
        transaction_id: &str,
        status: Option<&Vec<Status>>,
    ) -> Result<StatusResponse, IapError> {
        self.inner
            .get_all_subscription_statuses(transaction_id, status)
            .await
            .map_err(map_api_error)
    }

    /// Maps to Apple's `GET /inApps/v2/history/{transactionId}`; pagination is
    /// external via the returned `revision` / `hasMore` tokens.
    pub async fn get_transaction_history(
        &self,
        transaction_id: &str,
        revision: Option<&str>,
        request: TransactionHistoryRequest,
    ) -> Result<HistoryResponse, IapError> {
        self.inner
            .get_transaction_history(
                transaction_id,
                revision,
                &request,
                GetTransactionHistoryVersion::V2,
            )
            .await
            .map_err(map_api_error)
    }

    /// Maps to Apple's `POST /inApps/v1/notifications/history`; pagination is
    /// external via `paginationToken` (empty string on first call).
    pub async fn get_notification_history(
        &self,
        pagination_token: &str,
        request: &NotificationHistoryRequest,
    ) -> Result<NotificationHistoryResponse, IapError> {
        self.inner
            .get_notification_history(pagination_token, request)
            .await
            .map_err(map_api_error)
    }
}

fn map_config_error(err: ConfigurationError) -> IapError {
    IapError::ServiceAccountAuth(format!("apple server api misconfigured: {err}"))
}

/// Apple API failures share Google's 422 `verification_failed` mapping, so they
/// reuse the same string-bearing variant.
fn map_api_error(err: AppStoreServerApiClientError) -> IapError {
    IapError::AppleVerification(format!(
        "status={} code={:?} msg={}",
        err.status(),
        err.api_error(),
        err.message().unwrap_or_default()
    ))
}
