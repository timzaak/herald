// Single Redis Function library for the device flow (RFC 8628).
//
// One FUNCTION LOAD REPLACE registers every device-flow function atomically
// under the `herald_device` library:
//
// * device_verify_transition  -- atomic pending -> verified (device_verify.rs)
// * device_confirm_transition -- atomic verified -> authorized/denied
//   (device_confirm.rs)
// * device_token_poll         -- poll state machine + interval enforcement
//   (device_token.rs)
//
// Each function is the single validation authority for its transition; the
// handlers never pre-validate the device state on a plain read.

use herald_api_base::application::http::server::api_entities::ApiError;
use herald_api_base::application::http::state::AppState;
use herald_core::domain::security_constants::DEVICE_CODE_SLOW_DOWN_INCREMENT_SECONDS;
use herald_core::infrastructure::cache::CacheBackend;
use herald_core::infrastructure::redis::RedisConnectionManager;

const DEVICE_FUNCTION_LIBRARY: &str = "herald_device";

/// Lua source of the `herald_device` library. The realm check always runs
/// FIRST, in every function: a wrong-realm caller never learns or advances
/// the state (an error-priority choice pinned across verify/confirm/token).
///
/// device_verify_transition -- atomic pending -> verified transition. The
/// user_code -> user binding must be written atomically: two concurrent verify
/// calls on the same pending code must not both succeed (the later writer
/// would silently steal the earlier caller's binding after that caller
/// already received a 200). A single FCALL closes the GET -> decide -> SET
/// race, mirroring the `device_token_poll` pattern.
///
/// Operation order:
/// 1. Key missing                  -> not_found
/// 2. realm mismatch               -> realm_mismatch (a wrong-realm caller
///    never learns or advances the state)
/// 3. denied/consumed/authorized   -> already_confirmed (terminal)
/// 4. verified + same user         -> ok, idempotent (no write)
/// 5. verified + different user    -> already_used
/// 6. pending                      -> write verified + user binding -> ok
///
/// device_confirm_transition -- atomic verified -> authorized/denied
/// transition. The terminal write is conditional: it only lands when the
/// state is still `verified` in the same realm for the same user. This closes
/// the gate -> write race where two concurrent confirms (approve/deny) could
/// overwrite each other's terminal state — the second FCALL observes the
/// first one's terminal status and returns already_used instead, keeping the
/// state machine irreversible. The login consent gate cannot live inside the
/// function (it needs DB access), so the handler gates on the session user
/// first and this function is the single validation authority at the write.
///
/// Operation order:
/// 1. Key missing            -> not_found
/// 2. realm mismatch         -> realm_mismatch
/// 3. status == pending      -> not_verified
/// 4. status != verified     -> already_used (terminal)
/// 5. user mismatch          -> already_used
/// 6. verified + same user   -> write authorized/denied -> ok
///
/// device_token_poll -- atomic device token polling state management: all
/// state transitions and interval enforcement in a single FCALL invocation,
/// eliminating race conditions between concurrent poll requests.
///
/// Operation order (realm check first, terminal states next):
/// 1. Key missing           -> expired_token
/// 2. realm mismatch        -> invalid_request (PRD device-code.md §4.2:
///    every endpoint answers a wrong-realm poll with invalid_request,
///    whatever the status — pending/verified included)
/// 3. status == consumed    -> invalid_request
/// 4. status == denied      -> access_denied
/// 5. status == authorized  -> consume + return user data
/// 6. interval too fast     -> slow_down (interval += slow-down increment)
/// 7. pending / verified    -> authorization_pending
const DEVICE_FUNCTION_CODE: &str = "#!lua name=herald_device\n\
\n\
local function device_verify_transition(keys, args)\n\
  local key = keys[1]\n\
  local expected_realm = args[1]\n\
  local user_id = args[2]\n\
\n\
  local data = redis.call('GET', key)\n\
  if not data then\n\
    return cjson.encode({ok=false, error='not_found'})\n\
  end\n\
\n\
  local state = cjson.decode(data)\n\
\n\
  if state.realm_id ~= expected_realm then\n\
    return cjson.encode({ok=false, error='realm_mismatch'})\n\
  end\n\
\n\
  local status = state.status\n\
  if status == 'denied' or status == 'consumed' or status == 'authorized' then\n\
    return cjson.encode({ok=false, error='already_confirmed'})\n\
  end\n\
\n\
  if status == 'verified' then\n\
    if state.user_id == user_id then\n\
      return cjson.encode({ok=true, client_id=state.client_id})\n\
    end\n\
    return cjson.encode({ok=false, error='already_used'})\n\
  end\n\
\n\
  if status == 'pending' then\n\
    state.status = 'verified'\n\
    state.user_id = user_id\n\
    redis.call('SET', key, cjson.encode(state), 'KEEPTTL')\n\
    return cjson.encode({ok=true, client_id=state.client_id})\n\
  end\n\
\n\
  return cjson.encode({ok=false, error='not_found'})\n\
end\n\
redis.register_function('device_verify_transition', device_verify_transition)\n\
\n\
local function device_confirm_transition(keys, args)\n\
  local key = keys[1]\n\
  local expected_realm = args[1]\n\
  local user_id = args[2]\n\
  local approved = args[3]\n\
\n\
  local data = redis.call('GET', key)\n\
  if not data then\n\
    return cjson.encode({ok=false, error='not_found'})\n\
  end\n\
\n\
  local state = cjson.decode(data)\n\
\n\
  if state.realm_id ~= expected_realm then\n\
    return cjson.encode({ok=false, error='realm_mismatch'})\n\
  end\n\
\n\
  if state.status == 'pending' then\n\
    return cjson.encode({ok=false, error='not_verified'})\n\
  end\n\
\n\
  if state.status ~= 'verified' then\n\
    return cjson.encode({ok=false, error='already_used'})\n\
  end\n\
\n\
  if state.user_id ~= user_id then\n\
    return cjson.encode({ok=false, error='already_used'})\n\
  end\n\
\n\
  local new_status\n\
  if approved == '1' then\n\
    new_status = 'authorized'\n\
  else\n\
    new_status = 'denied'\n\
  end\n\
  state.status = new_status\n\
  redis.call('SET', key, cjson.encode(state), 'KEEPTTL')\n\
  return cjson.encode({ok=true, status=new_status})\n\
end\n\
redis.register_function('device_confirm_transition', device_confirm_transition)\n\
\n\
local function device_token_poll(keys, args)\n\
  local key = keys[1]\n\
  local now = tonumber(args[1])\n\
  local expected_realm = args[2]\n\
\n\
  local data = redis.call('GET', key)\n\
  if not data then\n\
    return cjson.encode({ok=false, error='expired_token'})\n\
  end\n\
\n\
  local state = cjson.decode(data)\n\
\n\
  -- Realm check BEFORE any state handling: a wrong-realm poll never learns\n\
  -- the authorization state and never advances it (no consume, no interval\n\
  -- bump). Returning invalid_request for every status keeps the error-code\n\
  -- contract of PRD device-code.md 4.2.\n\
  if state.realm_id ~= expected_realm then\n\
    return cjson.encode({ok=false, error='invalid_request'})\n\
  end\n\
\n\
  -- Terminal states first\n\
  if state.status == 'consumed' then\n\
    return cjson.encode({ok=false, error='invalid_request'})\n\
  end\n\
\n\
  if state.status == 'denied' then\n\
    return cjson.encode({ok=false, error='access_denied'})\n\
  end\n\
\n\
  -- Authorized: consume and return the user data (realm already verified\n\
  -- above).\n\
  if state.status == 'authorized' then\n\
    state.status = 'consumed'\n\
    state.last_poll_at = now\n\
    redis.call('SET', key, cjson.encode(state), 'KEEPTTL')\n\
    return cjson.encode({\n\
      ok=true,\n\
      user_id=state.user_id,\n\
      realm_id=state.realm_id,\n\
      client_id=state.client_id\n\
    })\n\
  end\n\
\n\
  -- Check polling interval\n\
  if state.last_poll_at > 0 then\n\
    local elapsed = now - state.last_poll_at\n\
    if elapsed < state.interval then\n\
      state.interval = state.interval + {SLOW_DOWN_INCREMENT}\n\
      state.last_poll_at = now\n\
      redis.call('SET', key, cjson.encode(state), 'KEEPTTL')\n\
      return cjson.encode({ok=false, error='slow_down'})\n\
    end\n\
  end\n\
\n\
  -- Still pending or verified\n\
  state.last_poll_at = now\n\
  redis.call('SET', key, cjson.encode(state), 'KEEPTTL')\n\
  return cjson.encode({ok=false, error='authorization_pending'})\n\
end\n\
redis.register_function('device_token_poll', device_token_poll)\n\
";

