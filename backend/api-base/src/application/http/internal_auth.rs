//! Internal API key middleware: guards demo/test-only endpoints bypassing user auth, gated solely by
//! the `X-Internal-API-Key` header vs the `INTERNAL_API_KEY` env var. Unset/empty env var rejects
//! every request (401), so a production build without it is inert.

use axum::{
    extract::Request,
    http::{HeaderMap, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::application::http::server::api_entities::ApiError;

/// Compares byte-by-byte without short-circuiting so timing leaks no mismatch position; the early
/// length check reveals no secret material.
pub fn constant_time_compare(a: &str, b: &str) -> bool {
    if a.len() != b.len() {
        return false;
    }

    let mut result = 0u8;
    for (byte_a, byte_b) in a.bytes().zip(b.bytes()) {
        result |= byte_a ^ byte_b;
    }

    result == 0
}

// Shared-secret gates (internal billing/points routes, Caddy on-demand-TLS ask) have no other auth, so
// the secret must not be brute-forceable at network speed: the sliding-window budget caps guessing at
// MAX_FAILURES_PER_WINDOW per window. In-process state suffices (single process); one instance per
// secret so hammering one gate cannot lock out the other.
const MAX_FAILURES_PER_WINDOW: usize = 10;
const FAILURE_WINDOW: Duration = Duration::from_secs(60);

/// Sliding-window failure budget for one shared-secret gate; one instance per secret.
pub struct FailureThrottle {
    window_start_ms: AtomicU64,
    failure_count: AtomicUsize,
}

impl FailureThrottle {
    pub const fn new() -> Self {
        Self {
            window_start_ms: AtomicU64::new(0),
            failure_count: AtomicUsize::new(0),
        }
    }

    /// False when the throttle is tripped (reject without comparing); opens a fresh window when expired.
    pub fn allows_attempt(&self) -> bool {
        let now = now_epoch_ms();
        let window_ms = FAILURE_WINDOW.as_millis() as u64;
        let start = self.window_start_ms.load(Ordering::Relaxed);
        if now.saturating_sub(start) >= window_ms {
            // A racing writer can only reset to the same "fresh window" state, so no lock is needed.
            self.window_start_ms.store(now, Ordering::Relaxed);
            self.failure_count.store(0, Ordering::Relaxed);
            return true;
        }
        self.failure_count.load(Ordering::Relaxed) < MAX_FAILURES_PER_WINDOW
    }

    pub fn record_failure(&self) {
        self.failure_count.fetch_add(1, Ordering::Relaxed);
    }
}

impl Default for FailureThrottle {
    fn default() -> Self {
        Self::new()
    }
}

static INTERNAL_KEY_THROTTLE: FailureThrottle = FailureThrottle::new();

/// Shared-secret gate (`X-Herald-Ask-Key`) for OIDC signing-key rotation and internal callers.
/// Missing header = plain 401; only non-empty comparisons are throttled (pass the endpoint's own
/// [`FailureThrottle`]) and compared in constant time.
pub fn require_ask_key(
    headers: &HeaderMap,
    expected: &str,
    throttle: &FailureThrottle,
) -> Result<(), ApiError> {
    let provided = headers
        .get("x-herald-ask-key")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    verify_ask_key(provided, expected, throttle)
}

/// Same gate as [`require_ask_key`], with a query-parameter fallback (`?ask_key=...`) for callers
/// such as Caddy's native `on_demand_tls.ask` that cannot attach custom request headers.
/// A non-empty `X-Herald-Ask-Key` header always takes precedence over the query parameter.
pub fn require_ask_key_or_query(
    headers: &HeaderMap,
    query_key: Option<&str>,
    expected: &str,
    throttle: &FailureThrottle,
) -> Result<(), ApiError> {
    let header_key = headers
        .get("x-herald-ask-key")
        .and_then(|value| value.to_str().ok())
        .filter(|value| !value.is_empty());
    let provided = header_key.or(query_key).unwrap_or("");
    verify_ask_key(provided, expected, throttle)
}

fn verify_ask_key(
    provided: &str,
    expected: &str,
    throttle: &FailureThrottle,
) -> Result<(), ApiError> {
    let attempt_is_guess = !provided.is_empty();
    let key_matches = attempt_is_guess && constant_time_compare(provided, expected);
    // Let a valid key through even when the global failure budget is exhausted so
    // an unauthenticated attacker spamming wrong guesses cannot lock out legitimate
    // internal callers (e.g. Caddy on-demand TLS ask or OIDC rotation).
    if key_matches {
        return Ok(());
    }
    if attempt_is_guess {
        if !throttle.allows_attempt() {
            return Err(ApiError::too_many_requests("Too many ask key attempts"));
        }
        throttle.record_failure();
    }
    Err(ApiError::unauthorized("Invalid ask key"))
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 401 when the header is missing, the env var unset/empty, or the values differ; 429 when the throttle
/// is tripped. On success forwards unchanged (no identity injected — callers must not rely on one).
pub async fn internal_api_key_middleware(req: Request, next: Next) -> Response {
    let provided_key = req
        .headers()
        .get("X-Internal-API-Key")
        .and_then(|value| value.to_str().ok())
        .map(str::trim);

    let expected_key = std::env::var("INTERNAL_API_KEY")
        .ok()
        .filter(|key| !key.trim().is_empty());

    // Only key comparisons are throttled: a missing header or unset env var reveals no secret
    // material and cannot be an online guess, so those stay plain 401s.
    let attempt_is_guess = provided_key.is_some() && expected_key.is_some();

    let authorized = matches!(
        (provided_key, &expected_key),
        (Some(provided), Some(expected)) if constant_time_compare(provided, expected)
    );

    if authorized {
        return next.run(req).await;
    }

    if attempt_is_guess {
        if !INTERNAL_KEY_THROTTLE.allows_attempt() {
            return StatusCode::TOO_MANY_REQUESTS.into_response();
        }
        INTERNAL_KEY_THROTTLE.record_failure();
    }
    StatusCode::UNAUTHORIZED.into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reset_throttle(throttle: &FailureThrottle) {
        throttle.failure_count.store(0, Ordering::SeqCst);
        throttle
            .window_start_ms
            .store(now_epoch_ms(), Ordering::SeqCst);
    }

    #[test]
    fn throttle_trips_after_max_failures_and_recovers_after_window() {
        // WHY: no other auth on these endpoints — the gate must cap online guessing.
        let throttle = FailureThrottle::new();
        reset_throttle(&throttle);
        for _ in 0..MAX_FAILURES_PER_WINDOW {
            assert!(throttle.allows_attempt());
            throttle.record_failure();
        }
        assert!(
            !throttle.allows_attempt(),
            "throttle must trip after the failure budget is spent"
        );
        assert!(!throttle.allows_attempt());

        // Window expiry reopens the budget (a locked-out operator must not be denied forever).
        throttle.window_start_ms.store(
            now_epoch_ms().saturating_sub(FAILURE_WINDOW.as_millis() as u64 + 1),
            Ordering::SeqCst,
        );
        assert!(throttle.allows_attempt());
    }

    #[test]
    fn independent_throttles_do_not_share_budget() {
        // WHY: different secrets — exhausting one budget must not lock out the other route.
        let a = FailureThrottle::new();
        let b = FailureThrottle::new();
        reset_throttle(&a);
        reset_throttle(&b);
        for _ in 0..MAX_FAILURES_PER_WINDOW {
            a.record_failure();
        }
        assert!(!a.allows_attempt());
        assert!(b.allows_attempt());
    }

    #[test]
    fn constant_time_compare_rejects_mismatched_pairs() {
        assert!(constant_time_compare("secret", "secret"));
        assert!(!constant_time_compare("secret", "Secret"));
        assert!(!constant_time_compare("secret", "secrets"));
        assert!(!constant_time_compare("", "s"));
    }
}
