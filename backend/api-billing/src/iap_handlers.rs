use axum::{
    Json,
    extract::{Extension, Path, State},
    http::StatusCode,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use uuid::Uuid;

use crate::webhook_subscription_helpers::mapping_rule_value;
use herald_api_base::application::http::common::auth_utils::{
    require_authenticated_user_in_realm_with_token, require_token_scope,
};
use herald_api_base::application::http::common::error_helpers::core_error_to_api_error;
use herald_api_base::application::http::server::api_entities::ApiError;
use herald_api_base::application::http::state::AppState;
use herald_core::domain::audit::{
    ActorType, AuditAction, AuditCategory, AuditEventRepository, AuditResult, AuditTargetType,
    NewAuditEvent,
};
use herald_core::domain::authentication::{CredentialScope, Identity, TokenCredentialContext};
use herald_core::domain::billing::BillingRepository;
use herald_core::domain::billing::entities::{
    BillingType, EntitlementMapping, PaymentEvent, SubscriptionStatus,
};
use herald_core::domain::common::entities::app_errors::CoreError;
use herald_core::domain::payment_attempt::{PaymentAttemptStatus, PurchasableTarget};
use herald_core::domain::purchase::services::CreateIapAttemptInput;
use herald_core::domain::realm_config::RealmConfigRepository;
use herald_core::domain::user::UserRepository;
use herald_core::domain::webhook_outbound::OutboundEventPublisher;
use herald_infra_iap::google::service_account::GoogleServiceAccountAuth;
use herald_infra_iap::{AppleEnvironment, AppleVerifier, GoogleDeveloperClient, IapError};
use validator::Validate;

use crate::shared_fulfillment::fulfill_provider_event;
use crate::webhook_subscription_helpers::{
    ResolvedEntitlement, SyncSubscriptionInput, refunded_event, resolve_entitlement_mapping,
    sync_subscription,
};
use herald_core::domain::billing::subscription_history_service::SubscriptionHistoryService;

/// `provider_status` for fulfillment failing after a verified receipt; echoed as `failure_reason`.
const FULFILLMENT_FAILED_STATUS: &str = "fulfillment_failed";

/// `provider_status` when Google ack/consume fails after the attempt exists:
/// the attempt rolls back to Failed so a resubmit re-runs it via dead-zone
/// recovery instead of replaying "pending" forever.
const GOOGLE_ACK_FAILED_STATUS: &str = "google_ack_failed";

/// `provider_status` when a recovery re-run flips an abandoned Pending attempt to Failed.
const ABANDONED_PENDING_STATUS: &str = "abandoned_pending";

/// In-flight lease window for the receipt dedup row. Generous on purpose: it
/// only spans local DB writes (provider verification happens before the insert);
/// expiry costs the user a bounded wait before resubmission recovery unlocks.
const IAP_DEDUP_LEASE_STALE_SECS: i64 = 60;

/// Mobile App submits this after the store purchase completes.
#[derive(Debug, Clone, Deserialize, Serialize, utoipa::ToSchema, validator::Validate)]
#[serde(rename_all = "camelCase")]
pub struct IapReceiptRequest {
    /// `"apple"` or `"google"`.
    #[validate(custom(function = "validate_iap_provider"))]
    pub provider: String,
    /// Apple StoreKit 2 `jwsRepresentation` (JWS) or Google `purchaseToken`.
    pub receipt: String,
    /// Store product id (resolves the local entitlement mapping).
    pub product_id: String,
    /// Always `"entitlement_mapping"`.
    #[validate(custom(function = "validate_iap_target_type"))]
    pub target_type: String,
    /// Entitlement mapping id (mobile App obtains it from the list endpoint).
    pub target_id: Uuid,
}

/// Coarse-grained verdict derived from `PaymentAttemptStatus`: `RequiresAction`
/// folds into `pending`; `Failed`/`Cancelled`/`Expired` all read as `failed`.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum IapReceiptStatus {
    Succeeded,
    Pending,
    Failed,
}

/// Stripe/Creem branded `PaymentContext`.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct IapReceiptResponse {
    pub attempt_id: Uuid,
    pub status: IapReceiptStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entitlement_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub billing_type: Option<String>,
    /// Why a `failed` submission failed; verification failures 422 before any
    /// attempt exists, so this always means fulfillment failed after a verified receipt.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure_reason: Option<String>,
}

fn validate_iap_provider(provider: &str) -> Result<(), validator::ValidationError> {
    if matches!(provider, "apple" | "google") {
        Ok(())
    } else {
        Err(validator::ValidationError::new("invalid_provider"))
    }
}

fn validate_iap_target_type(target_type: &str) -> Result<(), validator::ValidationError> {
    if matches!(target_type, "entitlement_mapping") {
        Ok(())
    } else {
        Err(validator::ValidationError::new("invalid_target_type"))
    }
}

/// Loaded Apple credentials for a realm.
struct AppleCredentials {
    bundle_id: String,
    /// Numeric Apple App ID (App Store Connect → App Information). Apple policy
    /// (upstream library 6.0+): mandatory for `production`, unused for `sandbox`.
    app_apple_id: Option<i64>,
    #[allow(dead_code)]
    issuer_id: String,
    #[allow(dead_code)]
    key_id: String,
    /// `.p8` PEM bytes; only the verifier (bundle_id + environment) is used today.
    #[allow(dead_code)]
    private_key_p8: Vec<u8>,
    environment: AppleEnvironment,
}

/// Loaded Google credentials for a realm.
struct GoogleCredentials {
    package_name: String,
    /// Parsed service-account JSON.
    service_account: ServiceAccountJson,
    /// Optional `realm_config.google.base_url` override (Stripe/Creem injection
    /// pattern): production leaves it None; tests inject a wiremock URI, with the
    /// token endpoint derived as `{base_url}/token`.
    base_url: Option<String>,
}

#[derive(Deserialize)]
struct ServiceAccountJson {
    client_email: String,
    private_key: String,
}

/// Load Apple credentials from `realm_config`; NotConfigured when a key is missing or empty.
async fn load_apple_credentials(
    state: &AppState,
    realm_id: &str,
) -> Result<AppleCredentials, IapError> {
    let map = load_config_map(state, realm_id, "apple").await?;
    let get = |key: &str| -> Result<String, IapError> {
        map.get(key)
            .filter(|v| !v.is_empty())
            .cloned()
            .ok_or_else(|| IapError::NotConfigured {
                realm_id: realm_id.to_string(),
                provider: "apple".to_string(),
            })
    };

    let environment = match get("environment")?.as_str() {
        "production" => AppleEnvironment::Production,
        "sandbox" => AppleEnvironment::Sandbox,
        // Production/Sandbox are the only values the admin form writes.
        other => {
            return Err(IapError::NotConfigured {
                realm_id: realm_id.to_string(),
                provider: format!("apple (unsupported environment '{other}')"),
            });
        }
    };

    // app_apple_id (numeric Apple App ID) is required for production since the
    // upstream 6.0 line — Apple policy, fail-closed with an actionable hint.
    // Sandbox never consults it, so it stays optional there.
    let app_apple_id = match environment {
        AppleEnvironment::Production => {
            let raw = get("app_apple_id").map_err(|_| IapError::NotConfigured {
                realm_id: realm_id.to_string(),
                provider: "apple (app_apple_id missing: required for production — the numeric \
                           Apple ID under App Store Connect → App Information)"
                    .to_string(),
            })?;
            Some(raw.trim().parse::<i64>().map_err(|_| IapError::NotConfigured {
                realm_id: realm_id.to_string(),
                provider: format!(
                    "apple (app_apple_id must be the numeric Apple ID from App Store Connect → \
                     App Information, got '{raw}')"
                ),
            })?)
        }
        AppleEnvironment::Sandbox => None,
        // Unreachable from the parsed value above (the admin form only writes
        // production|sandbox); the library's test-only envs never consult app_apple_id.
        _ => None,
    };

    Ok(AppleCredentials {
        bundle_id: get("bundle_id")?,
        app_apple_id,
        issuer_id: get("issuer_id")?,
        key_id: get("key_id")?,
        private_key_p8: get("private_key_p8")?.into_bytes(),
        environment,
    })
}

async fn load_google_credentials(
    state: &AppState,
    realm_id: &str,
) -> Result<GoogleCredentials, IapError> {
    let map = load_config_map(state, realm_id, "google").await?;
    let package_name = map
        .get("package_name")
        .filter(|v| !v.is_empty())
        .cloned()
        .ok_or_else(|| IapError::NotConfigured {
            realm_id: realm_id.to_string(),
            provider: "google".to_string(),
        })?;
    let raw = map
        .get("service_account_json")
        .filter(|v| !v.is_empty())
        .ok_or_else(|| IapError::NotConfigured {
            realm_id: realm_id.to_string(),
            provider: "google".to_string(),
        })?;

    let service_account: ServiceAccountJson =
        serde_json::from_str(raw).map_err(|e| IapError::NotConfigured {
            realm_id: realm_id.to_string(),
            provider: format!("google (invalid service_account_json: {e})"),
        })?;

    // Optional `base_url` override; empty/absent → production Google endpoints.
    let base_url = map.get("base_url").filter(|v| !v.is_empty()).cloned();
    // The service-account JWT is POSTed to `{base}/token` and API calls carry its
    // bearer token — a plaintext non-loopback base would receive the realm's
    // credentials (same guard as Stripe/Creem clients).
    if let Some(base) = base_url.as_deref()
        && let Err(error) =
            herald_core::domain::common::entities::provider_url::validate_provider_base_url(base)
    {
        return Err(IapError::NotConfigured {
            realm_id: realm_id.to_string(),
            provider: format!("google (invalid base_url: {error})"),
        });
    }

    Ok(GoogleCredentials {
        package_name,
        service_account,
        base_url,
    })
}

/// Read all `realm_config` rows for `config_type` into a key→value map.
async fn load_config_map(
    state: &AppState,
    realm_id: &str,
    config_type: &str,
) -> Result<HashMap<String, String>, IapError> {
    let rows = state
        .realm_config_repository
        .get_by_type(realm_id.to_string(), config_type.to_string())
        .await
        .map_err(|e| IapError::NotConfigured {
            realm_id: realm_id.to_string(),
            provider: format!("{config_type} (config read failed: {e})"),
        })?;
    Ok(rows
        .into_iter()
        .map(|rc| (rc.config_key, rc.config_value))
        .collect())
}

/// Apple JWS verifier rooted at the bundled Apple Root CA - G3. Fallible since
/// the upstream 7.0 line (constructor can reject a Production config without
/// app_apple_id) — `load_apple_credentials` pre-validates, so this is the
/// fail-closed backstop.
fn apple_verifier_for(creds: &AppleCredentials) -> Result<AppleVerifier, IapError> {
    AppleVerifier::new(
        creds.bundle_id.clone(),
        creds.environment.clone(),
        creds.app_apple_id,
    )
}

/// Per-realm Google Developer API client; rooted at `base_url` (test injection)
/// or the production Play base.
fn google_developer_client_for(
    state: &AppState,
    creds: &GoogleCredentials,
) -> GoogleDeveloperClient {
    let http = state.http_client.clone();
    match creds.base_url.as_ref() {
        Some(base) if !base.is_empty() => GoogleDeveloperClient::with_base_url(http, base.clone()),
        _ => GoogleDeveloperClient::new(http),
    }
}

/// Google service-account authorizer; `{base_url}/token` when overridden, else production.
fn google_service_account_auth_for(creds: &GoogleCredentials) -> GoogleServiceAccountAuth {
    match creds.base_url.as_ref() {
        Some(base) if !base.is_empty() => GoogleServiceAccountAuth::with_token_uri(
            creds.service_account.client_email.clone(),
            creds.service_account.private_key.clone().into_bytes(),
            format!("{}/token", base.trim_end_matches('/')),
        ),
        _ => GoogleServiceAccountAuth::new(
            creds.service_account.client_email.clone(),
            creds.service_account.private_key.clone().into_bytes(),
        ),
    }
}

/// Best-effort idempotent `payment_event` insert shared by the receipt and
/// Apple webhook paths; duplicates are benign (unique on realm+event+provider).
async fn record_idempotent_payment_event(
    state: &AppState,
    realm_id: &str,
    external_event_id: &str,
    provider: &str,
    event_type: String,
    payload: serde_json::Value,
) {
    if let Err(e) = state
        .billing_repository
        .create_payment_event(PaymentEvent {
            id: Uuid::now_v7(),
            realm_id: realm_id.to_string(),
            external_event_id: external_event_id.to_string(),
            payment_provider: provider.to_string(),
            event_type,
            subscription_id: None,
            payload,
            processed: true,
            processing_started_at: Some(Utc::now()),
            created_at: Utc::now(),
        })
        .await
    {
        // Unique violations are the benign duplicate-insert case; log the rest.
        if !crate::webhook_common::is_unique_violation_msg(&e.to_string()) {
            tracing::error!(
                external_event_id = %external_event_id,
                provider = %provider,
                error = %e,
                "Failed to record idempotent payment_event"
            );
        }
    }
}

/// Best-effort IAP audit (support-iap.md §5.2); never fails the payment path.
async fn record_iap_audit(
    state: &AppState,
    realm_id: &str,
    action: AuditAction,
    actor_id: Option<String>,
    actor_type: Option<ActorType>,
    target_id: String,
    details: serde_json::Value,
) {
    if let Err(e) = state
        .audit_event_repository
        .create(NewAuditEvent {
            realm_id: realm_id.to_string(),
            category: AuditCategory::Billing,
            action,
            actor_id: actor_id.unwrap_or_else(|| "system".to_string()),
            actor_type,
            actor_name: None,
            target_type: AuditTargetType::Payment,
            target_id,
            target_name: None,
            result: AuditResult::Success,
            details: Some(details),
            ip_address: None,
            user_agent: None,
            trace_id: None,
        })
        .await
    {
        tracing::warn!(error = %e, "Failed to record IAP audit event");
    }
}

/// Stable string form of an Apple V2 notification type for idempotency keys and details.
/// `None` = upstream could not decode the wire value (an Apple type newer than the
/// library's enum) — same fallback as an unserializable value.
fn apple_notification_type_str(
    notification_type: &Option<herald_infra_iap::apple::models::NotificationTypeV2>,
) -> String {
    match notification_type {
        Some(t) => serde_json::to_string(t).unwrap_or_else(|_| "\"UNKNOWN\"".to_string()),
        None => "\"UNKNOWN\"".to_string(),
    }
}

