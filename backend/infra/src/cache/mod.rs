//! Semantic cache operations with two interchangeable backends: Redis
//! (default; atomicity via single commands or Redis Functions) and an
//! in-process moka store for running without a Redis service. The interface
//! is semantic — never raw Redis commands or Lua — so callers must not know
//! which backend is active; Redis Functions are absorbed behind atomic
//! operations such as [`CacheBackend::check_rate_limit`].

use moka::Expiry;
use moka::future::Cache;
use moka::ops::compute::{CompResult, Op};
use redis::AsyncCommands;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::redis::RedisConnectionManager;
pub use crate::redis::RedisError;

/// The cache abstraction's error type, named for the layer rather than the
/// default backend; aliased so Redis-native and cache-layer code share one
/// error type.
pub type CacheError = RedisError;

/// Cache backend selector, built once at startup from `[cache] backend`.
///
/// Cheap to clone; both variants are internally shared handles.
#[derive(Debug, Clone)]
pub enum CacheBackend {
    /// Redis-backed (default); atomicity via single commands or Functions.
    Redis(RedisConnectionManager),
    /// In-process moka store; no Redis service required.
    Memory(MemoryCacheStore),
}

impl CacheBackend {
    pub fn redis(manager: RedisConnectionManager) -> Self {
        Self::Redis(manager)
    }

    pub fn memory() -> Self {
        Self::Memory(MemoryCacheStore::new())
    }

    /// The underlying Redis connection manager, when this backend is Redis.
    ///
    /// Only for Redis-only concerns at the composition root (Redis Function
    /// registration and the stores that drive FCALL); all semantic operations
    /// belong on `CacheBackend` itself.
    pub fn redis_manager(&self) -> Option<&RedisConnectionManager> {
        match self {
            Self::Redis(m) => Some(m),
            Self::Memory(_) => None,
        }
    }

    /// GET a string value. `Ok(None)` = key missing (Redis TTL -2 case).
    pub async fn get(&self, key: &str) -> Result<Option<String>, CacheError> {
        match self {
            Self::Redis(m) => {
                let mut conn = m.get().await?;
                let value: Option<String> = AsyncCommands::get(&mut conn, key).await?;
                Ok(value)
            }
            Self::Memory(s) => s.get(key).await,
        }
    }

    /// GET raw bytes (binary-safe values).
    pub async fn get_bytes(&self, key: &str) -> Result<Option<Vec<u8>>, CacheError> {
        match self {
            Self::Redis(m) => {
                let mut conn = m.get().await?;
                let value: Option<Vec<u8>> = AsyncCommands::get(&mut conn, key).await?;
                Ok(value)
            }
            Self::Memory(s) => s.get_bytes(key).await,
        }
    }

    /// SET key value EX ttl_secs (fresh expiry on every write, like Redis
    /// SETEX).
    pub async fn set_ex(
        &self,
        key: &str,
        value: impl Into<Vec<u8>>,
        ttl_secs: u64,
    ) -> Result<(), CacheError> {
        match self {
            Self::Redis(m) => {
                let mut conn = m.get().await?;
                let _: () = AsyncCommands::set_ex(&mut conn, key, value.into(), ttl_secs).await?;
                Ok(())
            }
            Self::Memory(s) => s.set_ex(key, value.into(), ttl_secs).await,
        }
    }

    pub async fn del(&self, key: &str) -> Result<(), CacheError> {
        match self {
            Self::Redis(m) => {
                let mut conn = m.get().await?;
                let _: usize = AsyncCommands::del(&mut conn, key).await?;
                Ok(())
            }
            Self::Memory(s) => s.del(key).await,
        }
    }

    /// Atomic read-and-delete (Redis GETDEL): two racing readers can never
    /// both observe the value.
    pub async fn get_del(&self, key: &str) -> Result<Option<Vec<u8>>, CacheError> {
        match self {
            Self::Redis(m) => {
                let mut conn = m.get().await?;
                let value: Option<Vec<u8>> =
                    redis::cmd("GETDEL").arg(key).query_async(&mut conn).await?;
                Ok(value)
            }
            Self::Memory(s) => s.get_del(key).await,
        }
    }

    /// INCR by delta. A missing key starts at 0 (Redis INCR semantics);
    /// the key's remaining TTL is preserved.
    pub async fn incr(&self, key: &str, delta: i64) -> Result<i64, CacheError> {
        match self {
            Self::Redis(m) => {
                let mut conn = m.get().await?;
                let value: i64 = AsyncCommands::incr(&mut conn, key, delta).await?;
                Ok(value)
            }
            Self::Memory(s) => s.incr(key, delta).await,
        }
    }

    /// EXPIRE — set a TTL on an existing key. Returns whether the key existed
    /// (Redis EXPIRE return: 1/0).
    pub async fn expire(&self, key: &str, ttl_secs: u64) -> Result<bool, CacheError> {
        match self {
            Self::Redis(m) => {
                let mut conn = m.get().await?;
                let value: bool = AsyncCommands::expire(&mut conn, key, ttl_secs as i64).await?;
                Ok(value)
            }
            Self::Memory(s) => s.expire(key, ttl_secs).await,
        }
    }

