// serde_json::Value indexing is panic-free by design: missing/wrong-typed keys
// yield Null and map to absence paths. clippy cannot see that contract;
// slice/array/str indexing must still use `.get()`/`.first()`.
#![allow(clippy::indexing_slicing)]

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, Utc};
use serde_json::Value;
use tracing::{error, info, warn};
use uuid::Uuid;

use crate::webhook_common::{
    create_placeholder_transaction, metadata_value, parse_attempt_id, parse_event_id,
    parse_optional_uuid_field, parse_uuid_field, revoke_payment_roles_for_source,
};
use crate::webhook_subscription_helpers::{
    ResolvedEntitlement, SyncSubscriptionInput, mapping_rule_value, refunded_event,
    resolve_entitlement_mapping, save_subscription_history, sync_subscription,
};
use crate::webhooks::verify_webhook_signature;
use herald_api_base::application::http::state::AppState;
use herald_core::domain::billing::{
    ACTOR_WEBHOOK, BillingRepository, BillingType, ExternalInvoiceData, HistoryEventType,
    InvoiceProvider, InvoiceRepository, InvoiceStatus, PaymentEvent, Subscription,
    SubscriptionHistoryService, SubscriptionStatus, detect_change_type,
};
use herald_core::domain::common::entities::app_errors::CoreError;
use herald_core::domain::points::IdempotencyResult;
use herald_core::domain::points::entities::{PointsTransaction, TransactionType};
use herald_core::domain::points::ports::TopupRefundRevokeRequest;
use herald_core::domain::points::subscription_service::CancelMode;
use herald_core::domain::purchase::metadata_keys;
use herald_core::domain::purchase::{CompletePaymentAttemptInput, PaymentCompletionSource};
use herald_core::domain::realm_config::RealmConfigRepository;
use herald_core::domain::webhook_outbound::OutboundEventPublisher;

struct CreemCheckoutCompletedPayload {
    event_id: String,
    // The unified payment-attempts entry carries no client app; absence must not fail the webhook.
    client_app_id: Option<Uuid>,
    entitlement_key: String,
    is_trial: bool,
    creem_product_id: String,
    attempt_id: Option<Uuid>,
}

/// Price-aware resolver; Creem is price-less (`external_price_id` always None →
/// `external_price_id IS NULL`), never a synthesized placeholder.
async fn resolve_creem_entitlement(
    app_state: &AppState,
    realm_id: &str,
    external_product_id: &str,
    metadata: Option<&Value>,
) -> Result<ResolvedEntitlement, CoreError> {
    let metadata_key = metadata.and_then(|m| {
        m["herald_entitlement_key"]
            .as_str()
            .or_else(|| m["entitlementKey"].as_str())
    });
    Ok(resolve_entitlement_mapping(
        app_state,
        realm_id,
        "creem",
        external_product_id,
        None,
        metadata_key,
    )
    .await?)
}

async fn resolve_creem_entitlement_key(
    app_state: &AppState,
    realm_id: &str,
    external_product_id: &str,
    metadata: Option<&Value>,
) -> Result<String, CoreError> {
    Ok(
        resolve_creem_entitlement(app_state, realm_id, external_product_id, metadata)
            .await?
            .entitlement_key,
    )
}

struct CreemSubscriptionPaidPayload {
    event_id: String,
    user_id: Option<Uuid>,
    entitlement_key: String,
    external_subscription_id: String,
    external_product_id: String,
    is_renewal: bool,
    cancel_at_period_end: bool,
    current_period_start: Option<DateTime<Utc>>,
    current_period_end: Option<DateTime<Utc>>,
    status: SubscriptionStatus,
    // Renewal attribution: last_transaction_id is the idempotency anchor;
    // amount/currency in smallest units, all optional (zero-yuan cycle skips the write).
    last_transaction_id: Option<String>,
    amount: Option<i64>,
    currency: Option<String>,
}

struct CreemSubscriptionUpdatedPayload {
    event_id: String,
    user_id: Option<Uuid>,
    previous_entitlement_key: String,
    current_entitlement_key: String,
    external_subscription_id: String,
    external_product_id: String,
    cancel_at_period_end: bool,
    current_period_start: Option<DateTime<Utc>>,
    current_period_end: Option<DateTime<Utc>>,
    status: SubscriptionStatus,
}

struct CreemSubscriptionCanceledPayload {
    event_id: String,
    user_id: Option<Uuid>,
    entitlement_key: Option<String>,
    external_subscription_id: String,
    external_product_id: String,
    cancel_at_period_end: bool,
    current_period_start: Option<DateTime<Utc>>,
    current_period_end: Option<DateTime<Utc>>,
    status: SubscriptionStatus,
}

struct CreemRefundCreatedPayload {
    event_id: String,
    refund_id: String,
    payment_id: String,
    amount: i64,
    original_amount: i64,
    user_id: Uuid,
    refund_type: Option<String>,
    external_subscription_id: Option<String>,
}

struct CreemSubscriptionLifecyclePayload {
    event_id: String,
    user_id: Option<Uuid>,
    entitlement_key: Option<String>,
    external_subscription_id: String,
    external_product_id: String,
    current_period_start: Option<DateTime<Utc>>,
    current_period_end: Option<DateTime<Utc>>,
}

struct CreemDisputeCreatedPayload {
    event_id: String,
    external_subscription_id: String,
    external_product_id: String,
    amount: i64,
    currency: String,
    dispute_id: String,
    /// Present when the Creem payload carries it (subscription.md §5.1:
    /// dispute details record ID, amount and reason; the Stripe side always
    /// stores one).
    reason: Option<String>,
}

fn creem_event_object(event: &Value) -> &Value {
    if !event["data"]["object"].is_null() {
        &event["data"]["object"]
    } else {
        &event["object"]
    }
}

fn creem_metadata(object: &Value) -> &Value {
    &object["metadata"]
}

fn parse_creem_user_id(object: &Value) -> Option<Uuid> {
    object
        .get("herald_user_id")
        .or_else(|| object.get("metadata").and_then(|m| m.get("herald_user_id")))
        .or_else(|| object.get("userId"))
        .or_else(|| object.get("metadata").and_then(|m| m.get("userId")))
        .and_then(|v| v.as_str())
        .and_then(|s| Uuid::parse_str(s).ok())
}

fn parse_creem_client_app_id(object: &Value) -> Option<Uuid> {
    parse_optional_uuid_field(metadata_value(
        object,
        "herald_client_app_id",
        "clientAppId",
    ))
    .or_else(|| {
        parse_optional_uuid_field(metadata_value(
            creem_metadata(object),
            "herald_client_app_id",
            "clientAppId",
        ))
    })
}

fn parse_creem_entitlement_key(object: &Value) -> Option<String> {
    object["herald_entitlement_key"]
        .as_str()
        .or_else(|| object["metadata"]["herald_entitlement_key"].as_str())
        .or_else(|| object["entitlementKey"].as_str())
        .or_else(|| object["metadata"]["entitlementKey"].as_str())
        .filter(|key| !key.is_empty())
        .map(str::to_string)
}

fn creem_event_data<'a>(event: &'a Value, field: &str) -> &'a Value {
    if !event["data"][field].is_null() {
        &event["data"][field]
    } else {
        &Value::Null
    }
}

fn parse_creem_datetime(value: &Value, field_name: &str) -> Result<DateTime<Utc>, CoreError> {
    if let Some(raw) = value.as_str() {
        return DateTime::parse_from_rfc3339(raw)
            .map(|dt| dt.with_timezone(&Utc))
            .map_err(|_| {
                CoreError::BadRequest(format!("Invalid RFC3339 timestamp for {}", field_name))
            });
    }

    if let Some(timestamp) = value.as_i64() {
        return DateTime::<Utc>::from_timestamp(timestamp, 0).ok_or_else(|| {
            CoreError::BadRequest(format!("Invalid unix timestamp for {}", field_name))
        });
    }

    if let Some(timestamp) = value.as_u64() {
        return DateTime::<Utc>::from_timestamp(timestamp as i64, 0).ok_or_else(|| {
            CoreError::BadRequest(format!("Invalid unix timestamp for {}", field_name))
        });
    }

    Err(CoreError::BadRequest(format!(
        "Missing or invalid {}",
        field_name
    )))
}

fn parse_optional_creem_datetime(value: &Value) -> Result<Option<DateTime<Utc>>, CoreError> {
    if value.is_null() {
        return Ok(None);
    }

    parse_creem_datetime(value, "timestamp").map(Some)
}

/// Normalize a Creem subscription object's billing period to a unique
/// `(period_start, period_end)` pair (P0, symmetric to
/// Stripe's `normalize_stripe_period`).
/// Tries all field-name variants for both endpoints; Some only for a complete
/// valid window (`start < end`), None otherwise — caller skips the grant (P0,
/// never guesses or invents a period).
fn normalize_creem_period(object: &Value) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
    let start = read_creem_period_field(
        object,
        &[
            "currentPeriodStart",
            "current_period_start",
            "current_period_start_date",
        ],
    );
    let end = read_creem_period_field(
        object,
        &[
            "currentPeriodEnd",
            "current_period_end",
            "current_period_end_date",
        ],
    );
    match (start, end) {
        (Some(s), Some(e)) if s < e => Some((s, e)),
        _ => None,
    }
}

fn read_creem_period_field(object: &Value, fields: &[&str]) -> Option<DateTime<Utc>> {
    for field in fields {
        let Some(v) = object.get(*field) else {
            continue;
        };
        if v.is_null() {
            continue;
        }
        // Parse errors read as absent (P0 skip + warn).
        if let Ok(dt) = parse_creem_datetime(v, field) {
            return Some(dt);
        }
    }
    None
}

/// Creem (MoR) tax fields (tax_amount/rate/country/region); None when absent.
fn extract_creem_tax_details(object: &Value) -> Option<serde_json::Value> {
    let tax_amount = object.get("tax_amount").and_then(|v| v.as_i64());
    let tax_rate = object.get("tax_rate").and_then(|v| v.as_f64());
    let tax_country = object
        .get("tax_country")
        .and_then(|v| v.as_str())
        .map(String::from);
    let tax_region = object
        .get("tax_region")
        .and_then(|v| v.as_str())
        .map(String::from);

    if tax_amount.is_none() && tax_rate.is_none() && tax_country.is_none() && tax_region.is_none() {
        return None;
    }

    let mut map = serde_json::Map::new();
    if let Some(amount) = tax_amount {
        map.insert("tax_amount".to_string(), serde_json::Value::from(amount));
    }
    if let Some(rate) = tax_rate {
        map.insert("tax_rate".to_string(), serde_json::json!(rate));
    }
    if let Some(country) = tax_country {
        map.insert(
            "tax_country".to_string(),
            serde_json::Value::String(country),
        );
    }
    if let Some(region) = tax_region {
        map.insert("tax_region".to_string(), serde_json::Value::String(region));
    }

    Some(serde_json::Value::Object(map))
}

fn parse_creem_status(
    status: Option<&str>,
    cancel_at_period_end: bool,
) -> Result<SubscriptionStatus, CoreError> {
    let parsed = match status.unwrap_or("active").to_lowercase().as_str() {
        "active" => SubscriptionStatus::Active,
        "trialing" => SubscriptionStatus::Trialing,
        "canceled" => SubscriptionStatus::Canceled,
        "expired" => SubscriptionStatus::Expired,
        "incomplete" => SubscriptionStatus::Incomplete,
        "paused" => SubscriptionStatus::Paused,
        "past_due" => SubscriptionStatus::PastDue,
        "scheduled_cancel" => SubscriptionStatus::ScheduledCancel,
        "dispute" => SubscriptionStatus::Dispute,
        other => {
            return Err(CoreError::BadRequest(format!(
                "Invalid subscription status: {}",
                other
            )));
        }
    };

    if cancel_at_period_end && parsed == SubscriptionStatus::Active {
        Ok(SubscriptionStatus::ScheduledCancel)
    } else {
        Ok(parsed)
    }
}