/// True when the synthetic payment event exists and is processed — caller skips re-fulfillment.
async fn apple_event_already_processed(
    state: &AppState,
    realm_id: &str,
    synthetic_event_id: &str,
) -> Result<bool, CoreError> {
    // Processed-aware: an unprocessed row is a retry-sweep re-run candidate,
    // not a tombstone (mirrors the Stripe/Creem contract).
    let already = state
        .billing_repository
        .find_payment_event_by_external_id(realm_id, synthetic_event_id, "apple")
        .await?
        .is_some_and(|event| event.processed);
    if already {
        tracing::info!(
            realm_id = %realm_id,
            external_id = %synthetic_event_id,
            "apple notification already processed -- skipping"
        );
    }
    Ok(already)
}

/// Race-close probe: a REFUND/REVOKE synthetic event (pending or processed)
/// already recorded for this transaction means it must not (re)fulfill.
async fn apple_refund_or_revoke_recorded(
    state: &AppState,
    realm_id: &str,
    original_transaction_id: &str,
) -> Result<Option<String>, CoreError> {
    for notification_type in [
        herald_infra_iap::apple::models::NotificationTypeV2::AdvancedCommerceRefund,
        herald_infra_iap::apple::models::NotificationTypeV2::Revoke,
    ] {
        let synthetic_event_id = format!(
            "apple:{original_transaction_id}:{}",
            apple_notification_type_str(&Some(notification_type))
        );
        if state
            .billing_repository
            .find_payment_event_by_external_id(realm_id, &synthetic_event_id, "apple")
            .await?
            .is_some()
        {
            return Ok(Some(synthetic_event_id));
        }
    }
    Ok(None)
}

/// Promote the pending synthetic payment_event to processed in place (a fresh
/// insert would collide on the unique key). A mark failure stays retryable.
/// Returns whether a row was found.
async fn promote_pending_apple_event(
    state: &AppState,
    realm_id: &str,
    synthetic_event_id: &str,
    context: &str,
) -> Result<bool, CoreError> {
    let Some(pending) = state
        .billing_repository
        .find_payment_event_by_external_id(realm_id, synthetic_event_id, "apple")
        .await?
    else {
        return Ok(false);
    };
    if !pending.processed
        && let Err(e) = state
            .billing_repository
            .mark_payment_event_processed(pending.id)
            .await
    {
        tracing::error!(
            realm_id = %realm_id,
            external_id = %synthetic_event_id,
            error = %e,
            "apple REFUND/REVOKE {context} but marking the pending event processed failed — the retry sweep will replay it"
        );
    }
    Ok(true)
}

/// Submit an in-app purchase receipt for verification and fulfillment
#[utoipa::path(
    post,
    path = "/api/bill/purchase/iap/receipt",
    tag = "billing",
        request_body = IapReceiptRequest,
    responses(
        (status = 200, description = "Receipt processed", body = IapReceiptResponse),
        (status = 400, description = "Invalid request (provider / receipt / productId / targetId missing)"),
        (status = 401, description = "Unauthorized"),
        (status = 404, description = "Mapping not found or IAP credentials not configured"),
        (status = 409, description = "ownership_mismatch / type_mismatch / no_billing_type"),
        (status = 422, description = "verification_failed / already_consumed")
    ),
    security(("bearer_auth" = []))
)]
pub async fn submit_iap_receipt(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Extension(context): Extension<TokenCredentialContext>,
    Json(input): Json<IapReceiptRequest>,
) -> Result<Json<IapReceiptResponse>, ApiError> {
    let realm_id = identity.realm_id();
    require_token_scope(&identity, &context, CredentialScope::PurchaseInitiate)?;
    let user_id = require_authenticated_user_in_realm_with_token(
        &identity,
        &context,
        &realm_id,
        "iap receipt",
    )?;
    input
        .validate()
        .map_err(|e| ApiError::bad_request(format!("Invalid request: {}", e)))?;

    // IAP is price-less, so the resolver falls through to the single-row
    // (provider, product) lookup. Missing → 404 no_mapping; disabled → 409
    // mapping_disabled (clients must not buy a disabled product).
    let resolved = resolve_entitlement_mapping(
        &state,
        &realm_id,
        &input.provider,
        &input.product_id,
        None,
        None,
    )
    .await
    .map_err(|e| ApiError::not_found(format!("no_mapping: {e}")))?;
    if !resolved.mapping.enabled {
        return Err(ApiError::conflict(
            "mapping_disabled: this product mapping is disabled".to_string(),
        ));
    }

    // The receipt is verified against input.product_id, so the fulfilled mapping
    // must be the one it resolved to — otherwise target_id is an arbitrary grant
    // selector (valid receipt for cheap product A against expensive mapping B).
    if input.target_id != resolved.mapping.id {
        return Err(ApiError::conflict("type_mismatch".to_string()));
    }

    let billing_type = resolved
        .mapping
        .billing_type
        .ok_or_else(|| ApiError::conflict("no_billing_type".to_string()))?;

    // Google verify and ack/consume both need the realm's credentials + clients,
    // so load once and reuse (saves a second realm_config read, JSON parse and
    // OAuth grant per receipt). Apple has no ack step.
    let google_ready = if input.provider == "google" {
        let creds = load_google_credentials(&state, &realm_id)
            .await
            .map_err(iap_error_to_api_error)?;
        let developer = google_developer_client_for(&state, &creds);
        let auth = google_service_account_auth_for(&creds);
        Some((creds, developer, auth))
    } else {
        None
    };
    // Set when a Google one-time product reports consumptionState=1; kept as a
    // flag so the dead-zone guard below can tell "consumed outside Herald"
    // (reject) from "consumed by a prior Herald submission whose fulfillment
    // failed" (recover).
    let mut google_already_consumed = false;
    let external_txn_id = match input.provider.as_str() {
        "apple" => {
            let creds = load_apple_credentials(&state, &realm_id).await;
            let creds = creds.map_err(iap_error_to_api_error)?;
            let verifier = apple_verifier_for(&creds).map_err(iap_error_to_api_error)?;
            let txn = verifier
                .verify_signed_transaction(&input.receipt)
                .map_err(iap_error_to_api_error)?;

            // Ownership: appAccountToken (set by the client) must match the
            // requesting user id; absent fails closed.
            if txn.app_account_token != Some(user_id) {
                return Err(iap_error_to_api_error(IapError::OwnershipMismatch {
                    user_id,
                }));
            }

            // A signed revocation_date means Apple already refunded/revoked this
            // transaction: the signature stays valid after the refund, but the
            // money is gone — the receipt must never fulfill.
            if txn.revocation_date.is_some() {
                return Err(ApiError::unprocessable_entity(
                    "verification_failed: transaction already refunded or revoked".to_string(),
                ));
            }

            // Do not fulfill an already-expired subscription receipt with a fresh local period.
            if matches!(
                billing_type,
                BillingType::Recurring | BillingType::NonRenewing
            ) && txn.expires_date.is_some_and(|exp| exp <= Utc::now())
            {
                return Err(ApiError::unprocessable_entity(
                    "verification_failed: subscription has already expired".to_string(),
                ));
            }

            // Verified productId must match the client's claim (no receipt for
            // product A against mapping B).
            if let Some(ref txn_product) = txn.product_id
                && txn_product != &input.product_id
            {
                return Err(ApiError::conflict("type_mismatch".to_string()));
            }

            // Store-side product type is diagnostic only — mapping.billing_type
            // is the routing authority. On mismatch still fulfill per the
            // mapping (user already paid) with a warn so config errors surface.
            if let Some(ref txn_type) = txn.r#type
                && !apple_txn_type_matches_billing_type(txn_type, &billing_type)
            {
                tracing::warn!(
                    realm_id = %realm_id,
                    product_id = %input.product_id,
                    apple_product_type = ?txn_type,
                    mapping_billing_type = %billing_type.as_str(),
                    "Apple product type does not match mapping billing_type — fulfilling per mapping (user already paid)"
                );
            }

            txn.original_transaction_id
                .unwrap_or_else(|| input.receipt.clone())
        }
        "google" => {
            let google = google_ready
                .as_ref()
                .expect("populated above when provider == google");
            let (creds, developer, auth) = (&google.0, &google.1, &google.2);

            let external_txn_id = input.receipt.clone();
            match billing_type {
                // Recurring and NonRenewing both verify through the
                // as subscription base plans, not as one-time products.
                BillingType::Recurring | BillingType::NonRenewing => {
                    let sub = developer
                        .get_subscription(auth, &creds.package_name, &input.receipt)
                        .await
                        .map_err(iap_error_to_api_error)?;
                    // Ownership: obfuscatedExternalAccountId must equal user id.
                    if sub.obfuscated_external_account_id.as_deref() != Some(&user_id.to_string()) {
                        return Err(iap_error_to_api_error(IapError::OwnershipMismatch {
                            user_id,
                        }));
                    }
                    // At least one line item must carry the claimed product id.
                    let matching_item = sub
                        .line_items
                        .iter()
                        .find(|li| li.product_id.as_deref() == Some(&input.product_id));
                    let Some(matching_item) = matching_item else {
                        return Err(ApiError::conflict("type_mismatch".to_string()));
                    };
                    // Reject subscriptions that are no longer entitled (expired, on-hold,
                    // paused, pending, etc.) while still allowing active, grace-period, and
                    // auto-renew-canceled subscriptions whose paid period has not ended yet.
                    let state_entitled = matches!(
                        sub.subscription_state.as_deref(),
                        Some(
                            "SUBSCRIPTION_STATE_ACTIVE"
                                | "SUBSCRIPTION_STATE_IN_GRACE_PERIOD"
                                | "SUBSCRIPTION_STATE_CANCELED"
                        )
                    );
                    if !state_entitled
                        || matching_item
                            .expiry_time
                            .is_some_and(|exp| exp <= Utc::now())
                    {
                        return Err(ApiError::unprocessable_entity(
                            "verification_failed: subscription is not active or has expired"
                                .to_string(),
                        ));
                    }
                }
                BillingType::OneTime => {
                    let product = developer
                        .get_product(auth, &creds.package_name, &input.product_id, &input.receipt)
                        .await
                        .map_err(iap_error_to_api_error)?;
                    if product.obfuscated_external_account_id.as_deref()
                        != Some(&user_id.to_string())
                    {
                        return Err(iap_error_to_api_error(IapError::OwnershipMismatch {
                            user_id,
                        }));
                    }
                    // Google Play purchaseState: 0 = Purchased, 1 = Canceled, 2 = Pending.
                    if product.purchase_state.is_some_and(|state| state != 0) {
                        return Err(ApiError::unprocessable_entity(
                            "verification_failed: purchase is canceled or not completed"
                                .to_string(),
                        ));
                    }
                    // consumptionState 1 == already consumed; deferred to the dead-zone guard.
                    google_already_consumed = product.consumption_state == Some(1);
                }
            }
            external_txn_id
        }
        other => {
            return Err(ApiError::bad_request(format!(
                "unsupported IAP provider: {other}"
            )));
        }
    };

    // Apple race close: a REFUND/REVOKE that arrived before this submission
    // leaves a synthetic event keyed on the originalTransactionId — the
    // still-signed receipt must not fulfill behind the refund's back. The JWS
    // may predate the refund (revocation_date None), so the gate above alone
    // cannot catch this ordering.
    if input.provider == "apple"
        && apple_refund_or_revoke_recorded(&state, &realm_id, &external_txn_id)
            .await
            .map_err(|e| core_error_to_api_error(e, "iap refund-race lookup"))?
            .is_some()
    {
        return Err(ApiError::unprocessable_entity(
            "verification_failed: transaction already refunded or revoked".to_string(),
        ));
    }

    // Google twin of the Apple refund-race close: if the voidedpurchases reconciliation
    // sweep already recorded a refund event for this purchaseToken, never fulfill it.
    if input.provider == "google"
        && state
            .billing_repository
            .find_payment_event_by_external_id(
                &realm_id,
                &format!("google:{external_txn_id}:subscription.refund"),
                "google",
            )
            .await
            .map_err(|e| core_error_to_api_error(e, "google refund-race lookup"))?
            .is_some()
    {
        return Err(ApiError::unprocessable_entity(
            "verification_failed: transaction already refunded or voided".to_string(),
        ));
    }

    // Idempotency, inbox mode: the dedup row is inserted BEFORE any fulfillment
    // and the UNIQUE(realm_id, external_event_id, payment_provider) constraint —
    // not an unlocked probe — decides single execution (two concurrent
    // submissions cannot both fulfill). The insert also takes an in-flight lease
    // (processing_started_at = now): a processed row replays the existing
    // attempt's status; an unprocessed row whose prior submission failed or
    // died (released/stale lease) is recovered (resolve_iap_dedup_conflict), so
    // no failure strands a paid receipt; a fresh lease answers 409.
    if let Some(existing) = state
        .billing_repository
        .find_payment_event_by_external_id(&realm_id, &external_txn_id, &input.provider)
        .await
        .map_err(|e| core_error_to_api_error(e, "iap receipt idempotency lookup"))?
        .filter(|existing| existing.processed)
    {
        return Ok(Json(
            iap_response_for_existing_event(&state, &realm_id, &input.provider, &existing).await?,
        ));
    }

    let billing_type_str = billing_type.as_str().to_string();
    let dedup_event_id = match state
        .billing_repository
        .create_payment_event(PaymentEvent {
            id: Uuid::now_v7(),
            realm_id: realm_id.clone(),
            external_event_id: external_txn_id.clone(),
            payment_provider: input.provider.clone(),
            event_type: format!("iap_{billing_type_str}"),
            subscription_id: None,
            payload: serde_json::json!({
                "provider": input.provider,
                "productId": input.product_id,
                "targetId": input.target_id,
            }),
            processed: false,
            // In-flight lease: fresh lease → concurrent duplicates answer 409.
            // Failure exits release it; a crash leaves it to expire.
            processing_started_at: Some(Utc::now()),
            created_at: Utc::now(),
        })
        .await
    {
        Ok(saved) => saved.id,
        Err(CoreError::DatabaseError(ref msg))
            if crate::webhook_common::is_unique_violation_msg(msg) =>
        {
            // Another submission claimed this receipt: replay, recover, or in-flight.
            let existing = state
                .billing_repository
                .find_payment_event_by_external_id(&realm_id, &external_txn_id, &input.provider)
                .await
                .map_err(|e| core_error_to_api_error(e, "iap receipt idempotency lookup"))?
                .ok_or_else(|| {
                    ApiError::internal("iap dedup row vanished after unique conflict".to_string())
                })?;
            if existing.processed {
                return Ok(Json(
                    iap_response_for_existing_event(&state, &realm_id, &input.provider, &existing)
                        .await?,
                ));
            }
            match resolve_iap_dedup_conflict(
                &state,
                &realm_id,
                &input.provider,
                &external_txn_id,
                &existing,
            )
            .await?
            {
                IapDedupConflictResolution::Replay(response) => return Ok(Json(response)),
                IapDedupConflictResolution::Recover(event_id) => {
                    tracing::warn!(
                        realm_id = %realm_id,
                        external_txn_id = %external_txn_id,
                        provider = %input.provider,
                        "IAP receipt resubmission: recovering the prior submission's dedup row"
                    );
                    event_id
                }
                IapDedupConflictResolution::InFlight => {
                    return Err(ApiError::conflict(
                        "another submission of this receipt is in progress".to_string(),
                    ));
                }
            }
        }
        Err(e) => return Err(core_error_to_api_error(e, "iap receipt dedup insert")),
    };

    // Under the dedup lease: failure exits (and the rolled-back "failed"
    // response) release it so the next resubmission recovers immediately.
    let result: Result<Json<IapReceiptResponse>, ApiError> = async {
        // Google consume dead-zone guard. Ack/consume runs BEFORE fulfillment so
        // a user granted points can never be auto-refunded for an unacknowledged
        // purchase — but then consume can succeed while fulfillment fails with no
        // payment_event recorded. A prior Failed attempt bound to this provider
        // reference is our own consume-then-failure: recover by skipping the
        // (already-done) consume and re-running fulfillment. Anything else keeps
        // the 422 already_consumed (re-fulfilling would double-grant).
        if google_already_consumed {
            let recoverable = state
                .payment_attempt_service
                .get_payment_attempt_by_provider_reference(&input.provider, &external_txn_id)
                .await
                .map_err(|e| core_error_to_api_error(e, "iap prior attempt lookup"))?
                .filter(|prior| prior.realm_id == realm_id)
                .is_some_and(|prior| prior.status == PaymentAttemptStatus::Failed);
            if !recoverable {
                return Err(iap_error_to_api_error(IapError::AlreadyConsumed));
            }
            tracing::warn!(
                realm_id = %realm_id,
                user_id = %user_id,
                external_txn_id = %external_txn_id,
                "Google consumable dead-zone recovery: prior attempt failed after consume — re-fulfilling without re-consuming"
            );
        }

        // Create the IAP payment attempt (Pending; provider_reference = external_txn_id).
        let target_type = input
            .target_type
            .parse::<PurchasableTarget>()
            .map_err(|e| ApiError::bad_request(format!("invalid target_type: {e}")))?;
        let attempt = state
            .purchase_service
            .create_iap_payment_attempt(CreateIapAttemptInput {
                realm_id: realm_id.clone(),
                user_id,
                payment_provider: input.provider.clone(),
                target_type,
                target_id: input.target_id,
                provider_reference: external_txn_id.clone(),
                metadata: None,
            })
            .await
            .map_err(|e| core_error_to_api_error(e, "iap create attempt"))?;

        // Fulfillment transaction: complete_succeeded marks Succeeded and fulfils;
        // a failure rolls the attempt back to Failed. The dead-zone recovery's
        // prior attempt already consumed, so the consume call is skipped there
        // (re-consuming is unnecessary and rejected by Google).
        if let Some((creds, developer, auth)) = google_ready.as_ref()
            && !google_already_consumed
        {
            // Consume applies to pure points packs only (pay_model.md). A
            // one_time bundle that also grants roles is a buyout: acknowledge so
            // Google keeps the purchase record ("restore purchases" still sees
            // it); the repurchase block is Herald's own dedup, not consumption.
            let is_consumable_points_pack = resolved.mapping.granted_role_ids.is_empty()
                && mapping_rule_value(&state, &realm_id, resolved.mapping.id)
                    .await
                    .map_err(|e| core_error_to_api_error(e, "iap mapping rules"))?
                    > 0;
            if let Err(e) = google_ack_or_consume_in_tx(
                developer,
                auth,
                &creds.package_name,
                &input,
                &billing_type,
                is_consumable_points_pack,
            )
            .await
            {
                // A transient Developer API failure must not leave the attempt
                // Pending: resubmission would replay "pending" forever while the
                // user has paid. Flip to Failed so dead-zone recovery re-runs it.
                if let Err(mark_err) = state
                    .payment_attempt_service
                    .mark_payment_failed(
                        &realm_id,
                        attempt.id,
                        GOOGLE_ACK_FAILED_STATUS.to_string(),
                        Utc::now(),
                    )
                    .await
                {
            tracing::error!(
                realm_id = %realm_id,
                attempt_id = %attempt.id,
                provider = input.provider,
                error = %mark_err,
                "IAP google ack/consume failed AND the Pending→Failed rollback failed — resubmission may replay pending until the lease expires"
            );
                }
                return Err(iap_error_to_api_error(e));
            }
        }

        let fulfill_result = fulfill_provider_event(
            &state,
            &realm_id,
            attempt.id,
            &input.provider,
            "succeeded",
            external_txn_id.clone(),
            Utc::now(),
            Some(billing_type),
        )
        .await;

        let status = match fulfill_result {
            Ok(()) => {
                // The dedup row becomes the permanent idempotency record; a mark
                // failure must not fail the paid-and-fulfilled response (the
                // conflict branch replays the Succeeded attempt).
                if let Err(e) = state
                    .billing_repository
                    .mark_payment_event_processed(dedup_event_id)
                    .await
                {
                    tracing::error!(
                        realm_id = %realm_id,
                        external_txn_id = %external_txn_id,
                        provider = input.provider,
                        error = %e,
                        "IAP receipt fulfilled but marking payment_event processed failed - retry sweep will re-run and replay"
                    );
                }
                IapReceiptStatus::Succeeded
            }
            Err(e) => {
                // The user has paid (and a consumable was consumed) but holds no
                // entitlement. Roll back to Failed so a resubmit meets the
                // dead-zone recovery precondition instead of a permanent 422
                // already_consumed — the dead zone US-IAP-006 forbids.
                if let Err(mark_err) = state
                    .payment_attempt_service
                    .mark_failed_for_async_recovery(
                        &realm_id,
                        attempt.id,
                        FULFILLMENT_FAILED_STATUS.to_string(),
                        Utc::now(),
                    )
                    .await
                {
                    tracing::error!(
                        realm_id = %realm_id,
                        attempt_id = %attempt.id,
                        provider = %input.provider,
                        error = %mark_err,
                        "IAP fulfillment failed AND the Failed rollback failed — resubmit may hit already_consumed"
                    );
                }
                tracing::warn!(
                    realm_id = %realm_id,
                    attempt_id = %attempt.id,
                    provider = %input.provider,
                    error = %e,
                    "IAP fulfillment failed -- attempt rolled back to Failed"
                );
                IapReceiptStatus::Failed
            }
        };

        record_iap_audit(
            &state,
            &realm_id,
            AuditAction::IapReceiptSubmit,
            Some(user_id.to_string()),
            Some(ActorType::User),
            attempt.id.to_string(),
            serde_json::json!({
                "provider": input.provider,
                "productId": input.product_id,
                "billingType": billing_type_str,
                "status": status,
            }),
        )
        .await;

        Ok(Json(IapReceiptResponse {
            attempt_id: attempt.id,
            status,
            entitlement_key: Some(resolved.entitlement_key.clone()),
            billing_type: Some(billing_type_str),
            // Only the fulfillment rollback is reachable here (verification 422s
            // return earlier), and it records "fulfillment_failed".
            failure_reason: (status == IapReceiptStatus::Failed).then(|| FULFILLMENT_FAILED_STATUS.to_string()),
        }))
    }
    .await;

    let release_lease = match &result {
        Ok(Json(response)) => response.status == IapReceiptStatus::Failed,
        Err(_) => true,
    };
    if release_lease
        && let Err(e) = state
            .billing_repository
            .release_payment_event_lease(dedup_event_id)
            .await
    {
        tracing::warn!(
            realm_id = %realm_id,
            external_txn_id = %external_txn_id,
            provider = input.provider,
            error = %e,
            "IAP receipt submission failed but the dedup lease release failed — recovery may answer 409 until the lease expires"
        );
    }
    result
}

