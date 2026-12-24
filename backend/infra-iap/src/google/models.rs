//! Hand-written minimal views over the Play Developer API responses.
//! `#[serde(default)]` everywhere: unknown/missing fields must not fail the
//! parse (Google evolves the API without notice).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize};

/// Google sends millis as a JSON number on some endpoints and a JSON string on
/// others; tolerate both. Absent fields deserialize as `None`.
fn flexible_millis<'de, D>(deserializer: D) -> Result<Option<i64>, D::Error>
where
    D: Deserializer<'de>,
{
    use serde::de::Error;
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum NumOrStr {
        Num(i64),
        Str(String),
    }
    match Option::<NumOrStr>::deserialize(deserializer)? {
        Some(NumOrStr::Num(n)) => Ok(Some(n)),
        Some(NumOrStr::Str(s)) => s
            .parse::<i64>()
            .map(Some)
            .map_err(|e| Error::custom(format!("invalid millis string: {e}"))),
        None => Ok(None),
    }
}

/// `purchases.subscriptionsv2.get` response.
#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct SubscriptionPurchaseV2 {
    pub subscription_state: Option<String>,
    /// `ACKNOWLEDGEMENT_STATE_ACKNOWLEDGED` etc.
    pub acknowledgement_state: Option<String>,
    pub line_items: Vec<SubscriptionLineItem>,
    /// Opaque token linking this purchase to the user (ownership checks).
    pub obfuscated_external_account_id: Option<String>,
    pub start_time: Option<DateTime<Utc>>,
    pub latest_update_time: Option<DateTime<Utc>>,
    /// Earlier-linked purchase token (migration / upgrade scenarios).
    pub linked_purchase_token: Option<String>,
    pub test_purchase: Option<TestPurchase>,
    pub grace_period_expire_time: Option<DateTime<Utc>>,
    pub region_code: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct SubscriptionLineItem {
    pub product_id: Option<String>,
    /// e.g. `SUBSCRIPTION`.
    pub purchase_type: Option<String>,
    pub state: Option<String>,
    pub acknowledgement_state: Option<String>,
    /// Expiry of the current entitlement window.
    pub expiry_time: Option<DateTime<Utc>>,
    pub auto_renewing_plan: Option<AutoRenewingPlan>,
    pub prepaid_plan: Option<PrepaidPlan>,
    pub offer_details: Option<OfferDetails>,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct AutoRenewingPlan {
    pub auto_renewal_enabled: bool,
    pub recurring_price: Option<Price>,
    pub price_change_details: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct PrepaidPlan {
    pub allow_extend_after_time: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct OfferDetails {
    pub offer_id: Option<String>,
    pub base_plan_id: Option<String>,
    pub offer_tags: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Price {
    pub price_micros: Option<String>,
    pub currency_code: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct TestPurchase {
    pub purchase_time: Option<DateTime<Utc>>,
}

/// `purchases.products.get` response (one-time / consumable products).
#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct ProductPurchase {
    /// 0 = yet to be consumed, 1 = consumed.
    pub consumption_state: Option<i64>,
    /// 0 = yet to be acknowledged, 1 = acknowledged.
    pub acknowledgement_state: Option<i64>,
    pub product_id: Option<String>,
    /// 0 = purchased, 1 = canceled.
    pub purchase_state: Option<i64>,
    /// Opaque account id set by the client (ownership check).
    pub obfuscated_external_account_id: Option<String>,
    pub obfuscated_external_profile_id: Option<String>,
    /// String-wrapped integer on the wire.
    #[serde(default, deserialize_with = "flexible_millis")]
    pub purchase_time_millis: Option<i64>,
    /// Deprecated but tolerated.
    pub developer_payload: Option<String>,
    pub order_id: Option<String>,
    pub region_code: Option<String>,
    pub quantity: Option<i64>,
}

/// `purchases.voidedpurchases.list` response (refund / chargeback polling).
#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct VoidedPurchasesList {
    pub voided_purchases: Vec<VoidedPurchase>,
    pub page_info: Option<PageInfo>,
    /// Legacy pagination token (some API versions).
    pub token_pagination: Option<TokenPagination>,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct VoidedPurchase {
    /// Purchase token identifying the original purchase.
    pub purchase_token: Option<String>,
    /// 0 = product, 1 = subscription.
    pub purchase_type: Option<i64>,
    /// String-wrapped integer on the wire.
    #[serde(default, deserialize_with = "flexible_millis")]
    pub voided_time_millis: Option<i64>,
    pub order_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct PageInfo {
    pub total_result_count: Option<i64>,
    pub result_count_per_page: Option<i64>,
    pub start_index: Option<i64>,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct TokenPagination {
    pub next_page_token: Option<String>,
    pub previous_page_token: Option<String>,
}
