// Run the same assertions on both implementations, independent of scenario sampling.
use super::*;
use herald_api::application::http::oauth::device_functions::{
    device_confirm_transition, device_token_poll, device_verify_transition,
};
use herald_core::domain::{
    authentication::{ReauthResult, TargetOperation},
    points::{IdempotencyStatus, IdempotencyStore},
    security_constants::DEVICE_CODE_SLOW_DOWN_INCREMENT_SECONDS,
};
use herald_core::infrastructure::{
    authentication::{BrowserTokenStore, ReauthConsumeError, ReauthStore},
    cache::CacheBackend,
};
use serde_json::json;
use test_context::test_context;

/// Wrappers give the contract tests the same panic-safe teardown as
/// `#[test_context(SchemaTestContext)]` scenario tests: an assertion panic
/// must not leak the cloned schema.
struct RedisContext(SchemaTestContext);
struct MemoryContext(SchemaTestContext);

impl test_context::AsyncTestContext for RedisContext {
    async fn setup() -> Self {
        Self(SchemaTestContext::setup_with_backend(TestCacheBackend::Redis).await)
    }

    async fn teardown(self) {
        self.0.teardown().await;
    }
}

impl test_context::AsyncTestContext for MemoryContext {
    async fn setup() -> Self {
        Self(SchemaTestContext::setup_with_backend(TestCacheBackend::Memory).await)
    }

    async fn teardown(self) {
        self.0.teardown().await;
    }
}

#[test_context(RedisContext)]
#[tokio::test]
async fn redis(ctx: &mut RedisContext) {
    check(TestCacheBackend::Redis, &ctx.0).await;
}

#[test_context(MemoryContext)]
#[tokio::test]
async fn memory(ctx: &mut MemoryContext) {
    check(TestCacheBackend::Memory, &ctx.0).await;
}

async fn check(backend: TestCacheBackend, ctx: &SchemaTestContext) {
    let cache = &ctx.app_state.cache;
    // A Redis-only token store would let a memory scenario pass against the wrong backend.
    let redis = matches!(backend, TestCacheBackend::Redis);
    assert_eq!(cache.redis_manager().is_some(), redis);
    assert_eq!(
        matches!(
            ctx.app_state.browser_token_service.as_ref(),
            BrowserTokenStore::Redis(_)
        ),
        redis
    );
    assert_eq!(
        matches!(ctx.app_state.reauth_store.as_ref(), ReauthStore::Redis(_)),
        redis
    );
    let prefix = &ctx.schema_name;
    let limit_key = format!("{prefix}:limit");
    let lock_key = format!("{prefix}:lock");
    let device_key = format!("{prefix}:device");
    // The four checks touch disjoint keys, so their TTL expiry sleeps can overlap.
    tokio::join!(
        fixed_window(cache, &limit_key),
        idempotency(cache, &lock_key),
        device(cache, &device_key),
        reauth(ctx)
    );
}

async fn fixed_window(cache: &CacheBackend, key: &str) {
    assert_eq!(cache.check_rate_limit(key, 2, 1).await.unwrap(), (1, 1));
    // A longer window on subsequent hits must not postpone the original reset.
    let hit = || cache.check_rate_limit(key, 2, 60);
    let (a, b) = tokio::join!(hit(), hit());
    let mut hits = [a.unwrap(), b.unwrap()];
    hits.sort();
    assert_eq!(hits, [(0, 3), (1, 2)]);
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    assert_eq!(hit().await.unwrap(), (1, 1));
}

async fn idempotency(cache: &CacheBackend, key: &str) {
    let store = CachedIdempotencyStore::new(cache.clone());
    let acquire = || store.try_create_lock(key, "request");
    let (a, b) = tokio::join!(acquire(), acquire());
    assert_ne!(
        a.unwrap(),
        b.unwrap(),
        "only one request may process the transaction"
    );
    assert_eq!(
        store.get_status_from_cache(key).await,
        Some(IdempotencyStatus::Processing)
    );
    assert!(!store.claim_failed_for_retry(key).await.unwrap());
    store.mark_failed(key).await.unwrap();
    let retry = || store.claim_failed_for_retry(key);
    let (a, b) = tokio::join!(retry(), retry());
    assert_ne!(
        a.unwrap(),
        b.unwrap(),
        "only one retry may claim a failed transaction"
    );
    assert_eq!(
        store.get_status_from_cache(key).await,
        Some(IdempotencyStatus::Processing)
    );
    assert!(cache.ttl(key).await.unwrap() > 60);
    assert!((1..=60).contains(&cache.ttl(&format!("{key}:status")).await.unwrap()));
}

