// Lint ratchet: fixed to zero in non-test code; tests exempt (no allow-in-tests switch); CI -D warnings blocks regressions.
#![cfg_attr(
    not(test),
    warn(clippy::indexing_slicing, clippy::arithmetic_side_effects)
)]

pub mod jobs;

use anyhow::Result;
use std::sync::Arc;
use std::time::Duration;
use tokio::task::JoinHandle;
use tracing::info;

use herald_core::domain::billing::compensation::WebhookEventProcessor;
use herald_core::domain::billing::invoice::InvoiceRepository;
use herald_core::domain::points::ExpirationService;
use herald_core::infrastructure::points::PostgresPointsRepository;
use sqlx::PgPool;

use jobs::iap_reconciliation_job::panic_payload_downcast;

pub use jobs::IapReconciliationJob;
pub use jobs::InvoiceOverdueJob;
pub use jobs::OutboundDeliveryJob;
pub use jobs::PaymentAttemptExpiryJob;
pub use jobs::PaymentEventRetryJob;
pub use jobs::PointsExpirationJob;
pub use jobs::PointsQuotaExpirationJob;
pub use jobs::ScimOutboundJob;
pub use jobs::WebhookCompensationJob;

#[derive(Clone)]
pub struct WorkerConfig<R>
where
    R: InvoiceRepository,
{
    pub expiration_service: Arc<ExpirationService<PostgresPointsRepository>>,
    pub invoice_repo: Arc<R>,
    pub pg_pool: PgPool,
    pub expiration_interval_secs: u64,
    pub event_processor: Option<Arc<dyn WebhookEventProcessor>>,
    /// Webhook compensation interval (also its lookback window), seconds.
    pub compensation_interval_secs: u64,
    /// Hygiene only, NOT a correctness boundary: a lapsed-but-unswept entitlement contributes
    /// nothing to availability; the sweep just keeps the active set small.
    pub quota_expiration: Option<Arc<PointsQuotaExpirationJob>>,
    pub quota_expiration_interval_secs: u64,
    /// Correctness boundary: backstop guaranteeing a webhook the API failed to process is
    /// eventually re-run, so a cancel/expire/refund can never permanently miss its role revoke.
    pub payment_event_retry: Option<Arc<PaymentEventRetryJob>>,
    pub payment_event_retry_interval_secs: u64,
    /// Closes pending payment attempts whose `expires_at` passed ([US-PA-004]).
    pub payment_attempt_expiry: Option<Arc<PaymentAttemptExpiryJob>>,
    /// Apple notification-history compensation + Google lifecycle polling; carries its own
    /// Apple/Google intervals for lookback sizing.
    pub iap_reconciliation: Option<Arc<IapReconciliationJob>>,
    pub iap_reconciliation_interval_secs: u64,
    /// The only delivery path (API never sends inline); interval from `[webhook_delivery]
    /// sweep_interval_secs` (default 10s), which bounds the first-delivery latency contract.
    pub scim_outbound: Option<Arc<ScimOutboundJob>>,
    pub outbound_delivery: Option<Arc<OutboundDeliveryJob>>,
    pub outbound_delivery_interval_secs: u64,
}

