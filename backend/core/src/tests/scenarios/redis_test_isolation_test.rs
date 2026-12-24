use crate::infrastructure::redis::{ManagerConfig, RedisConnectionManager};
use redis::AsyncCommands;

#[tokio::test]
async fn scenario_test_environment_isolation() {
    let prod_config = ManagerConfig {
        url: "redis://127.0.0.1:6379/0".to_string(),
        default_db: 0,
        test_mode: false,
        test_db: 1,
    };
    let prod_manager = RedisConnectionManager::new(prod_config).await;
    let test_config = ManagerConfig {
        url: "redis://127.0.0.1:6379/0".to_string(),
        default_db: 0,
        test_mode: true,
        test_db: 1,
    };
    let test_manager = RedisConnectionManager::new(test_config).await;
    if prod_manager.is_err() || test_manager.is_err() {
        println!("Redis not available, skipping test");
        return;
    }

    let prod_manager = prod_manager.unwrap();
    let test_manager = test_manager.unwrap();

    let key = "isolation_test_key";
    let prod_value = "production_data";
    let test_value = "test_data";
    let mut prod_conn = prod_manager.get().await.unwrap();
    let _: () = prod_conn.set(key, prod_value).await.unwrap();
    let mut test_conn = test_manager.get().await.unwrap();
    let _: () = test_conn.set(key, test_value).await.unwrap();
    let prod_result: String = prod_conn.get(key).await.unwrap();
    assert_eq!(
        prod_result, prod_value,
        "Production data should not be affected"
    );
    let test_result: String = test_conn.get(key).await.unwrap();
    assert_eq!(test_result, test_value, "Test data should be independent");
    let _: () = prod_conn.del(key).await.unwrap();
    let _: () = test_conn.del(key).await.unwrap();
}

#[tokio::test]
async fn scenario_multiple_db_isolation() {
    let config0 = ManagerConfig {
        url: "redis://127.0.0.1:6379/0".to_string(),
        default_db: 0,
        test_mode: false,
        test_db: 0,
    };
    let manager0 = RedisConnectionManager::new(config0).await;

    let config1 = ManagerConfig {
        url: "redis://127.0.0.1:6379/0".to_string(),
        default_db: 0,
        test_mode: true,
        test_db: 1,
    };
    let manager1 = RedisConnectionManager::new(config1).await;

    let config5 = ManagerConfig {
        url: "redis://127.0.0.1:6379/0".to_string(),
        default_db: 0,
        test_mode: false,
        test_db: 5,
    };

    let manager5 = RedisConnectionManager::new(config5).await;
    if manager0.is_err() || manager1.is_err() || manager5.is_err() {
        println!("Redis not available, skipping test");
        return;
    }

    let manager0 = manager0.unwrap();
    let manager1 = manager1.unwrap();
    let manager5 = manager5.unwrap();

    let key = "multi_db_test_key";
    let mut conn0 = manager0.get().await.unwrap();
    let mut conn1 = manager1.get().await.unwrap();
    let mut conn5 = manager5.get_with_db(5).await.unwrap();

    let _: () = conn0.set(key, "value_db_0").await.unwrap();
    let _: () = conn1.set(key, "value_db_1").await.unwrap();
    let _: () = conn5.set(key, "value_db_5").await.unwrap();
    let val0: String = conn0.get(key).await.unwrap();
    let val1: String = conn1.get(key).await.unwrap();
    let val5: String = conn5.get(key).await.unwrap();

    assert_eq!(val0, "value_db_0");
    assert_eq!(val1, "value_db_1");
    assert_eq!(val5, "value_db_5");
    let _: () = conn0.del(key).await.unwrap();
    let _: () = conn1.del(key).await.unwrap();
    let _: () = conn5.del(key).await.unwrap();
}

#[tokio::test]
async fn scenario_test_mode_automatic_db_selection() {
    let test_config = ManagerConfig {
        url: "redis://127.0.0.1:6379/0".to_string(),
        default_db: 0,
        test_mode: true,
        test_db: 1,
    };
    let test_manager = RedisConnectionManager::new(test_config).await;
    let prod_config = ManagerConfig {
        url: "redis://127.0.0.1:6379/0".to_string(),
        default_db: 0,
        test_mode: false,
        test_db: 1,
    };
    let prod_manager = RedisConnectionManager::new(prod_config).await;
    if test_manager.is_err() || prod_manager.is_err() {
        println!("Redis not available, skipping test");
        return;
    }

    let test_manager = test_manager.unwrap();
    let prod_manager = prod_manager.unwrap();
    let _test_conn = test_manager.get().await.unwrap();
    let _prod_conn = prod_manager.get().await.unwrap();
}