    /// TTL in seconds with Redis semantics: -2 = key missing, -1 = no expiry,
    /// otherwise remaining seconds.
    pub async fn ttl(&self, key: &str) -> Result<i64, CacheError> {
        match self {
            Self::Redis(m) => {
                let mut conn = m.get().await?;
                let value: i64 = AsyncCommands::ttl(&mut conn, key).await?;
                Ok(value)
            }
            Self::Memory(s) => s.ttl(key).await,
        }
    }

    pub async fn exists(&self, key: &str) -> Result<bool, CacheError> {
        match self {
            Self::Redis(m) => {
                let mut conn = m.get().await?;
                let value: bool = AsyncCommands::exists(&mut conn, key).await?;
                Ok(value)
            }
            Self::Memory(s) => s.exists(key).await,
        }
    }

    /// Atomic fixed-window rate limit (Redis: the `herald_rate_limit`
    /// Function, `incr` + first-increment `expire`; memory: one per-key
    /// atomic compute, never a get+set pair). Returns `(allowed, current)`;
    /// `allowed` is false once `current` exceeds `limit`, and only the
    /// first increment sets the window expiry (fixed, never sliding).
    pub async fn check_rate_limit(
        &self,
        key: &str,
        limit: i64,
        window_secs: usize,
    ) -> Result<(i64, i64), CacheError> {
        match self {
            Self::Redis(m) => {
                let mut conn = m.get().await?;
                let result: (i64, i64) = redis::cmd("FCALL")
                    .arg("rate_limit_check")
                    .arg(1)
                    .arg(key)
                    .arg(limit)
                    .arg(window_secs)
                    .query_async(&mut conn)
                    .await?;
                Ok(result)
            }
            Self::Memory(s) => Ok(s.check_rate_limit(key, limit, window_secs).await),
        }
    }

    /// SET key value EX ttl only when the key does not exist, atomically.
    /// Returns true when the write landed.
    pub async fn set_if_absent(
        &self,
        key: &str,
        value: impl Into<Vec<u8>>,
        ttl_secs: u64,
    ) -> Result<bool, CacheError> {
        self.set_if_absent_ms(key, value, ttl_secs.saturating_mul(1000))
            .await
    }

    /// Millisecond variant of [`CacheBackend::set_if_absent`] (`SET NX PX`):
    /// the OTP restore path's remaining validity is sub-second precise.
    pub async fn set_if_absent_ms(
        &self,
        key: &str,
        value: impl Into<Vec<u8>>,
        ttl_ms: u64,
    ) -> Result<bool, CacheError> {
        if ttl_ms == 0 {
            return Err(CacheError::CommandFailed(
                "invalid expire time in 'set' command".to_string(),
            ));
        }
        match self {
            Self::Redis(m) => {
                let mut conn = m.get().await?;
                let script = redis::Script::new(
                    r#"
                    if redis.call('EXISTS', KEYS[1]) == 0 then
                        redis.call('SET', KEYS[1], ARGV[1], 'PX', ARGV[2])
                        return 1
                    end
                    return 0
                    "#,
                );
                let landed: i32 = script
                    .key(key)
                    .arg(value.into())
                    .arg(ttl_ms)
                    .invoke_async(&mut conn)
                    .await?;
                Ok(landed == 1)
            }
            Self::Memory(s) => s.set_if_absent_ms(key, value.into(), ttl_ms).await,
        }
    }

    /// One-time replay guard (TOTP last-code): records `"{code}:{epoch}"`
    /// and returns false (replay) when the stored record carries the SAME
    /// code prefix — the same code at a different epoch-second must still be
    /// rejected. Check and write are one atomic operation, so of two racing
    /// submissions of one code exactly one wins.
    pub async fn consume_replay_guard(
        &self,
        key: &str,
        code: &str,
        ttl_secs: u64,
    ) -> Result<bool, CacheError> {
        match self {
            Self::Redis(m) => {
                let mut conn = m.get().await?;
                let script = redis::Script::new(
                    r"
local raw = redis.call('GET', KEYS[1])
if raw then
  local last = raw:match('^(.-):')
  if last == ARGV[1] then return 'REPLAY' end
end
redis.call('SET', KEYS[1], ARGV[1] .. ':' .. ARGV[2], 'EX', tonumber(ARGV[3]))
return 'OK'
",
                );
                let epoch = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs();
                let result: String = script
                    .key(key)
                    .arg(code)
                    .arg(epoch)
                    .arg(ttl_secs)
                    .invoke_async(&mut conn)
                    .await?;
                match result.as_str() {
                    "OK" => Ok(true),
                    "REPLAY" => Ok(false),
                    other => Err(CacheError::CommandFailed(format!(
                        "Unexpected replay-guard script result: {other}"
                    ))),
                }
            }
            Self::Memory(s) => s.consume_replay_guard(key, code, ttl_secs).await,
        }
    }

    pub async fn sadd(&self, key: &str, member: &str) -> Result<(), CacheError> {
        match self {
            Self::Redis(m) => {
                let mut conn = m.get().await?;
                let _: usize = AsyncCommands::sadd(&mut conn, key, member).await?;
                Ok(())
            }
            Self::Memory(s) => s.sadd(key, member),
        }
    }

