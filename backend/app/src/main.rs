// Lint ratchet: fixed to zero in non-test code; tests exempt (no allow-in-tests switch); CI -D warnings blocks regressions.
#![cfg_attr(
    not(test),
    warn(clippy::indexing_slicing, clippy::arithmetic_side_effects)
)]

use anyhow::Result;
use clap::Parser;
use std::env;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::signal;
use tracing::info;
use tracing_subscriber::{
    filter::{Directive, EnvFilter},
    layer::SubscriberExt,
    util::SubscriberInitExt,
};

use herald_api::WebhookEventProcessorImpl;
use herald_api::config::ApiConfig;
use herald_api::observability;
use herald_core::domain::billing::compensation::WebhookEventProcessor;
use herald_core::domain::points::{ExpirationService, GrantScheduler};
use herald_worker::IapReconciliationJob;
use herald_worker::OutboundDeliveryJob;
use herald_worker::PaymentAttemptExpiryJob;
use herald_worker::PaymentEventRetryJob;
use herald_worker::PointsQuotaExpirationJob;
use herald_worker::WorkerConfig;

#[derive(Parser, Debug)]
#[command(version, about, long_about = None)]
struct Args {
    /// Export OpenAPI JSON to the specified file and exit
    #[arg(long)]
    export_openapi: Option<PathBuf>,
}

