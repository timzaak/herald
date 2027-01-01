use crate::application::http::server::api_entities::ApiError;
use crate::application::http::state::AppState;
use sqlx::PgPool;

fn public_config_query_error(message: &'static str) -> ApiError {
    ApiError::internal(message)
}

/// Publish path stores lowercase hostnames without a trailing dot; read paths apply the same
/// canonicalization so `Login.Example.COM.` resolves to the stored row.
pub fn normalize_custom_domain_host(host: &str) -> Option<String> {
    let host = host.trim().to_lowercase();
    let host = host.strip_suffix('.').unwrap_or(&host);
    if host.is_empty() {
        None
    } else {
        Some(host.to_string())
    }
}

/// Single realm-existence probe shared by the unauthenticated discovery/protocol faces (so a
/// realm-semantics change lands once); distinguishes "no such realm" from infrastructure failure.
pub async fn realm_exists(pool: &PgPool, realm_id: &str) -> Result<bool, sqlx::Error> {
    let exists: Option<(String,)> = sqlx::query_as("SELECT id FROM realm WHERE id = $1")
        .bind(realm_id)
        .fetch_optional(pool)
        .await?;
    Ok(exists.is_some())
}

/// Realms with a published custom domain use `https://{hostname}` with no `/{realmId}` prefix;
/// realms without one keep `{public_base_url}/{realmId}`.
pub async fn realm_public_url_parts(
    state: &AppState,
    realm_id: &str,
) -> Result<(String, bool), ApiError> {
    let row = sqlx::query_as::<_, (String,)>(
        "SELECT hostname FROM custom_domain_mapping
         WHERE realm_id = $1 AND enabled = true
         ORDER BY updated_at DESC
         LIMIT 1",
    )
    .bind(realm_id)
    .fetch_optional(&state.pool)
    .await
    .map_err(|e| {
        tracing::error!(
            realm_id = %realm_id,
            error = %e,
            "Failed to query custom-domain mapping for public URL"
        );
        public_config_query_error("Failed to query custom-domain mapping")
    })?;

    if let Some((hostname,)) = row {
        Ok((format!("https://{hostname}"), false))
    } else {
        Ok((
            state.public_base_url.trim_end_matches('/').to_string(),
            true,
        ))
    }
}

pub async fn realm_public_url(
    state: &AppState,
    realm_id: &str,
    path: &str,
) -> Result<String, ApiError> {
    let (base, include_realm_prefix) = realm_public_url_parts(state, realm_id).await?;
    let path = path.trim_start_matches('/');
    if include_realm_prefix {
        Ok(format!("{base}/{realm_id}/{path}"))
    } else if path.is_empty() {
        Ok(base)
    } else {
        Ok(format!("{base}/{path}"))
    }
}

/// Hosted-SAML-IdP URL set for a realm. Entity id and metadata document share
/// `{public}/api/saml/idp/{realm}/metadata`; the SSO redirect endpoint is `/sso`.
pub struct SamlIdpUrls {
    pub metadata: String,
    pub sso: String,
}

pub async fn saml_idp_urls(state: &AppState, realm_id: &str) -> Result<SamlIdpUrls, ApiError> {
    let (base, _) = realm_public_url_parts(state, realm_id).await?;
    let base = format!("{base}/api/saml/idp/{realm_id}");
    Ok(SamlIdpUrls {
        metadata: format!("{base}/metadata"),
        sso: format!("{base}/sso"),
    })
}

/// Lightweight config read for unauthenticated endpoints; authenticated paths use RealmConfigService.
pub async fn query_config_value(
    pool: &PgPool,
    realm_id: &str,
    config_type: &str,
    config_key: &str,
) -> Result<Option<String>, ApiError> {
    let value = sqlx::query_as::<_, (String,)>(
        "SELECT config_value FROM realm_config
         WHERE realm_id = $1 AND config_type = $2 AND config_key = $3 AND enabled = true",
    )
    .bind(realm_id)
    .bind(config_type)
    .bind(config_key)
    .fetch_optional(pool)
    .await
    .map_err(|e| {
        tracing::error!(
            realm_id = %realm_id,
            config_type = %config_type,
            config_key = %config_key,
            error = %e,
            "Failed to query realm config"
        );
        public_config_query_error("Failed to query realm config")
    })?;

    Ok(value.map(|(v,)| v))
}

pub async fn query_config_with_metadata(
    pool: &PgPool,
    realm_id: &str,
    config_type: &str,
    config_key: &str,
) -> Result<Option<(String, Option<serde_json::Value>)>, ApiError> {
    let row = sqlx::query_as::<_, (String, Option<serde_json::Value>)>(
        "SELECT config_value, metadata FROM realm_config
         WHERE realm_id = $1 AND config_type = $2 AND config_key = $3 AND enabled = true",
    )
    .bind(realm_id)
    .bind(config_type)
    .bind(config_key)
    .fetch_optional(pool)
    .await
    .map_err(|e| {
        tracing::error!(
            realm_id = %realm_id,
            config_type = %config_type,
            config_key = %config_key,
            error = %e,
            "Failed to query realm config with metadata"
        );
        public_config_query_error("Failed to query realm config")
    })?;

    Ok(row)
}

pub fn parse_bool(value: &str) -> Option<bool> {
    match value.to_lowercase().as_str() {
        "true" | "1" | "yes" => Some(true),
        "false" | "0" | "no" => Some(false),
        _ => None,
    }
}
