use uuid::Uuid;

/// Provider-agnostic variants; the api layer maps them to HTTP codes and
/// `failureReason` values. `display` strings are log-only, never forwarded to clients.
#[derive(Debug, thiserror::Error)]
pub enum IapError {
    /// Apple JWS/x5c verification failed; maps to HTTP 422 `verification_failed`.
    #[error("apple JWS verification failed: {0}")]
    AppleVerification(String),

    /// Play Developer API returned a non-success status; maps to HTTP 422.
    #[error("google API error: status={status} body={body}")]
    GoogleApi { status: u16, body: String },

    /// Service-account JWT grant flow failed; maps to HTTP 500.
    #[error("service account JWT grant failed: {0}")]
    ServiceAccountAuth(String),

    /// Realm has not configured the provider's credentials; maps to HTTP 404.
    #[error("iap credentials not configured for realm {realm_id} provider {provider}")]
    NotConfigured { realm_id: String, provider: String },

    /// Credential's ownership marker does not match the requesting user; maps to HTTP 409.
    #[error("ownership mismatch: credential does not belong to user {user_id}")]
    OwnershipMismatch { user_id: Uuid },

    /// Google one-time product already consumed; maps to HTTP 422.
    #[error("product already consumed")]
    AlreadyConsumed,

    /// Identifier cannot be a single URL path segment (`.`/`..` fold into other
    /// paths even when `%2E`-escaped, so it can never be a real store id); maps to HTTP 422.
    #[error("invalid identifier for API path segment: {0:?}")]
    InvalidPathSegment(String),

    /// HTTP transport error; maps to HTTP 500.
    #[error("transport error: {0}")]
    Transport(#[from] reqwest::Error),

    /// JSON (de)serialization error; maps to HTTP 500.
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
}
