use dashmap::DashMap;
use futures::future::join_all;
use moka::future::Cache;
use reqwest::{Client as ReqwestClient, Method};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tracing::debug;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("network error: {0}")]
    Reqwest(#[from] reqwest::Error),
    #[error("json error: {0}")]
    SerdeJson(#[from] serde_json::Error),
    #[error("unauthorized (401): {0}")]
    Unauthorized(String),
    #[error("forbidden (403): {0}")]
    Forbidden(String),
    #[error("not found (404): {0}")]
    NotFound(String),
    #[error("internal server error (500): {0}")]
    InternalServerError(String),
    #[error("api error ({status}): {message}")]
    ApiError { status: u16, message: String },
}

#[derive(Serialize, Deserialize, Debug, Clone, Hash, Eq, PartialEq)]
pub struct Rule {
    pub resource: String,
    pub action: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, Hash, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PermissionCheckRequest {
    /// Browser access token issued by `/api/auth/{realmId}/login`.
    ///
    /// Serialized as `accessToken` to match the `/api/ext/permission/check`
    /// request body contract (`api-ext::permission::PermissionCheckRequest`
    /// is `#[serde(rename_all = "camelCase")]` on `access_token`).
    pub access_token: String,
    /// Required by the backend: a missing/empty `rules` array is a 400
    /// `rules_required`, and at most 50 rules are accepted per request (400
    /// `rules_too_many`), so the field is non-optional here. (The backend body
    /// has no `clientId` field — the client identity travels in the
    /// `X-API-Key` header.)
    pub rules: Vec<Rule>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PermissionCheckResponse {
    pub allowed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_id: Option<String>,
    /// Why Herald refused to answer the check. Absent on an allow and on a
    /// plain rule denial: `allowed == false` without `error` means the user
    /// is authenticated but not permitted.
    ///
    /// Values: `token_not_found` / `invalid_token` (treat as 401),
    /// `cross_realm_access_forbidden` / `forbidden` (this key may not check
    /// the token, treat as 403), `internal_error` (Herald could not answer).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct UserSubscriptionItem {
    pub id: String,
    pub entitlement_key: String,
    pub payment_provider: String,
    pub status: SubscriptionStatus,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct UserSubscriptionPage {
    pub items: Vec<UserSubscriptionItem>,
    pub total: u64,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct SubscriptionDetail {
    pub id: String,
    pub status: SubscriptionStatus,
    pub entitlement_key: String,
    pub payment_provider: String,
    /// Provider price id bound to this subscription.
    /// `None` for price-less providers (Creem) or when the subscription has no
    /// bound price yet.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external_price_id: Option<String>,
    pub current_period_start: Option<String>,
    pub current_period_end: Option<String>,
    pub cancel_at: Option<String>,
    pub cancel_at_period_end: Option<bool>,
    pub created_at: String,
    pub updated_at: String,
}

/// Points balance response
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PointsBalanceResponse {
    pub user_id: String,
    pub balance: i64,
    /// Balance per credit pool; `balance` is their total.
    #[serde(default)]
    pub topup_balance: i64,
    #[serde(default)]
    pub subscription_balance: i64,
    #[serde(default)]
    pub granted_balance: i64,
    #[serde(default)]
    pub registration_balance: i64,
    #[serde(default)]
    pub free_periodic_balance: i64,
    #[serde(default)]
    pub total_paid_granted: i64,
    pub total_recharged: i64,
    pub total_consumed: i64,
    pub unit: String,
    #[serde(default)]
    pub currency: String,
    pub updated_at: String,
    /// Earliest upcoming pool expiry (RFC3339) within this balance's scope;
    /// `None` when no pool balance expires.
    #[serde(default)]
    pub expires_at: Option<String>,
}

/// Points consume request
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ConsumePointsRequest {
    pub user_id: String,
    pub client_app_id: String,
    pub amount: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
}

/// Per-bucket transaction inside a multi-bucket consume response.
///
/// Single-pool consume → `transactions` has length 1 (structure unified with
/// the multi-bucket case). `amount` is the deduction magnitude (positive).
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct BucketTransaction {
    pub transaction_id: String,
    pub bucket_id: String,
    pub wallet_id: String,
    pub user_id: String,
    pub amount: i64,
    pub balance_after: i64,
}

/// Ledger-level allocation detail for a consume.
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct AllocationDetail {
    pub bucket_id: String,
    pub wallet_id: String,
    pub ledger_id: String,
    pub credit_type: CreditType,
    pub allocated_amount: i64,
}

/// Points consume response (per-bucket multi-transaction shape — breaking
/// change from the old single-transaction response).
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ConsumePointsResponse {
    pub user_id: String,
    pub amount: i64,
    pub correlation_id: String,
    pub transactions: Vec<BucketTransaction>,
    pub allocations: Vec<AllocationDetail>,
}

/// Points grant request (admin/SDK)
///
/// `bucket_id` is REQUIRED: every grant must target an
/// explicit Credit Bucket.
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct GrantPointsRequest {
    pub user_id: String,
    pub bucket_id: String,
    pub amount: i64,
    /// Audit reason. Must be non-empty and at most 500 characters (the
    /// backend rejects longer values with a 400).
    pub reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub validity_days: Option<i64>,
}

/// Points grant response (admin/SDK)
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct GrantPointsResponse {
    pub transaction_id: String,
    pub user_id: String,
    pub bucket_id: String,
    pub amount: i64,
    pub granted_balance: i64,
    pub balance: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<String>,
}

/// Points transaction detail (single-transaction query response)
///
/// Mirrors the api-ext `ExtTransactionResponse` shape. The backend serializes
/// absent optional fields as `null` (no omit), so no `skip_serializing_if`
/// here either — the struct round-trips the exact wire form.
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct TransactionDetail {
    pub transaction_id: String,
    pub wallet_id: String,
    pub user_id: String,
    pub transaction_type: PointsTransactionType,
    pub amount: i64,
    pub balance_after: i64,
    pub description: Option<String>,
    pub client_app_id: Option<String>,
    pub subscription_id: Option<String>,
    pub external_ref_id: Option<String>,
    pub created_at: String,
}

/// Per-credit-type balances (`balancesByType`).
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct BalancesByType {
    #[serde(default)]
    pub topup: i64,
    #[serde(default)]
    pub subscription: i64,
    #[serde(default)]
    pub registration: i64,
    #[serde(default)]
    pub free_periodic: i64,
    #[serde(default)]
    pub granted: i64,
}

/// Quota window read view (`QuotaWindowView`), mirrors the api-points
/// `QuotaWindowViewResponse`.
///
/// One row per distinct window `key` for a (user, bucket). `key` is the stable
/// display identity derived from the window length (e.g. `5h`/`week`/`month`),
/// NOT a row ordinal. `isTightest` flags the minimum-remaining window (the
/// spendable-from-quota constraint); `exhausted` flags `remaining == 0`.
/// `resetsAt` is an ISO8601 string (matches the SDK's string-date convention).
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct QuotaWindowView {
    /// Stable display key (config-derived, not row ordinal).
    pub key: String,
    pub limit: i64,
    pub used: i64,
    pub remaining: i64,
    /// Sliding window length in seconds (month ≈ 30d).
    pub window_seconds: i64,
    /// Approximate next reset point of the window (ISO8601). `None` when no
    /// consume has occurred in the window yet.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<String>,
    /// True if this window is the minimum-remaining (tightest) constraint.
    pub is_tightest: bool,
    /// True if `remaining == 0`.
    pub exhausted: bool,
}

/// Wallet balances grouped by Credit Bucket (`WalletByBucket`).
///
/// Mirrors the api-points `WalletByBucketResponse` shape. For the admin
/// (`billing/points/wallets`) view, `user_id` is populated and rows group per
/// `(user, bucket)`; for the `users/me/points/wallets` view, `user_id` is the
/// calling user.
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct WalletByBucket {
    pub bucket_id: Option<String>,
    pub name: Option<String>,
    pub enabled: Option<bool>,
    pub user_id: String,
    pub balances_by_type: BalancesByType,
    /// Currently spendable total for this bucket = window-available
    /// (`spendable_from_quota`) + pool balance (`spendable_from_pool`).
    pub bucket_total: i64,
    /// Per-window quota view for this (user, bucket) (points-grant-redesign
    /// §4.2.2). `None` for a pool-only bucket (no active subscription /
    /// free-periodic quota entitlement).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quota_windows: Option<Vec<QuotaWindowView>>,
    /// Window-quota available amount = minimum `remaining` across
    /// `quota_windows` (the tightest constraint). `None` for pool-only buckets.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spendable_from_quota: Option<i64>,
    /// Pool-side balance sum (topup + registration + granted credit types)
    /// for this bucket. `None` for window-only buckets with no pool balance.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spendable_from_pool: Option<i64>,
}

// Realm types

/// Request body for creating a realm
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct CreateRealmSdkRequest {
    pub name: String,
    pub description: Option<String>,
    pub admin_user: AdminUserSdkInput,
}

/// Admin user input for realm creation
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct AdminUserSdkInput {
    pub email: String,
    pub password: String,
}

/// Admin user output in realm detail
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct AdminUserSdkOutput {
    pub id: String,
    pub email: String,
    pub role: String,
}

/// Realm detail (create/get response)
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct RealmInfo {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub admin_user: Option<AdminUserSdkOutput>,
    pub created_at: String,
    pub updated_at: String,
}

/// Realm list item
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct RealmItem {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

// Wire enums: serde snake_case names must match the Herald API (api.json).

/// User account status (`wait_verified` | `normal` | `forbidden` | `deleted`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UserStatus {
    WaitVerified,
    Normal,
    Forbidden,
    Deleted,
}

/// Subscription lifecycle status (Creem-aligned states).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SubscriptionStatus {
    Active,
    Canceled,
    Expired,
    Incomplete,
    Paused,
    Trialing,
    PastDue,
    ScheduledCancel,
    Dispute,
    Pending,
}

/// Entitlement mapping billing type.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BillingType {
    Recurring,
    OneTime,
    NonRenewing,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PointsTransactionType {
    Recharge,
    Consume,
    SubscriptionGrant,
    SubscriptionRenewal,
    SubscriptionUpgrade,
    SubscriptionDowngrade,
    RegistrationGrant,
    FreePeriodicGrant,
    RefundRevoke,
    ExpireRevoke,
    CancelRevoke,
    Expiration,
    Refund,
    Grant,
}

/// Points credit type.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CreditType {
    TopupCredit,
    SubscriptionCredit,
    RegistrationCredit,
    FreePeriodicCredit,
    GrantedCredit,
}

// User types

/// Request body for creating a user
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct CreateUserSdkRequest {
    pub email: String,
    pub password: String,
    pub nickname: Option<String>,
}

/// User info (create/get/list response)
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct UserInfo {
    pub id: String,
    pub email: String,
    pub nickname: Option<String>,
    pub status: UserStatus,
    pub created_at: String,
}

// Client App types

/// Request body for creating a client app
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct CreateClientAppSdkRequest {
    pub name: String,
    pub description: Option<String>,
    pub redirect_uris: Vec<String>,
}

/// Client app detail (create/get response)
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ClientAppInfo {
    pub id: String,
    pub client_id: String,
    pub client_secret: Option<String>,
    pub name: String,
    pub description: Option<String>,
    pub redirect_uris: Vec<String>,
    pub enabled: bool,
    pub created_at: String,
}

/// Client app list item
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ClientAppItem {
    pub id: String,
    pub client_id: String,
    pub name: String,
    pub enabled: bool,
    pub created_at: String,
}

/// Request body for creating an organization
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct CreateOrgSdkRequest {
    /// App-side identifier (workspace id etc.); unique per Client App.
    /// Replaying an existing externalId returns it with `created = false`.
    pub external_id: String,
    pub name: Option<String>,
    pub owner_id: String,
}

/// Organization detail (create response)
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct OrgInfo {
    pub id: String,
    pub external_id: String,
    pub name: Option<String>,
    pub owner_id: String,
    pub realm_id: String,
    pub client_id: String,
    pub created_at: String,
    pub created: bool,
}

/// Tier reference (id + name) of an organization role
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct OrgRoleRef {
    pub id: String,
    pub name: String,
}

/// Request body for the member upsert (add or change tier)
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct UpsertOrgMemberSdkRequest {
    pub user_id: String,
    /// Tier name within (realm, the organization's client_id): built-ins
    /// `org-owner` / `org-admin` / `org-member` or an app-defined tier.
    pub role: String,
    /// When set, the change passes that user's in-org management and
    /// self-hold authority instead of the application's full rights.
    pub actor_user_id: Option<String>,
}

/// Membership view (upsert response)
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct OrgMemberInfo {
    pub org_id: String,
    pub user_id: String,
    pub role: OrgRoleRef,
    pub is_owner: bool,
    pub created_at: String,
    pub updated_at: String,
}

/// One rule of an organization permission check
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct OrgCheckRule {
    pub resource: String,
    pub action: String,
}

/// Request body for the organization permission check
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct OrgPermissionCheckSdkRequest {
    pub user_id: String,
    /// Every rule must hit for `allowed = true`.
    pub rules: Vec<OrgCheckRule>,
}

/// Organization permission check result (denials are structured 200 bodies)
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct OrgPermissionCheckResult {
    /// false = the user is not a member (distinct from a denied member)
    pub member: bool,
    pub allowed: bool,
    pub role: Option<OrgRoleRef>,
}

/// Member row of an organization member list
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct OrgMemberListItem {
    pub user_id: String,
    pub email: String,
    pub nickname: Option<String>,
    pub role: OrgRoleRef,
    pub is_owner: bool,
    pub joined_at: String,
}

/// Paginated organization member list
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct OrgMemberPage {
    pub items: Vec<OrgMemberListItem>,
    pub page: u64,
    pub page_size: u64,
    pub total: i64,
}

/// Single-member tier query result
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct OrgMemberLookup {
    pub member: bool,
    pub user_id: String,
    pub role: Option<OrgRoleRef>,
    pub is_owner: Option<bool>,
    pub joined_at: Option<String>,
}

/// Row of a user's organization list
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct UserOrgListItem {
    pub org_id: String,
    pub external_id: String,
    pub name: Option<String>,
    pub role: OrgRoleRef,
    pub is_owner: bool,
    pub joined_at: String,
}

/// Paginated user-organization list
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct UserOrgPage {
    pub items: Vec<UserOrgListItem>,
    pub page: u64,
    pub page_size: u64,
    pub total: i64,
}

// Wrapper types for list API responses (single-pass deserialization)
#[derive(Debug, Deserialize)]
struct RealmListResponse {
    #[serde(rename = "realms")]
    items: Vec<RealmItem>,
}

/// One page of the paginated user list (`list_users_page`).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserPage {
    pub items: Vec<UserInfo>,
    /// 1-based page number echo.
    pub page: u64,
    pub page_size: u64,
    /// Total matching users across all pages.
    pub total: i64,
}

/// Attribute value type as declared by the realm (`valueType` on the wire).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UserAttributeValueType {
    String,
    Integer,
    Decimal,
}

/// One declared attribute of the realm with the target user's values.
/// Mirrors the wire `UserAttributeEntry` 1:1; validator fields the backend
/// always emits as null are Option
/// (never skipped).
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct UserAttributeEntry {
    pub name: String,
    pub display_name: String,
    pub value_type: UserAttributeValueType,
    /// Required means writes must not leave this attribute empty
    /// (DEC-user-attributes-007); the server rejects clearing it.
    pub required: bool,
    /// Length cap; `None` = unconstrained (wire null).
    pub max_length: Option<u32>,
    /// Enum constraint; `None` = unconstrained (wire null).
    pub enum_options: Option<Vec<String>>,
    /// Regex constraint; `None` = unconstrained (wire null).
    pub regex: Option<String>,
    pub multi_value: bool,
    pub self_editable: bool,
    /// Metadata only. This is a permission-granted surface: every declared
    /// attribute is returned regardless of the flag (DEC-user-attributes-006).
    pub third_party_visible: bool,
    /// The user's current values; empty = unset.
    pub values: Vec<String>,
}

/// Response of `get_user_attributes` / `set_user_attributes` — the wire
/// `UserAttributesResponse`. JSON has no type names, so the SDK-side name
/// `UserAttributes` maps the wire object 1:1.
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct UserAttributes {
    /// Every active declaration of the realm, in creation order.
    pub attributes: Vec<UserAttributeEntry>,
}

/// Value for one key of the merge write (wire union `string | [string] |
/// null`). Untagged: `Single` ↔ string, `Multiple` ↔ array (multi-valued
/// attributes; an empty array also clears), `Clear` ↔ null (removes values).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(untagged)]
pub enum UserAttributeValue {
    Single(String),
    Multiple(Vec<String>),
    Clear,
}

/// Merge-write request (wire `SetUserAttributesRequest`): each provided key
/// replaces that attribute's values, omitted keys stay untouched, and the
/// call is all-or-nothing on the server. `BTreeMap` keeps serialized key
/// order deterministic (stable wire bytes for logging and tests).
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct SetUserAttributesRequest {
    pub attributes: std::collections::BTreeMap<String, UserAttributeValue>,
}

#[derive(Debug, Deserialize)]
struct ClientAppListResponse {
    #[serde(rename = "clientApps")]
    items: Vec<ClientAppItem>,
}

type TokenIndex = Arc<DashMap<String, Vec<PermissionCheckRequest>>>;

async fn handle_response<T>(response: reqwest::Response) -> Result<T, Error>
where
    T: for<'de> serde::Deserialize<'de>,
{
    let status = response.status();
    let text = response.text().await.map_err(Error::Reqwest)?;

    match status.as_u16() {
        401 => Err(Error::Unauthorized(text)),
        403 => Err(Error::Forbidden(text)),
        404 => Err(Error::NotFound(text)),
        500 => Err(Error::InternalServerError(text)),
        200..299 => serde_json::from_str(&text).map_err(Error::SerdeJson),
        code => Err(Error::ApiError {
            status: code,
            message: text,
        }),
    }
}

const TOKEN_EXPIRY_THRESHOLD: Duration = Duration::from_secs(300);
const MAX_PERMISSION_CACHE_ENTRIES: u64 = 10_000;
const MAX_TOKEN_CACHE_ENTRIES: u64 = 10_000;

/// Percent-encode a single URL path segment (RFC 3986 unreserved characters
/// pass through unchanged; `/`, `?`, `#`, `%`, spaces, and non-ASCII bytes are
/// percent-encoded) so caller-supplied IDs cannot alter the request path.
fn encode_path_segment(value: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut encoded = String::with_capacity(value.len());
    for &byte in value.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(byte as char);
        } else {
            encoded.push('%');
            encoded.push(HEX[(byte >> 4) as usize] as char);
            encoded.push(HEX[(byte & 0x0F) as usize] as char);
        }
    }
    encoded
}

