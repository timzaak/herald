use crate::infrastructure::redis::{ManagerConfig, RedisConnectionManager};
use redis::AsyncCommands;
use std::sync::Arc;
use tokio::task::JoinSet;

#[tokio::test]
async fn scenario_concurrent_connection_requests() {
    let config = ManagerConfig::default();
    let manager = RedisConnectionManager::new(config).await;

    if manager.is_err() {
        println!("Redis not available, skipping test");
        return;
    }

    let manager = Arc::new(manager.unwrap());

    let mut join_set = JoinSet::new();

    for i in 0..100 {
        let manager_clone = manager.clone();
        join_set.spawn(async move {
            let mut conn = manager_clone.get().await.unwrap();

            let key = format!("concurrent_test_{}", i);
            let value = format!("value_{}", i);

            let _: () = conn.set_ex(key.clone(), value.clone(), 60).await.unwrap();

            let retrieved: String = conn.get(key.clone()).await.unwrap();
            assert_eq!(retrieved, value);

            let _: () = conn.del(&key).await.unwrap();

            let deleted: Option<String> = conn.get(&key).await.unwrap();
            assert!(deleted.is_none());

            Ok::<(), anyhow::Error>(())
        });
    }

    let mut success_count = 0;
    let mut failure_count = 0;

    while let Some(result) = join_set.join_next().await {
        match result {
            Ok(task_result) => match task_result {
                Ok(_) => success_count += 1,
                Err(_) => failure_count += 1,
            },
            Err(_) => failure_count += 1,
        }
    }

    assert_eq!(
        success_count, 100,
        "All 100 concurrent requests should succeed"
    );
    assert_eq!(failure_count, 0, "No requests should fail");

    let mut conn = manager.get().await.unwrap();
    let keys: Vec<String> = conn.keys("concurrent_test_*").await.unwrap();
    assert!(keys.is_empty(), "All test keys should be cleaned up");
}

#[tokio::test]
async fn scenario_concurrent_read_operations() {
    let config = ManagerConfig::default();
    let manager = RedisConnectionManager::new(config).await;

    if manager.is_err() {
        println!("Redis not available, skipping test");
        return;
    }

    let manager = Arc::new(manager.unwrap());

    let key = "concurrent_read_key";
    let expected_value = "shared_value_12345";

    {
        let mut conn = manager.get().await.unwrap();
        let _: () = conn.set(key, expected_value).await.unwrap();
    }

    let mut join_set = JoinSet::new();

    for _ in 0..50 {
        let manager_clone = manager.clone();
        let key = key.to_string();

        join_set.spawn(async move {
            let mut conn = manager_clone.get().await.unwrap();
            let value: String = conn.get(key).await.unwrap();
            Ok::<String, anyhow::Error>(value)
        });
    }

    let mut success_count = 0;
    let mut inconsistent_count = 0;

    while let Some(result) = join_set.join_next().await {
        if let Ok(task_result) = result
            && let Ok(value) = task_result
        {
            if value == expected_value {
                success_count += 1;
            } else {
                inconsistent_count += 1;
            }
        }
    }

    assert_eq!(success_count, 50, "All 50 reads should succeed");
    assert_eq!(inconsistent_count, 0, "No inconsistent reads");

    let mut conn = manager.get().await.unwrap();
    let _: () = conn.del(key).await.unwrap();
}

#[tokio::test]
async fn scenario_concurrent_write_operations_different_keys() {
    let config = ManagerConfig::default();
    let manager = RedisConnectionManager::new(config).await;

    if manager.is_err() {
        println!("Redis not available, skipping test");
        return;
    }

    let manager = Arc::new(manager.unwrap());

    let mut join_set = JoinSet::new();

    for i in 0..50 {
        let manager_clone = manager.clone();
        join_set.spawn(async move {
            let mut conn = manager_clone.get().await.unwrap();

            let key = format!("write_test_{}", i);
            let value = format!("value_{}", i);

            let _: () = conn.set_ex(key.clone(), &value, 60).await.unwrap();

            let read_back: String = conn.get(&key).await.unwrap();
            assert_eq!(read_back, value);

            Ok::<(), anyhow::Error>(())
        });
    }

    let mut success_count = 0;
    let mut failure_count = 0;

    while let Some(result) = join_set.join_next().await {
        match result {
            Ok(task_result) => match task_result {
                Ok(_) => success_count += 1,
                Err(_) => failure_count += 1,
            },
            Err(_) => failure_count += 1,
        }
    }

    assert_eq!(success_count, 50, "All 50 writes should succeed");
    assert_eq!(failure_count, 0, "No writes should fail");

    let mut conn = manager.get().await.unwrap();
    for i in 0..50 {
        let key = format!("write_test_{}", i);
        let value: Option<String> = conn.get(&key).await.unwrap();
        assert!(value.is_some(), "Key {} should exist", key);
    }

    for i in 0..50 {
        let key = format!("write_test_{}", i);
        let _: () = conn.del(&key).await.unwrap();
    }
}

