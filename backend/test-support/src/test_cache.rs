use herald_api::application::http::{
    oauth::device_functions::init_device_functions, rate_limit::init_rate_limit_function,
    state::AppState,
};
use herald_core::infrastructure::{
    authentication::{
        BrowserTokenStore, MemoryBrowserTokenService, MemoryReauthStore, ReauthStore,
        RedisBrowserTokenService, RedisReauthStore, init_authentication_functions,
    },
    cache::{CacheBackend, MemoryCacheStore},
    points::init_idempotency_function,
    redis::{ManagerConfig, RedisConnectionManager},
};
use std::sync::Arc;
use tokio::sync::OnceCell;

#[derive(Clone, Copy)]
pub enum TestCacheBackend {
    Redis,
    Memory,
}

impl TestCacheBackend {
    pub fn for_scenario() -> Self {
        match std::env::var("TEST_CACHE_BACKEND").as_deref() {
            Ok("redis") => Self::Redis,
            Ok("memory") => Self::Memory,
            // An empty value (CI YAML `TEST_CACHE_BACKEND:` with no value) means unset.
            Ok("") | Ok("random") | Err(std::env::VarError::NotPresent) => {
                if uuid::Uuid::new_v4().as_u128() & 1 == 0 {
                    Self::Redis
                } else {
                    Self::Memory
                }
            }
            _ => panic!("TEST_CACHE_BACKEND must be redis, memory or random"),
        }
    }

    pub async fn stores(
        self,
        schema: &str,
        redis_url: &str,
    ) -> (CacheBackend, Arc<BrowserTokenStore>, Arc<ReauthStore>) {
        let backend = match self {
            Self::Redis => "redis",
            Self::Memory => "memory",
        };
        eprintln!(
            "SchemaTestContext test={} schema={schema} TEST_CACHE_BACKEND={backend}",
            std::thread::current().name().unwrap_or("unknown")
        );
        match self {
            Self::Memory => {
                let store = MemoryCacheStore::new();
                (
                    CacheBackend::Memory(store.clone()),
                    Arc::new(BrowserTokenStore::Memory(
                        MemoryBrowserTokenService::with_cache(store),
                    )),
                    Arc::new(ReauthStore::Memory(MemoryReauthStore::new())),
                )
            }
            Self::Redis => {
                // RedisConnectionManager::get selects DB 1 for every test connection.
                let manager = RedisConnectionManager::new(ManagerConfig {
                    url: redis_url.to_owned(),
                    test_mode: true,
                    test_db: 1,
                    ..ManagerConfig::default()
                })
                .await
                .expect("schema tests require Redis");
                (
                    CacheBackend::redis(manager.clone()),
                    Arc::new(BrowserTokenStore::Redis(RedisBrowserTokenService::new(
                        manager.clone(),
                    ))),
                    Arc::new(ReauthStore::Redis(RedisReauthStore::new(manager))),
                )
            }
        }
    }
}

pub async fn init_cache_functions(state: &AppState) {
    static INIT: OnceCell<()> = OnceCell::const_new();
    // A memory scenario must never consume the Redis initialization slot.
    let Some(manager) = state.cache.redis_manager() else {
        return;
    };
    INIT.get_or_init(|| async {
        init_rate_limit_function(state)
            .await
            .expect("load rate limit functions");
        init_device_functions(state)
            .await
            .expect("load device functions");
        init_idempotency_function(manager)
            .await
            .expect("load idempotency functions");
        init_authentication_functions(manager)
            .await
            .expect("load authentication functions");
    })
    .await;
}