/// Load the device-flow Redis Function library (verify/confirm/token poll).
///
/// Idempotent -- safe to call multiple times (REPLACE semantics).
pub async fn init_device_functions(state: &AppState) -> Result<(), ApiError> {
    // Memory mode has no Redis: the Lua library has nothing to load into and
    // the transitions run the in-process state machine instead.
    let Some(manager) = state.cache.redis_manager() else {
        tracing::info!("Cache backend is memory; skipping device-flow Redis Function load");
        return Ok(());
    };
    let mut conn = manager
        .get()
        .await
        .map_err(|_| ApiError::internal("Internal server error"))?;

    redis::cmd("FUNCTION")
        .arg("LOAD")
        .arg("REPLACE")
        .arg(
            // {SLOW_DOWN_INCREMENT} is a placeholder so the increment stays
            // defined by DEVICE_CODE_SLOW_DOWN_INCREMENT_SECONDS rather than a
            // second, drifting copy inside the Lua source.
            DEVICE_FUNCTION_CODE.replace(
                "{SLOW_DOWN_INCREMENT}",
                &DEVICE_CODE_SLOW_DOWN_INCREMENT_SECONDS.to_string(),
            ),
        )
        .query_async::<String>(&mut conn)
        .await
        .map_err(|e| {
            tracing::error!(
                "Failed to load Redis Function library '{DEVICE_FUNCTION_LIBRARY}': {e}"
            );
            ApiError::internal("Internal server error")
        })?;

    tracing::info!("Redis Function library '{DEVICE_FUNCTION_LIBRARY}' loaded successfully");

    Ok(())
}