    pub async fn srem(&self, key: &str, member: &str) -> Result<(), CacheError> {
        match self {
            Self::Redis(m) => {
                let mut conn = m.get().await?;
                let _: usize = AsyncCommands::srem(&mut conn, key, member).await?;
                Ok(())
            }
            Self::Memory(s) => s.srem(key, member),
        }
    }

    pub async fn smembers(&self, key: &str) -> Result<Vec<String>, CacheError> {
        match self {
            Self::Redis(m) => {
                let mut conn = m.get().await?;
                let members: Vec<String> = AsyncCommands::smembers(&mut conn, key).await?;
                Ok(members)
            }
            Self::Memory(s) => s.smembers(key),
        }
    }

    /// SCAN keys matching a glob pattern (only the `*` wildcard is
    /// supported). Cursor-based on Redis, a full iteration on memory.
    pub async fn scan_keys(&self, pattern: &str) -> Result<Vec<String>, CacheError> {
        match self {
            Self::Redis(m) => {
                let mut conn = m.get().await?;
                let mut cursor = 0u64;
                let mut all_keys = Vec::new();
                loop {
                    let result: Result<(u64, Vec<String>), _> = redis::cmd("SCAN")
                        .arg(cursor)
                        .arg("MATCH")
                        .arg(pattern)
                        .arg("COUNT")
                        .arg(100)
                        .query_async(&mut conn)
                        .await;
                    let (new_cursor, keys) = match result {
                        Ok(pair) => pair,
                        Err(e) => {
                            tracing::warn!(error = %e, pattern = %pattern, "Failed to execute SCAN, returning keys collected so far");
                            break;
                        }
                    };
                    all_keys.extend(keys);
                    if new_cursor == 0 {
                        break;
                    }
                    cursor = new_cursor;
                }
                Ok(all_keys)
            }
            Self::Memory(s) => Ok(s.scan_keys(pattern)),
        }
    }

    /// SET many key/value pairs each with its own EX TTL, atomically as a
    /// group on Redis (MULTI/EXEC) and sequentially in memory (each write
    /// is per-key atomic; the group is unconditional, so no cross-key
    /// invariant is observable).
    pub async fn set_batch_ex(&self, entries: &[(String, Vec<u8>, u64)]) -> Result<(), CacheError> {
        if entries.is_empty() {
            return Ok(());
        }
        match self {
            Self::Redis(m) => {
                let mut conn = m.get().await?;
                let mut pipe = redis::pipe();
                pipe.atomic();
                for (key, value, ttl) in entries {
                    pipe.cmd("SET").arg(key).arg(value).arg("EX").arg(ttl);
                }
                let _: Vec<()> = pipe.query_async(&mut conn).await?;
                Ok(())
            }
            Self::Memory(s) => {
                for (key, value, ttl) in entries {
                    s.set_ex(key, value.clone(), *ttl).await?;
                }
                Ok(())
            }
        }
    }

    pub async fn delete_keys(&self, keys: &[String]) -> Result<(), CacheError> {
        if keys.is_empty() {
            return Ok(());
        }
        match self {
            Self::Redis(m) => {
                let mut conn = m.get().await?;
                let _: usize = AsyncCommands::del(&mut conn, keys).await?;
                Ok(())
            }
            Self::Memory(s) => s.delete_keys(keys).await,
        }
    }

    /// Health probe. Memory always succeeds; Redis PINGs.
    pub async fn health_check(&self) -> Result<(), CacheError> {
        match self {
            Self::Redis(m) => m.health_check().await,
            Self::Memory(_) => Ok(()),
        }
    }
}

/// Cached bytes with an absolute expiry. Carrying the expiry inside the
/// value makes KEEPTTL rewrites, INCR-preserves-TTL and TTL reads plain
/// atomic entry computes instead of bookkeeping outside the cache.
#[derive(Debug, Clone)]
struct ExpiringValue {
    data: Vec<u8>,
    /// Absolute expiry instant; `None` = no expiry (Redis SET without EX).
    expires_at: Option<Instant>,
}

impl ExpiringValue {
    fn new(data: Vec<u8>, ttl: Option<u64>) -> Self {
        Self {
            data,
            expires_at: ttl.map(|t| {
                Instant::now()
                    .checked_add(Duration::from_secs(t))
                    .unwrap_or(
                        // u64::MAX seconds exceeds Instant's range on some
                        // platforms; clamp to a practically-never expiry.
                        Instant::now()
                            .checked_add(Duration::from_secs(365 * 24 * 3600 * 100))
                            .unwrap_or_else(Instant::now),
                    )
            }),
        }
    }

    /// Remaining TTL in whole seconds, rounded up so a fresh `set_ex(_, 60)`
    /// reads back as 60 (Redis does the same), or -1 for no expiry.
    fn remaining_secs(&self, now: Instant) -> i64 {
        match self.expires_at {
            None => -1,
            Some(expiry) => {
                if expiry <= now {
                    0
                } else {
                    let millis = expiry.duration_since(now).as_millis() as i64;
                    (millis.saturating_add(999)) / 1000
                }
            }
        }
    }
}