#[tokio::test]
async fn scenario_concurrent_test_and_production_operations() {
    let test_config = ManagerConfig {
        url: "redis://127.0.0.1:6379/0".to_string(),
        default_db: 0,
        test_mode: true,
        test_db: 1,
    };
    let test_manager = RedisConnectionManager::new(test_config).await;

    let prod_config = ManagerConfig {
        url: "redis://127.0.0.1:6379/0".to_string(),
        default_db: 0,
        test_mode: false,
        test_db: 1,
    };
    let prod_manager = RedisConnectionManager::new(prod_config).await;
    if test_manager.is_err() || prod_manager.is_err() {
        println!("Redis not available, skipping test");
        return;
    }

    let test_manager = std::sync::Arc::new(test_manager.unwrap());
    let prod_manager = std::sync::Arc::new(prod_manager.unwrap());
    let mut join_set = tokio::task::JoinSet::new();

    for i in 0..20 {
        let manager = test_manager.clone();
        join_set.spawn(async move {
            let mut conn = manager.get().await.unwrap();
            let key = format!("test_op_{}", i);
            let value = format!("test_value_{}", i);
            let _: () = conn.set(key, value).await.unwrap();
            Ok::<(), anyhow::Error>(())
        });
    }

    for i in 0..20 {
        let manager = prod_manager.clone();
        join_set.spawn(async move {
            let mut conn = manager.get().await.unwrap();
            let key = format!("prod_op_{}", i);
            let value = format!("prod_value_{}", i);
            let _: () = conn.set(key, value).await.unwrap();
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

    assert_eq!(success_count, 40, "All 40 operations should succeed");
    assert_eq!(failure_count, 0, "No operations should fail");
    let mut test_conn = test_manager.get().await.unwrap();
    let mut prod_conn = prod_manager.get().await.unwrap();

    let test_keys: Vec<String> = test_conn.keys("test_op_*").await.unwrap();
    assert_eq!(test_keys.len(), 20, "Test environment should have 20 keys");

    let prod_keys: Vec<String> = prod_conn.keys("prod_op_*").await.unwrap();
    assert_eq!(
        prod_keys.len(),
        20,
        "Production environment should have 20 keys"
    );

    let prod_keys_in_test: Vec<String> = test_conn.keys("prod_op_*").await.unwrap();
    assert_eq!(
        prod_keys_in_test.len(),
        0,
        "Test environment should not have prod keys"
    );

    let test_keys_in_prod: Vec<String> = prod_conn.keys("test_op_*").await.unwrap();
    assert_eq!(
        test_keys_in_prod.len(),
        0,
        "Production environment should not have test keys"
    );
    for i in 0..20 {
        let _: () = test_conn.del(format!("test_op_{}", i)).await.unwrap();
        let _: () = prod_conn.del(format!("prod_op_{}", i)).await.unwrap();
    }
}

#[tokio::test]
async fn scenario_db_isolation_persistence_across_connections() {
    let test_config = ManagerConfig {
        url: "redis://127.0.0.1:6379/0".to_string(),
        default_db: 0,
        test_mode: true,
        test_db: 1,
    };
    let test_manager = RedisConnectionManager::new(test_config).await;

    let prod_config = ManagerConfig {
        url: "redis://127.0.0.1:6379/0".to_string(),
        default_db: 0,
        test_mode: false,
        test_db: 1,
    };
    let prod_manager = RedisConnectionManager::new(prod_config).await;
    if test_manager.is_err() || prod_manager.is_err() {
        println!("Redis not available, skipping test");
        return;
    }

    let test_manager = test_manager.unwrap();
    let prod_manager = prod_manager.unwrap();

    let key = "persistence_test";
    let test_value = "test_persistent_value";
    let prod_value = "prod_persistent_value";
    {
        let mut test_conn = test_manager.get().await.unwrap();
        let mut prod_conn = prod_manager.get().await.unwrap();

        let _: () = test_conn.set(key, test_value).await.unwrap();
        let _: () = prod_conn.set(key, prod_value).await.unwrap();
    }
    for i in 1..=3 {
        let mut test_conn = test_manager.get().await.unwrap();
        let mut prod_conn = prod_manager.get().await.unwrap();

        let test_val: String = test_conn.get(key).await.unwrap();
        let prod_val: String = prod_conn.get(key).await.unwrap();

        assert_eq!(
            test_val, test_value,
            "Iteration {}: Test data should persist",
            i
        );
        assert_eq!(
            prod_val, prod_value,
            "Iteration {}: Prod data should persist",
            i
        );
    }
    let mut test_conn = test_manager.get().await.unwrap();
    let mut prod_conn = prod_manager.get().await.unwrap();
    let _: () = test_conn.del(key).await.unwrap();
    let _: () = prod_conn.del(key).await.unwrap();
}

#[tokio::test]
async fn scenario_cleanup_isolation() {
    let test_config = ManagerConfig {
        url: "redis://127.0.0.1:6379/0".to_string(),
        default_db: 0,
        test_mode: true,
        test_db: 1,
    };
    let test_manager = RedisConnectionManager::new(test_config).await;

    let prod_config = ManagerConfig {
        url: "redis://127.0.0.1:6379/0".to_string(),
        default_db: 0,
        test_mode: false,
        test_db: 1,
    };
    let prod_manager = RedisConnectionManager::new(prod_config).await;
    if test_manager.is_err() || prod_manager.is_err() {
        println!("Redis not available, skipping test");
        return;
    }

    let test_manager = test_manager.unwrap();
    let prod_manager = prod_manager.unwrap();
    {
        let mut test_conn = test_manager.get().await.unwrap();
        let mut prod_conn = prod_manager.get().await.unwrap();

        let _: () = test_conn.set("cleanup_test", "test_data").await.unwrap();
        let _: () = prod_conn.set("cleanup_test", "prod_data").await.unwrap();
    }
    {
        let mut test_conn = test_manager.get().await.unwrap();
        let _: () = test_conn.del("cleanup_test").await.unwrap();
    }
    {
        let mut test_conn = test_manager.get().await.unwrap();
        let test_val: Option<String> = test_conn.get("cleanup_test").await.unwrap();
        assert!(test_val.is_none(), "Test environment should be cleaned");
    }
    {
        let mut prod_conn = prod_manager.get().await.unwrap();
        let prod_val: String = prod_conn.get("cleanup_test").await.unwrap();
        assert_eq!(
            prod_val, "prod_data",
            "Production environment should be unaffected"
        );
    }
    let mut prod_conn = prod_manager.get().await.unwrap();
    let _: () = prod_conn.del("cleanup_test").await.unwrap();
}
