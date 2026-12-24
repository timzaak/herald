use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Duration, Utc};
use rand::{RngCore, rngs::OsRng};
use redis::AsyncCommands;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use uuid::Uuid;

use crate::redis::RedisConnectionManager;
use herald_domain::authentication::{
    CredentialClass, CredentialScope,
    entities::{
        BrowserAccessTokenData, BrowserRefreshTokenData, BrowserTokenSet, ExternalFamilyIssuance,
        FamilyLifecycle, OpaqueRefreshRotation, ReauthResult, RefreshBinding, RefreshError,
        TargetOperation, UserSessionSummary,
    },
    ports::BrowserTokenService,
};
use herald_domain::client::entities::ClientApp;
use herald_domain::common::entities::app_errors::CoreError;
use herald_domain::user::entities::User;

/// Per-realm OAuth access-token TTL for external MCP resources and for
/// Herald's own MCP credentials alike (900s): external JWT `exp` aligns with
/// the browser-token TTL so the "existing credential survives at most one
/// short validity window after a revoke/disable" story has a single number
/// everywhere.
pub const BROWSER_ACCESS_TOKEN_TTL_SECONDS: u64 = 900;
pub const REAUTH_TTL_SECONDS: u64 = 120;
const AUTHENTICATION_FUNCTION_LIBRARY: &str = "herald_authentication";
const AUTHENTICATION_FUNCTION_CODE: &str = r#"#!lua name=herald_authentication

local function revoke_family_data(family_key, client_key, user_key)
  local raw_family = redis.call('GET', family_key)
  if not raw_family then return end
  local family = cjson.decode(raw_family)
  -- Digest lists are omitted from the family JSON when empty (cjson cannot
  -- round-trip []), so tolerate their absence here — the loops are simply
  -- no-ops for a family with nothing recorded in a list.
  for _, digest in ipairs(family.access_digests or {}) do
    redis.call('DEL', 'bt:at:' .. digest)
  end
  for _, digest in ipairs(family.refresh_digests or {}) do
    local key = 'bt:rt:' .. digest
    local raw = redis.call('GET', key)
    if raw then
      local data = cjson.decode(raw)
      data.revoked = true
      redis.call('SET', key, cjson.encode(data), 'KEEPTTL')
    end
  end
  family.revoked = true
  redis.call('SET', family_key, cjson.encode(family), 'KEEPTTL')
  redis.call('SREM', client_key, family.family_id)
  redis.call('SREM', user_key, family.family_id)
  redis.call('DEL', 'bt:meta:' .. family.family_id)
end

local function browser_token_create_family(keys, args)
  redis.call('SETEX', keys[1], args[1], args[2])
  redis.call('SETEX', keys[2], args[3], args[4])
  redis.call('SETEX', keys[3], args[3], args[5])
  redis.call('SADD', keys[4], args[6])
  redis.call('SADD', keys[5], args[6])
  return 'OK'
end

local function browser_token_refresh(keys, args)
  local raw = redis.call('GET', keys[1])
  if not raw then return 'INVALID' end
  local current = cjson.decode(raw)

  local raw_family = redis.call('GET', keys[2])
  if not raw_family then return 'INVALID' end
  local family = cjson.decode(raw_family)
  if current.successor_digest ~= cjson.null then
    revoke_family_data(keys[2], keys[5], keys[6])
    return 'REUSE'
  end
  if current.revoked or family.revoked or tonumber(args[1]) >= family.absolute_expires_at_ts then
    return 'INVALID'
  end

  current.successor_digest = args[2]
  current.revoked = true
  if redis.call('TTL', keys[1]) <= 0 or redis.call('TTL', keys[2]) <= 0 then
    return 'INVALID'
  end
  redis.call('SET', keys[1], cjson.encode(current), 'KEEPTTL')
  redis.call('SETEX', keys[3], args[3], args[4])
  redis.call('SETEX', keys[4], args[5], args[6])
  table.insert(family.access_digests, args[7])
  table.insert(family.refresh_digests, args[2])
  redis.call('SET', keys[2], cjson.encode(family), 'KEEPTTL')
  return 'OK'
end

local function browser_token_revoke_family(keys, args)
  revoke_family_data(keys[1], keys[2], keys[3])
  return 'OK'
end

-- External-resource family creation: writes the refresh token, family
-- record and the two family indexes but NO `bt:at:` access record — the
-- external credential is an RS256 JWT the api layer signs and returns;
-- Herald itself never consumes it, so it must not be lookup-able on the
-- opaque-token path (audience isolation by construction).
-- keys: [1]=bt:rt:{digest}, [2]=bt:fam:{familyId},
--       [3]=bt:client_fams:{clientAppId}, [4]=bt:user_fams:{userId}
-- args: [1]=refreshTtl, [2]=refreshJson, [3]=familyJson, [4]=familyId
local function browser_token_create_family_external(keys, args)
  redis.call('SETEX', keys[1], args[1], args[2])
  redis.call('SETEX', keys[2], args[1], args[3])
  redis.call('SADD', keys[3], args[4])
  redis.call('SADD', keys[4], args[4])
  return 'OK'
end

-- External-resource refresh rotation: the atomic binding checks of
-- browser_token_refresh_mcp (class/realm/client/audience/generation)
-- minus the access-token write and the access_digests insert — there is
-- no opaque access record to create or track. Reuse detection and family
-- revocation behave exactly like the sibling functions.
-- keys: [1]=old bt:rt, [2]=bt:fam, [3]=new bt:rt,
--       [4]=bt:client_fams, [5]=bt:user_fams
-- args: [1]=nowTs, [2]=newRefreshDigest, [3]=refreshJson, [4]=remainingTtl,
--       [5]=realmId, [6]=clientAppId, [7]=audience, [8]=generation
local function browser_token_refresh_mcp_external(keys, args)
  local raw = redis.call('GET', keys[1])
  if not raw then return 'INVALID' end
  local current = cjson.decode(raw)
  local raw_family = redis.call('GET', keys[2])
  if not raw_family then return 'INVALID' end
  local family = cjson.decode(raw_family)
  if current.successor_digest ~= cjson.null then
    revoke_family_data(keys[2], keys[4], keys[5])
    return 'REUSE'
  end
  if current.revoked or family.revoked or tonumber(args[1]) >= family.absolute_expires_at_ts then
    return 'INVALID'
  end
  if family.credential_class ~= 'mcp' then return 'INVALID' end
  if family.realm_id ~= args[5] then return 'INVALID' end
  if family.client_app_id ~= args[6] then return 'INVALID' end
  if family.audience == cjson.null or family.audience == nil then return 'INVALID' end
  if family.audience ~= args[7] then return 'INVALID' end
  if family.mcp_token_generation == cjson.null or family.mcp_token_generation == nil
      or tonumber(family.mcp_token_generation) ~= tonumber(args[8]) then
    return 'INVALID'
  end

  current.successor_digest = args[2]
  current.revoked = true
  if redis.call('TTL', keys[1]) <= 0 or redis.call('TTL', keys[2]) <= 0 then
    return 'INVALID'
  end
  redis.call('SET', keys[1], cjson.encode(current), 'KEEPTTL')
  redis.call('SETEX', keys[3], args[4], args[3])
  table.insert(family.refresh_digests, args[2])
  redis.call('SET', keys[2], cjson.encode(family), 'KEEPTTL')
  return 'OK'
end

-- Standard MCP refresh: the rotation of browser_token_refresh plus atomic
-- binding checks (credential class, realm, client, audience, generation).
-- The caller re-verifies the bindings against the database first; this
-- function re-checks them against the Redis family record inside the same
-- atomic call, so a disable that raced between the DB read and this write
-- (bumping mcp_token_generation) still fails the refresh closed.
local function browser_token_refresh_mcp(keys, args)
  local raw = redis.call('GET', keys[1])
  if not raw then return 'INVALID' end
  local current = cjson.decode(raw)
  local raw_family = redis.call('GET', keys[2])
  if not raw_family then return 'INVALID' end
  local family = cjson.decode(raw_family)
  if current.successor_digest ~= cjson.null then
    revoke_family_data(keys[2], keys[5], keys[6])
    return 'REUSE'
  end
  if current.revoked or family.revoked or tonumber(args[1]) >= family.absolute_expires_at_ts then
    return 'INVALID'
  end
  if family.credential_class ~= 'mcp' then return 'INVALID' end
  if family.realm_id ~= args[8] then return 'INVALID' end
  if family.client_app_id ~= args[9] then return 'INVALID' end
  if family.audience == cjson.null or family.audience == nil then return 'INVALID' end
  if family.audience ~= args[10] then return 'INVALID' end
  if family.mcp_token_generation == cjson.null or family.mcp_token_generation == nil
      or tonumber(family.mcp_token_generation) ~= tonumber(args[11]) then
    return 'INVALID'
  end

  current.successor_digest = args[2]
  current.revoked = true
  if redis.call('TTL', keys[1]) <= 0 or redis.call('TTL', keys[2]) <= 0 then
    return 'INVALID'
  end
  redis.call('SET', keys[1], cjson.encode(current), 'KEEPTTL')
  redis.call('SETEX', keys[3], args[3], args[4])
  redis.call('SETEX', keys[4], args[5], args[6])
  table.insert(family.access_digests, args[7])
  table.insert(family.refresh_digests, args[2])
  redis.call('SET', keys[2], cjson.encode(family), 'KEEPTTL')
  return 'OK'
end

local function reauth_consume(keys, args)
local raw = redis.call('GET', keys[1])
if not raw then return 'INVALID' end
local ttl = redis.call('PTTL', keys[1])
if ttl <= 0 then return 'INVALID' end
local result = cjson.decode(raw)
if result.realm_id ~= args[1]
    or result.client_app_id ~= args[2]
    or result.user_id ~= args[3] then
  return 'INVALID'
end
if result.consumed then return 'CONSUMED' end
if result.target_operation ~= args[4] then return 'TARGET_MISMATCH' end
result.consumed = true
redis.call('SET', keys[1], cjson.encode(result), 'KEEPTTL')
return 'OK'
end

redis.register_function('browser_token_create_family', browser_token_create_family)
redis.register_function('browser_token_refresh', browser_token_refresh)
redis.register_function('browser_token_revoke_family', browser_token_revoke_family)
redis.register_function('browser_token_refresh_mcp', browser_token_refresh_mcp)
redis.register_function('browser_token_create_family_external', browser_token_create_family_external)
redis.register_function('browser_token_refresh_mcp_external', browser_token_refresh_mcp_external)
redis.register_function('reauth_consume', reauth_consume)
"#;

