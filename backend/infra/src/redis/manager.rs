use redis::aio::ConnectionManager;

use super::error::RedisError;

#[derive(Clone, Debug)]
pub struct ManagerConfig {
    pub url: String,
    pub default_db: u8,
    pub test_mode: bool,
    pub test_db: u8,
}

impl Default for ManagerConfig {
    fn default() -> Self {
        Self {
            url: "redis://127.0.0.1:6379/0".to_string(),
            default_db: 0,
            test_mode: false,
            test_db: 1,
        }
    }
}

#[derive(Debug)]
pub struct RedisConnectionManager {
    manager: ConnectionManager,
    config: ManagerConfig,
}

impl RedisConnectionManager {
    pub async fn new(config: ManagerConfig) -> Result<Self, RedisError> {
        let client = redis::Client::open(config.url.clone())
            .map_err(|e| RedisError::ConnectionFailed(e.to_string()))?;

        let manager = ConnectionManager::new(client)
            .await
            .map_err(|e| RedisError::ConnectionFailed(e.to_string()))?;

        let mut conn = manager.clone();
        redis::cmd("PING")
            .query_async::<String>(&mut conn)
            .await
            .map_err(|e| RedisError::CommandFailed(e.to_string()))?;

        Ok(Self { manager, config })
    }

    /// 生产 default_db / 测试 test_db 自动选择。
    pub async fn get(&self) -> Result<ConnectionManager, RedisError> {
        let target_db = if self.config.test_mode {
            self.config.test_db
        } else {
            self.config.default_db
        };

        let mut conn = self.manager.clone();
        redis::cmd("SELECT")
            .arg(target_db)
            .query_async::<()>(&mut conn)
            .await
            .map_err(|e| RedisError::CommandFailed(e.to_string()))?;

        Ok(conn)
    }

    pub async fn get_with_db(&self, db: u8) -> Result<ConnectionManager, RedisError> {
        let mut conn = self.manager.clone();
        redis::cmd("SELECT")
            .arg(db)
            .query_async::<()>(&mut conn)
            .await
            .map_err(|e| RedisError::CommandFailed(e.to_string()))?;

        Ok(conn)
    }

    pub async fn health_check(&self) -> Result<(), RedisError> {
        let mut conn = self.manager.clone();
        redis::cmd("PING")
            .query_async::<String>(&mut conn)
            .await
            .map_err(|e| RedisError::CommandFailed(e.to_string()))?;
        Ok(())
    }

    pub fn config(&self) -> &ManagerConfig {
        &self.config
    }
}

impl Clone for RedisConnectionManager {
    fn clone(&self) -> Self {
        Self {
            manager: self.manager.clone(),
            config: self.config.clone(),
        }
    }
}

#[path = "manager_test.rs"]
#[cfg(test)]
mod tests;