async fn device(cache: &CacheBackend, key: &str) {
    let poll = |now| device_token_poll(cache, key, now, "realm");
    let verify = |user| device_verify_transition(cache, key, "realm", user);
    let confirm = |approve| {
        device_confirm_transition(
            cache,
            key,
            "realm",
            "user",
            approve,
            Some("password"),
            false,
        )
    };
    let pending = json!({"realm_id":"realm", "client_id":"app", "status":"pending", "interval":5, "last_poll_at":0});
    assert_eq!(poll(10).await.unwrap()["error"], "expired_token");
    for approve in [false, true] {
        cache
            .set_ex(key, pending.to_string().into_bytes(), 120)
            .await
            .unwrap();
        assert_eq!(confirm(true).await.unwrap()["error"], "not_verified");
        assert_eq!(poll(10).await.unwrap()["error"], "authorization_pending");
        assert_eq!(poll(11).await.unwrap()["error"], "slow_down");
        let state: serde_json::Value =
            serde_json::from_str(&cache.get(key).await.unwrap().unwrap()).unwrap();
        assert_eq!(
            state["interval"],
            5 + DEVICE_CODE_SLOW_DOWN_INCREMENT_SECONDS
        );
        assert_eq!(
            verify("user").await.unwrap(),
            json!({"ok":true,"client_id":"app"})
        );
        assert_eq!(verify("other").await.unwrap()["error"], "already_used");
        assert_eq!(confirm(approve).await.unwrap()["ok"], true);
        assert_eq!(confirm(!approve).await.unwrap()["error"], "already_used");
        // A poll from another realm must neither disclose nor consume a decision.
        assert_eq!(
            device_token_poll(cache, key, 20, "other").await.unwrap()["error"],
            "invalid_request"
        );
        if approve {
            let (a, b) = tokio::join!(poll(21), poll(21));
            let results = [a.unwrap(), b.unwrap()];
            assert!(results.contains(&json!({"ok":true,"user_id":"user","client_id":"app","realm_id":"realm","auth_method":"password"})));
            assert!(results.contains(&json!({"ok":false,"error":"invalid_request"})));
        } else {
            assert_eq!(poll(21).await.unwrap()["error"], "access_denied");
        }
        assert!((1..=120).contains(&cache.ttl(key).await.unwrap()));
    }
}

async fn reauth(ctx: &SchemaTestContext) {
    let store = &ctx.app_state.reauth_store;
    let client = uuid::Uuid::now_v7();
    let realm = &ctx._realm_id;
    let target = TargetOperation::ChangePassword;
    let ticket = store
        .issue(ReauthResult {
            factor: herald_core::domain::authentication::ReauthFactor::Password,
            verified_at: chrono::Utc::now(),
            client_app_id: client,
            realm_id: realm.clone(),
            user_id: "user".into(),
            target_operation: target,
            consumed: false,
            expires_at: chrono::Utc::now() + chrono::Duration::seconds(120),
        })
        .await
        .unwrap();
    let consume = |op| store.consume(&ticket, realm, client, "user", op);
    assert_eq!(
        consume(TargetOperation::ChangeEmail).await.unwrap(),
        Err(ReauthConsumeError::TargetMismatch)
    );
    let (a, b) = tokio::join!(consume(target), consume(target));
    let results = [a.unwrap(), b.unwrap()];
    assert!(results.iter().any(|r| {
        r.as_ref()
            .is_ok_and(|v| v.factor == herald_core::domain::authentication::ReauthFactor::Password)
    }));
    assert!(results.contains(&Err(ReauthConsumeError::Consumed)));
    let expired = ctx.issue_expired_reauth(client, "user", target).await;
    assert_eq!(
        store
            .consume(&expired, realm, client, "user", target)
            .await
            .unwrap(),
        Err(ReauthConsumeError::Invalid)
    );
}