//
// The Lua functions above are the Redis implementation of the device-flow
// state machine. These wrappers dispatch to them on the Redis backend and
// re-implement the same decision trees in-process on the memory backend,
// under the store's flow lock (the single-instance equivalent of Redis
// single-threaded function execution). Both return the same JSON shapes,
// so the Lua contracts above stay authoritative for both backends.

/// Run a device-flow Redis Function over its single key and parse the
/// Lua-shaped JSON result.
async fn device_fcall(
    manager: &RedisConnectionManager,
    function: &str,
    device_key: &str,
    args: &[&str],
) -> Result<serde_json::Value, ApiError> {
    let mut conn = manager
        .get()
        .await
        .map_err(|_| ApiError::internal("Internal server error".to_string()))?;
    let result: String = redis::cmd("FCALL")
        .arg(function)
        .arg(1)
        .arg(device_key)
        .arg(args)
        .query_async(&mut conn)
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "Redis FCALL {function} failed");
            ApiError::internal("Internal server error")
        })?;
    parse_device_result(&result)
}

/// Outcome of loading a device state record for a memory-backend transition.
enum LoadedDeviceState {
    /// Lua-shaped error response for this transition (missing record or
    /// realm mismatch) — return it to the caller as-is.
    Respond(serde_json::Value),
    Ready(serde_json::Value),
}

/// Shared memory-branch preamble: read the record, parse it, and run the
/// realm check FIRST (a wrong-realm caller never learns or advances the
/// state, mirroring the Lua). Callers hold the store's flow guard. Each
/// transition supplies its own Lua error names.
async fn load_device_state(
    store: &herald_core::infrastructure::cache::MemoryCacheStore,
    device_key: &str,
    realm_id: &str,
    missing_error: &str,
    realm_mismatch_error: &str,
) -> Result<LoadedDeviceState, ApiError> {
    let Some(data) = store.get(device_key).await.map_err(device_cache_err)? else {
        return Ok(LoadedDeviceState::Respond(device_error(missing_error)));
    };
    let state: serde_json::Value = serde_json::from_str(&data).map_err(|e| {
        tracing::error!(error = %e, "Failed to parse device state");
        ApiError::internal("Internal server error")
    })?;
    if state.as_object().is_none() {
        tracing::error!("Device state record is not a JSON object");
        return Err(ApiError::internal("Internal server error"));
    }
    if state.get("realm_id").and_then(|v| v.as_str()) != Some(realm_id) {
        return Ok(LoadedDeviceState::Respond(device_error(
            realm_mismatch_error,
        )));
    }
    Ok(LoadedDeviceState::Ready(state))
}

