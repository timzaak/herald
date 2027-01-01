use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Duration, Utc};
use rand::{TryRng, rngs::SysRng};
use redis::AsyncCommands;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use uuid::Uuid;

use crate::redis::RedisConnectionManager;
use herald_domain::authentication::{
    AuthMethod, CredentialClass, CredentialScope,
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

/// External JWT `exp` aligns with the browser-token TTL so the revoke story
/// ("survives at most one short validity window") has a single number everywhere.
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
  -- Step-up may have completed since the Rust caller read the family.
  local access = args[4]
  if family.mfa_verified then
    local record = cjson.decode(access)
    -- cjson re-encodes a decoded empty table as {} (serde rejects that for a set).
    if next(record.allowed_scopes or {}) == nil then
      record.allowed_scopes = cjson.empty_array
    end
    record.mfa_verified = true
    access = cjson.encode(record)
  end
  redis.call('SETEX', keys[3], args[3], access)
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
  -- Step-up may have completed since the Rust caller read the family.
  local access = args[4]
  if family.mfa_verified then
    local record = cjson.decode(access)
    -- cjson re-encodes a decoded empty table as {} (serde rejects that for a set).
    if next(record.allowed_scopes or {}) == nil then
      record.allowed_scopes = cjson.empty_array
    end
    record.mfa_verified = true
    access = cjson.encode(record)
  end
  redis.call('SETEX', keys[3], args[3], access)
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
return cjson.encode(result)
end

-- Atomic epoch bump + kept-family advance for revoke_user_families_except:
-- INCR, the family rewrite, and the rewrite of the kept family's live
-- access-token records happen in one function so a concurrent
-- browser_token_refresh rotation cannot interleave between them and clobber
-- the advanced epoch with a stale snapshot.
local function revoke_user_families_except(keys, args)
  local new_epoch = redis.call('INCR', keys[1])
  local raw = redis.call('GET', keys[2])
  if raw then
    local family = cjson.decode(raw)
    if family.user_id == args[1] and not family.revoked then
      family.user_epoch = new_epoch
      redis.call('SET', keys[2], cjson.encode(family), 'KEEPTTL')
      -- Access-token records embed the epoch at mint and lookup compares that
      -- embedded value, so advance every live AT of the kept family or its
      -- pre-bump tokens die. cjson re-encodes a decoded empty table as {}
      -- (serde rejects that for a set): restore [] for empty allowed_scopes.
      local digests = family.access_digests
      if digests then
        for _, digest in ipairs(digests) do
          local at_key = 'bt:at:' .. digest
          local at_raw = redis.call('GET', at_key)
          if at_raw then
            local at = cjson.decode(at_raw)
            if next(at.allowed_scopes or {}) == nil then
              at.allowed_scopes = cjson.empty_array
            end
            at.user_epoch = new_epoch
            redis.call('SET', at_key, cjson.encode(at), 'KEEPTTL')
          end
        end
      end
    end
  end
  return 'OK'
end

redis.register_function('browser_token_create_family', browser_token_create_family)
redis.register_function('browser_token_refresh', browser_token_refresh)
redis.register_function('browser_token_revoke_family', browser_token_revoke_family)
redis.register_function('browser_token_refresh_mcp', browser_token_refresh_mcp)
redis.register_function('browser_token_create_family_external', browser_token_create_family_external)
redis.register_function('browser_token_refresh_mcp_external', browser_token_refresh_mcp_external)
redis.register_function('revoke_user_families_except', revoke_user_families_except)
local function mark_mfa(keys,args)
 local raw=redis.call('GET',keys[1])
 if not raw then return 0 end
 local f=cjson.decode(raw)
 if f.revoked then return 0 end
 f.mfa_verified=true
 redis.call('SET',keys[1],cjson.encode(f),'KEEPTTL')
 for _,d in ipairs(f.access_digests or {}) do
  local key='bt:at:'..d
  local v=redis.call('GET',key)
  if v then
   local at=cjson.decode(v)
   -- cjson re-encodes a decoded empty table as {} (serde rejects that for a set).
   if next(at.allowed_scopes or {}) == nil then
    at.allowed_scopes=cjson.empty_array
   end
   at.mfa_verified=true
   redis.call('SET',key,cjson.encode(at),'KEEPTTL')
  end
 end
 local meta=redis.call('GET',keys[2])
 if meta then
  local m=cjson.decode(meta)
  if args[1] ~= '' then m.auth_ceremony_at=tonumber(args[1]) end
  m.mfa_verified=true
  redis.call('SET',keys[2],cjson.encode(m),'KEEPTTL')
 end
 return 1
end
redis.register_function('mark_mfa',mark_mfa)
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

/// Bindings come from the family record in Redis only — never from request parameters.
#[derive(Debug, Clone)]
pub struct McpFamilyContext {
    pub realm_id: String,
    pub client_app_id: Uuid,
    pub credential_class: CredentialClass,
    pub audience: Option<String>,
    pub mcp_token_generation: Option<i64>,
    pub allowed_scopes: HashSet<CredentialScope>,
    /// True exactly for external-resource families: JWT-only credentials,
    /// entry-whitelisted audience, refresh rechecks entry state.
    pub external_family: bool,
    /// Scope-less external families are legitimate — the bool flag carries the class distinction.
    pub external_scopes: Option<Vec<String>>,
    /// client_app `mcp_token_generation` at issuance; `None` for CIMD/browser families.
    pub client_generation: Option<i64>,
    /// CIMD https identity restored onto every refreshed access record
    /// (the `/mcp` middleware reads it from there; no client_app row).
    pub cimd_client_id: Option<String>,
    pub auth_method: AuthMethod,
    pub user_epoch: u64,
    pub user_client_epoch: u64,
    pub mfa_verified: bool,
    pub client_epoch: u64,
}

/// Epochs minted at issuance; supersession compares them against the epochs
/// live at check time, uniformly across record types.
trait RevocationMintedEpochs {
    fn minted_epochs(&self) -> (u64, u64, u64);
}

impl RevocationMintedEpochs for BrowserTokenFamilyData {
    fn minted_epochs(&self) -> (u64, u64, u64) {
        (self.user_epoch, self.client_epoch, self.user_client_epoch)
    }
}

impl RevocationMintedEpochs for McpFamilyContext {
    fn minted_epochs(&self) -> (u64, u64, u64) {
        (self.user_epoch, self.client_epoch, self.user_client_epoch)
    }
}

impl<T: RevocationMintedEpochs> RevocationMintedEpochs for &T {
    fn minted_epochs(&self) -> (u64, u64, u64) {
        (**self).minted_epochs()
    }
}

impl RevocationMintedEpochs for BrowserAccessTokenData {
    fn minted_epochs(&self) -> (u64, u64, u64) {
        (self.user_epoch, self.client_epoch, self.user_client_epoch)
    }
}

fn epochs_superseded(cur: (u64, u64, u64), minted: &impl RevocationMintedEpochs) -> bool {
    let (cur_user_epoch, cur_client_epoch, cur_uc) = cur;
    let (user_epoch, client_epoch, user_client_epoch) = minted.minted_epochs();
    cur_uc > user_client_epoch || cur_user_epoch > user_epoch || cur_client_epoch > client_epoch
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

fn browser_user_epoch_key(user_id: &str) -> String {
    format!("bt:user_epoch:{user_id}")
}

fn browser_client_epoch_key(client_app_id: Uuid) -> String {
    format!("bt:client_epoch:{client_app_id}")
}

fn generate_opaque_token() -> String {
    let mut bytes = [0_u8; 32];
    SysRng
        .try_fill_bytes(&mut bytes)
        .expect("OS random source failed");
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
        // Preferred-locale (email language) writes ride the same face.
        ProfileWriteLocale,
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
        ProfileWriteAttributes,
        ProfileWriteLocale,
        ChangePassword,
        ChangeEmail,
        DeleteAccount,
        TotpManage,
        PasskeyManage,
        // Phone bind/unbind is first-party-only by design.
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
                | CredentialScope::McpAdminRead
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

    /// TTL override for test fixtures: plant a ticket past its Redis expiry
    /// without lying about `expires_at` (the Lua consume path ignores it).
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
    ) -> Result<Result<ReauthResult, ReauthConsumeError>, CoreError> {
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
            json if json.starts_with('{') => Ok(serde_json::from_str(json)?),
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
    /// `openid`-consented flows carry it onto every refreshed access token
    /// (OIDC Core §5.3.1 identity-claims gate).
    #[serde(default, skip_serializing_if = "HashSet::is_empty")]
    allowed_scopes: HashSet<CredentialScope>,
    /// Authentication method that established this session family (US-SP-008).
    #[serde(default)]
    auth_method: AuthMethod,
    /// RFC 8707 audience, MCP families only; `#[serde(default)]` for pre-MCP families.
    #[serde(default)]
    audience: Option<String>,
    /// Stale vs the client_app row = client disabled, family dead.
    #[serde(default)]
    mcp_token_generation: Option<i64>,
    /// cjson cannot round-trip `[]` (comes back `{}`) in the rotation Lua, so
    /// collections are omitted-when-empty; the class distinction rides this
    /// bool, not `external_scopes`'s presence.
    #[serde(default, skip_serializing_if = "is_false")]
    external_family: bool,
    #[serde(default, skip_serializing_if = "scope_list_empty")]
    external_scopes: Option<Vec<String>>,
    #[serde(default)]
    client_generation: Option<i64>,
    /// `#[serde(default)]`: pre-field families must keep parsing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cimd_client_id: Option<String>,
    #[serde(default)]
    user_epoch: u64,
    #[serde(default)]
    user_client_epoch: u64,
    #[serde(default)]
    mfa_verified: bool,
    #[serde(default)]
    client_epoch: u64,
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

// Listing-only display fields, written independently so the hot path stays decoupled.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct BrowserTokenFamilyMeta {
    client_app_name: Option<String>,
    user_agent: Option<String>,
    client_ip: Option<String>,
    created_at: i64,
    /// Timestamp of the last factor-verified login/reauth ceremony.
    /// `None` for non-ceremony issuances (device grant, or legacy records).
    #[serde(default)]
    auth_ceremony_at: Option<i64>,
    #[serde(default)]
    mfa_verified: bool,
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

    /// `Ok(None)` when absent; malformed JSON is a hard error.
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

    /// The frozen set IS the consent boundary (no marker column) — backfill
    /// treats an exact match as "do not widen".
    /// Minimal family after valid credentials when legal consent blocks a
    /// normal session: no application access, but the deletion right survives.
    pub async fn create_consent_restricted_token_family(
        &self,
        user: &User,
        client_app: &ClientApp,
        user_agent: Option<String>,
        client_ip: Option<String>,
    ) -> Result<BrowserTokenSet, CoreError> {
        self.create_consent_restricted_token_family_with_auth_method(
            user,
            client_app,
            user_agent,
            client_ip,
            AuthMethod::Unknown,
        )
        .await
    }

    pub async fn create_consent_restricted_token_family_with_auth_method(
        &self,
        user: &User,
        client_app: &ClientApp,
        user_agent: Option<String>,
        client_ip: Option<String>,
        auth_method: AuthMethod,
    ) -> Result<BrowserTokenSet, CoreError> {
        self.create_family(
            user.realm_id.clone(),
            user.id.to_string(),
            client_app.id,
            CredentialClass::CustomUserUi,
            consent_restricted_scopes(),
            auth_method,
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

    async fn read_epochs(
        connection: &mut redis::aio::ConnectionManager,
        user_id: &str,
        client_app_id: Uuid,
    ) -> Result<(u64, u64, u64), CoreError> {
        let keys = [
            browser_user_epoch_key(user_id),
            browser_client_epoch_key(client_app_id),
            format!("bt:uc_epoch:{user_id}:{client_app_id}"),
        ];
        let values: Vec<Option<u64>> = redis::cmd("MGET")
            .arg(&keys)
            .query_async(connection)
            .await?;
        let user_epoch = values.first().copied().flatten().unwrap_or(0);
        let client_epoch = values.get(1).copied().flatten().unwrap_or(0);
        let user_client_epoch = values.get(2).copied().flatten().unwrap_or(0);
        Ok((user_epoch, client_epoch, user_client_epoch))
    }

    pub async fn create_first_party_token_family_with_ceremony_at(
        &self,
        user: &User,
        client_app: &ClientApp,
        user_agent: Option<String>,
        client_ip: Option<String>,
        auth_method: AuthMethod,
        auth_ceremony_at: Option<DateTime<Utc>>,
    ) -> Result<BrowserTokenSet, CoreError> {
        self.create_first_party_token_family_with_ceremony_and_ttl(
            user,
            client_app,
            user_agent,
            client_ip,
            auth_method,
            auth_ceremony_at,
            None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn create_first_party_token_family_with_ceremony_and_ttl(
        &self,
        user: &User,
        client_app: &ClientApp,
        user_agent: Option<String>,
        client_ip: Option<String>,
        auth_method: AuthMethod,
        auth_ceremony_at: Option<DateTime<Utc>>,
        max_absolute_ttl_seconds: Option<u64>,
    ) -> Result<BrowserTokenSet, CoreError> {
        if !client_app.is_first_party {
            return Err(CoreError::Forbidden(
                "First-party token requires a first-party Client App".to_string(),
            ));
        }
        let client_ttl = client_app.browser_refresh_absolute_ttl_seconds.max(1) as u64;
        let absolute_ttl_seconds = max_absolute_ttl_seconds
            .map(|cap| cap.max(1).min(client_ttl))
            .unwrap_or(client_ttl);
        self.create_family_with_ceremony_at(
            user.realm_id.clone(),
            user.id.to_string(),
            client_app.id,
            CredentialClass::FirstParty,
            first_party_scopes(),
            auth_method,
            None,
            None,
            absolute_ttl_seconds,
            Some(client_app.name.clone()),
            user_agent,
            client_ip,
            None,
            auth_ceremony_at,
        )
        .await
    }

    pub async fn family_absolute_expires_at(
        &self,
        family_id: Uuid,
    ) -> Result<Option<i64>, CoreError> {
        let mut connection = self.get_connection().await?;
        let raw: Option<String> = connection.get(browser_family_key(family_id)).await?;
        let Some(raw) = raw else {
            return Ok(None);
        };
        let family: BrowserTokenFamilyData = serde_json::from_str(&raw)?;
        if family.revoked {
            return Ok(None);
        }
        Ok(Some(family.absolute_expires_at_ts))
    }

    pub async fn family_auth_ceremony_at(
        &self,
        family_id: Uuid,
    ) -> Result<Option<DateTime<Utc>>, CoreError> {
        let mut connection = self.get_connection().await?;
        let Some(meta) = Self::read_family_meta(&mut connection, family_id).await? else {
            return Ok(None);
        };
        Ok(meta
            .auth_ceremony_at
            .and_then(|ts| DateTime::<Utc>::from_timestamp(ts, 0)))
    }

    #[allow(clippy::too_many_arguments)]
    async fn create_family(
        &self,
        realm_id: String,
        user_id: String,
        client_app_id: Uuid,
        credential_class: CredentialClass,
        allowed_scopes: HashSet<CredentialScope>,
        auth_method: AuthMethod,
        audience: Option<String>,
        mcp_token_generation: Option<i64>,
        refresh_absolute_ttl_seconds: u64,
        client_app_name: Option<String>,
        user_agent: Option<String>,
        client_ip: Option<String>,
        cimd_client_id: Option<String>,
    ) -> Result<BrowserTokenSet, CoreError> {
        self.create_family_with_ceremony_at(
            realm_id,
            user_id,
            client_app_id,
            credential_class,
            allowed_scopes,
            auth_method,
            audience,
            mcp_token_generation,
            refresh_absolute_ttl_seconds,
            client_app_name,
            user_agent,
            client_ip,
            cimd_client_id,
            (credential_class != CredentialClass::Mcp).then(Utc::now),
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn create_family_with_ceremony_at(
        &self,
        realm_id: String,
        user_id: String,
        client_app_id: Uuid,
        credential_class: CredentialClass,
        allowed_scopes: HashSet<CredentialScope>,
        auth_method: AuthMethod,
        audience: Option<String>,
        mcp_token_generation: Option<i64>,
        refresh_absolute_ttl_seconds: u64,
        client_app_name: Option<String>,
        user_agent: Option<String>,
        client_ip: Option<String>,
        cimd_client_id: Option<String>,
        auth_ceremony_at: Option<DateTime<Utc>>,
    ) -> Result<BrowserTokenSet, CoreError> {
        let mut connection = self.get_connection().await?;
        let (user_epoch, client_epoch, user_client_epoch) =
            Self::read_epochs(&mut connection, &user_id, client_app_id).await?;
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
            auth_method,
            audience: audience.clone(),
            mcp_token_generation,
            cimd_client_id: cimd_client_id.clone(),
            user_epoch,
            user_client_epoch,
            mfa_verified: matches!(auth_method, AuthMethod::Passkey),
            client_epoch,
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
            auth_method,
            audience,
            mcp_token_generation,
            external_family: false,
            external_scopes: None,
            client_generation: None,
            cimd_client_id,
            user_epoch,
            user_client_epoch,
            mfa_verified: matches!(auth_method, AuthMethod::Passkey),
            client_epoch,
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
            mfa_verified: matches!(auth_method, AuthMethod::Passkey),
            auth_ceremony_at: auth_ceremony_at.map(|dt| dt.timestamp()),
        };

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

        // Best-effort meta write: the family record is already committed and
        // authoritative; a failure only degrades session listing.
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

    /// Unlike the login-side creators, the exchange knows whether the flow
    /// carried `openid` (and dual-authorized `phone`) — they ride the family
    /// and every refreshed token so userinfo can enforce OIDC Core §5.3.1 & §5.4.
    #[allow(clippy::too_many_arguments)]
    pub async fn create_oauth_token_family(
        &self,
        user: &User,
        client_app: &ClientApp,
        user_agent: Option<String>,
        client_ip: Option<String>,
        openid_requested: bool,
        phone_scope_granted: bool,
        auth_method: AuthMethod,
        ceremony_at: Option<DateTime<Utc>>,
    ) -> Result<BrowserTokenSet, CoreError> {
        let (credential_class, mut scopes) = if client_app.is_first_party {
            (CredentialClass::FirstParty, first_party_scopes())
        } else {
            (CredentialClass::CustomUserUi, custom_user_ui_scopes())
        };
        if openid_requested {
            scopes.insert(CredentialScope::Openid);
        }
        if phone_scope_granted {
            scopes.insert(CredentialScope::PhoneRead);
        }
        self.create_family_with_ceremony_at(
            user.realm_id.clone(),
            user.id.to_string(),
            client_app.id,
            credential_class,
            scopes,
            auth_method,
            None,
            None,
            client_app.browser_refresh_absolute_ttl_seconds as u64,
            Some(client_app.name.clone()),
            user_agent,
            client_ip,
            None,
            ceremony_at,
        )
        .await
    }

    /// Bound to the canonical MCP `audience` and the client's current
    /// `mcp_token_generation`; MCP families carry only the four read scopes
    /// (preset and CIMD paths never diverge on what they accept).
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
            AuthMethod::Unknown,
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

        // Browser-only: MCP refresh tokens are invalid here and never rotate
        // (refresh_mcp is the only MCP rotation path).
        if family.credential_class == CredentialClass::Mcp {
            tracing::warn!(
                family_id = %current.family_id,
                "MCP refresh token presented to the browser refresh path"
            );
            return Err(RefreshError::Invalid);
        }

        // Reject families superseded by a concurrent user- or client-level revocation epoch.
        let (cur_user_epoch, cur_client_epoch, cur_uc) =
            Self::read_epochs(&mut connection, &family.user_id, family.client_app_id)
                .await
                .map_err(|error| {
                    tracing::error!(%error, "Failed to read revocation epochs during refresh");
                    RefreshError::Invalid
                })?;
        if epochs_superseded((cur_user_epoch, cur_client_epoch, cur_uc), &family) {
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
            // Strictly-additive scope backfill for pre-upgrade sessions;
            // consent-restricted families are exempt (their frozen set IS the
            // consent boundary — backfilling would widen it).
            allowed_scopes: {
                let mut scopes = family.allowed_scopes;
                if !is_consent_restricted_set(&scopes) {
                    scopes.extend(custom_user_ui_scopes());
                }
                scopes
            },
            auth_method: family.auth_method,
            audience: family.audience,
            mcp_token_generation: family.mcp_token_generation,
            cimd_client_id: None,
            user_epoch: family.user_epoch,
            user_client_epoch: family.user_client_epoch,
            mfa_verified: family.mfa_verified,
            client_epoch: family.client_epoch,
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

    /// Bindings come from here, never from client parameters.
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
            auth_method: family.auth_method,
            user_epoch: family.user_epoch,
            user_client_epoch: family.user_client_epoch,
            mfa_verified: family.mfa_verified,
            client_epoch: family.client_epoch,
        }))
    }

    /// Caller pre-verifies bindings against the DB; the Lua half re-checks
    /// class/realm/client/audience/generation anyway, so the caller's loaded
    /// records are reused (no double Redis round-trips).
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
        // Family record is the trusted source; request parameters never contribute.
        if family.credential_class != CredentialClass::Mcp {
            return Err(RefreshError::Invalid);
        }
        let (cur_user_epoch, cur_client_epoch, cur_uc) =
            Self::read_epochs(&mut connection, &current.user_id, family.client_app_id)
                .await
                .map_err(|error| {
                    tracing::error!(%error, "Failed to read revocation epochs during MCP refresh");
                    RefreshError::Invalid
                })?;
        if epochs_superseded((cur_user_epoch, cur_client_epoch, cur_uc), &family) {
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
            // MCP families never backfill — widening would hand browser
            // capabilities to a class that never holds them.
            allowed_scopes: family.allowed_scopes.clone(),
            auth_method: family.auth_method,
            audience: Some(family_audience.clone()),
            mcp_token_generation: Some(family_generation),
            // Dropping the CIMD identity here would 401 every refreshed CIMD
            // credential (no client_app row to fall back to).
            cimd_client_id: family.cimd_client_id.clone(),
            user_epoch: family.user_epoch,
            user_client_epoch: family.user_client_epoch,
            mfa_verified: family.mfa_verified,
            client_epoch: family.client_epoch,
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

    /// Same mechanics as [`Self::create_mcp_token_family`] minus the
    /// `client_app` row: derived-UUID family key, CIMD identity on the access
    /// record, generation frozen at 0 (no administrable kill switch).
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
            AuthMethod::Unknown,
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

    /// Rotating refresh side like every family, but NO `bt:at:` record — the
    /// caller signs the RS256 JWT, verified by the external server against
    /// JWKS. Freezes the entry's `generation` and the client's
    /// `mcp_token_generation` (disable-re-enable cannot revive families).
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
        let mut connection = self.get_connection().await?;
        let (user_epoch, client_epoch, user_client_epoch) =
            Self::read_epochs(&mut connection, &user_id, client_app_id).await?;
        let family_data = BrowserTokenFamilyData {
            family_id,
            realm_id,
            client_app_id,
            user_id: user_id.clone(),
            credential_class: CredentialClass::Mcp,
            allowed_scopes: HashSet::new(),
            auth_method: AuthMethod::Unknown,
            audience: Some(audience.to_string()),
            mcp_token_generation: Some(entry_generation),
            external_family: true,
            external_scopes: Some(scopes),
            client_generation,
            cimd_client_id: None,
            user_epoch,
            user_client_epoch,
            mfa_verified: false,
            client_epoch,
            absolute_expires_at_ts: absolute_expires_at.timestamp(),
            access_digests: Vec::new(),
            refresh_digests: vec![refresh_digest.clone()],
            revoked: false,
        };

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

        let meta = BrowserTokenFamilyMeta {
            client_app_name: client_name,
            user_agent,
            client_ip,
            created_at: now.timestamp(),
            mfa_verified: false,
            auth_ceremony_at: None,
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

    /// Atomic Lua re-checks class/realm/client/audience/entry-generation;
    /// rotates without an access record (caller mints the next JWT).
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
        let (cur_user_epoch, cur_client_epoch, cur_uc) =
            Self::read_epochs(&mut connection, &current.user_id, family.client_app_id)
                .await
                .map_err(|error| {
                    tracing::error!(
                        %error,
                        "Failed to read revocation epochs during external MCP refresh"
                    );
                    RefreshError::Invalid
                })?;
        if epochs_superseded((cur_user_epoch, cur_client_epoch, cur_uc), &family) {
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
        let (cur_user_epoch, cur_client_epoch, cur_uc) =
            Self::read_epochs(&mut connection, &data.user_id, data.client_app_id).await?;
        if epochs_superseded((cur_user_epoch, cur_client_epoch, cur_uc), &data) {
            return Ok(None);
        }
        Ok(Some(data))
    }

    async fn create_token_family_with_auth_method(
        &self,
        user: &User,
        client_app: &ClientApp,
        user_agent: Option<String>,
        client_ip: Option<String>,
        auth_method: AuthMethod,
    ) -> Result<BrowserTokenSet, CoreError> {
        self.create_family(
            user.realm_id.clone(),
            user.id.to_string(),
            client_app.id,
            CredentialClass::CustomUserUi,
            custom_user_ui_scopes(),
            auth_method,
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

    async fn create_first_party_token_family_with_auth_method(
        &self,
        user: &User,
        client_app: &ClientApp,
        user_agent: Option<String>,
        client_ip: Option<String>,
        auth_method: AuthMethod,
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
            auth_method,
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
        let mut connection = self.get_connection().await?;
        let _: i64 = connection
            .incr(browser_client_epoch_key(client_app_id), 1)
            .await?;
        let set_key = browser_client_families_key(client_app_id);
        let family_ids = self.prune_stale_family_ids(&set_key).await?;
        for family_id in family_ids {
            self.revoke_family(family_id).await?;
        }
        Ok(())
    }

    async fn revoke_user_client_families(
        &self,
        user_id: &str,
        client_app_id: Uuid,
    ) -> Result<(), CoreError> {
        let mut conn = self.get_connection().await?;
        let epoch: u64 = conn
            .incr(format!("bt:uc_epoch:{user_id}:{client_app_id}"), 1)
            .await?;
        for id in self
            .prune_stale_family_ids(&browser_user_families_key(user_id))
            .await?
        {
            let raw: Option<String> = conn.get(browser_family_key(id)).await?;
            if let Some(raw) = raw {
                let f: BrowserTokenFamilyData = serde_json::from_str(&raw)?;
                if f.user_id == user_id
                    && f.client_app_id == client_app_id
                    && f.user_client_epoch < epoch
                {
                    self.revoke_family(id).await?;
                }
            }
        }
        Ok(())
    }
    async fn revoke_user_families(&self, user_id: &str) -> Result<(), CoreError> {
        let mut connection = self.get_connection().await?;
        let _: i64 = connection.incr(browser_user_epoch_key(user_id), 1).await?;
        let set_key = browser_user_families_key(user_id);
        let family_ids = self.prune_stale_family_ids(&set_key).await?;
        for family_id in family_ids {
            self.revoke_family(family_id).await?;
        }
        Ok(())
    }

    async fn revoke_user_families_except(
        &self,
        user_id: &str,
        keep_family_id: Uuid,
    ) -> Result<(), CoreError> {
        let mut connection = self.get_connection().await?;
        // The bump and the kept-family epoch advance run as ONE FCALL: a plain
        // INCR…GET…SET window lets a concurrent rotation interleave and clobber
        // the advanced epoch with a stale snapshot.
        let _: String = redis::cmd("FCALL")
            .arg("revoke_user_families_except")
            .arg(2)
            .arg(browser_user_epoch_key(user_id))
            .arg(browser_family_key(keep_family_id))
            .arg(user_id)
            .query_async(&mut connection)
            .await?;
        let set_key = browser_user_families_key(user_id);
        let family_ids = self.prune_stale_family_ids(&set_key).await?;
        for family_id in family_ids {
            if family_id == keep_family_id {
                continue;
            }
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
                let _: usize = connection.srem(&set_key, family_id_str.as_str()).await?;
                continue;
            };
            let family: BrowserTokenFamilyData = serde_json::from_str(&raw)?;
            let (cur_user_epoch, cur_client_epoch, cur_uc) =
                Self::read_epochs(&mut connection, user_id, family.client_app_id).await?;
            if family.revoked
                || family.absolute_expires_at_ts <= now_ts
                || epochs_superseded((cur_user_epoch, cur_client_epoch, cur_uc), &family)
            {
                let _: usize = connection.srem(&set_key, family_id_str.as_str()).await?;
                continue;
            }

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

    /// No active-only filtering; `Ok(None)` → caller 404s.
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
    user_epochs: std::sync::RwLock<std::collections::HashMap<String, u64>>,
    client_epochs: std::sync::RwLock<std::collections::HashMap<Uuid, u64>>,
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
            user_epochs: std::sync::RwLock::new(std::collections::HashMap::new()),
            client_epochs: std::sync::RwLock::new(std::collections::HashMap::new()),
        }
    }

    /// Test wiring: share one store with the surrounding `CacheBackend` so
    /// harnesses that inspect `bt:*` keys through the cache keep working —
    /// the in-process equivalent of the Redis backend's shared database.
    pub fn with_cache(cache: crate::cache::MemoryCacheStore) -> Self {
        Self {
            cache,
            user_epochs: std::sync::RwLock::new(std::collections::HashMap::new()),
            client_epochs: std::sync::RwLock::new(std::collections::HashMap::new()),
        }
    }

    fn current_epochs(&self, user_id: &str, client_app_id: Uuid) -> (u64, u64, u64) {
        let user_client_epoch = self
            .user_epochs
            .read()
            .expect("user_epochs lock poisoned")
            .get(&format!("uc:{user_id}:{client_app_id}"))
            .copied()
            .unwrap_or(0);
        let user_epoch = self
            .user_epochs
            .read()
            .expect("user_epochs lock poisoned")
            .get(user_id)
            .copied()
            .unwrap_or(0);
        let client_epoch = self
            .client_epochs
            .read()
            .expect("client_epochs lock poisoned")
            .get(&client_app_id)
            .copied()
            .unwrap_or(0);
        (user_epoch, client_epoch, user_client_epoch)
    }

    fn bump_user_epoch(&self, user_id: &str) -> u64 {
        let mut map = self.user_epochs.write().expect("user_epochs lock poisoned");
        let entry = map.entry(user_id.to_string()).or_insert(0);
        *entry = entry.saturating_add(1);
        *entry
    }

    fn bump_client_epoch(&self, client_app_id: Uuid) {
        let mut map = self
            .client_epochs
            .write()
            .expect("client_epochs lock poisoned");
        let entry = map.entry(client_app_id).or_insert(0);
        *entry = entry.saturating_add(1);
    }

    pub async fn create_first_party_token_family_with_ceremony_at(
        &self,
        user: &User,
        client_app: &ClientApp,
        user_agent: Option<String>,
        client_ip: Option<String>,
        auth_method: AuthMethod,
        auth_ceremony_at: Option<DateTime<Utc>>,
    ) -> Result<BrowserTokenSet, CoreError> {
        self.create_first_party_token_family_with_ceremony_and_ttl(
            user,
            client_app,
            user_agent,
            client_ip,
            auth_method,
            auth_ceremony_at,
            None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn create_first_party_token_family_with_ceremony_and_ttl(
        &self,
        user: &User,
        client_app: &ClientApp,
        user_agent: Option<String>,
        client_ip: Option<String>,
        auth_method: AuthMethod,
        auth_ceremony_at: Option<DateTime<Utc>>,
        max_absolute_ttl_seconds: Option<u64>,
    ) -> Result<BrowserTokenSet, CoreError> {
        if !client_app.is_first_party {
            return Err(CoreError::Forbidden(
                "First-party token requires a first-party Client App".to_string(),
            ));
        }
        let client_ttl = client_app.browser_refresh_absolute_ttl_seconds.max(1) as u64;
        let absolute_ttl_seconds = max_absolute_ttl_seconds
            .map(|cap| cap.max(1).min(client_ttl))
            .unwrap_or(client_ttl);
        self.create_family_with_ceremony_at(
            user.realm_id.clone(),
            user.id.to_string(),
            client_app.id,
            CredentialClass::FirstParty,
            first_party_scopes(),
            auth_method,
            None,
            None,
            absolute_ttl_seconds,
            Some(client_app.name.clone()),
            user_agent,
            client_ip,
            None,
            auth_ceremony_at,
        )
        .await
    }

    pub async fn family_absolute_expires_at(
        &self,
        family_id: Uuid,
    ) -> Result<Option<i64>, CoreError> {
        let raw = self
            .cache
            .get(&browser_family_key(family_id))
            .await
            .map_err(cache_err)?;
        let Some(raw) = raw else {
            return Ok(None);
        };
        let family: BrowserTokenFamilyData = serde_json::from_str(&raw)?;
        if family.revoked {
            return Ok(None);
        }
        Ok(Some(family.absolute_expires_at_ts))
    }

    pub async fn family_auth_ceremony_at(
        &self,
        family_id: Uuid,
    ) -> Result<Option<DateTime<Utc>>, CoreError> {
        let Some(meta) = self.read_family_meta(family_id).await? else {
            return Ok(None);
        };
        Ok(meta
            .auth_ceremony_at
            .and_then(|ts| DateTime::<Utc>::from_timestamp(ts, 0)))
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
        auth_method: AuthMethod,
        audience: Option<String>,
        mcp_token_generation: Option<i64>,
        refresh_absolute_ttl_seconds: u64,
        client_app_name: Option<String>,
        user_agent: Option<String>,
        client_ip: Option<String>,
        cimd_client_id: Option<String>,
    ) -> Result<BrowserTokenSet, CoreError> {
        self.create_family_with_ceremony_at(
            realm_id,
            user_id,
            client_app_id,
            credential_class,
            allowed_scopes,
            auth_method,
            audience,
            mcp_token_generation,
            refresh_absolute_ttl_seconds,
            client_app_name,
            user_agent,
            client_ip,
            cimd_client_id,
            (credential_class != CredentialClass::Mcp).then(Utc::now),
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn create_family_with_ceremony_at(
        &self,
        realm_id: String,
        user_id: String,
        client_app_id: Uuid,
        credential_class: CredentialClass,
        allowed_scopes: HashSet<CredentialScope>,
        auth_method: AuthMethod,
        audience: Option<String>,
        mcp_token_generation: Option<i64>,
        refresh_absolute_ttl_seconds: u64,
        client_app_name: Option<String>,
        user_agent: Option<String>,
        client_ip: Option<String>,
        cimd_client_id: Option<String>,
        auth_ceremony_at: Option<DateTime<Utc>>,
    ) -> Result<BrowserTokenSet, CoreError> {
        let (user_epoch, client_epoch, user_client_epoch) =
            self.current_epochs(&user_id, client_app_id);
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
            auth_method,
            audience: audience.clone(),
            mcp_token_generation,
            cimd_client_id: cimd_client_id.clone(),
            user_epoch,
            user_client_epoch,
            mfa_verified: matches!(auth_method, AuthMethod::Passkey),
            client_epoch,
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
            auth_method,
            audience,
            mcp_token_generation,
            external_family: false,
            external_scopes: None,
            client_generation: None,
            cimd_client_id,
            user_epoch,
            user_client_epoch,
            mfa_verified: matches!(auth_method, AuthMethod::Passkey),
            client_epoch,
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
            mfa_verified: matches!(auth_method, AuthMethod::Passkey),
            auth_ceremony_at: auth_ceremony_at.map(|dt| dt.timestamp()),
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

        let (cur_user_epoch, cur_client_epoch, cur_uc) =
            self.current_epochs(&family.user_id, family.client_app_id);
        if epochs_superseded((cur_user_epoch, cur_client_epoch, cur_uc), &family) {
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
            auth_method: family.auth_method,
            audience: family.audience.clone(),
            mcp_token_generation: family.mcp_token_generation,
            cimd_client_id: None,
            user_epoch: family.user_epoch,
            user_client_epoch: family.user_client_epoch,
            mfa_verified: family.mfa_verified,
            client_epoch: family.client_epoch,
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
        let (cur_user_epoch, cur_client_epoch, cur_uc) =
            self.current_epochs(&current.user_id, family.client_app_id);
        if epochs_superseded((cur_user_epoch, cur_client_epoch, cur_uc), &family) {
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
            auth_method: family.auth_method,
            audience: Some(family_audience.clone()),
            mcp_token_generation: Some(family_generation),
            cimd_client_id: family.cimd_client_id.clone(),
            user_epoch: family.user_epoch,
            user_client_epoch: family.user_client_epoch,
            mfa_verified: family.mfa_verified,
            client_epoch: family.client_epoch,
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
        let (cur_user_epoch, cur_client_epoch, cur_uc) =
            self.current_epochs(&current.user_id, live_family.client_app_id);
        if epochs_superseded((cur_user_epoch, cur_client_epoch, cur_uc), &live_family) {
            return Err(RefreshError::Invalid);
        }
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
        let (cur_user_epoch, cur_client_epoch, cur_uc) =
            self.current_epochs(&current.user_id, family.client_app_id);
        if epochs_superseded((cur_user_epoch, cur_client_epoch, cur_uc), &family) {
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
        let (cur_user_epoch, cur_client_epoch, cur_uc) =
            self.current_epochs(&current.user_id, live_family.client_app_id);
        if epochs_superseded((cur_user_epoch, cur_client_epoch, cur_uc), &live_family) {
            return Err(RefreshError::Invalid);
        }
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
            auth_method: family.auth_method,
            user_epoch: family.user_epoch,
            user_client_epoch: family.user_client_epoch,
            mfa_verified: family.mfa_verified,
            client_epoch: family.client_epoch,
        }))
    }

    /// Mint the browser-token family for the OAuth authorization-code
    /// exchange (same scope rules as the Redis impl).
    #[allow(clippy::too_many_arguments)]
    pub async fn create_oauth_token_family(
        &self,
        user: &User,
        client_app: &ClientApp,
        user_agent: Option<String>,
        client_ip: Option<String>,
        openid_requested: bool,
        phone_scope_granted: bool,
        auth_method: AuthMethod,
        ceremony_at: Option<DateTime<Utc>>,
    ) -> Result<BrowserTokenSet, CoreError> {
        let (credential_class, mut scopes) = if client_app.is_first_party {
            (CredentialClass::FirstParty, first_party_scopes())
        } else {
            (CredentialClass::CustomUserUi, custom_user_ui_scopes())
        };
        if openid_requested {
            scopes.insert(CredentialScope::Openid);
        }
        if phone_scope_granted {
            scopes.insert(CredentialScope::PhoneRead);
        }
        self.create_family_with_ceremony_at(
            user.realm_id.clone(),
            user.id.to_string(),
            client_app.id,
            credential_class,
            scopes,
            auth_method,
            None,
            None,
            client_app.browser_refresh_absolute_ttl_seconds as u64,
            Some(client_app.name.clone()),
            user_agent,
            client_ip,
            None,
            ceremony_at,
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
        self.create_consent_restricted_token_family_with_auth_method(
            user,
            client_app,
            user_agent,
            client_ip,
            AuthMethod::Unknown,
        )
        .await
    }

    pub async fn create_consent_restricted_token_family_with_auth_method(
        &self,
        user: &User,
        client_app: &ClientApp,
        user_agent: Option<String>,
        client_ip: Option<String>,
        auth_method: AuthMethod,
    ) -> Result<BrowserTokenSet, CoreError> {
        self.create_family(
            user.realm_id.clone(),
            user.id.to_string(),
            client_app.id,
            CredentialClass::CustomUserUi,
            consent_restricted_scopes(),
            auth_method,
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
            AuthMethod::Unknown,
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
            AuthMethod::Unknown,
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
        let (user_epoch, client_epoch, user_client_epoch) =
            self.current_epochs(&user_id, client_app_id);
        let family_data = BrowserTokenFamilyData {
            family_id,
            realm_id,
            client_app_id,
            user_id: user_id.clone(),
            credential_class: CredentialClass::Mcp,
            allowed_scopes: HashSet::new(),
            auth_method: AuthMethod::Unknown,
            audience: Some(audience.to_string()),
            mcp_token_generation: Some(entry_generation),
            external_family: true,
            external_scopes: Some(scopes),
            client_generation,
            cimd_client_id: None,
            user_epoch,
            user_client_epoch,
            mfa_verified: false,
            client_epoch,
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
            mfa_verified: false,
            auth_ceremony_at: None,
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

fn cache_err(error: crate::cache::CacheError) -> CoreError {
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
        let (cur_user_epoch, cur_client_epoch, cur_uc) =
            self.current_epochs(&data.user_id, data.client_app_id);
        if epochs_superseded((cur_user_epoch, cur_client_epoch, cur_uc), &data) {
            return Ok(None);
        }
        Ok(Some(data))
    }

    async fn create_token_family_with_auth_method(
        &self,
        user: &User,
        client_app: &ClientApp,
        user_agent: Option<String>,
        client_ip: Option<String>,
        auth_method: AuthMethod,
    ) -> Result<BrowserTokenSet, CoreError> {
        self.create_family(
            user.realm_id.clone(),
            user.id.to_string(),
            client_app.id,
            CredentialClass::CustomUserUi,
            custom_user_ui_scopes(),
            auth_method,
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

    async fn create_first_party_token_family_with_auth_method(
        &self,
        user: &User,
        client_app: &ClientApp,
        user_agent: Option<String>,
        client_ip: Option<String>,
        auth_method: AuthMethod,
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
            auth_method,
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
        self.bump_client_epoch(client_app_id);
        let set_key = browser_client_families_key(client_app_id);
        let family_ids = self.prune_stale_family_ids(&set_key).await?;
        for family_id in family_ids {
            self.revoke_family_inner(family_id).await?;
        }
        Ok(())
    }

    async fn revoke_user_client_families(
        &self,
        user_id: &str,
        client_app_id: Uuid,
    ) -> Result<(), CoreError> {
        let epoch = self.bump_user_epoch(&format!("uc:{user_id}:{client_app_id}"));
        for id in self
            .prune_stale_family_ids(&browser_user_families_key(user_id))
            .await?
        {
            if let Ok(f) = self.read_family_record(id).await
                && f.user_id == user_id
                && f.client_app_id == client_app_id
                && f.user_client_epoch < epoch
            {
                self.revoke_family_inner(id).await?;
            }
        }
        Ok(())
    }
    async fn revoke_user_families(&self, user_id: &str) -> Result<(), CoreError> {
        self.bump_user_epoch(user_id);
        let set_key = browser_user_families_key(user_id);
        let family_ids = self.prune_stale_family_ids(&set_key).await?;
        for family_id in family_ids {
            self.revoke_family_inner(family_id).await?;
        }
        Ok(())
    }

    async fn revoke_user_families_except(
        &self,
        user_id: &str,
        keep_family_id: Uuid,
    ) -> Result<(), CoreError> {
        // The guard is dropped before the revoke loop: revoke_family_inner takes
        // it per family and the mutex is not reentrant.
        {
            let _guard = self.cache.flow_guard().await;
            let new_epoch = self.bump_user_epoch(user_id);
            let keep_key = browser_family_key(keep_family_id);
            if let Some(raw) = self.cache.get(&keep_key).await.map_err(cache_err)? {
                let mut family: BrowserTokenFamilyData = serde_json::from_str(&raw)?;
                if family.user_id == user_id && !family.revoked {
                    family.user_epoch = new_epoch;
                    let updated = serde_json::to_string(&family)?;
                    self.cache
                        .set_keepttl(&keep_key, updated.into_bytes())
                        .await
                        .map_err(cache_err)?;
                    // Access-token records embed the epoch at mint and lookup
                    // compares that embedded value, so advance every live AT of
                    // the kept family or its pre-bump tokens die on the next
                    // request.
                    for digest in &family.access_digests {
                        let at_key = browser_token_key("at", digest);
                        let Some(at_raw) = self.cache.get(&at_key).await.map_err(cache_err)? else {
                            continue;
                        };
                        let mut at: BrowserAccessTokenData = serde_json::from_str(&at_raw)?;
                        at.user_epoch = new_epoch;
                        let at_updated = serde_json::to_string(&at)?;
                        self.cache
                            .set_keepttl(&at_key, at_updated.into_bytes())
                            .await
                            .map_err(cache_err)?;
                    }
                }
            }
        }
        let set_key = browser_user_families_key(user_id);
        let family_ids = self.prune_stale_family_ids(&set_key).await?;
        for family_id in family_ids {
            if family_id == keep_family_id {
                continue;
            }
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
            let (cur_user_epoch, cur_client_epoch, cur_uc) =
                self.current_epochs(user_id, family.client_app_id);
            if family.revoked
                || family.absolute_expires_at_ts <= now_ts
                || epochs_superseded((cur_user_epoch, cur_client_epoch, cur_uc), &family)
            {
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
    ) -> Result<Result<ReauthResult, ReauthConsumeError>, CoreError> {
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
        Ok(Ok(result))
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

    async fn create_token_family_with_auth_method(
        &self,
        user: &User,
        client_app: &ClientApp,
        user_agent: Option<String>,
        client_ip: Option<String>,
        auth_method: AuthMethod,
    ) -> Result<BrowserTokenSet, CoreError> {
        match self {
            Self::Redis(s) => {
                s.create_token_family_with_auth_method(
                    user,
                    client_app,
                    user_agent,
                    client_ip,
                    auth_method,
                )
                .await
            }
            Self::Memory(s) => {
                s.create_token_family_with_auth_method(
                    user,
                    client_app,
                    user_agent,
                    client_ip,
                    auth_method,
                )
                .await
            }
        }
    }

    async fn create_first_party_token_family_with_auth_method(
        &self,
        user: &User,
        client_app: &ClientApp,
        user_agent: Option<String>,
        client_ip: Option<String>,
        auth_method: AuthMethod,
    ) -> Result<BrowserTokenSet, CoreError> {
        match self {
            Self::Redis(s) => {
                s.create_first_party_token_family_with_auth_method(
                    user,
                    client_app,
                    user_agent,
                    client_ip,
                    auth_method,
                )
                .await
            }
            Self::Memory(s) => {
                s.create_first_party_token_family_with_auth_method(
                    user,
                    client_app,
                    user_agent,
                    client_ip,
                    auth_method,
                )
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

    async fn revoke_user_client_families(
        &self,
        user_id: &str,
        client_app_id: Uuid,
    ) -> Result<(), CoreError> {
        match self {
            Self::Redis(s) => s.revoke_user_client_families(user_id, client_app_id).await,
            Self::Memory(s) => s.revoke_user_client_families(user_id, client_app_id).await,
        }
    }
    async fn revoke_user_families(&self, user_id: &str) -> Result<(), CoreError> {
        match self {
            Self::Redis(s) => s.revoke_user_families(user_id).await,
            Self::Memory(s) => s.revoke_user_families(user_id).await,
        }
    }

    async fn revoke_user_families_except(
        &self,
        user_id: &str,
        keep_family_id: Uuid,
    ) -> Result<(), CoreError> {
        match self {
            Self::Redis(s) => s.revoke_user_families_except(user_id, keep_family_id).await,
            Self::Memory(s) => s.revoke_user_families_except(user_id, keep_family_id).await,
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

pub struct FamilyAuthState {
    pub mfa_verified: bool,
    pub auth_ceremony_at: Option<DateTime<Utc>>,
    pub auth_method: AuthMethod,
}

impl BrowserTokenStore {
    pub async fn family_auth_state(&self, id: Uuid) -> Result<Option<FamilyAuthState>, CoreError> {
        let Some(family) = self.lookup_refresh_family(id).await? else {
            return Ok(None);
        };
        Ok(Some(FamilyAuthState {
            mfa_verified: family.mfa_verified,
            auth_ceremony_at: self.family_auth_ceremony_at(id).await?,
            auth_method: family.auth_method,
        }))
    }

    pub async fn mark_family_mfa_verified(
        &self,
        id: Uuid,
        at: Option<DateTime<Utc>>,
    ) -> Result<(), CoreError> {
        self.update_family_mfa(id, at).await
    }

    /// Delegated issuance inherits strength without becoming a fresh login.
    pub async fn inherit_family_mfa(&self, id: Uuid) -> Result<(), CoreError> {
        self.update_family_mfa(id, None).await
    }

    async fn update_family_mfa(
        &self,
        id: Uuid,
        at: Option<DateTime<Utc>>,
    ) -> Result<(), CoreError> {
        let key = browser_family_key(id);
        let meta = browser_family_meta_key(id);
        match self {
            Self::Redis(s) => {
                let mut conn = s.get_connection().await?;
                let ok: i64 = redis::cmd("FCALL")
                    .arg("mark_mfa")
                    .arg(2)
                    .arg(key)
                    .arg(meta)
                    .arg(at.map(|t| t.timestamp().to_string()).unwrap_or_default())
                    .query_async(&mut conn)
                    .await?;
                if ok != 1 {
                    return Err(CoreError::NotFound);
                }
            }
            Self::Memory(s) => {
                let _guard = s.cache.flow_guard().await;
                let mut f = s
                    .read_family_record(id)
                    .await
                    .map_err(|_| CoreError::NotFound)?;
                if f.revoked {
                    return Err(CoreError::NotFound);
                }
                f.mfa_verified = true;
                s.cache
                    .set_keepttl(&key, serde_json::to_vec(&f)?)
                    .await
                    .map_err(cache_err)?;
                for digest in f.access_digests {
                    let k = browser_token_key("at", &digest);
                    if let Some(raw) = s.cache.get(&k).await.map_err(cache_err)? {
                        let mut token: BrowserAccessTokenData = serde_json::from_str(&raw)?;
                        token.mfa_verified = true;
                        s.cache
                            .set_keepttl(&k, serde_json::to_vec(&token)?)
                            .await
                            .map_err(cache_err)?;
                    }
                }
                if let Some(raw) = s.cache.get(&meta).await.map_err(cache_err)? {
                    let mut value: serde_json::Value = serde_json::from_str(&raw)?;
                    let Some(meta_obj) = value.as_object_mut() else {
                        return Err(CoreError::NotFound);
                    };
                    if let Some(at) = at {
                        meta_obj.insert("auth_ceremony_at".to_string(), at.timestamp().into());
                    }
                    meta_obj.insert("mfa_verified".to_string(), true.into());
                    s.cache
                        .set_keepttl(&meta, serde_json::to_vec(&value)?)
                        .await
                        .map_err(cache_err)?;
                }
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn create_first_party_token_family_with_ceremony_and_ttl(
        &self,
        user: &User,
        client_app: &ClientApp,
        user_agent: Option<String>,
        client_ip: Option<String>,
        auth_method: AuthMethod,
        auth_ceremony_at: Option<DateTime<Utc>>,
        max_absolute_ttl_seconds: Option<u64>,
    ) -> Result<BrowserTokenSet, CoreError> {
        match self {
            Self::Redis(s) => {
                s.create_first_party_token_family_with_ceremony_and_ttl(
                    user,
                    client_app,
                    user_agent,
                    client_ip,
                    auth_method,
                    auth_ceremony_at,
                    max_absolute_ttl_seconds,
                )
                .await
            }
            Self::Memory(s) => {
                s.create_first_party_token_family_with_ceremony_and_ttl(
                    user,
                    client_app,
                    user_agent,
                    client_ip,
                    auth_method,
                    auth_ceremony_at,
                    max_absolute_ttl_seconds,
                )
                .await
            }
        }
    }

    pub async fn family_absolute_expires_at(
        &self,
        family_id: Uuid,
    ) -> Result<Option<i64>, CoreError> {
        match self {
            Self::Redis(s) => s.family_absolute_expires_at(family_id).await,
            Self::Memory(s) => s.family_absolute_expires_at(family_id).await,
        }
    }

    pub async fn create_first_party_token_family_with_ceremony_at(
        &self,
        user: &User,
        client_app: &ClientApp,
        user_agent: Option<String>,
        client_ip: Option<String>,
        auth_method: AuthMethod,
        auth_ceremony_at: Option<DateTime<Utc>>,
    ) -> Result<BrowserTokenSet, CoreError> {
        match self {
            Self::Redis(s) => {
                s.create_first_party_token_family_with_ceremony_at(
                    user,
                    client_app,
                    user_agent,
                    client_ip,
                    auth_method,
                    auth_ceremony_at,
                )
                .await
            }
            Self::Memory(s) => {
                s.create_first_party_token_family_with_ceremony_at(
                    user,
                    client_app,
                    user_agent,
                    client_ip,
                    auth_method,
                    auth_ceremony_at,
                )
                .await
            }
        }
    }

    pub async fn family_auth_ceremony_at(
        &self,
        family_id: Uuid,
    ) -> Result<Option<DateTime<Utc>>, CoreError> {
        match self {
            Self::Redis(s) => s.family_auth_ceremony_at(family_id).await,
            Self::Memory(s) => s.family_auth_ceremony_at(family_id).await,
        }
    }

    /// All inherent (non-port) methods delegated. Handlers using the
    /// OAuth/MCP-specific creation surfaces call these on the enum.
    pub async fn create_consent_restricted_token_family(
        &self,
        user: &User,
        client_app: &ClientApp,
        user_agent: Option<String>,
        client_ip: Option<String>,
    ) -> Result<BrowserTokenSet, CoreError> {
        self.create_consent_restricted_token_family_with_auth_method(
            user,
            client_app,
            user_agent,
            client_ip,
            AuthMethod::Unknown,
        )
        .await
    }

    pub async fn create_consent_restricted_token_family_with_auth_method(
        &self,
        user: &User,
        client_app: &ClientApp,
        user_agent: Option<String>,
        client_ip: Option<String>,
        auth_method: AuthMethod,
    ) -> Result<BrowserTokenSet, CoreError> {
        match self {
            Self::Redis(s) => {
                s.create_consent_restricted_token_family_with_auth_method(
                    user,
                    client_app,
                    user_agent,
                    client_ip,
                    auth_method,
                )
                .await
            }
            Self::Memory(s) => {
                s.create_consent_restricted_token_family_with_auth_method(
                    user,
                    client_app,
                    user_agent,
                    client_ip,
                    auth_method,
                )
                .await
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn create_oauth_token_family(
        &self,
        user: &User,
        client_app: &ClientApp,
        user_agent: Option<String>,
        client_ip: Option<String>,
        openid_requested: bool,
        phone_scope_granted: bool,
        auth_method: AuthMethod,
        ceremony_at: Option<DateTime<Utc>>,
    ) -> Result<BrowserTokenSet, CoreError> {
        match self {
            Self::Redis(s) => {
                s.create_oauth_token_family(
                    user,
                    client_app,
                    user_agent,
                    client_ip,
                    openid_requested,
                    phone_scope_granted,
                    auth_method,
                    ceremony_at,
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
                    phone_scope_granted,
                    auth_method,
                    ceremony_at,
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
    ) -> Result<Result<ReauthResult, ReauthConsumeError>, CoreError> {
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

    pub(super) async fn browser_token_service() -> RedisBrowserTokenService {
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
            factor: herald_domain::authentication::ReauthFactor::Password,
            verified_at: chrono::Utc::now(),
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
                .unwrap()
                .map(|r| r.factor),
            Ok(herald_domain::authentication::ReauthFactor::Password)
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
                AuthMethod::Password,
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
                AuthMethod::Password,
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
                AuthMethod::Password,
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

    /// WHY: US-SP-008 — Redis backend must persist `auth_method` across creation, lookup, and
    /// refresh rotation, and deserialize legacy JSON records without `auth_method` as `Unknown`.
    #[tokio::test]
    async fn auth_method_persists_across_create_lookup_and_refresh_redis() {
        let service = browser_token_service().await;
        for method in [
            AuthMethod::SmsOtp,
            AuthMethod::PasswordPhone,
            AuthMethod::Reauth,
        ] {
            let client_app_id = Uuid::now_v7();
            let tokens = service
                .create_family(
                    format!("auth-method-realm-{}", Uuid::now_v7()),
                    Uuid::now_v7().to_string(),
                    client_app_id,
                    CredentialClass::FirstParty,
                    first_party_scopes(),
                    method,
                    None,
                    None,
                    120,
                    Some("App".to_string()),
                    None,
                    None,
                    None,
                )
                .await
                .expect("family creation must succeed");

            let initial_access = service
                .lookup_access_token(&tokens.access_token)
                .await
                .expect("lookup should succeed")
                .expect("access token must exist");
            assert_eq!(initial_access.auth_method, method);

            let rotated = service
                .refresh(&tokens.refresh_token)
                .await
                .expect("refresh should succeed");
            let refreshed_access = service
                .lookup_access_token(&rotated.access_token)
                .await
                .expect("refreshed lookup should succeed")
                .expect("refreshed access token must exist");
            assert_eq!(
                refreshed_access.auth_method, method,
                "refresh rotation must preserve original auth_method"
            );
        }

        // Legacy access-token JSON missing `auth_method` must deserialize as `Unknown`.
        let legacy_json = serde_json::json!({
            "realm_id": "legacy-realm",
            "client_app_id": Uuid::now_v7(),
            "user_id": Uuid::now_v7().to_string(),
            "family_id": Uuid::now_v7(),
            "credential_class": "custom_user_ui",
            "allowed_scopes": ["profile_read"],
            "expires_at": (Utc::now() + Duration::seconds(60)).to_rfc3339()
        })
        .to_string();
        let parsed: BrowserAccessTokenData =
            serde_json::from_str(&legacy_json).expect("legacy access JSON must deserialize");
        assert_eq!(parsed.auth_method, AuthMethod::Unknown);
    }
}

#[cfg(test)]
mod memory_backend_tests {
    use super::*;
    use herald_domain::user::entities::UserStatus;

    pub(super) fn fixture_user() -> User {
        User {
            id: Uuid::now_v7(),
            realm_id: "realm-1".to_string(),
            email: "user@test.local".to_string(),
            nickname: None,
            password_hash: None,
            provider_ids: Vec::new(),
            status: UserStatus::Normal,
            phone: None,
            phone_version: 0,
            locale: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    pub(super) fn fixture_client_app(is_first_party: bool) -> ClientApp {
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
            phone_policy: herald_domain::client::entities::ClientPhonePolicy::Inherit,
            allow_phone_read: false,
            assignment_required: false,
            require_mfa: false,
            login_url: None,
            default_locale: None,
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
            factor: herald_domain::authentication::ReauthFactor::Password,
            verified_at: chrono::Utc::now(),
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

    /// WHY: US-SP-008 — Memory backend must mirror Redis: `auth_method` persists across
    /// create, lookup, and refresh rotation, and OAuth `PhoneRead` scope persists across refresh.
    #[tokio::test]
    async fn auth_method_persists_across_create_lookup_and_refresh_memory() {
        let service = memory_service();
        let user = fixture_user();
        let client_app = fixture_client_app(true);

        for method in [
            AuthMethod::SmsOtp,
            AuthMethod::PasswordPhone,
            AuthMethod::Reauth,
        ] {
            let set = service
                .create_first_party_token_family_with_auth_method(
                    &user,
                    &client_app,
                    None,
                    None,
                    method,
                )
                .await
                .unwrap();

            let initial = service
                .lookup_access_token(&set.access_token)
                .await
                .unwrap()
                .expect("fresh token must resolve");
            assert_eq!(initial.auth_method, method);

            let rotated = service.refresh(&set.refresh_token).await.unwrap();
            let after_refresh = service
                .lookup_access_token(&rotated.access_token)
                .await
                .unwrap()
                .expect("refreshed token must resolve");
            assert_eq!(
                after_refresh.auth_method, method,
                "memory refresh rotation must preserve original auth_method"
            );
        }

        // OAuth family with `phone_scope_granted = true` preserves `PhoneRead` across refresh;
        // without it, refresh backfill must NOT add `PhoneRead`.
        let with_phone = service
            .create_oauth_token_family(
                &user,
                &client_app,
                None,
                None,
                true,
                true,
                AuthMethod::SmsOtp,
                None,
            )
            .await
            .unwrap();
        let with_phone_refreshed = service.refresh(&with_phone.refresh_token).await.unwrap();
        let with_phone_data = service
            .lookup_access_token(&with_phone_refreshed.access_token)
            .await
            .unwrap()
            .unwrap();
        assert!(
            with_phone_data
                .allowed_scopes
                .contains(&CredentialScope::PhoneRead)
        );
        assert_eq!(with_phone_data.auth_method, AuthMethod::SmsOtp);

        let without_phone = service
            .create_oauth_token_family(
                &user,
                &client_app,
                None,
                None,
                true,
                false,
                AuthMethod::Password,
                None,
            )
            .await
            .unwrap();
        let without_phone_refreshed = service.refresh(&without_phone.refresh_token).await.unwrap();
        let without_phone_data = service
            .lookup_access_token(&without_phone_refreshed.access_token)
            .await
            .unwrap()
            .unwrap();
        assert!(
            !without_phone_data
                .allowed_scopes
                .contains(&CredentialScope::PhoneRead)
        );
    }
}

#[cfg(test)]
mod cache_contract;
