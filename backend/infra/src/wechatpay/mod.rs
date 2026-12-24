use herald_domain::common::entities::app_errors::CoreError;
use herald_infra_wechatpay::{WechatPayClient, WechatPayConfig};
use sqlx::PgPool;

const REQUIRED_KEYS: &[&str] = &[
    "app_id",
    "mch_id",
    "private_key",
    "serial_no",
    "v3_key",
    "notify_url",
];

pub async fn get_wechat_client_for_realm(
    pool: &PgPool,
    realm_id: &str,
) -> Result<WechatPayClient, CoreError> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT config_key, config_value
         FROM realm_config
         WHERE realm_id = $1 AND config_type = 'wechat' AND enabled = true",
    )
    .bind(realm_id)
    .fetch_all(pool)
    .await
    .map_err(|e| CoreError::InternalServerError(format!("Failed to load WeChat config: {e}")))?;

    let mut map = std::collections::HashMap::<String, String>::new();
    for (key, value) in rows {
        map.insert(key, value);
    }

    for required in REQUIRED_KEYS {
        if !map.contains_key(*required) {
            return Err(CoreError::InternalServerError(format!(
                "WeChat not fully configured for realm: {realm_id} (missing '{required}')"
            )));
        }
    }

    // A plaintext non-loopback base must never receive merchant-signed credentials (review 20260920).
    if let Some(base) = map
        .get("base_url")
        .map(String::as_str)
        .filter(|b| !b.is_empty())
        && let Err(error) =
            herald_domain::common::entities::provider_url::validate_provider_base_url(base)
    {
        return Err(CoreError::BadRequest(format!(
            "Invalid WeChat configuration: base_url {error}"
        )));
    }

    let config = WechatPayConfig {
        app_id: map.remove("app_id").expect("checked in REQUIRED_KEYS"),
        mch_id: map.remove("mch_id").expect("checked in REQUIRED_KEYS"),
        // Sealed at rest — unseal; legacy plaintext passes through.
        private_key_pem: crate::secret_sealing::unseal_secret_or_passthrough(
            &map.remove("private_key").expect("checked in REQUIRED_KEYS"),
        ),
        serial_no: map.remove("serial_no").expect("checked in REQUIRED_KEYS"),
        api_v3_key: crate::secret_sealing::unseal_secret_or_passthrough(
            &map.remove("v3_key").expect("checked in REQUIRED_KEYS"),
        ),
        notify_url: map.remove("notify_url").expect("checked in REQUIRED_KEYS"),
        platform_public_key_override: map.remove("platform_public_key"),
        base_url: map.remove("base_url"),
    };

    WechatPayClient::new(config).map_err(|e| {
        // Deterministic misconfiguration, not retryable — same mapping as `wechat_err_to_core`.
        if e.is_security_rejection() {
            CoreError::BadRequest(format!("Invalid WeChat configuration: {e}"))
        } else {
            CoreError::InternalServerError(format!("Invalid WeChat configuration: {e}"))
        }
    })
}
