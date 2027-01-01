// One FUNCTION LOAD REPLACE registers the device-flow functions atomically under `herald_device`.
// Each function is the single validation authority for its transition (handlers never pre-validate
// on a plain read); the realm check always runs FIRST — a wrong-realm caller never learns or advances state.

use herald_api_base::application::http::server::api_entities::ApiError;
use herald_api_base::application::http::state::AppState;
use herald_core::domain::security_constants::DEVICE_CODE_SLOW_DOWN_INCREMENT_SECONDS;
use herald_core::infrastructure::cache::CacheBackend;
use herald_core::infrastructure::redis::RedisConnectionManager;

const DEVICE_FUNCTION_LIBRARY: &str = "herald_device";

/// Lua source of the `herald_device` library.
///
/// device_verify_transition -- atomic pending -> verified: the user_code → user binding must be
/// written atomically, or two concurrent verifies could both succeed and the later writer would
/// silently steal the earlier caller's binding after that caller already got a 200.
///
/// device_confirm_transition -- atomic verified -> authorized/denied: the terminal write is
/// conditional on the state still being verified in the same realm for the same user, closing the
/// gate→write race between concurrent confirms (state machine stays irreversible). The login
/// consent gate needs DB access, so the handler gates on the session user and this function is
/// the single validation authority at the write.
///
/// device_token_poll -- all poll transitions and interval enforcement in one FCALL, eliminating
/// races between concurrent polls. A wrong-realm poll answers invalid_request whatever the status
/// (PRD device-code.md §4.2) and never learns or advances the state.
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
  local auth_method = args[4]\n\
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
    if auth_method and auth_method ~= '' then\n\
      state.auth_method = auth_method; state.mfa_verified = args[5] == '1'\n\
    end\n\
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
      client_id=state.client_id,\n\
      auth_method=state.auth_method,mfa_verified=state.mfa_verified or nil\n\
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
            // Placeholder so the increment stays defined by the constant, not a drifting copy in the Lua source.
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
    auth_method: Option<&str>,
    mfa_verified: bool,
) -> Result<serde_json::Value, ApiError> {
    let auth_method_arg = auth_method.unwrap_or("");
    match cache {
        CacheBackend::Redis(manager) => {
            device_fcall(
                manager,
                "device_confirm_transition",
                device_key,
                &[
                    realm_id,
                    user_id,
                    if approved { "1" } else { "0" },
                    auth_method_arg,
                    if mfa_verified { "1" } else { "0" },
                ],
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
            if approved && !auth_method_arg.is_empty() {
                obj.insert("mfa_verified".into(), mfa_verified.into());
                obj.insert(
                    "auth_method".to_string(),
                    serde_json::Value::String(auth_method_arg.to_string()),
                );
            }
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
                let (user_id_v, realm_v, client_v, auth_method_v) = (
                    obj.get("user_id")
                        .cloned()
                        .unwrap_or(serde_json::Value::Null),
                    obj.get("realm_id")
                        .cloned()
                        .unwrap_or(serde_json::Value::Null),
                    obj.get("client_id")
                        .cloned()
                        .unwrap_or(serde_json::Value::Null),
                    obj.get("auth_method")
                        .cloned()
                        .unwrap_or(serde_json::Value::Null),
                );
                obj.insert(
                    "status".to_string(),
                    serde_json::Value::String("consumed".to_string()),
                );
                obj.insert("last_poll_at".to_string(), serde_json::Value::from(now));
                device_keepttl(store, device_key, &state).await?;
                let mut response = serde_json::json!({
                    "ok": true,
                    "user_id": user_id_v,
                    "realm_id": realm_v,
                    "client_id": client_v,
                    "auth_method": auth_method_v,
                });
                if state.get("mfa_verified").and_then(|v| v.as_bool()) == Some(true)
                    && let Some(response_obj) = response.as_object_mut()
                {
                    response_obj.insert("mfa_verified".to_string(), true.into());
                }
                return Ok(response);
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

#[cfg(test)]
mod memory_tests {
    use super::*;

    /// WHY: `backend/README.md` requires the Memory mirror of `device_functions` to lock
    /// parity with the Redis Lua functions — specifically persisting non-empty `auth_method`
    /// on approval, omitting empty `auth_method`, and returning + consuming it on poll.
    #[tokio::test]
    async fn device_confirm_and_poll_preserve_auth_method_in_memory_backend() {
        let cache = CacheBackend::memory();
        let device_key = "device:code:test-auth-method";
        let initial = serde_json::json!({
            "realm_id": "master",
            "client_id": "cli-app",
            "status": "verified",
            "user_id": "user-1",
            "interval": 5,
            "last_poll_at": 0,
        });
        cache
            .set_ex(device_key, initial.to_string().into_bytes(), 300)
            .await
            .unwrap();

        let confirm = device_confirm_transition(
            &cache,
            device_key,
            "master",
            "user-1",
            true,
            Some("reauth"),
            false,
        )
        .await
        .unwrap();
        assert_eq!(confirm["ok"], serde_json::json!(true));
        assert_eq!(confirm["status"], serde_json::json!("authorized"));

        let poll = device_token_poll(&cache, device_key, 1_700_000_000, "master")
            .await
            .unwrap();
        assert_eq!(poll["ok"], serde_json::json!(true));
        assert_eq!(poll["user_id"], serde_json::json!("user-1"));
        assert_eq!(poll["client_id"], serde_json::json!("cli-app"));
        assert_eq!(poll["auth_method"], serde_json::json!("reauth"));

        // Second poll sees consumed state (one-time consumption invariant).
        let replay = device_token_poll(&cache, device_key, 1_700_000_010, "master")
            .await
            .unwrap();
        assert_eq!(replay["ok"], serde_json::json!(false));
        assert_eq!(replay["error"], serde_json::json!("invalid_request"));
    }

    #[tokio::test]
    async fn device_confirm_omits_empty_auth_method_in_memory_backend() {
        let cache = CacheBackend::memory();
        let device_key = "device:code:test-empty-auth-method";
        let initial = serde_json::json!({
            "realm_id": "master",
            "client_id": "cli-app",
            "status": "verified",
            "user_id": "user-2",
            "interval": 5,
            "last_poll_at": 0,
        });
        cache
            .set_ex(device_key, initial.to_string().into_bytes(), 300)
            .await
            .unwrap();

        let confirm = device_confirm_transition(
            &cache,
            device_key,
            "master",
            "user-2",
            true,
            Some(""),
            false,
        )
        .await
        .unwrap();
        assert_eq!(confirm["ok"], serde_json::json!(true));

        let poll = device_token_poll(&cache, device_key, 1_700_000_000, "master")
            .await
            .unwrap();
        assert_eq!(poll["ok"], serde_json::json!(true));
        assert!(poll["auth_method"].is_null());
    }
}