struct ValueExpiry;

impl Expiry<String, ExpiringValue> for ValueExpiry {
    fn expire_after_create(
        &self,
        _key: &String,
        value: &ExpiringValue,
        created_at: Instant,
    ) -> Option<Duration> {
        Self::remaining(value, created_at)
    }

    fn expire_after_update(
        &self,
        _key: &String,
        value: &ExpiringValue,
        updated_at: Instant,
        _duration_until_expiry: Option<Duration>,
    ) -> Option<Duration> {
        Self::remaining(value, updated_at)
    }
}

impl ValueExpiry {
    fn remaining(value: &ExpiringValue, at: Instant) -> Option<Duration> {
        value
            .expires_at
            .map(|expiry| expiry.saturating_duration_since(at))
    }
}

/// In-process cache store backing [`CacheBackend::Memory`].
///
/// Atomicity contract (must match Redis single-threaded semantics):
/// every single-key operation is a moka entry compute (per-key atomic);
/// there is no get+set composition anywhere.
#[derive(Debug, Clone)]
pub struct MemoryCacheStore {
    kv: Cache<String, ExpiringValue>,
    sets: Arc<Mutex<HashMap<String, HashSet<String>>>>,
    /// Cross-key flow serialization for conditional read-modify-write flows
    /// (token rotation, device transitions, reauth consume) — the
    /// single-instance equivalent of Redis single-threaded function
    /// execution. Composite flows hold this guard while deciding.
    flow_lock: Arc<tokio::sync::Mutex<()>>,
}

impl Default for MemoryCacheStore {
    fn default() -> Self {
        Self::new()
    }
}

impl MemoryCacheStore {
    pub fn new() -> Self {
        // Size bound for runaway growth (Redis would be the memory bound
        // otherwise). NOTE: under pressure TinyLFU evicts live (unexpired)
        // entries, breaching TTL semantics (security counters can reset
        // early); disclosed in backend/README.md.
        let kv = Cache::builder()
            .max_capacity(100_000)
            .expire_after(ValueExpiry)
            .build();
        Self {
            kv,
            sets: Arc::new(Mutex::new(HashMap::new())),
            flow_lock: Arc::new(tokio::sync::Mutex::new(())),
        }
    }

    pub async fn flow_guard(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.flow_lock.lock().await
    }

    pub async fn get(&self, key: &str) -> Result<Option<String>, CacheError> {
        Ok(self
            .kv
            .get(key)
            .await
            .and_then(|v| String::from_utf8(v.data).ok()))
    }

    pub async fn get_bytes(&self, key: &str) -> Result<Option<Vec<u8>>, CacheError> {
        Ok(self.kv.get(key).await.map(|v| v.data))
    }

    /// SETEX via the awaited entry API: plain `insert` only enqueues the
    /// write on the future cache and is not immediately visible to reads.
    pub async fn set_ex(&self, key: &str, data: Vec<u8>, ttl_secs: u64) -> Result<(), CacheError> {
        // Match Redis SETEX: ttl 0 is an invalid expire time, not a silent
        // write-and-vanish (the arms must not diverge on the same input).
        if ttl_secs == 0 {
            return Err(CacheError::CommandFailed(
                "invalid expire time in 'setex' command".to_string(),
            ));
        }
        self.kv
            .entry(key.to_string())
            .and_compute_with(|_| async move { Op::Put(ExpiringValue::new(data, Some(ttl_secs))) })
            .await;
        Ok(())
    }

    /// KEEPTTL-style rewrite (Redis `SET key value KEEPTTL`): replace the
    /// value while the entry keeps its exact remaining TTL — one atomic
    /// entry compute, no separate TTL read. A missing entry is not revived.
    pub async fn set_keepttl(&self, key: &str, data: Vec<u8>) -> Result<(), CacheError> {
        self.kv
            .entry(key.to_string())
            .and_compute_with(|maybe| async move {
                match maybe {
                    Some(entry) => {
                        let v = entry.into_value();
                        Op::Put(ExpiringValue {
                            data,
                            expires_at: v.expires_at, // keep the remaining TTL
                        })
                    }
                    None => Op::Nop,
                }
            })
            .await;
        Ok(())
    }

    pub async fn del(&self, key: &str) -> Result<(), CacheError> {
        self.kv
            .entry(key.to_string())
            .and_compute_with(|_| async move { Op::Remove })
            .await;
        Ok(())
    }

    pub async fn get_del(&self, key: &str) -> Result<Option<Vec<u8>>, CacheError> {
        // GETDEL must treat a logically expired (not yet swept) entry as
        // absent: `Cache::remove` skips the per-entry TTL check and would hand
        // the stale value back, so claim via the entry API whose decision
        // read filters expired entries (same per-key serialization).
        let claimed = self
            .kv
            .entry(key.to_string())
            .and_compute_with(|maybe| async move {
                match maybe {
                    Some(_) => Op::Remove,
                    None => Op::Nop,
                }
            })
            .await;
        Ok(claimed.into_entry().map(|entry| entry.into_value().data))
    }