pub async fn init_authentication_functions(
    redis: &RedisConnectionManager,
) -> Result<(), CoreError> {
    let mut connection = redis.get().await.map_err(|error| {
        CoreError::DatabaseError(format!("Failed to get Redis connection: {error}"))
    })?;
    redis::cmd("FUNCTION")
        .arg("LOAD")
        .arg("REPLACE")
        .arg(AUTHENTICATION_FUNCTION_CODE)
        .query_async::<String>(&mut connection)
        .await
        .map_err(|error| {
            tracing::error!(%error, "Failed to load authentication Redis Function library");
            CoreError::DatabaseError(format!(
                "Failed to load authentication Redis Function library: {error}"
            ))
        })?;
    tracing::info!(
        "Redis Function library '{}' loaded successfully",
        AUTHENTICATION_FUNCTION_LIBRARY
    );
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReauthConsumeError {
    Invalid,
    Consumed,
    TargetMismatch,
}

/// Public read view of a token family's MCP-relevant bindings, returned by
/// [`RedisBrowserTokenService::lookup_refresh_family`] for the standard MCP
/// refresh grant. Values come from the family record in Redis only — never
/// from request parameters.
#[derive(Debug, Clone)]
pub struct McpFamilyContext {
    pub realm_id: String,
    pub client_app_id: Uuid,
    pub credential_class: CredentialClass,
    pub audience: Option<String>,
    pub mcp_token_generation: Option<i64>,
    pub allowed_scopes: HashSet<CredentialScope>,
    /// True exactly for external-resource families (issued by
    /// `create_external_mcp_token_family`): JWT-only access credentials,
    /// entry-whitelisted audience, refresh rechecks the entry state.
    pub external_family: bool,
    /// External-resource families only: the sorted, deduped scope set the
    /// family was issued with. `None`/empty = a scope-less external family
    /// (the `external_family` flag carries the class distinction; a scope
    /// list alone cannot, because an empty list is legitimate).
    pub external_scopes: Option<Vec<String>>,
    /// Registered-client MCP families only: the client_app
    /// `mcp_token_generation` at issuance (so an own-canonical external
    /// client disable-re-enable cannot revive families). `None` for CIMD
    /// families (no client row → no client generation) and browser
    /// families.
    pub client_generation: Option<i64>,
    /// Own-canonical CIMD families only: the https client identity, so the
    /// rotation path can restore it onto the refreshed access record — the
    /// `/mcp` middleware resolves the client identity from there (no
    /// client_app row exists to consult).
    pub cimd_client_id: Option<String>,
}

fn browser_token_digest(token: &str) -> String {
    Sha256::digest(token.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn browser_token_key(prefix: &str, digest: &str) -> String {
    format!("bt:{prefix}:{digest}")
}

fn browser_family_key(family_id: Uuid) -> String {
    format!("bt:fam:{family_id}")
}

fn browser_family_meta_key(family_id: Uuid) -> String {
    format!("bt:meta:{family_id}")
}

fn browser_client_families_key(client_app_id: Uuid) -> String {
    format!("bt:client_fams:{client_app_id}")
}

fn browser_user_families_key(user_id: &str) -> String {
    format!("bt:user_fams:{user_id}")
}

fn generate_opaque_token() -> String {
    let mut bytes = [0_u8; 32];
    OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

/// The frozen scope set that marks a consent-restricted browser family.
/// Consent is enforced purely through this set (no marker column), so
/// scope backfill treats an exact match as "do not widen"; a new consent
/// variant freezing a different set must update this too.
fn consent_restricted_scopes() -> HashSet<CredentialScope> {
    use CredentialScope::*;
    [ProfileRead, DeleteAccount, Logout].into_iter().collect()
}

fn is_consent_restricted_set(scopes: &HashSet<CredentialScope>) -> bool {
    scopes == &consent_restricted_scopes()
}

fn custom_user_ui_scopes() -> HashSet<CredentialScope> {
    use CredentialScope::*;
    [
        FeatureRead,
        ProfileRead,
        ProfileWriteNickname,
        // Self-service user-attribute writes share the third-party portal
        // face; consent-restricted sessions never hold it.
        ProfileWriteAttributes,
        ChangePassword,
        DeleteAccount,
        TotpManage,
        PasskeyManage,
        Logout,
        PointsRead,
        PointsTransactionsRead,
        PurchaseRead,
        PurchaseInitiate,
        PurchaseStatusRead,
        InvoiceRead,
        InvoiceApply,
        SubscriptionRead,
        SubscriptionCancel,
    ]
    .into_iter()
    .collect()
}

fn first_party_scopes() -> HashSet<CredentialScope> {
    use CredentialScope::*;
    [
        FeatureRead,
        ProfileRead,
        ProfileWriteNickname,
        // Self-service user-attribute writes: first-party profile page face.
        ProfileWriteAttributes,
        ChangePassword,
        ChangeEmail,
        DeleteAccount,
        TotpManage,
        PasskeyManage,
        // Phone bind/rebind/unbind is first-party-only by design: it is
        // deliberately absent from `custom_user_ui_scopes()` so restricted
        // consent and third-party portal sessions never hold it.
        PhoneManage,
        Logout,
        PointsRead,
        PointsTransactionsRead,
        PurchaseRead,
        PurchaseInitiate,
        PurchaseStatusRead,
        InvoiceRead,
        InvoiceApply,
        SubscriptionRead,
        SubscriptionCancel,
    ]
    .into_iter()
    .collect()
}

fn ensure_mcp_only_scopes(scopes: &HashSet<CredentialScope>) -> Result<(), CoreError> {
    if scopes.iter().any(|scope| {
        !matches!(
            scope,
            CredentialScope::McpProfileRead
                | CredentialScope::McpPointsRead
                | CredentialScope::McpTransactionsRead
                | CredentialScope::McpSubscriptionsRead
        )
    }) {
        return Err(CoreError::BadRequest(
            "MCP token families only carry the four mcp read scopes".to_string(),
        ));
    }
    Ok(())
}

pub struct RedisReauthStore {
    manager: RedisConnectionManager,
}

impl RedisReauthStore {
    pub fn new(manager: RedisConnectionManager) -> Self {
        Self { manager }
    }

    fn key(token: &str) -> String {
        format!("reauth:{}", browser_token_digest(token))
    }

    pub async fn issue(&self, result: ReauthResult) -> Result<String, CoreError> {
        self.issue_with_ttl(result, REAUTH_TTL_SECONDS).await
    }

    /// Issue a reauth ticket with an explicit Redis TTL.
    ///
    /// Production callers always pair `expires_at` with the same TTL via
    /// `issue`. Exposing a TTL override lets test fixtures plant a ticket that
    /// is already past its Redis expiry window without lying about the
    /// business `expires_at` (which the Lua consume path does not read).
    pub async fn issue_with_ttl(
        &self,
        result: ReauthResult,
        ttl_seconds: u64,
    ) -> Result<String, CoreError> {
        let token = generate_opaque_token();
        let mut connection = self.manager.get().await.map_err(|error| {
            CoreError::InternalServerError(format!("Redis connection error: {error}"))
        })?;
        let _: () = connection
            .set_ex(
                Self::key(&token),
                serde_json::to_string(&result)?,
                ttl_seconds,
            )
            .await?;
        Ok(token)
    }

    pub async fn consume(
        &self,
        token: &str,
        realm_id: &str,
        client_app_id: Uuid,
        user_id: &str,
        target: TargetOperation,
    ) -> Result<Result<(), ReauthConsumeError>, CoreError> {
        let mut connection = self.manager.get().await.map_err(|error| {
            CoreError::InternalServerError(format!("Redis connection error: {error}"))
        })?;
        let result: String = redis::cmd("FCALL")
            .arg("reauth_consume")
            .arg(1)
            .arg(Self::key(token))
            .arg(realm_id)
            .arg(client_app_id.to_string())
            .arg(user_id)
            .arg(target.as_str())
            .query_async(&mut connection)
            .await?;
        Ok(match result.as_str() {
            "OK" => Ok(()),
            "CONSUMED" => Err(ReauthConsumeError::Consumed),
            "TARGET_MISMATCH" => Err(ReauthConsumeError::TargetMismatch),
            _ => Err(ReauthConsumeError::Invalid),
        })
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct BrowserTokenFamilyData {
    family_id: Uuid,
    realm_id: String,
    client_app_id: Uuid,
    user_id: String,
    credential_class: CredentialClass,
    /// Carries `CredentialScope::Openid` when the exchange that created this
    /// family requested `openid`; copied onto every refreshed access token
    /// via `allowed_scopes`.
    #[serde(default, skip_serializing_if = "HashSet::is_empty")]
    allowed_scopes: HashSet<CredentialScope>,
    /// RFC 8707 audience; `Some` only on `CredentialClass::Mcp` families.
    /// `#[serde(default)]`: families written before the MCP layer carry no
    /// key and must keep parsing (as browser credentials).
    #[serde(default)]
    audience: Option<String>,
    /// MCP disable generation the family was issued under. `Some` only on
    /// MCP families; a value stale vs the client_app row means the client
    /// was disabled and every credential of this family is dead.
    #[serde(default)]
    mcp_token_generation: Option<i64>,
    /// True exactly for external-resource families. The rotation Lua
    /// re-encodes this record through cjson, and cjson cannot round-trip
    /// empty JSON arrays (`[]` comes back as `{}`) — so every collection
    /// below is omitted when empty and defaulted when absent, and the
    /// external class distinction rides this bool instead of
    /// `external_scopes`'s presence (a scope-less external family is
    /// legitimate).
    #[serde(default, skip_serializing_if = "is_false")]
    external_family: bool,
    /// External-resource families: the sorted, deduped scope set issued to
    /// the family. Absent = browser/own-canonical families, or a scope-less
    /// external family (distinguished by `external_family`).
    #[serde(default, skip_serializing_if = "scope_list_empty")]
    external_scopes: Option<Vec<String>>,
    /// Registered-client MCP families: the client_app generation at
    /// issuance. `#[serde(default)]` per the same back-compat rule.
    #[serde(default)]
    client_generation: Option<i64>,
    /// CIMD https client identity, carried by own-canonical CIMD families
    /// so the rotation path can restore it onto every refreshed access
    /// record: the identity lives nowhere else once the creation-time
    /// access token expires (no client_app row, and the refresh record
    /// never held it). `#[serde(default)]`: families written before the field
    /// existed carry no key and must keep parsing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cimd_client_id: Option<String>,
    absolute_expires_at_ts: i64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    access_digests: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    refresh_digests: Vec<String>,
    revoked: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn scope_list_empty(value: &Option<Vec<String>>) -> bool {
    value.as_ref().is_none_or(|scopes| scopes.is_empty())
}

// Session metadata index payload, stored at `bt:meta:{familyId}`. Written at
// login independently of the family record so that session listing (admin) and
// token verification (hot path) stay decoupled.
// Carries only the listing-only display fields the family record does not.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct BrowserTokenFamilyMeta {
    client_app_name: Option<String>,
    user_agent: Option<String>,
    client_ip: Option<String>,
    created_at: i64,
}

pub struct RedisBrowserTokenService {
    manager: RedisConnectionManager,
}

impl RedisBrowserTokenService {
    pub fn new(manager: RedisConnectionManager) -> Self {
        Self { manager }
    }

    async fn get_connection(&self) -> Result<redis::aio::ConnectionManager, CoreError> {
        self.manager.get().await.map_err(|error| {
            tracing::error!(%error, "Failed to get Redis connection for browser tokens");
            CoreError::InternalServerError(format!("Redis connection error: {error}"))
        })
    }

    /// Read and parse a family's `bt:meta` record. `Ok(None)` when the record
    /// is absent (legacy pre-index families or a failed best-effort write at
    /// login); malformed JSON is a hard error for both readers.
    async fn read_family_meta(
        connection: &mut redis::aio::ConnectionManager,
        family_id: Uuid,
    ) -> Result<Option<BrowserTokenFamilyMeta>, CoreError> {
        let meta_raw: Option<String> = connection.get(browser_family_meta_key(family_id)).await?;
        match meta_raw {
            Some(json) => serde_json::from_str(&json)
                .map_err(|error| {
                    CoreError::InternalServerError(format!(
                        "Invalid session metadata for family {family_id}: {error}"
                    ))
                })
                .map(Some),
            None => Ok(None),
        }
    }

    /// The frozen scope set that marks a consent-restricted browser family
    /// (see create_consent_restricted_token_family). Consent is enforced
    /// purely through this set — there is no separate marker column — so
    /// scope backfill treats an exact match as "do not widen". If a future
    /// consent variant freezes a different set, update it there AND here.
    /// Issue a browser family that can only inspect reauthentication factors,
    /// delete the account, or log out. This is used after valid credentials
    /// when legal consent blocks a normal session: refusal must not grant
    /// application access, but it must not strand the user's deletion right.
    pub async fn create_consent_restricted_token_family(
        &self,
        user: &User,
        client_app: &ClientApp,
        user_agent: Option<String>,
        client_ip: Option<String>,
    ) -> Result<BrowserTokenSet, CoreError> {
        self.create_family(
            user.realm_id.clone(),
            user.id.to_string(),
            client_app.id,
            CredentialClass::CustomUserUi,
            consent_restricted_scopes(),
            None,
            None,
            client_app.browser_refresh_absolute_ttl_seconds as u64,
            Some(client_app.name.clone()),
            user_agent,
            client_ip,
            // CIMD client identities ride only the external/CIMD family
            // creators below; every registered-client family has none.
            None,
        )
        .await
    }

    async fn create_family(
        &self,
        realm_id: String,
        user_id: String,
        client_app_id: Uuid,
        credential_class: CredentialClass,
        allowed_scopes: HashSet<CredentialScope>,
        audience: Option<String>,
        mcp_token_generation: Option<i64>,
        refresh_absolute_ttl_seconds: u64,
        client_app_name: Option<String>,
        user_agent: Option<String>,
        client_ip: Option<String>,
        cimd_client_id: Option<String>,
    ) -> Result<BrowserTokenSet, CoreError> {
        let now = Utc::now();
        let family_id = Uuid::now_v7();
        let absolute_expires_at = now
            .checked_add_signed(Duration::seconds(refresh_absolute_ttl_seconds as i64))
            .expect("TTL offsets are far inside the DateTime range");
        let access_expires_at = now
            .checked_add_signed(Duration::seconds(BROWSER_ACCESS_TOKEN_TTL_SECONDS as i64))
            .expect("TTL offsets are far inside the DateTime range");
        let access_token = generate_opaque_token();
        let refresh_token = generate_opaque_token();
        let access_digest = browser_token_digest(&access_token);
        let refresh_digest = browser_token_digest(&refresh_token);

        let access_data = BrowserAccessTokenData {
            realm_id: realm_id.clone(),
            client_app_id,
            user_id: user_id.clone(),
            family_id,
            credential_class,
            allowed_scopes: allowed_scopes.clone(),
            audience: audience.clone(),
            mcp_token_generation,
            cimd_client_id: cimd_client_id.clone(),
            expires_at: access_expires_at,
        };
        let refresh_data = BrowserRefreshTokenData {
            realm_id: realm_id.clone(),
            client_app_id,
            user_id: user_id.clone(),
            family_id,
            successor_digest: None,
            expires_at: absolute_expires_at,
            absolute_expires_at,
            revoked: false,
        };
        let family_data = BrowserTokenFamilyData {
            family_id,
            realm_id,
            client_app_id,
            user_id: user_id.clone(),
            credential_class,
            allowed_scopes,
            audience,
            mcp_token_generation,
            external_family: false,
            external_scopes: None,
            client_generation: None,
            cimd_client_id,
            absolute_expires_at_ts: absolute_expires_at.timestamp(),
            access_digests: vec![access_digest.clone()],
            refresh_digests: vec![refresh_digest.clone()],
            revoked: false,
        };
        let meta = BrowserTokenFamilyMeta {
            client_app_name,
            user_agent,
            client_ip,
            created_at: now.timestamp(),
        };

        let mut connection = self.get_connection().await?;
        let result: String = redis::cmd("FCALL")
            .arg("browser_token_create_family")
            .arg(5)
            .arg(browser_token_key("at", &access_digest))
            .arg(browser_token_key("rt", &refresh_digest))
            .arg(browser_family_key(family_id))
            .arg(browser_client_families_key(client_app_id))
            .arg(browser_user_families_key(&user_id))
            .arg(BROWSER_ACCESS_TOKEN_TTL_SECONDS)
            .arg(serde_json::to_string(&access_data)?)
            .arg(refresh_absolute_ttl_seconds)
            .arg(serde_json::to_string(&refresh_data)?)
            .arg(serde_json::to_string(&family_data)?)
            .arg(family_id.to_string())
            .query_async(&mut connection)
            .await?;
        if result != "OK" {
            return Err(CoreError::InternalServerError(
                "Browser token family creation failed".to_string(),
            ));
        }

        // Session metadata index. Stored
        // independently of the family record so the token-verification hot path
        // stays untouched. Best-effort: the family record is already committed
        // (FCALL returned OK) and is authoritative for auth; meta is auxiliary
        // for session listing. A failure here must not break login (which would
        // orphan the just-created family on caller retry) — listing tolerates
        // missing meta (legacy families → None fields).
        Self::write_family_meta_best_effort(
            &mut connection,
            family_id,
            &meta,
            refresh_absolute_ttl_seconds,
            "browser token family",
        )
        .await?;

        Ok(BrowserTokenSet {
            access_token,
            refresh_token,
            expires_in: BROWSER_ACCESS_TOKEN_TTL_SECONDS,
            refresh_expires_in: refresh_absolute_ttl_seconds,
            token_type: "Bearer".to_string(),
        })
    }

    /// Best-effort session-metadata write shared by both family creators:
    /// the family record is already committed (FCALL returned OK) and is
    /// authoritative for auth; a meta failure only degrades session listing
    /// (legacy families → None fields), never the issuance itself.
    async fn write_family_meta_best_effort(
        connection: &mut redis::aio::ConnectionManager,
        family_id: Uuid,
        meta: &BrowserTokenFamilyMeta,
        ttl_seconds: u64,
        family_kind: &str,
    ) -> Result<(), CoreError> {
        if let Err(error) = connection
            .set_ex::<_, _, ()>(
                browser_family_meta_key(family_id),
                serde_json::to_string(meta)?,
                ttl_seconds,
            )
            .await
        {
            tracing::warn!(
                %error,
                family_id = %family_id,
                "Failed to write {family_kind} session metadata; \
                 issuance proceeds with missing meta"
            );
        }
        Ok(())
    }

    /// Mint the browser-token family for the OAuth authorization-code
    /// exchange. Unlike the login-side family creators (trait surface), the
    /// exchange knows whether the flow carried the `openid` scope: an
    /// openid-consented flow carries `CredentialScope::Openid` in its scope
    /// set — onto the family and every access token refreshed from it — so
    /// the OIDC userinfo endpoint can enforce OIDC Core §5.3.1 (identity
    /// claims only for openid-consented credentials).
    pub async fn create_oauth_token_family(
        &self,
        user: &User,
        client_app: &ClientApp,
        user_agent: Option<String>,
        client_ip: Option<String>,
        openid_requested: bool,
    ) -> Result<BrowserTokenSet, CoreError> {
        let (credential_class, mut scopes) = if client_app.is_first_party {
            (CredentialClass::FirstParty, first_party_scopes())
        } else {
            (CredentialClass::CustomUserUi, custom_user_ui_scopes())
        };
        if openid_requested {
            scopes.insert(CredentialScope::Openid);
        }
        self.create_family(
            user.realm_id.clone(),
            user.id.to_string(),
            client_app.id,
            credential_class,
            scopes,
            None,
            None,
            client_app.browser_refresh_absolute_ttl_seconds as u64,
            Some(client_app.name.clone()),
            user_agent,
            client_ip,
            None,
        )
        .await
    }

    /// Mint the token family for an MCP authorization-code exchange
    /// (or the initial issuance of any MCP credential). The credential is
    /// bound to the canonical MCP resource (`audience`) and to the client's
    /// current `mcp_token_generation`; both ride on the family and every
    /// access token refreshed from it.
    /// MCP families carry only the four read scopes — the whitelist both
    /// the registered-client and the CIMD family creators enforce, so the
    /// preset and CIMD paths can never diverge on what they accept.
    pub async fn create_mcp_token_family(
        &self,
        user: &User,
        client_app: &ClientApp,
        audience: &str,
        scopes: HashSet<CredentialScope>,
        user_agent: Option<String>,
        client_ip: Option<String>,
    ) -> Result<BrowserTokenSet, CoreError> {
        ensure_mcp_only_scopes(&scopes)?;
        self.create_family(
            user.realm_id.clone(),
            user.id.to_string(),
            client_app.id,
            CredentialClass::Mcp,
            scopes,
            Some(audience.to_string()),
            Some(client_app.mcp_token_generation),
            client_app.browser_refresh_absolute_ttl_seconds as u64,
            Some(client_app.name.clone()),
            user_agent,
            client_ip,
            None,
        )
        .await
    }

    async fn refresh_inner(&self, refresh_token: &str) -> Result<BrowserTokenSet, RefreshError> {
        let old_digest = browser_token_digest(refresh_token);
        let old_key = browser_token_key("rt", &old_digest);
        let mut connection = self.get_connection().await.map_err(|error| {
            tracing::error!(%error, "Browser token refresh could not connect to Redis");
            RefreshError::Invalid
        })?;
        let raw: Option<String> = connection.get(&old_key).await.map_err(|error| {
            tracing::error!(%error, "Browser refresh token lookup failed");
            RefreshError::Invalid
        })?;
        let current: BrowserRefreshTokenData = serde_json::from_str(
            raw.as_deref().ok_or(RefreshError::Invalid)?,
        )
        .map_err(|error| {
            tracing::error!(%error, "Stored browser refresh token is invalid");
            RefreshError::Invalid
        })?;
        let family_raw: Option<String> = connection
            .get(browser_family_key(current.family_id))
            .await
            .map_err(|error| {
                tracing::error!(%error, "Browser token family lookup failed");
                RefreshError::Invalid
            })?;
        let family: BrowserTokenFamilyData = serde_json::from_str(
            family_raw.as_deref().ok_or(RefreshError::Invalid)?,
        )
        .map_err(|error| {
            tracing::error!(%error, "Stored browser token family is invalid");
            RefreshError::Invalid
        })?;

        // The browser refresh endpoint is browser-only by contract: an MCP
        // refresh token presented here is simply invalid, and never rotates
        // (the standard MCP refresh grant is the only rotation path for MCP
        // families — see refresh_mcp).
        if family.credential_class == CredentialClass::Mcp {
            tracing::warn!(
                family_id = %current.family_id,
                "MCP refresh token presented to the browser refresh path"
            );
            return Err(RefreshError::Invalid);
        }

        let now = Utc::now();
        let remaining = current
            .absolute_expires_at
            .signed_duration_since(now)
            .num_seconds();
        if remaining <= 0 {
            return Err(RefreshError::Invalid);
        }
        let access_ttl = BROWSER_ACCESS_TOKEN_TTL_SECONDS.min(remaining as u64);
        let access_token = generate_opaque_token();
        let next_refresh_token = generate_opaque_token();
        let access_digest = browser_token_digest(&access_token);
        let refresh_digest = browser_token_digest(&next_refresh_token);
        let access_data = BrowserAccessTokenData {
            realm_id: current.realm_id.clone(),
            client_app_id: current.client_app_id,
            user_id: current.user_id.clone(),
            family_id: current.family_id,
            credential_class: family.credential_class,
            // Backfill scopes added by later releases (e.g.
            // ProfileWriteAttributes): the family record froze its scope set
            // at creation, so pre-upgrade sessions would 403 on the new
            // endpoints until they re-logged-in. Union with the current
            // server-curated set — strictly additive, never per-client.
            // Consent-restricted families are exempt: their frozen set IS
            // the consent boundary ("refusal must not grant application
            // access"), so backfilling would trade it for the full portal
            // scope list on the very first refresh.
            allowed_scopes: {
                let mut scopes = family.allowed_scopes;
                if !is_consent_restricted_set(&scopes) {
                    scopes.extend(custom_user_ui_scopes());
                }
                scopes
            },
            audience: family.audience,
            mcp_token_generation: family.mcp_token_generation,
            cimd_client_id: None,
            expires_at: now
                .checked_add_signed(Duration::seconds(access_ttl as i64))
                .expect("TTL offsets are far inside the DateTime range"),
        };
        let next_refresh_data = BrowserRefreshTokenData {
            successor_digest: None,
            expires_at: current.absolute_expires_at,
            revoked: false,
            ..current.clone()
        };

        let result: String = redis::cmd("FCALL")
            .arg("browser_token_refresh")
            .arg(6)
            .arg(&old_key)
            .arg(browser_family_key(current.family_id))
            .arg(browser_token_key("at", &access_digest))
            .arg(browser_token_key("rt", &refresh_digest))
            .arg(browser_client_families_key(current.client_app_id))
            .arg(browser_user_families_key(&current.user_id))
            .arg(now.timestamp())
            .arg(&refresh_digest)
            .arg(access_ttl)
            .arg(serde_json::to_string(&access_data).map_err(|_| RefreshError::Invalid)?)
            .arg(remaining as u64)
            .arg(serde_json::to_string(&next_refresh_data).map_err(|_| RefreshError::Invalid)?)
            .arg(&access_digest)
            .query_async(&mut connection)
            .await
            .map_err(|error| {
                tracing::error!(%error, "Browser token rotation function failed");
                RefreshError::Invalid
            })?;

        match result.as_str() {
            "OK" => Ok(BrowserTokenSet {
                access_token,
                refresh_token: next_refresh_token,
                expires_in: access_ttl,
                refresh_expires_in: remaining as u64,
                token_type: "Bearer".to_string(),
            }),
            "REUSE" => Err(RefreshError::ReuseDetected),
            _ => Err(RefreshError::Invalid),
        }
    }

    /// Read a refresh token's stored record WITHOUT rotating or revoking
    /// anything. The standard MCP refresh grant uses this to inspect the
    /// token's family bindings (realm/client/audience/generation) and
    /// re-verify them against the database before the atomic rotation.
    /// Returns `Ok(None)` when the token is unknown.
    pub async fn lookup_refresh_context(
        &self,
        refresh_token: &str,
    ) -> Result<Option<BrowserRefreshTokenData>, CoreError> {
        let digest = browser_token_digest(refresh_token);
        let mut connection = self.get_connection().await?;
        let raw: Option<String> = connection.get(browser_token_key("rt", &digest)).await?;
        match raw {
            Some(json) => Ok(Some(serde_json::from_str(&json)?)),
            None => Ok(None),
        }
    }

    /// Read the family record a refresh token belongs to (no rotation). Used
    /// by the MCP refresh grant to re-derive the trusted audience/generation
    /// bindings before rotation; every binding the caller does not already
    /// know comes from here, never from client parameters. Returns `None`
    /// when the family record is gone.
    pub async fn lookup_refresh_family(
        &self,
        family_id: Uuid,
    ) -> Result<Option<McpFamilyContext>, CoreError> {
        let mut connection = self.get_connection().await?;
        let raw: Option<String> = connection.get(browser_family_key(family_id)).await?;
        let Some(json) = raw else {
            return Ok(None);
        };
        let family: BrowserTokenFamilyData = serde_json::from_str(&json)?;
        Ok(Some(McpFamilyContext {
            realm_id: family.realm_id,
            client_app_id: family.client_app_id,
            credential_class: family.credential_class,
            audience: family.audience,
            mcp_token_generation: family.mcp_token_generation,
            allowed_scopes: family.allowed_scopes,
            external_family: family.external_family,
            external_scopes: family.external_scopes,
            client_generation: family.client_generation,
            cimd_client_id: family.cimd_client_id,
        }))
    }

    /// Standard OAuth refresh grant for an MCP token family. The caller has
    /// already re-verified the binding against the database; this runs the
    /// atomic rotation whose Lua half re-checks class/realm/client/audience/
    /// generation before writing any key. Reuse detection revokes the family
    /// exactly like the browser path. The caller supplies the refresh-token
    /// and family records it already loaded for its DB re-checks — re-reading
    /// them here would double the Redis round-trips for nothing, since the
    /// Lua half re-verifies against the live keys anyway.
    pub async fn refresh_mcp(
        &self,
        refresh_token: &str,
        current: &BrowserRefreshTokenData,
        family: &McpFamilyContext,
        binding: &RefreshBinding,
    ) -> Result<BrowserTokenSet, RefreshError> {
        let old_digest = browser_token_digest(refresh_token);
        let old_key = browser_token_key("rt", &old_digest);
        let mut connection = self.get_connection().await.map_err(|error| {
            tracing::error!(%error, "MCP token refresh could not connect to Redis");
            RefreshError::Invalid
        })?;
        // The family record is the trusted source for the new access token's
        // scope set and for the audience/generation the rotation re-checks;
        // request parameters never contribute.
        if family.credential_class != CredentialClass::Mcp {
            return Err(RefreshError::Invalid);
        }
        let family_audience = family.audience.clone().ok_or(RefreshError::Invalid)?;
        let family_generation = family.mcp_token_generation.ok_or(RefreshError::Invalid)?;

        let now = Utc::now();
        let remaining = current
            .absolute_expires_at
            .signed_duration_since(now)
            .num_seconds();
        if remaining <= 0 {
            return Err(RefreshError::Invalid);
        }
        let access_ttl = BROWSER_ACCESS_TOKEN_TTL_SECONDS.min(remaining as u64);
        let access_token = generate_opaque_token();
        let next_refresh_token = generate_opaque_token();
        let access_digest = browser_token_digest(&access_token);
        let refresh_digest = browser_token_digest(&next_refresh_token);
        let access_data = BrowserAccessTokenData {
            realm_id: current.realm_id.clone(),
            client_app_id: current.client_app_id,
            user_id: current.user_id.clone(),
            family_id: current.family_id,
            credential_class: CredentialClass::Mcp,
            // MCP families never backfill: the creation-time guard
            // (create_mcp_token_family) rejects anything beyond the four
            // mcp read scopes, and the family record is the trusted scope
            // source for the refreshed access token — widening here would
            // hand browser capabilities to a credential class that by
            // definition never holds them.
            allowed_scopes: family.allowed_scopes.clone(),
            audience: Some(family_audience.clone()),
            mcp_token_generation: Some(family_generation),
            // Restored from the family record: the CIMD identity lives on
            // the family (written at creation), and the refreshed access
            // token is what the /mcp middleware reads it from — dropping
            // it here would 401 every refreshed CIMD credential (there is
            // no client_app row to fall back to).
            cimd_client_id: family.cimd_client_id.clone(),
            expires_at: now
                .checked_add_signed(Duration::seconds(access_ttl as i64))
                .expect("TTL offsets are far inside the DateTime range"),
        };
        let next_refresh_data = BrowserRefreshTokenData {
            successor_digest: None,
            expires_at: current.absolute_expires_at,
            revoked: false,
            ..current.clone()
        };

        let result: String = redis::cmd("FCALL")
            .arg("browser_token_refresh_mcp")
            .arg(6)
            .arg(&old_key)
            .arg(browser_family_key(current.family_id))
            .arg(browser_token_key("at", &access_digest))
            .arg(browser_token_key("rt", &refresh_digest))
            .arg(browser_client_families_key(current.client_app_id))
            .arg(browser_user_families_key(&current.user_id))
            .arg(now.timestamp())
            .arg(&refresh_digest)
            .arg(access_ttl)
            .arg(serde_json::to_string(&access_data).map_err(|_| RefreshError::Invalid)?)
            .arg(remaining as u64)
            .arg(serde_json::to_string(&next_refresh_data).map_err(|_| RefreshError::Invalid)?)
            .arg(&access_digest)
            .arg(&binding.realm_id)
            .arg(binding.client_app_id.to_string())
            .arg(&binding.audience)
            .arg(binding.mcp_token_generation.to_string())
            .query_async(&mut connection)
            .await
            .map_err(|error| {
                tracing::error!(%error, "MCP token rotation function failed");
                RefreshError::Invalid
            })?;

        match result.as_str() {
            "OK" => Ok(BrowserTokenSet {
                access_token,
                refresh_token: next_refresh_token,
                expires_in: access_ttl,
                refresh_expires_in: remaining as u64,
                token_type: "Bearer".to_string(),
            }),
            "REUSE" => Err(RefreshError::ReuseDetected),
            _ => Err(RefreshError::Invalid),
        }
    }

    /// Mint the opaque own-canonical MCP family for a CIMD client.
    /// Identical credential mechanics to [`Self::create_mcp_token_family`]
    /// — opaque access token on `bt:at:`, audience = the realm's canonical
    /// resource — except there is no `client_app` row: the family key uses
    /// the deterministic derived UUID and the access record carries the
    /// CIMD https identity so the `/mcp` middleware can resolve the client.
    /// The generation slot is frozen at 0 (CIMD clients have no
    /// administrable kill switch; their control points are user status and
    /// the family lifecycle), and the refresh TTL matches the preset client.
    #[allow(clippy::too_many_arguments)]
    pub async fn create_mcp_token_family_for(
        &self,
        user: &User,
        client_app_id: Uuid,
        client_name: Option<String>,
        cimd_client_id: String,
        audience: &str,
        scopes: HashSet<CredentialScope>,
        user_agent: Option<String>,
        client_ip: Option<String>,
    ) -> Result<BrowserTokenSet, CoreError> {
        ensure_mcp_only_scopes(&scopes)?;
        self.create_family(
            user.realm_id.clone(),
            user.id.to_string(),
            client_app_id,
            CredentialClass::Mcp,
            scopes,
            Some(audience.to_string()),
            // CIMD families carry no client generation: there is no row to
            // disable, and refresh re-checks skip the client lookup.
            Some(0),
            // Matches `seed_mcp_client_app`'s refresh TTL so a CIMD
            // long-lived session lives exactly as long as a preset-client
            // one.
            2_592_000,
            client_name,
            user_agent,
            client_ip,
            Some(cimd_client_id),
        )
        .await
    }

    /// Mint an external-resource token family: rotating opaque refresh side
    /// exactly like every other family, but NO
    /// `bt:at:` access record — the caller signs the RS256 JWT itself and
    /// returns it to the external server, which verifies it locally against
    /// JWKS. The family freezes the whitelist entry's `generation` (the
    /// entry's kill switch) and, for registered clients, the client's
    /// `mcp_token_generation` so a client disable-re-enable cannot revive
    /// families. `external_scopes` rides the family so every refresh can
    /// re-derive the intersection with the entry's current scopes.
    #[allow(clippy::too_many_arguments)]
    pub async fn create_external_mcp_token_family(
        &self,
        user: &User,
        client_app_id: Uuid,
        client_name: Option<String>,
        audience: &str,
        external_scopes: Vec<String>,
        entry_generation: i64,
        client_generation: Option<i64>,
        user_agent: Option<String>,
        client_ip: Option<String>,
    ) -> Result<ExternalFamilyIssuance, CoreError> {
        let now = Utc::now();
        let family_id = Uuid::now_v7();
        // External families use the preset-client refresh TTL: the entry
        // whitelist carries no per-entry TTL knob and CIMD clients already
        // anchor to this value.
        let refresh_absolute_ttl_seconds: u64 = 2_592_000;
        let absolute_expires_at = now
            .checked_add_signed(Duration::seconds(refresh_absolute_ttl_seconds as i64))
            .expect("TTL offsets are far inside the DateTime range");
        let refresh_token = generate_opaque_token();
        let refresh_digest = browser_token_digest(&refresh_token);

        // Sorted + deduped once here so every later consumer (scope
        // intersection, JWT scope string) sees one canonical order.
        let mut scopes = external_scopes;
        scopes.sort();
        scopes.dedup();
        let realm_id = user.realm_id.clone();
        let user_id = user.id.to_string();
        let refresh_data = BrowserRefreshTokenData {
            realm_id: realm_id.clone(),
            client_app_id,
            user_id: user_id.clone(),
            family_id,
            successor_digest: None,
            expires_at: absolute_expires_at,
            absolute_expires_at,
            revoked: false,
        };
        let family_data = BrowserTokenFamilyData {
            family_id,
            realm_id,
            client_app_id,
            user_id: user_id.clone(),
            credential_class: CredentialClass::Mcp,
            // Browser scopes are meaningless on an external family; the
            // authoritative set lives in `external_scopes`.
            allowed_scopes: HashSet::new(),
            audience: Some(audience.to_string()),
            mcp_token_generation: Some(entry_generation),
            external_family: true,
            external_scopes: Some(scopes),
            client_generation,
            // External families mint JWT access credentials (no bt:at:
            // records, so no identity to restore at rotation) — the CIMD
            // identity rides the JWT claims instead.
            cimd_client_id: None,
            absolute_expires_at_ts: absolute_expires_at.timestamp(),
            // No opaque access records exist for this family — the JWT the
            // caller mints is deliberately never written to Redis.
            access_digests: Vec::new(),
            refresh_digests: vec![refresh_digest.clone()],
            revoked: false,
        };

        let mut connection = self.get_connection().await?;
        let result: String = redis::cmd("FCALL")
            .arg("browser_token_create_family_external")
            .arg(4)
            .arg(browser_token_key("rt", &refresh_digest))
            .arg(browser_family_key(family_id))
            .arg(browser_client_families_key(client_app_id))
            .arg(browser_user_families_key(&user_id))
            .arg(refresh_absolute_ttl_seconds)
            .arg(serde_json::to_string(&refresh_data)?)
            .arg(serde_json::to_string(&family_data)?)
            .arg(family_id.to_string())
            .query_async(&mut connection)
            .await?;
        if result != "OK" {
            return Err(CoreError::InternalServerError(
                "External MCP token family creation failed".to_string(),
            ));
        }

        // Session metadata, best-effort — same contract as create_family:
        // the family record is already committed and authoritative; a meta
        // failure only degrades session listing.
        let meta = BrowserTokenFamilyMeta {
            client_app_name: client_name,
            user_agent,
            client_ip,
            created_at: now.timestamp(),
        };
        Self::write_family_meta_best_effort(
            &mut connection,
            family_id,
            &meta,
            refresh_absolute_ttl_seconds,
            "external MCP token family",
        )
        .await?;

        Ok(ExternalFamilyIssuance {
            refresh_token,
            refresh_expires_in: refresh_absolute_ttl_seconds,
        })
    }

    /// Rotate an external-resource family's refresh token. Atomic Lua
    /// re-checks class/realm/client/audience/entry-generation and
    /// rotates WITHOUT creating an access record; the caller mints the next
    /// JWT from the scope intersection it computed. Reuse detection revokes
    /// the family exactly like the opaque paths.
    pub async fn refresh_external_mcp(
        &self,
        refresh_token: &str,
        current: &BrowserRefreshTokenData,
        family: &McpFamilyContext,
        binding: &RefreshBinding,
    ) -> Result<OpaqueRefreshRotation, RefreshError> {
        let old_digest = browser_token_digest(refresh_token);
        let old_key = browser_token_key("rt", &old_digest);
        let mut connection = self.get_connection().await.map_err(|error| {
            tracing::error!(%error, "External MCP token refresh could not connect to Redis");
            RefreshError::Invalid
        })?;
        if family.credential_class != CredentialClass::Mcp {
            return Err(RefreshError::Invalid);
        }
        if family.audience.is_none() || family.mcp_token_generation.is_none() {
            return Err(RefreshError::Invalid);
        }

        let now = Utc::now();
        let remaining = current
            .absolute_expires_at
            .signed_duration_since(now)
            .num_seconds();
        if remaining <= 0 {
            return Err(RefreshError::Invalid);
        }
        let next_refresh_token = generate_opaque_token();
        let refresh_digest = browser_token_digest(&next_refresh_token);
        let next_refresh_data = BrowserRefreshTokenData {
            successor_digest: None,
            expires_at: current.absolute_expires_at,
            revoked: false,
            ..current.clone()
        };

        let result: String = redis::cmd("FCALL")
            .arg("browser_token_refresh_mcp_external")
            .arg(5)
            .arg(&old_key)
            .arg(browser_family_key(current.family_id))
            .arg(browser_token_key("rt", &refresh_digest))
            .arg(browser_client_families_key(current.client_app_id))
            .arg(browser_user_families_key(&current.user_id))
            .arg(now.timestamp())
            .arg(&refresh_digest)
            .arg(serde_json::to_string(&next_refresh_data).map_err(|_| RefreshError::Invalid)?)
            .arg(remaining)
            .arg(&binding.realm_id)
            .arg(binding.client_app_id.to_string())
            .arg(&binding.audience)
            .arg(binding.mcp_token_generation.to_string())
            .query_async(&mut connection)
            .await
            .map_err(|error| {
                tracing::error!(%error, "External MCP token rotation function failed");
                RefreshError::Invalid
            })?;

        match result.as_str() {
            "OK" => Ok(OpaqueRefreshRotation {
                refresh_token: next_refresh_token,
                refresh_expires_in: remaining as u64,
            }),
            "REUSE" => Err(RefreshError::ReuseDetected),
            _ => Err(RefreshError::Invalid),
        }
    }

    /// Remove family IDs from a set whose family key has expired or been deleted.
    /// Returns the IDs that still exist and should be revoked.
    async fn prune_stale_family_ids(&self, set_key: &str) -> Result<Vec<Uuid>, CoreError> {
        let mut connection = self.get_connection().await?;
        let family_ids: Vec<String> = connection.smembers(set_key).await?;
        let mut valid_ids = Vec::with_capacity(family_ids.len());
        for family_id in family_ids {
            let parsed = Uuid::parse_str(&family_id).map_err(|e| {
                CoreError::InternalServerError(format!("Invalid stored token family id: {e}"))
            })?;
            let family_key = browser_family_key(parsed);
            let exists: bool = connection.exists(&family_key).await?;
            if exists {
                valid_ids.push(parsed);
            } else {
                let _: usize = connection.srem(set_key, &family_id).await?;
            }
        }
        Ok(valid_ids)
    }
}

impl BrowserTokenService for RedisBrowserTokenService {
    async fn lookup_access_token(
        &self,
        access_token: &str,
    ) -> Result<Option<BrowserAccessTokenData>, CoreError> {
        let digest = browser_token_digest(access_token);
        let mut connection = self.get_connection().await?;
        let raw: Option<String> = connection.get(browser_token_key("at", &digest)).await?;
        let Some(raw) = raw else {
            return Ok(None);
        };
        let data: BrowserAccessTokenData = serde_json::from_str(&raw)?;
        if data.expires_at <= Utc::now() {
            return Ok(None);
        }
        Ok(Some(data))
    }

    async fn create_token_family(
        &self,
        user: &User,
        client_app: &ClientApp,
        user_agent: Option<String>,
        client_ip: Option<String>,
    ) -> Result<BrowserTokenSet, CoreError> {
        self.create_family(
            user.realm_id.clone(),
            user.id.to_string(),
            client_app.id,
            CredentialClass::CustomUserUi,
            custom_user_ui_scopes(),
            None,
            None,
            client_app.browser_refresh_absolute_ttl_seconds as u64,
            Some(client_app.name.clone()),
            user_agent,
            client_ip,
            None,
        )
        .await
    }

    async fn create_first_party_token_family(
        &self,
        user: &User,
        client_app: &ClientApp,
        user_agent: Option<String>,
        client_ip: Option<String>,
    ) -> Result<BrowserTokenSet, CoreError> {
        if !client_app.is_first_party {
            return Err(CoreError::Forbidden(
                "First-party token requires a first-party Client App".to_string(),
            ));
        }
        self.create_family(
            user.realm_id.clone(),
            user.id.to_string(),
            client_app.id,
            CredentialClass::FirstParty,
            first_party_scopes(),
            None,
            None,
            client_app.browser_refresh_absolute_ttl_seconds as u64,
            Some(client_app.name.clone()),
            user_agent,
            client_ip,
            None,
        )
        .await
    }

    async fn refresh(&self, refresh_token: &str) -> Result<BrowserTokenSet, RefreshError> {
        self.refresh_inner(refresh_token).await
    }

    async fn revoke_family(&self, family_id: Uuid) -> Result<(), CoreError> {
        let mut connection = self.get_connection().await?;
        let family_key = browser_family_key(family_id);
        let raw: Option<String> = connection.get(&family_key).await?;
        let Some(raw) = raw else {
            return Ok(());
        };
        let family: BrowserTokenFamilyData = serde_json::from_str(&raw)?;
        let result: String = redis::cmd("FCALL")
            .arg("browser_token_revoke_family")
            .arg(3)
            .arg(family_key)
            .arg(browser_client_families_key(family.client_app_id))
            .arg(browser_user_families_key(&family.user_id))
            .query_async(&mut connection)
            .await?;
        if result == "OK" {
            Ok(())
        } else {
            Err(CoreError::InternalServerError(
                "Browser token family revocation failed".to_string(),
            ))
        }
    }

    async fn revoke_client_families(&self, client_app_id: Uuid) -> Result<(), CoreError> {
        let set_key = browser_client_families_key(client_app_id);
        let family_ids = self.prune_stale_family_ids(&set_key).await?;
        for family_id in family_ids {
            self.revoke_family(family_id).await?;
        }
        Ok(())
    }

    async fn revoke_user_families(&self, user_id: &str) -> Result<(), CoreError> {
        let set_key = browser_user_families_key(user_id);
        let family_ids = self.prune_stale_family_ids(&set_key).await?;
        for family_id in family_ids {
            self.revoke_family(family_id).await?;
        }
        Ok(())
    }

    async fn list_user_sessions(
        &self,
        user_id: &str,
    ) -> Result<Vec<UserSessionSummary>, CoreError> {
        let mut connection = self.get_connection().await?;
        let set_key = browser_user_families_key(user_id);
        let family_ids: Vec<String> = connection.smembers(&set_key).await?;
        let now_ts = Utc::now().timestamp();

        let mut summaries = Vec::with_capacity(family_ids.len());
        for family_id_str in family_ids {
            let family_id = match Uuid::parse_str(&family_id_str) {
                Ok(id) => id,
                Err(error) => {
                    tracing::warn!(
                        %error,
                        raw = %family_id_str,
                        "Invalid stored token family id in user families set; skipping"
                    );
                    let _: usize = connection.srem(&set_key, &family_id_str).await?;
                    continue;
                }
            };

            let family_key = browser_family_key(family_id);
            let raw: Option<String> = connection.get(&family_key).await?;
            let Some(raw) = raw else {
                // Stale entry (family key expired/deleted). Prune and skip.
                let _: usize = connection.srem(&set_key, family_id_str.as_str()).await?;
                continue;
            };
            let family: BrowserTokenFamilyData = serde_json::from_str(&raw)?;
            if family.revoked || family.absolute_expires_at_ts <= now_ts {
                // Filter revoked / expired; opportunistically clean stale set entry.
                let _: usize = connection.srem(&set_key, family_id_str.as_str()).await?;
                continue;
            }

            // meta may be absent for legacy families (pre-index) or if the
            // best-effort write at login failed. Surface None for those fields.
            let meta = Self::read_family_meta(&mut connection, family_id).await?;

            let absolute_expires_at =
                DateTime::<Utc>::from_timestamp(family.absolute_expires_at_ts, 0).ok_or_else(
                    || {
                        CoreError::InternalServerError(format!(
                            "Invalid absolute_expires_at_ts for family {family_id}"
                        ))
                    },
                )?;

            summaries.push(UserSessionSummary {
                family_id,
                realm_id: family.realm_id,
                client_app_id: family.client_app_id,
                client_app_name: meta.as_ref().and_then(|m| m.client_app_name.clone()),
                credential_class: family.credential_class,
                user_agent: meta.as_ref().and_then(|m| m.user_agent.clone()),
                client_ip: meta.as_ref().and_then(|m| m.client_ip.clone()),
                created_at: meta
                    .as_ref()
                    .and_then(|m| DateTime::<Utc>::from_timestamp(m.created_at, 0)),
                absolute_expires_at,
            });
        }
        Ok(summaries)
    }

    /// Read a single family's ownership + lifecycle status directly from
    /// `bt:fam:{familyId}`, without the active-only filtering applied by
    /// `list_user_sessions`. Returns `Ok(None)` when the family record is
    /// absent (caller returns 404). `expired` is computed at read time.
    async fn get_family_lifecycle(
        &self,
        family_id: Uuid,
    ) -> Result<Option<FamilyLifecycle>, CoreError> {
        let mut connection = self.get_connection().await?;
        let raw: Option<String> = connection.get(browser_family_key(family_id)).await?;
        let Some(raw) = raw else {
            return Ok(None);
        };
        let family: BrowserTokenFamilyData = serde_json::from_str(&raw)?;
        let now_ts = Utc::now().timestamp();
        Ok(Some(FamilyLifecycle {
            user_id: family.user_id,
            realm_id: family.realm_id,
            revoked: family.revoked,
            expired: family.absolute_expires_at_ts <= now_ts,
        }))
    }

    async fn family_created_at(&self, family_id: Uuid) -> Result<Option<DateTime<Utc>>, CoreError> {
        let mut connection = self.get_connection().await?;
        let Some(meta) = Self::read_family_meta(&mut connection, family_id).await? else {
            return Ok(None);
        };
        Ok(DateTime::<Utc>::from_timestamp(meta.created_at, 0))
    }
}

// Memory parity notes for the memory store variants below (the
// dual-backend scenario tests keep them in lockstep with the Lua halves):
// - Atomicity comes from a per-store flow lock — the in-process equivalent
//   of Redis single-threaded function execution. Only flows with
//   conditional read-modify-write (refresh/revoke/consume) take the lock;
//   unconditional multi-writes (create-family) need none.
// - KEEPTTL rewrites re-set the expiry from the TTL read at write time,
//   ceil to whole seconds (≤1s drift per rewrite). Harmless: every real
//   deadline lives inside the record JSON and is checked explicitly.
// - The Lua `TTL <= 0` re-checks after GET are unnecessary in-process:
//   reads return only unexpired entries, and rewrites hold the flow lock.

/// In-process browser-token subsystem (moka-backed mirror of
/// [`RedisBrowserTokenService`]).
pub struct MemoryBrowserTokenService {
    cache: crate::cache::MemoryCacheStore,
}

impl Default for MemoryBrowserTokenService {
    fn default() -> Self {
        Self::new()
    }
}

impl MemoryBrowserTokenService {
    pub fn new() -> Self {
        Self {
            cache: crate::cache::MemoryCacheStore::new(),
        }
    }

    /// Rewrite a record preserving its remaining TTL (Redis SET ... KEEPTTL).
    async fn set_keepttl(&self, key: &str, json: &str) -> Result<(), CoreError> {
        self.cache
            .set_keepttl(key, json.as_bytes().to_vec())
            .await
            .map_err(cache_err)
    }

    /// The Lua `revoke_family_data` cascade. Callers must hold `flow_lock`.
    async fn revoke_family_data_locked(&self, family_id: Uuid) -> Result<(), CoreError> {
        let family_key = browser_family_key(family_id);
        let raw = self.cache.get(&family_key).await.map_err(cache_err)?;
        let Some(raw) = raw else {
            return Ok(());
        };
        let mut family: BrowserTokenFamilyData = serde_json::from_str(&raw)?;
        for digest in &family.access_digests {
            self.cache
                .del(&browser_token_key("at", digest))
                .await
                .map_err(cache_err)?;
        }
        for digest in &family.refresh_digests {
            let key = browser_token_key("rt", digest);
            if let Some(record_raw) = self.cache.get(&key).await.map_err(cache_err)? {
                let mut data: BrowserRefreshTokenData = serde_json::from_str(&record_raw)?;
                data.revoked = true;
                self.set_keepttl(&key, &serde_json::to_string(&data)?)
                    .await?;
            }
        }
        family.revoked = true;
        self.set_keepttl(&family_key, &serde_json::to_string(&family)?)
            .await?;
        self.cache
            .srem(
                &browser_client_families_key(family.client_app_id),
                &family_id.to_string(),
            )
            .map_err(cache_err)?;
        self.cache
            .srem(
                &browser_user_families_key(&family.user_id),
                &family_id.to_string(),
            )
            .map_err(cache_err)?;
        self.cache
            .del(&browser_family_meta_key(family_id))
            .await
            .map_err(cache_err)?;
        Ok(())
    }

    /// Shared family-creation flow (mirror of the Lua
    /// `browser_token_create_family`, whose writes are unconditional and
    /// need no lock).
    #[allow(clippy::too_many_arguments)]
    async fn create_family(
        &self,
        realm_id: String,
        user_id: String,
        client_app_id: Uuid,
        credential_class: CredentialClass,
        allowed_scopes: HashSet<CredentialScope>,
        audience: Option<String>,
        mcp_token_generation: Option<i64>,
        refresh_absolute_ttl_seconds: u64,
        client_app_name: Option<String>,
        user_agent: Option<String>,
        client_ip: Option<String>,
        cimd_client_id: Option<String>,
    ) -> Result<BrowserTokenSet, CoreError> {
        let now = Utc::now();
        let family_id = Uuid::now_v7();
        let absolute_expires_at = now
            .checked_add_signed(Duration::seconds(refresh_absolute_ttl_seconds as i64))
            .expect("TTL offsets are far inside the DateTime range");
        let access_expires_at = now
            .checked_add_signed(Duration::seconds(BROWSER_ACCESS_TOKEN_TTL_SECONDS as i64))
            .expect("TTL offsets are far inside the DateTime range");
        let access_token = generate_opaque_token();
        let refresh_token = generate_opaque_token();
        let access_digest = browser_token_digest(&access_token);
        let refresh_digest = browser_token_digest(&refresh_token);

        let access_data = BrowserAccessTokenData {
            realm_id: realm_id.clone(),
            client_app_id,
            user_id: user_id.clone(),
            family_id,
            credential_class,
            allowed_scopes: allowed_scopes.clone(),
            audience: audience.clone(),
            mcp_token_generation,
            cimd_client_id: cimd_client_id.clone(),
            expires_at: access_expires_at,
        };
        let refresh_data = BrowserRefreshTokenData {
            realm_id: realm_id.clone(),
            client_app_id,
            user_id: user_id.clone(),
            family_id,
            successor_digest: None,
            expires_at: absolute_expires_at,
            absolute_expires_at,
            revoked: false,
        };
        let family_data = BrowserTokenFamilyData {
            family_id,
            realm_id,
            client_app_id,
            user_id: user_id.clone(),
            credential_class,
            allowed_scopes,
            audience,
            mcp_token_generation,
            external_family: false,
            external_scopes: None,
            client_generation: None,
            cimd_client_id,
            absolute_expires_at_ts: absolute_expires_at.timestamp(),
            access_digests: vec![access_digest.clone()],
            refresh_digests: vec![refresh_digest.clone()],
            revoked: false,
        };

        self.cache
            .set_ex(
                &browser_token_key("at", &access_digest),
                serde_json::to_string(&access_data)?.into_bytes(),
                BROWSER_ACCESS_TOKEN_TTL_SECONDS,
            )
            .await
            .map_err(cache_err)?;
        self.cache
            .set_ex(
                &browser_token_key("rt", &refresh_digest),
                serde_json::to_string(&refresh_data)?.into_bytes(),
                refresh_absolute_ttl_seconds,
            )
            .await
            .map_err(cache_err)?;
        self.cache
            .set_ex(
                &browser_family_key(family_id),
                serde_json::to_string(&family_data)?.into_bytes(),
                refresh_absolute_ttl_seconds,
            )
            .await
            .map_err(cache_err)?;
        self.cache
            .sadd(
                &browser_client_families_key(client_app_id),
                &family_id.to_string(),
            )
            .map_err(cache_err)?;
        self.cache
            .sadd(&browser_user_families_key(&user_id), &family_id.to_string())
            .map_err(cache_err)?;

        // Best-effort session metadata — same contract as the Redis creator.
        let meta = BrowserTokenFamilyMeta {
            client_app_name,
            user_agent,
            client_ip,
            created_at: now.timestamp(),
        };
        if let Err(error) = self
            .cache
            .set_ex(
                &browser_family_meta_key(family_id),
                serde_json::to_string(&meta)?.into_bytes(),
                refresh_absolute_ttl_seconds,
            )
            .await
            .map_err(cache_err)
        {
            tracing::warn!(
                %error,
                family_id = %family_id,
                "Failed to write browser token family session metadata; \
                 issuance proceeds with missing meta"
            );
        }

        Ok(BrowserTokenSet {
            access_token,
            refresh_token,
            expires_in: BROWSER_ACCESS_TOKEN_TTL_SECONDS,
            refresh_expires_in: refresh_absolute_ttl_seconds,
            token_type: "Bearer".to_string(),
        })
    }

    async fn read_refresh_record(
        &self,
        refresh_token: &str,
    ) -> Result<(String, BrowserRefreshTokenData), RefreshError> {
        let rt_key = browser_token_key("rt", &browser_token_digest(refresh_token));
        let raw = self
            .cache
            .get(&rt_key)
            .await
            .map_err(|error| {
                tracing::error!(%error, "Memory refresh record lookup failed");
                RefreshError::Invalid
            })?
            .ok_or(RefreshError::Invalid)?;
        let data: BrowserRefreshTokenData = serde_json::from_str(&raw).map_err(|error| {
            tracing::error!(%error, "Stored memory refresh token is invalid");
            RefreshError::Invalid
        })?;
        Ok((rt_key, data))
    }

    async fn read_family_record(
        &self,
        family_id: Uuid,
    ) -> Result<BrowserTokenFamilyData, RefreshError> {
        let raw = self
            .cache
            .get(&browser_family_key(family_id))
            .await
            .map_err(|error| {
                tracing::error!(%error, "Memory family record lookup failed");
                RefreshError::Invalid
            })?
            .ok_or(RefreshError::Invalid)?;
        serde_json::from_str(&raw).map_err(|error| {
            tracing::error!(%error, "Stored memory family record is invalid");
            RefreshError::Invalid
        })
    }

    /// Reuse detection for the refresh flows (Lua `browser_token_refresh*`).
    /// Caller holds `flow_lock`; `current`/`family` are freshly-read live
    /// records.
    async fn check_reuse_locked(
        &self,
        family_id: Uuid,
        current: &BrowserRefreshTokenData,
        family: &BrowserTokenFamilyData,
        now_ts: i64,
    ) -> Result<(), RefreshError> {
        if current.successor_digest.is_some() {
            // Replay of an already-rotated token: revoke the whole family.
            self.revoke_family_data_locked(family_id)
                .await
                .map_err(|error| {
                    tracing::error!(%error, "Memory reuse-detection revocation failed");
                    RefreshError::Invalid
                })?;
            return Err(RefreshError::ReuseDetected);
        }
        if current.revoked || family.revoked || now_ts >= family.absolute_expires_at_ts {
            return Err(RefreshError::Invalid);
        }
        Ok(())
    }

    async fn refresh_inner(&self, refresh_token: &str) -> Result<BrowserTokenSet, RefreshError> {
        let now = Utc::now();
        let access_token = generate_opaque_token();
        let next_refresh_token = generate_opaque_token();
        let access_digest = browser_token_digest(&access_token);
        let refresh_digest = browser_token_digest(&next_refresh_token);

        let _guard = self.cache.flow_guard().await;
        // All decisions run against the live records under the lock (the Lua
        // re-checks run against the live keys, not a caller's snapshot).
        let (old_key, current) = self.read_refresh_record(refresh_token).await?;
        let family = self.read_family_record(current.family_id).await?;

        // The browser refresh endpoint is browser-only by contract (same as
        // the Redis path): an MCP token presented here is simply invalid.
        if family.credential_class == CredentialClass::Mcp {
            tracing::warn!(
                family_id = %current.family_id,
                "MCP refresh token presented to the browser refresh path"
            );
            return Err(RefreshError::Invalid);
        }

        let remaining = current
            .absolute_expires_at
            .signed_duration_since(now)
            .num_seconds();
        if remaining <= 0 {
            return Err(RefreshError::Invalid);
        }
        let access_ttl = BROWSER_ACCESS_TOKEN_TTL_SECONDS.min(remaining as u64);
        let access_data = BrowserAccessTokenData {
            realm_id: current.realm_id.clone(),
            client_app_id: current.client_app_id,
            user_id: current.user_id.clone(),
            family_id: current.family_id,
            credential_class: family.credential_class,
            // Scope backfill (same rule as the Redis path): strictly
            // additive except for consent-restricted families whose frozen
            // set IS the consent boundary.
            allowed_scopes: {
                let mut scopes = family.allowed_scopes.clone();
                if !is_consent_restricted_set(&scopes) {
                    scopes.extend(custom_user_ui_scopes());
                }
                scopes
            },
            audience: family.audience.clone(),
            mcp_token_generation: family.mcp_token_generation,
            cimd_client_id: None,
            expires_at: now
                .checked_add_signed(Duration::seconds(access_ttl as i64))
                .expect("TTL offsets are far inside the DateTime range"),
        };
        let next_refresh_data = BrowserRefreshTokenData {
            successor_digest: None,
            expires_at: current.absolute_expires_at,
            revoked: false,
            ..current.clone()
        };
        self.check_reuse_locked(current.family_id, &current, &family, now.timestamp())
            .await?;

        let mut rotated = current.clone();
        rotated.successor_digest = Some(refresh_digest.clone());
        rotated.revoked = true;
        let rotated_json = serde_json::to_string(&rotated).map_err(|_| RefreshError::Invalid)?;
        self.set_keepttl(&old_key, &rotated_json)
            .await
            .map_err(|error| {
                tracing::error!(%error, "Memory rotation write failed");
                RefreshError::Invalid
            })?;
        self.cache
            .set_ex(
                &browser_token_key("at", &access_digest),
                serde_json::to_string(&access_data)
                    .map_err(|_| RefreshError::Invalid)?
                    .into_bytes(),
                access_ttl,
            )
            .await
            .map_err(|error| {
                tracing::error!(%error, "Memory access-token write failed");
                RefreshError::Invalid
            })?;
        self.cache
            .set_ex(
                &browser_token_key("rt", &refresh_digest),
                serde_json::to_string(&next_refresh_data)
                    .map_err(|_| RefreshError::Invalid)?
                    .into_bytes(),
                remaining as u64,
            )
            .await
            .map_err(|error| {
                tracing::error!(%error, "Memory refresh-token write failed");
                RefreshError::Invalid
            })?;
        let mut family_updated = family;
        family_updated.access_digests.push(access_digest);
        family_updated.refresh_digests.push(refresh_digest);
        let family_json =
            serde_json::to_string(&family_updated).map_err(|_| RefreshError::Invalid)?;
        self.set_keepttl(&browser_family_key(current.family_id), &family_json)
            .await
            .map_err(|error| {
                tracing::error!(%error, "Memory family update failed");
                RefreshError::Invalid
            })?;
        drop(_guard);

        Ok(BrowserTokenSet {
            access_token,
            refresh_token: next_refresh_token,
            expires_in: access_ttl,
            refresh_expires_in: remaining as u64,
            token_type: "Bearer".to_string(),
        })
    }

    /// Standard OAuth refresh grant for an MCP token family (mirror of the
    /// Lua `browser_token_refresh_mcp`, binding re-checks included).
    pub async fn refresh_mcp(
        &self,
        refresh_token: &str,
        current: &BrowserRefreshTokenData,
        family: &McpFamilyContext,
        binding: &RefreshBinding,
    ) -> Result<BrowserTokenSet, RefreshError> {
        // The rt key is a pure function of the token; the record itself is
        // (re)read live under the flow lock below.
        let old_key = browser_token_key("rt", &browser_token_digest(refresh_token));
        if family.credential_class != CredentialClass::Mcp {
            return Err(RefreshError::Invalid);
        }
        let family_audience = family.audience.clone().ok_or(RefreshError::Invalid)?;
        let family_generation = family.mcp_token_generation.ok_or(RefreshError::Invalid)?;

        let now = Utc::now();
        let remaining = current
            .absolute_expires_at
            .signed_duration_since(now)
            .num_seconds();
        if remaining <= 0 {
            return Err(RefreshError::Invalid);
        }
        let access_ttl = BROWSER_ACCESS_TOKEN_TTL_SECONDS.min(remaining as u64);
        let access_token = generate_opaque_token();
        let next_refresh_token = generate_opaque_token();
        let access_digest = browser_token_digest(&access_token);
        let refresh_digest = browser_token_digest(&next_refresh_token);
        let access_data = BrowserAccessTokenData {
            realm_id: current.realm_id.clone(),
            client_app_id: current.client_app_id,
            user_id: current.user_id.clone(),
            family_id: current.family_id,
            credential_class: CredentialClass::Mcp,
            // MCP families never backfill (same rule as the Redis path).
            allowed_scopes: family.allowed_scopes.clone(),
            audience: Some(family_audience.clone()),
            mcp_token_generation: Some(family_generation),
            cimd_client_id: family.cimd_client_id.clone(),
            expires_at: now
                .checked_add_signed(Duration::seconds(access_ttl as i64))
                .expect("TTL offsets are far inside the DateTime range"),
        };
        let next_refresh_data = BrowserRefreshTokenData {
            successor_digest: None,
            expires_at: current.absolute_expires_at,
            revoked: false,
            ..current.clone()
        };

        let _guard = self.cache.flow_guard().await;
        let live = self.read_refresh_record(refresh_token).await?;
        let live_family = self.read_family_record(current.family_id).await?;
        self.check_reuse_locked(current.family_id, &live.1, &live_family, now.timestamp())
            .await?;
        // Binding re-checks against the LIVE family record (Lua half).
        if live_family.credential_class != CredentialClass::Mcp
            || live_family.realm_id != binding.realm_id
            || live_family.client_app_id != binding.client_app_id
            || live_family.audience.as_deref() != Some(binding.audience.as_str())
            || live_family.mcp_token_generation != Some(binding.mcp_token_generation)
        {
            return Err(RefreshError::Invalid);
        }

        let mut rotated = live.1.clone();
        rotated.successor_digest = Some(refresh_digest.clone());
        rotated.revoked = true;
        let rotated_json = serde_json::to_string(&rotated).map_err(|_| RefreshError::Invalid)?;
        self.set_keepttl(&old_key, &rotated_json)
            .await
            .map_err(|error| {
                tracing::error!(%error, "Memory MCP rotation write failed");
                RefreshError::Invalid
            })?;
        self.cache
            .set_ex(
                &browser_token_key("at", &access_digest),
                serde_json::to_string(&access_data)
                    .map_err(|_| RefreshError::Invalid)?
                    .into_bytes(),
                access_ttl,
            )
            .await
            .map_err(|error| {
                tracing::error!(%error, "Memory MCP access-token write failed");
                RefreshError::Invalid
            })?;
        self.cache
            .set_ex(
                &browser_token_key("rt", &refresh_digest),
                serde_json::to_string(&next_refresh_data)
                    .map_err(|_| RefreshError::Invalid)?
                    .into_bytes(),
                remaining as u64,
            )
            .await
            .map_err(|error| {
                tracing::error!(%error, "Memory MCP refresh-token write failed");
                RefreshError::Invalid
            })?;
        let mut family_updated = live_family;
        family_updated.access_digests.push(access_digest);
        family_updated.refresh_digests.push(refresh_digest);
        let family_json =
            serde_json::to_string(&family_updated).map_err(|_| RefreshError::Invalid)?;
        self.set_keepttl(&browser_family_key(current.family_id), &family_json)
            .await
            .map_err(|error| {
                tracing::error!(%error, "Memory MCP family update failed");
                RefreshError::Invalid
            })?;
        drop(_guard);

        Ok(BrowserTokenSet {
            access_token,
            refresh_token: next_refresh_token,
            expires_in: access_ttl,
            refresh_expires_in: remaining as u64,
            token_type: "Bearer".to_string(),
        })
    }

    /// Rotate an external-resource family (mirror of the Lua
    /// `browser_token_refresh_mcp_external`: no access record is written).
    pub async fn refresh_external_mcp(
        &self,
        refresh_token: &str,
        current: &BrowserRefreshTokenData,
        family: &McpFamilyContext,
        binding: &RefreshBinding,
    ) -> Result<OpaqueRefreshRotation, RefreshError> {
        let old_key = browser_token_key("rt", &browser_token_digest(refresh_token));
        if family.credential_class != CredentialClass::Mcp {
            return Err(RefreshError::Invalid);
        }
        if family.audience.is_none() || family.mcp_token_generation.is_none() {
            return Err(RefreshError::Invalid);
        }

        let now = Utc::now();
        let remaining = current
            .absolute_expires_at
            .signed_duration_since(now)
            .num_seconds();
        if remaining <= 0 {
            return Err(RefreshError::Invalid);
        }
        let next_refresh_token = generate_opaque_token();
        let refresh_digest = browser_token_digest(&next_refresh_token);
        let next_refresh_data = BrowserRefreshTokenData {
            successor_digest: None,
            expires_at: current.absolute_expires_at,
            revoked: false,
            ..current.clone()
        };

        let _guard = self.cache.flow_guard().await;
        let live = self.read_refresh_record(refresh_token).await?;
        let live_family = self.read_family_record(current.family_id).await?;
        self.check_reuse_locked(current.family_id, &live.1, &live_family, now.timestamp())
            .await?;
        if live_family.credential_class != CredentialClass::Mcp
            || live_family.realm_id != binding.realm_id
            || live_family.client_app_id != binding.client_app_id
            || live_family.audience.as_deref() != Some(binding.audience.as_str())
            || live_family.mcp_token_generation != Some(binding.mcp_token_generation)
        {
            return Err(RefreshError::Invalid);
        }

        let mut rotated = live.1.clone();
        rotated.successor_digest = Some(refresh_digest.clone());
        rotated.revoked = true;
        let rotated_json = serde_json::to_string(&rotated).map_err(|_| RefreshError::Invalid)?;
        self.set_keepttl(&old_key, &rotated_json)
            .await
            .map_err(|error| {
                tracing::error!(%error, "Memory external rotation write failed");
                RefreshError::Invalid
            })?;
        self.cache
            .set_ex(
                &browser_token_key("rt", &refresh_digest),
                serde_json::to_string(&next_refresh_data)
                    .map_err(|_| RefreshError::Invalid)?
                    .into_bytes(),
                remaining as u64,
            )
            .await
            .map_err(|error| {
                tracing::error!(%error, "Memory external refresh-token write failed");
                RefreshError::Invalid
            })?;
        let mut family_updated = live_family;
        family_updated.refresh_digests.push(refresh_digest);
        let family_json =
            serde_json::to_string(&family_updated).map_err(|_| RefreshError::Invalid)?;
        self.set_keepttl(&browser_family_key(current.family_id), &family_json)
            .await
            .map_err(|error| {
                tracing::error!(%error, "Memory external family update failed");
                RefreshError::Invalid
            })?;
        drop(_guard);

        Ok(OpaqueRefreshRotation {
            refresh_token: next_refresh_token,
            refresh_expires_in: remaining as u64,
        })
    }

    /// Read a refresh token's stored record WITHOUT rotating (same contract
    /// as the Redis impl).
    pub async fn lookup_refresh_context(
        &self,
        refresh_token: &str,
    ) -> Result<Option<BrowserRefreshTokenData>, CoreError> {
        let digest = browser_token_digest(refresh_token);
        let raw = self
            .cache
            .get(&browser_token_key("rt", &digest))
            .await
            .map_err(cache_err)?;
        match raw {
            Some(json) => Ok(Some(serde_json::from_str(&json)?)),
            None => Ok(None),
        }
    }

    /// Read the family record a refresh token belongs to (no rotation).
    pub async fn lookup_refresh_family(
        &self,
        family_id: Uuid,
    ) -> Result<Option<McpFamilyContext>, CoreError> {
        let raw = self
            .cache
            .get(&browser_family_key(family_id))
            .await
            .map_err(cache_err)?;
        let Some(json) = raw else {
            return Ok(None);
        };
        let family: BrowserTokenFamilyData = serde_json::from_str(&json)?;
        Ok(Some(McpFamilyContext {
            realm_id: family.realm_id,
            client_app_id: family.client_app_id,
            credential_class: family.credential_class,
            audience: family.audience,
            mcp_token_generation: family.mcp_token_generation,
            allowed_scopes: family.allowed_scopes,
            external_family: family.external_family,
            external_scopes: family.external_scopes,
            client_generation: family.client_generation,
            cimd_client_id: family.cimd_client_id,
        }))
    }

    /// Mint the browser-token family for the OAuth authorization-code
    /// exchange (same scope rules as the Redis impl).
    pub async fn create_oauth_token_family(
        &self,
        user: &User,
        client_app: &ClientApp,
        user_agent: Option<String>,
        client_ip: Option<String>,
        openid_requested: bool,
    ) -> Result<BrowserTokenSet, CoreError> {
        let (credential_class, mut scopes) = if client_app.is_first_party {
            (CredentialClass::FirstParty, first_party_scopes())
        } else {
            (CredentialClass::CustomUserUi, custom_user_ui_scopes())
        };
        if openid_requested {
            scopes.insert(CredentialScope::Openid);
        }
        self.create_family(
            user.realm_id.clone(),
            user.id.to_string(),
            client_app.id,
            credential_class,
            scopes,
            None,
            None,
            client_app.browser_refresh_absolute_ttl_seconds as u64,
            Some(client_app.name.clone()),
            user_agent,
            client_ip,
            None,
        )
        .await
    }

    /// Issue a browser family restricted to reauthentication-inspection,
    /// account deletion, and logout (same scope rules as the Redis impl).
    pub async fn create_consent_restricted_token_family(
        &self,
        user: &User,
        client_app: &ClientApp,
        user_agent: Option<String>,
        client_ip: Option<String>,
    ) -> Result<BrowserTokenSet, CoreError> {
        self.create_family(
            user.realm_id.clone(),
            user.id.to_string(),
            client_app.id,
            CredentialClass::CustomUserUi,
            consent_restricted_scopes(),
            None,
            None,
            client_app.browser_refresh_absolute_ttl_seconds as u64,
            Some(client_app.name.clone()),
            user_agent,
            client_ip,
            None,
        )
        .await
    }

    /// Mint the token family for an MCP authorization-code exchange.
    pub async fn create_mcp_token_family(
        &self,
        user: &User,
        client_app: &ClientApp,
        audience: &str,
        scopes: HashSet<CredentialScope>,
        user_agent: Option<String>,
        client_ip: Option<String>,
    ) -> Result<BrowserTokenSet, CoreError> {
        ensure_mcp_only_scopes(&scopes)?;
        self.create_family(
            user.realm_id.clone(),
            user.id.to_string(),
            client_app.id,
            CredentialClass::Mcp,
            scopes,
            Some(audience.to_string()),
            Some(client_app.mcp_token_generation),
            client_app.browser_refresh_absolute_ttl_seconds as u64,
            Some(client_app.name.clone()),
            user_agent,
            client_ip,
            None,
        )
        .await
    }

    /// Mint the opaque own-canonical MCP family for a CIMD client.
    #[allow(clippy::too_many_arguments)]
    pub async fn create_mcp_token_family_for(
        &self,
        user: &User,
        client_app_id: Uuid,
        client_name: Option<String>,
        cimd_client_id: String,
        audience: &str,
        scopes: HashSet<CredentialScope>,
        user_agent: Option<String>,
        client_ip: Option<String>,
    ) -> Result<BrowserTokenSet, CoreError> {
        ensure_mcp_only_scopes(&scopes)?;
        self.create_family(
            user.realm_id.clone(),
            user.id.to_string(),
            client_app_id,
            CredentialClass::Mcp,
            scopes,
            Some(audience.to_string()),
            Some(0),
            2_592_000,
            client_name,
            user_agent,
            client_ip,
            Some(cimd_client_id),
        )
        .await
    }

    /// Mint an external-resource token family (no `bt:at:` record — the
    /// caller signs the RS256 JWT itself).
    #[allow(clippy::too_many_arguments)]
    pub async fn create_external_mcp_token_family(
        &self,
        user: &User,
        client_app_id: Uuid,
        client_name: Option<String>,
        audience: &str,
        external_scopes: Vec<String>,
        entry_generation: i64,
        client_generation: Option<i64>,
        user_agent: Option<String>,
        client_ip: Option<String>,
    ) -> Result<ExternalFamilyIssuance, CoreError> {
        let now = Utc::now();
        let family_id = Uuid::now_v7();
        let refresh_absolute_ttl_seconds: u64 = 2_592_000;
        let absolute_expires_at = now
            .checked_add_signed(Duration::seconds(refresh_absolute_ttl_seconds as i64))
            .expect("TTL offsets are far inside the DateTime range");
        let refresh_token = generate_opaque_token();
        let refresh_digest = browser_token_digest(&refresh_token);

        let mut scopes = external_scopes;
        scopes.sort();
        scopes.dedup();
        let realm_id = user.realm_id.clone();
        let user_id = user.id.to_string();
        let refresh_data = BrowserRefreshTokenData {
            realm_id: realm_id.clone(),
            client_app_id,
            user_id: user_id.clone(),
            family_id,
            successor_digest: None,
            expires_at: absolute_expires_at,
            absolute_expires_at,
            revoked: false,
        };
        let family_data = BrowserTokenFamilyData {
            family_id,
            realm_id,
            client_app_id,
            user_id: user_id.clone(),
            credential_class: CredentialClass::Mcp,
            allowed_scopes: HashSet::new(),
            audience: Some(audience.to_string()),
            mcp_token_generation: Some(entry_generation),
            external_family: true,
            external_scopes: Some(scopes),
            client_generation,
            cimd_client_id: None,
            absolute_expires_at_ts: absolute_expires_at.timestamp(),
            access_digests: Vec::new(),
            refresh_digests: vec![refresh_digest.clone()],
            revoked: false,
        };

        self.cache
            .set_ex(
                &browser_token_key("rt", &refresh_digest),
                serde_json::to_string(&refresh_data)?.into_bytes(),
                refresh_absolute_ttl_seconds,
            )
            .await
            .map_err(cache_err)?;
        self.cache
            .set_ex(
                &browser_family_key(family_id),
                serde_json::to_string(&family_data)?.into_bytes(),
                refresh_absolute_ttl_seconds,
            )
            .await
            .map_err(cache_err)?;
        self.cache
            .sadd(
                &browser_client_families_key(client_app_id),
                &family_id.to_string(),
            )
            .map_err(cache_err)?;
        self.cache
            .sadd(&browser_user_families_key(&user_id), &family_id.to_string())
            .map_err(cache_err)?;

        let meta = BrowserTokenFamilyMeta {
            client_app_name: client_name,
            user_agent,
            client_ip,
            created_at: now.timestamp(),
        };
        if let Err(error) = self
            .cache
            .set_ex(
                &browser_family_meta_key(family_id),
                serde_json::to_string(&meta)?.into_bytes(),
                refresh_absolute_ttl_seconds,
            )
            .await
            .map_err(cache_err)
        {
            tracing::warn!(
                %error,
                family_id = %family_id,
                "Failed to write external MCP token family session metadata; \
                 issuance proceeds with missing meta"
            );
        }

        Ok(ExternalFamilyIssuance {
            refresh_token,
            refresh_expires_in: refresh_absolute_ttl_seconds,
        })
    }

    /// Remove family IDs whose family record has expired (same contract as
    /// the Redis impl).
    async fn prune_stale_family_ids(&self, set_key: &str) -> Result<Vec<Uuid>, CoreError> {
        let family_ids = self.cache.smembers(set_key).map_err(cache_err)?;
        let mut valid_ids = Vec::with_capacity(family_ids.len());
        for family_id in family_ids {
            let parsed = Uuid::parse_str(&family_id).map_err(|e| {
                CoreError::InternalServerError(format!("Invalid stored token family id: {e}"))
            })?;
            let family_key = browser_family_key(parsed);
            if self.cache.exists(&family_key).await.map_err(cache_err)? {
                valid_ids.push(parsed);
            } else {
                self.cache.srem(set_key, &family_id).map_err(cache_err)?;
            }
        }
        Ok(valid_ids)
    }

    async fn revoke_family_inner(&self, family_id: Uuid) -> Result<(), CoreError> {
        let family_key = browser_family_key(family_id);
        let _guard = self.cache.flow_guard().await;
        if self
            .cache
            .get(&family_key)
            .await
            .map_err(cache_err)?
            .is_none()
        {
            return Ok(());
        }
        self.revoke_family_data_locked(family_id).await?;
        Ok(())
    }
}

fn cache_err(error: crate::cache::RedisError) -> CoreError {
    CoreError::InternalServerError(format!("memory cache error: {error}"))
}

impl BrowserTokenService for MemoryBrowserTokenService {
    async fn lookup_access_token(
        &self,
        access_token: &str,
    ) -> Result<Option<BrowserAccessTokenData>, CoreError> {
        let digest = browser_token_digest(access_token);
        let raw = self
            .cache
            .get(&browser_token_key("at", &digest))
            .await
            .map_err(cache_err)?;
        let Some(raw) = raw else {
            return Ok(None);
        };
        let data: BrowserAccessTokenData = serde_json::from_str(&raw)?;
        if data.expires_at <= Utc::now() {
            return Ok(None);
        }
        Ok(Some(data))
    }

    async fn create_token_family(
        &self,
        user: &User,
        client_app: &ClientApp,
        user_agent: Option<String>,
        client_ip: Option<String>,
    ) -> Result<BrowserTokenSet, CoreError> {
        self.create_family(
            user.realm_id.clone(),
            user.id.to_string(),
            client_app.id,
            CredentialClass::CustomUserUi,
            custom_user_ui_scopes(),
            None,
            None,
            client_app.browser_refresh_absolute_ttl_seconds as u64,
            Some(client_app.name.clone()),
            user_agent,
            client_ip,
            None,
        )
        .await
    }

    async fn create_first_party_token_family(
        &self,
        user: &User,
        client_app: &ClientApp,
        user_agent: Option<String>,
        client_ip: Option<String>,
    ) -> Result<BrowserTokenSet, CoreError> {
        if !client_app.is_first_party {
            return Err(CoreError::Forbidden(
                "First-party token requires a first-party Client App".to_string(),
            ));
        }
        self.create_family(
            user.realm_id.clone(),
            user.id.to_string(),
            client_app.id,
            CredentialClass::FirstParty,
            first_party_scopes(),
            None,
            None,
            client_app.browser_refresh_absolute_ttl_seconds as u64,
            Some(client_app.name.clone()),
            user_agent,
            client_ip,
            None,
        )
        .await
    }

    async fn refresh(&self, refresh_token: &str) -> Result<BrowserTokenSet, RefreshError> {
        self.refresh_inner(refresh_token).await
    }

    async fn revoke_family(&self, family_id: Uuid) -> Result<(), CoreError> {
        self.revoke_family_inner(family_id).await
    }

    async fn revoke_client_families(&self, client_app_id: Uuid) -> Result<(), CoreError> {
        let set_key = browser_client_families_key(client_app_id);
        let family_ids = self.prune_stale_family_ids(&set_key).await?;
        for family_id in family_ids {
            self.revoke_family_inner(family_id).await?;
        }
        Ok(())
    }

    async fn revoke_user_families(&self, user_id: &str) -> Result<(), CoreError> {
        let set_key = browser_user_families_key(user_id);
        let family_ids = self.prune_stale_family_ids(&set_key).await?;
        for family_id in family_ids {
            self.revoke_family_inner(family_id).await?;
        }
        Ok(())
    }

    async fn list_user_sessions(
        &self,
        user_id: &str,
    ) -> Result<Vec<UserSessionSummary>, CoreError> {
        let set_key = browser_user_families_key(user_id);
        let family_ids = self.cache.smembers(&set_key).map_err(cache_err)?;
        let now_ts = Utc::now().timestamp();

        let mut summaries = Vec::with_capacity(family_ids.len());
        for family_id_str in family_ids {
            let family_id = match Uuid::parse_str(&family_id_str) {
                Ok(id) => id,
                Err(error) => {
                    tracing::warn!(
                        %error,
                        raw = %family_id_str,
                        "Invalid stored token family id in user families set; skipping"
                    );
                    let _: Result<_, _> =
                        self.cache.srem(&set_key, &family_id_str).map_err(cache_err);
                    continue;
                }
            };

            let family_key = browser_family_key(family_id);
            let raw = self.cache.get(&family_key).await.map_err(cache_err)?;
            let Some(raw) = raw else {
                let _: Result<_, _> = self.cache.srem(&set_key, &family_id_str).map_err(cache_err);
                continue;
            };
            let family: BrowserTokenFamilyData = serde_json::from_str(&raw)?;
            if family.revoked || family.absolute_expires_at_ts <= now_ts {
                let _: Result<_, _> = self.cache.srem(&set_key, &family_id_str).map_err(cache_err);
                continue;
            }

            let meta = self.read_family_meta(family_id).await?;
            let absolute_expires_at =
                DateTime::<Utc>::from_timestamp(family.absolute_expires_at_ts, 0).ok_or_else(
                    || {
                        CoreError::InternalServerError(format!(
                            "Invalid absolute_expires_at_ts for family {family_id}"
                        ))
                    },
                )?;

            summaries.push(UserSessionSummary {
                family_id,
                realm_id: family.realm_id,
                client_app_id: family.client_app_id,
                client_app_name: meta.as_ref().and_then(|m| m.client_app_name.clone()),
                credential_class: family.credential_class,
                user_agent: meta.as_ref().and_then(|m| m.user_agent.clone()),
                client_ip: meta.as_ref().and_then(|m| m.client_ip.clone()),
                created_at: meta
                    .as_ref()
                    .and_then(|m| DateTime::<Utc>::from_timestamp(m.created_at, 0)),
                absolute_expires_at,
            });
        }
        Ok(summaries)
    }

    async fn get_family_lifecycle(
        &self,
        family_id: Uuid,
    ) -> Result<Option<FamilyLifecycle>, CoreError> {
        let raw = self
            .cache
            .get(&browser_family_key(family_id))
            .await
            .map_err(cache_err)?;
        let Some(raw) = raw else {
            return Ok(None);
        };
        let family: BrowserTokenFamilyData = serde_json::from_str(&raw)?;
        let now_ts = Utc::now().timestamp();
        Ok(Some(FamilyLifecycle {
            user_id: family.user_id,
            realm_id: family.realm_id,
            revoked: family.revoked,
            expired: family.absolute_expires_at_ts <= now_ts,
        }))
    }

    async fn family_created_at(&self, family_id: Uuid) -> Result<Option<DateTime<Utc>>, CoreError> {
        let Some(meta) = self.read_family_meta(family_id).await? else {
            return Ok(None);
        };
        Ok(DateTime::<Utc>::from_timestamp(meta.created_at, 0))
    }
}

impl MemoryBrowserTokenService {
    async fn read_family_meta(
        &self,
        family_id: Uuid,
    ) -> Result<Option<BrowserTokenFamilyMeta>, CoreError> {
        let meta_raw = self
            .cache
            .get(&browser_family_meta_key(family_id))
            .await
            .map_err(cache_err)?;
        match meta_raw {
            Some(json) => serde_json::from_str(&json)
                .map_err(|error| {
                    CoreError::InternalServerError(format!(
                        "Invalid session metadata for family {family_id}: {error}"
                    ))
                })
                .map(Some),
            None => Ok(None),
        }
    }
}

/// In-process reauth ticket store (moka-backed mirror of
/// [`RedisReauthStore`]). The consume flow's conditional read-modify-write
/// runs under a flow lock (in-process equivalent of the atomic Lua).
pub struct MemoryReauthStore {
    cache: crate::cache::MemoryCacheStore,
}

impl Default for MemoryReauthStore {
    fn default() -> Self {
        Self::new()
    }
}

impl MemoryReauthStore {
    pub fn new() -> Self {
        Self {
            cache: crate::cache::MemoryCacheStore::new(),
        }
    }

    fn key(token: &str) -> String {
        format!("reauth:{}", browser_token_digest(token))
    }

    pub async fn issue(&self, result: ReauthResult) -> Result<String, CoreError> {
        self.issue_with_ttl(result, REAUTH_TTL_SECONDS).await
    }

    /// Issue a reauth ticket with an explicit TTL (same contract as the
    /// Redis impl).
    pub async fn issue_with_ttl(
        &self,
        result: ReauthResult,
        ttl_seconds: u64,
    ) -> Result<String, CoreError> {
        let token = generate_opaque_token();
        self.cache
            .set_ex(
                &Self::key(&token),
                serde_json::to_string(&result)?.into_bytes(),
                ttl_seconds,
            )
            .await
            .map_err(cache_err)?;
        Ok(token)
    }

    pub async fn consume(
        &self,
        token: &str,
        realm_id: &str,
        client_app_id: Uuid,
        user_id: &str,
        target: TargetOperation,
    ) -> Result<Result<(), ReauthConsumeError>, CoreError> {
        let key = Self::key(token);
        let _guard = self.cache.flow_guard().await;
        let raw = self.cache.get(&key).await.map_err(cache_err)?;
        let Some(raw) = raw else {
            return Ok(Err(ReauthConsumeError::Invalid));
        };
        let mut result: ReauthResult = serde_json::from_str(&raw)?;
        if result.realm_id != realm_id
            || result.client_app_id != client_app_id
            || result.user_id != user_id
        {
            return Ok(Err(ReauthConsumeError::Invalid));
        }
        if result.consumed {
            return Ok(Err(ReauthConsumeError::Consumed));
        }
        if result.target_operation != target {
            return Ok(Err(ReauthConsumeError::TargetMismatch));
        }
        result.consumed = true;
        self.set_keepttl(&key, &serde_json::to_string(&result)?)
            .await?;
        drop(_guard);
        Ok(Ok(()))
    }

    async fn set_keepttl(&self, key: &str, json: &str) -> Result<(), CoreError> {
        self.cache
            .set_keepttl(key, json.as_bytes().to_vec())
            .await
            .map_err(cache_err)
    }
}

/// Browser-token store backend selection. Held as `Arc<BrowserTokenStore>` in
/// AppState; handlers never construct per-request services.
pub enum BrowserTokenStore {
    /// Redis-backed (default).
    Redis(RedisBrowserTokenService),
    /// In-process moka store; no Redis service required.
    Memory(MemoryBrowserTokenService),
}

impl BrowserTokenService for BrowserTokenStore {
    async fn lookup_access_token(
        &self,
        access_token: &str,
    ) -> Result<Option<BrowserAccessTokenData>, CoreError> {
        match self {
            Self::Redis(s) => s.lookup_access_token(access_token).await,
            Self::Memory(s) => s.lookup_access_token(access_token).await,
        }
    }

    async fn create_token_family(
        &self,
        user: &User,
        client_app: &ClientApp,
        user_agent: Option<String>,
        client_ip: Option<String>,
    ) -> Result<BrowserTokenSet, CoreError> {
        match self {
            Self::Redis(s) => {
                s.create_token_family(user, client_app, user_agent, client_ip)
                    .await
            }
            Self::Memory(s) => {
                s.create_token_family(user, client_app, user_agent, client_ip)
                    .await
            }
        }
    }

    async fn create_first_party_token_family(
        &self,
        user: &User,
        client_app: &ClientApp,
        user_agent: Option<String>,
        client_ip: Option<String>,
    ) -> Result<BrowserTokenSet, CoreError> {
        match self {
            Self::Redis(s) => {
                s.create_first_party_token_family(user, client_app, user_agent, client_ip)
                    .await
            }
            Self::Memory(s) => {
                s.create_first_party_token_family(user, client_app, user_agent, client_ip)
                    .await
            }
        }
    }

    async fn refresh(&self, refresh_token: &str) -> Result<BrowserTokenSet, RefreshError> {
        match self {
            Self::Redis(s) => s.refresh(refresh_token).await,
            Self::Memory(s) => s.refresh(refresh_token).await,
        }
    }

    async fn revoke_family(&self, family_id: Uuid) -> Result<(), CoreError> {
        match self {
            Self::Redis(s) => s.revoke_family(family_id).await,
            Self::Memory(s) => s.revoke_family(family_id).await,
        }
    }

    async fn revoke_client_families(&self, client_app_id: Uuid) -> Result<(), CoreError> {
        match self {
            Self::Redis(s) => s.revoke_client_families(client_app_id).await,
            Self::Memory(s) => s.revoke_client_families(client_app_id).await,
        }
    }

    async fn revoke_user_families(&self, user_id: &str) -> Result<(), CoreError> {
        match self {
            Self::Redis(s) => s.revoke_user_families(user_id).await,
            Self::Memory(s) => s.revoke_user_families(user_id).await,
        }
    }

    async fn list_user_sessions(
        &self,
        user_id: &str,
    ) -> Result<Vec<UserSessionSummary>, CoreError> {
        match self {
            Self::Redis(s) => s.list_user_sessions(user_id).await,
            Self::Memory(s) => s.list_user_sessions(user_id).await,
        }
    }

    async fn get_family_lifecycle(
        &self,
        family_id: Uuid,
    ) -> Result<Option<FamilyLifecycle>, CoreError> {
        match self {
            Self::Redis(s) => s.get_family_lifecycle(family_id).await,
            Self::Memory(s) => s.get_family_lifecycle(family_id).await,
        }
    }

    async fn family_created_at(&self, family_id: Uuid) -> Result<Option<DateTime<Utc>>, CoreError> {
        match self {
            Self::Redis(s) => s.family_created_at(family_id).await,
            Self::Memory(s) => s.family_created_at(family_id).await,
        }
    }
}

impl BrowserTokenStore {
    /// All inherent (non-port) methods delegated. Handlers using the
    /// OAuth/MCP-specific creation surfaces call these on the enum.
    pub async fn create_consent_restricted_token_family(
        &self,
        user: &User,
        client_app: &ClientApp,
        user_agent: Option<String>,
        client_ip: Option<String>,
    ) -> Result<BrowserTokenSet, CoreError> {
        match self {
            Self::Redis(s) => {
                s.create_consent_restricted_token_family(user, client_app, user_agent, client_ip)
                    .await
            }
            Self::Memory(s) => {
                s.create_consent_restricted_token_family(user, client_app, user_agent, client_ip)
                    .await
            }
        }
    }

    pub async fn create_oauth_token_family(
        &self,
        user: &User,
        client_app: &ClientApp,
        user_agent: Option<String>,
        client_ip: Option<String>,
        openid_requested: bool,
    ) -> Result<BrowserTokenSet, CoreError> {
        match self {
            Self::Redis(s) => {
                s.create_oauth_token_family(
                    user,
                    client_app,
                    user_agent,
                    client_ip,
                    openid_requested,
                )
                .await
            }
            Self::Memory(s) => {
                s.create_oauth_token_family(
                    user,
                    client_app,
                    user_agent,
                    client_ip,
                    openid_requested,
                )
                .await
            }
        }
    }

    pub async fn create_mcp_token_family(
        &self,
        user: &User,
        client_app: &ClientApp,
        audience: &str,
        scopes: HashSet<CredentialScope>,
        user_agent: Option<String>,
        client_ip: Option<String>,
    ) -> Result<BrowserTokenSet, CoreError> {
        match self {
            Self::Redis(s) => {
                s.create_mcp_token_family(user, client_app, audience, scopes, user_agent, client_ip)
                    .await
            }
            Self::Memory(s) => {
                s.create_mcp_token_family(user, client_app, audience, scopes, user_agent, client_ip)
                    .await
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn create_mcp_token_family_for(
        &self,
        user: &User,
        client_app_id: Uuid,
        client_name: Option<String>,
        cimd_client_id: String,
        audience: &str,
        scopes: HashSet<CredentialScope>,
        user_agent: Option<String>,
        client_ip: Option<String>,
    ) -> Result<BrowserTokenSet, CoreError> {
        match self {
            Self::Redis(s) => {
                s.create_mcp_token_family_for(
                    user,
                    client_app_id,
                    client_name,
                    cimd_client_id,
                    audience,
                    scopes,
                    user_agent,
                    client_ip,
                )
                .await
            }
            Self::Memory(s) => {
                s.create_mcp_token_family_for(
                    user,
                    client_app_id,
                    client_name,
                    cimd_client_id,
                    audience,
                    scopes,
                    user_agent,
                    client_ip,
                )
                .await
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn create_external_mcp_token_family(
        &self,
        user: &User,
        client_app_id: Uuid,
        client_name: Option<String>,
        audience: &str,
        external_scopes: Vec<String>,
        entry_generation: i64,
        client_generation: Option<i64>,
        user_agent: Option<String>,
        client_ip: Option<String>,
    ) -> Result<ExternalFamilyIssuance, CoreError> {
        match self {
            Self::Redis(s) => {
                s.create_external_mcp_token_family(
                    user,
                    client_app_id,
                    client_name,
                    audience,
                    external_scopes,
                    entry_generation,
                    client_generation,
                    user_agent,
                    client_ip,
                )
                .await
            }
            Self::Memory(s) => {
                s.create_external_mcp_token_family(
                    user,
                    client_app_id,
                    client_name,
                    audience,
                    external_scopes,
                    entry_generation,
                    client_generation,
                    user_agent,
                    client_ip,
                )
                .await
            }
        }
    }

    pub async fn refresh_mcp(
        &self,
        refresh_token: &str,
        current: &BrowserRefreshTokenData,
        family: &McpFamilyContext,
        binding: &RefreshBinding,
    ) -> Result<BrowserTokenSet, RefreshError> {
        match self {
            Self::Redis(s) => s.refresh_mcp(refresh_token, current, family, binding).await,
            Self::Memory(s) => s.refresh_mcp(refresh_token, current, family, binding).await,
        }
    }

    pub async fn refresh_external_mcp(
        &self,
        refresh_token: &str,
        current: &BrowserRefreshTokenData,
        family: &McpFamilyContext,
        binding: &RefreshBinding,
    ) -> Result<OpaqueRefreshRotation, RefreshError> {
        match self {
            Self::Redis(s) => {
                s.refresh_external_mcp(refresh_token, current, family, binding)
                    .await
            }
            Self::Memory(s) => {
                s.refresh_external_mcp(refresh_token, current, family, binding)
                    .await
            }
        }
    }

    pub async fn lookup_refresh_context(
        &self,
        refresh_token: &str,
    ) -> Result<Option<BrowserRefreshTokenData>, CoreError> {
        match self {
            Self::Redis(s) => s.lookup_refresh_context(refresh_token).await,
            Self::Memory(s) => s.lookup_refresh_context(refresh_token).await,
        }
    }

    pub async fn lookup_refresh_family(
        &self,
        family_id: Uuid,
    ) -> Result<Option<McpFamilyContext>, CoreError> {
        match self {
            Self::Redis(s) => s.lookup_refresh_family(family_id).await,
            Self::Memory(s) => s.lookup_refresh_family(family_id).await,
        }
    }
}

pub enum ReauthStore {
    Redis(RedisReauthStore),
    Memory(MemoryReauthStore),
}

impl ReauthStore {
    pub async fn issue(&self, result: ReauthResult) -> Result<String, CoreError> {
        match self {
            Self::Redis(s) => s.issue(result).await,
            Self::Memory(s) => s.issue(result).await,
        }
    }

    pub async fn issue_with_ttl(
        &self,
        result: ReauthResult,
        ttl_seconds: u64,
    ) -> Result<String, CoreError> {
        match self {
            Self::Redis(s) => s.issue_with_ttl(result, ttl_seconds).await,
            Self::Memory(s) => s.issue_with_ttl(result, ttl_seconds).await,
        }
    }

    pub async fn consume(
        &self,
        token: &str,
        realm_id: &str,
        client_app_id: Uuid,
        user_id: &str,
        target: TargetOperation,
    ) -> Result<Result<(), ReauthConsumeError>, CoreError> {
        match self {
            Self::Redis(s) => {
                s.consume(token, realm_id, client_app_id, user_id, target)
                    .await
            }
            Self::Memory(s) => {
                s.consume(token, realm_id, client_app_id, user_id, target)
                    .await
            }
        }
    }
}

#[cfg(test)]
mod browser_token_tests {
    use super::*;
    use crate::redis::ManagerConfig;

    async fn browser_token_service() -> RedisBrowserTokenService {
        let manager = RedisConnectionManager::new(ManagerConfig {
            url: std::env::var("TEST_REDIS_URL")
                .unwrap_or_else(|_| "redis://127.0.0.1:6382/0".to_string()),
            default_db: 0,
            test_mode: true,
            test_db: 13,
        })
        .await
        .expect("browser token tests require Redis");
        init_authentication_functions(&manager)
            .await
            .expect("authentication functions should load");
        RedisBrowserTokenService::new(manager)
    }

    async fn reauth_store() -> RedisReauthStore {
        let manager = RedisConnectionManager::new(ManagerConfig {
            url: std::env::var("TEST_REDIS_URL")
                .unwrap_or_else(|_| "redis://127.0.0.1:6382/0".to_string()),
            default_db: 0,
            test_mode: true,
            test_db: 13,
        })
        .await
        .expect("reauth tests require Redis");
        init_authentication_functions(&manager)
            .await
            .expect("authentication functions should load");
        RedisReauthStore::new(manager)
    }

    fn reauth_result(client_app_id: Uuid, target: TargetOperation) -> ReauthResult {
        ReauthResult {
            realm_id: "reauth-realm".to_string(),
            client_app_id,
            user_id: "reauth-user".to_string(),
            target_operation: target,
            expires_at: Utc::now() + Duration::seconds(REAUTH_TTL_SECONDS as i64),
            consumed: false,
        }
    }

    #[tokio::test]
    async fn reauth_token_is_consumed_once() {
        let store = reauth_store().await;
        let client_app_id = Uuid::now_v7();
        let token = store
            .issue(reauth_result(
                client_app_id,
                TargetOperation::ChangePassword,
            ))
            .await
            .unwrap();

        assert_eq!(
            store
                .consume(
                    &token,
                    "reauth-realm",
                    client_app_id,
                    "reauth-user",
                    TargetOperation::ChangePassword,
                )
                .await
                .unwrap(),
            Ok(())
        );
        assert_eq!(
            store
                .consume(
                    &token,
                    "reauth-realm",
                    client_app_id,
                    "reauth-user",
                    TargetOperation::ChangePassword,
                )
                .await
                .unwrap(),
            Err(ReauthConsumeError::Consumed)
        );
    }

    #[tokio::test]
    async fn reauth_target_mismatch_does_not_consume_token() {
        let store = reauth_store().await;
        let client_app_id = Uuid::now_v7();
        let token = store
            .issue(reauth_result(client_app_id, TargetOperation::DeleteAccount))
            .await
            .unwrap();

        assert_eq!(
            store
                .consume(
                    &token,
                    "reauth-realm",
                    client_app_id,
                    "reauth-user",
                    TargetOperation::ChangePassword,
                )
                .await
                .unwrap(),
            Err(ReauthConsumeError::TargetMismatch)
        );
        assert!(
            store
                .consume(
                    &token,
                    "reauth-realm",
                    client_app_id,
                    "reauth-user",
                    TargetOperation::DeleteAccount,
                )
                .await
                .unwrap()
                .is_ok(),
            "a target mismatch must not burn a valid token"
        );
    }

    #[tokio::test]
    async fn reauth_expired_token_is_invalid() {
        let store = reauth_store().await;
        let client_app_id = Uuid::now_v7();
        let token = store
            .issue_with_ttl(
                reauth_result(client_app_id, TargetOperation::DeleteAccount),
                1,
            )
            .await
            .unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;

        assert_eq!(
            store
                .consume(
                    &token,
                    "reauth-realm",
                    client_app_id,
                    "reauth-user",
                    TargetOperation::DeleteAccount,
                )
                .await
                .unwrap(),
            Err(ReauthConsumeError::Invalid)
        );
    }

    async fn create_test_family(
        service: &RedisBrowserTokenService,
        client_app_id: Uuid,
        absolute_ttl_seconds: u64,
    ) -> BrowserTokenSet {
        service
            .create_family(
                format!("browser-token-realm-{}", Uuid::now_v7()),
                Uuid::now_v7().to_string(),
                client_app_id,
                CredentialClass::CustomUserUi,
                custom_user_ui_scopes(),
                None,
                None,
                absolute_ttl_seconds,
                Some("Test Client App".to_string()),
                Some("test-user-agent/1.0".to_string()),
                Some("203.0.113.7".to_string()),
                None,
            )
            .await
            .expect("test token family should be created")
    }

    #[tokio::test]
    async fn browser_token_access_lookup_stops_after_family_revocation() {
        let service = browser_token_service().await;
        let client_app_id = Uuid::now_v7();
        let tokens = create_test_family(&service, client_app_id, 60).await;

        let access = service
            .lookup_access_token(&tokens.access_token)
            .await
            .expect("access lookup should succeed")
            .expect("newly issued access token should exist");
        assert_eq!(access.client_app_id, client_app_id);
        assert_eq!(access.credential_class, CredentialClass::CustomUserUi);

        service
            .revoke_family(access.family_id)
            .await
            .expect("family revocation should succeed");
        assert!(
            service
                .lookup_access_token(&tokens.access_token)
                .await
                .expect("revoked access lookup should succeed")
                .is_none(),
            "family revocation must invalidate every access token"
        );
    }

    #[tokio::test]
    async fn browser_token_first_party_family_contains_full_scope() {
        let service = browser_token_service().await;
        let tokens = service
            .create_family(
                format!("first-party-realm-{}", Uuid::now_v7()),
                Uuid::now_v7().to_string(),
                Uuid::now_v7(),
                CredentialClass::FirstParty,
                first_party_scopes(),
                None,
                None,
                60,
                Some("First-Party App".to_string()),
                Some("test-user-agent/1.0".to_string()),
                Some("203.0.113.7".to_string()),
                None,
            )
            .await
            .expect("first-party token family should be created");
        let access = service
            .lookup_access_token(&tokens.access_token)
            .await
            .expect("first-party access lookup should succeed")
            .expect("first-party access token should exist");
        assert_eq!(access.credential_class, CredentialClass::FirstParty);
        assert_eq!(
            access.allowed_scopes,
            first_party_scopes(),
            "Herald's first-party token must retain the complete browser capability set"
        );
    }

    #[tokio::test]
    async fn browser_token_refresh_rotates_refresh_token() {
        let service = browser_token_service().await;
        let client_app_id = Uuid::now_v7();
        let initial = create_test_family(&service, client_app_id, 60).await;

        let rotated = service
            .refresh(&initial.refresh_token)
            .await
            .expect("current refresh token should rotate");
        let rotated_again = service
            .refresh(&rotated.refresh_token)
            .await
            .expect("successor refresh token should rotate");

        assert_ne!(initial.access_token, rotated.access_token);
        assert_ne!(initial.refresh_token, rotated.refresh_token);
        assert_ne!(rotated.refresh_token, rotated_again.refresh_token);
        assert_ne!(rotated.access_token, rotated_again.access_token);
    }

    #[tokio::test]
    async fn browser_token_concurrent_refresh_allows_only_one_rotation() {
        let service = browser_token_service().await;
        let client_app_id = Uuid::now_v7();
        let initial = create_test_family(&service, client_app_id, 60).await;

        let (first, second) = tokio::join!(
            service.refresh(&initial.refresh_token),
            service.refresh(&initial.refresh_token)
        );

        assert_eq!(usize::from(first.is_ok()) + usize::from(second.is_ok()), 1);
        assert!(matches!(
            (first, second),
            (Ok(_), Err(RefreshError::ReuseDetected)) | (Err(RefreshError::ReuseDetected), Ok(_))
        ));
    }

    #[tokio::test]
    async fn browser_token_reuse_revokes_the_successor_family() {
        let service = browser_token_service().await;
        let client_app_id = Uuid::now_v7();
        let initial = create_test_family(&service, client_app_id, 60).await;
        let rotated = service
            .refresh(&initial.refresh_token)
            .await
            .expect("first use should rotate");

        assert_eq!(
            service.refresh(&initial.refresh_token).await,
            Err(RefreshError::ReuseDetected)
        );
        assert_eq!(
            service.refresh(&rotated.refresh_token).await,
            Err(RefreshError::Invalid)
        );
    }

    #[tokio::test]
    async fn browser_token_absolute_ttl_rejects_refresh() {
        let service = browser_token_service().await;
        let client_app_id = Uuid::now_v7();
        let initial = create_test_family(&service, client_app_id, 1).await;

        tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;

        assert_eq!(
            service.refresh(&initial.refresh_token).await,
            Err(RefreshError::Invalid)
        );
    }

    // Helper: create a family bound to a known user_id so list_user_sessions can
    // enumerate it. Returns the access-token lookup result (to get family_id).
    async fn create_test_family_for_user(
        service: &RedisBrowserTokenService,
        realm_id: String,
        user_id: String,
        client_app_id: Uuid,
        ttl_seconds: u64,
        user_agent: Option<String>,
        client_ip: Option<String>,
    ) -> Uuid {
        let tokens = service
            .create_family(
                realm_id,
                user_id,
                client_app_id,
                CredentialClass::CustomUserUi,
                custom_user_ui_scopes(),
                None,
                None,
                ttl_seconds,
                Some("Test Client App".to_string()),
                user_agent,
                client_ip,
                None,
            )
            .await
            .expect("test token family should be created");
        service
            .lookup_access_token(&tokens.access_token)
            .await
            .expect("access lookup should succeed")
            .expect("access token should exist")
            .family_id
    }

    #[tokio::test]
    async fn list_user_sessions_returns_active_with_meta() {
        let service = browser_token_service().await;
        let client_app_id = Uuid::now_v7();
        let user_id = format!("list-user-{}", Uuid::now_v7());
        let family_id = create_test_family_for_user(
            &service,
            "list-realm".to_string(),
            user_id.clone(),
            client_app_id,
            60,
            Some("Mozilla/5.0 UA".to_string()),
            Some("198.51.100.4".to_string()),
        )
        .await;

        let sessions = service
            .list_user_sessions(&user_id)
            .await
            .expect("list should succeed");
        assert_eq!(sessions.len(), 1, "exactly one active session expected");
        let session = &sessions[0];
        assert_eq!(session.family_id, family_id);
        assert_eq!(session.realm_id, "list-realm");
        assert_eq!(session.client_app_id, client_app_id);
        assert_eq!(
            session.client_app_name.as_deref(),
            Some("Test Client App"),
            "meta-driven client_app_name must be populated"
        );
        assert_eq!(session.user_agent.as_deref(), Some("Mozilla/5.0 UA"));
        assert_eq!(session.client_ip.as_deref(), Some("198.51.100.4"));
        assert!(
            session.created_at.is_some(),
            "meta-driven created_at must be populated"
        );
    }

    #[tokio::test]
    async fn list_user_sessions_filters_revoked_and_expired() {
        let service = browser_token_service().await;
        let client_app_id = Uuid::now_v7();
        let user_id = format!("list-filter-user-{}", Uuid::now_v7());

        // Family A: stays active.
        let _active = create_test_family_for_user(
            &service,
            "filter-realm".to_string(),
            user_id.clone(),
            client_app_id,
            60,
            None,
            None,
        )
        .await;
        // Family B: gets revoked.
        let revoked_family = create_test_family_for_user(
            &service,
            "filter-realm".to_string(),
            user_id.clone(),
            client_app_id,
            60,
            None,
            None,
        )
        .await;
        // Family C: short TTL so it expires.
        let _expired = create_test_family_for_user(
            &service,
            "filter-realm".to_string(),
            user_id.clone(),
            client_app_id,
            1,
            None,
            None,
        )
        .await;

        service
            .revoke_family(revoked_family)
            .await
            .expect("revocation should succeed");

        // Let the short-TTL family expire.
        tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;

        let sessions = service
            .list_user_sessions(&user_id)
            .await
            .expect("list should succeed");
        assert_eq!(
            sessions.len(),
            1,
            "only the non-revoked, non-expired family should remain"
        );
        assert_ne!(sessions[0].family_id, revoked_family);
    }

    #[tokio::test]
    async fn list_user_sessions_handles_missing_meta_for_legacy_families() {
        let service = browser_token_service().await;
        let client_app_id = Uuid::now_v7();
        let user_id = format!("legacy-user-{}", Uuid::now_v7());

        // Create a real family, then delete its meta to simulate a legacy
        // session created before the metadata index existed.
        let family_id = create_test_family_for_user(
            &service,
            "legacy-realm".to_string(),
            user_id.clone(),
            client_app_id,
            60,
            Some("UA".to_string()),
            None,
        )
        .await;
        {
            let mut conn = service
                .manager
                .get()
                .await
                .expect("connection should be available");
            let _: () = conn
                .del(browser_family_meta_key(family_id))
                .await
                .expect("meta delete should succeed");
        }

        let sessions = service
            .list_user_sessions(&user_id)
            .await
            .expect("list should succeed");
        assert_eq!(sessions.len(), 1, "legacy family still listed");
        let session = &sessions[0];
        assert_eq!(session.family_id, family_id);
        assert!(
            session.client_app_name.is_none(),
            "missing meta → client_app_name is None"
        );
        assert!(session.user_agent.is_none());
        assert!(session.client_ip.is_none());
        assert!(session.created_at.is_none());
    }

    #[tokio::test]
    async fn revoke_family_also_clears_meta() {
        let service = browser_token_service().await;
        let client_app_id = Uuid::now_v7();
        let user_id = format!("revoke-meta-user-{}", Uuid::now_v7());
        let family_id = create_test_family_for_user(
            &service,
            "revoke-meta-realm".to_string(),
            user_id,
            client_app_id,
            60,
            Some("UA".to_string()),
            None,
        )
        .await;

        let meta_key = browser_family_meta_key(family_id);
        {
            let mut conn = service
                .manager
                .get()
                .await
                .expect("connection should be available");
            let exists: bool = conn.exists(&meta_key).await.expect("EXISTS should succeed");
            assert!(exists, "meta must exist right after family creation");
        }

        service
            .revoke_family(family_id)
            .await
            .expect("revocation should succeed");

        let mut conn = service
            .manager
            .get()
            .await
            .expect("connection should be available");
        let exists: bool = conn.exists(&meta_key).await.expect("EXISTS should succeed");
        assert!(
            !exists,
            "revocation must DEL the session metadata hash as well"
        );
    }

    #[tokio::test]
    async fn create_family_writes_meta_with_ttl() {
        let service = browser_token_service().await;
        let client_app_id = Uuid::now_v7();
        let ttl = 120u64;
        let family_id = create_test_family_for_user(
            &service,
            "meta-ttl-realm".to_string(),
            format!("meta-ttl-user-{}", Uuid::now_v7()),
            client_app_id,
            ttl,
            Some("UA".to_string()),
            None,
        )
        .await;

        let mut conn = service
            .manager
            .get()
            .await
            .expect("connection should be available");
        let meta_key = browser_family_meta_key(family_id);
        let exists: bool = conn.exists(&meta_key).await.expect("EXISTS should succeed");
        assert!(exists, "meta must exist right after family creation");
        let ttl_seconds: i64 = conn.ttl(&meta_key).await.expect("TTL should succeed");
        assert!(
            ttl_seconds > 0,
            "meta TTL must be positive, got {ttl_seconds}"
        );
        assert!(
            ttl_seconds <= ttl as i64,
            "meta TTL must not exceed refresh_absolute_ttl_seconds ({ttl}), got {ttl_seconds}"
        );
    }
}

#[cfg(test)]
mod memory_backend_tests {
    use super::*;
    use herald_domain::user::entities::UserStatus;

    fn fixture_user() -> User {
        User {
            id: Uuid::now_v7(),
            realm_id: "realm-1".to_string(),
            email: "user@test.local".to_string(),
            nickname: None,
            password_hash: None,
            provider_ids: Vec::new(),
            status: UserStatus::Normal,
            phone: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    fn fixture_client_app(is_first_party: bool) -> ClientApp {
        ClientApp {
            id: Uuid::now_v7(),
            realm_id: "realm-1".to_string(),
            client_id: "test-client".to_string(),
            name: "test-app".to_string(),
            description: None,
            redirect_uris: Vec::new(),
            allowed_origins: Vec::new(),
            email_verify_return_url: None,
            password_reset_return_url: None,
            browser_refresh_absolute_ttl_seconds: 60_000,
            is_first_party,
            enabled: true,
            icon_url: None,
            client_secret: None,
            device_code_grant_enabled: false,
            turnstile_enabled: false,
            turnstile_site_key: None,
            turnstile_secret_key: None,
            mcp_token_generation: 0,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    fn memory_service() -> MemoryBrowserTokenService {
        MemoryBrowserTokenService::new()
    }

    fn memory_reauth() -> MemoryReauthStore {
        MemoryReauthStore::new()
    }

    fn reauth_result(client_app_id: Uuid, target: TargetOperation) -> ReauthResult {
        ReauthResult {
            realm_id: "reauth-realm".to_string(),
            client_app_id,
            user_id: "reauth-user".to_string(),
            target_operation: target,
            expires_at: Utc::now() + Duration::seconds(REAUTH_TTL_SECONDS as i64),
            consumed: false,
        }
    }

    // GWT: a reauth ticket proves a sensitive operation was re-authorized.
    // Two submissions of one ticket must not both act: exactly the first
    // consume succeeds, everything else is rejected.
    #[tokio::test]
    async fn memory_reauth_token_is_consumed_once() {
        let store = memory_reauth();
        let client_app_id = Uuid::now_v7();
        let token = store
            .issue(reauth_result(
                client_app_id,
                TargetOperation::ChangePassword,
            ))
            .await
            .unwrap();

        let first = store
            .consume(
                &token,
                "reauth-realm",
                client_app_id,
                "reauth-user",
                TargetOperation::ChangePassword,
            )
            .await
            .unwrap();
        assert!(first.is_ok(), "first consume must succeed");

        let second = store
            .consume(
                &token,
                "reauth-realm",
                client_app_id,
                "reauth-user",
                TargetOperation::ChangePassword,
            )
            .await
            .unwrap();
        assert_eq!(second, Err(ReauthConsumeError::Consumed));
    }

    // GWT: a reauth ticket is bound to its realm/client/user/target; a
    // mismatched binding must not act as the ticket, and failed attempts
    // must not consume it.
    #[tokio::test]
    async fn memory_reauth_rejects_mismatched_binding() {
        let store = memory_reauth();
        let client_app_id = Uuid::now_v7();
        let token = store
            .issue(reauth_result(
                client_app_id,
                TargetOperation::ChangePassword,
            ))
            .await
            .unwrap();

        let wrong_target = store
            .consume(
                &token,
                "reauth-realm",
                client_app_id,
                "reauth-user",
                TargetOperation::DeleteAccount,
            )
            .await
            .unwrap();
        assert_eq!(wrong_target, Err(ReauthConsumeError::TargetMismatch));

        let wrong_realm = store
            .consume(
                &token,
                "other-realm",
                client_app_id,
                "reauth-user",
                TargetOperation::ChangePassword,
            )
            .await
            .unwrap();
        assert_eq!(wrong_realm, Err(ReauthConsumeError::Invalid));

        let correct = store
            .consume(
                &token,
                "reauth-realm",
                client_app_id,
                "reauth-user",
                TargetOperation::ChangePassword,
            )
            .await
            .unwrap();
        assert!(correct.is_ok());
    }

    // GWT: refresh rotates the pair — the old refresh token becomes
    // reuse-detected, and reuse detection revokes the WHOLE family
    // (stolen-token defense): even the NEW pair is dead afterwards.
    #[tokio::test]
    async fn memory_refresh_rotation_and_reuse_revokes_family() {
        let service = memory_service();
        let user = fixture_user();
        let client_app = fixture_client_app(true);

        let set = service
            .create_first_party_token_family(&user, &client_app, None, None)
            .await
            .unwrap();

        let refreshed = service.refresh(&set.refresh_token).await.unwrap();
        assert_ne!(refreshed.refresh_token, set.refresh_token);

        // Replaying the OLD refresh token must be detected...
        let reuse = service.refresh(&set.refresh_token).await.unwrap_err();
        assert_eq!(reuse, RefreshError::ReuseDetected);
        // ...and the whole family must now be dead:
        assert_eq!(
            service
                .lookup_access_token(&refreshed.access_token)
                .await
                .unwrap(),
            None,
            "reuse detection must revoke the new access token too"
        );
        let refreshed_again = service.refresh(&refreshed.refresh_token).await.unwrap_err();
        assert_eq!(refreshed_again, RefreshError::Invalid);
    }

    // GWT: an access token issued by a memory family authenticates with the
    // family's identity until expiry, and dies after family revocation; the
    // session disappears from the user's listing.
    #[tokio::test]
    async fn memory_family_issue_revoke_lookup() {
        let service = memory_service();
        let user = fixture_user();
        let client_app = fixture_client_app(false);

        let set = service
            .create_token_family(&user, &client_app, None, None)
            .await
            .unwrap();
        assert_eq!(
            service
                .list_user_sessions(&user.id.to_string())
                .await
                .unwrap()
                .len(),
            1
        );

        let looked_up = service
            .lookup_access_token(&set.access_token)
            .await
            .unwrap()
            .expect("fresh access token must resolve");
        assert_eq!(looked_up.user_id, user.id.to_string());
        assert_eq!(looked_up.realm_id, "realm-1");
        assert_eq!(looked_up.credential_class, CredentialClass::CustomUserUi);

        let family_id = looked_up.family_id;
        service.revoke_family(family_id).await.unwrap();

        assert_eq!(
            service
                .lookup_access_token(&set.access_token)
                .await
                .unwrap(),
            None
        );
        let refresh_err = service.refresh(&set.refresh_token).await.unwrap_err();
        assert_eq!(refresh_err, RefreshError::Invalid);
        assert!(
            service
                .list_user_sessions(&user.id.to_string())
                .await
                .unwrap()
                .is_empty()
        );
    }

    // GWT: a consent-restricted family NEVER backfills to the full portal
    // scope list on refresh — the frozen set IS the consent boundary.
    #[tokio::test]
    async fn memory_consent_restricted_scopes_do_not_backfill() {
        let service = memory_service();
        let user = fixture_user();
        let client_app = fixture_client_app(false);

        let set = service
            .create_consent_restricted_token_family(&user, &client_app, None, None)
            .await
            .unwrap();
        let refreshed = service.refresh(&set.refresh_token).await.unwrap();

        let data = service
            .lookup_access_token(&refreshed.access_token)
            .await
            .unwrap()
            .expect("refreshed access token must resolve");
        assert_eq!(data.allowed_scopes, consent_restricted_scopes());
    }
}