/// Google acknowledge / consume-or-acknowledge after the attempt is marked
/// succeeded. Consumes pure points packs (re-purchasable); acknowledges
/// buyouts (roles granted) so "restore purchases" still sees the entitlement
/// and Google does not auto-refund after 3 days.
async fn google_ack_or_consume_in_tx(
    developer: &GoogleDeveloperClient,
    auth: &GoogleServiceAccountAuth,
    package_name: &str,
    input: &IapReceiptRequest,
    billing_type: &BillingType,
    is_consumable_points_pack: bool,
) -> Result<(), IapError> {
    match billing_type {
        // Recurring/NonRenewing use the subscriptionsv2 acknowledge; OneTime is the only consume path.
        BillingType::Recurring | BillingType::NonRenewing => {
            developer
                .acknowledge_subscription(auth, package_name, &input.receipt)
                .await
        }
        BillingType::OneTime => {
            match google_one_time_ack_action(is_consumable_points_pack) {
                GoogleOneTimeAckAction::Consume => {
                    // Consumable points pack: consume so it can be re-purchased.
                    developer
                        .consume_product(auth, package_name, &input.product_id, &input.receipt)
                        .await
                }
                GoogleOneTimeAckAction::Acknowledge => {
                    // Acknowledge only: "restore purchases" still sees the
                    // entitlement; Google does not auto-refund after 3 days.
                    developer
                        .acknowledge_product(auth, package_name, &input.product_id, &input.receipt)
                        .await
                }
            }
        }
    }
}

/// Diagnostic-only cross-check of the Apple store-side `ProductType` against
/// the mapping's billing_type (mismatch: fulfill per mapping + warn).
/// AutoRenewable↔Recurring, NonRenewing↔NonRenewing, NonConsumable|Consumable↔OneTime.
fn apple_txn_type_matches_billing_type(
    txn_type: &herald_infra_iap::apple::models::ProductType,
    billing_type: &BillingType,
) -> bool {
    use herald_infra_iap::apple::models::ProductType;
    matches!(
        (txn_type, billing_type),
        (
            ProductType::AutoRenewableSubscription,
            BillingType::Recurring
        ) | (
            ProductType::NonRenewingSubscription,
            BillingType::NonRenewing
        ) | (
            ProductType::NonConsumable | ProductType::Consumable,
            BillingType::OneTime
        )
    )
}

/// Attempt status for an idempotent re-submission: look up by provider_reference.
async fn iap_response_for_existing_event(
    state: &AppState,
    realm_id: &str,
    provider: &str,
    event: &PaymentEvent,
) -> Result<IapReceiptResponse, ApiError> {
    // Best-effort mapping re-resolve; a deleted mapping falls back to bare status.
    let entitlement_key = state
        .billing_repository
        .find_entitlement_mapping_by_provider_product_price(
            realm_id,
            provider,
            event
                .payload
                .get("productId")
                .and_then(|v| v.as_str())
                .unwrap_or(""),
            None,
        )
        .await
        .ok()
        .flatten()
        .map(|m| m.entitlement_key);

    let attempt = state
        .payment_attempt_service
        .get_payment_attempt_by_provider_reference(provider, &event.external_event_id)
        .await
        .map_err(|e| core_error_to_api_error(e, "iap attempt idempotency lookup"))?
        .filter(|attempt| attempt.realm_id == realm_id)
        .ok_or_else(|| {
            ApiError::internal(
                "IAP idempotency event exists without its payment attempt".to_string(),
            )
        })?;
    let status = match attempt.status {
        PaymentAttemptStatus::Succeeded => IapReceiptStatus::Succeeded,
        PaymentAttemptStatus::Pending | PaymentAttemptStatus::RequiresAction => {
            IapReceiptStatus::Pending
        }
        PaymentAttemptStatus::Failed
        | PaymentAttemptStatus::Cancelled
        | PaymentAttemptStatus::Expired => IapReceiptStatus::Failed,
    };

    Ok(IapReceiptResponse {
        attempt_id: attempt.id,
        status,
        entitlement_key,
        billing_type: None,
        failure_reason: (status == IapReceiptStatus::Failed).then(|| {
            attempt
                .provider_status
                .unwrap_or_else(|| "payment_failed".to_string())
        }),
    })
}

/// How a receipt resubmission proceeds after hitting the dedup-row unique
/// conflict.
enum IapDedupConflictResolution {
    /// Prior submission reached a reportable state — replay its attempt status.
    Replay(IapReceiptResponse),
    /// Prior submission failed before/during fulfillment — re-run on the row.
    Recover(Uuid),
    /// A concurrent submission holds a fresh lease — reject.
    InFlight,
}

fn iap_dedup_lease_is_stale(event: &PaymentEvent) -> bool {
    event.processing_started_at.is_none_or(|started| {
        // Overflow (unreachable for real clocks) reads as stale.
        Utc::now()
            .checked_sub_signed(chrono::Duration::seconds(IAP_DEDUP_LEASE_STALE_SECS))
            .is_none_or(|cutoff| started <= cutoff)
    })
}

/// Neutral outcome of [`claim_iap_dedup_row_for_recovery`]; the two dedup
/// entrances surface the non-recovery arms differently.
enum IapDedupRecoveryClaim {
    /// Lease claimed (abandoned Pending attempt flipped to Failed) — re-run.
    Recover(Uuid),
    /// Prior attempt in-flight (fresh lease) or fulfilled-but-unmarked — state stands.
    PriorStanding,
    /// Lease claim lost to the concurrent submission that holds it.
    LeaseLost,
}