#[derive(Clone)]
pub struct Client {
    http_client: ReqwestClient,
    base_url: String,
    cache: Cache<PermissionCheckRequest, PermissionCheckResponse>,
    token_index: TokenIndex,
    api_key: String,
    token_cache: Cache<String, Instant>,
}

/// Anchored match of a full dotted-quad IPv4 literal in 127.0.0.0/8,
/// mirroring the Node SDK's `/^127\.\d+\.\d+\.\d+$/` guard. An unanchored
/// `starts_with("127.")` would classify look-alike DNS names such as
/// `127.evil.com` as loopback and let the API key travel over plaintext
/// http to a non-loopback host.
fn is_127_loopback_literal(host: &str) -> bool {
    let octets: Vec<&str> = host.split('.').collect();
    octets.len() == 4
        && octets[0] == "127"
        && octets[1..].iter().all(|octet| octet.parse::<u8>().is_ok())
}

impl Client {
    pub fn new(base_url: String, api_key: String, cache_duration: Option<Duration>) -> Self {
        // The API key is a bearer credential attached to every
        // request — a non-https base_url would send it in cleartext. Explicit
        // escape hatches mirror the Node SDK: loopback hosts (local mock
        // servers / dev gateways) and RFC 2606 reserved `.test` hostnames
        // (guaranteed non-routable). Anything else fails at construction
        // time — a configuration programming error — rather than leaking the
        // key on every request.
        let authority = base_url
            .strip_prefix("https://")
            .or_else(|| base_url.strip_prefix("http://"))
            .and_then(|rest| rest.split(['/', '?', '#']).next())
            // Strip any userinfo/credentials component before the host.
            .and_then(|rest| rest.rsplit('@').next())
            .unwrap_or_default()
            .to_ascii_lowercase();
        // Extract the host from the authority. Bracketed IPv6 literals must
        // be taken whole — their address contains ':' and the port separator
        // is the ':' *after* the closing ']' — keeping the `[::1]` form the
        // Node SDK's `new URL().hostname` yields, so the two SDKs' escape
        // hatches accept the same URLs. Unbracketed hosts split host:port at
        // the first ':'.
        let host = if authority.starts_with('[') {
            match authority.find(']') {
                Some(end) => authority[..=end].to_string(),
                None => authority,
            }
        } else {
            authority.split(':').next().unwrap_or_default().to_string()
        };
        let https = base_url.starts_with("https://");
        let is_loopback = host == "localhost"
            || is_127_loopback_literal(&host)
            || host == "::1"
            || host == "[::1]";
        let is_reserved_test_tld = host.ends_with(".test");
        if !https && !is_loopback && !is_reserved_test_tld {
            panic!(
                "base_url must use https (got '{base_url}'); http is allowed only for loopback and RFC 2606 .test hosts"
            );
        }

        let duration = cache_duration.unwrap_or_else(|| Duration::from_secs(300));
        let token_index: TokenIndex = Arc::new(DashMap::new());

        let index_for_eviction = Arc::clone(&token_index);
        let cache = Cache::builder()
            .max_capacity(MAX_PERMISSION_CACHE_ENTRIES)
            .time_to_live(duration)
            .eviction_listener(move |key: Arc<PermissionCheckRequest>, _value, _cause| {
                let index = Arc::clone(&index_for_eviction);
                let mut is_empty = false;
                if let Some(mut keys) = index.get_mut(&key.access_token) {
                    keys.retain(|k| k != key.as_ref());
                    is_empty = keys.is_empty();
                }
                if is_empty {
                    index.remove_if(&key.access_token, |_, keys| keys.is_empty());
                }
            })
            .build();

        let token_cache = Cache::builder()
            .max_capacity(MAX_TOKEN_CACHE_ENTRIES)
            .time_to_live(duration.max(TOKEN_EXPIRY_THRESHOLD))
            .build();

        Self {
            http_client: Self::build_http_client(None),
            base_url,
            cache,
            token_index,
            api_key,
            token_cache,
        }
    }