    /// INCR preserving the key's remaining TTL, atomic per key.
    pub async fn incr(&self, key: &str, delta: i64) -> Result<i64, CacheError> {
        let entry = self
            .kv
            .entry(key.to_string())
            .and_compute_with(|maybe| async move {
                let (current, expires_at) = match maybe {
                    Some(entry) => {
                        let v = entry.into_value();
                        (parse_counter(&v.data), v.expires_at)
                    }
                    None => (0, None),
                };
                let next = current.saturating_add(delta.max(0) as u64);
                Op::Put(ExpiringValue {
                    data: next.to_string().into_bytes(),
                    expires_at,
                })
            })
            .await;
        match entry {
            CompResult::Inserted(entry)
            | CompResult::ReplacedWith(entry)
            | CompResult::Unchanged(entry) => Ok(parse_counter(&entry.into_value().data) as i64),
            CompResult::StillNone(_) => {
                Err(CacheError::CommandFailed("INCR entry vanished".to_string()))
            }
            CompResult::Removed(_) => {
                Err(CacheError::CommandFailed("INCR entry removed".to_string()))
            }
        }
    }

    /// EXPIRE with the rewrite done inside the atomic compute (never from a
    /// pre-read value, so a racing writer's data cannot be clobbered).
    pub async fn expire(&self, key: &str, ttl_secs: u64) -> Result<bool, CacheError> {
        let entry = self
            .kv
            .entry(key.to_string())
            .and_compute_with(|maybe| async move {
                match maybe {
                    Some(entry) => {
                        let v = entry.into_value();
                        Op::Put(ExpiringValue {
                            data: v.data,
                            expires_at: Some(
                                Instant::now()
                                    .checked_add(Duration::from_secs(ttl_secs))
                                    .unwrap_or_else(Instant::now),
                            ),
                        })
                    }
                    None => Op::Nop,
                }
            })
            .await;
        Ok(matches!(entry, CompResult::ReplacedWith(_)))
    }

    pub async fn ttl(&self, key: &str) -> Result<i64, CacheError> {
        let now = Instant::now();
        Ok(self
            .kv
            .get(key)
            .await
            .map(|v| v.remaining_secs(now))
            .unwrap_or(-2))
    }

    pub async fn exists(&self, key: &str) -> Result<bool, CacheError> {
        Ok(self.kv.contains_key(key))
    }

    /// Counter stored as a plain decimal so `parse_counter` can read it
    /// back (see [`CacheBackend::check_rate_limit`] for the semantics).
    pub async fn check_rate_limit(&self, key: &str, limit: i64, window_secs: usize) -> (i64, i64) {
        let window = Duration::from_secs(window_secs as u64);
        let entry = self
            .kv
            .entry(key.to_string())
            .and_compute_with(|maybe| async move {
                let (current, expires_at) = match maybe {
                    Some(entry) => {
                        let v = entry.into_value();
                        (parse_counter(&v.data), v.expires_at)
                    }
                    None => (0, None),
                };
                let next = current.saturating_add(1);
                let expires_at = expires_at.or_else(|| {
                    Instant::now().checked_add(window).or_else(|| {
                        Instant::now().checked_add(Duration::from_secs(365 * 24 * 3600 * 100))
                    })
                });
                Op::Put(ExpiringValue {
                    data: next.to_string().into_bytes(),
                    expires_at,
                })
            })
            .await;
        let count = match entry {
            CompResult::Inserted(entry)
            | CompResult::ReplacedWith(entry)
            | CompResult::Unchanged(entry) => parse_counter(&entry.into_value().data) as i64,
            _ => 0,
        };
        let allowed = if count <= limit { 1 } else { 0 };
        (allowed, count)
    }

    /// See [`CacheBackend::consume_replay_guard`] for the semantics.
    async fn consume_replay_guard(
        &self,
        key: &str,
        code: &str,
        ttl_secs: u64,
    ) -> Result<bool, CacheError> {
        let entry = self
            .kv
            .entry(key.to_string())
            .and_compute_with(|maybe| async move {
                if let Some(entry) = maybe {
                    let raw = entry.value().data.clone();
                    let stored_code = std::str::from_utf8(&raw)
                        .ok()
                        .and_then(|raw| raw.split(':').next().map(str::to_string));
                    if stored_code.as_deref() == Some(code) {
                        return Op::Nop;
                    }
                }
                let epoch = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs();
                Op::Put(ExpiringValue::new(
                    format!("{code}:{epoch}").into_bytes(),
                    Some(ttl_secs),
                ))
            })
            .await;
        Ok(matches!(
            entry,
            CompResult::Inserted(_) | CompResult::ReplacedWith(_)
        ))
    }

    pub async fn set_if_absent_ms(
        &self,
        key: &str,
        data: Vec<u8>,
        ttl_ms: u64,
    ) -> Result<bool, CacheError> {
        let entry = self
            .kv
            .entry(key.to_string())
            .and_compute_with(|maybe| async move {
                match maybe {
                    Some(_) => Op::Nop,
                    None => Op::Put(ExpiringValue {
                        data,
                        expires_at: Some(
                            Instant::now()
                                .checked_add(Duration::from_millis(ttl_ms))
                                .unwrap_or_else(Instant::now),
                        ),
                    }),
                }
            })
            .await;
        Ok(matches!(entry, CompResult::Inserted(_)))
    }