/// Shared core of the two dedup-conflict entrances: decide what a duplicate
/// delivery owes a prior delivery's unprocessed dedup row (processed rows
/// replay before the insert is ever attempted):
/// - prior attempt Failed → recovery re-run (claim enforces staleness).
/// - Pending/RequiresAction with a stale lease → prior submission died in the
///   crash window: flip the orphan attempt to Failed, then recover. Fresh
///   lease = genuinely in-flight, leave it.
/// - no prior attempt + released/stale lease → died between dedup insert and
///   attempt creation: dead-zone row recovery.
/// - anything else → PriorStanding.
///
/// The claim is a single conditional UPDATE: at most one concurrent duplicate
/// wins the recovery re-run.
async fn claim_iap_dedup_row_for_recovery(
    state: &AppState,
    realm_id: &str,
    provider: &str,
    external_txn_id: &str,
    existing: &PaymentEvent,
    lookup_error_context: &'static str,
    claim_error_context: &'static str,
) -> Result<IapDedupRecoveryClaim, ApiError> {
    let prior_attempt = state
        .payment_attempt_service
        .get_payment_attempt_by_provider_reference(provider, external_txn_id)
        .await
        .map_err(|e| core_error_to_api_error(e, lookup_error_context))?
        .filter(|prior| prior.realm_id == realm_id);

    let abandon_attempt_id = match prior_attempt {
        // Prior submission never created its attempt.
        None => None,
        // Prior submission failed after claiming the row — re-run.
        Some(prior) if prior.status == PaymentAttemptStatus::Failed => None,
        // Died between attempt creation and terminal marking; only recoverable
        // once the lease is stale (fresh = live submission mid-flight).
        Some(prior)
            if matches!(
                prior.status,
                PaymentAttemptStatus::Pending | PaymentAttemptStatus::RequiresAction
            ) && iap_dedup_lease_is_stale(existing) =>
        {
            Some(prior.id)
        }
        // In-flight or fulfilled-but-unmarked: replay its state.
        Some(_) => return Ok(IapDedupRecoveryClaim::PriorStanding),
    };

    // Atomic lease claim: NULL/stale leases win; a fresh lease loses.
    if !state
        .billing_repository
        .claim_payment_event_for_processing(existing.id, IAP_DEDUP_LEASE_STALE_SECS)
        .await
        .map_err(|e| core_error_to_api_error(e, claim_error_context))?
    {
        return Ok(IapDedupRecoveryClaim::LeaseLost);
    }

    if let Some(attempt_id) = abandon_attempt_id {
        // Flip the orphaned Pending attempt to terminal Failed (nothing committed).
        if let Err(e) = state
            .payment_attempt_service
            .mark_payment_failed(
                realm_id,
                attempt_id,
                ABANDONED_PENDING_STATUS.to_string(),
                Utc::now(),
            )
            .await
        {
            tracing::error!(
                realm_id = %realm_id,
                attempt_id = %attempt_id,
                provider = provider,
                error = %e,
                "IAP dedup recovery: stale Pending attempt could not be flipped to Failed — the re-run proceeds; the orphan stays Pending"
            );
        }
    }

    Ok(IapDedupRecoveryClaim::Recover(existing.id))
}

/// Receipt-entrance view of the shared dedup-recovery decision.
async fn resolve_iap_dedup_conflict(
    state: &AppState,
    realm_id: &str,
    provider: &str,
    external_txn_id: &str,
    existing: &PaymentEvent,
) -> Result<IapDedupConflictResolution, ApiError> {
    match claim_iap_dedup_row_for_recovery(
        state,
        realm_id,
        provider,
        external_txn_id,
        existing,
        "iap prior attempt lookup",
        "iap dedup lease claim",
    )
    .await?
    {
        IapDedupRecoveryClaim::Recover(event_id) => {
            Ok(IapDedupConflictResolution::Recover(event_id))
        }
        IapDedupRecoveryClaim::PriorStanding => Ok(IapDedupConflictResolution::Replay(
            iap_response_for_existing_event(state, realm_id, provider, existing).await?,
        )),
        IapDedupRecoveryClaim::LeaseLost => Ok(IapDedupConflictResolution::InFlight),
    }
}

/// Apple App Store server notification callback
#[utoipa::path(
    post,
    path = "/api/third/pay/{realmId}/apple/webhooks",
    tag = "billing",
    params(
        ("realmId" = String, Path, description = "Realm ID")
    ),
    responses(
        // Apple does not consume 4xx; always answer 200.
        (status = 200, description = "Notification received (always 200)")
    )
)]
pub async fn handle_apple_webhook(
    State(state): State<AppState>,
    Path(realm_id): Path<String>,
    body: String,
) -> StatusCode {
    // Always 200 to avoid Apple's retry storm; failures are logged.
    if let Err(e) = process_apple_notification(&state, &realm_id, &body).await {
        tracing::warn!(
            realm_id = %realm_id,
            error = %e,
            "apple webhook processing failed"
        );
    }
    StatusCode::OK
}

async fn process_apple_notification(
    state: &AppState,
    realm_id: &str,
    body: &str,
) -> Result<(), CoreError> {
    let creds = load_apple_credentials(state, realm_id)
        .await
        .map_err(iap_error_to_core_error)?;
    let verifier = apple_verifier_for(&creds).map_err(iap_error_to_core_error)?;

    let notification = verifier
        .verify_and_decode_notification(body)
        .map_err(iap_error_to_core_error)?;

    // The transaction detail is a separate signed JWS in data.signedTransactionInfo.
    let signed_txn = notification
        .data
        .as_ref()
        .and_then(|d| d.signed_transaction_info.as_deref())
        .ok_or_else(|| {
            CoreError::BadRequest("apple notification missing signedTransactionInfo".to_string())
        })?;
    let txn = verifier
        .verify_signed_transaction(signed_txn)
        .map_err(iap_error_to_core_error)?;

    process_apple_notification_decoded(state, realm_id, &verifier, &notification, &txn).await
}

/// Post-verification core of [`process_apple_notification`]: mapping resolution,
/// lifecycle dispatch, projection, grants, idempotency. Verify-decode stays in
/// the caller so tests can drive this seam with decoded payloads instead of
/// forging an Apple-trusted JWS chain.
pub async fn process_apple_notification_decoded(
    state: &AppState,
    realm_id: &str,
    verifier: &AppleVerifier,
    notification: &herald_infra_iap::apple::models::ResponseBodyV2DecodedPayload,
    txn: &herald_infra_iap::apple::models::JWSTransactionDecodedPayload,
) -> Result<(), CoreError> {
    let product_id = txn.product_id.clone().ok_or_else(|| {
        CoreError::BadRequest("apple notification transaction missing productId".to_string())
    })?;
    let original_transaction_id = txn.original_transaction_id.clone().ok_or_else(|| {
        CoreError::BadRequest(
            "apple notification transaction missing originalTransactionId".to_string(),
        )
    })?;

    let resolved = resolve_entitlement_mapping(state, realm_id, "apple", &product_id, None, None)
        .await
        .map_err(|e| CoreError::BadRequest(e.to_string()))?;
    let billing_type = resolved.mapping.billing_type.ok_or_else(|| {
        CoreError::BadRequest(format!(
            "apple mapping '{}' has no billing_type",
            resolved.mapping.id
        ))
    })?;

    // REFUND/REVOKE are revocation events with their own idempotency key
    // `{originalTransactionId}:{notificationType}` — never deduped against
    // (and not deduping) the original purchase event.
    // The serde wire value stays "REFUND" so stored idempotency keys written
    // before the 7.0 library upgrade keep matching.
    use herald_infra_iap::apple::models::NotificationTypeV2;
    // Upstream 7.0: the field is Option — Apple types newer than the library's
    // enum decode as None and must not crash the dispatch.
    let notification_type = notification.notification_type.clone();
    if let Some(
        notification_type @ (NotificationTypeV2::AdvancedCommerceRefund
        | NotificationTypeV2::Revoke),
    ) = &notification_type
    {
        return process_apple_refund_or_revoke(
            state,
            realm_id,
            &original_transaction_id,
            &billing_type,
            notification_type,
            &product_id,
        )
        .await;
    }

    // Lifecycle notifications (support-iap.md §3.2/§5.1) MUST dispatch before
    // the first-purchase idempotency skip, which would otherwise swallow every
    // post-purchase notification against the original purchase's payment_event.
    match notification_type.as_ref() {
        Some(NotificationTypeV2::DidRenew) => {
            return process_apple_renewal(
                state,
                realm_id,
                notification,
                txn,
                &resolved.mapping,
                &billing_type,
                &original_transaction_id,
                &product_id,
            )
            .await;
        }
        Some(NotificationTypeV2::Expired | NotificationTypeV2::GracePeriodExpired) => {
            return process_apple_expiration(
                state,
                realm_id,
                notification,
                &original_transaction_id,
                &product_id,
            )
            .await;
        }
        Some(NotificationTypeV2::DidFailToRenew) => {
            return process_apple_renewal_failure(
                state,
                realm_id,
                verifier,
                notification,
                &original_transaction_id,
                &product_id,
            )
            .await;
        }
        Some(NotificationTypeV2::DidChangeRenewalStatus) => {
            return process_apple_renewal_status_change(
                state,
                realm_id,
                verifier,
                notification,
                &original_transaction_id,
                &product_id,
            )
            .await;
        }
        // Everything else (including None = an Apple type newer than the
        // library's enum) falls through to the first-purchase path
        // (idempotency-skips originals).
        _ => {}
    }

    // A signed revocation_date means a dead purchase: never fulfill on the
    // first-purchase path (REFUND/REVOKE types were routed above).
    if txn.revocation_date.is_some() {
        tracing::warn!(
            realm_id = %realm_id,
            original_transaction_id = %original_transaction_id,
            "apple notification carries a revocation_date -- refusing first-purchase fulfillment"
        );
        return Err(CoreError::Forbidden(
            "apple transaction refunded/revoked: refusing first-purchase fulfillment".to_string(),
        ));
    }

    // Race close, notification path (mirror of the receipt gate): a REFUND/REVOKE
    // delivered while this purchase sat in Apple's retry queue left a synthetic
    // event the bare-key idempotency check cannot see — without this gate the
    // retried purchase would fulfill behind the refund's back.
    if let Some(synthetic_event_id) =
        apple_refund_or_revoke_recorded(state, realm_id, &original_transaction_id).await?
    {
        tracing::warn!(
            realm_id = %realm_id,
            original_transaction_id = %original_transaction_id,
            synthetic_event_id = %synthetic_event_id,
            "apple notification: REFUND/REVOKE already recorded for this transaction -- refusing first-purchase fulfillment"
        );
        return Err(CoreError::Forbidden(
            "apple transaction refunded/revoked: refusing first-purchase fulfillment".to_string(),
        ));
    }

    // Idempotency, inbox mode (mirror of the receipt entrance): the dedup row is
    // inserted BEFORE any fulfillment under an in-flight lease, and the UNIQUE
    // constraint — not an unlocked probe — decides single execution. The
    // `iap_apple_` prefix keeps the row inside the retry sweep's `iap_%` skip:
    // recovery is delivery-driven, and the payload carries no provider-replayable data.
    if state
        .billing_repository
        .find_payment_event_by_external_id(realm_id, &original_transaction_id, "apple")
        .await?
        .is_some_and(|existing| existing.processed)
    {
        tracing::info!(
            realm_id = %realm_id,
            original_transaction_id = %original_transaction_id,
            "apple notification already processed -- skipping"
        );
        return Ok(());
    }

    let notification_type_str = apple_notification_type_str(&notification.notification_type);
    let dedup_event_id = match state
        .billing_repository
        .create_payment_event(PaymentEvent {
            id: Uuid::now_v7(),
            realm_id: realm_id.to_string(),
            external_event_id: original_transaction_id.clone(),
            payment_provider: "apple".to_string(),
            event_type: format!("iap_apple_{notification_type_str}"),
            subscription_id: None,
            payload: serde_json::json!({
                "provider": "apple",
                "notificationType": notification_type_str,
                "productId": product_id,
            }),
            processed: false,
            // In-flight lease: fresh lease → duplicate deliveries skip quietly;
            // failure exits release it, a crash lets it expire.
            processing_started_at: Some(Utc::now()),
            created_at: Utc::now(),
        })
        .await
    {
        Ok(saved) => saved.id,
        Err(CoreError::DatabaseError(ref msg))
            if crate::webhook_common::is_unique_violation_msg(msg) =>
        {
            // Another delivery claimed this transaction: skip or recover.
            let existing = state
                .billing_repository
                .find_payment_event_by_external_id(realm_id, &original_transaction_id, "apple")
                .await?
                .ok_or_else(|| {
                    CoreError::InternalServerError(
                        "apple notification dedup row vanished after unique conflict".to_string(),
                    )
                })?;
            if existing.processed {
                tracing::info!(
                    realm_id = %realm_id,
                    original_transaction_id = %original_transaction_id,
                    "apple notification already processed -- skipping (conflict branch)"
                );
                return Ok(());
            }
            match resolve_apple_notification_dedup_conflict(
                state,
                realm_id,
                &original_transaction_id,
                &existing,
            )
            .await?
            {
                AppleNotificationDedupConflict::Skip => return Ok(()),
                AppleNotificationDedupConflict::Recover(event_id) => {
                    tracing::warn!(
                        realm_id = %realm_id,
                        original_transaction_id = %original_transaction_id,
                        "apple notification redelivery: recovering the prior delivery's dedup row"
                    );
                    event_id
                }
            }
        }
        Err(e) => return Err(e),
    };

    // Under the dedup lease: failure exits release it so the next redelivery
    // (or receipt resubmission) recovers immediately.
    let result: Result<(), CoreError> = async {
        // Attribute to the real purchaser: the webhook is unauthenticated, but
        // the receipt path requires appAccountToken == user id, so recover the
        // owner from that verified field; else fall back to the subscription's owner.
        let mut attributed_user_id: Option<Uuid> = match txn.app_account_token {
            Some(uid) => match state.user_repository.get_user_by_id(uid).await {
                Ok(user) if user.realm_id == realm_id => Some(uid),
                _ => None,
            },
            None => None,
        };
        if attributed_user_id.is_none()
            && let Ok(Some(subscription)) = state
                .billing_repository
                .find_by_external_subscription_id(&original_transaction_id, "apple")
                .await
            && subscription.realm_id == realm_id
        {
            attributed_user_id = Some(subscription.user_id);
        }

        let attributed_user_id = attributed_user_id.ok_or_else(|| {
            CoreError::BadRequest(format!(
                "apple notification purchaser could not be attributed for transaction {original_transaction_id}"
            ))
        })?;

        let attempt = state
            .purchase_service
            .create_iap_payment_attempt(CreateIapAttemptInput {
                realm_id: realm_id.to_string(),
                user_id: attributed_user_id,
                payment_provider: "apple".to_string(),
                target_type: PurchasableTarget::EntitlementMapping,
                target_id: resolved.mapping.id,
                provider_reference: original_transaction_id.clone(),
                metadata: None,
            })
            .await?;

        fulfill_provider_event(
            state,
            realm_id,
            attempt.id,
            "apple",
            "succeeded",
            original_transaction_id.clone(),
            Utc::now(),
            Some(billing_type),
        )
        .await?;

        record_iap_audit(
            state,
            realm_id,
            AuditAction::IapNotification,
            None,
            Some(ActorType::System),
            original_transaction_id.to_string(),
            serde_json::json!({
                "provider": "apple",
                "notificationType": notification_type_str,
                "productId": product_id,
                "outcome": "purchase_fulfilled",
            }),
        )
        .await;

        Ok(())
    }
    .await;

    match &result {
        Ok(()) => {
            // Fulfilled: the dedup row becomes the processed tombstone; a mark
            // failure leaves it recoverable through the conflict branch.
            if let Err(e) = state
                .billing_repository
                .mark_payment_event_processed(dedup_event_id)
                .await
            {
                tracing::error!(
                    realm_id = %realm_id,
                    original_transaction_id = %original_transaction_id,
                    error = %e,
                    "apple notification fulfilled but marking payment_event processed failed"
                );
            }
        }
        Err(e) => {
            tracing::warn!(
                realm_id = %realm_id,
                original_transaction_id = %original_transaction_id,
                error = %e,
                "apple notification fulfillment failed -- dedup row stays unprocessed for redelivery recovery"
            );
        }
    }
    // Failure exits release the lease so the next duplicate recovers immediately.
    if result.is_err()
        && let Err(e) = state
            .billing_repository
            .release_payment_event_lease(dedup_event_id)
            .await
    {
        tracing::warn!(
            realm_id = %realm_id,
            original_transaction_id = %original_transaction_id,
            error = %e,
            "apple notification failed but the dedup lease release failed -- recovery may skip until the lease expires"
        );
    }
    result
}

