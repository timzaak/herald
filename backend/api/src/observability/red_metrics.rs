//! RED HTTP server metrics middleware (vendored).
//!
//! Ported from `tower-otel-http-metrics` 0.16.0 (MIT,
//! github.com/francoposa/tower-otel-http-metrics), which stalled on
//! opentelemetry 0.30 with no 0.31+ release; vendoring keeps the metric
//! contract (names, units, default label set, duration buckets) byte-identical
//! while the rest of the OTel stack moves forward. Trimmed to Herald's needs:
//! the fn-based extractors and the duration-bounds knob are dropped, and the
//! axum `http.route` extraction is unconditional (this crate always has axum).
//!
//! Metric contract (unchanged from upstream):
//! - `http.server.request.duration` (f64 histogram, `s`, library-default
//!   buckets 0.01..300s)
//! - `http.server.active_requests` (i64 up-down counter, `{request}`)
//! - `http.server.request.body.size` / `http.server.response.body.size`
//!   (u64 histograms, `By`)
//! - default labels: `network.protocol.name`, `network.protocol.version`,
//!   `url.scheme`, `http.request.method`, `http.response.status_code`,
//!   `http.route` (axum matched path) + custom extractor attributes.

use std::borrow::Cow;
use std::future::Future;
use std::pin::Pin;
use std::string::String;
use std::sync::Arc;
use std::task::Poll::Ready;
use std::task::{Context, Poll, ready};
use std::time::Instant;
use std::{fmt, result};

use axum::extract::MatchedPath;
use axum::http;
use opentelemetry::KeyValue;
use opentelemetry::metrics::{Histogram, Meter, UpDownCounter};
use pin_project_lite::pin_project;
use tower::{Layer, Service};

const HTTP_SERVER_DURATION_METRIC: &str = "http.server.request.duration";
const HTTP_SERVER_DURATION_UNIT: &str = "s";

// OTEL default does not capture duration over 10s - a poor choice for an arbitrary http server;
// we want to capture longer requests with some rough granularity on the upper end.
// These choices are adapted from various recommendations in
// https://github.com/open-telemetry/semantic-conventions/issues/336.
const LIBRARY_DEFAULT_HTTP_SERVER_DURATION_BOUNDARIES: [f64; 14] = [
    0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0, 60.0, 120.0, 300.0,
];
const HTTP_SERVER_ACTIVE_REQUESTS_METRIC: &str = "http.server.active_requests";
const HTTP_SERVER_ACTIVE_REQUESTS_UNIT: &str = "{request}";

const HTTP_SERVER_REQUEST_BODY_SIZE_METRIC: &str = "http.server.request.body.size";
const HTTP_SERVER_REQUEST_BODY_SIZE_UNIT: &str = "By";

const HTTP_SERVER_RESPONSE_BODY_SIZE_METRIC: &str = "http.server.response.body.size";
const HTTP_SERVER_RESPONSE_BODY_SIZE_UNIT: &str = "By";

const NETWORK_PROTOCOL_NAME_LABEL: &str = "network.protocol.name";
const NETWORK_PROTOCOL_VERSION_LABEL: &str = "network.protocol.version";
const URL_SCHEME_LABEL: &str = "url.scheme";

const HTTP_REQUEST_METHOD_LABEL: &str = "http.request.method";
const HTTP_ROUTE_LABEL: &str = "http.route";
const HTTP_RESPONSE_STATUS_CODE_LABEL: &str = "http.response.status_code";

/// Trait for extracting custom attributes from HTTP requests.
///
/// Governance lives in `observability::metrics_extractor` — this is only the
/// pluggability point the upstream crate exposed.
pub trait RequestAttributeExtractor<B>: Clone + Send + Sync + 'static {
    fn extract_attributes(&self, req: &http::Request<B>) -> Vec<KeyValue>;
}

/// Trait for extracting custom attributes from HTTP responses.
pub trait ResponseAttributeExtractor<B>: Clone + Send + Sync + 'static {
    fn extract_attributes(&self, res: &http::Response<B>) -> Vec<KeyValue>;
}

/// Default implementation that extracts no attributes.
#[derive(Clone)]
pub struct NoOpExtractor;

