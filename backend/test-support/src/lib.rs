pub mod auth_schema_test_context;
pub mod bare_schema_test_context;
pub mod fixtures;
pub mod helpers;
pub mod mock_oauth_urls;
pub mod schema_test_context;
pub mod shared;
pub mod test_cache;

pub const TEST_JWT_SECRET: &str = "test-jwt-secret-key-for-integration-tests-32b";

pub use auth_schema_test_context::AuthSchemaTestContext;
pub use bare_schema_test_context::BareSchemaTestContext;
pub use fixtures::{TestRealmFixture, TestRedisFixture, TestUserFixture};
pub use schema_test_context::SchemaTestContext;