/// Notification-path dedup outcome: Skip covers fresh in-flight deliveries and
/// fulfilled-but-unmarked attempts; only Recover re-runs fulfillment.
enum AppleNotificationDedupConflict {
    Skip,
    Recover(Uuid),
}

/// Notification-path sibling of [`resolve_iap_dedup_conflict`], surfaced through
/// Apple's always-200 semantics: anything but a recovery re-run skips quietly.
async fn resolve_apple_notification_dedup_conflict(
    state: &AppState,
    realm_id: &str,
    original_transaction_id: &str,
    existing: &PaymentEvent,
) -> Result<AppleNotificationDedupConflict, CoreError> {
    match claim_iap_dedup_row_for_recovery(
        state,
        realm_id,
        "apple",
        original_transaction_id,
        existing,
        "apple notification prior attempt lookup",
        "apple notification dedup lease claim",
    )
    .await
    {
        Ok(IapDedupRecoveryClaim::Recover(event_id)) => {
            Ok(AppleNotificationDedupConflict::Recover(event_id))
        }
        Ok(_) => Ok(AppleNotificationDedupConflict::Skip),
        Err(e) => Err(CoreError::InternalServerError(e.to_string())),
    }
}

/// Apple REFUND/REVOKE handling, routed by the mapping's billing_type:
/// OneTime revokes attempt-keyed roles + topup credits; NonRenewing expires the
/// subscription and revokes its roles; Recurring cancels via the immediate-cancel
/// path. Idempotency: dedicated payment_event keyed on
/// `{originalTransactionId}:{notificationType}` (never deduped against the purchase).
async fn process_apple_refund_or_revoke(
    state: &AppState,
    realm_id: &str,
    original_transaction_id: &str,
    billing_type: &BillingType,
    notification_type: &herald_infra_iap::apple::models::NotificationTypeV2,
    product_id: &str,
) -> Result<(), CoreError> {
    let notification_type_str = apple_notification_type_str(&Some(notification_type.clone()));

    // Per-notification-type key: a replay is a no-op and never collides with
    // the purchase event (keyed on the bare originalTransactionId).
    let synthetic_event_id = format!("apple:{original_transaction_id}:{notification_type_str}");
    if apple_event_already_processed(state, realm_id, &synthetic_event_id).await? {
        return Ok(());
    }

    // Record the pending dedup row up-front: the live webhook always answers
    // Apple 200, so there is no provider redelivery — this row is what the
    // retry sweep re-runs (see reprocess_apple_event). Promoted to processed
    // only after the revocations succeed.
    match state
        .billing_repository
        .create_payment_event(PaymentEvent {
            id: Uuid::now_v7(),
            realm_id: realm_id.to_string(),
            external_event_id: synthetic_event_id.clone(),
            payment_provider: "apple".to_string(),
            event_type: format!("apple_{notification_type_str}"),
            subscription_id: None,
            payload: serde_json::json!({
                "notificationType": notification_type_str,
                "productId": product_id,
                "originalTransactionId": original_transaction_id,
            }),
            processed: false,
            processing_started_at: None,
            created_at: Utc::now(),
        })
        .await
    {
        Ok(_) => {}
        // A concurrent delivery (or a pending row from the no-attempt branch
        // below) already inserted this event.
        Err(CoreError::DatabaseError(ref msg))
            if crate::webhook_common::is_unique_violation_msg(msg) => {}
        Err(e) => return Err(e),
    }

    // Look up the originating payment_attempt by provider_reference
    // (= originalTransactionId, the idempotency key used at submit_iap_receipt).
    let attempt = state
        .payment_attempt_service
        .get_payment_attempt_by_provider_reference("apple", original_transaction_id)
        .await
        .map_err(|e| {
            CoreError::InternalServerError(format!(
                "apple REFUND/REVOKE attempt lookup failed: {e}"
            ))
        })?;
    let attempt = match attempt {
        Some(a)
            if a.realm_id == realm_id
                && matches!(
                    a.status,
                    PaymentAttemptStatus::Pending | PaymentAttemptStatus::RequiresAction
                ) =>
        {
            // In-flight purchase has not committed grants yet; revoking now would no-op
            // and tombstoning would let concurrent fulfillment stick. Leave pending for retry.
            tracing::warn!(
                realm_id = %realm_id,
                attempt_id = %a.id,
                original_transaction_id = %original_transaction_id,
                notification_type = %notification_type_str,
                "apple REFUND/REVOKE: attempt is still pending — leaving event pending for retry"
            );
            return Err(CoreError::InternalServerError(
                "apple REFUND/REVOKE arrived while purchase attempt is still pending; event left pending for retry"
                    .to_string(),
            ));
        }
        Some(a) if a.realm_id == realm_id => a,
        Some(a) => {
            // The provider-reference lookup is realm-free; a JWS verified for
            // this realm must not revoke another realm's attempt. Promote the
            // pending row in place so the sweep never replays this foreign skip.
            tracing::warn!(
                realm_id = %realm_id,
                attempt_id = %a.id,
                attempt_realm_id = %a.realm_id,
                notification_type = %notification_type_str,
                "apple REFUND/REVOKE: attempt belongs to a different realm — skipping"
            );
            promote_pending_apple_event(
                state,
                realm_id,
                &synthetic_event_id,
                "foreign-realm skip recorded",
            )
            .await?;
            return Ok(());
        }
        None => {
            tracing::warn!(
                realm_id = %realm_id,
                original_transaction_id = %original_transaction_id,
                notification_type = %notification_type_str,
                "apple REFUND/REVOKE: no payment_attempt found for originalTransactionId — \
                 leaving a PENDING retryable event; the retry sweep re-runs the revoke \
                 once the attempt appears"
            );
            // NOT a processed tombstone: a refund racing ahead of the receipt
            // submission must stay live, because the still-signed receipt can
            // fulfill afterwards (its JWS may predate the refund). The row stays
            // processed=false for the retry sweep, which re-runs the revoke from
            // the stored identity fields (no provider redelivery will bring the JWS back).
            let pending = state
                .billing_repository
                .create_payment_event(PaymentEvent {
                    id: Uuid::now_v7(),
                    realm_id: realm_id.to_string(),
                    external_event_id: synthetic_event_id.clone(),
                    payment_provider: "apple".to_string(),
                    event_type: format!("apple_{notification_type_str}"),
                    subscription_id: None,
                    payload: serde_json::json!({
                        "notificationType": notification_type_str,
                        "productId": product_id,
                        "originalTransactionId": original_transaction_id,
                        "outcome": "no_attempt_found_pending_retry",
                    }),
                    processed: false,
                    processing_started_at: None,
                    created_at: Utc::now(),
                })
                .await;
            match pending {
                Ok(_) => {}
                // A concurrent delivery already inserted the pending row.
                Err(CoreError::DatabaseError(ref msg))
                    if crate::webhook_common::is_unique_violation_msg(msg) => {}
                Err(e) => return Err(e),
            }
            return Err(CoreError::InternalServerError(
                "apple REFUND/REVOKE arrived before the purchase attempt; event left pending for retry"
                    .to_string(),
            ));
        }
    };

    match billing_type {
        BillingType::OneTime => {
            // Revoke topup credits (source_id = attempt.id, same as the grant).
            // A missing ledger is an Ok no-op; an Err propagates and the pending
            // payment_event stays retryable (same tier as the role revoke below).
            for bucket_id in crate::webhook_common::captured_bucket_ids(state, &attempt).await? {
                state
                    .points_service
                    .revoke_points_by_source_id(
                        realm_id,
                        attempt.user_id,
                        bucket_id,
                        &attempt.id.to_string(),
                        herald_core::domain::points::entities::RevocationType::RefundRevoke,
                        format!("Apple {notification_type_str} for attempt {}", attempt.id),
                    )
                    .await?;
            }

            crate::webhook_common::revoke_payment_roles_for_source(
                state,
                realm_id,
                attempt.user_id,
                &attempt.id.to_string(),
            )
            .await?;
        }
        BillingType::NonRenewing => {
            // Locate the non-renewing subscription by external_subscription_id
            // (= originalTransactionId at fulfillment time) and expire it.
            let subscription = state
                .billing_repository
                .find_by_external_subscription_id(original_transaction_id, "apple")
                .await?;
            if let Some(sub) = subscription {
                let (sub_id, sub_user_id) = expire_non_renewing_subscription(
                    state,
                    realm_id,
                    "apple",
                    &notification_type_str,
                    original_transaction_id,
                    sub,
                )
                .await;
                // Revoke the subscription's payment roles regardless of the
                // update outcome (source_id = subscription.id); a failure keeps
                // the pending row retryable.
                crate::webhook_common::revoke_payment_roles_for_source(
                    state,
                    realm_id,
                    sub_user_id,
                    &sub_id.to_string(),
                )
                .await?;
            } else {
                tracing::warn!(
                    realm_id = %realm_id,
                    original_transaction_id = %original_transaction_id,
                    "apple REFUND/REVOKE: no non-renewing subscription found; revoking roles by attempt only"
                );
                crate::webhook_common::revoke_payment_roles_for_source(
                    state,
                    realm_id,
                    attempt.user_id,
                    &attempt.id.to_string(),
                )
                .await?;
            }
        }
        BillingType::Recurring => {
            // support-iap §4.1: recurring REFUND/REVOKE must update the
            // subscription state and claw back subscription-sourced points and
            // roles, via the same immediate-cancel the EXPIRED path (and Google
            // voided / Stripe charge.refunded) use — otherwise the idempotency
            // event below would permanently dedupe the reconciliation replay too.
            apple_terminal_cancel_and_revoke(
                state,
                realm_id,
                original_transaction_id,
                &synthetic_event_id,
                &notification_type_str,
                product_id,
                AppleTerminalKind::Refund,
            )
            .await?;
        }
    }

    // Dedupe replays; promote a pending no-attempt row in place instead of colliding.
    if !promote_pending_apple_event(state, realm_id, &synthetic_event_id, "revoke succeeded")
        .await?
    {
        record_idempotent_payment_event(
            state,
            realm_id,
            &synthetic_event_id,
            "apple",
            format!("apple_{notification_type_str}"),
            serde_json::json!({
                "notificationType": notification_type_str,
                "productId": product_id,
                "originalTransactionId": original_transaction_id,
            }),
        )
        .await;
    }

    record_iap_audit(
        state,
        realm_id,
        AuditAction::IapNotification,
        None,
        Some(ActorType::System),
        original_transaction_id.to_string(),
        serde_json::json!({
            "provider": "apple",
            "notificationType": notification_type_str,
            "productId": product_id,
            "outcome": "refund_or_revoke",
        }),
    )
    .await;

    Ok(())
}

/// Load the Apple subscription for a lifecycle notification, enforcing the realm
/// boundary. Ok(None) after recording the idempotency event when none exists
/// here (erroring would only make Apple retry the same dead payload).
async fn apple_subscription_for_lifecycle(
    state: &AppState,
    realm_id: &str,
    original_transaction_id: &str,
    synthetic_event_id: &str,
    notification_type_str: &str,
    product_id: &str,
    outcome: &str,
) -> Result<Option<herald_core::domain::billing::entities::Subscription>, CoreError> {
    let subscription = state
        .billing_repository
        .find_by_external_subscription_id(original_transaction_id, "apple")
        .await?;
    match subscription {
        Some(sub) if sub.realm_id == realm_id => Ok(Some(sub)),
        other => {
            tracing::warn!(
                realm_id = %realm_id,
                original_transaction_id = %original_transaction_id,
                notification_type = %notification_type_str,
                found_realm_id = ?other.map(|s| s.realm_id),
                "apple lifecycle notification: no matching subscription in realm — skipping"
            );
            record_idempotent_payment_event(
                state,
                realm_id,
                synthetic_event_id,
                "apple",
                format!("apple_{notification_type_str}"),
                serde_json::json!({
                    "notificationType": notification_type_str,
                    "productId": product_id,
                    "originalTransactionId": original_transaction_id,
                    "outcome": outcome,
                }),
            )
            .await;
            Ok(None)
        }
    }
}