impl<B> RequestAttributeExtractor<B> for NoOpExtractor {
    fn extract_attributes(&self, _req: &http::Request<B>) -> Vec<KeyValue> {
        vec![]
    }
}

impl<B> ResponseAttributeExtractor<B> for NoOpExtractor {
    fn extract_attributes(&self, _res: &http::Response<B>) -> Vec<KeyValue> {
        vec![]
    }
}

/// State scoped to the entire middleware Layer: the metrics instruments.
/// Holding them avoids extra access to the global meter, which sits behind a
/// RWLock.
struct HTTPMetricsLayerState {
    pub server_request_duration: Histogram<f64>,
    pub server_active_requests: UpDownCounter<i64>,
    pub server_request_body_size: Histogram<u64>,
    pub server_response_body_size: Histogram<u64>,
}

/// [`Service`] used by [`HTTPMetricsLayer`].
#[derive(Clone)]
pub struct HTTPMetricsService<S, ReqExt = NoOpExtractor, ResExt = NoOpExtractor> {
    state: Arc<HTTPMetricsLayerState>,
    request_extractor: ReqExt,
    response_extractor: ResExt,
    inner_service: S,
}

/// [`Layer`] which applies the OTEL HTTP server metrics middleware.
#[derive(Clone)]
pub struct HTTPMetricsLayer<ReqExt = NoOpExtractor, ResExt = NoOpExtractor> {
    state: Arc<HTTPMetricsLayerState>,
    request_extractor: ReqExt,
    response_extractor: ResExt,
}

pub struct HTTPMetricsLayerBuilder<ReqExt = NoOpExtractor, ResExt = NoOpExtractor> {
    meter: Option<Meter>,
    request_extractor: ReqExt,
    response_extractor: ResExt,
}

/// Error typedef, mirroring the upstream builder error surface.
pub struct Error {
    inner: String,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "config error: {}", self.inner)
    }
}

impl std::error::Error for Error {}

impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("red_metrics::Error").finish()
    }
}

/// `Result` typedef to use with the [`Error`] type.
pub type Result<T> = result::Result<T, Error>;

impl HTTPMetricsLayerBuilder {
    pub fn builder() -> Self {
        HTTPMetricsLayerBuilder {
            meter: None,
            request_extractor: NoOpExtractor,
            response_extractor: NoOpExtractor,
        }
    }
}

impl<ReqExt, ResExt> HTTPMetricsLayerBuilder<ReqExt, ResExt> {
    /// Set a request attribute extractor
    pub fn with_request_extractor<NewReqExt, B>(
        self,
        extractor: NewReqExt,
    ) -> HTTPMetricsLayerBuilder<NewReqExt, ResExt>
    where
        NewReqExt: RequestAttributeExtractor<B>,
    {
        HTTPMetricsLayerBuilder {
            meter: self.meter,
            request_extractor: extractor,
            response_extractor: self.response_extractor,
        }
    }

    /// Set a response attribute extractor
    pub fn with_response_extractor<NewResExt, B>(
        self,
        extractor: NewResExt,
    ) -> HTTPMetricsLayerBuilder<ReqExt, NewResExt>
    where
        NewResExt: ResponseAttributeExtractor<B>,
    {
        HTTPMetricsLayerBuilder {
            meter: self.meter,
            request_extractor: self.request_extractor,
            response_extractor: extractor,
        }
    }

    pub fn with_meter(mut self, meter: Meter) -> Self {
        self.meter = Some(meter);
        self
    }

    pub fn build(self) -> Result<HTTPMetricsLayer<ReqExt, ResExt>> {
        match self.meter {
            Some(meter) => Ok(HTTPMetricsLayer {
                state: Arc::from(Self::make_state(meter)),
                request_extractor: self.request_extractor,
                response_extractor: self.response_extractor,
            }),
            None => Err(Error {
                inner: String::from("no meter provided"),
            }),
        }
    }