fn parse_checkout_completed_payload(
    event: &Value,
) -> Result<CreemCheckoutCompletedPayload, CoreError> {
    let metadata = &event["object"]["metadata"];

    let entitlement_key = metadata["herald_entitlement_key"]
        .as_str()
        .or_else(|| metadata["entitlementKey"].as_str())
        .unwrap_or("")
        .to_string();

    Ok(CreemCheckoutCompletedPayload {
        event_id: parse_event_id(event)?,
        client_app_id: parse_creem_client_app_id(&event["object"]),
        entitlement_key,
        is_trial: metadata["herald_trial_days"]
            .as_u64()
            .or_else(|| metadata["trialDays"].as_u64())
            .is_some_and(|days| days > 0),
        creem_product_id: event["object"]["product"]["id"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_default(),
        attempt_id: parse_attempt_id(&metadata[metadata_keys::ATTEMPT_ID]),
    })
}

fn parse_subscription_paid_payload(
    event: &Value,
) -> Result<CreemSubscriptionPaidPayload, CoreError> {
    let object = creem_event_object(event);
    let cancel_at_period_end = object["cancelAtPeriodEnd"].as_bool().unwrap_or(false);

    let entitlement_key = object["herald_entitlement_key"]
        .as_str()
        .or_else(|| object["metadata"]["herald_entitlement_key"].as_str())
        .or_else(|| object["entitlementKey"].as_str())
        .or_else(|| object["metadata"]["entitlementKey"].as_str())
        .unwrap_or("")
        .to_string();

    let user_id = object
        .get("herald_user_id")
        .or_else(|| object.get("metadata").and_then(|m| m.get("herald_user_id")))
        .or_else(|| object.get("userId"))
        .or_else(|| object.get("metadata").and_then(|m| m.get("userId")))
        .and_then(|v| v.as_str())
        .and_then(|s| Uuid::parse_str(s).ok());

    Ok(CreemSubscriptionPaidPayload {
        event_id: parse_event_id(event)?,
        user_id,
        entitlement_key,
        external_subscription_id: object["subscriptionId"]
            .as_str()
            .or_else(|| object["id"].as_str())
            .map(str::to_string)
            .ok_or_else(|| CoreError::BadRequest("Missing subscriptionId".to_string()))?,
        external_product_id: object["productId"]
            .as_str()
            .or_else(|| object["product"]["id"].as_str())
            .map(str::to_string)
            .ok_or_else(|| CoreError::BadRequest("Missing productId".to_string()))?,
        is_renewal: object["isRenewal"].as_bool().unwrap_or(false),
        cancel_at_period_end,
        current_period_start: parse_optional_creem_datetime(&object["currentPeriodStart"])
            .or_else(|_| parse_optional_creem_datetime(&object["current_period_start"]))
            .or_else(|_| parse_optional_creem_datetime(&object["current_period_start_date"]))?,
        current_period_end: parse_optional_creem_datetime(&object["currentPeriodEnd"])
            .or_else(|_| parse_optional_creem_datetime(&object["current_period_end"]))
            .or_else(|_| parse_optional_creem_datetime(&object["current_period_end_date"]))?,
        status: parse_creem_status(object["status"].as_str(), cancel_at_period_end)?,
        // Renewal attribution: last_transaction_id camelCase fallback; amount
        // via the checkout resolver priority; currency from currency_code.
        last_transaction_id: object["last_transaction_id"]
            .as_str()
            .or_else(|| object["lastTransactionId"].as_str())
            .map(str::to_string),
        amount: object["amount"]
            .as_i64()
            .or_else(|| object["product"]["price"].as_i64()),
        currency: object["currency"]
            .as_str()
            .or_else(|| object["currency_code"].as_str())
            .map(str::to_string),
    })
}

fn parse_subscription_updated_payload(
    event: &Value,
) -> Result<CreemSubscriptionUpdatedPayload, CoreError> {
    let object = creem_event_object(event);
    let previous_attributes = creem_event_data(event, "previousAttributes");
    let cancel_at_period_end = object["cancelAtPeriodEnd"].as_bool().unwrap_or(false);

    let current_entitlement_key = object["herald_entitlement_key"]
        .as_str()
        .or_else(|| object["metadata"]["herald_entitlement_key"].as_str())
        .or_else(|| object["entitlementKey"].as_str())
        .or_else(|| object["metadata"]["entitlementKey"].as_str())
        .unwrap_or("")
        .to_string();

    let previous_entitlement_key = previous_attributes["herald_entitlement_key"]
        .as_str()
        .or_else(|| previous_attributes["entitlementKey"].as_str())
        .unwrap_or("")
        .to_string();

    let user_id = object
        .get("herald_user_id")
        .or_else(|| object.get("metadata").and_then(|m| m.get("herald_user_id")))
        .or_else(|| object.get("userId"))
        .or_else(|| object.get("metadata").and_then(|m| m.get("userId")))
        .and_then(|v| v.as_str())
        .and_then(|s| Uuid::parse_str(s).ok());

    Ok(CreemSubscriptionUpdatedPayload {
        event_id: parse_event_id(event)?,
        user_id,
        previous_entitlement_key,
        current_entitlement_key,
        external_subscription_id: object["subscriptionId"]
            .as_str()
            .or_else(|| object["id"].as_str())
            .map(str::to_string)
            .ok_or_else(|| CoreError::BadRequest("Missing subscriptionId".to_string()))?,
        external_product_id: object["productId"]
            .as_str()
            .or_else(|| object["product"]["id"].as_str())
            .map(str::to_string)
            .ok_or_else(|| CoreError::BadRequest("Missing productId".to_string()))?,
        cancel_at_period_end,
        current_period_start: parse_optional_creem_datetime(&object["currentPeriodStart"])
            .or_else(|_| parse_optional_creem_datetime(&object["current_period_start"]))
            .or_else(|_| parse_optional_creem_datetime(&object["current_period_start_date"]))?,
        current_period_end: parse_optional_creem_datetime(&object["currentPeriodEnd"])
            .or_else(|_| parse_optional_creem_datetime(&object["current_period_end"]))
            .or_else(|_| parse_optional_creem_datetime(&object["current_period_end_date"]))?,
        status: parse_creem_status(object["status"].as_str(), cancel_at_period_end)?,
    })
}

fn parse_subscription_canceled_payload(
    event: &Value,
) -> Result<CreemSubscriptionCanceledPayload, CoreError> {
    let object = creem_event_object(event);
    let cancel_at_period_end = object["cancelAtPeriodEnd"].as_bool().unwrap_or(false);
    let status = if cancel_at_period_end {
        SubscriptionStatus::ScheduledCancel
    } else {
        SubscriptionStatus::Canceled
    };

    let entitlement_key = object["herald_entitlement_key"]
        .as_str()
        .or_else(|| object["metadata"]["herald_entitlement_key"].as_str())
        .or_else(|| object["entitlementKey"].as_str())
        .or_else(|| object["metadata"]["entitlementKey"].as_str())
        .map(str::to_string);

    let user_id = object
        .get("herald_user_id")
        .or_else(|| object.get("metadata").and_then(|m| m.get("herald_user_id")))
        .or_else(|| object.get("userId"))
        .or_else(|| object.get("metadata").and_then(|m| m.get("userId")))
        .and_then(|v| v.as_str())
        .and_then(|s| Uuid::parse_str(s).ok());

    Ok(CreemSubscriptionCanceledPayload {
        event_id: parse_event_id(event)?,
        user_id,
        entitlement_key,
        external_subscription_id: object["subscriptionId"]
            .as_str()
            .or_else(|| object["id"].as_str())
            .map(str::to_string)
            .ok_or_else(|| CoreError::BadRequest("Missing subscriptionId".to_string()))?,
        external_product_id: object["productId"]
            .as_str()
            .or_else(|| object["product"]["id"].as_str())
            .map(str::to_string)
            .ok_or_else(|| CoreError::BadRequest("Missing productId".to_string()))?,
        cancel_at_period_end,
        current_period_start: parse_optional_creem_datetime(&object["currentPeriodStart"])
            .or_else(|_| parse_optional_creem_datetime(&object["current_period_start"]))?,
        current_period_end: parse_optional_creem_datetime(&object["currentPeriodEnd"])
            .or_else(|_| parse_optional_creem_datetime(&object["current_period_end"]))?,
        status,
    })
}

fn parse_refund_created_payload(event: &Value) -> Result<CreemRefundCreatedPayload, CoreError> {
    let object = creem_event_object(event);

    Ok(CreemRefundCreatedPayload {
        event_id: parse_event_id(event)?,
        refund_id: object["id"]
            .as_str()
            .ok_or_else(|| CoreError::BadRequest("Missing or invalid refund id".to_string()))?
            .to_string(),
        payment_id: object["paymentId"]
            .as_str()
            .ok_or_else(|| CoreError::BadRequest("Missing or invalid paymentId".to_string()))?
            .to_string(),
        amount: object["amount"]
            .as_i64()
            .ok_or_else(|| CoreError::BadRequest("Missing or invalid amount".to_string()))?,
        original_amount: object["originalAmount"].as_i64().ok_or_else(|| {
            CoreError::BadRequest("Missing or invalid originalAmount".to_string())
        })?,
        user_id: parse_uuid_field(
            metadata_value(&object["metadata"], "herald_user_id", "userId"),
            "userId",
        )?,
        refund_type: object["metadata"]["refundType"]
            .as_str()
            .map(str::to_string),
        external_subscription_id: object["subscriptionId"].as_str().map(str::to_string),
    })
}

fn parse_subscription_lifecycle_payload(
    event: &Value,
) -> Result<CreemSubscriptionLifecyclePayload, CoreError> {
    let object = creem_event_object(event);

    Ok(CreemSubscriptionLifecyclePayload {
        event_id: parse_event_id(event)?,
        user_id: parse_creem_user_id(object),
        entitlement_key: parse_creem_entitlement_key(object),
        external_subscription_id: object["subscriptionId"]
            .as_str()
            .or_else(|| object["id"].as_str())
            .map(str::to_string)
            .ok_or_else(|| CoreError::BadRequest("Missing subscription id".to_string()))?,
        external_product_id: object["productId"]
            .as_str()
            .or_else(|| object["product"]["id"].as_str())
            .or_else(|| object["product"].as_str())
            .map(str::to_string)
            .ok_or_else(|| CoreError::BadRequest("Missing product id".to_string()))?,
        current_period_start: parse_optional_creem_datetime(&object["currentPeriodStart"])
            .or_else(|_| parse_optional_creem_datetime(&object["current_period_start"]))
            .or_else(|_| parse_optional_creem_datetime(&object["current_period_start_date"]))?,
        current_period_end: parse_optional_creem_datetime(&object["currentPeriodEnd"])
            .or_else(|_| parse_optional_creem_datetime(&object["current_period_end"]))
            .or_else(|_| parse_optional_creem_datetime(&object["current_period_end_date"]))?,
    })
}

fn parse_dispute_created_payload(event: &Value) -> Result<CreemDisputeCreatedPayload, CoreError> {
    let object = creem_event_object(event);
    let subscription = &object["subscription"];

    Ok(CreemDisputeCreatedPayload {
        event_id: parse_event_id(event)?,
        external_subscription_id: subscription["id"]
            .as_str()
            .or_else(|| object["transaction"]["subscription"].as_str())
            .map(str::to_string)
            .ok_or_else(|| {
                CoreError::BadRequest("Missing or invalid dispute subscription id".to_string())
            })?,
        external_product_id: subscription["product"]
            .as_str()
            .or_else(|| subscription["product"]["id"].as_str())
            .map(str::to_string)
            .unwrap_or_default(),
        amount: object["amount"].as_i64().unwrap_or(0),
        currency: object["currency"].as_str().unwrap_or("").to_string(),
        dispute_id: object["id"]
            .as_str()
            .ok_or_else(|| CoreError::BadRequest("Missing or invalid dispute id".to_string()))?
            .to_string(),
        reason: object["reason"].as_str().map(str::to_string),
    })
}

#[allow(clippy::too_many_arguments)]
async fn sync_creem_subscription(
    app_state: &AppState,
    realm_id: &str,
    user_id: Uuid,
    creem_subscription_id: &str,
    entitlement_key: String,
    creem_product_id: String,
    status: SubscriptionStatus,
    current_period_start: Option<DateTime<Utc>>,
    current_period_end: Option<DateTime<Utc>>,
    cancel_at_period_end: bool,
    cancel_at: Option<DateTime<Utc>>,
    existing_subscription: Option<Subscription>,
) -> Result<Option<(Subscription, Option<Subscription>)>, CoreError> {
    sync_subscription(
        app_state,
        SyncSubscriptionInput {
            provider: "creem",
            realm_id: realm_id.to_string(),
            user_id: Some(user_id),
            external_subscription_id: creem_subscription_id.to_string(),
            external_product_id: creem_product_id,
            entitlement_key,
            external_price_id: None,
            provider_metadata: None,
            status,
            current_period_start,
            current_period_end,
            cancel_at_period_end,
            cancel_at,
            existing_subscription,
        },
    )
    .await
}

/// One-time: complete attempt + grant topup; recurring: defer to subscription.paid.
async fn handle_checkout_completed(
    app_state: AppState,
    event: Value,
    realm_id: &str,
    _idempotency_key: &str,
) -> Result<PointsTransaction, CoreError> {
    let payload = parse_checkout_completed_payload(&event)?;
    let event_id = payload.event_id.as_str();

    info!(
        realm_id = %realm_id,
        event_id = %event_id,
        "Processing checkout.completed event"
    );

    // Resolve entitlement_key via price-aware fallback chain (price-less)
    let entitlement_key = if payload.entitlement_key.is_empty() {
        resolve_creem_entitlement_key(&app_state, realm_id, &payload.creem_product_id, None).await?
    } else {
        payload.entitlement_key.clone()
    };

    let metadata = &event["object"]["metadata"];
    let event_object = &event["object"];

    let billing_type = {
        // Priority 1: metadata herald_billing_kind (recognized word forms only).
        let from_metadata = metadata["herald_billing_kind"]
            .as_str()
            .and_then(herald_core::domain::billing::normalize_creem_billing_type_word_form);

        // Priority 2: product.billing_type — provider vocabulary drift defers
        // to the operator-configured mapping below.
        let from_product = event_object["product"]["billing_type"]
            .as_str()
            .and_then(herald_core::domain::billing::normalize_creem_billing_type_word_form);

        // Priority 3: mapping lookup by provider product id
        let from_mapping = if from_metadata.is_none() && from_product.is_none() {
            app_state
                .entitlement_mapping_service
                .find_mapping_by_provider_product(realm_id, "creem", &payload.creem_product_id)
                .await
                .ok()
                .flatten()
                .and_then(|m| m.billing_type)
        } else {
            None
        };

        from_metadata
            .or(from_product)
            .or(from_mapping)
            .unwrap_or(BillingType::Recurring)
    };

    info!(
        realm_id = %realm_id,
        client_app_id = ?payload.client_app_id,
        entitlement_key = %entitlement_key,
        is_trial = payload.is_trial,
        creem_product_id = %payload.creem_product_id,
        billing_type = %billing_type.as_str(),
        event_id = %event_id,
        "Checkout completed -- dispatching by billing_type"
    );

    // amount/currency fallback: event.object → payment_attempts → skip with warn
    let amount_from_event = event_object["amount"]
        .as_i64()
        .or_else(|| event_object["product"]["price"].as_i64());
    let currency_from_event = event_object["currency"]
        .as_str()
        .or_else(|| event_object["product"]["currency"].as_str())
        .map(String::from);

    let (resolved_amount, resolved_currency, resolved_account_id) = match (
        amount_from_event,
        currency_from_event.as_deref(),
    ) {
        (Some(amt), Some(cur)) => {
            // Priority 1: amount and currency from event.object
            (amt, cur.to_string(), None)
        }
        _ => {
            // Priority 2: query payment_attempts via checkout session ID as provider_reference
            let checkout_id = event_object["id"].as_str().unwrap_or_default();
            match app_state
                .payment_attempt_service
                .get_payment_attempt_by_provider_reference("creem", checkout_id)
                .await
            {
                Ok(Some(attempt)) if attempt.realm_id == realm_id => (
                    attempt.amount,
                    attempt.currency.clone(),
                    Some(attempt.user_id),
                ),
                Ok(Some(attempt)) => {
                    // The provider-reference lookup is realm-free.
                    warn!(
                        realm_id = %realm_id,
                        event_id = %event_id,
                        checkout_id = checkout_id,
                        attempt_realm_id = %attempt.realm_id,
                        "Creem checkout payment_attempt belongs to a different realm -- skipping invoice sync"
                    );
                    (0, String::new(), None)
                }
                Ok(None) => {
                    // Priority 3: not found, skip sync
                    warn!(
                        realm_id = %realm_id,
                        event_id = %event_id,
                        checkout_id = %checkout_id,
                        "No payment_attempt found for Creem checkout -- skipping invoice sync"
                    );
                    (0, String::new(), None)
                }
                Err(e) => {
                    warn!(
                        realm_id = %realm_id,
                        event_id = %event_id,
                        error = %e,
                        "Failed to query payment_attempt for Creem checkout -- skipping invoice sync"
                    );
                    (0, String::new(), None)
                }
            }
        }
    };

    // Extract tax details from Creem event payload (MoR tax fields)
    let tax_details = extract_creem_tax_details(event_object);

    if !resolved_currency.is_empty() {
        let checkout_id = event_object["id"].as_str().map(String::from);
        // The order id is the only key the REST refund sweep can name back to
        // this checkout; keep the event-id fallback for payloads without one.
        let external_order_id = event_object["order"]["id"]
            .as_str()
            .or_else(|| event_object["order"]["orderId"].as_str())
            .map(String::from)
            .unwrap_or_else(|| payload.event_id.clone());
        let external_data = ExternalInvoiceData {
            realm_id: realm_id.to_string(),
            provider: InvoiceProvider::Creem,
            payment_provider: Some("creem".to_string()),
            external_invoice_id: checkout_id,
            external_order_id: Some(external_order_id),
            external_status: Some("completed".to_string()),
            external_hosted_url: None,
            external_pdf_url: None,
            external_payload: Some(event.clone()),
            tax_details,
            account_id: resolved_account_id,
            // No Creem buyer snapshot; COALESCE-preserved on upsert.
            applicant_user_id: None,
            billing_name: None,
            billing_email: None,
            billing_phone: None,
            billing_address: None,
            currency: resolved_currency,
            total: resolved_amount,
            status: InvoiceStatus::Paid,
            // subscription_id stays None: the first-period subscription.paid
            // branch returns early and does not re-upsert this checkout invoice
            // (P0 dedup: checkout invoice keyed by checkout id, renewal by transaction id).
            subscription_id: None,
            payment_attempt_id: payload.attempt_id,
        };

        match app_state
            .invoice_repository
            .upsert_external_invoice(external_data)
            .await
        {
            Ok(_) => {
                info!(
                    realm_id = %realm_id,
                    event_id = %event_id,
                    external_order_id = %payload.event_id,
                    "Creem invoice synced successfully"
                );
            }
            Err(e) => {
                warn!(
                    realm_id = %realm_id,
                    event_id = %event_id,
                    error = %e,
                    "Failed to sync Creem invoice -- payment flow continues"
                );
            }
        }
    }

    // Nil-UUID sentinel shared with the other placeholder rows.
    let client_app_id = payload.client_app_id.unwrap_or_else(Uuid::nil);

    match billing_type {
        BillingType::OneTime => {
            if let Some(attempt_id) = payload.attempt_id {
                let provider_transaction_id = event_object["id"]
                    .as_str()
                    .ok_or_else(|| CoreError::BadRequest("Missing checkout id".to_string()))?
                    .to_string();
                let completed_at = parse_optional_creem_datetime(&event_object["createdAt"])?
                    .or_else(|| {
                        parse_optional_creem_datetime(&event_object["created_at"])
                            .ok()
                            .flatten()
                    })
                    .unwrap_or_else(Utc::now);

                crate::shared_fulfillment::fulfill_provider_event(
                    &app_state,
                    realm_id,
                    attempt_id,
                    "creem",
                    "succeeded",
                    provider_transaction_id,
                    completed_at,
                    Some(BillingType::OneTime),
                )
                .await?;

                info!(
                    realm_id = %realm_id,
                    event_id = %event_id,
                    attempt_id = %attempt_id,
                    billing_type = "one_time",
                    "One-time checkout completed -- payment attempt fulfilled, topup_credit granted"
                );

                Ok(create_placeholder_transaction(
                    attempt_id,
                    realm_id,
                    TransactionType::Recharge,
                ))
            } else {
                warn!(
                    realm_id = %realm_id,
                    event_id = %event_id,
                    billing_type = "one_time",
                    "One-time checkout completed without attemptId -- auditing but not fulfilling"
                );

                Ok(create_placeholder_transaction(
                    client_app_id,
                    realm_id,
                    TransactionType::Recharge,
                ))
            }
        }
        BillingType::Recurring => {
            info!(
                realm_id = %realm_id,
                event_id = %event_id,
                "Recurring checkout completed -- subscription creation deferred to subscription.paid"
            );

            Ok(create_placeholder_transaction(
                client_app_id,
                realm_id,
                TransactionType::SubscriptionGrant,
            ))
        }
        // Non-renewing fulfillment (create a fixed-duration Subscription) is
        // fulfill_non_renewing_purchase dispatch.
        BillingType::NonRenewing => {
            info!(
                realm_id = %realm_id,
                event_id = %event_id,
                "Non-renewing checkout completed -- fulfillment deferred (pay_model BE-D02)"
            );

            Ok(create_placeholder_transaction(
                client_app_id,
                realm_id,
                TransactionType::SubscriptionGrant,
            ))
        }
    }
}

/// Handle subscription.paid events
///
/// Grants subscription points to user on initial subscription or renewal.
async fn handle_subscription_paid(
    app_state: AppState,
    event: Value,
    realm_id: &str,
    _idempotency_key: &str,
) -> Result<PointsTransaction, CoreError> {
    let object = creem_event_object(&event);

    if let Some(attempt_id) = parse_attempt_id(&object["metadata"][metadata_keys::ATTEMPT_ID]) {
        let provider_transaction_id = object["subscriptionId"]
            .as_str()
            .or_else(|| object["id"].as_str())
            .ok_or_else(|| CoreError::BadRequest("Missing provider transaction id".to_string()))?
            .to_string();
        let completed_at = parse_optional_creem_datetime(&object["currentPeriodStart"])?
            .or_else(|| {
                parse_optional_creem_datetime(&object["current_period_start"])
                    .ok()
                    .flatten()
            })
            .unwrap_or_else(Utc::now);

        app_state
            .purchase_service
            .complete_succeeded_payment_attempt(CompletePaymentAttemptInput {
                attempt_id,
                provider_status: "succeeded".to_string(),
                provider_transaction_id,
                completed_at,
                source: PaymentCompletionSource::ProviderWebhook {
                    provider: "creem".to_string(),
                },
                billing_type_override: None,
                expected_realm_id: Some(realm_id.to_string()),
            })
            .await?;

        return Ok(create_placeholder_transaction(
            attempt_id,
            realm_id,
            TransactionType::SubscriptionGrant,
        ));
    }

    let payload = parse_subscription_paid_payload(&event)?;
    let event_id = payload.event_id.as_str();

    // user_id: payload first, else the existing subscription
    let user_id = match payload.user_id {
        Some(uid) => uid,
        None => {
            let existing = app_state
                .billing_repository
                .find_by_external_subscription_id(&payload.external_subscription_id, "creem")
                .await?
                .ok_or_else(|| {
                    CoreError::BadRequest(format!(
                        "Cannot resolve userId: no userId in event and no existing subscription for {}",
                        payload.external_subscription_id
                    ))
                })?;
            existing.user_id
        }
    };

    info!(
        realm_id = %realm_id,
        event_id = %event_id,
        "Processing subscription.paid event"
    );

    // Price-aware resolver (US-EM-008); price-less → `external_price_id IS NULL`.
    let resolved =
        resolve_creem_entitlement(&app_state, realm_id, &payload.external_product_id, None).await?;
    let entitlement_key = if payload.entitlement_key.is_empty() {
        resolved.entitlement_key.clone()
    } else {
        payload.entitlement_key.clone()
    };
    let strategy_mapping = resolved.mapping;

    let synced = sync_creem_subscription(
        &app_state,
        realm_id,
        user_id,
        payload.external_subscription_id.as_str(),
        entitlement_key.clone(),
        payload.external_product_id,
        payload.status,
        payload.current_period_start,
        payload.current_period_end,
        payload.cancel_at_period_end,
        None,
        None,
    )
    .await?;

    if let Some((subscription, previous)) = synced.as_ref() {
        let history_event_type = if payload.is_renewal {
            HistoryEventType::Renewed
        } else {
            HistoryEventType::Created
        };

        save_subscription_history(
            &app_state,
            previous.as_ref(),
            subscription,
            history_event_type,
        )
        .await?;
    }

    // P0: unresolvable period skips the grant (never guess / invent).
    let normalized_period = normalize_creem_period(creem_event_object(&event));

    // synced carries the persisted subscription_id (nil only if sync returned None).
    let subscription_id = synced
        .as_ref()
        .map(|(subscription, _)| subscription.id)
        .unwrap_or_else(Uuid::nil);

    let grant_result = if let Some((period_start, period_end)) = normalized_period {
        Some(
            app_state
                .subscription_service
                .handle_subscription_paid(
                    user_id,
                    subscription_id,
                    realm_id,
                    &strategy_mapping,
                    payload.is_renewal,
                    period_start,
                    period_end,
                    payload.event_id.clone(),
                )
                .await,
        )
    } else {
        warn!(
            realm_id = %realm_id,
            user_id = %user_id,
            external_subscription_id = %payload.external_subscription_id,
            event_id = %event_id,
            reason = "period_uniquely_unresolvable",
            source = "creem",
            "Creem period normalization failed; skipping subscription grant and awaiting compensation (P0)"
        );
        // Graceful-skip like EntitlementMappingNotFound below: no grant, acknowledged.
        None
    };

    if let Some(Err(error)) = grant_result {
        if matches!(error, CoreError::EntitlementMappingNotFound) {
            info!(
                realm_id = %realm_id,
                user_id = %user_id,
                entitlement_key = %entitlement_key,
                event_id = %event_id,
                "Subscription projection synced; skipping points grant because entitlement mapping is disabled or missing"
            );
        } else {
            return Err(error);
        }
    }

    // Renewal branch only (first-period returned early; P0 dedup). Zero-yuan
    // cycle: amount missing/0 skips the attempt+invoice (DB CHECK amount > 0);
    // the cycle/points grant above already ran. Best-effort.
    if let Some(amount) = payload.amount {
        if amount > 0 {
            let currency = payload.currency.clone().unwrap_or_default();
            // Idempotency key creem_renewal:{ext_sub_id}:{tx}, falling back to period start;
            // without an anchor we cannot dedup safely → skip.
            let provider_reference = payload
                .last_transaction_id
                .as_deref()
                .map(|tx| format!("creem_renewal:{}:{}", payload.external_subscription_id, tx))
                .or_else(|| {
                    payload.current_period_start.map(|ps| {
                        format!(
                            "creem_renewal:{}:{}",
                            payload.external_subscription_id,
                            ps.to_rfc3339()
                        )
                    })
                });

            let completed_at = payload.current_period_start.unwrap_or_else(Utc::now);

            let renewal_attempt = match provider_reference {
                Some(reference) => {
                    match app_state
                        .payment_attempt_service
                        .record_subscription_renewal_attempt(
                            herald_core::domain::payment_attempt::RecordRenewalAttemptInput {
                                realm_id: realm_id.to_string(),
                                user_id,
                                payment_provider: "creem".to_string(),
                                target_id: strategy_mapping.id,
                                amount,
                                currency: currency.clone(),
                                provider_reference: reference.clone(),
                                completed_at,
                            },
                        )
                        .await
                    {
                        Ok(attempt) => Some(attempt),
                        Err(e) => {
                            warn!(
                                realm_id = %realm_id,
                                user_id = %user_id,
                                external_subscription_id = %payload.external_subscription_id,
                                event_id = %event_id,
                                error = %e,
                                "Failed to record Creem renewal payment attempt -- subscription cycle/points unaffected"
                            );
                            None
                        }
                    }
                }
                None => {
                    warn!(
                        realm_id = %realm_id,
                        user_id = %user_id,
                        external_subscription_id = %payload.external_subscription_id,
                        event_id = %event_id,
                        "Missing last_transaction_id and current_period_start -- cannot build renewal idempotency key, skipping renewal attempt/invoice"
                    );
                    None
                }
            };

            // external_invoice_id is the transaction id (fallback period-start keyed).
            let external_invoice_id = payload.last_transaction_id.clone().or_else(|| {
                payload
                    .current_period_start
                    .map(|ps| format!("{}:{}", payload.external_subscription_id, ps.to_rfc3339()))
            });

            if let (Some(attempt), Some(external_invoice_id)) =
                (renewal_attempt.as_ref(), external_invoice_id.as_deref())
            {
                let invoice_data = ExternalInvoiceData {
                    realm_id: realm_id.to_string(),
                    provider: InvoiceProvider::Creem,
                    payment_provider: Some("creem".to_string()),
                    external_invoice_id: Some(external_invoice_id.to_string()),
                    external_order_id: Some(payload.event_id.clone()),
                    external_status: Some("paid".to_string()),
                    external_hosted_url: None,
                    external_pdf_url: None,
                    external_payload: Some(event.clone()),
                    tax_details: extract_creem_tax_details(object),
                    account_id: Some(user_id),
                    // Creem buyer-snapshot extraction is out of scope; left None.
                    applicant_user_id: None,
                    billing_name: None,
                    billing_email: None,
                    billing_phone: None,
                    billing_address: None,
                    currency: currency.clone(),
                    total: amount,
                    status: InvoiceStatus::Paid,
                    subscription_id: Some(subscription_id),
                    payment_attempt_id: Some(attempt.id),
                };

                if let Err(e) = app_state
                    .invoice_repository
                    .upsert_external_invoice(invoice_data)
                    .await
                {
                    warn!(
                        realm_id = %realm_id,
                        user_id = %user_id,
                        external_subscription_id = %payload.external_subscription_id,
                        event_id = %event_id,
                        error = %e,
                        "Failed to sync Creem renewal invoice -- renewal attempt recorded, cycle/points unaffected"
                    );
                }
            }
        } else {
            warn!(
                realm_id = %realm_id,
                user_id = %user_id,
                external_subscription_id = %payload.external_subscription_id,
                event_id = %event_id,
                amount = amount,
                "Creem renewal amount is zero -- skipping renewal attempt and invoice (zero-yuan cycle)"
            );
        }
    } else {
        warn!(
            realm_id = %realm_id,
            user_id = %user_id,
            external_subscription_id = %payload.external_subscription_id,
            event_id = %event_id,
            "Creem renewal payload missing amount -- skipping renewal attempt and invoice"
        );
    }

    info!(
        realm_id = %realm_id,
        user_id = %user_id,
        entitlement_key = %entitlement_key,
        event_id = %event_id,
        is_renewal = payload.is_renewal,
        normalized_period = ?normalized_period,
        "Subscription paid event processed - credit ledger created"
    );

    Ok(create_placeholder_transaction(
        user_id,
        realm_id,
        if payload.is_renewal {
            TransactionType::SubscriptionRenewal
        } else {
            TransactionType::SubscriptionGrant
        },
    ))
}

/// Subscription upgrades and downgrades.
async fn handle_subscription_updated(
    app_state: AppState,
    event: Value,
    realm_id: &str,
    _idempotency_key: &str,
) -> Result<PointsTransaction, CoreError> {
    let payload = parse_subscription_updated_payload(&event)?;
    let event_id = payload.event_id.as_str();

    // Resolve user_id: prefer payload, fall back to existing subscription
    let user_id = match payload.user_id {
        Some(uid) => uid,
        None => {
            let existing = app_state
                .billing_repository
                .find_by_external_subscription_id(&payload.external_subscription_id, "creem")
                .await?
                .ok_or_else(|| {
                    CoreError::BadRequest(format!(
                        "Cannot resolve userId: no userId in event and no existing subscription for {}",
                        payload.external_subscription_id
                    ))
                })?;
            existing.user_id
        }
    };

    info!(
        realm_id = %realm_id,
        event_id = %event_id,
        "Processing subscription.update event"
    );

    // NEW price-level entitlement via the price-aware chain (US-EM-008).
    let current_resolved =
        resolve_creem_entitlement(&app_state, realm_id, &payload.external_product_id, None).await?;
    let current_entitlement_key = if payload.current_entitlement_key.is_empty() {
        current_resolved.entitlement_key.clone()
    } else {
        payload.current_entitlement_key.clone()
    };
    let new_mapping = current_resolved.mapping;

    // Fetch once, reuse for resolution and sync.
    let existing_subscription_for_update = if payload.previous_entitlement_key.is_empty() {
        app_state
            .billing_repository
            .find_by_external_subscription_id(&payload.external_subscription_id, "creem")
            .await?
    } else {
        None
    };

    let previous_entitlement_key = if payload.previous_entitlement_key.is_empty() {
        let from_db = existing_subscription_for_update
            .as_ref()
            .map(|s| s.entitlement_key.clone())
            .unwrap_or_default();

        if from_db.is_empty() {
            // Pre-migration subscription with no entitlement_key — resolve via mapping
            resolve_creem_entitlement_key(&app_state, realm_id, &payload.external_product_id, None)
                .await?
        } else {
            from_db
        }
    } else {
        payload.previous_entitlement_key.clone()
    };

    // Re-locate the OLD price-level mapping by (entitlement_key, price = NULL).
    let old_mapping = app_state
        .billing_repository
        .find_entitlement_mapping_by_key_price(realm_id, &previous_entitlement_key, None)
        .await?
        .ok_or_else(|| {
            CoreError::InternalServerError(format!(
                "Entitlement mapping not found for previous key '{}' during subscription update",
                previous_entitlement_key
            ))
        })?;

    let old_points = mapping_rule_value(&app_state, realm_id, old_mapping.id).await?;
    let new_points = mapping_rule_value(&app_state, realm_id, new_mapping.id).await?;
    let is_upgrade = new_points > old_points;

    let period_end_fallback = payload.current_period_end.unwrap_or_else(|| {
        Utc::now()
            .checked_add_signed(chrono::Duration::days(30))
            .expect("now + 30 days fits the DateTime range")
    });

    let synced = sync_creem_subscription(
        &app_state,
        realm_id,
        user_id,
        payload.external_subscription_id.as_str(),
        current_entitlement_key.clone(),
        payload.external_product_id,
        payload.status,
        payload.current_period_start,
        payload.current_period_end,
        payload.cancel_at_period_end,
        None,
        existing_subscription_for_update.clone(),
    )
    .await?;

    // A nil subscription_id would silently match zero rows in the revoke — fail loud.
    let subscription_id = match synced.as_ref() {
        Some((subscription, _)) => subscription.id,
        None => {
            tracing::warn!(
                realm_id = %realm_id,
                user_id = %user_id,
                "subscription change webhook: sync returned no subscription; skipping \
                 upgrade/downgrade revoke to avoid a nil-source_id silent no-op."
            );
            return Ok(create_placeholder_transaction(
                user_id,
                realm_id,
                TransactionType::SubscriptionDowngrade,
            ));
        }
    };

    let history_event_type = if is_upgrade {
        app_state
            .subscription_service
            .handle_subscription_upgrade(
                user_id,
                realm_id,
                subscription_id,
                &new_mapping,
                period_end_fallback,
                &payload.event_id,
            )
            .await?;
        HistoryEventType::Upgraded
    } else {
        app_state
            .subscription_service
            .handle_subscription_downgrade(
                user_id,
                subscription_id,
                realm_id,
                &old_mapping,
                &new_mapping,
            )
            .await?;
        HistoryEventType::Downgraded
    };

    if let Some((subscription, previous)) = synced {
        save_subscription_history(
            &app_state,
            previous.as_ref(),
            &subscription,
            history_event_type,
        )
        .await?;
    }

    Ok(create_placeholder_transaction(
        user_id,
        realm_id,
        if is_upgrade {
            TransactionType::SubscriptionUpgrade
        } else {
            TransactionType::SubscriptionDowngrade
        },
    ))
}

/// Subscription cancellation (immediate or end-of-period).
async fn handle_subscription_canceled(
    app_state: AppState,
    event: Value,
    realm_id: &str,
    _idempotency_key: &str,
) -> Result<PointsTransaction, CoreError> {
    let payload = parse_subscription_canceled_payload(&event)?;
    let event_id = payload.event_id.as_str();

    // Resolve user_id: prefer payload, fall back to existing subscription.
    // When falling back, keep the fetched subscription to avoid a redundant DB query
    // in sync_creem_subscription below.
    let (user_id, existing_subscription) = match payload.user_id {
        Some(uid) => (uid, None),
        None => {
            let existing = app_state
                .billing_repository
                .find_by_external_subscription_id(&payload.external_subscription_id, "creem")
                .await?
                .ok_or_else(|| {
                    CoreError::BadRequest(format!(
                        "Cannot resolve userId: no userId in event and no existing subscription for {}",
                        payload.external_subscription_id
                    ))
                })?;
            let uid = existing.user_id;
            (uid, Some(existing))
        }
    };

    info!(
        realm_id = %realm_id,
        event_id = %event_id,
        "Processing subscription.canceled event"
    );

    let (cancel_mode, period_end, cancel_at) = if payload.cancel_at_period_end {
        let period_end = payload.current_period_end.ok_or_else(|| {
            CoreError::BadRequest("Missing currentPeriodEnd for cancel at period end".to_string())
        })?;

        info!(
            realm_id = %realm_id,
            user_id = %user_id,
            period_end = %period_end,
            event_id = %event_id,
            "Subscription cancel at period end - setting expiration"
        );

        (
            CancelMode::DefaultCancel,
            Some(period_end),
            Some(period_end),
        )
    } else {
        info!(
            realm_id = %realm_id,
            user_id = %user_id,
            event_id = %event_id,
            "Subscription immediate cancel - revoking subscription credits"
        );

        (CancelMode::ImmediateCancel, None, Some(Utc::now()))
    };

    // entitlement_key for targeted revocation
    let entitlement_key = if let Some(key) = &payload.entitlement_key {
        if !key.is_empty() {
            key.clone()
        } else {
            resolve_creem_entitlement_key(&app_state, realm_id, &payload.external_product_id, None)
                .await?
        }
    } else {
        resolve_creem_entitlement_key(&app_state, realm_id, &payload.external_product_id, None)
            .await?
    };

    let synced = sync_creem_subscription(
        &app_state,
        realm_id,
        user_id,
        payload.external_subscription_id.as_str(),
        entitlement_key.clone(),
        payload.external_product_id,
        payload.status,
        payload.current_period_start,
        payload.current_period_end,
        payload.cancel_at_period_end,
        cancel_at,
        existing_subscription,
    )
    .await?;

    // Idempotent: no active entitlement → no-op.
    //
    // PRD §4.1: a missed revoke is a P0 fault; Uuid::nil() would match zero
    // rows and mask the miss, so sync-None fails loud for the retry sweep.
    if let Some(ref synced_pair) = synced {
        let subscription_id = synced_pair.0.id;
        let _output = app_state
            .subscription_service
            .handle_subscription_cancel(
                user_id,
                realm_id,
                subscription_id,
                cancel_mode,
                period_end,
                Some(&entitlement_key),
            )
            .await?;
    } else {
        tracing::warn!(
            realm_id = %realm_id,
            user_id = %user_id,
            entitlement_key = %entitlement_key,
            external_subscription_id = %payload.external_subscription_id,
            "subscription cancel webhook: sync returned no subscription; skipping role/quota \
             revoke to avoid a nil-source_id silent no-op. The compensation/retry sweep must \
             reconcile this entitlement. (PRD §4.1: missed revoke = P0 fault)"
        );
    }

    if let Some((subscription, previous)) = synced {
        save_subscription_history(
            &app_state,
            previous.as_ref(),
            &subscription,
            HistoryEventType::Canceled,
        )
        .await?;
    }

    Ok(create_placeholder_transaction(
        user_id,
        realm_id,
        TransactionType::CancelRevoke,
    ))
}

/// Revokes points per refund type (topup vs subscription).
async fn handle_refund_created(
    app_state: AppState,
    event: Value,
    realm_id: &str,
    _idempotency_key: &str,
) -> Result<PointsTransaction, CoreError> {
    let payload = parse_refund_created_payload(&event)?;
    let event_id = payload.event_id.as_str();

    info!(
        realm_id = %realm_id,
        event_id = %event_id,
        "Processing refund.created event"
    );

    info!(
        realm_id = %realm_id,
        refund_id = %payload.refund_id,
        payment_id = %payload.payment_id,
        amount = payload.amount,
        original_amount = payload.original_amount,
        refund_type = ?payload.refund_type,
        user_id = %payload.user_id,
        event_id = %event_id,
        "Processing refund - revoking points"
    );

    // Resolve the originating attempt (Creem payment_id) so the revoke targets
    // the same source as the grant; no snapshot → fail loud rather than
    // over-revoke an arbitrary pool.
    let attempt = app_state
        .payment_attempt_service
        .get_payment_attempt_by_provider_reference("creem", &payload.payment_id)
        .await
        .map_err(|e| {
            tracing::error!(
                realm_id = %realm_id,
                payment_id = %payload.payment_id,
                error = %e,
                "Failed to look up payment_attempt for refund bucket resolution"
            );
            CoreError::InternalServerError(format!(
                "Failed to resolve bucket for refund {}: {e}",
                payload.refund_id
            ))
        })?
        .ok_or_else(|| {
            CoreError::BadRequest(format!(
                "Cannot resolve bucket for refund {}: no payment_attempt for payment_id {}",
                payload.refund_id, payload.payment_id
            ))
        })?;
    // Explicit refundType keeps authority; Dashboard refunds carry none, so
    // default to whichever side resolves (refund-clawback.md §5.1 FR-2 parity
    // with the Stripe charge.refunded routing).
    let subscription = match payload.external_subscription_id.as_deref() {
        Some(external_subscription_id) => {
            resolve_existing_creem_subscription(&app_state, external_subscription_id).await?
        }
        None => None,
    };
    let route_topup = match payload.refund_type.as_deref() {
        Some("topup") => true,
        Some("subscription") => false,
        _ => {
            if subscription.is_some() {
                false
            } else {
                // A failed mapping load must not fold into the subscription route; fail loud.
                app_state
                    .billing_repository
                    .find_entitlement_mapping_by_id(attempt.target_id)
                    .await
                    .map_err(|e| {
                        tracing::error!(
                            realm_id = %realm_id,
                            payment_id = %payload.payment_id,
                            error = %e,
                            "Failed to load entitlement mapping for refund routing"
                        );
                        CoreError::InternalServerError(format!(
                            "Failed to resolve bucket for refund {}: {e}",
                            payload.refund_id
                        ))
                    })?
                    .is_some_and(|mapping| mapping.billing_type == Some(BillingType::OneTime))
            }
        }
    };

    if route_topup {
        // The provider-reference lookup is realm-free.
        if attempt.realm_id != realm_id {
            return Err(CoreError::BadRequest(format!(
                "Creem refund realm mismatch for payment_id {}",
                payload.payment_id
            )));
        }
        // Payload amount is already incremental (no cumulative figure; the gate
        // aggregates recorded refund rows). Gate denominator is the local snapshot;
        // surface provider divergence.
        if payload.original_amount != attempt.amount {
            tracing::warn!(
                realm_id = %realm_id,
                payment_id = %payload.payment_id,
                provider_original_amount = payload.original_amount,
                attempt_amount = attempt.amount,
                "Creem refund original amount diverges from payment_attempt snapshot (full-refund gate uses the snapshot)"
            );
        }
        let outcome = app_state
            .points_service
            .revoke_topup_refund(TopupRefundRevokeRequest {
                realm_id,
                user_id: payload.user_id,
                payment_attempt_id: attempt.id,
                payment_provider: "creem",
                refund_id: &payload.refund_id,
                refund_amount: payload.amount,
                original_payment_amount: attempt.amount,
                provider_cumulative_refunded: None,
            })
            .await?;

        // Full-refund gate: only a cumulative refund reaching the original
        // amount revokes payment-granted roles; failures propagate (re-runnable).
        if outcome.fully_refunded {
            revoke_payment_roles_for_source(
                &app_state,
                realm_id,
                payload.user_id,
                &attempt.id.to_string(),
            )
            .await?;
            // Fully refunded topup has no subscription row → null subscriptionId.
            app_state
                .webhook_outbound
                .emit(vec![refunded_event(realm_id, payload.user_id, None)])
                .await;
        }

        info!(
            realm_id = %realm_id,
            user_id = %payload.user_id,
            refund_id = %payload.refund_id,
            amount = payload.amount,
            original_amount = payload.original_amount,
            duplicate = outcome.duplicate,
            fully_refunded = outcome.fully_refunded,
            total_revoked = outcome.revoked.total_revoked,
            "Topup refund - proportionally revoked topup credits"
        );
    } else {
        // Idempotent: no active entitlement / already-revoked → no-op.
        let subscription =
            subscription.ok_or_else(|| match payload.external_subscription_id.as_deref() {
                Some(external_subscription_id) => CoreError::BadRequest(format!(
                    "No subscription found for refund {}: external_subscription_id {}",
                    payload.refund_id, external_subscription_id
                )),
                None => CoreError::BadRequest(
                    "Missing subscriptionId in subscription refund payload".to_string(),
                ),
            })?;
        // Provider ids are globally unique per provider account; a foreign
        // subscription would consume the refund while the owning realm's
        // revoke silently no-ops.
        if subscription.realm_id != realm_id {
            return Err(CoreError::Forbidden(format!(
                "Creem refund for subscription {} does not belong to realm {realm_id}",
                subscription.external_subscription_id
            )));
        }

        let _output = app_state
            .subscription_service
            .handle_subscription_cancel(
                payload.user_id,
                realm_id,
                subscription.id,
                CancelMode::ImmediateCancel,
                None,
                None,
            )
            .await?;

        // Mirror Stripe: subscription refunds record a history event; topups skip.
        let history_event = SubscriptionHistoryService::create_subscription_refunded_event(
            &subscription,
            serde_json::json!({
                "provider": "creem",
                "refundId": payload.refund_id,
                "amountRefunded": payload.amount,
                "originalAmount": payload.original_amount,
                "refundType": payload.refund_type.as_deref(),
            }),
            Some(ACTOR_WEBHOOK.to_string()),
        );
        app_state
            .billing_repository
            .save_history_event(history_event)
            .await?;

        app_state
            .webhook_outbound
            .emit(vec![refunded_event(
                realm_id,
                payload.user_id,
                Some(&subscription),
            )])
            .await;

        info!(
            realm_id = %realm_id,
            user_id = %payload.user_id,
            refund_id = %payload.refund_id,
                subscription_id = %subscription.id,
            "Subscription refund - revoked subscription quota entitlement"
        );
    }

    Ok(create_placeholder_transaction(
        payload.user_id,
        realm_id,
        TransactionType::RefundRevoke,
    ))
}

async fn resolve_existing_creem_subscription(
    app_state: &AppState,
    external_subscription_id: &str,
) -> Result<Option<Subscription>, CoreError> {
    app_state
        .billing_repository
        .find_by_external_subscription_id(external_subscription_id, "creem")
        .await
}

async fn handle_subscription_lifecycle_status(
    app_state: AppState,
    event: Value,
    realm_id: &str,
    status: SubscriptionStatus,
) -> Result<PointsTransaction, CoreError> {
    let payload = parse_subscription_lifecycle_payload(&event)?;
    let event_id = payload.event_id.as_str();
    let existing =
        resolve_existing_creem_subscription(&app_state, &payload.external_subscription_id).await?;
    let user_id = payload
        .user_id
        .or_else(|| existing.as_ref().map(|subscription| subscription.user_id))
        .ok_or_else(|| {
            CoreError::BadRequest(format!(
                "Cannot resolve userId for subscription {}",
                payload.external_subscription_id
            ))
        })?;
    let entitlement_key = if let Some(key) = payload.entitlement_key {
        key
    } else if let Some(subscription) = &existing {
        subscription.entitlement_key.clone()
    } else {
        resolve_creem_entitlement_key(&app_state, realm_id, &payload.external_product_id, None)
            .await?
    };
    let external_product_id = if payload.external_product_id.is_empty() {
        existing
            .as_ref()
            .map(|subscription| subscription.external_product_id.clone())
            .unwrap_or_default()
    } else {
        payload.external_product_id
    };
    let cancel_at_period_end = status == SubscriptionStatus::ScheduledCancel;
    let cancel_at = if cancel_at_period_end {
        payload.current_period_end
    } else {
        None
    };

    info!(
        realm_id = %realm_id,
        event_id = %event_id,
        external_subscription_id = %payload.external_subscription_id,
        status = %status.as_str(),
        "Processing Creem subscription lifecycle event"
    );

    let synced = sync_creem_subscription(
        &app_state,
        realm_id,
        user_id,
        &payload.external_subscription_id,
        entitlement_key.clone(),
        external_product_id,
        status,
        payload.current_period_start,
        payload.current_period_end,
        cancel_at_period_end,
        cancel_at,
        existing,
    )
    .await?;

    if let Some((subscription, previous)) = synced.as_ref() {
        let history_event = match previous {
            Some(prev) => detect_change_type(prev, subscription),
            None => HistoryEventType::Created,
        };

        save_subscription_history(&app_state, previous.as_ref(), subscription, history_event)
            .await?;
    }

    // Idempotent: revoke_quota_entitlement keys on (realm, user, bucket, type, source).
    //
    // PRD §4.1: missed revoke is P0; nil source_id would silently match zero rows.
    if status == SubscriptionStatus::Expired {
        match synced.as_ref() {
            Some((subscription, _)) => {
                let _output = app_state
                    .subscription_service
                    .handle_subscription_cancel(
                        user_id,
                        realm_id,
                        subscription.id,
                        CancelMode::ImmediateCancel,
                        None,
                        Some(&entitlement_key),
                    )
                    .await?;
                info!(
                    realm_id = %realm_id,
                    user_id = %user_id,
                    entitlement_key = %entitlement_key,
                    subscription_id = %subscription.id,
                    "Subscription expired - revoked active quota entitlement (window quota model)"
                );
            }
            None => {
                tracing::warn!(
                    realm_id = %realm_id,
                    user_id = %user_id,
                    entitlement_key = %entitlement_key,
                    external_subscription_id = %payload.external_subscription_id,
                    "subscription.expired webhook: sync returned no subscription; skipping \
                     role/quota revoke to avoid a nil-source_id silent no-op. The \
                     compensation/retry sweep must reconcile. (PRD §4.1: missed revoke = P0 fault)"
                );
            }
        }
    }

    Ok(create_placeholder_transaction(
        user_id,
        realm_id,
        TransactionType::SubscriptionGrant,
    ))
}

async fn handle_dispute_created(
    app_state: AppState,
    event: Value,
    realm_id: &str,
) -> Result<PointsTransaction, CoreError> {
    let payload = parse_dispute_created_payload(&event)?;
    let event_id = payload.event_id.as_str();
    let existing =
        resolve_existing_creem_subscription(&app_state, &payload.external_subscription_id).await?;
    let existing = existing.ok_or_else(|| {
        CoreError::BadRequest(format!(
            "Cannot resolve disputed subscription {}",
            payload.external_subscription_id
        ))
    })?;
    let user_id = existing.user_id;
    let mut provider_metadata = serde_json::json!({
        "disputeId": payload.dispute_id,
        "amount": payload.amount,
        "currency": payload.currency,
    });
    if let Some(reason) = payload.reason.as_ref() {
        provider_metadata["reason"] = serde_json::json!(reason);
    }

    info!(
        realm_id = %realm_id,
        event_id = %event_id,
        external_subscription_id = %payload.external_subscription_id,
        dispute_id = %payload.dispute_id,
        "Processing Creem dispute.created event"
    );

    if let Some((subscription, previous)) = sync_subscription(
        &app_state,
        SyncSubscriptionInput {
            provider: "creem",
            realm_id: realm_id.to_string(),
            user_id: Some(user_id),
            external_subscription_id: payload.external_subscription_id,
            external_product_id: if payload.external_product_id.is_empty() {
                existing.external_product_id.clone()
            } else {
                payload.external_product_id
            },
            entitlement_key: existing.entitlement_key.clone(),
            external_price_id: existing.external_price_id.clone(),
            provider_metadata: Some(provider_metadata),
            status: SubscriptionStatus::Dispute,
            current_period_start: existing.current_period_start,
            current_period_end: existing.current_period_end,
            cancel_at_period_end: existing.cancel_at_period_end,
            cancel_at: existing.cancel_at,
            existing_subscription: Some(existing),
        },
    )
    .await?
    {
        save_subscription_history(
            &app_state,
            previous.as_ref(),
            &subscription,
            HistoryEventType::Disputed,
        )
        .await?;
    }

    Ok(create_placeholder_transaction(
        user_id,
        realm_id,
        TransactionType::SubscriptionGrant,
    ))
}

/// Canonical Creem event-type routing, shared by the live webhook and reprocess.
async fn process_creem_event_once(
    app_state: AppState,
    event: &Value,
    realm_id: &str,
    idempotency_key: &str,
    event_id: &str,
    event_type: &str,
) -> Result<PointsTransaction, CoreError> {
    match event_type {
        "checkout.completed" => {
            handle_checkout_completed(app_state.clone(), event.clone(), realm_id, idempotency_key)
                .await
        }
        "subscription.paid" => {
            handle_subscription_paid(app_state.clone(), event.clone(), realm_id, idempotency_key)
                .await
        }
        "subscription.update" => {
            handle_subscription_updated(app_state.clone(), event.clone(), realm_id, idempotency_key)
                .await
        }
        "subscription.canceled" => {
            handle_subscription_canceled(
                app_state.clone(),
                event.clone(),
                realm_id,
                idempotency_key,
            )
            .await
        }
        "subscription.active" => {
            handle_subscription_lifecycle_status(
                app_state.clone(),
                event.clone(),
                realm_id,
                SubscriptionStatus::Active,
            )
            .await
        }
        "subscription.trialing" => {
            handle_subscription_lifecycle_status(
                app_state.clone(),
                event.clone(),
                realm_id,
                SubscriptionStatus::Trialing,
            )
            .await
        }
        "subscription.paused" => {
            handle_subscription_lifecycle_status(
                app_state.clone(),
                event.clone(),
                realm_id,
                SubscriptionStatus::Paused,
            )
            .await
        }
        "subscription.past_due" => {
            handle_subscription_lifecycle_status(
                app_state.clone(),
                event.clone(),
                realm_id,
                SubscriptionStatus::PastDue,
            )
            .await
        }
        "subscription.scheduled_cancel" => {
            handle_subscription_lifecycle_status(
                app_state.clone(),
                event.clone(),
                realm_id,
                SubscriptionStatus::ScheduledCancel,
            )
            .await
        }
        "subscription.expired" => {
            handle_subscription_lifecycle_status(
                app_state.clone(),
                event.clone(),
                realm_id,
                SubscriptionStatus::Expired,
            )
            .await
        }
        "refund.created" => {
            handle_refund_created(app_state.clone(), event.clone(), realm_id, idempotency_key).await
        }
        "dispute.created" => {
            handle_dispute_created(app_state.clone(), event.clone(), realm_id).await
        }
        _ => {
            warn!(
                realm_id = %realm_id,
                event_id = %event_id,
                event_type = %event_type,
                "Unknown Creem event type - ignoring"
            );
            Ok(create_placeholder_transaction(
                Uuid::now_v7(),
                realm_id,
                TransactionType::SubscriptionGrant,
            ))
        }
    }
}

/// Outcome of the Creem payment_event dedup lookup (see
/// get_or_create_creem_payment_event).
enum CreemEventDedup {
    /// A processed row already exists — duplicate delivery.
    AlreadyProcessed,
    /// A concurrent delivery won the insert race.
    ConcurrentInsert,
    /// A prior attempt failed (processed=false) — retry on its row.
    RetryExisting(PaymentEvent),
    /// Fresh row inserted for this delivery.
    Created(PaymentEvent),
}

/// Find-or-create the Creem payment_event dedup row with the processed-aware
/// contract shared by the live webhook and the compensation path: a
/// processed row is a tombstone (the caller answers OK), an unprocessed row
/// is a prior failed attempt retried on its own row so the
/// PaymentEventRetryJob backoff governs persistent failures, and losing the
/// insert's unique-constraint race means a concurrent delivery already owns
/// the event.
async fn get_or_create_creem_payment_event(
    app_state: &AppState,
    realm_id: &str,
    event: &Value,
    event_id: &str,
    event_type: &str,
) -> Result<CreemEventDedup, CoreError> {
    if let Some(existing) = app_state
        .billing_repository
        .find_payment_event_by_external_id(realm_id, event_id, "creem")
        .await?
    {
        if existing.processed {
            return Ok(CreemEventDedup::AlreadyProcessed);
        }
        return Ok(CreemEventDedup::RetryExisting(existing));
    }
    match app_state
        .billing_repository
        .create_payment_event(PaymentEvent {
            id: Uuid::now_v7(),
            realm_id: realm_id.to_string(),
            external_event_id: event_id.to_string(),
            payment_provider: "creem".to_string(),
            event_type: event_type.to_string(),
            subscription_id: None,
            payload: event.clone(),
            processed: false,
            processing_started_at: None,
            created_at: Utc::now(),
        })
        .await
    {
        Ok(saved) => Ok(CreemEventDedup::Created(saved)),
        Err(CoreError::DatabaseError(ref msg))
            if crate::webhook_common::is_unique_violation_msg(msg) =>
        {
            Ok(CreemEventDedup::ConcurrentInsert)
        }
        Err(e) => Err(e),
    }
}

/// Handle Creem webhook events
///
/// Verifies signature, checks idempotency, routes to appropriate handler,
/// and returns 200 OK. Processing happens synchronously.
#[utoipa::path(
    post,
    path = "/api/third/pay/{realmId}/creem/webhooks",
    params(
        ("realmId" = String, Path, description = "Realm id")
    ),
    request_body = String,
    responses(
        (status = 200, description = "Event processed (or idempotent replay / ignorable event)"),
        (status = 400, description = "Invalid JSON payload or missing signature"),
        (status = 401, description = "Invalid or expired webhook signature"),
        (status = 500, description = "Internal error (Creem will retry)")
    ),
    tag = "billing.webhooks",
    operation_id = "creem_webhook_handler"
)]
#[tracing::instrument(
    // body carries provider PII; headers carry the signature.
    skip(app_state, realm_id, headers, body),
    fields(http.route = "/api/billing/webhook")
)]
pub async fn handle_creem_webhook(
    State(app_state): State<AppState>,
    Path(realm_id): Path<String>,
    headers: HeaderMap,
    body: String,
) -> Result<StatusCode, CoreError> {
    // Verify the signature BEFORE parsing (mirror of the Stripe handler;
    // serde_json RUSTSEC-2026-0650 class).

    let signature = headers
        .get("creem-signature")
        .and_then(|h| h.to_str().ok())
        .ok_or_else(|| {
            error!("Missing creem-signature header");
            CoreError::BadRequest("Missing signature".to_string())
        })?;

    let webhook_secret = app_state
        .realm_config_repository
        .get(
            realm_id.to_string(),
            "creem".to_string(),
            "webhook_secret".to_string(),
        )
        .await
        .map_err(|e| {
            error!("Failed to load webhook secret from database: {}", e);
            CoreError::InternalServerError(format!("Database error: {}", e))
        })?
        .filter(|c| c.enabled && !c.config_value.trim().is_empty())
        .map(|c| c.config_value)
        .ok_or_else(|| {
            error!(
                realm_id = %realm_id,
                "Webhook secret not found in database"
            );
            CoreError::InternalServerError(format!(
                "Webhook secret not configured for realm: {}",
                realm_id
            ))
        })?;

    verify_webhook_signature(body.as_bytes(), signature, &webhook_secret)?;

    let event: Value = serde_json::from_str(&body).map_err(|e| {
        error!("Failed to parse webhook JSON: {}", e);
        CoreError::BadRequest(format!("Invalid JSON: {}", e))
    })?;

    let event_id = parse_event_id(&event)?;
    let event_type = event["eventType"]
        .as_str()
        .ok_or_else(|| CoreError::BadRequest("Missing eventType".to_string()))?
        .to_string();

    let saved_event = match get_or_create_creem_payment_event(
        &app_state,
        &realm_id,
        &event,
        &event_id,
        &event_type,
    )
    .await?
    {
        CreemEventDedup::AlreadyProcessed => {
            info!(
                realm_id = %realm_id,
                event_id = %event_id,
                event_type = %event_type,
                "Duplicate webhook event - returning OK"
            );
            return Ok(StatusCode::OK);
        }
        CreemEventDedup::ConcurrentInsert => {
            info!(
                realm_id = %realm_id,
                event_id = %event_id,
                event_type = %event_type,
                "Concurrent webhook event already inserted - returning OK"
            );
            return Ok(StatusCode::OK);
        }
        CreemEventDedup::RetryExisting(existing) => {
            // Prior attempt failed: retry on this row
            info!(
                realm_id = %realm_id,
                event_id = %event_id,
                event_type = %event_type,
                "Retrying unprocessed webhook event"
            );
            existing
        }
        CreemEventDedup::Created(saved) => saved,
    };

    let idempotency_key = format!("creem_{}", event_id);
    let idempotency_service = &app_state.idempotency_service;

    let idempotency_result = idempotency_service
        .check_or_create(&realm_id, &idempotency_key, &body)
        .await?;

    if let IdempotencyResult::Cached {
        transaction: PointsTransaction {
            id: transaction_id, ..
        },
    } = idempotency_result
    {
        let _ = app_state
            .billing_repository
            .mark_payment_event_processed(saved_event.id)
            .await;

        info!(
            realm_id = %realm_id,
            event_id = %event_id,
            event_type = %event_type,
            transaction_id = %transaction_id,
            "Returning cached result for duplicate webhook event"
        );
        return Ok(StatusCode::OK);
    }

    let result = process_creem_event_once(
        app_state.clone(),
        &event,
        &realm_id,
        &idempotency_key,
        &event_id,
        &event_type,
    )
    .await;

    match result {
        Ok(transaction) => {
            if let Err(e) = idempotency_service
                .save_result(&realm_id, &idempotency_key, &transaction)
                .await
            {
                error!(
                    realm_id = %realm_id,
                    idempotency_key = %idempotency_key,
                    error = %e,
                    "Failed to save idempotency result"
                );
            }

            let _ = app_state
                .billing_repository
                .mark_payment_event_processed(saved_event.id)
                .await;
        }
        Err(e) => {
            error!(
                realm_id = %realm_id,
                event_id = %event_id,
                event_type = %event_type,
                error = %e,
                "Webhook handler failed"
            );

            let _ = idempotency_service
                .mark_failed(&realm_id, &idempotency_key)
                .await;

            return Err(e);
        }
    }

    info!(
        realm_id = %realm_id,
        event_id = %event_id,
        event_type = %event_type,
        "Webhook processed successfully"
    );

    Ok(StatusCode::OK)
}