/// DID_RENEW — advance the period and grant renewal points via the same
/// `handle_subscription_paid(is_renewal=true)` path Stripe uses; the period
/// comes from the signed transaction. Idempotency keyed on the renewal's own
/// `transactionId` so each renewal fulfills exactly once, replays no-op.
#[allow(clippy::too_many_arguments)]
async fn process_apple_renewal(
    state: &AppState,
    realm_id: &str,
    notification: &herald_infra_iap::apple::models::ResponseBodyV2DecodedPayload,
    txn: &herald_infra_iap::apple::models::JWSTransactionDecodedPayload,
    mapping: &herald_core::domain::billing::entities::EntitlementMapping,
    billing_type: &BillingType,
    original_transaction_id: &str,
    product_id: &str,
) -> Result<(), CoreError> {
    let notification_type_str = apple_notification_type_str(&notification.notification_type);

    if billing_type != &BillingType::Recurring {
        // Renewals only exist for auto-renewable subscriptions; record and stop
        // rather than fulfilling through the wrong billing shape.
        tracing::warn!(
            realm_id = %realm_id,
            original_transaction_id = %original_transaction_id,
            billing_type = ?billing_type,
            "apple DID_RENEW for non-recurring mapping — skipping renewal fulfillment"
        );
        record_idempotent_payment_event(
            state,
            realm_id,
            &format!("apple:{original_transaction_id}:{notification_type_str}"),
            "apple",
            format!("apple_{notification_type_str}"),
            serde_json::json!({
                "notificationType": notification_type_str,
                "productId": product_id,
                "outcome": "non_recurring_mapping",
            }),
        )
        .await;
        return Ok(());
    }

    // Fall back to the original id only for degenerate Apple payloads.
    let transaction_id = txn
        .transaction_id
        .clone()
        .unwrap_or_else(|| original_transaction_id.to_string());
    let synthetic_event_id = format!("apple:{original_transaction_id}:renew:{transaction_id}");
    if apple_event_already_processed(state, realm_id, &synthetic_event_id).await? {
        return Ok(());
    }

    let refused_renewal_payload = |outcome: &str| {
        serde_json::json!({
            "notificationType": notification_type_str,
            "productId": product_id,
            "originalTransactionId": original_transaction_id,
            "transactionId": transaction_id,
            "outcome": outcome,
        })
    };

    // Refund/revocation race close: a stale DID_RENEW must not re-activate a
    // clawed-back subscription; recorded as processed so the sweep never replays it.
    if let Some(refund_event_id) =
        apple_refund_or_revoke_recorded(state, realm_id, original_transaction_id).await?
    {
        tracing::warn!(
            realm_id = %realm_id,
            original_transaction_id = %original_transaction_id,
            refund_event_id = %refund_event_id,
            "apple DID_RENEW after recorded REFUND/REVOKE -- refusing renewal fulfillment"
        );
        record_idempotent_payment_event(
            state,
            realm_id,
            &synthetic_event_id,
            "apple",
            format!("apple_{notification_type_str}"),
            refused_renewal_payload("refund_or_revoke_recorded"),
        )
        .await;
        return Ok(());
    }

    let Some(subscription) = apple_subscription_for_lifecycle(
        state,
        realm_id,
        original_transaction_id,
        &synthetic_event_id,
        &notification_type_str,
        product_id,
        "no_subscription",
    )
    .await?
    else {
        return Ok(());
    };

    let period_end = txn.expires_date.ok_or_else(|| {
        CoreError::BadRequest("apple DID_RENEW transaction missing expiresDate".to_string())
    })?;
    let period_start = txn.purchase_date.ok_or_else(|| {
        CoreError::BadRequest("apple DID_RENEW transaction missing purchaseDate".to_string())
    })?;
    if period_start >= period_end {
        return Err(CoreError::BadRequest(
            "apple DID_RENEW transaction has a degenerate (start >= end) period".to_string(),
        ));
    }

    let user_id = subscription.user_id;
    // Canceled is what REFUND/REVOKE stamp after clawback; a stale DID_RENEW
    // must not flip it back to Active and re-grant the refunded period.
    if matches!(subscription.status, SubscriptionStatus::Canceled) {
        tracing::warn!(
            realm_id = %realm_id,
            subscription_id = %subscription.id,
            original_transaction_id = %original_transaction_id,
            "apple DID_RENEW for canceled (refunded/revoked) subscription -- refusing reactivation"
        );
        record_idempotent_payment_event(
            state,
            realm_id,
            &synthetic_event_id,
            "apple",
            format!("apple_{notification_type_str}"),
            refused_renewal_payload("canceled_subscription"),
        )
        .await;
        return Ok(());
    }
    let subscription_id = subscription.id;
    let now = Utc::now();
    match state
        .billing_repository
        .advance_renewal_period_if_not_canceled(subscription_id, period_start, period_end, now)
        .await
    {
        Ok(true) => {}
        Ok(false) => {
            tracing::warn!(
                realm_id = %realm_id,
                subscription_id = %subscription_id,
                original_transaction_id = %original_transaction_id,
                "apple DID_RENEW: subscription became canceled concurrently -- refusing reactivation"
            );
            record_idempotent_payment_event(
                state,
                realm_id,
                &synthetic_event_id,
                "apple",
                format!("apple_{notification_type_str}"),
                refused_renewal_payload("canceled_subscription"),
            )
            .await;
            return Ok(());
        }
        Err(e) => {
            tracing::warn!(
                realm_id = %realm_id,
                subscription_id = %subscription_id,
                error = %e,
                "apple DID_RENEW: failed to advance subscription period (best-effort; grant continues)"
            );
        }
    }

    // Disabled mapping (§4.1): projection landed, grants skipped; re-enabling resumes at next renewal.
    if !mapping.enabled {
        tracing::info!(
            realm_id = %realm_id,
            subscription_id = %subscription_id,
            original_transaction_id = %original_transaction_id,
            "apple DID_RENEW for disabled mapping — projection advanced, grants skipped"
        );
        record_idempotent_payment_event(
            state,
            realm_id,
            &synthetic_event_id,
            "apple",
            format!("apple_{notification_type_str}"),
            refused_renewal_payload("mapping_disabled"),
        )
        .await;
        return Ok(());
    }

    state
        .subscription_service
        .handle_subscription_paid(
            user_id,
            subscription_id,
            realm_id,
            mapping,
            true,
            period_start,
            period_end,
            // Option since upstream 7.0; the callee ignores the provider event id.
            String::new(),
        )
        .await?;

    tracing::info!(
        realm_id = %realm_id,
        user_id = %user_id,
        subscription_id = %subscription_id,
        original_transaction_id = %original_transaction_id,
        transaction_id = %transaction_id,
        period_start = %period_start,
        period_end = %period_end,
        "apple DID_RENEW: subscription renewed and renewal grant executed"
    );

    record_idempotent_payment_event(
        state,
        realm_id,
        &synthetic_event_id,
        "apple",
        format!("apple_{notification_type_str}"),
        serde_json::json!({
            "notificationType": notification_type_str,
            "productId": product_id,
            "originalTransactionId": original_transaction_id,
            "transactionId": transaction_id,
        }),
    )
    .await;

    record_iap_audit(
        state,
        realm_id,
        AuditAction::IapNotification,
        None,
        Some(ActorType::System),
        original_transaction_id.to_string(),
        serde_json::json!({
            "provider": "apple",
            "notificationType": notification_type_str,
            "productId": product_id,
            "transactionId": transaction_id,
            "outcome": "renewed",
        }),
    )
    .await;

    Ok(())
}

/// Which terminal Apple notification is being applied.
#[derive(Clone, Copy)]
enum AppleTerminalKind {
    /// REFUND/REVOKE on a recurring product: canceled now, paid period end forwarded to the revoke.
    Refund,
    /// EXPIRED / GRACE_PERIOD_EXPIRED: natural end, no cancel timestamp or period end.
    Expiry,
}

/// Shared terminal lifecycle handling: flip the subscription to the kind's
/// terminal status (best-effort), then revoke via the same immediate-cancel
/// every provider's terminal notification applies.
async fn apple_terminal_cancel_and_revoke(
    state: &AppState,
    realm_id: &str,
    original_transaction_id: &str,
    synthetic_event_id: &str,
    notification_type_str: &str,
    product_id: &str,
    kind: AppleTerminalKind,
) -> Result<(), CoreError> {
    let Some(mut subscription) = apple_subscription_for_lifecycle(
        state,
        realm_id,
        original_transaction_id,
        synthetic_event_id,
        notification_type_str,
        product_id,
        "no_subscription",
    )
    .await?
    else {
        return Ok(());
    };

    let user_id = subscription.user_id;
    let subscription_id = subscription.id;
    let entitlement_key = subscription.entitlement_key.clone();
    let period_end = match kind {
        AppleTerminalKind::Refund => subscription.current_period_end,
        AppleTerminalKind::Expiry => None,
    };

    if subscription.status != kind.terminal_status() {
        subscription.status = kind.terminal_status();
        if matches!(kind, AppleTerminalKind::Refund) {
            subscription.cancel_at = Some(Utc::now());
        }
        subscription.synced_at = Some(Utc::now());
        subscription.updated_at = Utc::now();
        if let Err(e) = state
            .billing_repository
            .update_subscription(subscription)
            .await
        {
            tracing::warn!(
                realm_id = %realm_id,
                original_transaction_id = %original_transaction_id,
                error = %e,
                "{}",
                kind.update_failure_label()
            );
        }
    }

    state
        .subscription_service
        .handle_subscription_cancel(
            user_id,
            realm_id,
            subscription_id,
            herald_core::domain::points::subscription_service::CancelMode::ImmediateCancel,
            period_end,
            Some(&entitlement_key),
        )
        .await?;
    Ok(())
}

impl AppleTerminalKind {
    fn terminal_status(self) -> SubscriptionStatus {
        match self {
            Self::Refund => SubscriptionStatus::Canceled,
            Self::Expiry => SubscriptionStatus::Expired,
        }
    }

    fn update_failure_label(self) -> &'static str {
        match self {
            Self::Refund => {
                "apple REFUND/REVOKE: failed to set recurring subscription Canceled \
                 (best-effort; revoke continues)"
            }
            Self::Expiry => "apple expiration: failed to mark subscription Expired",
        }
    }
}

/// EXPIRED / GRACE_PERIOD_EXPIRED — mark Expired and route the same
/// immediate-cancel revocation the Stripe subscription.deleted handler uses.
async fn process_apple_expiration(
    state: &AppState,
    realm_id: &str,
    notification: &herald_infra_iap::apple::models::ResponseBodyV2DecodedPayload,
    original_transaction_id: &str,
    product_id: &str,
) -> Result<(), CoreError> {
    let notification_type_str = apple_notification_type_str(&notification.notification_type);
    let synthetic_event_id = format!("apple:{original_transaction_id}:{notification_type_str}");
    if apple_event_already_processed(state, realm_id, &synthetic_event_id).await? {
        return Ok(());
    }

    apple_terminal_cancel_and_revoke(
        state,
        realm_id,
        original_transaction_id,
        &synthetic_event_id,
        &notification_type_str,
        product_id,
        AppleTerminalKind::Expiry,
    )
    .await?;

    record_idempotent_payment_event(
        state,
        realm_id,
        &synthetic_event_id,
        "apple",
        format!("apple_{notification_type_str}"),
        serde_json::json!({
            "notificationType": notification_type_str,
            "productId": product_id,
            "originalTransactionId": original_transaction_id,
        }),
    )
    .await;

    record_iap_audit(
        state,
        realm_id,
        AuditAction::IapNotification,
        None,
        Some(ActorType::System),
        original_transaction_id.to_string(),
        serde_json::json!({
            "provider": "apple",
            "notificationType": notification_type_str,
            "productId": product_id,
            "outcome": "expired",
        }),
    )
    .await;

    Ok(())
}

/// DID_FAIL_TO_RENEW — renewal charge failed. GRACE_PERIOD: stretch the period
/// end to the verified grace expiration, stay Active. BILLING_RETRY: PastDue,
/// no revoke (Stripe payment_failed posture; recovery via DID_RENEW, terminal
/// failure via EXPIRED).
#[allow(clippy::too_many_arguments)]
async fn process_apple_renewal_failure(
    state: &AppState,
    realm_id: &str,
    verifier: &AppleVerifier,
    notification: &herald_infra_iap::apple::models::ResponseBodyV2DecodedPayload,
    original_transaction_id: &str,
    product_id: &str,
) -> Result<(), CoreError> {
    use herald_infra_iap::apple::models::Subtype;

    let notification_type_str = apple_notification_type_str(&notification.notification_type);
    let in_grace = notification.subtype == Some(Subtype::GracePeriod);
    // Key on the state transition (grace vs retry): repeats dedupe, later transitions land.
    let outcome = if in_grace {
        "grace_period"
    } else {
        "billing_retry"
    };
    let synthetic_event_id =
        format!("apple:{original_transaction_id}:{notification_type_str}:{outcome}");
    if apple_event_already_processed(state, realm_id, &synthetic_event_id).await? {
        return Ok(());
    }

    let Some(mut subscription) = apple_subscription_for_lifecycle(
        state,
        realm_id,
        original_transaction_id,
        &synthetic_event_id,
        &notification_type_str,
        product_id,
        "no_subscription",
    )
    .await?
    else {
        return Ok(());
    };

    if in_grace {
        // Absent/unverifiable renewal info leaves the period untouched (fail closed on data, not access).
        let signed_renewal_info = notification
            .data
            .as_ref()
            .and_then(|d| d.signed_renewal_info.as_deref());
        let grace_until = match signed_renewal_info {
            Some(jws) => {
                verifier
                    .verify_signed_renewal_info(jws)
                    .map_err(iap_error_to_core_error)?
                    .grace_period_expires_date
            }
            None => None,
        };
        if let Some(grace_until) = grace_until {
            if subscription
                .current_period_end
                .is_none_or(|end| end < grace_until)
            {
                subscription.current_period_end = Some(grace_until);
                subscription.synced_at = Some(Utc::now());
                subscription.updated_at = Utc::now();
                if let Err(e) = state
                    .billing_repository
                    .update_subscription(subscription)
                    .await
                {
                    tracing::warn!(
                        realm_id = %realm_id,
                        original_transaction_id = %original_transaction_id,
                        error = %e,
                        "apple grace period: failed to extend period end"
                    );
                }
            }
            tracing::info!(
                realm_id = %realm_id,
                original_transaction_id = %original_transaction_id,
                grace_until = %grace_until,
                "apple DID_FAIL_TO_RENEW in grace: access extended to grace expiration"
            );
        }
    } else if subscription.status == SubscriptionStatus::Active {
        subscription.status = SubscriptionStatus::PastDue;
        subscription.synced_at = Some(Utc::now());
        subscription.updated_at = Utc::now();
        if let Err(e) = state
            .billing_repository
            .update_subscription(subscription)
            .await
        {
            tracing::warn!(
                realm_id = %realm_id,
                original_transaction_id = %original_transaction_id,
                error = %e,
                "apple billing retry: failed to mark subscription PastDue"
            );
        }
    }

    record_idempotent_payment_event(
        state,
        realm_id,
        &synthetic_event_id,
        "apple",
        format!("apple_{notification_type_str}"),
        serde_json::json!({
            "notificationType": notification_type_str,
            "productId": product_id,
            "originalTransactionId": original_transaction_id,
            "outcome": outcome,
        }),
    )
    .await;

    record_iap_audit(
        state,
        realm_id,
        AuditAction::IapNotification,
        None,
        Some(ActorType::System),
        original_transaction_id.to_string(),
        serde_json::json!({
            "provider": "apple",
            "notificationType": notification_type_str,
            "productId": product_id,
            "outcome": outcome,
        }),
    )
    .await;

    Ok(())
}