#[tokio::main]
async fn main() -> Result<()> {
    // rustls cannot auto-select in this graph — install before any TLS use (OTLP/LDAP/IAP).
    herald_infra::crypto_provider::install_ring_crypto_provider();

    let args = Args::parse();

    if let Some(output_path) = args.export_openapi {
        return herald_api::export_openapi_to_file(&output_path);
    }

    let config_path = env::var("HERALD_CONFIG").unwrap_or("config/config.toml".to_owned());
    let config = ApiConfig::load(&config_path)?;

    // Meter provider always built (metrics on); traces layer only when `traces_enabled=true`
    // (baseline = off, P0 back-pressure mitigation). The tracer provider is spliced into the
    // handles so shutdown can flush it at exit.
    let mut handles = observability::build_meter_provider(&config.observability);
    let traces = observability::build_traces_layer(&config.observability);
    handles = handles.with_tracer_provider(traces.provider);

    // Honor RUST_LOG, else `server.log_level`; `=off` directives silence high-volume transport
    // crates (tracing-subscriber: more specific directives win).
    let env_filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new(config.server.log_level.clone()))
        .add_directive("hyper=off".parse::<Directive>().expect("static directive"))
        .add_directive("tonic=off".parse::<Directive>().expect("static directive"))
        .add_directive("h2=off".parse::<Directive>().expect("static directive"))
        .add_directive(
            "reqwest=off"
                .parse::<Directive>()
                .expect("static directive"),
        );

    // The traces layer is only composable on a bare `Registry`, and `fmt::Layer<S>` captures the
    // subscriber type at construction, so each arm builds its own fmt layer. Under the baseline
    // (`traces_enabled=false`) NOTHING is installed; branching here (rather than
    // `.with(Option<...>)`) makes the baseline structural, not a runtime toggle.
    match traces.layer {
        Some(otel_layer) => tracing_subscriber::registry()
            .with(otel_layer)
            .with(env_filter)
            .with(
                tracing_subscriber::fmt::layer()
                    .json()
                    .with_ansi(false)
                    .with_target(true)
                    .with_thread_ids(true)
                    .with_level(true)
                    .with_span_events(tracing_subscriber::fmt::format::FmtSpan::CLOSE),
            )
            .init(),
        None => tracing_subscriber::registry()
            .with(env_filter)
            .with(
                tracing_subscriber::fmt::layer()
                    .json()
                    .with_ansi(false)
                    .with_target(true)
                    .with_thread_ids(true)
                    .with_level(true)
                    .with_span_events(tracing_subscriber::fmt::format::FmtSpan::CLOSE),
            )
            .init(),
    }

    info!("Starting Herald Application");
    info!("Configuration loaded from: {}", config_path);
    info!("Bind address: {}", config.server.bind_address);
    info!("Frontend URL: {}", config.frontend.url);

    let state = herald_api::build_app_state(&config).await?;

    // Reuse AppState's points repository/service so the worker's GrantScheduler shares the API path's policy.
    let expiration_service = Arc::new(ExpirationService::new(state.points_repository.clone()));
    let invoice_repo = Arc::new(
        herald_core::infrastructure::billing::PostgresInvoiceRepository::new((*state.db).clone()),
    );

    let grant_scheduler = Arc::new(GrantScheduler::new(
        state.points_repository.clone(),
        state.points_service.clone(),
    ));
    let quota_expiration_job = Arc::new(PointsQuotaExpirationJob::new(grant_scheduler));

    let event_processor: Arc<dyn WebhookEventProcessor> =
        Arc::new(WebhookEventProcessorImpl::new(state.as_ref().clone()));

    // Shares the WebhookEventProcessor with WebhookCompensationJob — reprocess_event is idempotent at
    // webhook + business layers. batch_size mirrors the compensation page size; backoff aligns with
    // the sweep interval so a failed event retries on roughly the next run.
    let payment_event_retry_job = Arc::new(PaymentEventRetryJob::new(
        state.pool.clone(),
        event_processor.clone(),
        100,
        300,
        10,
    ));

    // [US-PA-004]: closes pending attempts whose expires_at has passed (e.g. unscanned WeChat QR orders).
    let payment_attempt_expiry_job = Arc::new(PaymentAttemptExpiryJob::new(Arc::new(
        herald_core::infrastructure::payment_attempt::PostgresPaymentAttemptRepository::new(
            state.db.clone(),
            state.pool.clone(),
        ),
    )));

    // IAP reconciliation (support-iap §4.1/§5.1): Apple notification-history compensation +
    // getAllSubscriptionStatuses drift fallback, Google lifecycle polling. Per-provider intervals
    // size the lookback windows (1800s/900s defaults).
    let apple_interval_secs = std::env::var("WORKER_IAP_APPLE_INTERVAL_SECS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(1800);
    let google_interval_secs = std::env::var("WORKER_IAP_GOOGLE_INTERVAL_SECS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(900);
    let iap_reconciliation_job = Arc::new(IapReconciliationJob::new(
        state.pool.clone(),
        event_processor.clone(),
        apple_interval_secs,
        google_interval_secs,
    ));

    // Outbound-webhook delivery sweep: the only delivery path for subscription event push. Tuning
    // comes from [webhook_delivery] in ApiConfig — new parameters go to TOML.
    let webhook_delivery_cfg = config.webhook_delivery;
    // Fail fast on nonsensical tuning: zero sweep interval panics tokio's interval, zero concurrency
    // deadlocks the delivery loop, non-positive limits fail every sweep.
    let wd_invalid = [
        (
            "sweep_interval_secs",
            webhook_delivery_cfg.sweep_interval_secs as i64,
        ),
        ("realms_per_tick", webhook_delivery_cfg.realms_per_tick),
        ("batch_per_realm", webhook_delivery_cfg.batch_per_realm),
        (
            "http_concurrency",
            webhook_delivery_cfg.http_concurrency as i64,
        ),
        (
            "http_timeout_secs",
            webhook_delivery_cfg.http_timeout_secs as i64,
        ),
        ("backoff_base_secs", webhook_delivery_cfg.backoff_base_secs),
        ("backoff_max_secs", webhook_delivery_cfg.backoff_max_secs),
        (
            "pause_threshold",
            webhook_delivery_cfg.pause_threshold as i64,
        ),
    ]
    .into_iter()
    .find(|&(_, value)| value < 1);
    if let Some((name, value)) = wd_invalid {
        anyhow::bail!(
            "[webhook_delivery].{name} = {value}: all webhook delivery tuning values must be >= 1"
        );
    }
    let outbound_delivery_job = Arc::new(OutboundDeliveryJob::new(
        state.pool.clone(),
        webhook_delivery_cfg,
    ));

    info!("Starting API server on {}", config.server.bind_address);
    let api_config = config.clone();
    let api_state = state.clone();
    let api_handle =
        tokio::spawn(async move { herald_api::start_server(api_state, api_config).await });

    info!("Starting Worker service");
    let mut worker_config = WorkerConfig::new(expiration_service, invoice_repo, state.pool.clone())
        .with_event_processor(event_processor)
        .with_quota_expiration(quota_expiration_job)
        .with_payment_attempt_expiry(payment_attempt_expiry_job)
        .with_payment_event_retry(payment_event_retry_job)
        .with_iap_reconciliation(iap_reconciliation_job)
        .with_outbound_delivery(
            outbound_delivery_job,
            webhook_delivery_cfg.sweep_interval_secs,
        );
    worker_config.scim_outbound = Some(Arc::new(herald_worker::ScimOutboundJob::new(
        state.pool.clone(),
        state.jwt_secret.clone(),
        state.outbound_scim_config.clone(),
        state.browser_token_service.clone(),
    )));
    let worker_handle = herald_worker::start(worker_config)?;

    tokio::select! {
        result = api_handle => {
            match result {
                Ok(Ok(())) => info!("API server completed successfully"),
                Ok(Err(e)) => info!("API server exited with error: {:?}", e),
                Err(e) => info!("API server task failed: {:?}", e),
            }
        }
        result = worker_handle.wait() => {
            match result {
                Ok(()) => info!("Worker completed successfully"),
                Err(e) => info!("Worker exited with error: {:?}", e),
            }
        }
        _ = shutdown_signal() => {
            info!("Received shutdown signal");
        }
    }

    // Flush + shut down OTel providers; never panics — a failing exporter cannot crash the process on exit.
    observability::shutdown(handles);

    info!("Herald Application shutdown complete");
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        signal::ctrl_c()
            .await
            .expect("failed to install Ctrl+C handler");
    };

    #[cfg(unix)]
    let terminate = async {
        signal::unix::signal(signal::unix::SignalKind::terminate())
            .expect("failed to install signal handler")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {
            info!("Received Ctrl+C");
        }
        _ = terminate => {
            info!("Received SIGTERM");
        }
    }
}