/// Revocation events are exempt from the "Missing or invalid" tombstone
/// predicate: a refund/chargeback whose payload cannot name the
/// payment (REST compensation data carries no paymentId) must stay a pending,
/// retryable row — tombstoning it would mark the clawback as permanently
/// handled and the refunded buyer would keep their points/roles forever.
/// Mirrors the Apple REFUND path (iap_handlers.rs) where a revoke racing ahead
/// of its attempt stays live for the retry sweep; the recurring Err keeps the
/// failure visible to the caller's logs.
fn is_creem_revocation_event(event_type: &str) -> bool {
    matches!(event_type, "refund.created" | "dispute.created")
}

/// Deterministic synthetic refund id for REST compensation. The transaction id
/// is NOT the refund id (payment_refunds dedupes on refund id); embedding the
/// cumulative figure keeps a later partial refund a distinct logical refund.
fn creem_compensation_refund_id(tx_id: &str, cumulative_refunded: i64) -> String {
    format!("{tx_id}:refund:{cumulative_refunded}")
}

/// Reference candidates a synthetic refund can resolve against, most specific
/// first: renewals store `creem_renewal:{sub}:{tx}`, the first subscription
/// payment stores the subscription id, one-time checkouts store the checkout
/// id (reached from the order id via the fulfillment-time invoice row).
fn creem_refund_reference_candidates(
    tx_id: Option<&str>,
    sub_id: Option<&str>,
    checkout_id: Option<&str>,
    order_id: Option<&str>,
) -> Vec<String> {
    let mut candidates = Vec::new();
    if let (Some(tx), Some(sub)) = (tx_id, sub_id) {
        candidates.push(format!("creem_renewal:{sub}:{tx}"));
    }
    if let Some(sub) = sub_id {
        candidates.push(sub.to_string());
    }
    if let Some(checkout) = checkout_id {
        candidates.push(checkout.to_string());
    }
    if let Some(order) = order_id {
        candidates.push(order.to_string());
    }
    if let Some(tx) = tx_id {
        candidates.push(tx.to_string());
    }
    candidates
}