/// DID_CHANGE_RENEWAL_STATUS — off: cancel at period end (ScheduledCancel
/// posture, access continues); on: clear the schedule. No points action.
async fn process_apple_renewal_status_change(
    state: &AppState,
    realm_id: &str,
    verifier: &AppleVerifier,
    notification: &herald_infra_iap::apple::models::ResponseBodyV2DecodedPayload,
    original_transaction_id: &str,
    product_id: &str,
) -> Result<(), CoreError> {
    use herald_infra_iap::apple::models::AutoRenewStatus;

    let notification_type_str = apple_notification_type_str(&notification.notification_type);

    // The auto-renew flag lives on the verified renewal info; without it, nothing actionable.
    let signed_renewal_info = notification
        .data
        .as_ref()
        .and_then(|d| d.signed_renewal_info.as_deref());
    let Some(signed_renewal_info) = signed_renewal_info else {
        tracing::warn!(
            realm_id = %realm_id,
            original_transaction_id = %original_transaction_id,
            "apple DID_CHANGE_RENEWAL_STATUS missing signedRenewalInfo — skipping"
        );
        return Ok(());
    };
    let auto_renew_on = verifier
        .verify_signed_renewal_info(signed_renewal_info)
        .map_err(iap_error_to_core_error)?
        .auto_renew_status
        == Some(AutoRenewStatus::On);

    // Key on the resulting state: off→off dedupes, a later on flips back.
    let outcome = if auto_renew_on {
        "auto_renew_on"
    } else {
        "auto_renew_off"
    };
    let synthetic_event_id =
        format!("apple:{original_transaction_id}:{notification_type_str}:{outcome}");
    if apple_event_already_processed(state, realm_id, &synthetic_event_id).await? {
        return Ok(());
    }

    let Some(mut subscription) = apple_subscription_for_lifecycle(
        state,
        realm_id,
        original_transaction_id,
        &synthetic_event_id,
        &notification_type_str,
        product_id,
        "no_subscription",
    )
    .await?
    else {
        return Ok(());
    };

    if auto_renew_on {
        subscription.cancel_at_period_end = false;
        subscription.cancel_at = None;
        if subscription.status == SubscriptionStatus::ScheduledCancel {
            subscription.status = SubscriptionStatus::Active;
        }
    } else {
        subscription.cancel_at_period_end = true;
        subscription.cancel_at = subscription.current_period_end;
    }
    subscription.synced_at = Some(Utc::now());
    subscription.updated_at = Utc::now();
    if let Err(e) = state
        .billing_repository
        .update_subscription(subscription)
        .await
    {
        tracing::warn!(
            realm_id = %realm_id,
            original_transaction_id = %original_transaction_id,
            error = %e,
            "apple DID_CHANGE_RENEWAL_STATUS: failed to update subscription"
        );
    }

    tracing::info!(
        realm_id = %realm_id,
        original_transaction_id = %original_transaction_id,
        auto_renew_on,
        "apple DID_CHANGE_RENEWAL_STATUS: subscription cancel schedule updated"
    );

    record_idempotent_payment_event(
        state,
        realm_id,
        &synthetic_event_id,
        "apple",
        format!("apple_{notification_type_str}"),
        serde_json::json!({
            "notificationType": notification_type_str,
            "productId": product_id,
            "originalTransactionId": original_transaction_id,
            "outcome": outcome,
        }),
    )
    .await;

    record_iap_audit(
        state,
        realm_id,
        AuditAction::IapNotification,
        None,
        Some(ActorType::System),
        original_transaction_id.to_string(),
        serde_json::json!({
            "provider": "apple",
            "notificationType": notification_type_str,
            "productId": product_id,
            "outcome": outcome,
        }),
    )
    .await;

    Ok(())
}

// The signatures below are a frozen contract consumed by compensation.rs and
// the worker reconciliation job; the argument list and return type MUST NOT change.
// Unlike Stripe/Creem (which replay event streams), Apple/Google replay current
// state — the job constructs a synthetic payload from the provider API response.

/// SIGNATURE CONTRACT (MUST NOT change). The worker hands `{ "signedPayload": <JWS> }`
/// (raw JWS from getNotificationHistory); we run the exact live-webhook path
/// (`process_apple_notification`, idempotent on originalTransactionId) so
/// compensation is byte-for-byte consistent with live notifications.
pub async fn reprocess_apple_event(
    state: AppState,
    realm_id: String,
    payload: Value,
    _event_type: String,
) -> Result<(), CoreError> {
    if let Some(signed_payload) = payload.get("signedPayload").and_then(|v| v.as_str()) {
        // Live-notification domain path handles creds, JWS verification, mapping,
        // idempotency and fulfillment; duplicates short-circuit inside it.
        return process_apple_notification(&state, &realm_id, signed_payload).await;
    }

    // Retry-sweep shape: a `no_attempt_found_pending_retry` row is a REFUND/REVOKE
    // that arrived before its purchase attempt; it carries the decoded identity
    // instead of the raw JWS (Apple never redelivers it). Re-run the revoke from
    // those fields; while no attempt exists the call re-inserts the pending row
    // and errors, keeping it retryable.
    let original_transaction_id = payload
        .get("originalTransactionId")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            CoreError::BadRequest("apple reprocess payload missing signedPayload field".to_string())
        })?;
    let notification_type_str = payload
        .get("notificationType")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            CoreError::BadRequest(
                "apple reprocess payload missing notificationType field".to_string(),
            )
        })?;
    let product_id = payload
        .get("productId")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            CoreError::BadRequest("apple reprocess payload missing productId field".to_string())
        })?;

    // notificationType is the serde JSON form of the enum, parses back verbatim.
    let notification_type = serde_json::from_str::<
        herald_infra_iap::apple::models::NotificationTypeV2,
    >(notification_type_str)
    .map_err(|e| {
        CoreError::BadRequest(format!(
            "apple reprocess payload has unparseable notificationType: {e}"
        ))
    })?;
    let resolved = resolve_entitlement_mapping(&state, &realm_id, "apple", product_id, None, None)
        .await
        .map_err(|e| CoreError::BadRequest(e.to_string()))?;
    let billing_type = resolved.mapping.billing_type.ok_or_else(|| {
        CoreError::BadRequest(format!(
            "apple mapping '{}' has no billing_type",
            resolved.mapping.id
        ))
    })?;

    process_apple_refund_or_revoke(
        &state,
        &realm_id,
        original_transaction_id,
        &billing_type,
        &notification_type,
        product_id,
    )
    .await
}

/// Google replay idempotency key. Renewals anchor on the period's `expiryTime`:
/// the poll re-emits `subscription.renewed` per period, so a bare
/// token+event_type key would permanently short-circuit renewal #2+ (points
/// stop, projection stalls). Other event types occur at most once per token.
/// A renewal without expiryTime cannot advance the period, so the bare key is
/// safe (replays are no-ops).
fn google_replay_event_id(purchase_token: &str, event_type: &str, payload: &Value) -> String {
    if event_type == "subscription.renewed"
        && let Some(expiry) = payload
            .get("expiryTime")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
    {
        return format!("google:{purchase_token}:{event_type}:{expiry}");
    }
    format!("google:{purchase_token}:{event_type}")
}

/// Billing-type route for a Google replay: from the payload's productId, or
/// reverse-looked-up from Herald's own state (voided refunds and 404-expiry
/// replays carry no productId; a payload-keyed lookup would NoMapping-fail).
enum GoogleReplayRoute {
    /// One-time purchase: revoke keyed on the payment_attempt, no mapping needed.
    OneTime,
    /// Non-renewing: expire in place + revoke payment roles by entitlement_key.
    NonRenewing { entitlement_key: String },
    /// Recurring: sync path needs the mapping (product id is
    /// resolved.mapping.external_product_id; the pair cannot diverge).
    Recurring { resolved: Box<ResolvedEntitlement> },
}

/// SIGNATURE CONTRACT (MUST NOT change). Payload: subscription lifecycle
/// `{purchaseToken, subscriptionState, heraldStatus, previousStatus, productId,
/// expiryTime}` or voided refund `{purchaseToken, purchaseType, voidedTimeMillis,
/// orderId}`. Idempotent on the purchaseToken (renewals anchor on period expiry);
/// payment_event-based, symmetric with Stripe/Creem/Apple.
pub async fn reprocess_google_event(
    state: AppState,
    realm_id: String,
    payload: Value,
    event_type: String,
) -> Result<(), CoreError> {
    let purchase_token = payload
        .get("purchaseToken")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            CoreError::BadRequest("google reprocess payload missing purchaseToken".to_string())
        })?;

    // Idempotency: a processed payment_event for this synthetic id → skip.
    // event_type is part of the id so a transition (renewed → expired) is not
    // deduped against the earlier renewed replay.
    let synthetic_event_id = google_replay_event_id(purchase_token, &event_type, &payload);
    let saved_event = match state
        .billing_repository
        .find_payment_event_by_external_id(&realm_id, &synthetic_event_id, "google")
        .await?
    {
        Some(existing) if existing.processed => {
            tracing::info!(
                realm_id = %realm_id,
                event_type = %event_type,
                "google reprocess: event already processed, skipping"
            );
            return Ok(());
        }
        // Prior replay's fulfillment failed (processed=false): re-run the domain
        // replay here, else the sweep would mark it processed unfulfilled.
        Some(existing) => {
            tracing::warn!(
                realm_id = %realm_id,
                event_type = %event_type,
                payment_event_id = %existing.id,
                "google reprocess: prior replay left the event unprocessed — re-running"
            );
            existing
        }
        // Record up-front (processed=false) so a concurrent replay can't double-process.
        None => match state
            .billing_repository
            .create_payment_event(PaymentEvent {
                id: Uuid::now_v7(),
                realm_id: realm_id.clone(),
                external_event_id: synthetic_event_id.clone(),
                payment_provider: "google".to_string(),
                event_type: event_type.clone(),
                subscription_id: None,
                payload: payload.clone(),
                processed: false,
                processing_started_at: Some(Utc::now()),
                created_at: Utc::now(),
            })
            .await
        {
            Ok(event) => event,
            Err(CoreError::DatabaseError(ref msg))
                if msg.contains("unique constraint") || msg.contains("duplicate key") =>
            {
                // Concurrent replay already inserted this event.
                tracing::info!(
                    realm_id = %realm_id,
                    event_type = %event_type,
                    "google reprocess: concurrent insert detected, event already handled"
                );
                return Ok(());
            }
            Err(e) => return Err(e),
        },
    };

    // A mapped heraldStatus rides the payload; refunds record the lifecycle
    // change (clawback runs via the points service at terminal state).
    let herald_status = payload
        .get("heraldStatus")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| match event_type.as_str() {
            "subscription.renewed" => "active".to_string(),
            "subscription.expired" => "expired".to_string(),
            "subscription.past_due" => "past_due".to_string(),
            "subscription.refund" => "canceled".to_string(),
            _ => "active".to_string(),
        });
    let new_status = herald_status
        .parse::<SubscriptionStatus>()
        .unwrap_or(SubscriptionStatus::Active);

    let payload_product_id = payload
        .get("productId")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let expiry_time = payload
        .get("expiryTime")
        .and_then(|v| v.as_str())
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&Utc));

    // billing_type routes fulfillment: OneTime never creates a subscription row
    // (attempt-keyed revoke); NonRenewing expires in place; Recurring syncs.
    // Without a productId, reverse the route from Herald's own state: the
    // subscription row snapshotted billing_type + external_product_id at
    // fulfillment, and a token with no subscription row routes to the
    // attempt-keyed one-time revoke (realm-checks, no-ops if no attempt).
    let (route, audit_product_id) = match payload_product_id {
        Some(product_id) => {
            // Resolve the mapping for bucket_id/entitlement_key; a missing
            // mapping errors so the next sweep retries after the admin fixes it.
            let resolved =
                resolve_entitlement_mapping(&state, &realm_id, "google", &product_id, None, None)
                    .await?;
            let route = match resolved.mapping.billing_type {
                Some(BillingType::OneTime) => GoogleReplayRoute::OneTime,
                Some(BillingType::NonRenewing) => GoogleReplayRoute::NonRenewing {
                    entitlement_key: resolved.entitlement_key.clone(),
                },
                // Recurring (or unmapped billing_type → sync path for compatibility).
                _ => GoogleReplayRoute::Recurring {
                    resolved: Box::new(resolved),
                },
            };
            (route, Some(product_id))
        }
        None => match state
            .billing_repository
            .find_by_external_subscription_id(purchase_token, "google")
            .await?
        {
            Some(sub) if sub.realm_id == realm_id => {
                let audit_product_id = Some(sub.external_product_id.clone());
                let route = match sub.billing_type {
                    BillingType::NonRenewing => GoogleReplayRoute::NonRenewing {
                        entitlement_key: sub.entitlement_key.clone(),
                    },
                    _ => {
                        let resolved = resolve_entitlement_mapping(
                            &state,
                            &realm_id,
                            "google",
                            &sub.external_product_id,
                            None,
                            None,
                        )
                        .await?;
                        GoogleReplayRoute::Recurring {
                            resolved: Box::new(resolved),
                        }
                    }
                };
                (route, audit_product_id)
            }
            // No subscription row here: cross-realm collision or subscription-less purchase;
            // the attempt-keyed one-time revoke handles both.
            _ => (GoogleReplayRoute::OneTime, None),
        },
    };

    match route {
        GoogleReplayRoute::OneTime => {
            reprocess_google_one_time_revoke(&state, &realm_id, purchase_token, &event_type)
                .await?;
        }
        GoogleReplayRoute::NonRenewing { entitlement_key } => {
            reprocess_google_non_renewing_revoke(
                &state,
                &realm_id,
                purchase_token,
                &event_type,
                &entitlement_key,
            )
            .await?;
        }
        GoogleReplayRoute::Recurring { resolved } => {
            reprocess_google_recurring_sync(
                &state,
                &realm_id,
                purchase_token,
                &resolved.mapping.external_product_id,
                &resolved.mapping,
                &event_type,
                new_status,
                expiry_time,
                payload.clone(),
            )
            .await?;
        }
    }

    // Mark processed so the next sweep dedups it.
    if let Err(e) = state
        .billing_repository
        .mark_payment_event_processed(saved_event.id)
        .await
    {
        tracing::error!(
            realm_id = %realm_id,
            event_type = %event_type,
            error = %e,
            "google reprocess: sync succeeded but failed to mark payment_event processed — may reprocess next sweep"
        );
    }

    record_iap_audit(
        &state,
        &realm_id,
        AuditAction::IapNotification,
        None,
        Some(ActorType::System),
        purchase_token.to_string(),
        serde_json::json!({
            "provider": "google",
            "eventType": event_type,
            "productId": audit_product_id,
            "outcome": "reconciled",
        }),
    )
    .await;

    Ok(())
}