/// Atomic pending -> verified. Returns the Lua-shaped result JSON
/// (`{ok:true, client_id}` or `{ok:false, error}`).
pub async fn device_verify_transition(
    cache: &CacheBackend,
    device_key: &str,
    realm_id: &str,
    user_id: &str,
) -> Result<serde_json::Value, ApiError> {
    match cache {
        CacheBackend::Redis(manager) => {
            device_fcall(
                manager,
                "device_verify_transition",
                device_key,
                &[realm_id, user_id],
            )
            .await
        }
        CacheBackend::Memory(store) => {
            let _guard = store.flow_guard().await;
            let mut state =
                match load_device_state(store, device_key, realm_id, "not_found", "realm_mismatch")
                    .await?
                {
                    LoadedDeviceState::Respond(response) => return Ok(response),
                    LoadedDeviceState::Ready(state) => state,
                };
            let obj = state.as_object_mut().ok_or_else(|| {
                tracing::error!("Device state record is not a JSON object");
                ApiError::internal("Internal server error")
            })?;
            let status = obj.get("status").and_then(|v| v.as_str()).unwrap_or("");
            if matches!(status, "denied" | "consumed" | "authorized") {
                return Ok(device_error("already_confirmed"));
            }
            if status == "verified" {
                if obj.get("user_id").and_then(|v| v.as_str()) == Some(user_id) {
                    return Ok(device_ok_client_id(&state));
                }
                return Ok(device_error("already_used"));
            }
            if status == "pending" {
                obj.insert(
                    "status".to_string(),
                    serde_json::Value::String("verified".to_string()),
                );
                obj.insert(
                    "user_id".to_string(),
                    serde_json::Value::String(user_id.to_string()),
                );
                device_keepttl(store, device_key, &state).await?;
                return Ok(device_ok_client_id(&state));
            }
            Ok(device_error("not_found"))
        }
    }
}

/// Atomic verified -> authorized/denied. Same contract as the Lua.
pub async fn device_confirm_transition(
    cache: &CacheBackend,
    device_key: &str,
    realm_id: &str,
    user_id: &str,
    approved: bool,
) -> Result<serde_json::Value, ApiError> {
    match cache {
        CacheBackend::Redis(manager) => {
            device_fcall(
                manager,
                "device_confirm_transition",
                device_key,
                &[realm_id, user_id, if approved { "1" } else { "0" }],
            )
            .await
        }
        CacheBackend::Memory(store) => {
            let _guard = store.flow_guard().await;
            let mut state =
                match load_device_state(store, device_key, realm_id, "not_found", "realm_mismatch")
                    .await?
                {
                    LoadedDeviceState::Respond(response) => return Ok(response),
                    LoadedDeviceState::Ready(state) => state,
                };
            let obj = state.as_object_mut().ok_or_else(|| {
                tracing::error!("Device state record is not a JSON object");
                ApiError::internal("Internal server error")
            })?;
            let status = obj.get("status").and_then(|v| v.as_str()).unwrap_or("");
            if status == "pending" {
                return Ok(device_error("not_verified"));
            }
            if status != "verified" || obj.get("user_id").and_then(|v| v.as_str()) != Some(user_id)
            {
                return Ok(device_error("already_used"));
            }
            let new_status = if approved { "authorized" } else { "denied" };
            obj.insert(
                "status".to_string(),
                serde_json::Value::String(new_status.to_string()),
            );
            device_keepttl(store, device_key, &state).await?;
            Ok(serde_json::json!({ "ok": true, "status": new_status }))
        }
    }
}

