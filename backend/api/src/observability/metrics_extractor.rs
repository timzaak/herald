//! RED metrics extractor: the governance authority for custom RED labels. The library already
//! emits the low-cardinality semconv set (`http.route` template, method, status, scheme); this
//! extractor adds only `error.type` on 5xx and reads nothing but `Response::status()` — no
//! headers, body, URI, or extensions ever reach labels.

use axum::http::{Request, Response};
use opentelemetry::{KeyValue, Value};
// Vendored RED middleware traits (see red_metrics.rs — tower-otel-http-metrics is gone).
use crate::observability::red_metrics::{RequestAttributeExtractor, ResponseAttributeExtractor};

const ERROR_TYPE_LABEL: &str = "error.type";

/// Fixed coarse value: keeps cardinality low; exact codes already live on `http.response.status_code`.
const ERROR_TYPE_SERVER_ERROR: &str = "server_error";

/// Whitelist authority for RED labels: adds only `error.type` on 5xx, nothing else.
#[derive(Clone, Default, Debug)]
pub struct RedAttributeExtractor;

impl RedAttributeExtractor {
    pub fn new() -> Self {
        Self
    }
}

impl<B> RequestAttributeExtractor<B> for RedAttributeExtractor {
    /// Empty: the library already emits the request-side whitelist (route template, method, scheme).
    fn extract_attributes(&self, _req: &Request<B>) -> Vec<KeyValue> {
        Vec::new()
    }
}