/// One-time checkouts store the checkout id as the attempt reference, which
/// the REST sweep cannot name; the invoice row written at fulfillment maps
/// the Creem order id back to that checkout id.
async fn lookup_creem_checkout_id_by_order(
    app_state: &AppState,
    realm_id: &str,
    order_id: &str,
) -> Result<Option<String>, CoreError> {
    sqlx::query_scalar::<_, String>(
        "SELECT external_invoice_id FROM invoice \
         WHERE realm_id = $1 AND payment_provider = 'creem' \
           AND external_order_id = $2 AND external_invoice_id IS NOT NULL \
         LIMIT 1",
    )
    .bind(realm_id)
    .bind(order_id)
    .fetch_optional(&app_state.pool)
    .await
    .map_err(|e| CoreError::DatabaseError(e.to_string()))
}

/// Refund rows the live webhook (or an earlier sweep) already recorded for
/// this attempt — the already-revoked share of the provider's cumulative
/// `refundedAmount`.
async fn recorded_creem_refund_total(
    app_state: &AppState,
    realm_id: &str,
    attempt_id: Uuid,
) -> Result<i64, CoreError> {
    sqlx::query_scalar::<_, i64>(
        "SELECT COALESCE(SUM(amount), 0)::BIGINT FROM payment_refunds \
         WHERE payment_attempt_id = $1 AND realm_id = $2 AND payment_provider = 'creem'",
    )
    .bind(attempt_id)
    .bind(realm_id)
    .fetch_one(&app_state.pool)
    .await
    .map_err(|e| CoreError::DatabaseError(e.to_string()))
}

