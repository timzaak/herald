//! OTel bootstrap: explicit construction, no import-time side effects. Baseline
//! (`traces_enabled=false`) installs no traces layer (back-pressure mitigation); only
//! `service.name` is ever emitted — no PII, raw paths, or SQL in spans/labels.
//! OTLP/HTTP only; endpoints are the full signal path (`/v1/traces`, `/v1/metrics`),
//! since `with_endpoint(...)` does not append signal paths automatically.

pub mod metrics_extractor;
pub mod red_metrics;

use std::time::Duration;

use opentelemetry::global;
use opentelemetry::trace::TracerProvider;
use opentelemetry_otlp::{MetricExporter, Protocol, SpanExporter, WithExportConfig};
use opentelemetry_sdk::metrics::{PeriodicReader, SdkMeterProvider};
use opentelemetry_sdk::resource::Resource;
use opentelemetry_sdk::trace::SdkTracerProvider;
use tracing_subscriber::Layer;

use crate::config::ObservabilityConfig;

/// Providers that must be flushed at graceful shutdown; either may be `None` (baseline).
#[derive(Default)]
pub struct ObservabilityHandles {
    pub(crate) tracer_provider: Option<SdkTracerProvider>,
    pub(crate) meter_provider: Option<SdkMeterProvider>,
}

impl ObservabilityHandles {
    /// Cross-crate merge point used by `main.rs`; no-op under the baseline (provider is `None`).
    pub fn with_tracer_provider(mut self, provider: Option<SdkTracerProvider>) -> Self {
        self.tracer_provider = provider;
        self
    }
}

/// `layer: None` = baseline (no traces installed); build failures degrade to `None` so the process still starts.
pub struct TracesLayer {
    pub layer: Option<TracingOpenTelemetryLayer>,
    pub provider: Option<SdkTracerProvider>,
}

pub type TracingOpenTelemetryLayer =
    Box<dyn Layer<tracing_subscriber::Registry> + Send + Sync + 'static>;

/// Metrics are always on; registers the provider globally so `global::meter` resolves here.
pub fn build_meter_provider(cfg: &ObservabilityConfig) -> ObservabilityHandles {
    let metrics_endpoint = format!("{}/v1/metrics", cfg.otlp_endpoint.trim_end_matches('/'));

    let exporter = match MetricExporter::builder()
        .with_http()
        .with_endpoint(&metrics_endpoint)
        .with_protocol(Protocol::HttpBinary)
        .build()
    {
        Ok(exporter) => exporter,
        Err(e) => {
            tracing::error!(
                error = %e,
                endpoint = %metrics_endpoint,
                "failed to build OTLP/HTTP metric exporter; metrics degraded (no export)"
            );
            return ObservabilityHandles::default();
        }
    };

    let reader = PeriodicReader::builder(exporter)
        .with_interval(Duration::from_secs(cfg.metrics_export_interval_secs))
        .build();

    let provider = SdkMeterProvider::builder().with_reader(reader).build();

    // Register globally so the vendored RED middleware / global::meter(...) resolve here.
    global::set_meter_provider(provider.clone());

    ObservabilityHandles {
        tracer_provider: None,
        meter_provider: Some(provider),
    }
}

/// Baseline (`traces_enabled=false`) installs nothing; build failures log `error!` and return
/// `None` so the process still starts. The resource carries only `service.name`.
pub fn build_traces_layer(cfg: &ObservabilityConfig) -> TracesLayer {
    if !cfg.traces_enabled {
        return TracesLayer {
            layer: None,
            provider: None,
        };
    }

    let traces_endpoint = format!("{}/v1/traces", cfg.otlp_endpoint.trim_end_matches('/'));

    let span_exporter = match SpanExporter::builder()
        .with_http()
        .with_endpoint(&traces_endpoint)
        .with_protocol(Protocol::HttpBinary)
        .build()
    {
        Ok(exporter) => exporter,
        Err(e) => {
            tracing::error!(
                error = %e,
                endpoint = %traces_endpoint,
                "failed to build OTLP/HTTP span exporter; traces layer not installed (baseline preserved)"
            );
            return TracesLayer {
                layer: None,
                provider: None,
            };
        }
    };

    let resource = Resource::builder()
        .with_service_name(cfg.service_name.clone())
        .build();

    let provider = SdkTracerProvider::builder()
        .with_resource(resource)
        .with_batch_exporter(span_exporter)
        .build();

    // `tracing_opentelemetry::layer()` needs a tracer; `.tracer(...)` shares the provider.
    let tracer = provider.tracer(cfg.service_name.clone());

    let layer: TracingOpenTelemetryLayer =
        Box::new(tracing_opentelemetry::layer().with_tracer(tracer));

    TracesLayer {
        layer: Some(layer),
        provider: Some(provider),
    }
}

/// Never panics; provider errors are logged and swallowed. Tracer shuts down before meter:
/// its BatchSpanProcessor may emit self-diagnostic metrics, so the meter provider must outlive it.
pub fn shutdown(handles: ObservabilityHandles) {
    if let Some(tracer_provider) = handles.tracer_provider
        && let Err(e) = tracer_provider.shutdown()
    {
        tracing::warn!(error = %e, "tracer provider shutdown error (ignored)");
    }
    if let Some(meter_provider) = handles.meter_provider
        && let Err(e) = meter_provider.shutdown()
    {
        tracing::warn!(error = %e, "meter provider shutdown error (ignored)");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ObservabilityConfig;

    /// WHY: baseline deployments must never install a traces layer — no span may leave
    /// the process (the primary back-pressure mitigation).
    #[test]
    fn observability_build_traces_layer_returns_none_when_traces_disabled() {
        let baseline = ObservabilityConfig::default();
        // Defensive: a flipped default would break every downstream isolation assumption.
        assert!(
            !baseline.traces_enabled,
            "baseline ObservabilityConfig must default to traces_enabled=false"
        );

        let layer = build_traces_layer(&baseline);
        assert!(
            layer.layer.is_none(),
            "baseline cfg must produce no traces layer (traces never leave the process)"
        );
        assert!(
            layer.provider.is_none(),
            "baseline cfg must produce no tracer provider (nothing to flush at shutdown)"
        );
    }

    /// WHY: with traces enabled the function must reach exporter construction, not the
    /// baseline short-circuit; the build may still degrade to `None` (no live collector).
    #[test]
    fn observability_build_traces_layer_enabled_does_not_panic() {
        let cfg = ObservabilityConfig {
            traces_enabled: true,
            ..ObservabilityConfig::default()
        };
        // Direct call (no catch_unwind — SDK providers are not UnwindSafe): a panic fails the test.
        let _layer = build_traces_layer(&cfg);
    }

    /// WHY: shutdown runs on the process exit path — a panic would crash graceful exit
    /// and mask the real exit code; the contract is never-panic even with providers `None`.
    #[test]
    fn observability_shutdown_does_not_panic() {
        let cfg = ObservabilityConfig::default();

        let handles = build_meter_provider(&cfg);
        assert!(
            handles.tracer_provider.is_none(),
            "baseline build_meter_provider must not build a tracer provider"
        );
        shutdown(handles);

        shutdown(ObservabilityHandles::default());
    }
}