#[tokio::test]
async fn scenario_concurrent_operations_with_manager_clone() {
    let config = ManagerConfig::default();
    let manager = RedisConnectionManager::new(config).await;

    if manager.is_err() {
        println!("Redis not available, skipping test");
        return;
    }

    let manager = Arc::new(manager.unwrap());

    let mut join_set = JoinSet::new();

    for i in 0..50 {
        let manager_clone = manager.clone();
        join_set.spawn(async move {
            let _manager_clone_2 = manager_clone.clone();

            let mut conn = manager_clone.get().await.unwrap();

            let key = format!("clone_test_{}", i);
            let value = format!("value_{}", i);

            let _: () = conn.set_ex(key.clone(), &value, 60).await.unwrap();
            let read_back: String = conn.get(&key).await.unwrap();
            assert_eq!(read_back, value);

            Ok::<(), anyhow::Error>(())
        });
    }

    let mut success_count = 0;
    let mut failure_count = 0;

    while let Some(result) = join_set.join_next().await {
        match result {
            Ok(task_result) => match task_result {
                Ok(_) => success_count += 1,
                Err(_) => failure_count += 1,
            },
            Err(_) => failure_count += 1,
        }
    }

    assert_eq!(success_count, 50, "All 50 tasks should succeed");
    assert_eq!(failure_count, 0, "No tasks should fail");

    let mut conn = manager.get().await.unwrap();
    for i in 0..50 {
        let key = format!("clone_test_{}", i);
        let _: () = conn.del(key).await.unwrap();
    }
}

#[tokio::test]
async fn scenario_mixed_concurrent_operations() {
    let config = ManagerConfig::default();
    let manager = RedisConnectionManager::new(config).await;

    if manager.is_err() {
        println!("Redis not available, skipping test");
        return;
    }

    let manager = Arc::new(manager.unwrap());

    {
        let mut conn = manager.get().await.unwrap();
        for i in 0..20 {
            let key = format!("mixed_test_{}", i);
            let value = format!("initial_value_{}", i);
            let _: () = conn.set(key, value).await.unwrap();
        }
    }

    let mut join_set = JoinSet::new();

    for i in 0..20 {
        let manager_clone = manager.clone();
        join_set.spawn(async move {
            let mut conn = manager_clone.get().await.unwrap();
            let key = format!("mixed_test_{}", i);
            let value: Option<String> = conn.get(key).await.unwrap();
            Ok::<bool, anyhow::Error>(value.is_some())
        });
    }

    for i in 20..40 {
        let manager_clone = manager.clone();
        join_set.spawn(async move {
            let mut conn = manager_clone.get().await.unwrap();
            let key = format!("mixed_test_{}", i);
            let value = format!("new_value_{}", i);
            let _: () = conn.set_ex(&key, &value, 60).await.unwrap();
            Ok::<bool, anyhow::Error>(true)
        });
    }

    for i in 0..20 {
        let manager_clone = manager.clone();
        join_set.spawn(async move {
            let mut conn = manager_clone.get().await.unwrap();
            let key = format!("mixed_test_{}", i);
            let _: () = conn.del(&key).await.unwrap();
            Ok::<bool, anyhow::Error>(true)
        });
    }

    let mut success_count = 0;
    let mut failure_count = 0;

    while let Some(result) = join_set.join_next().await {
        match result {
            Ok(task_result) => match task_result {
                Ok(_) => success_count += 1,
                Err(_) => failure_count += 1,
            },
            Err(_) => failure_count += 1,
        }
    }

    assert_eq!(success_count, 60, "All 60 operations should succeed");
    assert_eq!(failure_count, 0, "No operations should fail");

    let mut conn = manager.get().await.unwrap();
    for i in 20..40 {
        let key = format!("mixed_test_{}", i);
        let _: () = conn.del(key).await.unwrap();
    }
}

#[tokio::test]
async fn scenario_stress_test_high_concurrency() {
    let config = ManagerConfig::default();
    let manager = RedisConnectionManager::new(config).await;

    if manager.is_err() {
        println!("Redis not available, skipping test");
        return;
    }

    let manager = Arc::new(manager.unwrap());

    let mut join_set = JoinSet::new();

    for i in 0..200 {
        let manager_clone = manager.clone();
        join_set.spawn(async move {
            let mut conn = manager_clone.get().await.unwrap();

            let key = format!("stress_test_{}", i);
            let value = format!("value_{}", i);

            let _: () = conn.set_ex(key.clone(), value, 60).await.unwrap();
            let _: () = conn.del(key).await.unwrap();

            Ok::<(), anyhow::Error>(())
        });
    }

    let mut success_count = 0;
    let mut failure_count = 0;

    while let Some(result) = join_set.join_next().await {
        match result {
            Ok(task_result) => match task_result {
                Ok(_) => success_count += 1,
                Err(_) => failure_count += 1,
            },
            Err(_) => failure_count += 1,
        }
    }

    assert_eq!(success_count, 200, "All 200 operations should succeed");
    assert_eq!(failure_count, 0, "No operations should fail");

    let mut conn = manager.get().await.unwrap();
    let keys: Vec<String> = conn.keys("stress_test_*").await.unwrap();
    assert!(keys.is_empty(), "All stress test keys should be cleaned up");
}