    pub fn sadd(&self, key: &str, member: &str) -> Result<(), CacheError> {
        self.sets
            .lock()
            .expect("sets lock poisoned")
            .entry(key.to_string())
            .or_default()
            .insert(member.to_string());
        Ok(())
    }

    pub fn srem(&self, key: &str, member: &str) -> Result<(), CacheError> {
        let mut sets = self.sets.lock().expect("sets lock poisoned");
        if let Some(set) = sets.get_mut(key) {
            set.remove(member);
            if set.is_empty() {
                // Mirror Redis: empty sets are not retained.
                sets.remove(key);
            }
        }
        Ok(())
    }

    pub fn smembers(&self, key: &str) -> Result<Vec<String>, CacheError> {
        Ok(self
            .sets
            .lock()
            .expect("sets lock poisoned")
            .get(key)
            .map(|set| set.iter().cloned().collect())
            .unwrap_or_default())
    }

    pub fn scan_keys(&self, pattern: &str) -> Vec<String> {
        let matcher = GlobPattern::new(pattern);
        self.kv
            .iter()
            .filter(|(key, _)| matcher.matches(key))
            .map(|(key, _)| (*key).clone())
            .collect()
    }

    pub async fn delete_keys(&self, keys: &[String]) -> Result<(), CacheError> {
        for key in keys {
            self.kv
                .entry(key.clone())
                .and_compute_with(|_| async move { Op::Remove })
                .await;
        }
        Ok(())
    }
}

fn parse_counter(data: &[u8]) -> u64 {
    std::str::from_utf8(data)
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0)
}

/// Glob matching restricted to the `*` wildcard (the only form SCAN patterns
/// use here). Scan results feed `delete_keys`, so an unrecognized shape must
/// under-match — never over-match.
#[derive(Debug)]
struct GlobPattern {
    prefix: String,
    suffix: String,
}

impl GlobPattern {
    fn new(pattern: &str) -> Self {
        match pattern.split_once('*') {
            Some((prefix, suffix)) if !suffix.contains('*') => Self {
                prefix: prefix.to_string(),
                suffix: suffix.to_string(),
            },
            _ => Self {
                prefix: pattern.to_string(),
                suffix: String::new(),
            },
        }
    }

    fn matches(&self, key: &str) -> bool {
        key.starts_with(&self.prefix)
            && key.len().saturating_sub(self.prefix.len()) >= self.suffix.len()
            && key.ends_with(&self.suffix)
    }
}

#[cfg(test)]
mod memory_tests {
    use super::*;

    fn memory() -> CacheBackend {
        CacheBackend::memory()
    }

    #[tokio::test]
    async fn get_set_del_roundtrip() {
        let cache = memory();
        assert_eq!(cache.get("k").await.unwrap(), None);
        cache.set_ex("k", "v1", 60).await.unwrap();
        assert_eq!(cache.get("k").await.unwrap().as_deref(), Some("v1"));
        assert_eq!(cache.ttl("k").await.unwrap(), 60);
        cache.del("k").await.unwrap();
        assert_eq!(cache.get("k").await.unwrap(), None);
        assert_eq!(cache.ttl("k").await.unwrap(), -2);
    }

    #[tokio::test]
    async fn ttl_missing_and_expired() {
        let cache = memory();
        assert_eq!(cache.ttl("missing").await.unwrap(), -2);
        cache.set_ex("k", "v", 1).await.unwrap();
        cache.expire("k", 0).await.unwrap();
        // expire(0) → immediate expiry semantics: value gone on next read
        assert_eq!(cache.get("k").await.unwrap(), None);
    }

    #[tokio::test]
    async fn incr_starts_at_one_and_preserves_ttl() {
        let cache = memory();
        assert_eq!(cache.incr("c", 1).await.unwrap(), 1);
        assert_eq!(cache.incr("c", 1).await.unwrap(), 2);
        // No expiry was set → Redis TTL -1
        assert_eq!(cache.ttl("c").await.unwrap(), -1);
        cache.expire("c", 100).await.unwrap();
        cache.incr("c", 1).await.unwrap();
        let ttl = cache.ttl("c").await.unwrap();
        assert!(
            (1..=100).contains(&ttl),
            "INCR must preserve TTL, got {ttl}"
        );
    }

    #[tokio::test]
    async fn rate_limit_fixed_window_expires_on_first_increment() {
        let cache = memory();
        let key = "rl:fixed";
        let (allowed, count) = cache.check_rate_limit(key, 3, 60).await.unwrap();
        assert_eq!((allowed, count), (1, 1));
        let (allowed, count) = cache.check_rate_limit(key, 3, 60).await.unwrap();
        assert_eq!((allowed, count), (1, 2));
        let (allowed, count) = cache.check_rate_limit(key, 3, 60).await.unwrap();
        assert_eq!((allowed, count), (1, 3));
        let (allowed, count) = cache.check_rate_limit(key, 3, 60).await.unwrap();
        assert_eq!((allowed, count), (0, 4));
        let (allowed, count) = cache.check_rate_limit(key, 3, 60).await.unwrap();
        assert_eq!((allowed, count), (0, 5));

        // TTL was set on the FIRST increment only; window must be ≤ 60s and
        // shrinking over calls (fixed, not sliding).
        let ttl = cache.ttl(key).await.unwrap();
        assert!(ttl > 0 && ttl <= 60, "first-increment window, got {ttl}");
    }