/// Google one-time revocation (voided/refund): revoke credits + payment roles
/// keyed on the originating payment_attempt (missing ledger is a no-op).
async fn reprocess_google_one_time_revoke(
    state: &AppState,
    realm_id: &str,
    purchase_token: &str,
    event_type: &str,
) -> Result<(), CoreError> {
    // purchaseToken is the provider_reference written at attempt creation.
    let attempt = state
        .payment_attempt_service
        .get_payment_attempt_by_provider_reference("google", purchase_token)
        .await
        .map_err(|e| {
            CoreError::InternalServerError(format!(
                "google one-time revoke: attempt lookup failed: {e}"
            ))
        })?;
    let attempt = match attempt {
        Some(a)
            if a.realm_id == realm_id
                && matches!(
                    a.status,
                    PaymentAttemptStatus::Pending | PaymentAttemptStatus::RequiresAction
                ) =>
        {
            tracing::warn!(
                realm_id = %realm_id,
                attempt_id = %a.id,
                event_type = %event_type,
                "google one-time revoke: attempt still pending — leaving event unprocessed for retry"
            );
            return Err(CoreError::InternalServerError(
                "google one-time revoke: purchase attempt still pending; retry later".to_string(),
            ));
        }
        Some(a) if a.realm_id == realm_id => a,
        // The provider-reference lookup is realm-free; never revoke another realm's attempt.
        Some(a) => {
            tracing::warn!(
                realm_id = %realm_id,
                attempt_id = %a.id,
                attempt_realm_id = %a.realm_id,
                event_type = %event_type,
                "google one-time revoke: attempt belongs to a different realm — skipping"
            );
            return Ok(());
        }
        None => {
            // Untracked/pre-Herald voided purchase: mark processed so retry job does not starve.
            // Late submit_iap_receipt is still blocked by find_payment_event_by_external_id.
            tracing::warn!(
                realm_id = %realm_id,
                event_type = %event_type,
                "google one-time revoke: no payment_attempt found — marking event processed (late submit still blocked by event row)"
            );
            return Ok(());
        }
    };

    // Revoke credits (source_id = attempt.id); an Err propagates so the
    // synthetic row stays retryable.
    for bucket_id in crate::webhook_common::captured_bucket_ids(state, &attempt).await? {
        state
            .points_service
            .revoke_points_by_source_id(
                realm_id,
                attempt.user_id,
                bucket_id,
                &attempt.id.to_string(),
                herald_core::domain::points::entities::RevocationType::RefundRevoke,
                format!(
                    "Google {event_type} voided/refund for attempt {}",
                    attempt.id
                ),
            )
            .await?;
    }

    // A failure keeps the synthetic row retryable.
    crate::webhook_common::revoke_payment_roles_for_source(
        state,
        realm_id,
        attempt.user_id,
        &attempt.id.to_string(),
    )
    .await?;

    // One-time purchases have no subscription row → null subscriptionId.
    state
        .webhook_outbound
        .emit(vec![refunded_event(realm_id, attempt.user_id, None)])
        .await;

    Ok(())
}

/// pay_model §4.2 (US-NR-002/005): transition a revoked non-renewing
/// subscription to Expired with a history event from the pre-update state.
/// Both writes best-effort; returns (id, user_id) for source-keyed revocation.
async fn expire_non_renewing_subscription(
    state: &AppState,
    realm_id: &str,
    provider: &str,
    event_label: &str,
    external_ref: &str,
    subscription: herald_core::domain::billing::entities::Subscription,
) -> (Uuid, Uuid) {
    let subscription_id = subscription.id;
    let subscription_user_id = subscription.user_id;
    if subscription.status == SubscriptionStatus::Expired {
        tracing::info!(
            realm_id = %realm_id,
            subscription_id = %subscription_id,
            provider = %provider,
            "non-renewing revoke: subscription already Expired"
        );
        return (subscription_id, subscription_user_id);
    }
    let history_event = SubscriptionHistoryService::create_subscription_expired_event(
        &subscription,
        Some(format!("iap:{provider}:{event_label}")),
    );
    let mut sub = subscription;
    sub.status = SubscriptionStatus::Expired;
    sub.synced_at = Some(Utc::now());
    sub.updated_at = Utc::now();
    if let Err(e) = state.billing_repository.update_subscription(sub).await {
        tracing::warn!(
            realm_id = %realm_id,
            external_ref = %external_ref,
            error = %e,
            "non-renewing revoke: failed to set subscription Expired (best-effort)"
        );
    }
    if let Err(e) = state
        .billing_repository
        .save_history_event(history_event)
        .await
    {
        tracing::warn!(
            realm_id = %realm_id,
            external_ref = %external_ref,
            error = %e,
            "non-renewing revoke: failed to record Expired history event (best-effort)"
        );
    }
    (subscription_id, subscription_user_id)
}

/// Google non-renewing revocation: expire the subscription + revoke its roles.
async fn reprocess_google_non_renewing_revoke(
    state: &AppState,
    realm_id: &str,
    purchase_token: &str,
    event_type: &str,
    entitlement_key: &str,
) -> Result<(), CoreError> {
    let subscription = state
        .billing_repository
        .find_by_external_subscription_id(purchase_token, "google")
        .await?;
    let subscription = match subscription {
        Some(s) if s.realm_id == realm_id => s,
        // The external-subscription lookup is realm-free; realm guard mirrors
        // the one-time revoke's attempt check.
        Some(s) => {
            tracing::warn!(
                realm_id = %realm_id,
                subscription_id = %s.id,
                subscription_realm_id = %s.realm_id,
                event_type = %event_type,
                "google non-renewing revoke: subscription belongs to a different realm — skipping"
            );
            return Ok(());
        }
        None => {
            tracing::warn!(
                realm_id = %realm_id,
                event_type = %event_type,
                entitlement_key = %entitlement_key,
                "google non-renewing revoke: no subscription found — nothing to expire/revoke"
            );
            return Ok(());
        }
    };

    let (subscription_id, subscription_user_id) = expire_non_renewing_subscription(
        state,
        realm_id,
        "google",
        event_type,
        purchase_token,
        subscription,
    )
    .await;

    // Revoke roles (source_id = subscription.id); a failure keeps the row retryable.
    crate::webhook_common::revoke_payment_roles_for_source(
        state,
        realm_id,
        subscription_user_id,
        &subscription_id.to_string(),
    )
    .await?;

    Ok(())
}

/// Google recurring state transition via sync_subscription, with renewal grants
/// on `subscription.renewed` and immediate-cancel revocation on terminal states.
#[allow(clippy::too_many_arguments)]
async fn reprocess_google_recurring_sync(
    state: &AppState,
    realm_id: &str,
    purchase_token: &str,
    product_id: &str,
    mapping: &EntitlementMapping,
    event_type: &str,
    new_status: SubscriptionStatus,
    expiry_time: Option<DateTime<Utc>>,
    payload: Value,
) -> Result<(), CoreError> {
    // Cancel flags computed before moving new_status (not Copy).
    let is_cancelled = matches!(new_status, SubscriptionStatus::Canceled);
    let is_scheduled_cancel = matches!(
        new_status,
        SubscriptionStatus::ScheduledCancel | SubscriptionStatus::Canceled
    );

    let synced = sync_subscription(
        state,
        SyncSubscriptionInput {
            provider: "google",
            realm_id: realm_id.to_string(),
            user_id: None,
            external_subscription_id: purchase_token.to_string(),
            external_product_id: product_id.to_string(),
            entitlement_key: mapping.entitlement_key.clone(),
            external_price_id: None,
            provider_metadata: Some(payload),
            status: new_status,
            current_period_start: None,
            current_period_end: expiry_time,
            cancel_at_period_end: is_scheduled_cancel,
            cancel_at: if is_cancelled { Some(Utc::now()) } else { None },
            existing_subscription: None,
        },
    )
    .await?;

    let Some((subscription, previous)) = synced else {
        return Ok(());
    };

    if matches!(
        subscription.status,
        SubscriptionStatus::Canceled | SubscriptionStatus::Expired
    ) {
        state
            .subscription_service
            .handle_subscription_cancel(
                subscription.user_id,
                realm_id,
                subscription.id,
                herald_core::domain::points::subscription_service::CancelMode::ImmediateCancel,
                subscription.current_period_end,
                Some(&subscription.entitlement_key),
            )
            .await?;
    } else if event_type == "subscription.renewed" && mapping.enabled {
        let period_end = subscription.current_period_end.ok_or_else(|| {
            CoreError::BadRequest(
                "google renewal is missing the subscription period end".to_string(),
            )
        })?;
        let period_start = previous
            .as_ref()
            .and_then(|prior| prior.current_period_end)
            .or(subscription.current_period_start)
            .unwrap_or_else(Utc::now);
        if period_start < period_end {
            state
                .subscription_service
                .handle_subscription_paid(
                    subscription.user_id,
                    subscription.id,
                    realm_id,
                    mapping,
                    true,
                    period_start,
                    period_end,
                    format!("google:{purchase_token}:{event_type}"),
                )
                .await?;
        } else {
            tracing::warn!(
                %realm_id,
                subscription_id = %subscription.id,
                %period_start,
                %period_end,
                "google renewal has no advancing period; renewal grant skipped"
            );
        }
    }
    Ok(())
}

fn iap_error_to_api_error(e: IapError) -> ApiError {
    match e {
        IapError::NotConfigured { .. } => ApiError::not_found(e.to_string()),
        IapError::OwnershipMismatch { .. } => ApiError::conflict("ownership_mismatch".to_string()),
        IapError::AppleVerification(_) => {
            ApiError::unprocessable_entity("verification_failed".to_string())
        }
        IapError::GoogleApi { .. } => {
            ApiError::unprocessable_entity("verification_failed".to_string())
        }
        IapError::AlreadyConsumed => ApiError::unprocessable_entity("already_consumed".to_string()),
        IapError::InvalidPathSegment(_) => {
            ApiError::unprocessable_entity("verification_failed".to_string())
        }
        IapError::ServiceAccountAuth(_) | IapError::Transport(_) | IapError::Json(_) => {
            ApiError::internal(e.to_string())
        }
    }
}

/// Map `IapError` to `CoreError` for the always-200 webhook path (internal diagnostics only).
fn iap_error_to_core_error(e: IapError) -> CoreError {
    match e {
        IapError::NotConfigured { .. } => CoreError::NotFound,
        IapError::OwnershipMismatch { user_id } => {
            CoreError::Conflict(format!("ownership_mismatch: {user_id}"))
        }
        IapError::AppleVerification(_)
        | IapError::GoogleApi { .. }
        | IapError::AlreadyConsumed
        | IapError::InvalidPathSegment(_) => CoreError::BadRequest(e.to_string()),
        IapError::ServiceAccountAuth(_) | IapError::Transport(_) | IapError::Json(_) => {
            CoreError::InternalServerError(e.to_string())
        }
    }
}

/// Pure routing rule (unit-testable without the Google client mock): pure
/// points packs consume (re-purchasable); mappings granting roles acknowledge
/// only ("restore purchases" keeps working; no Google auto-refund after 3 days).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GoogleOneTimeAckAction {
    /// Consumable points pack — `purchases.products.consume`.
    Consume,
    /// Buyout / non-consumable — `purchases.products.acknowledge`.
    Acknowledge,
}

fn google_one_time_ack_action(is_consumable_points_pack: bool) -> GoogleOneTimeAckAction {
    if is_consumable_points_pack {
        GoogleOneTimeAckAction::Consume
    } else {
        GoogleOneTimeAckAction::Acknowledge
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use herald_infra_iap::apple::models::ProductType;

    // Consume vs acknowledge: reversing would block points-pack re-purchase or
    // erase the buyout's Google purchase record (restore purchases breaks).
    #[test]
    fn google_one_time_ack_action_consumes_when_pure_points_pack() {
        assert_eq!(
            google_one_time_ack_action(true),
            GoogleOneTimeAckAction::Consume
        );
        assert_eq!(
            google_one_time_ack_action(true),
            GoogleOneTimeAckAction::Consume
        );
    }

    #[test]
    fn google_one_time_ack_action_acknowledges_when_not_pure_points_pack() {
        assert_eq!(
            google_one_time_ack_action(false),
            GoogleOneTimeAckAction::Acknowledge
        );
        assert_eq!(
            google_one_time_ack_action(false),
            GoogleOneTimeAckAction::Acknowledge
        );
    }

    // Alignment table: a wrong pair suppresses real config-error signals or
    // spams false-positive warns.
    #[test]
    fn apple_txn_type_matches_billing_type_aligned_pairs() {
        assert!(apple_txn_type_matches_billing_type(
            &ProductType::AutoRenewableSubscription,
            &BillingType::Recurring
        ));
        assert!(apple_txn_type_matches_billing_type(
            &ProductType::NonRenewingSubscription,
            &BillingType::NonRenewing
        ));
        assert!(apple_txn_type_matches_billing_type(
            &ProductType::NonConsumable,
            &BillingType::OneTime
        ));
        assert!(apple_txn_type_matches_billing_type(
            &ProductType::Consumable,
            &BillingType::OneTime
        ));
    }

    #[test]
    fn apple_txn_type_matches_billing_type_mismatched_pairs() {
        assert!(!apple_txn_type_matches_billing_type(
            &ProductType::NonConsumable,
            &BillingType::Recurring
        ));
        assert!(!apple_txn_type_matches_billing_type(
            &ProductType::AutoRenewableSubscription,
            &BillingType::OneTime
        ));
        assert!(!apple_txn_type_matches_billing_type(
            &ProductType::NonRenewingSubscription,
            &BillingType::Recurring
        ));
    }

    // The poll is the ONLY renewal driver (no RTDN webhook); without period
    // discrimination renewal #2 short-circuits forever (no points, stalled projection).
    #[test]
    fn google_replay_event_id_discriminates_consecutive_renewals() {
        let first_period = serde_json::json!({
            "purchaseToken": "tok-1",
            "subscriptionState": "SUBSCRIPTION_STATE_ACTIVE",
            "expiryTime": "2026-01-01T00:00:00+00:00",
        });
        let second_period = serde_json::json!({
            "purchaseToken": "tok-1",
            "subscriptionState": "SUBSCRIPTION_STATE_ACTIVE",
            "expiryTime": "2026-02-01T00:00:00+00:00",
        });

        let first_id = google_replay_event_id("tok-1", "subscription.renewed", &first_period);
        let second_id = google_replay_event_id("tok-1", "subscription.renewed", &second_period);
        assert_ne!(first_id, second_id);
        // Same-period poll retries still dedup.
        assert_eq!(
            first_id,
            google_replay_event_id("tok-1", "subscription.renewed", &first_period)
        );
    }

    #[test]
    fn google_replay_event_id_keeps_lifecycle_events_token_scoped() {
        let payload = serde_json::json!({
            "purchaseToken": "tok-2",
            "heraldStatus": "expired",
        });
        // Non-renewal transitions occur at most once per token.
        assert_eq!(
            google_replay_event_id("tok-2", "subscription.expired", &payload),
            "google:tok-2:subscription.expired"
        );
        // Renewal without expiryTime: bare key is safe (no period to advance).
        assert_eq!(
            google_replay_event_id("tok-2", "subscription.renewed", &payload),
            "google:tok-2:subscription.renewed"
        );
    }
}
