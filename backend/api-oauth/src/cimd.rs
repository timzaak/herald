// CIMD client resolution orchestration: per-IP/per-realm rate limits (the
// fetch is the amplification cost), positive/negative caching (a broken
// origin must not turn repeated authorize attempts into a fetch loop), and
// the failure mapping — see `resolve_cimd_client` for the 400-not-302 rule.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use herald_api_base::application::http::auth::util::rate_limit_hit;
use herald_api_base::application::http::server::api_entities::ApiError;
use herald_api_base::application::http::state::AppState;
use herald_core::domain::client::cimd::ClientMetadataDocument;
use herald_core::domain::security_constants::{
    CIMD_FETCH_IP_RATE_LIMIT, CIMD_FETCH_REALM_RATE_LIMIT, CIMD_NEGATIVE_CACHE_TTL_SECONDS,
    CIMD_SUCCESS_CACHE_MAX_TTL_SECONDS, CIMD_SUCCESS_CACHE_TTL_SECONDS,
};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone)]
pub(crate) struct ResolvedCimdClient {
    pub document: ClientMetadataDocument,
    /// Consent-page / audit presentation name: the document's `client_name`
    /// when present, else the https client_id itself.
    pub display_name: String,
}

fn cache_key(prefix: &str, client_id: &str) -> String {
    let digest = Sha256::digest(client_id.as_bytes());
    format!("{prefix}{}", URL_SAFE_NO_PAD.encode(digest))
}

/// Resolve a CIMD client for an authorize flow (cache → limits → fetch).
/// All failures are 400 bad_request: the client's callback cannot be
/// trusted before its identity validates, so no OAuth error redirect is
/// ever issued for this path.
pub(crate) async fn resolve_cimd_client(
    state: &AppState,
    realm_id: &str,
    client_id: &str,
    ip: &str,
) -> Result<ResolvedCimdClient, ApiError> {
    let mut conn = state
        .redis_manager
        .get()
        .await
        .map_err(|_| ApiError::internal("Internal server error".to_string()))?;

    let negative_key = cache_key("cimd:neg:", client_id);
    let positive_key = cache_key("cimd:doc:", client_id);

    // Negative cache first: a recently failed origin is not re-fetched.
    let negative: Option<String> = redis::cmd("GET")
        .arg(&negative_key)
        .query_async(&mut conn)
        .await
        .map_err(|_| ApiError::internal("Internal server error".to_string()))?;
    if negative.is_some() {
        return Err(cimd_rejected(
            state,
            realm_id,
            client_id,
            "negative cache hit",
        ));
    }

    let cached: Option<String> = redis::cmd("GET")
        .arg(&positive_key)
        .query_async(&mut conn)
        .await
        .map_err(|_| ApiError::internal("Internal server error".to_string()))?;
    let document = if let Some(json) = cached {
        serde_json::from_str::<ClientMetadataDocument>(&json)
            .map_err(|_| ApiError::internal("Internal server error".to_string()))?
    } else {
        // Cache miss: this is the attempt that pays the outbound cost, so
        // it is the one the double rate limit bounds.
        rate_limit_hit(
            state,
            format!("rl:cimd-fetch:ip:{ip}"),
            CIMD_FETCH_IP_RATE_LIMIT.0,
            CIMD_FETCH_IP_RATE_LIMIT.1,
        )
        .await?;
        rate_limit_hit(
            state,
            format!("rl:cimd-fetch:realm:{realm_id}"),
            CIMD_FETCH_REALM_RATE_LIMIT.0,
            CIMD_FETCH_REALM_RATE_LIMIT.1,
        )
        .await?;

        let fetcher = &state.cimd_metadata_fetcher;
        match fetcher.fetch(client_id).await {
            Ok(document) => {
                // TTL = min(origin max-age, hard ceiling); no hint → the
                // default. A zero hint is a legal "always revalidate"
                // instruction, but SETEX needs a positive expiry: clamp to
                // 1s so a successful fetch cannot 500 (with no negative
                // cache written, retries would re-fetch until rate-limited).
                let ttl = document
                    .cache_max_age
                    .unwrap_or(CIMD_SUCCESS_CACHE_TTL_SECONDS)
                    .clamp(1, CIMD_SUCCESS_CACHE_MAX_TTL_SECONDS);
                let payload = serde_json::to_string(&document)
                    .map_err(|_| ApiError::internal("Internal server error".to_string()))?;
                let _: () = redis::cmd("SETEX")
                    .arg(&positive_key)
                    .arg(ttl)
                    .arg(&payload)
                    .query_async(&mut conn)
                    .await
                    .map_err(|_| ApiError::internal("Internal server error".to_string()))?;
                tracing::debug!(
                    realm_id = %realm_id,
                    client_id = %client_id,
                    ttl,
                    "CIMD metadata fetched and cached"
                );
                document
            }
            Err(error) => {
                let _: () = redis::cmd("SETEX")
                    .arg(&negative_key)
                    .arg(CIMD_NEGATIVE_CACHE_TTL_SECONDS)
                    .arg("1")
                    .query_async(&mut conn)
                    .await
                    .map_err(|_| ApiError::internal("Internal server error".to_string()))?;
                return Err(cimd_rejected(
                    state,
                    realm_id,
                    client_id,
                    &error.to_string(),
                ));
            }
        }
    };

    Ok(ResolvedCimdClient {
        display_name: document
            .client_name
            .clone()
            .unwrap_or_else(|| client_id.to_string()),
        document,
    })
}

fn cimd_rejected(state: &AppState, realm_id: &str, client_id: &str, reason: &str) -> ApiError {
    // The reason is a typed variant string, never response body content.
    tracing::warn!(
        realm_id = %realm_id,
        client_id = %client_id,
        reason = %reason,
        app_env = %state.app_env,
        "cimd_fetch_rejected"
    );
    ApiError::bad_request(
        "client metadata document could not be validated; authorization rejected".to_string(),
    )
}