/// The attempt's recorded refund row that closed the full-refund gate
/// (`cumulative_refunded_after >= original_payment_amount`), if any: proof the
/// credit clawback committed under the gate the role revoke depends on.
async fn fully_refunded_creem_refund_row(
    app_state: &AppState,
    realm_id: &str,
    attempt_id: Uuid,
) -> Result<Option<(String, i64, i64)>, CoreError> {
    sqlx::query_as::<_, (String, i64, i64)>(
        "SELECT refund_id, amount, original_payment_amount FROM payment_refunds \
         WHERE payment_attempt_id = $1 AND realm_id = $2 AND payment_provider = 'creem' \
           AND cumulative_refunded_after >= original_payment_amount \
         ORDER BY cumulative_refunded_after DESC, created_at DESC LIMIT 1",
    )
    .bind(attempt_id)
    .bind(realm_id)
    .fetch_optional(&app_state.pool)
    .await
    .map_err(|e| CoreError::DatabaseError(e.to_string()))
}

struct ResolvedCreemRefundTarget {
    payment_id: String,
    attempt_id: Uuid,
    user_id: Uuid,
}

/// Backfill webhook-only fields (`paymentId`, `originalAmount`, `subscriptionId`,
/// `metadata.herald_user_id`, refunded `amount`) on synthetic Creem REST compensation
/// `refund.created` payloads from local billing records. The REST sweep only carries
/// the transaction's CUMULATIVE `refundedAmount`, so the increment handed to
/// `handle_refund_created` is that figure minus refunds already recorded locally;
/// `None` means every recorded refund is partial (nothing left to revoke, the
/// full-refund role gate never opened). A recorded FULL refund instead replays
/// under its recorded refund id so a missed role revoke is retried.
/// Unresolvable events stay incomplete so `reprocess_creem_event` keeps them
/// un-tombstoned for retry/review.
async fn enrich_creem_compensation_refund_event(
    app_state: &AppState,
    realm_id: &str,
    event: &Value,
) -> Option<Value> {
    let mut enriched = event.clone();
    {
        let Some(object) = enriched.get_mut("object").and_then(Value::as_object_mut) else {
            // A malformed synthetic payload must fail the handler (stays
            // pending), not read as "already reconciled".
            return Some(enriched);
        };

        let has_payment_id = object
            .get("paymentId")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty());
        let has_original_amount = object
            .get("originalAmount")
            .and_then(Value::as_i64)
            .is_some();
        let has_user_id = object
            .get("metadata")
            .map(|m| metadata_value(m, "herald_user_id", "userId"))
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty());
        if has_payment_id && has_original_amount && has_user_id {
            return Some(enriched);
        }

        // The original charge must be read before `amount` is repurposed as
        // this refund's own increment.
        let original_amount = object
            .get("amountPaid")
            .and_then(Value::as_i64)
            .filter(|v| *v > 0)
            .or_else(|| object.get("amount").and_then(Value::as_i64))
            .filter(|v| *v > 0);
        let cumulative_refunded = object
            .get("refundedAmount")
            .and_then(Value::as_i64)
            .filter(|v| *v > 0);

        let tx_id = object.get("id").and_then(Value::as_str).map(str::to_string);
        let order_id = object
            .get("order")
            .and_then(|o| o.get("orderId").or_else(|| o.get("id")))
            .and_then(Value::as_str)
            .map(str::to_string);
        let sub_id = object
            .get("subscriptionId")
            .and_then(Value::as_str)
            .or_else(|| {
                object
                    .get("subscription")
                    .and_then(|s| s.get("subscriptionId").or_else(|| s.get("id")))
                    .and_then(Value::as_str)
            })
            .map(str::to_string);

        // The provider-reference lookup is realm-free; only in-realm hits may
        // anchor the revoke (multiple realms can share one Creem account).
        let mut resolved = None;
        if has_payment_id
            && let Some(payment_id) = object.get("paymentId").and_then(Value::as_str)
            && let Ok(Some(attempt)) = app_state
                .payment_attempt_service
                .get_payment_attempt_by_provider_reference("creem", payment_id)
                .await
            && attempt.realm_id == realm_id
        {
            resolved = Some(ResolvedCreemRefundTarget {
                payment_id: payment_id.to_string(),
                attempt_id: attempt.id,
                user_id: attempt.user_id,
            });
        }
        if resolved.is_none() && !has_payment_id {
            let checkout_id = match &order_id {
                Some(order) => {
                    match lookup_creem_checkout_id_by_order(app_state, realm_id, order).await {
                        Ok(checkout) => checkout,
                        Err(e) => {
                            warn!(
                                realm_id = %realm_id,
                                order_id = %order,
                                error = %e,
                                "Creem compensation refund: order→checkout lookup failed — trying remaining references"
                            );
                            None
                        }
                    }
                }
                None => None,
            };
            for candidate in creem_refund_reference_candidates(
                tx_id.as_deref(),
                sub_id.as_deref(),
                checkout_id.as_deref(),
                order_id.as_deref(),
            ) {
                if let Ok(Some(attempt)) = app_state
                    .payment_attempt_service
                    .get_payment_attempt_by_provider_reference("creem", &candidate)
                    .await
                    && attempt.realm_id == realm_id
                {
                    resolved = Some(ResolvedCreemRefundTarget {
                        payment_id: candidate,
                        attempt_id: attempt.id,
                        user_id: attempt.user_id,
                    });
                    break;
                }
            }
        }

        // The increment must be established before the refund may proceed: an
        // unreadable refund ledger OR a divergent (negative) remainder leaves
        // `paymentId` absent so the parse fails and the row stays pending —
        // proceeding with the payload's ORIGINAL amount would full-revoke.
        let mut refund_increment_unresolved = false;
        // (refund_id, amount, original_payment_amount) of a recorded FULL refund
        // the replay must carry — see the remainder == 0 arm below.
        let mut recorded_full_refund_replay: Option<(String, i64, i64)> = None;
        if let Some(target) = &resolved {
            if let Some(cumulative) = cumulative_refunded {
                // Accepted race: this read sits outside the primitive's
                // per-attempt advisory lock — a live-webhook refund committing
                // before the insert double-records; the next sweep detects it
                // (recorded > cumulative → pending, never a fuzzy revoke).
                match recorded_creem_refund_total(app_state, realm_id, target.attempt_id).await {
                    Ok(recorded) => {
                        let remainder = cumulative.saturating_sub(recorded);
                        if remainder == 0 {
                            // A refund row proves the CREDIT revoke committed,
                            // not the ROLE revoke that runs after it: a recorded
                            // full refund must replay to retry that role revoke.
                            match fully_refunded_creem_refund_row(
                                app_state,
                                realm_id,
                                target.attempt_id,
                            )
                            .await
                            {
                                Ok(Some(row)) => recorded_full_refund_replay = Some(row),
                                Ok(None) => {
                                    info!(
                                        realm_id = %realm_id,
                                        payment_attempt_id = %target.attempt_id,
                                        cumulative_refunded = cumulative,
                                        "Creem compensation refund fully recorded by earlier deliveries — nothing left to revoke"
                                    );
                                    return None;
                                }
                                Err(e) => {
                                    warn!(
                                        realm_id = %realm_id,
                                        payment_attempt_id = %target.attempt_id,
                                        error = %e,
                                        "Creem compensation refund: cannot read recorded refund rows — resolving nothing so the row stays pending"
                                    );
                                    refund_increment_unresolved = true;
                                }
                            }
                        }
                        if remainder > 0 {
                            object.insert("amount".to_string(), Value::from(remainder));
                            let refund_tx = tx_id
                                .as_deref()
                                .or_else(|| event.get("id").and_then(Value::as_str))
                                .unwrap_or("unknown-transaction");
                            object.insert(
                                "id".to_string(),
                                Value::String(creem_compensation_refund_id(refund_tx, cumulative)),
                            );
                        }
                        // A negative remainder means the provider cumulative
                        // shrank below the recorded total (divergence): the
                        // increment is unknowable — pending review, not a revoke.
                        if remainder < 0 {
                            refund_increment_unresolved = true;
                        }
                    }
                    Err(e) => {
                        warn!(
                            realm_id = %realm_id,
                            payment_attempt_id = %target.attempt_id,
                            error = %e,
                            "Creem compensation refund: cannot read recorded refunds — resolving nothing so the row stays pending"
                        );
                        refund_increment_unresolved = true;
                    }
                }
            }
            if !has_payment_id && !refund_increment_unresolved {
                object.insert(
                    "paymentId".to_string(),
                    Value::String(target.payment_id.clone()),
                );
            }
        }
        // No resolved reference (or an unreadable refund ledger): `paymentId`
        // stays absent, the parse fails with "Missing or invalid paymentId" and
        // the revocation exemption keeps the row pending — never a fuzzy revoke.

        if !has_original_amount && let Some(original) = original_amount {
            object.insert("originalAmount".to_string(), Value::from(original));
        }

        // Replay an already-recorded FULL refund under its recorded refund id
        // and figures: the primitive's ON CONFLICT duplicate path re-reports the
        // row's own gate state (fully_refunded, no credit re-revoke), so
        // `handle_refund_created` retries the missed role revoke idempotently.
        if let Some((refund_id, amount, original)) = recorded_full_refund_replay {
            object.insert("amount".to_string(), Value::from(amount));
            object.insert("originalAmount".to_string(), Value::from(original));
            object.insert("id".to_string(), Value::String(refund_id));
        }

        if object
            .get("subscriptionId")
            .and_then(Value::as_str)
            .is_none()
            && let Some(ref sid) = sub_id
        {
            object.insert("subscriptionId".to_string(), Value::String(sid.clone()));
        }

        if !has_user_id {
            let mut resolved_user_id = resolved.as_ref().map(|target| target.user_id.to_string());
            if resolved_user_id.is_none()
                && let Some(ref sid) = sub_id
                && let Ok(Some(sub)) = app_state
                    .billing_repository
                    .find_by_external_subscription_id(sid, "creem")
                    .await
                && sub.realm_id == realm_id
            {
                resolved_user_id = Some(sub.user_id.to_string());
            }
            if resolved_user_id.is_none() {
                for candidate in [order_id.as_deref(), tx_id.as_deref()]
                    .into_iter()
                    .flatten()
                {
                    if let Ok(Some(attempt)) = app_state
                        .payment_attempt_service
                        .get_payment_attempt_by_provider_reference("creem", candidate)
                        .await
                        && attempt.realm_id == realm_id
                    {
                        resolved_user_id = Some(attempt.user_id.to_string());
                        break;
                    }
                }
            }
            if let Some(user_id) = resolved_user_id {
                let metadata = object
                    .entry("metadata".to_string())
                    .or_insert_with(|| serde_json::json!({}));
                if let Some(meta_obj) = metadata.as_object_mut() {
                    meta_obj.insert("herald_user_id".to_string(), Value::String(user_id));
                }
            }
        }
    }

    Some(enriched)
}