    /// Single construction point for the underlying HTTP client so the
    /// default and timeout-configured variants cannot drift apart.
    ///
    /// Redirects are disabled — reqwest follows up to 10 hops by
    /// default and does NOT strip custom headers like `X-API-Key` on
    /// redirect, so auto-following would replay the bearer credential to the
    /// redirect target. A 3xx from the API host therefore surfaces as an
    /// opaque non-2xx response instead of an authorized follow.
    fn build_http_client(timeout: Option<Duration>) -> ReqwestClient {
        let mut builder = ReqwestClient::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none());
        if let Some(timeout) = timeout {
            builder = builder.timeout(timeout);
        }
        builder.build().expect("Failed to create SDK HTTP client")
    }

    fn build_request(&self, method: Method, url: &str) -> reqwest::RequestBuilder {
        self.http_client
            .request(method, url)
            .header("X-API-Key", &self.api_key)
    }

    /// Set a per-request HTTP timeout (total request time). Without this the
    /// underlying client waits indefinitely, matching the historical default;
    /// a timed-out request surfaces as `Error::Reqwest` whose inner error
    /// reports `is_timeout() == true`.
    pub fn with_http_timeout(mut self, timeout: Duration) -> Self {
        self.http_client = Self::build_http_client(Some(timeout));
        self
    }

    /// Checks if a user has a specific permission
    ///
    /// # Arguments
    ///
    /// * `req` - Permission check request containing user, resource, and action
    ///
    /// # Returns
    ///
    /// Returns `Ok(PermissionCheckResponse)` if the check was performed successfully
    ///
    /// # Errors
    ///
    /// Returns `Err(Error::Reqwest)` if the HTTP request fails or times out
    /// (check `error.is_timeout()` on the inner reqwest error; a timeout only
    /// occurs when one was configured via [`Client::with_http_timeout`])
    /// Returns `Err(Error::Unauthorized)` if the client credentials are invalid
    /// Returns `Err(Error::ApiError)` if the API returns an error response
    pub async fn check_permission(
        &self,
        req: PermissionCheckRequest,
    ) -> Result<PermissionCheckResponse, Error> {
        // Check if token is expired
        if self.is_token_expired(&req.access_token).await {
            self.invalidate_cache(&req.access_token).await;
        }

        if let Some(resp) = self.cache.get(&req).await {
            return Ok(resp);
        }

        let url = format!("{}/api/ext/permission/check", self.base_url);
        let response = self
            .build_request(Method::POST, &url)
            .json(&req)
            .send()
            .await?;

        let resp: PermissionCheckResponse = handle_response(response).await?;

        // Update token cache timestamp
        self.token_cache
            .insert(req.access_token.clone(), Instant::now())
            .await;

        self.token_index
            .entry(req.access_token.clone())
            .or_default()
            .push(req.clone());
        self.cache.insert(req, resp.clone()).await;

        Ok(resp)
    }

    async fn is_token_expired(&self, token: &str) -> bool {
        if let Some(timestamp) = self.token_cache.get(token).await {
            return timestamp.elapsed() > TOKEN_EXPIRY_THRESHOLD; // 5分钟阈值
        }
        false
    }

    pub async fn invalidate_cache(&self, token: &str) {
        self.token_cache.invalidate(token).await;
        // ATOMIC: Remove and get keys in one operation
        if let Some((_, keys)) = self.token_index.remove(token) {
            // Batch invalidate all cache entries for this token
            let invalidation_futures: Vec<_> = keys
                .iter()
                .map(|key| async {
                    self.cache.invalidate(key).await;
                })
                .collect();

            // Wait for all invalidations to complete
            join_all(invalidation_futures).await;
        }
    }

    /// List one user's subscriptions as a realm billing administrator (1-based).
    pub async fn list_user_subscriptions(
        &self,
        realm_id: &str,
        user_id: &str,
        page: u64,
        page_size: u64,
    ) -> Result<UserSubscriptionPage, Error> {
        let url = format!(
            "{}/api/ext/bill/{}/users/{}/subscriptions?page={page}&pageSize={page_size}",
            self.base_url,
            encode_path_segment(realm_id),
            encode_path_segment(user_id)
        );
        handle_response(self.build_request(Method::GET, &url).send().await?).await
    }

    /// Get details by local subscription ID as a realm billing administrator.
    pub async fn get_subscription(
        &self,
        realm_id: &str,
        subscription_id: &str,
    ) -> Result<SubscriptionDetail, Error> {
        let url = format!(
            "{}/api/ext/bill/{}/subscriptions/{}",
            self.base_url,
            encode_path_segment(realm_id),
            encode_path_segment(subscription_id)
        );

        let response = self.build_request(Method::GET, &url).send().await?;

        let status = response.status();
        let resp = handle_response(response).await;
        debug!(status = %status, "API Response for get_subscription: {:?}", resp);
        resp
    }

    /// Get user points balance
    ///
    /// # Arguments
    ///
    /// * `realm_id` - The realm ID
    /// * `user_id` - The user ID
    ///
    /// # Returns
    ///
    /// Returns `Ok(PointsBalanceResponse)` if the request succeeds
    ///
    /// # Errors
    ///
    /// Returns `Err(Error::Unauthorized)` if the API key is invalid
    /// Returns `Err(Error::Forbidden)` if cross-realm access is attempted
    /// Returns `Err(Error::NotFound)` if the account is not found
    pub async fn get_balance(
        &self,
        realm_id: &str,
        user_id: &str,
    ) -> Result<PointsBalanceResponse, Error> {
        let url = format!(
            "{}/api/ext/points/{}/balance",
            self.base_url,
            encode_path_segment(realm_id)
        );

        let response = self
            .http_client
            .request(Method::GET, &url)
            .header("X-API-Key", &self.api_key)
            .query(&[("userId", user_id)])
            .send()
            .await?;

        let status = response.status();
        let resp = handle_response(response).await;
        debug!(status = %status, "API Response for get_balance: {:?}", resp);
        resp
    }

    /// Consume points from user account
    ///
    /// # Arguments
    ///
    /// * `realm_id` - The realm ID
    /// * `user_id` - The user ID
    /// * `client_app_id` - The client app consuming points, by its UUID `id`
    ///   (the `id` of `ClientAppInfo` / `ClientAppItem`), not its `client_id`
    /// * `amount` - The amount of points to consume
    /// * `description` - Optional description of the consumption
    /// * `idempotency_key` - Optional idempotency key to prevent duplicate charges
    ///
    /// # Returns
    ///
    /// Returns `Ok(ConsumePointsResponse)` if the request succeeds
    ///
    /// # Errors
    ///
    /// Returns `Err(Error::Unauthorized)` if the API key is invalid
    /// Returns `Err(Error::Forbidden)` if cross-realm access is attempted
    /// Returns `Err(Error::NotFound)` if the account is not found
    /// Returns `Err(Error::ApiError)` for other API errors (e.g., insufficient points)
    pub async fn consume_points(
        &self,
        realm_id: &str,
        user_id: &str,
        client_app_id: &str,
        amount: i64,
        description: Option<String>,
        idempotency_key: Option<String>,
    ) -> Result<ConsumePointsResponse, Error> {
        let url = format!(
            "{}/api/ext/points/{}/consume",
            self.base_url,
            encode_path_segment(realm_id)
        );

        let request = ConsumePointsRequest {
            user_id: user_id.to_string(),
            client_app_id: client_app_id.to_string(),
            amount,
            description,
            idempotency_key,
        };

        let response = self
            .build_request(Method::POST, &url)
            .json(&request)
            .send()
            .await?;

        let status = response.status();
        let resp = handle_response(response).await;
        debug!(status = %status, "API Response for consume_points: {:?}", resp);
        resp
    }

    /// Grant points to a user
    ///
    /// # Arguments
    ///
    /// * `realm_id` - The realm ID
    /// * `user_id` - The user ID to grant points to
    /// * `bucket_id` - The target Credit Bucket (REQUIRED)
    /// * `amount` - The amount of points to grant (must be > 0)
    /// * `reason` - The reason for granting points (must be non-empty)
    /// * `validity_days` - Optional validity period in days (None = permanent)
    ///
    /// # Returns
    ///
    /// Returns `Ok(GrantPointsResponse)` on success
    ///
    /// # Errors
    ///
    /// Returns `Err(Error::Unauthorized)` if the API key is invalid
    /// Returns `Err(Error::Forbidden)` if cross-realm access or insufficient permissions
    /// Returns `Err(Error::NotFound)` if the user is not found
    /// Returns `Err(Error::ApiError)` for other API errors (e.g., missing/invalid bucketId)
    pub async fn grant_points(
        &self,
        realm_id: &str,
        user_id: &str,
        bucket_id: &str,
        amount: i64,
        reason: &str,
        validity_days: Option<i64>,
    ) -> Result<GrantPointsResponse, Error> {
        let url = format!(
            "{}/api/ext/points/{}/grant",
            self.base_url,
            encode_path_segment(realm_id)
        );

        let request = GrantPointsRequest {
            user_id: user_id.to_string(),
            bucket_id: bucket_id.to_string(),
            amount,
            reason: reason.to_string(),
            validity_days,
        };

        let response = self
            .build_request(Method::POST, &url)
            .json(&request)
            .send()
            .await?;

        let status = response.status();
        let resp = handle_response(response).await;
        debug!(status = %status, "API Response for grant_points: {:?}", resp);
        resp
    }

    /// Get a single points transaction by ID
    ///
    /// # Arguments
    ///
    /// * `realm_id` - The realm ID
    /// * `transaction_id` - The transaction ID (UUID)
    ///
    /// # Returns
    ///
    /// Returns `Ok(TransactionDetail)` if the request succeeds
    ///
    /// # Errors
    ///
    /// Returns `Err(Error::Unauthorized)` if the API key is invalid
    /// Returns `Err(Error::Forbidden)` if cross-realm access is attempted
    /// Returns `Err(Error::NotFound)` if the transaction is not found
    /// Returns `Err(Error::ApiError)` if the transaction ID is not a valid UUID (400)
    pub async fn get_transaction(
        &self,
        realm_id: &str,
        transaction_id: &str,
    ) -> Result<TransactionDetail, Error> {
        let url = format!(
            "{}/api/ext/points/{}/transactions/{}",
            self.base_url,
            encode_path_segment(realm_id),
            encode_path_segment(transaction_id)
        );

        let response = self.build_request(Method::GET, &url).send().await?;

        let status = response.status();
        let resp = handle_response(response).await;
        debug!(status = %status, "API Response for get_transaction: {:?}", resp);
        resp
    }

    // Realm methods

    /// Create a new realm
    pub async fn create_realm(&self, request: CreateRealmSdkRequest) -> Result<RealmInfo, Error> {
        let url = format!("{}/api/ext/realms", self.base_url);
        let response = self
            .build_request(Method::POST, &url)
            .json(&request)
            .send()
            .await?;

        let status = response.status();
        let resp = handle_response(response).await;
        debug!(status = %status, "API Response for create_realm: {:?}", resp);
        resp
    }

    /// List all realms visible to the caller
    pub async fn list_realms(&self) -> Result<Vec<RealmItem>, Error> {
        let url = format!("{}/api/ext/realms", self.base_url);
        let response = self.build_request(Method::GET, &url).send().await?;

        let status = response.status();
        let resp: Result<RealmListResponse, Error> = handle_response(response).await;
        debug!(status = %status, "API Response for list_realms: {:?}", resp);
        Ok(resp?.items)
    }

    /// Get a single realm by ID
    pub async fn get_realm(&self, realm_id: &str) -> Result<RealmInfo, Error> {
        let url = format!(
            "{}/api/ext/realms/{}",
            self.base_url,
            encode_path_segment(realm_id)
        );
        let response = self.build_request(Method::GET, &url).send().await?;

        let status = response.status();
        let resp = handle_response(response).await;
        debug!(status = %status, "API Response for get_realm: {:?}", resp);
        resp
    }

    // User methods

    /// Create a new user in a realm
    pub async fn create_user(
        &self,
        realm_id: &str,
        request: CreateUserSdkRequest,
    ) -> Result<UserInfo, Error> {
        let url = format!(
            "{}/api/ext/realms/{}/users",
            self.base_url,
            encode_path_segment(realm_id)
        );
        let response = self
            .build_request(Method::POST, &url)
            .json(&request)
            .send()
            .await?;

        let status = response.status();
        let resp = handle_response(response).await;
        debug!(status = %status, "API Response for create_user: {:?}", resp);
        resp
    }

    /// List users in a realm, first page with the server defaults
    /// (page = 1, pageSize = 20).
    pub async fn list_users(&self, realm_id: &str) -> Result<Vec<UserInfo>, Error> {
        Ok(self.list_users_page(realm_id, None, None).await?.items)
    }

    /// List users in a realm with pagination.
    ///
    /// `page` is 1-based and defaults to 1 when `None`; `page_size` defaults
    /// to 20 and is clamped to 100 by the server.
    pub async fn list_users_page(
        &self,
        realm_id: &str,
        page: Option<u64>,
        page_size: Option<u64>,
    ) -> Result<UserPage, Error> {
        let url = format!(
            "{}/api/ext/realms/{}/users",
            self.base_url,
            encode_path_segment(realm_id)
        );
        let mut query: Vec<(&str, u64)> = Vec::new();
        if let Some(page) = page {
            query.push(("page", page));
        }
        if let Some(page_size) = page_size {
            query.push(("pageSize", page_size));
        }
        let mut request = self.build_request(Method::GET, &url);
        if !query.is_empty() {
            request = request.query(&query);
        }
        let response = request.send().await?;

        let status = response.status();
        let resp: Result<UserPage, Error> = handle_response(response).await;
        debug!(status = %status, "API Response for list_users: {:?}", resp);
        resp
    }

    /// Get a single user by ID within a realm
    pub async fn get_user(&self, realm_id: &str, user_id: &str) -> Result<UserInfo, Error> {
        let url = format!(
            "{}/api/ext/realms/{}/users/{}",
            self.base_url,
            encode_path_segment(realm_id),
            encode_path_segment(user_id)
        );
        let response = self.build_request(Method::GET, &url).send().await?;

        let status = response.status();
        let resp = handle_response(response).await;
        debug!(status = %status, "API Response for get_user: {:?}", resp);
        resp
    }

    /// Read every declared attribute of the realm together with the user's
    /// values. Permission surface: API Key + `users.view`. All declared
    /// attributes are returned regardless of `thirdPartyVisible`
    /// (DEC-user-attributes-006: permission-granted surface).
    pub async fn get_user_attributes(
        &self,
        realm_id: &str,
        user_id: &str,
    ) -> Result<UserAttributes, Error> {
        let url = format!(
            "{}/api/ext/realms/{}/users/{}/attributes",
            self.base_url,
            encode_path_segment(realm_id),
            encode_path_segment(user_id)
        );
        let response = self.build_request(Method::GET, &url).send().await?;

        let status = response.status();
        let resp = handle_response(response).await;
        debug!(status = %status, "API Response for get_user_attributes: {:?}", resp);
        resp
    }

    /// Merge-write attribute values: each provided key replaces that
    /// attribute's values (`UserAttributeValue::Clear` or an empty array
    /// removes), omitted keys stay untouched, and the whole call is
    /// all-or-nothing on the server. Permission surface: API Key +
    /// `users.manage`. Writing an undeclared attribute or an invalid value
    /// fails with a 400 whose message names the attribute (US-UA-003
    /// scenario 3) — see the error passthrough contract in the README; the
    /// SDK performs no client-side allow-list or validation, the server is
    /// the single gate.
    pub async fn set_user_attributes(
        &self,
        realm_id: &str,
        user_id: &str,
        request: SetUserAttributesRequest,
    ) -> Result<UserAttributes, Error> {
        let url = format!(
            "{}/api/ext/realms/{}/users/{}/attributes",
            self.base_url,
            encode_path_segment(realm_id),
            encode_path_segment(user_id)
        );
        let response = self
            .build_request(Method::PUT, &url)
            .json(&request)
            .send()
            .await?;

        let status = response.status();
        let resp = handle_response(response).await;
        debug!(status = %status, "API Response for set_user_attributes: {:?}", resp);
        resp
    }

    // Client App methods

    /// Create a new client app in a realm
    pub async fn create_client_app(
        &self,
        realm_id: &str,
        request: CreateClientAppSdkRequest,
    ) -> Result<ClientAppInfo, Error> {
        let url = format!(
            "{}/api/ext/realms/{}/client-apps",
            self.base_url,
            encode_path_segment(realm_id)
        );
        let response = self
            .build_request(Method::POST, &url)
            .json(&request)
            .send()
            .await?;

        let status = response.status();
        let resp: Result<ClientAppInfo, Error> = handle_response(response).await;
        // The response body carries client_secret — log identity only, never
        // Debug-format the payload (secret hygiene).
        let client_app_id = resp.as_ref().ok().map(|app| app.id.as_str());
        debug!(
            status = %status,
            client_app_id = ?client_app_id,
            "API Response for create_client_app"
        );
        resp
    }

    /// List all client apps in a realm
    pub async fn list_client_apps(&self, realm_id: &str) -> Result<Vec<ClientAppItem>, Error> {
        let url = format!(
            "{}/api/ext/realms/{}/client-apps",
            self.base_url,
            encode_path_segment(realm_id)
        );
        let response = self.build_request(Method::GET, &url).send().await?;

        let status = response.status();
        let resp: Result<ClientAppListResponse, Error> = handle_response(response).await;
        debug!(status = %status, "API Response for list_client_apps: {:?}", resp);
        Ok(resp?.items)
    }

    /// Get a single client app by ID within a realm
    pub async fn get_client_app(
        &self,
        realm_id: &str,
        client_app_id: &str,
    ) -> Result<ClientAppInfo, Error> {
        let url = format!(
            "{}/api/ext/realms/{}/client-apps/{}",
            self.base_url,
            encode_path_segment(realm_id),
            encode_path_segment(client_app_id)
        );
        let response = self.build_request(Method::GET, &url).send().await?;

        let status = response.status();
        let resp: Result<ClientAppInfo, Error> = handle_response(response).await;
        // The response body carries client_secret — log identity only, never
        // Debug-format the payload (secret hygiene).
        let client_app_id = resp.as_ref().ok().map(|app| app.id.as_str());
        debug!(
            status = %status,
            client_app_id = ?client_app_id,
            "API Response for get_client_app"
        );
        resp
    }

    /// Create an organization (idempotent on `(clientApp, externalId)`)
    ///
    /// The first creation for a `(realm, client app)` also seeds the three
    /// built-in tiers. A replay answers 200 with `created = false`.
    pub async fn create_org(
        &self,
        realm_id: &str,
        request: CreateOrgSdkRequest,
    ) -> Result<OrgInfo, Error> {
        let url = format!(
            "{}/api/ext/realms/{}/orgs",
            self.base_url,
            encode_path_segment(realm_id)
        );
        let response = self
            .build_request(Method::POST, &url)
            .json(&request)
            .send()
            .await?;

        let status = response.status();
        let resp = handle_response(response).await;
        debug!(status = %status, "API Response for create_org: {:?}", resp);
        resp
    }

    /// Delete an organization (memberships cascade). Repeated delete → 404.
    pub async fn delete_org(&self, realm_id: &str, org_id: &str) -> Result<(), Error> {
        let url = format!(
            "{}/api/ext/realms/{}/orgs/{}",
            self.base_url,
            encode_path_segment(realm_id),
            encode_path_segment(org_id)
        );
        let response = self.build_request(Method::DELETE, &url).send().await?;
        // 204 carries an empty body — nothing to deserialize into ().
        if response.status().as_u16() == 204 {
            return Ok(());
        }
        handle_response(response).await
    }

    /// Add or change an organization member (idempotent upsert)
    ///
    /// Granting the `org-owner` tier performs an atomic ownership transfer.
    pub async fn upsert_org_member(
        &self,
        realm_id: &str,
        org_id: &str,
        request: UpsertOrgMemberSdkRequest,
    ) -> Result<OrgMemberInfo, Error> {
        let url = format!(
            "{}/api/ext/realms/{}/orgs/{}/members",
            self.base_url,
            encode_path_segment(realm_id),
            encode_path_segment(org_id)
        );
        let response = self
            .build_request(Method::POST, &url)
            .json(&request)
            .send()
            .await?;

        let status = response.status();
        let resp = handle_response(response).await;
        debug!(status = %status, "API Response for upsert_org_member: {:?}", resp);
        resp
    }

    /// Remove an organization member (owner and last admin are protected)
    pub async fn remove_org_member(
        &self,
        realm_id: &str,
        org_id: &str,
        user_id: &str,
        actor_user_id: Option<&str>,
    ) -> Result<(), Error> {
        let url = format!(
            "{}/api/ext/realms/{}/orgs/{}/members/{}",
            self.base_url,
            encode_path_segment(realm_id),
            encode_path_segment(org_id),
            encode_path_segment(user_id)
        );
        let mut request = self.build_request(Method::DELETE, &url);
        if let Some(actor_user_id) = actor_user_id {
            request = request.query(&[("actorUserId", actor_user_id)]);
        }
        let response = request.send().await?;
        // 204 carries an empty body — nothing to deserialize into ().
        if response.status().as_u16() == 204 {
            return Ok(());
        }
        handle_response(response).await
    }

    /// List an organization's members, first page with server defaults
    /// (page = 1, pageSize = 20).
    pub async fn list_org_members(
        &self,
        realm_id: &str,
        org_id: &str,
    ) -> Result<OrgMemberPage, Error> {
        self.list_org_members_page(realm_id, org_id, None, None)
            .await
    }

    /// List an organization's members with pagination.
    pub async fn list_org_members_page(
        &self,
        realm_id: &str,
        org_id: &str,
        page: Option<u64>,
        page_size: Option<u64>,
    ) -> Result<OrgMemberPage, Error> {
        let url = format!(
            "{}/api/ext/realms/{}/orgs/{}/members",
            self.base_url,
            encode_path_segment(realm_id),
            encode_path_segment(org_id)
        );
        let mut query: Vec<(&str, u64)> = Vec::new();
        if let Some(page) = page {
            query.push(("page", page));
        }
        if let Some(page_size) = page_size {
            query.push(("pageSize", page_size));
        }
        let mut request = self.build_request(Method::GET, &url);
        if !query.is_empty() {
            request = request.query(&query);
        }
        let response = request.send().await?;

        let status = response.status();
        let resp = handle_response(response).await;
        debug!(status = %status, "API Response for list_org_members: {:?}", resp);
        resp
    }

    /// Query a user's tier in an organization (non-members get
    /// `member = false`).
    pub async fn get_org_member(
        &self,
        realm_id: &str,
        org_id: &str,
        user_id: &str,
    ) -> Result<OrgMemberLookup, Error> {
        let url = format!(
            "{}/api/ext/realms/{}/orgs/{}/members/{}",
            self.base_url,
            encode_path_segment(realm_id),
            encode_path_segment(org_id),
            encode_path_segment(user_id)
        );
        let response = self.build_request(Method::GET, &url).send().await?;

        let status = response.status();
        let resp = handle_response(response).await;
        debug!(status = %status, "API Response for get_org_member: {:?}", resp);
        resp
    }

    /// Check a user's capabilities in an organization (all rules must hit;
    /// non-members and denied members are structured 200 results)
    pub async fn check_org_permission(
        &self,
        realm_id: &str,
        org_id: &str,
        request: OrgPermissionCheckSdkRequest,
    ) -> Result<OrgPermissionCheckResult, Error> {
        let url = format!(
            "{}/api/ext/realms/{}/orgs/{}/permission-check",
            self.base_url,
            encode_path_segment(realm_id),
            encode_path_segment(org_id)
        );
        let response = self
            .build_request(Method::POST, &url)
            .json(&request)
            .send()
            .await?;

        let status = response.status();
        let resp = handle_response(response).await;
        debug!(status = %status, "API Response for check_org_permission: {:?}", resp);
        resp
    }

    /// List a user's organizations in the caller's Client App, first page
    /// with server defaults (page = 1, pageSize = 20).
    pub async fn list_user_orgs(
        &self,
        realm_id: &str,
        user_id: &str,
    ) -> Result<UserOrgPage, Error> {
        self.list_user_orgs_page(realm_id, user_id, None, None)
            .await
    }

    /// List a user's organizations in the caller's Client App with
    /// pagination.
    pub async fn list_user_orgs_page(
        &self,
        realm_id: &str,
        user_id: &str,
        page: Option<u64>,
        page_size: Option<u64>,
    ) -> Result<UserOrgPage, Error> {
        let url = format!(
            "{}/api/ext/realms/{}/orgs",
            self.base_url,
            encode_path_segment(realm_id)
        );
        let mut query: Vec<(&str, String)> = vec![("userId", user_id.to_string())];
        if let Some(page) = page {
            query.push(("page", page.to_string()));
        }
        if let Some(page_size) = page_size {
            query.push(("pageSize", page_size.to_string()));
        }
        let response = self
            .build_request(Method::GET, &url)
            .query(&query)
            .send()
            .await?;

        let status = response.status();
        let resp = handle_response(response).await;
        debug!(status = %status, "API Response for list_user_orgs: {:?}", resp);
        resp
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::BTreeMap;
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn test_check_permission() {
        let server = MockServer::start().await;
        let client = Client::new(server.uri(), "test-api-key".to_string(), None);

        let user_id = uuid::Uuid::now_v7().to_string();
        let resp = PermissionCheckResponse {
            allowed: true,
            user_id: Some(user_id.clone()),
            error: None,
        };

        Mock::given(method("POST"))
            .and(path("/api/ext/permission/check"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&resp))
            .expect(1)
            .mount(&server)
            .await;

        let req = PermissionCheckRequest {
            access_token: "test_token".to_string(),
            rules: vec![Rule {
                resource: "article".to_string(),
                action: "read".to_string(),
            }],
        };

        let result = client.check_permission(req).await.unwrap();
        assert!(result.allowed);
        assert_eq!(result.user_id, Some(user_id));
        assert_eq!(result.error, None);

        server.verify().await;
    }

    // WHY: the backend answers every refusal with HTTP 200 and `allowed:
    // false`, and never sends `user_id` on a denial. `error` is the only
    // field separating "token is dead" (401) from "authenticated but not
    // permitted" (403) and "Herald could not answer" (503); a server that
    // keys on `user_id` treats every denial as an expired session.
    #[tokio::test]
    async fn test_check_permission_surfaces_denial_reason() {
        let server = MockServer::start().await;
        let client = Client::new(server.uri(), "test-api-key".to_string(), None);

        Mock::given(method("POST"))
            .and(path("/api/ext/permission/check"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "allowed": false,
                "error": "token_not_found"
            })))
            .expect(1)
            .mount(&server)
            .await;

        let result = client
            .check_permission(PermissionCheckRequest {
                access_token: "expired_token".to_string(),
                rules: vec![Rule {
                    resource: "article".to_string(),
                    action: "read".to_string(),
                }],
            })
            .await
            .unwrap();

        assert!(!result.allowed);
        assert_eq!(result.user_id, None);
        assert_eq!(result.error.as_deref(), Some("token_not_found"));

        server.verify().await;
    }

    // WHY: a rule denial is `{ "allowed": false }` — no `error`, no `userId`.
    // Both must deserialize to `None`, so a caller can tell it from a refusal.
    #[tokio::test]
    async fn test_check_permission_rule_denial_has_no_error() {
        let server = MockServer::start().await;
        let client = Client::new(server.uri(), "test-api-key".to_string(), None);

        Mock::given(method("POST"))
            .and(path("/api/ext/permission/check"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "allowed": false
            })))
            .expect(1)
            .mount(&server)
            .await;

        let result = client
            .check_permission(PermissionCheckRequest {
                access_token: "user_token".to_string(),
                rules: vec![Rule {
                    resource: "article".to_string(),
                    action: "write".to_string(),
                }],
            })
            .await
            .unwrap();

        assert!(!result.allowed);
        assert_eq!(result.user_id, None);
        assert_eq!(result.error, None);

        server.verify().await;
    }

    #[tokio::test]
    async fn test_caching() {
        let server = MockServer::start().await;
        let client = Client::new(
            server.uri(),
            "test-api-key".to_string(),
            Some(Duration::from_secs(1)),
        );

        let user_id = uuid::Uuid::now_v7().to_string();
        let resp = PermissionCheckResponse {
            allowed: true,
            user_id: Some(user_id.clone()),
            error: None,
        };

        Mock::given(method("POST"))
            .and(path("/api/ext/permission/check"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&resp))
            .expect(1)
            .mount(&server)
            .await;

        let req = PermissionCheckRequest {
            access_token: "test_token".to_string(),
            rules: vec![Rule {
                resource: "article".to_string(),
                action: "read".to_string(),
            }],
        };

        // First call, should hit the server
        let _ = client.check_permission(req.clone()).await.unwrap();

        // Second call, should be cached
        let _ = client.check_permission(req.clone()).await.unwrap();

        server.verify().await;

        tokio::time::sleep(Duration::from_secs(2)).await;

        // Third call, after cache expiration, should hit the server again
        server.reset().await;
        Mock::given(method("POST"))
            .and(path("/api/ext/permission/check"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&resp))
            .expect(1)
            .mount(&server)
            .await;

        let _ = client.check_permission(req.clone()).await.unwrap();
        server.verify().await;
    }

    #[tokio::test]
    async fn test_invalidate_cache() {
        let server = MockServer::start().await;
        let client = Client::new(server.uri(), "test-api-key".to_string(), None);

        let user_id = uuid::Uuid::now_v7().to_string();
        let resp = PermissionCheckResponse {
            allowed: true,
            user_id: Some(user_id.clone()),
            error: None,
        };

        Mock::given(method("POST"))
            .and(path("/api/ext/permission/check"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&resp))
            .expect(3)
            .mount(&server)
            .await;

        let req1 = PermissionCheckRequest {
            access_token: "token1".to_string(),
            rules: vec![Rule {
                resource: "article".to_string(),
                action: "read".to_string(),
            }],
        };

        let req2 = PermissionCheckRequest {
            access_token: "token2".to_string(),
            rules: vec![Rule {
                resource: "article".to_string(),
                action: "read".to_string(),
            }],
        };

        // First calls, should hit the server
        let _ = client.check_permission(req1.clone()).await.unwrap();
        let _ = client.check_permission(req2.clone()).await.unwrap();

        // Invalidate cache for token1
        client.invalidate_cache("token1").await;
        assert!(
            client.token_cache.get("token1").await.is_none(),
            "invalidate_cache must also drop token_cache bookkeeping"
        );

        // Call again, req1 should hit the server, req2 should be cached
        let _ = client.check_permission(req1.clone()).await.unwrap();
        let _ = client.check_permission(req2.clone()).await.unwrap();

        server.verify().await;
    }

    #[tokio::test]
    async fn test_path_segments_are_percent_encoded() {
        assert_eq!(
            encode_path_segment("a/b?c=1#frag%20"),
            "a%2Fb%3Fc%3D1%23frag%2520"
        );
        assert_eq!(encode_path_segment("realm_1-a.b~c"), "realm_1-a.b~c");

        let server = MockServer::start().await;
        let client = Client::new(server.uri(), "test-api-key".to_string(), None);

        Mock::given(method("GET"))
            .and(path("/api/ext/realms/my-realm/users/..%2Fadmin%3Fx%3D1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "u-1",
                "email": "alice@example.com",
                "nickname": "alice",
                "status": "normal",
                "createdAt": "2025-01-01T00:00:00Z"
            })))
            .expect(1)
            .mount(&server)
            .await;

        let user = client
            .get_user("my-realm", "../admin?x=1")
            .await
            .expect("encoded path segment should match single user route");
        assert_eq!(user.id, "u-1");
        server.verify().await;
    }

    // Billing API Tests

    #[tokio::test]
    async fn test_get_subscription_success() {
        let server = MockServer::start().await;
        let client = Client::new(server.uri(), "test-api-key".to_string(), None);

        let subscription_response = json!({
            "id": "sub-123",
            "status": "active",
            "entitlementKey": "basic-plan",
            "paymentProvider": "stripe",
            "currentPeriodStart": null,
            "currentPeriodEnd": null,
            "cancelAt": null,
            "cancelAtPeriodEnd": null,
            "createdAt": "2025-01-01T00:00:00Z",
            "updatedAt": "2025-01-01T00:00:00Z"
        });

        Mock::given(method("GET"))
            .and(path("/api/ext/bill/realm1/subscriptions/client1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&subscription_response))
            .expect(1)
            .mount(&server)
            .await;

        let result = client.get_subscription("realm1", "client1").await;

        assert!(
            result.is_ok(),
            "get_subscription should succeed, got error: {:?}",
            result
        );
        let subscription = result.unwrap();
        assert_eq!(subscription.status, SubscriptionStatus::Active);
        assert_eq!(subscription.entitlement_key, "basic-plan");

        server.verify().await;
    }

    // WHY: the balance is consumed pool by pool and `expiresAt` drives expiry
    // warnings, but this struct used to stop at the legacy totals — every
    // per-pool field the backend sends was dropped at deserialization. This
    // pins the full wire shape: a field the backend sends without an SDK
    // counterpart fails here.
    #[tokio::test]
    async fn test_get_balance_parses_every_wire_field() {
        let server = MockServer::start().await;
        let client = Client::new(server.uri(), "test-api-key".to_string(), None);

        Mock::given(method("GET"))
            .and(path("/api/ext/points/realm1/balance"))
            .and(query_param("userId", "user1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "userId": "user1",
                "balance": 120,
                "topupBalance": 100,
                "subscriptionBalance": 10,
                "grantedBalance": 5,
                "registrationBalance": 5,
                "freePeriodicBalance": 0,
                "totalPaidGranted": 110,
                "totalRecharged": 110,
                "totalConsumed": 30,
                "unit": "points",
                "currency": "points",
                "updatedAt": "2026-12-01T00:00:00Z",
                "expiresAt": "2026-12-20T00:00:00Z"
            })))
            .expect(1)
            .mount(&server)
            .await;

        let balance = client.get_balance("realm1", "user1").await.unwrap();

        assert_eq!(balance.balance, 120);
        assert_eq!(balance.topup_balance, 100);
        assert_eq!(balance.subscription_balance, 10);
        assert_eq!(balance.granted_balance, 5);
        assert_eq!(balance.registration_balance, 5);
        assert_eq!(balance.free_periodic_balance, 0);
        assert_eq!(balance.total_paid_granted, 110);
        assert_eq!(balance.total_recharged, 110);
        assert_eq!(balance.total_consumed, 30);
        assert_eq!(balance.unit, "points");
        assert_eq!(balance.currency, "points");
        assert_eq!(balance.expires_at.as_deref(), Some("2026-12-20T00:00:00Z"));

        server.verify().await;
    }

    // WHY: the backend sends `expiresAt: null` (not an absent key) when no
    // pool balance expires, and the per-pool fields are `#[serde(default)]` so
    // this SDK still deserializes answers from servers that predate them —
    // neither case may turn a successful balance read into a decode error.
    #[tokio::test]
    async fn test_get_balance_tolerates_null_expiry_and_legacy_shape() {
        let server = MockServer::start().await;
        let client = Client::new(server.uri(), "test-api-key".to_string(), None);

        let legacy_body = json!({
            "userId": "user1",
            "balance": 500,
            "totalRecharged": 500,
            "totalConsumed": 0,
            "unit": "points",
            "updatedAt": "2026-12-01T00:00:00Z",
            "expiresAt": null
        });

        Mock::given(method("GET"))
            .and(path("/api/ext/points/realm1/balance"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&legacy_body))
            .expect(1)
            .mount(&server)
            .await;

        let balance = client.get_balance("realm1", "user1").await.unwrap();

        assert_eq!(balance.balance, 500);
        assert_eq!(balance.expires_at, None);
        assert_eq!(balance.topup_balance, 0);
        assert_eq!(balance.total_paid_granted, 0);

        server.verify().await;
    }

    #[tokio::test]
    async fn test_sdk_error_handling_unauthorized() {
        let server = MockServer::start().await;
        let client = Client::new(server.uri(), "test-api-key".to_string(), None);

        Mock::given(method("GET"))
            .and(path("/api/ext/bill/realm1/subscriptions/client1"))
            .respond_with(ResponseTemplate::new(401))
            .expect(1)
            .mount(&server)
            .await;

        let result = client.get_subscription("realm1", "client1").await;

        assert!(result.is_err(), "Invalid token should return error");

        server.verify().await;
    }

    #[tokio::test]
    async fn test_sdk_timeout_handling() {
        let server = MockServer::start().await;
        // The mock DELAYS its response past the configured HTTP timeout, so
        // the request must fail with a reqwest timeout error (not a 404 from
        // an unmatched mock path — the request path must match the real one).
        Mock::given(method("GET"))
            .and(path("/api/ext/bill/realm1/subscriptions/client1"))
            .respond_with(
                ResponseTemplate::new(200).set_delay(std::time::Duration::from_secs(2)), // 2 second delay
            )
            .mount(&server)
            .await;

        let client = Client::new(server.uri(), "test-api-key".to_string(), None)
            .with_http_timeout(std::time::Duration::from_millis(100));

        let result = client.get_subscription("realm1", "client1").await;

        match result {
            Err(Error::Reqwest(e)) => assert!(
                e.is_timeout(),
                "short-delayed mock must fail as a timeout, got: {e}"
            ),
            other => panic!("expected reqwest timeout error, got: {other:?}"),
        }
    }

    // Realm API Tests

    #[tokio::test]
    async fn test_create_realm_success() {
        let server = MockServer::start().await;
        let client = Client::new(server.uri(), "test-api-key".to_string(), None);

        let realm_response = json!({
            "id": "realm-001",
            "name": "test-realm",
            "description": "A test realm",
            "adminUser": {
                "id": "user-001",
                "email": "admin@test.com",
                "role": "admin"
            },
            "createdAt": "2025-01-01T00:00:00Z",
            "updatedAt": "2025-01-01T00:00:00Z"
        });

        Mock::given(method("POST"))
            .and(path("/api/ext/realms"))
            .respond_with(ResponseTemplate::new(201).set_body_json(&realm_response))
            .expect(1)
            .mount(&server)
            .await;

        let request = CreateRealmSdkRequest {
            name: "test-realm".to_string(),
            description: Some("A test realm".to_string()),
            admin_user: AdminUserSdkInput {
                email: "admin@test.com".to_string(),
                password: "password123".to_string(),
            },
        };

        let result = client.create_realm(request).await;
        assert!(
            result.is_ok(),
            "create_realm should succeed, got: {:?}",
            result
        );
        let realm = result.unwrap();
        assert_eq!(realm.id, "realm-001");
        assert_eq!(realm.name, "test-realm");
        assert!(realm.admin_user.is_some());

        server.verify().await;
    }

    #[tokio::test]
    async fn test_list_realms_success() {
        let server = MockServer::start().await;
        let client = Client::new(server.uri(), "test-api-key".to_string(), None);

        let list_response = json!({
            "realms": [
                {
                    "id": "realm-001",
                    "name": "realm-a",
                    "description": null,
                    "createdAt": "2025-01-01T00:00:00Z",
                    "updatedAt": "2025-01-01T00:00:00Z"
                },
                {
                    "id": "realm-002",
                    "name": "realm-b",
                    "description": "Second realm",
                    "createdAt": "2025-02-01T00:00:00Z",
                    "updatedAt": "2025-02-01T00:00:00Z"
                }
            ]
        });

        Mock::given(method("GET"))
            .and(path("/api/ext/realms"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&list_response))
            .expect(1)
            .mount(&server)
            .await;

        let result = client.list_realms().await;
        assert!(
            result.is_ok(),
            "list_realms should succeed, got: {:?}",
            result
        );
        let realms = result.unwrap();
        assert_eq!(realms.len(), 2);
        assert_eq!(realms[0].name, "realm-a");
        assert_eq!(realms[1].name, "realm-b");

        server.verify().await;
    }

    #[tokio::test]
    async fn test_get_realm_success() {
        let server = MockServer::start().await;
        let client = Client::new(server.uri(), "test-api-key".to_string(), None);

        let realm_response = json!({
            "id": "realm-001",
            "name": "test-realm",
            "description": "A test realm",
            "adminUser": {
                "id": "user-001",
                "email": "admin@test.com",
                "role": "admin"
            },
            "createdAt": "2025-01-01T00:00:00Z",
            "updatedAt": "2025-01-01T00:00:00Z"
        });

        Mock::given(method("GET"))
            .and(path("/api/ext/realms/realm-001"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&realm_response))
            .expect(1)
            .mount(&server)
            .await;

        let result = client.get_realm("realm-001").await;
        assert!(
            result.is_ok(),
            "get_realm should succeed, got: {:?}",
            result
        );
        let realm = result.unwrap();
        assert_eq!(realm.id, "realm-001");
        assert_eq!(realm.name, "test-realm");

        server.verify().await;
    }

    #[tokio::test]
    async fn test_get_realm_not_found() {
        let server = MockServer::start().await;
        let client = Client::new(server.uri(), "test-api-key".to_string(), None);

        Mock::given(method("GET"))
            .and(path("/api/ext/realms/nonexistent"))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&server)
            .await;

        let result = client.get_realm("nonexistent").await;
        assert!(result.is_err());
        match result.unwrap_err() {
            Error::NotFound(_) => {}
            other => panic!("Expected NotFound, got: {:?}", other),
        }

        server.verify().await;
    }

    // User API Tests

    #[tokio::test]
    async fn test_create_user_success() {
        let server = MockServer::start().await;
        let client = Client::new(server.uri(), "test-api-key".to_string(), None);

        let user_response = json!({
            "id": "user-001",
            "email": "test@example.com",
            "nickname": "testuser",
            "status": "normal",
            "createdAt": "2025-01-01T00:00:00Z"
        });

        Mock::given(method("POST"))
            .and(path("/api/ext/realms/realm-001/users"))
            .respond_with(ResponseTemplate::new(201).set_body_json(&user_response))
            .expect(1)
            .mount(&server)
            .await;

        let request = CreateUserSdkRequest {
            email: "test@example.com".to_string(),
            password: "password123".to_string(),
            nickname: Some("testuser".to_string()),
        };

        let result = client.create_user("realm-001", request).await;
        assert!(
            result.is_ok(),
            "create_user should succeed, got: {:?}",
            result
        );
        let user = result.unwrap();
        assert_eq!(user.id, "user-001");
        assert_eq!(user.email, "test@example.com");
        assert_eq!(user.nickname, Some("testuser".to_string()));

        server.verify().await;
    }

    #[tokio::test]
    async fn test_list_users_success() {
        let server = MockServer::start().await;
        let client = Client::new(server.uri(), "test-api-key".to_string(), None);

        let list_response = json!({
            "items": [
                {
                    "id": "user-001",
                    "email": "a@example.com",
                    "nickname": null,
                    "status": "normal",
                    "createdAt": "2025-01-01T00:00:00Z"
                },
                {
                    "id": "user-002",
                    "email": "b@example.com",
                    "nickname": "bob",
                    "status": "normal",
                    "createdAt": "2025-02-01T00:00:00Z"
                }
            ],
            "page": 1,
            "pageSize": 20,
            "total": 2
        });

        Mock::given(method("GET"))
            .and(path("/api/ext/realms/realm-001/users"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&list_response))
            .expect(1)
            .mount(&server)
            .await;

        let result = client.list_users("realm-001").await;
        assert!(
            result.is_ok(),
            "list_users should succeed, got: {:?}",
            result
        );
        let users = result.unwrap();
        assert_eq!(users.len(), 2);
        assert_eq!(users[0].email, "a@example.com");
        assert_eq!(users[1].email, "b@example.com");

        server.verify().await;
    }

    #[tokio::test]
    async fn test_get_user_success() {
        let server = MockServer::start().await;
        let client = Client::new(server.uri(), "test-api-key".to_string(), None);

        let user_response = json!({
            "id": "user-001",
            "email": "test@example.com",
            "nickname": "testuser",
            "status": "normal",
            "createdAt": "2025-01-01T00:00:00Z"
        });

        Mock::given(method("GET"))
            .and(path("/api/ext/realms/realm-001/users/user-001"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&user_response))
            .expect(1)
            .mount(&server)
            .await;

        let result = client.get_user("realm-001", "user-001").await;
        assert!(result.is_ok(), "get_user should succeed, got: {:?}", result);
        let user = result.unwrap();
        assert_eq!(user.id, "user-001");
        assert_eq!(user.email, "test@example.com");

        server.verify().await;
    }
    // User attribute API tests (user-attributes, US-UA-003)
    //
    // WHY: the wire shape is the contract the backend produces and the Node
    // SDK mirrors — a renamed field or flipped nullability only explodes at
    // runtime; these tests pin every field (plus the error passthrough).

    #[tokio::test]
    async fn test_get_user_attributes_success() {
        let server = MockServer::start().await;
        let client = Client::new(server.uri(), "test-api-key".to_string(), None);

        let response = json!({
            "attributes": [
                {
                    "name": "plan",
                    "displayName": "Plan",
                    "valueType": "string",
                    "required": false,
                    "maxLength": 32,
                    "enumOptions": ["free", "pro"],
                    "regex": null,
                    "multiValue": false,
                    "selfEditable": false,
                    "thirdPartyVisible": false,
                    "values": ["pro"]
                },
                {
                    "name": "tags",
                    "displayName": "Tags",
                    "valueType": "string",
                    "required": false,
                    "maxLength": null,
                    "enumOptions": null,
                    "regex": null,
                    "multiValue": true,
                    "selfEditable": false,
                    "thirdPartyVisible": false,
                    "values": ["vip", "beta"]
                },
                {
                    "name": "unset_note",
                    "displayName": "Note",
                    "valueType": "string",
                    "required": false,
                    "maxLength": null,
                    "enumOptions": null,
                    "regex": null,
                    "multiValue": false,
                    "selfEditable": true,
                    "thirdPartyVisible": true,
                    "values": []
                }
            ]
        });

        Mock::given(method("GET"))
            .and(path("/api/ext/realms/realm-001/users/user-001/attributes"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&response))
            .expect(1)
            .mount(&server)
            .await;

        let result = client.get_user_attributes("realm-001", "user-001").await;
        assert!(
            result.is_ok(),
            "get_user_attributes should succeed: {:?}",
            result
        );
        let attrs = result.unwrap();
        assert_eq!(attrs.attributes.len(), 3);

        let plan = &attrs.attributes[0];
        assert_eq!(plan.name, "plan");
        assert_eq!(plan.display_name, "Plan");
        assert_eq!(plan.value_type, UserAttributeValueType::String);
        assert!(!plan.required);
        assert_eq!(plan.max_length, Some(32));
        assert_eq!(
            plan.enum_options,
            Some(vec!["free".to_string(), "pro".to_string()])
        );
        assert_eq!(plan.regex, None);
        assert!(!plan.multi_value);
        assert!(!plan.self_editable);
        assert!(!plan.third_party_visible);
        assert_eq!(plan.values, vec!["pro".to_string()]);

        let tags = &attrs.attributes[1];
        assert!(tags.multi_value);
        assert_eq!(tags.max_length, None);
        assert_eq!(tags.enum_options, None);
        assert_eq!(tags.values, vec!["vip".to_string(), "beta".to_string()]);

        // Unset = empty array, never null; a self-editable,
        // third-party-visible declaration rides along as metadata.
        let unset = &attrs.attributes[2];
        assert!(unset.values.is_empty());
        assert!(unset.self_editable);
        assert!(unset.third_party_visible);

        server.verify().await;
    }

    #[tokio::test]
    async fn test_set_user_attributes_success_roundtrip() {
        let server = MockServer::start().await;
        let client = Client::new(server.uri(), "test-api-key".to_string(), None);

        let response = json!({
            "attributes": [
                {
                    "name": "plan",
                    "displayName": "Plan",
                    "valueType": "string",
                    "required": false,
                    "maxLength": null,
                    "enumOptions": null,
                    "regex": null,
                    "multiValue": false,
                    "selfEditable": false,
                    "thirdPartyVisible": false,
                    "values": ["pro"]
                }
            ]
        });

        // Capture the request body to pin the untagged union's wire forms:
        // single = string, multi = array, clear = null. The sync mutex is
        // held only inside the (synchronous) responder closure.
        let body_capture = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let capture = body_capture.clone();
        Mock::given(method("PUT"))
            .and(path("/api/ext/realms/realm-001/users/user-001/attributes"))
            .respond_with(move |req: &wiremock::Request| {
                let body = String::from_utf8_lossy(&req.body).to_string();
                let mut guard = capture.lock().unwrap();
                *guard = body;
                ResponseTemplate::new(200).set_body_json(&response)
            })
            .expect(1)
            .mount(&server)
            .await;

        let request = SetUserAttributesRequest {
            attributes: BTreeMap::from([
                ("plan".to_string(), UserAttributeValue::Single("pro".into())),
                (
                    "tags".to_string(),
                    UserAttributeValue::Multiple(vec!["vip".into(), "beta".into()]),
                ),
                ("note".to_string(), UserAttributeValue::Clear),
            ]),
        };
        let result = client
            .set_user_attributes("realm-001", "user-001", request)
            .await;
        assert!(
            result.is_ok(),
            "set_user_attributes should succeed: {:?}",
            result
        );
        assert_eq!(result.unwrap().attributes.len(), 1);

        let sent = body_capture.lock().unwrap().clone();
        let sent_json: serde_json::Value = serde_json::from_str(&sent).unwrap();
        assert_eq!(sent_json["attributes"]["plan"], "pro", "body: {sent}");
        assert_eq!(
            sent_json["attributes"]["tags"],
            json!(["vip", "beta"]),
            "body: {sent}"
        );
        assert_eq!(sent_json["attributes"]["note"], json!(null), "body: {sent}");

        server.verify().await;
    }

    #[tokio::test]
    async fn test_set_user_attributes_undeclared_carries_body() {
        let server = MockServer::start().await;
        let client = Client::new(server.uri(), "test-api-key".to_string(), None);

        let error_body = json!({
            "status": 400,
            "code": "attribute_undeclared",
            "message": "attribute 'internal_score' is not declared in this realm; declare it in Realm Settings first",
            "error": "attribute 'internal_score' is not declared in this realm",
            "details": { "attribute": "internal_score" },
            "requestId": null
        });

        Mock::given(method("PUT"))
            .and(path("/api/ext/realms/realm-001/users/user-001/attributes"))
            .respond_with(
                ResponseTemplate::new(400)
                    .insert_header("Content-Type", "application/json")
                    .set_body_json(&error_body),
            )
            .expect(1)
            .mount(&server)
            .await;

        let request = SetUserAttributesRequest {
            attributes: BTreeMap::from([(
                "internal_score".to_string(),
                UserAttributeValue::Single("99".into()),
            )]),
        };
        let result = client
            .set_user_attributes("realm-001", "user-001", request)
            .await;
        match result {
            Err(Error::ApiError { status, message }) => {
                assert_eq!(status, 400);
                assert!(
                    message.contains("internal_score") && message.contains("attribute_undeclared"),
                    "the raw body must carry the attribute name and the code: {message}"
                );
            }
            other => panic!("expected ApiError, got {:?}", other.map(|_| ())),
        }

        server.verify().await;
    }

    #[tokio::test]
    async fn test_set_user_attributes_validation_failed_carries_body() {
        let server = MockServer::start().await;
        let client = Client::new(server.uri(), "test-api-key".to_string(), None);

        let error_body = json!({
            "status": 400,
            "code": "attribute_validation_failed",
            "message": "one or more attribute values failed validation",
            "error": "one or more attribute values failed validation",
            "details": {
                "errors": [
                    { "attribute": "level", "reason": "not_integer", "message": "value must be an integer" },
                    { "attribute": "plan", "reason": "not_in_enum", "message": "value is not one of the declared enum options" }
                ]
            },
            "requestId": null
        });

        Mock::given(method("PUT"))
            .and(path("/api/ext/realms/realm-001/users/user-001/attributes"))
            .respond_with(
                ResponseTemplate::new(400)
                    .insert_header("Content-Type", "application/json")
                    .set_body_json(&error_body),
            )
            .expect(1)
            .mount(&server)
            .await;

        let request = SetUserAttributesRequest {
            attributes: BTreeMap::from([(
                "level".to_string(),
                UserAttributeValue::Single("2.5".into()),
            )]),
        };
        let result = client
            .set_user_attributes("realm-001", "user-001", request)
            .await;
        match result {
            Err(Error::ApiError { status, message }) => {
                assert_eq!(status, 400);
                assert!(
                    message.contains("attribute_validation_failed"),
                    "body: {message}"
                );
                assert!(
                    message.contains("level"),
                    "field names ride in the body: {message}"
                );
            }
            other => panic!("expected ApiError, got {:?}", other.map(|_| ())),
        }

        server.verify().await;
    }

    #[tokio::test]
    async fn test_set_user_attributes_forbidden() {
        let server = MockServer::start().await;
        let client = Client::new(server.uri(), "test-api-key".to_string(), None);

        Mock::given(method("PUT"))
            .and(path("/api/ext/realms/realm-001/users/user-001/attributes"))
            .respond_with(ResponseTemplate::new(403))
            .expect(1)
            .mount(&server)
            .await;

        let request = SetUserAttributesRequest {
            attributes: BTreeMap::from([(
                "plan".to_string(),
                UserAttributeValue::Single("pro".into()),
            )]),
        };
        let result = client
            .set_user_attributes("realm-001", "user-001", request)
            .await;
        match result {
            Err(Error::Forbidden(_)) => {}
            other => panic!("expected Forbidden, got {:?}", other.map(|_| ())),
        }

        server.verify().await;
    }

    #[tokio::test]
    async fn test_create_user_forbidden() {
        let server = MockServer::start().await;
        let client = Client::new(server.uri(), "test-api-key".to_string(), None);

        Mock::given(method("POST"))
            .and(path("/api/ext/realms/realm-001/users"))
            .respond_with(ResponseTemplate::new(403))
            .expect(1)
            .mount(&server)
            .await;

        let request = CreateUserSdkRequest {
            email: "test@example.com".to_string(),
            password: "password123".to_string(),
            nickname: None,
        };

        let result = client.create_user("realm-001", request).await;
        assert!(result.is_err());
        match result.unwrap_err() {
            Error::Forbidden(_) => {}
            other => panic!("Expected Forbidden, got: {:?}", other),
        }

        server.verify().await;
    }

    // Client App API Tests

    #[tokio::test]
    async fn test_create_client_app_success() {
        let server = MockServer::start().await;
        let client = Client::new(server.uri(), "test-api-key".to_string(), None);

        let app_response = json!({
            "id": "app-001",
            "clientId": "client-abc",
            "clientSecret": "secret-xyz",
            "name": "My App",
            "description": "A test app",
            "redirectUris": ["https://example.com/callback"],
            "enabled": true,
            "createdAt": "2025-01-01T00:00:00Z"
        });

        Mock::given(method("POST"))
            .and(path("/api/ext/realms/realm-001/client-apps"))
            .respond_with(ResponseTemplate::new(201).set_body_json(&app_response))
            .expect(1)
            .mount(&server)
            .await;

        let request = CreateClientAppSdkRequest {
            name: "My App".to_string(),
            description: Some("A test app".to_string()),
            redirect_uris: vec!["https://example.com/callback".to_string()],
        };

        let result = client.create_client_app("realm-001", request).await;
        assert!(
            result.is_ok(),
            "create_client_app should succeed, got: {:?}",
            result
        );
        let app = result.unwrap();
        assert_eq!(app.id, "app-001");
        assert_eq!(app.client_id, "client-abc");
        assert_eq!(app.name, "My App");
        assert!(app.enabled);

        server.verify().await;
    }

    #[tokio::test]
    async fn test_list_client_apps_success() {
        let server = MockServer::start().await;
        let client = Client::new(server.uri(), "test-api-key".to_string(), None);

        let list_response = json!({
            "clientApps": [
                {
                    "id": "app-001",
                    "clientId": "client-abc",
                    "name": "App A",
                    "enabled": true,
                    "createdAt": "2025-01-01T00:00:00Z"
                },
                {
                    "id": "app-002",
                    "clientId": "client-def",
                    "name": "App B",
                    "enabled": false,
                    "createdAt": "2025-02-01T00:00:00Z"
                }
            ]
        });

        Mock::given(method("GET"))
            .and(path("/api/ext/realms/realm-001/client-apps"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&list_response))
            .expect(1)
            .mount(&server)
            .await;

        let result = client.list_client_apps("realm-001").await;
        assert!(
            result.is_ok(),
            "list_client_apps should succeed, got: {:?}",
            result
        );
        let apps = result.unwrap();
        assert_eq!(apps.len(), 2);
        assert_eq!(apps[0].name, "App A");
        assert_eq!(apps[1].name, "App B");
        assert!(apps[0].enabled);
        assert!(!apps[1].enabled);

        server.verify().await;
    }

    #[tokio::test]
    async fn test_get_client_app_success() {
        let server = MockServer::start().await;
        let client = Client::new(server.uri(), "test-api-key".to_string(), None);

        let app_response = json!({
            "id": "app-001",
            "clientId": "client-abc",
            "clientSecret": null,
            "name": "My App",
            "description": "A test app",
            "redirectUris": ["https://example.com/callback"],
            "enabled": true,
            "createdAt": "2025-01-01T00:00:00Z"
        });

        Mock::given(method("GET"))
            .and(path("/api/ext/realms/realm-001/client-apps/app-001"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&app_response))
            .expect(1)
            .mount(&server)
            .await;

        let result = client.get_client_app("realm-001", "app-001").await;
        assert!(
            result.is_ok(),
            "get_client_app should succeed, got: {:?}",
            result
        );
        let app = result.unwrap();
        assert_eq!(app.id, "app-001");
        assert_eq!(app.client_id, "client-abc");
        assert!(app.enabled);

        server.verify().await;
    }

    #[tokio::test]
    async fn test_get_client_app_not_found() {
        let server = MockServer::start().await;
        let client = Client::new(server.uri(), "test-api-key".to_string(), None);

        Mock::given(method("GET"))
            .and(path("/api/ext/realms/realm-001/client-apps/nonexistent"))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&server)
            .await;

        let result = client.get_client_app("realm-001", "nonexistent").await;
        assert!(result.is_err());
        match result.unwrap_err() {
            Error::NotFound(_) => {}
            other => panic!("Expected NotFound, got: {:?}", other),
        }

        server.verify().await;
    }

    // Cross-cutting error tests

    #[tokio::test]
    async fn test_realm_unauthorized() {
        let server = MockServer::start().await;
        let client = Client::new(server.uri(), "test-api-key".to_string(), None);

        Mock::given(method("GET"))
            .and(path("/api/ext/realms"))
            .respond_with(ResponseTemplate::new(401))
            .expect(1)
            .mount(&server)
            .await;

        let result = client.list_realms().await;
        assert!(result.is_err());
        match result.unwrap_err() {
            Error::Unauthorized(_) => {}
            other => panic!("Expected Unauthorized, got: {:?}", other),
        }

        server.verify().await;
    }

    #[tokio::test]
    async fn test_user_forbidden() {
        let server = MockServer::start().await;
        let client = Client::new(server.uri(), "test-api-key".to_string(), None);

        Mock::given(method("GET"))
            .and(path("/api/ext/realms/realm-001/users"))
            .respond_with(ResponseTemplate::new(403))
            .expect(1)
            .mount(&server)
            .await;

        let result = client.list_users("realm-001").await;
        assert!(result.is_err());
        match result.unwrap_err() {
            Error::Forbidden(_) => {}
            other => panic!("Expected Forbidden, got: {:?}", other),
        }

        server.verify().await;
    }

    #[tokio::test]
    async fn test_grant_points_success() {
        let server = MockServer::start().await;
        let client = Client::new(server.uri(), "test-api-key".to_string(), None);

        let user_id = uuid::Uuid::now_v7().to_string();
        let bucket_id = uuid::Uuid::now_v7().to_string();
        let transaction_id = uuid::Uuid::now_v7().to_string();
        let grant_response = json!({
            "transactionId": transaction_id,
            "userId": user_id,
            "bucketId": bucket_id,
            "amount": 100,
            "grantedBalance": 100,
            "balance": 150,
            "expiresAt": null
        });

        Mock::given(method("POST"))
            .and(path("/api/ext/points/realm1/grant"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&grant_response))
            .expect(1)
            .mount(&server)
            .await;

        let result = client
            .grant_points("realm1", &user_id, &bucket_id, 100, "test reason", None)
            .await;
        assert!(
            result.is_ok(),
            "grant_points should succeed, got: {:?}",
            result
        );
        let resp = result.unwrap();
        assert_eq!(resp.amount, 100);
        assert_eq!(resp.balance, 150);
        assert_eq!(resp.granted_balance, 100);
        assert_eq!(resp.bucket_id, bucket_id);
        assert!(resp.expires_at.is_none());

        server.verify().await;
    }

    #[tokio::test]
    async fn test_grant_points_with_validity() {
        let server = MockServer::start().await;
        let client = Client::new(server.uri(), "test-api-key".to_string(), None);

        let user_id = uuid::Uuid::now_v7().to_string();
        let bucket_id = uuid::Uuid::now_v7().to_string();
        let transaction_id = uuid::Uuid::now_v7().to_string();
        let grant_response = json!({
            "transactionId": transaction_id,
            "userId": user_id,
            "bucketId": bucket_id,
            "amount": 200,
            "grantedBalance": 200,
            "balance": 200,
            "expiresAt": "2026-07-01T00:00:00Z"
        });

        Mock::given(method("POST"))
            .and(path("/api/ext/points/realm1/grant"))
            .respond_with(ResponseTemplate::new(200).set_body_json(&grant_response))
            .expect(1)
            .mount(&server)
            .await;

        let result = client
            .grant_points(
                "realm1",
                &user_id,
                &bucket_id,
                200,
                "campaign reward",
                Some(30),
            )
            .await;
        assert!(
            result.is_ok(),
            "grant_points should succeed, got: {:?}",
            result
        );
        let resp = result.unwrap();
        assert_eq!(resp.amount, 200);
        assert_eq!(resp.granted_balance, 200);
        assert_eq!(resp.expires_at, Some("2026-07-01T00:00:00Z".to_string()));

        server.verify().await;
    }

    #[tokio::test]
    async fn test_grant_points_not_found() {
        let server = MockServer::start().await;
        let client = Client::new(server.uri(), "test-api-key".to_string(), None);

        Mock::given(method("POST"))
            .and(path("/api/ext/points/realm1/grant"))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&server)
            .await;

        let result = client
            .grant_points(
                "realm1",
                "nonexistent-user",
                "00000000-0000-0000-0000-000000000000",
                100,
                "test",
                None,
            )
            .await;
        assert!(result.is_err());
        match result.unwrap_err() {
            Error::NotFound(_) => {}
            other => panic!("Expected NotFound, got: {:?}", other),
        }

        server.verify().await;
    }

    #[tokio::test]
    async fn test_get_transaction_success() {
        let server = MockServer::start().await;
        let client = Client::new(server.uri(), "test-api-key".to_string(), None);

        // Wire shape mirrors the api-ext `ExtTransactionResponse`: absent
        // optionals come back as explicit `null`, never omitted.
        let transaction_response = json!({
            "transactionId": "0198e5d2-0000-7000-8000-000000000001",
            "walletId": "wallet-001",
            "userId": "user-001",
            "transactionType": "consume",
            "amount": 100,
            "balanceAfter": 400,
            "description": null,
            "clientAppId": "app-001",
            "subscriptionId": null,
            "externalRefId": null,
            "createdAt": "2025-01-01T00:00:00Z"
        });

        Mock::given(method("GET"))
            .and(path(
                "/api/ext/points/realm1/transactions/0198e5d2-0000-7000-8000-000000000001",
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(&transaction_response))
            .expect(1)
            .mount(&server)
            .await;

        let result = client
            .get_transaction("realm1", "0198e5d2-0000-7000-8000-000000000001")
            .await;
        assert!(
            result.is_ok(),
            "get_transaction should succeed, got: {:?}",
            result
        );
        let tx = result.unwrap();
        assert_eq!(tx.transaction_type, PointsTransactionType::Consume);
        assert_eq!(tx.amount, 100);
        assert_eq!(tx.balance_after, 400);
        assert_eq!(tx.client_app_id, Some("app-001".to_string()));
        assert_eq!(tx.description, None);

        server.verify().await;
    }

    #[tokio::test]
    async fn test_get_transaction_not_found() {
        let server = MockServer::start().await;
        let client = Client::new(server.uri(), "test-api-key".to_string(), None);

        Mock::given(method("GET"))
            .and(path(
                "/api/ext/points/realm1/transactions/00000000-0000-0000-0000-000000000000",
            ))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&server)
            .await;

        let result = client
            .get_transaction("realm1", "00000000-0000-0000-0000-000000000000")
            .await;
        assert!(result.is_err());
        match result.unwrap_err() {
            Error::NotFound(_) => {}
            other => panic!("Expected NotFound, got: {:?}", other),
        }

        server.verify().await;
    }

    #[tokio::test]
    async fn test_remove_org_member_encodes_actor_user_id() {
        let server = MockServer::start().await;
        let client = Client::new(server.uri(), "test-api-key".to_string(), None);

        // '#' would truncate the query into a fragment and '&' would spawn a
        // stray parameter if the actor id were concatenated unencoded.
        Mock::given(method("DELETE"))
            .and(path(
                "/api/ext/realms/realm1/orgs/00000000-0000-0000-0000-000000000001/members/00000000-0000-0000-0000-000000000002",
            ))
            .and(query_param(
                "actorUserId",
                "actor#with&reserved+chars",
            ))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;

        client
            .remove_org_member(
                "realm1",
                "00000000-0000-0000-0000-000000000001",
                "00000000-0000-0000-0000-000000000002",
                Some("actor#with&reserved+chars"),
            )
            .await
            .unwrap();

        server.verify().await;
    }
}