/// Atomic poll state machine + interval enforcement. Same contract as the
/// Lua (error names, consume-once, slow-down increments).
pub async fn device_token_poll(
    cache: &CacheBackend,
    device_key: &str,
    now: i64,
    realm_id: &str,
) -> Result<serde_json::Value, ApiError> {
    match cache {
        CacheBackend::Redis(manager) => {
            device_fcall(
                manager,
                "device_token_poll",
                device_key,
                &[&now.to_string(), realm_id],
            )
            .await
        }
        CacheBackend::Memory(store) => {
            let _guard = store.flow_guard().await;
            // Realm check BEFORE any state handling (PRD device-code.md 4.2),
            // enforced first by `load_device_state`.
            let mut state = match load_device_state(
                store,
                device_key,
                realm_id,
                "expired_token",
                "invalid_request",
            )
            .await?
            {
                LoadedDeviceState::Respond(response) => return Ok(response),
                LoadedDeviceState::Ready(state) => state,
            };
            let obj = state.as_object_mut().ok_or_else(|| {
                tracing::error!("Device state record is not a JSON object");
                ApiError::internal("Internal server error")
            })?;
            let status = obj.get("status").and_then(|v| v.as_str()).unwrap_or("");
            if status == "consumed" {
                return Ok(device_error("invalid_request"));
            }
            if status == "denied" {
                return Ok(device_error("access_denied"));
            }
            if status == "authorized" {
                let (user_id_v, realm_v, client_v) = (
                    obj.get("user_id")
                        .cloned()
                        .unwrap_or(serde_json::Value::Null),
                    obj.get("realm_id")
                        .cloned()
                        .unwrap_or(serde_json::Value::Null),
                    obj.get("client_id")
                        .cloned()
                        .unwrap_or(serde_json::Value::Null),
                );
                obj.insert(
                    "status".to_string(),
                    serde_json::Value::String("consumed".to_string()),
                );
                obj.insert("last_poll_at".to_string(), serde_json::Value::from(now));
                device_keepttl(store, device_key, &state).await?;
                return Ok(serde_json::json!({
                    "ok": true,
                    "user_id": user_id_v,
                    "realm_id": realm_v,
                    "client_id": client_v,
                }));
            }
            let interval = obj.get("interval").and_then(|v| v.as_i64()).unwrap_or(0);
            let last_poll_at = obj
                .get("last_poll_at")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            if last_poll_at > 0 {
                let elapsed = now.saturating_sub(last_poll_at);
                if elapsed < interval {
                    obj.insert(
                        "interval".to_string(),
                        serde_json::Value::from(
                            interval.saturating_add(DEVICE_CODE_SLOW_DOWN_INCREMENT_SECONDS),
                        ),
                    );
                    obj.insert("last_poll_at".to_string(), serde_json::Value::from(now));
                    device_keepttl(store, device_key, &state).await?;
                    return Ok(device_error("slow_down"));
                }
            }
            obj.insert("last_poll_at".to_string(), serde_json::Value::from(now));
            device_keepttl(store, device_key, &state).await?;
            Ok(device_error("authorization_pending"))
        }
    }
}

fn device_cache_err(e: herald_core::infrastructure::cache::CacheError) -> ApiError {
    tracing::error!(error = %e, "Memory device-flow cache error");
    ApiError::internal("Internal server error")
}

fn parse_device_result(result: &str) -> Result<serde_json::Value, ApiError> {
    serde_json::from_str(result).map_err(|e| {
        tracing::error!(error = %e, "Failed to parse device flow function result");
        ApiError::internal("Internal server error")
    })
}

fn device_error(error: &str) -> serde_json::Value {
    serde_json::json!({ "ok": false, "error": error })
}

fn device_ok_client_id(state: &serde_json::Value) -> serde_json::Value {
    serde_json::json!({ "ok": true, "client_id": state["client_id"].clone() })
}

/// Rewrite the state record preserving its remaining TTL (Lua SET KEEPTTL).
async fn device_keepttl(
    store: &herald_core::infrastructure::cache::MemoryCacheStore,
    key: &str,
    state: &serde_json::Value,
) -> Result<(), ApiError> {
    store
        .set_keepttl(key, state.to_string().into_bytes())
        .await
        .map_err(device_cache_err)
}