    fn make_state(meter: Meter) -> HTTPMetricsLayerState {
        HTTPMetricsLayerState {
            server_request_duration: meter
                .f64_histogram(Cow::from(HTTP_SERVER_DURATION_METRIC))
                .with_description("Duration of HTTP server requests.")
                .with_unit(Cow::from(HTTP_SERVER_DURATION_UNIT))
                .with_boundaries(LIBRARY_DEFAULT_HTTP_SERVER_DURATION_BOUNDARIES.to_vec())
                .build(),
            server_active_requests: meter
                .i64_up_down_counter(Cow::from(HTTP_SERVER_ACTIVE_REQUESTS_METRIC))
                .with_description("Number of active HTTP server requests.")
                .with_unit(Cow::from(HTTP_SERVER_ACTIVE_REQUESTS_UNIT))
                .build(),
            server_request_body_size: meter
                .u64_histogram(HTTP_SERVER_REQUEST_BODY_SIZE_METRIC)
                .with_description("Size of HTTP server request bodies.")
                .with_unit(HTTP_SERVER_REQUEST_BODY_SIZE_UNIT)
                .build(),
            server_response_body_size: meter
                .u64_histogram(HTTP_SERVER_RESPONSE_BODY_SIZE_METRIC)
                .with_description("Size of HTTP server response bodies.")
                .with_unit(HTTP_SERVER_RESPONSE_BODY_SIZE_UNIT)
                .build(),
        }
    }
}

impl<S, ReqExt, ResExt> Layer<S> for HTTPMetricsLayer<ReqExt, ResExt>
where
    ReqExt: Clone,
    ResExt: Clone,
{
    type Service = HTTPMetricsService<S, ReqExt, ResExt>;

    fn layer(&self, service: S) -> Self::Service {
        HTTPMetricsService {
            state: self.state.clone(),
            request_extractor: self.request_extractor.clone(),
            response_extractor: self.response_extractor.clone(),
            inner_service: service,
        }
    }
}

/// ResponseFutureMetricsState holds request-scoped data for metrics and their attributes.
///
/// It lives inside the response future: data initialized or extracted from the
/// request before it is forwarded to the inner Service, plus values derived
/// from the response (status, duration).
#[derive(Clone)]
struct ResponseFutureMetricsState {
    // https://opentelemetry.io/docs/specs/semconv/http/http-metrics/#metric-httpserverrequestduration
    duration_start: Instant,
    // https://opentelemetry.io/docs/specs/semconv/http/http-metrics/#metric-httpserverrequestbodysize
    req_body_size: Option<u64>,
}

/// Request-derived metric labels built once per request in `call`.
///
/// Held in an `Option` so `poll` can move them out at completion (the future
/// is never polled again) instead of cloning on the hot path.
#[derive(Clone)]
struct RequestLabels {
    protocol_name_kv: KeyValue,
    protocol_version_kv: KeyValue,
    url_scheme_kv: KeyValue,
    method_kv: KeyValue,
    route_kv_opt: Option<KeyValue>,

    custom_request_attributes: Vec<KeyValue>,
}

pin_project! {
    /// Response [`Future`] for [`HTTPMetricsService`].
    pub struct HTTPMetricsResponseFuture<F, ResExt> {
        #[pin]
        inner_response_future: F,
        layer_state: Arc<HTTPMetricsLayerState>,
        metrics_state: ResponseFutureMetricsState,
        request_labels: Option<RequestLabels>,
        response_extractor: ResExt,
    }
}

impl<S, ReqBody, ResBody, ReqExt, ResExt> Service<http::Request<ReqBody>>
    for HTTPMetricsService<S, ReqExt, ResExt>