    #[tokio::test]
    async fn rate_limit_keys_are_independent() {
        let cache = memory();
        for _ in 0..2 {
            cache.check_rate_limit("rl:a", 2, 60).await.unwrap();
        }
        let (a3, _) = cache.check_rate_limit("rl:a", 2, 60).await.unwrap();
        assert_eq!(a3, 0);
        let (b1, b_count) = cache.check_rate_limit("rl:b", 2, 60).await.unwrap();
        assert_eq!((b1, b_count), (1, 1));
    }

    #[tokio::test]
    async fn rate_limit_concurrent_increments_never_lose_counts() {
        let cache = Arc::new(memory());
        let mut handles = Vec::new();
        for _ in 0..32 {
            let cache = Arc::clone(&cache);
            handles.push(tokio::spawn(async move {
                for _ in 0..25 {
                    cache.check_rate_limit("rl:conc", 10_000, 60).await.unwrap();
                }
            }));
        }
        for handle in handles {
            handle.await.unwrap();
        }
        let (_, count) = cache.check_rate_limit("rl:conc", 10_000, 60).await.unwrap();
        assert_eq!(count, 32 * 25 + 1);
    }

    #[tokio::test]
    async fn set_if_absent_atomic_and_preserves_winner() {
        let cache = memory();
        assert!(cache.set_if_absent("k", "first", 60).await.unwrap());
        assert!(!cache.set_if_absent("k", "second", 60).await.unwrap());
        assert_eq!(cache.get("k").await.unwrap().as_deref(), Some("first"));
        let ttl = cache.ttl("k").await.unwrap();
        assert!((1..=60).contains(&ttl), "winner TTL untouched, got {ttl}");
    }

    // GWT: set_keepttl replaces the payload while the entry keeps its
    // remaining TTL (Redis SET ... KEEPTTL); a missing entry is not revived.
    #[tokio::test]
    async fn set_keepttl_preserves_ttl_and_missing_key_stays_missing() {
        let cache = memory();
        let CacheBackend::Memory(store) = &cache else {
            unreachable!("memory() always builds the memory backend");
        };
        cache.set_ex("k", "old", 60).await.unwrap();
        tokio::time::sleep(Duration::from_millis(1100)).await;
        store.set_keepttl("k", b"new".to_vec()).await.unwrap();
        assert_eq!(cache.get("k").await.unwrap().as_deref(), Some("new"));
        let ttl = cache.ttl("k").await.unwrap();
        assert!(
            (1..=59).contains(&ttl),
            "remaining TTL preserved, got {ttl}"
        );
        store.set_keepttl("gone", b"x".to_vec()).await.unwrap();
        assert_eq!(cache.get("gone").await.unwrap(), None);
    }

    // GWT: a literal (no-wildcard) scan pattern matches exactly that key and
    // a multi-* pattern matches nothing — scan results feed delete_keys, so
    // an unrecognized shape must under-match, never return the whole store.
    #[tokio::test]
    async fn scan_keys_literal_and_multi_star_never_return_everything() {
        let cache = memory();
        cache.set_ex("perm:r1:u1", "a", 60).await.unwrap();
        cache.set_ex("perm:r1:u2", "b", 60).await.unwrap();
        // Literal (no `*`): exact key — the permission invalidation chain
        // passes such patterns and must not wipe the store on memory.
        let keys = cache.scan_keys("perm:r1:u1").await.unwrap();
        assert_eq!(keys, vec!["perm:r1:u1".to_string()]);
        // A single middle star still globs (prefix + suffix).
        let mid = cache.scan_keys("perm:*:u2").await.unwrap();
        assert_eq!(mid, vec!["perm:r1:u2".to_string()]);
        // Multi-* (never used today) under-matches instead of matching all.
        assert!(cache.scan_keys("perm:*:u*").await.unwrap().is_empty());
        let glob = cache.scan_keys("perm:r1:*").await.unwrap();
        assert_eq!(glob.len(), 2);
    }

    // GWT: set_ex with ttl 0 is an error on both backends (Redis SETEX
    // rejects it), never a silent write-and-vanish.
    #[tokio::test]
    async fn set_ex_rejects_zero_ttl() {
        let cache = memory();
        assert!(cache.set_ex("k", "v", 0).await.is_err());
        assert_eq!(cache.get("k").await.unwrap(), None);
    }

