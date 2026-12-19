/// Upper bound for tenant-configured day-length fields (`validity_days`,
/// `service_duration_days`): 100 years. Larger values overflow chrono date
/// arithmetic at fulfillment/expiry computation and panic the shared
/// API+worker process, so they are rejected at every write boundary.
pub const MAX_VALIDITY_DAYS: i64 = 36_500;

/// Upper bound for tenant-configured quota sliding-window lengths, in
/// seconds (10 years). Larger values overflow chrono date arithmetic in
/// quota window computation and panic the shared API+worker process, so
/// they are rejected at every write boundary.
pub const MAX_WINDOW_SECONDS: i64 = 315_360_000;