where
    S: Service<http::Request<ReqBody>, Response = http::Response<ResBody>>,
    ResBody: http_body::Body,
    ReqExt: RequestAttributeExtractor<ReqBody>,
    ResExt: ResponseAttributeExtractor<ResBody>,
{
    type Response = S::Response;
    type Error = S::Error;
    type Future = HTTPMetricsResponseFuture<S::Future, ResExt>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<result::Result<(), Self::Error>> {
        self.inner_service.poll_ready(cx)
    }

    fn call(&mut self, req: http::Request<ReqBody>) -> Self::Future {
        let duration_start = Instant::now();

        let headers = req.headers();
        let content_length = headers
            .get(http::header::CONTENT_LENGTH)
            .and_then(|value| value.to_str().ok()?.parse::<u64>().ok());

        let (protocol, version) = split_and_format_protocol_version(req.version());
        let protocol_name_kv = KeyValue::new(NETWORK_PROTOCOL_NAME_LABEL, protocol);
        let protocol_version_kv = KeyValue::new(NETWORK_PROTOCOL_VERSION_LABEL, version);

        let scheme = req.uri().scheme_str().unwrap_or("").to_string();
        let url_scheme_kv = KeyValue::new(URL_SCHEME_LABEL, scheme);

        let method = req.method().as_str().to_owned();
        let method_kv = KeyValue::new(HTTP_REQUEST_METHOD_LABEL, method);

        let mut route_kv_opt = None;
        if let Some(matched_path) = req.extensions().get::<MatchedPath>() {
            route_kv_opt = Some(KeyValue::new(
                HTTP_ROUTE_LABEL,
                matched_path.as_str().to_owned(),
            ));
        }

        // Extract custom request attributes
        let custom_request_attributes = self.request_extractor.extract_attributes(&req);

        self.state
            .server_active_requests
            .add(1, &[url_scheme_kv.clone(), method_kv.clone()]);

        HTTPMetricsResponseFuture {
            inner_response_future: self.inner_service.call(req),
            layer_state: self.state.clone(),
            metrics_state: ResponseFutureMetricsState {
                duration_start,
                req_body_size: content_length,
            },
            request_labels: Some(RequestLabels {
                protocol_name_kv,
                protocol_version_kv,
                url_scheme_kv,
                method_kv,
                route_kv_opt,
                custom_request_attributes,
            }),
            response_extractor: self.response_extractor.clone(),
        }
    }
}

impl<F, ResBody, E, ResExt> Future for HTTPMetricsResponseFuture<F, ResExt>
where
    F: Future<Output = result::Result<http::Response<ResBody>, E>>,
    ResBody: http_body::Body,
    ResExt: ResponseAttributeExtractor<ResBody>,
{
    type Output = F::Output;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.project();
        let response = ready!(this.inner_response_future.poll(cx))?;
        let status = response.status();

        // The future completes at Ready and is never polled again, so the
        // labels are moved out instead of cloned. A re-poll after Ready is a
        // caller contract violation; there is nothing left to record.
        let Some(labels) = this.request_labels.take() else {
            return Ready(Ok(response));
        };
        let RequestLabels {
            protocol_name_kv,
            protocol_version_kv,
            // Also consumed by the in-flight gauge decrement below — one clone
            // each is cheaper than keeping the whole label set alive.
            url_scheme_kv,
            method_kv,
            route_kv_opt,
            custom_request_attributes,
        } = labels;

        // Build base label set
        let mut label_superset = vec![
            protocol_name_kv,
            protocol_version_kv,
            url_scheme_kv.clone(),
            method_kv.clone(),
            KeyValue::new(HTTP_RESPONSE_STATUS_CODE_LABEL, i64::from(status.as_u16())),
        ];

        if let Some(route_kv) = route_kv_opt {
            label_superset.push(route_kv);
        }

        // Add custom request attributes
        label_superset.extend(custom_request_attributes);

        // Extract and add custom response attributes
        let custom_response_attributes = this.response_extractor.extract_attributes(&response);
        label_superset.extend(custom_response_attributes);

        this.layer_state.server_request_duration.record(
            this.metrics_state.duration_start.elapsed().as_secs_f64(),
            &label_superset,
        );

        if let Some(req_content_length) = this.metrics_state.req_body_size {
            this.layer_state
                .server_request_body_size
                .record(req_content_length, &label_superset);
        }

        // use same approach for `http.server.response.body.size` as hyper does to set content-length
        if let Some(resp_content_length) = response.body().size_hint().exact() {
            this.layer_state
                .server_response_body_size
                .record(resp_content_length, &label_superset);
        }

        this.layer_state
            .server_active_requests
            .add(-1, &[url_scheme_kv, method_kv]);

        Ready(Ok(response))
    }
}

fn split_and_format_protocol_version(http_version: http::Version) -> (String, String) {
    let version_str = match http_version {
        http::Version::HTTP_09 => "0.9",
        http::Version::HTTP_10 => "1.0",
        http::Version::HTTP_11 => "1.1",
        http::Version::HTTP_2 => "2.0",
        http::Version::HTTP_3 => "3.0",
        _ => "",
    };
    (String::from("http"), String::from(version_str))
}