impl<R> WorkerConfig<R>
where
    R: InvoiceRepository,
{
    pub fn new(
        expiration_service: Arc<ExpirationService<PostgresPointsRepository>>,
        invoice_repo: Arc<R>,
        pg_pool: PgPool,
    ) -> Self {
        // TODO: read from AppConfig instead of env vars; the 1h default means up to 1h lazy-expiry window.
        let expiration_interval_secs = std::env::var("WORKER_EXPIRATION_INTERVAL_SECS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(3600);
        let compensation_interval_secs = std::env::var("WORKER_COMPENSATION_INTERVAL_SECS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(1800);
        let quota_expiration_interval_secs = std::env::var("WORKER_QUOTA_EXPIRATION_INTERVAL_SECS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(300);
        // 300s, tighter than the 30-min compensation job, to limit the revoke-grant gap.
        let payment_event_retry_interval_secs =
            std::env::var("WORKER_PAYMENT_EVENT_RETRY_INTERVAL_SECS")
                .ok()
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(300);
        // 1800s Apple / 900s Google defaults, well within the providers' ~30-day retention.
        let iap_reconciliation_interval_secs =
            std::env::var("WORKER_IAP_RECONCILIATION_INTERVAL_SECS")
                .ok()
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(1800);
        Self {
            expiration_service,
            invoice_repo,
            pg_pool,
            expiration_interval_secs,
            event_processor: None,
            compensation_interval_secs,
            quota_expiration: None,
            quota_expiration_interval_secs,
            payment_event_retry: None,
            payment_event_retry_interval_secs,
            payment_attempt_expiry: None,
            iap_reconciliation: None,
            iap_reconciliation_interval_secs,
            scim_outbound: None,
            outbound_delivery: None,
            outbound_delivery_interval_secs: 10,
        }
    }

    pub fn with_event_processor(mut self, processor: Arc<dyn WebhookEventProcessor>) -> Self {
        self.event_processor = Some(processor);
        self
    }

    /// Hygiene-only job; correctness is not gated on timely firing.
    pub fn with_quota_expiration(mut self, job: Arc<PointsQuotaExpirationJob>) -> Self {
        self.quota_expiration = Some(job);
        self
    }

    /// Correctness-boundary job (default 300s): missed payment events are eventually re-run.
    pub fn with_payment_event_retry(mut self, job: Arc<PaymentEventRetryJob>) -> Self {
        self.payment_event_retry = Some(job);
        self
    }

    /// Runs on the main background interval.
    pub fn with_payment_attempt_expiry(mut self, job: Arc<PaymentAttemptExpiryJob>) -> Self {
        self.payment_attempt_expiry = Some(job);
        self
    }

    /// Fired on `iap_reconciliation_interval_secs` (default 1800s); Apple/Google lookback windows
    /// are sized by the job's own intervals (decision A5).
    pub fn with_iap_reconciliation(mut self, job: Arc<IapReconciliationJob>) -> Self {
        self.iap_reconciliation = Some(job);
        self
    }

    /// Interval passed by the caller so the env-driven `new()` stays untouched.
    pub fn with_outbound_delivery(
        mut self,
        job: Arc<OutboundDeliveryJob>,
        interval_secs: u64,
    ) -> Self {
        self.outbound_delivery = Some(job);
        self.outbound_delivery_interval_secs = interval_secs;
        self
    }
}

pub struct WorkerService<R>
where
    R: InvoiceRepository,
{
    config: WorkerConfig<R>,
}

impl<R> WorkerService<R>
where
    R: InvoiceRepository + 'static,
{
    pub fn new(config: WorkerConfig<R>) -> Self {
        Self { config }
    }

    pub fn start(self) -> Result<WorkerHandle> {
        let expiration_service = self.config.expiration_service.clone();
        let invoice_repo = self.config.invoice_repo.clone();
        let pg_pool = self.config.pg_pool.clone();
        let expiration_interval = Duration::from_secs(self.config.expiration_interval_secs);
        let compensation_interval = Duration::from_secs(self.config.compensation_interval_secs);
        let event_processor = self.config.event_processor.clone();
        let compensation_lookback_secs = self.config.compensation_interval_secs;
        let quota_expiration = self.config.quota_expiration.clone();
        let quota_expiration_interval =
            Duration::from_secs(self.config.quota_expiration_interval_secs);
        let payment_event_retry = self.config.payment_event_retry.clone();
        let payment_event_retry_interval =
            Duration::from_secs(self.config.payment_event_retry_interval_secs);
        let iap_reconciliation = self.config.iap_reconciliation.clone();
        let iap_reconciliation_interval =
            Duration::from_secs(self.config.iap_reconciliation_interval_secs);
        let payment_attempt_expiry = self.config.payment_attempt_expiry.clone();
        let scim = self.config.scim_outbound.clone();
        let outbound_delivery = self.config.outbound_delivery.clone();
        let outbound_delivery_interval =
            Duration::from_secs(self.config.outbound_delivery_interval_secs);

        let handle = tokio::spawn(async move {
            Self::worker_loop(
                expiration_service,
                invoice_repo,
                pg_pool,
                expiration_interval,
                compensation_interval,
                event_processor,
                compensation_lookback_secs,
                quota_expiration,
                quota_expiration_interval,
                payment_event_retry,
                payment_event_retry_interval,
                iap_reconciliation,
                iap_reconciliation_interval,
                payment_attempt_expiry,
                scim,
                outbound_delivery,
                outbound_delivery_interval,
            )
            .await
        });

        Ok(WorkerHandle { handle })
    }

    #[allow(clippy::too_many_arguments)]
    async fn worker_loop(
        expiration_service: Arc<ExpirationService<PostgresPointsRepository>>,
        invoice_repo: Arc<R>,
        pg_pool: PgPool,
        expiration_interval: Duration,
        compensation_interval: Duration,
        event_processor: Option<Arc<dyn WebhookEventProcessor>>,
        compensation_lookback_secs: u64,
        quota_expiration: Option<Arc<PointsQuotaExpirationJob>>,
        quota_expiration_interval: Duration,
        payment_event_retry: Option<Arc<PaymentEventRetryJob>>,
        payment_event_retry_interval: Duration,
        iap_reconciliation: Option<Arc<IapReconciliationJob>>,
        iap_reconciliation_interval: Duration,
        payment_attempt_expiry: Option<Arc<PaymentAttemptExpiryJob>>,
        scim: Option<Arc<ScimOutboundJob>>,
        outbound_delivery: Option<Arc<OutboundDeliveryJob>>,
        outbound_delivery_interval: Duration,
    ) {
        info!("Starting worker service");

        let expiration_job = Arc::new(PointsExpirationJob::new(expiration_service));
        let invoice_overdue_job = Arc::new(InvoiceOverdueJob::new(invoice_repo));

        let compensation_job = event_processor.map(|processor| {
            Arc::new(WebhookCompensationJob::new(
                pg_pool.clone(),
                processor,
                compensation_lookback_secs,
            ))
        });

        let mut expiration_timer = tokio::time::interval(expiration_interval);
        let mut compensation_timer = tokio::time::interval(if compensation_job.is_some() {
            compensation_interval
        } else {
            Duration::MAX
        });
        // Parked at Duration::MAX when no job is attached so the arm never fires.
        let mut quota_expiration_timer = tokio::time::interval(if quota_expiration.is_some() {
            quota_expiration_interval
        } else {
            Duration::MAX
        });
        let mut payment_event_retry_timer =
            tokio::time::interval(if payment_event_retry.is_some() {
                payment_event_retry_interval
            } else {
                Duration::MAX
            });
        let mut iap_reconciliation_timer = tokio::time::interval(if iap_reconciliation.is_some() {
            iap_reconciliation_interval
        } else {
            Duration::MAX
        });
        let mut scim_timer = tokio::time::interval(
            scim.as_ref()
                .map(|job| Duration::from_secs(job.config.sweep_interval_secs.max(1)))
                .unwrap_or(Duration::MAX),
        );
        scim_timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut outbound_delivery_timer = tokio::time::interval(if outbound_delivery.is_some() {
            outbound_delivery_interval
        } else {
            Duration::MAX
        });

        loop {
            tokio::select! {
                _ = scim_timer.tick(), if scim.is_some() => {
                    if let Some(job) = scim.clone() {
                        let retry = job.clone();
                        Self::run_job_tick("assignment_revocations", async move { retry.retry_revocations().await }).await;
                        Self::run_job_tick("outbound_scim", async move { job.run_batch(50).await })
                            .await;
                    }
                }
                _ = expiration_timer.tick() => {
                    info!("Running background jobs...");

                    if let Some(summary) = Self::run_job_tick(
                        "points_expiration",
                        {
                            let job = expiration_job.clone();
                            async move { job.run().await }
                        },
                    )
                    .await
                    {
                        info!(
                            expired_count = summary.expired_count,
                            total_expired = summary.total_expired,
                            "Points expiration completed"
                        );
                    }

                    if let Some(result) = Self::run_job_tick(
                        "invoice_overdue",
                        {
                            let job = invoice_overdue_job.clone();
                            async move { job.run().await }
                        },
                    )
                    .await
                    {
                        info!(
                            candidates = result.candidates,
                            marked = result.marked,
                            errors = result.errors,
                            "Invoice overdue marking completed"
                        );
                    }

                    if let Some(job) = payment_attempt_expiry.clone()
                        && let Some(expired) =
                            Self::run_job_tick("payment_attempt_expiry", async move {
                                job.run().await
                            })
                            .await
                        {
                            info!(expired, "Payment attempt expiry marking completed");
                        }
                }

                _ = compensation_timer.tick(), if compensation_job.is_some() => {
                    if let Some(job) = compensation_job.clone()
                        && let Some(result) = Self::run_job_tick(
                            "webhook_compensation",
                            async move { job.run().await },
                        )
                        .await
                        {
                            info!(
                                realms_scanned = result.realms_scanned,
                                events_fetched = result.events_fetched,
                                events_compensated = result.events_compensated,
                                events_failed = result.events_failed,
                                "Webhook compensation completed"
                            );
                        }
                }

                // Hygiene only — not a correctness boundary.
                _ = quota_expiration_timer.tick(), if quota_expiration.is_some() => {
                    if let Some(job) = quota_expiration.clone()
                        && let Some(summary) = Self::run_job_tick(
                            "points_quota_expiration",
                            async move { job.run().await },
                        )
                        .await
                        {
                            info!(
                                expired_count = summary.expired_count,
                                "Points quota-entitlement expiry cleanup completed"
                            );
                        }
                }

                // Correctness boundary — missed payment events are eventually re-run.
                _ = payment_event_retry_timer.tick(), if payment_event_retry.is_some() => {
                    if let Some(job) = payment_event_retry.clone()
                        && let Some(stats) = Self::run_job_tick(
                            "payment_event_retry",
                            async move { job.run().await },
                        )
                        .await
                        {
                            info!(
                                scanned = stats.scanned,
                                reprocessed = stats.reprocessed,
                                failed = stats.failed,
                                "Payment event retry sweep completed"
                            );
                        }
                }

                _ = iap_reconciliation_timer.tick(), if iap_reconciliation.is_some() => {
                    if let Some(job) = iap_reconciliation.clone()
                        && let Some(stats) = Self::run_job_tick(
                            "iap_reconciliation",
                            async move { job.run().await },
                        )
                        .await
                        {
                            info!(
                                realms_scanned = stats.realms_scanned,
                                apple_notifications_fetched = stats.apple_notifications_fetched,
                                apple_replayed = stats.apple_replayed,
                                apple_failed = stats.apple_failed,
                                google_tokens_polled = stats.google_tokens_polled,
                                google_replayed = stats.google_replayed,
                                google_voided_fetched = stats.google_voided_fetched,
                                google_failed = stats.google_failed,
                                "IAP reconciliation completed"
                            );
                        }
                }

                _ = outbound_delivery_timer.tick(), if outbound_delivery.is_some() => {
                    if let Some(job) = outbound_delivery.clone()
                        && let Some(stats) = Self::run_job_tick(
                            "outbound_delivery",
                            async move { job.run().await },
                        )
                        .await
                        {
                            info!(
                                claimed = stats.claimed,
                                delivered = stats.delivered,
                                failed = stats.failed,
                                dropped = stats.dropped,
                                paused = stats.paused,
                                "Outbound webhook delivery sweep completed"
                            );
                        }
                }

                _ = Self::shutdown_signal() => {
                    info!("Shutting down worker service");
                    return;
                }
            }
        }
    }

    /// Panic isolation: a panicking job is logged and skipped — its failure would exit the shared
    /// API+worker process and crash-loop every tenant on the same poisoned rows.
    async fn run_job_tick<F, T, E>(label: &'static str, fut: F) -> Option<T>
    where
        F: std::future::Future<Output = Result<T, E>> + Send + 'static,
        T: Send + 'static,
        E: Send + std::fmt::Display + 'static,
    {
        match tokio::spawn(fut).await {
            Ok(Ok(result)) => Some(result),
            Ok(Err(e)) => {
                tracing::error!(error = %e, "{label} failed");
                None
            }
            Err(join_error) if join_error.is_panic() => {
                let payload = join_error.into_panic();
                let panic_msg = panic_payload_downcast(&payload);
                tracing::error!(
                    job = label,
                    panic = %panic_msg,
                    "{label} panicked; tick skipped (panic isolation)"
                );
                None
            }
            Err(_) => {
                tracing::error!(job = label, "{label} task cancelled");
                None
            }
        }
    }

    async fn shutdown_signal() {
        let ctrl_c = async {
            tokio::signal::ctrl_c()
                .await
                .expect("failed to install Ctrl+C handler");
        };

        #[cfg(unix)]
        let terminate = async {
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                .expect("failed to install signal handler")
                .recv()
                .await;
        };

        #[cfg(not(unix))]
        let terminate = std::future::pending::<()>();

        tokio::select! {
            _ = ctrl_c => {},
            _ = terminate => {},
        }
    }
}

pub struct WorkerHandle {
    handle: JoinHandle<()>,
}

impl WorkerHandle {
    pub async fn wait(self) -> Result<()> {
        self.handle.await?;
        Ok(())
    }
}

pub fn start<R>(config: WorkerConfig<R>) -> Result<WorkerHandle>
where
    R: InvoiceRepository + 'static,
{
    let service = WorkerService::new(config);
    service.start()
}