    // GWT: the ms variant preserves sub-second TTLs (the OTP restore path
    // relies on this — the old seconds floor kept a record alive ~1s past
    // its recorded expiry); a zero TTL is invalid on both backends.
    #[tokio::test]
    async fn set_if_absent_ms_honors_subsecond_ttl() {
        let cache = memory();
        assert!(
            cache
                .set_if_absent_ms("k", b"v".to_vec(), 300)
                .await
                .unwrap()
        );
        tokio::time::sleep(Duration::from_millis(450)).await;
        assert_eq!(cache.get("k").await.unwrap(), None);
        assert!(
            cache
                .set_if_absent_ms("k2", b"v".to_vec(), 0)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn get_del_is_atomic_remove() {
        let cache = memory();
        cache
            .set_ex("k", b"\x00\x01payload".to_vec(), 60)
            .await
            .unwrap();
        let bytes = cache.get_del("k").await.unwrap().unwrap();
        assert_eq!(bytes, b"\x00\x01payload");
        assert_eq!(cache.get_del("k").await.unwrap(), None);
    }

    // GWT: GETDEL on a logically expired entry must be nil. `expire(_, 0)` is
    // immediate logical expiry, but the stale entry stays physically in the
    // map until the housekeeper sweeps it — a TTL-unaware claim (the former
    // `Cache::remove`) hands the dead value back, so only an expiry-aware
    // claim passes both this and `get_del_is_atomic_remove`.
    #[tokio::test]
    async fn get_del_treats_expired_entry_as_absent() {
        let cache = memory();
        cache.set_ex("k", b"payload".to_vec(), 60).await.unwrap();
        cache.expire("k", 0).await.unwrap();
        assert_eq!(cache.get_del("k").await.unwrap(), None);
    }

    #[tokio::test]
    async fn set_ops_roundtrip() {
        let cache = memory();
        cache.sadd("fams", "f1").await.unwrap();
        cache.sadd("fams", "f2").await.unwrap();
        let mut members = cache.smembers("fams").await.unwrap();
        members.sort();
        assert_eq!(members, vec!["f1".to_string(), "f2".to_string()]);
        cache.srem("fams", "f1").await.unwrap();
        assert_eq!(
            cache.smembers("fams").await.unwrap(),
            vec!["f2".to_string()]
        );
        cache.srem("fams", "f2").await.unwrap();
        assert!(cache.smembers("fams").await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn scan_matches_prefix_glob_and_delete_keys() {
        let cache = memory();
        cache.set_ex("perm:r1:u1", "a", 60).await.unwrap();
        cache.set_ex("perm:r1:u2", "b", 60).await.unwrap();
        cache.set_ex("perm:r2:u1", "c", 60).await.unwrap();
        let mut keys = cache.scan_keys("perm:r1:*").await.unwrap();
        keys.sort();
        assert_eq!(
            keys,
            vec!["perm:r1:u1".to_string(), "perm:r1:u2".to_string()]
        );
        cache.delete_keys(&keys).await.unwrap();
        assert_eq!(cache.get("perm:r1:u1").await.unwrap(), None);
        assert_eq!(cache.get("perm:r2:u1").await.unwrap().as_deref(), Some("c"));
    }

    #[tokio::test]
    async fn expire_returns_false_for_missing_key() {
        let cache = memory();
        assert!(!cache.expire("nope", 60).await.unwrap());
    }

    #[tokio::test]
    async fn values_expire_after_ttl() {
        let cache = memory();
        cache.set_ex("k", "v", 1).await.unwrap();
        tokio::time::sleep(Duration::from_millis(1200)).await;
        assert_eq!(cache.get("k").await.unwrap(), None);
    }

    // GWT: the replay guard records `"{code}:{epoch}"` under a TTL; the same
    // code re-submitted (even at a different epoch-second) is a replay and
    // must be rejected, while a DIFFERENT code must be recorded normally.
    #[tokio::test]
    async fn replay_guard_rejects_same_code_but_allows_new_code() {
        let cache = memory();
        assert!(cache.consume_replay_guard("k", "482913", 60).await.unwrap());
        // Same code at a later epoch-second: still a replay (prefix match).
        tokio::time::sleep(Duration::from_millis(1100)).await;
        assert!(!cache.consume_replay_guard("k", "482913", 60).await.unwrap());
        // A different code replaces the record (production sends a fresh code
        // with a fresh key, but the guard must also behave for key reuse).
        assert!(cache.consume_replay_guard("k", "159357", 60).await.unwrap());
        // Replaying the new code is rejected again.
        assert!(!cache.consume_replay_guard("k", "159357", 60).await.unwrap());
        // TTL bounds the record: after expiry the same code is acceptable again.
        assert!(
            cache
                .consume_replay_guard("short_ttl", "111222", 1)
                .await
                .unwrap()
        );
        tokio::time::sleep(Duration::from_millis(1200)).await;
        assert!(
            cache
                .consume_replay_guard("short_ttl", "111222", 1)
                .await
                .unwrap()
        );
    }

    // GWT: set_batch_ex writes every pair with its own TTL on both backends.
    #[tokio::test]
    async fn set_batch_ex_writes_all_pairs() {
        let cache = memory();
        cache
            .set_batch_ex(&[
                ("a".to_string(), b"1".to_vec(), 60),
                ("b".to_string(), b"2".to_vec(), 60),
            ])
            .await
            .unwrap();
        assert_eq!(cache.get("a").await.unwrap().as_deref(), Some("1"));
        assert_eq!(cache.get("b").await.unwrap().as_deref(), Some("2"));
    }

    #[tokio::test]
    async fn health_check_memory_always_ok() {
        memory().health_check().await.unwrap();
    }
}