impl<B> ResponseAttributeExtractor<B> for RedAttributeExtractor {
    /// Adds `error.type = "server_error"` only on 5xx; omitted below 500 (OTel convention: omit rather than emit a sentinel).
    fn extract_attributes(&self, res: &Response<B>) -> Vec<KeyValue> {
        let status = res.status().as_u16();
        if status >= 500 {
            vec![KeyValue::new(
                ERROR_TYPE_LABEL,
                Value::from(ERROR_TYPE_SERVER_ERROR),
            )]
        } else {
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WHY: governance is a closed allow-list; a presence-only check would not catch a
    /// second label being added later. Asserts the key set is exactly `{error.type}` on 5xx
    /// and `{}` below, with decoy Authorization/X-Email headers proving headers cannot leak.
    #[test]
    fn red_extractor_response_allow_list_is_exactly_error_type_on_5xx() {
        let extractor = RedAttributeExtractor::new();

        for code in [500u16, 501, 502, 503, 504, 599] {
            let res = axum::http::Response::builder()
                .status(code)
                .header("authorization", "Bearer response-leak-decoy")
                .header("x-email", "ops@example.com")
                .body(())
                .unwrap();
            let attrs = ResponseAttributeExtractor::extract_attributes(&extractor, &res);
            let keys: std::collections::HashSet<&str> =
                attrs.iter().map(|kv| kv.key.as_str()).collect();
            assert_eq!(
                keys,
                std::collections::HashSet::from([ERROR_TYPE_LABEL]),
                "status {code}: response allow-list must be exactly {{error.type}}, got {keys:?}"
            );
            assert_eq!(attrs[0].value.as_str(), ERROR_TYPE_SERVER_ERROR);
        }

        for code in [
            100u16, 200, 201, 204, 301, 302, 304, 400, 401, 403, 404, 409, 422, 451,
        ] {
            let res = axum::http::Response::builder()
                .status(code)
                .header("authorization", "Bearer response-leak-decoy")
                .body(())
                .unwrap();
            let attrs = ResponseAttributeExtractor::extract_attributes(&extractor, &res);
            assert!(
                attrs.is_empty(),
                "status {code}: non-5xx response must emit NO extractor attribute, got {attrs:?}"
            );
        }
    }

    /// WHY: governance is structural — the request extractor must read nothing, so no input
    /// variation can widen the output. Crams every sensitive surface (token, email, raw path
    /// with a secret, user/realm headers) and asserts the output set is empty.
    #[test]
    fn red_extractor_request_allow_list_is_empty_across_all_sensitive_surfaces() {
        let extractor = RedAttributeExtractor::new();

        // `MatchedPath` has no public constructor outside axum's request flow; irrelevant
        // here — the extractor reads nothing from extensions either way.
        let req = axum::http::Request::builder()
            .method("POST")
            .uri("/api/points/realm-123-secret/consume?token=leaked-token&email=user@example.com")
            .header("authorization", "Bearer leaked-token")
            .header("x-email", "user@example.com")
            .header("x-user-id", "user-456")
            .header("x-realm-id", "realm-123-secret")
            .header("x-request-id", "req-abc-123")
            .body(())
            .unwrap();

        let attrs = RequestAttributeExtractor::extract_attributes(&extractor, &req);
        assert!(
            attrs.is_empty(),
            "request extractor allow-list must be the empty set regardless of \
             token/email/user_id/realmId/raw-path in the request; got {attrs:?}"
        );
    }
}

// request_id span-field unit tests: the production `make_span_with` closure in
// server/mod.rs is inline and the scenario-test router bypasses the ServiceBuilder
// chain, so these build the layer directly. The helper must stay in lock-step.
#[cfg(test)]
mod request_id_span_tests {
    use axum::http::Request;
    use std::sync::{Arc, Mutex};
    use tracing_subscriber::fmt::MakeWriter;
    use tracing_subscriber::layer::SubscriberExt;

    const REQUEST_ID_HEADER: axum::http::HeaderName =
        axum::http::HeaderName::from_static("x-request-id");

    /// Standalone reproduction of the production `make_span_with` closure (server/mod.rs);
    /// kept in lock-step — if that closure changes shape, update this together. Invoked
    /// directly because `TraceLayer` needs a `Clone` body, which `axum::body::Body` is not.
    fn make_request_span<B>(request: &Request<B>) -> tracing::Span {
        let request_id = request
            .headers()
            .get(&REQUEST_ID_HEADER)
            .and_then(|v| v.to_str().ok())
            .filter(|s| !s.is_empty())
            .unwrap_or("-")
            .to_owned();
        let method = request.method().as_str();
        let route = request
            .extensions()
            .get::<axum::extract::MatchedPath>()
            .map(|m| m.as_str().to_owned())
            .unwrap_or_else(|| "UNMATCHED".to_owned());
        tracing::info_span!(
            "http.request",
            method = method,
            http.route = %route,
            request_id = %request_id,
        )
    }

    /// Minimal in-memory `MakeWriter` (tracing-subscriber's `MockMakeWriter` isn't exported in 0.3.x).
    #[derive(Clone)]
    struct BufWriter(Arc<Mutex<Vec<u8>>>);

    impl BufWriter {
        fn new() -> Self {
            Self(Arc::new(Mutex::new(Vec::new())))
        }
        fn take_string(&self) -> String {
            let mut g = self.0.lock().expect("buf writer mutex poisoned");
            String::from_utf8(std::mem::take(&mut *g)).expect("captured log is utf8")
        }
    }

    impl std::io::Write for BufWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0
                .lock()
                .expect("buf writer mutex poisoned")
                .extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl<'a> MakeWriter<'a> for BufWriter {
        type Writer = BufWriter;
        fn make_writer(&'a self) -> Self::Writer {
            self.clone()
        }
    }

    /// WHY: request_id is the primary ops correlation key; if the span closure stops
    /// recording it (or reads the wrong header), every log line silently loses its join key.
    #[test]
    fn request_id_written_to_span_field() {
        let captured = drive_request_through_baseline_subscriber("req-abc-123");
        assert!(
            captured.contains("\"request_id\":\"req-abc-123\""),
            "captured log must carry the request_id span field; got: {captured}"
        );
    }

    /// WHY: the traces-off baseline is only safe if ops correlation survives it —
    /// request_id must still reach the local JSON log while no trace_id/span_id is emitted.
    #[test]
    fn request_id_present_in_json_log_when_traces_off() {
        let captured = drive_request_through_baseline_subscriber("req-baseline-789");
        assert!(
            captured.contains("\"request_id\":\"req-baseline-789\""),
            "baseline (traces off): request_id MUST still reach the JSON log; got: {captured}"
        );
        assert!(
            !captured.contains("\"trace_id\""),
            "baseline (traces off): no trace_id may be emitted; got: {captured}"
        );
        assert!(
            !captured.contains("\"span_id\""),
            "baseline (traces off): no OTel span_id may be emitted either; got: {captured}"
        );
    }

    /// Installs a fmt-JSON-only subscriber (baseline shape), emits one event inside the
    /// span so the fmt layer flushes its fields, and returns the captured JSON.
    fn drive_request_through_baseline_subscriber(request_id_value: &str) -> String {
        let buf = BufWriter::new();

        let subscriber = tracing_subscriber::registry().with(
            tracing_subscriber::fmt::layer()
                .json()
                .with_writer(buf.clone()),
        );

        let req = axum::http::Request::builder()
            .method("GET")
            .uri("/api/points/realm-1/consume")
            .header(REQUEST_ID_HEADER, request_id_value)
            .body(())
            .unwrap();

        {
            let dispatch = tracing::Dispatch::new(subscriber);
            let _guard = tracing::dispatcher::set_default(&dispatch);
            let span = make_request_span(&req);
            let _enter = span.enter();
            tracing::info!("request handled");
        }

        buf.take_string()
    }
}
