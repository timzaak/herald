use super::*;
use redis::AsyncCommands;

#[tokio::test]
async fn test_db_isolation() {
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

    let mut prod_conn = prod_manager.get().await.unwrap();
    let _: () = prod_conn.set("isolation_key", "prod_value").await.unwrap();

    let mut test_conn = test_manager.get().await.unwrap();
    let _: () = test_conn.set("isolation_key", "test_value").await.unwrap();

    let prod_value: String = prod_conn.get("isolation_key").await.unwrap();
    assert_eq!(prod_value, "prod_value");

    let test_value: String = test_conn.get("isolation_key").await.unwrap();
    assert_eq!(test_value, "test_value");

    let _: () = prod_conn.del("isolation_key").await.unwrap();
    let _: () = test_conn.del("isolation_key").await.unwrap();
}
