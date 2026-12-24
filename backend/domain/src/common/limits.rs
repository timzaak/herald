/// Upper bound for tenant-configured day-length fields (`validity_days`, `service_duration_days`):
/// larger values overflow chrono date arithmetic and panic the shared API+worker process.
pub const MAX_VALIDITY_DAYS: i64 = 36_500;

/// Upper bound for tenant-configured quota sliding-window lengths (seconds); same overflow rationale
pub const MAX_WINDOW_SECONDS: i64 = 315_360_000;