/// Reprocess a single Creem event that Herald missed (compensation path).
///
/// Unlike the normal webhook flow, this:
/// - Skips Redis idempotency checks entirely
/// - Skips signature verification (event comes from Creem API, not webhook)
/// - Uses DB `payment_event` for idempotency only
/// - Reuses the same match routing via `process_creem_event_once`
pub(crate) async fn reprocess_creem_event(
    app_state: AppState,
    realm_id: &str,
    event: &Value,
    event_type: &str,
) -> Result<(), CoreError> {
    let event_id = parse_event_id(event)?;

    let saved_event =
        match get_or_create_creem_payment_event(&app_state, realm_id, event, &event_id, event_type)
            .await?
        {
            CreemEventDedup::AlreadyProcessed => {
                info!(
                    realm_id = %realm_id,
                    event_id = %event_id,
                    event_type = %event_type,
                    "Creem compensation: event already processed, skipping"
                );
                return Ok(());
            }
            CreemEventDedup::ConcurrentInsert => {
                info!(
                    realm_id = %realm_id,
                    event_id = %event_id,
                    event_type = %event_type,
                    "Creem compensation: concurrent insert detected, event already handled"
                );
                return Ok(());
            }
            CreemEventDedup::RetryExisting(existing) => {
                // Prior attempt failed: retry on its row (PaymentEventRetryJob governs).
                info!(
                    realm_id = %realm_id,
                    event_id = %event_id,
                    event_type = %event_type,
                    "Creem compensation: retrying unprocessed event"
                );
                existing
            }
            CreemEventDedup::Created(saved) => saved,
        };

    // Synthetic key (not used for Redis, only passed to handlers)
    let idempotency_key = format!("compensation_creem_{}", event_id);

    // Only the synthetic-refund path needs an owned payload; borrowing the original
    // avoids a full event deep-clone on every other compensation event.
    let event_to_process: std::borrow::Cow<'_, Value> = if event_type == "refund.created" {
        match enrich_creem_compensation_refund_event(&app_state, realm_id, event).await {
            Some(enriched) => std::borrow::Cow::Owned(enriched),
            None => {
                // The cumulative refundedAmount is fully covered by PARTIAL
                // refund rows the live webhook (or an earlier sweep) already
                // recorded — the full-refund role gate never opened, so the
                // clawback is complete: tombstone instead of re-revoking. (A
                // recorded FULL refund replays through the handler instead, to
                // retry a possibly-missed role revoke.)
                if let Err(mark_err) = app_state
                    .billing_repository
                    .mark_payment_event_processed(saved_event.id)
                    .await
                {
                    tracing::error!(
                        realm_id = %realm_id,
                        event_id = %event_id,
                        event_type = %event_type,
                        error = %mark_err,
                        "Creem compensation: refund already reconciled but failed to tombstone — it will be reprocessed on next run"
                    );
                } else {
                    tracing::info!(
                        realm_id = %realm_id,
                        event_id = %event_id,
                        event_type = %event_type,
                        "Creem compensation: refund fully recorded by earlier deliveries — nothing left to revoke"
                    );
                }
                return Ok(());
            }
        }
    } else {
        std::borrow::Cow::Borrowed(event)
    };

    let result = process_creem_event_once(
        app_state.clone(),
        &event_to_process,
        realm_id,
        &idempotency_key,
        &event_id,
        event_type,
    )
    .await;

    // REST compensation payloads lack webhook metadata; missing-field
    // BadRequests are best-effort skips. Revocation events never tombstone on
    // failure, and ANY failure older than 24h (missing REST metadata,
    // unresolvable payment reference, amount divergence, ...) escalates to the
    // manual-review alert — a compensated refund sitting un-revoked must not
    // stay silent.
    let result = match result {
        Err(CoreError::NotFound | CoreError::Forbidden(_)) => {
            // Multiple realms share one Creem account: NotFound/Forbidden can
            // never succeed on retry — tombstone instead of failing every sweep.
            info!(
                realm_id = %realm_id,
                event_id = %event_id,
                event_type = %event_type,
                "Creem compensation: event is not processable in this realm — skipping (foreign realm sharing the account, or cleaned-up record)"
            );
            if let Err(mark_err) = app_state
                .billing_repository
                .mark_payment_event_processed(saved_event.id)
                .await
            {
                tracing::error!(
                    realm_id = %realm_id,
                    event_id = %event_id,
                    event_type = %event_type,
                    error = %mark_err,
                    "Creem compensation: failed to tombstone skipped event — it will be reprocessed on next run"
                );
            }
            return Ok(());
        }
        Err(e) if is_creem_revocation_event(event_type) => {
            // Refund/dispute compensation never tombstones: a missed clawback
            // must stay retryable, and after 24h it escalates to manual
            // review so an un-revoked refund cannot sit silent.
            let age_hours = chrono::Utc::now()
                .signed_duration_since(saved_event.created_at)
                .num_hours();
            if age_hours >= 24 {
                tracing::error!(
                    realm_id = %realm_id,
                    event_id = %event_id,
                    event_type = %event_type,
                    age_hours,
                    needs_manual_review = true,
                    error = %e,
                    "Creem compensation revocation event still failing after 24h; keeping un-tombstoned for manual review"
                );
            }
            Err(e)
        }
        Err(CoreError::BadRequest(ref msg)) if msg.contains("Missing or invalid") => {
            warn!(
                realm_id = %realm_id,
                event_id = %event_id,
                event_type = %event_type,
                error = %msg,
                "Creem compensation: skipping event due to missing metadata (expected for REST API compensation)"
            );
            // Tombstone so we don't retry indefinitely.
            let _ = app_state
                .billing_repository
                .mark_payment_event_processed(saved_event.id)
                .await;
            return Ok(());
        }
        other => other,
    };

    match result {
        Ok(_transaction) => {
            if let Err(e) = app_state
                .billing_repository
                .mark_payment_event_processed(saved_event.id)
                .await
            {
                tracing::error!(
                    realm_id = %realm_id,
                    event_id = %event_id,
                    event_type = %event_type,
                    error = %e,
                    "Creem compensation: handler succeeded but failed to mark payment_event as processed — event may be reprocessed on next run"
                );
            } else {
                tracing::info!(
                    realm_id = %realm_id,
                    event_id = %event_id,
                    event_type = %event_type,
                    "Creem compensation: event reprocessed successfully"
                );
            }
            Ok(())
        }
        Err(e) => {
            error!(
                realm_id = %realm_id,
                event_id = %event_id,
                event_type = %event_type,
                error = %e,
                "Creem compensation: failed to reprocess event"
            );
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 吊销类事件（refund/dispute）的合成补偿 payload 解析失败被墓碑谓词豁免：
    // 行保持 pending 由 PaymentEventRetryJob 重试，绝不能被静默收敛。

    #[test]
    fn parse_dispute_created_accepts_compensation_synthetic_subscription() {
        // 嵌套订阅对象同时携带 `subscriptionId` 与 `id`。
        let event: Value = serde_json::json!({
            "id": "tx_chargeback_1:dispute.created",
            "eventType": "dispute.created",
            "object": {
                "id": "tx_chargeback_1",
                "type": "payment",
                "status": "chargeback",
                "amount": 5000,
                "currency": "USD",
                "subscription": { "subscriptionId": "sub_123", "id": "sub_123" },
                "customer": { "customerId": "cust_1" }
            }
        });
        let payload = parse_dispute_created_payload(&event).unwrap();
        assert_eq!(payload.external_subscription_id, "sub_123");
        assert_eq!(payload.dispute_id, "tx_chargeback_1");
    }

    #[test]
    fn parse_refund_created_synthetic_missing_payment_id_stays_retryable() {
        // REST 数据没有 paymentId：解析必失败，但吊销类事件必须被豁免（保持 pending）。
        let event: Value = serde_json::json!({
            "id": "tx_refunded_1:refund.created",
            "eventType": "refund.created",
            "object": {
                "id": "tx_refunded_1",
                "type": "payment",
                "status": "paid",
                "amount": 5000,
                "currency": "USD",
                "subscription": { "subscriptionId": "sub_123", "id": "sub_123" },
                "customer": { "customerId": "cust_1" }
            }
        });
        let err = match parse_refund_created_payload(&event) {
            Err(err) => err,
            Ok(_) => panic!("the compensation refund shape must fail to parse (no paymentId)"),
        };
        let CoreError::BadRequest(msg) = &err else {
            panic!("missing paymentId must be a BadRequest, got {err:?}");
        };
        assert!(
            msg.contains("Missing or invalid"),
            "the parse failure must stay in the graceful-skip message family, got: {msg}"
        );
        assert!(
            is_creem_revocation_event("refund.created"),
            "refund.created must be exempt from the tombstone predicate (a swallowed refund lets the buyer keep points/roles)"
        );
    }

    #[test]
    fn tombstone_predicate_exempts_only_revocation_events() {
        // 吊销类事件豁免、其余合成 payload 缺字段仍走优雅墓碑收敛。
        assert!(is_creem_revocation_event("refund.created"));
        assert!(is_creem_revocation_event("dispute.created"));
        assert!(
            !is_creem_revocation_event("checkout.completed"),
            "non-revocation events keep the graceful-tombstone convergence"
        );
        assert!(!is_creem_revocation_event("subscription.paid"));
    }

    // REST 数据只有累计 refundedAmount：合成 refund id 必须区别于交易 id
    // （payment_refunds 按退款单 id 判重），且随累计值递增保持每笔增量独立。
    #[test]
    fn compensation_refund_id_is_distinct_per_cumulative_state() {
        let first = creem_compensation_refund_id("tx_1", 500);
        let second = creem_compensation_refund_id("tx_1", 800);
        assert_eq!(first, "tx_1:refund:500");
        assert_ne!(
            first, second,
            "a later partial refund must not collide with the earlier synthetic refund row"
        );
        assert_ne!(
            first, "tx_1",
            "the transaction id must not be the refund id"
        );
    }

    // 解析候选必须对准 fulfillment 实际存储的引用，且按 specificity 排序：
    // renewal key → 订阅 id → （order 反查出的）checkout id → order/tx 兜底。
    #[test]
    fn refund_reference_candidates_target_stored_references_in_order() {
        let candidates = creem_refund_reference_candidates(
            Some("tx_1"),
            Some("sub_1"),
            Some("ch_1"),
            Some("ord_1"),
        );
        assert_eq!(
            candidates,
            vec![
                "creem_renewal:sub_1:tx_1".to_string(),
                "sub_1".to_string(),
                "ch_1".to_string(),
                "ord_1".to_string(),
                "tx_1".to_string(),
            ]
        );

        // One-time checkout: only the order→invoice→checkout read path and the
        // legacy direct ids remain.
        assert_eq!(
            creem_refund_reference_candidates(Some("tx_2"), None, Some("ch_2"), Some("ord_2")),
            vec!["ch_2".to_string(), "ord_2".to_string(), "tx_2".to_string()]
        );
    }

    // refund-clawback.md §5.1 FR-2: Dashboard 退款不带 refundType，解析为 None
    // 而非默认 "subscription"；路由层按可解析侧分流（对齐 Stripe）。

    fn dashboard_refund_event() -> Value {
        serde_json::json!({
            "id": "evt_refund_dashboard",
            "eventType": "refund.created",
            "object": {
                "id": "re_1",
                "paymentId": "pay_1",
                "amount": 5000,
                "originalAmount": 10000,
                "metadata": { "herald_user_id": "00000000-0000-0000-0000-000000000001" }
            }
        })
    }

    #[test]
    fn parse_refund_created_missing_refund_type_metadata_is_none() {
        let payload = parse_refund_created_payload(&dashboard_refund_event()).unwrap();
        assert_eq!(payload.refund_type, None);
        assert_eq!(payload.external_subscription_id, None);
    }

    #[test]
    fn parse_refund_created_explicit_refund_type_keeps_authority() {
        let mut event = dashboard_refund_event();
        event["object"]["metadata"]["refundType"] = serde_json::json!("topup");
        let payload = parse_refund_created_payload(&event).unwrap();
        assert_eq!(payload.refund_type.as_deref(), Some("topup"));
    }

    #[test]
    fn parse_checkout_completed_extracts_attempt_id() {
        let event: Value = serde_json::json!({
            "id": "evt_test",
            "object": {
                "metadata": {
                    "herald_client_app_id": "00000000-0000-0000-0000-000000000001",
                    "herald_entitlement_key": "test-key",
                    "attemptId": "11111111-1111-1111-1111-111111111111"
                },
                "product": { "id": "prod_123" }
            }
        });

        let payload = parse_checkout_completed_payload(&event).unwrap();
        assert_eq!(
            payload.attempt_id,
            Some(Uuid::parse_str("11111111-1111-1111-1111-111111111111").unwrap())
        );
    }

    #[test]
    fn parse_checkout_completed_no_attempt_id_returns_none() {
        let event: Value = serde_json::json!({
            "id": "evt_test",
            "object": {
                "metadata": {
                    "herald_client_app_id": "00000000-0000-0000-0000-000000000001",
                    "herald_entitlement_key": "test-key"
                },
                "product": { "id": "prod_123" }
            }
        });

        let payload = parse_checkout_completed_payload(&event).unwrap();
        assert!(payload.attempt_id.is_none());
    }

    #[test]
    fn parse_checkout_completed_nil_attempt_id_treated_as_absent() {
        let event: Value = serde_json::json!({
            "id": "evt_test",
            "object": {
                "metadata": {
                    "herald_client_app_id": "00000000-0000-0000-0000-000000000001",
                    "herald_entitlement_key": "test-key",
                    "attemptId": "00000000-0000-0000-0000-000000000000"
                },
                "product": { "id": "prod_123" }
            }
        });

        let payload = parse_checkout_completed_payload(&event).unwrap();
        assert!(payload.attempt_id.is_none());
    }

    // P0: resolve all field-name variants or return None; never guess.

    fn creem_ts(value: i64) -> DateTime<Utc> {
        DateTime::<Utc>::from_timestamp(value, 0).unwrap()
    }

    #[test]
    fn normalize_creem_period_camel_case_resolved() {
        let obj = serde_json::json!({
            "currentPeriodStart": "2023-11-14T22:13:20Z",
            "currentPeriodEnd": "2023-12-14T22:13:20Z",
        });
        let got = normalize_creem_period(&obj).expect("camelCase period must resolve");
        assert_eq!(got.0, creem_ts(1_700_000_000));
        assert_eq!(got.1, creem_ts(1_700_000_000 + 2_592_000));
    }

    #[test]
    fn normalize_creem_period_snake_case_resolved() {
        let obj = serde_json::json!({
            "current_period_start": "2023-11-14T22:13:20Z",
            "current_period_end": "2023-12-14T22:13:20Z",
        });
        let got = normalize_creem_period(&obj).expect("snake_case period must resolve");
        assert_eq!(got.0, creem_ts(1_700_000_000));
    }

    #[test]
    fn normalize_creem_period_date_variants_resolved() {
        let obj = serde_json::json!({
            "current_period_start_date": "2023-11-14T22:13:20Z",
            "current_period_end_date": "2023-12-14T22:13:20Z",
        });
        let got = normalize_creem_period(&obj).expect("date-variant period must resolve");
        assert_eq!(got.0, creem_ts(1_700_000_000));
    }

    #[test]
    fn normalize_creem_period_missing_is_none() {
        let obj = serde_json::json!({ "subscriptionId": "sub_1" });
        assert!(
            normalize_creem_period(&obj).is_none(),
            "absent Creem period must NOT be resolved (P0)"
        );
    }

    #[test]
    fn normalize_creem_period_partial_is_none() {
        // Only start present — cannot form a valid window.
        let obj = serde_json::json!({
            "currentPeriodStart": "2023-11-14T22:13:20Z",
        });
        assert!(
            normalize_creem_period(&obj).is_none(),
            "partial Creem period must NOT be resolved (P0)"
        );
    }

    #[test]
    fn normalize_creem_period_inverted_is_none() {
        let obj = serde_json::json!({
            "currentPeriodStart": "2023-12-14T22:13:20Z",
            "currentPeriodEnd": "2023-11-14T22:13:20Z",
        });
        assert!(normalize_creem_period(&obj).is_none());
    }
}

// Governance test: the webhook `#[instrument]`s must keep skipping `body`
// (provider PII) and `headers` (signature), or they leak into span fields.
#[cfg(test)]
mod instrument_skip_tests {
    const CREEM_SRC: &str = include_str!("webhook_handlers.rs");
    const STRIPE_SRC: &str = include_str!("stripe_webhook_handlers.rs");

    fn instrument_body_preceding(src: &str, fn_name: &str) -> String {
        let needle = format!("fn {fn_name}");
        let fn_pos = src
            .find(&needle)
            .unwrap_or_else(|| panic!("fn {fn_name} not found in source"));
        let attr_start = src[..fn_pos]
            .rfind("#[tracing::instrument(")
            .unwrap_or_else(|| panic!("no #[tracing::instrument( preceding fn {fn_name}"));
        let body_start = attr_start + "#[tracing::instrument(".len();
        // Find the attribute close: the first line at/after body_start whose
        // trimmed content is exactly `)]`. This handles indented closes (e.g.
        // inside an `impl` block) and ignores inline `))]` sequences such as
        // `#[validate(length(...))]` that appear on struct fields.
        let tail = &src[body_start..];
        let mut consumed = 0usize;
        for line in tail.lines() {
            let prev = consumed;
            consumed += line.len() + 1; // +1 for the line separator
            if line.trim() == ")]" {
                return tail[..prev].to_string();
            }
        }
        panic!("unterminated #[tracing::instrument( for fn {fn_name}")
    }

    #[test]
    fn instrument_skip_billing_creem_webhook_excludes_body_headers_secret() {
        let body = instrument_body_preceding(CREEM_SRC, "handle_creem_webhook");
        for required in ["body", "headers", "realm_id"] {
            assert!(
                body.contains(required),
                "handle_creem_webhook must skip `{required}`; body was:\n{body}"
            );
        }
        for banned in [
            "token", "password", "email", "secret", "payload", "raw_body",
        ] {
            assert!(
                !body.contains(&format!("{banned} ="))
                    && !body.contains(&format!("fields({banned}")),
                "handle_creem_webhook span must not record a `{banned}` field; body was:\n{body}"
            );
        }
    }

    #[test]
    fn instrument_skip_billing_stripe_webhook_excludes_body_headers_secret() {
        let body = instrument_body_preceding(STRIPE_SRC, "handle_stripe_webhook");
        for required in ["body", "headers", "realm_id"] {
            assert!(
                body.contains(required),
                "handle_stripe_webhook must skip `{required}`; body was:\n{body}"
            );
        }
        for banned in [
            "token", "password", "email", "secret", "payload", "raw_body",
        ] {
            assert!(
                !body.contains(&format!("{banned} ="))
                    && !body.contains(&format!("fields({banned}")),
                "handle_stripe_webhook span must not record a `{banned}` field; body was:\n{body}"
            );
        }
    }
}
