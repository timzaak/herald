// Realm TOTP DEK test provisioning: KEK material (TOTP_SECRET_KEY) for the
// per-operation sealing, plus get-or-create of the realm's active DEK.

#![allow(dead_code)]

use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use herald_core::domain::totp_key_management::RealmTotpKey;
use herald_core::domain::totp_key_management::ports::RealmTotpKeyService;
use herald_core::domain::totp_key_management::service::RealmTotpKeyServiceImpl;
use herald_core::infrastructure::totp_key_management::repositories::PostgresRealmTotpKeyRepository;
use std::sync::Arc;

/// KEK material satisfying the >=32-byte TOTP_SECRET_KEY test requirement.
pub(crate) const TEST_TOTP_KEK_MATERIAL: &str = "test_key_32_bytes_long_1234567890";

pub(crate) fn set_test_totp_kek_material() {
    // nextest runs each test in its own process, so env manipulation is safe.
    unsafe {
        std::env::set_var("TOTP_SECRET_KEY", TEST_TOTP_KEK_MATERIAL);
    }
}

/// Get-or-create the realm's active DEK through the production service stack.
pub(crate) async fn ensure_realm_totp_dek(ctx: &TestContext, realm_id: &str) -> RealmTotpKey {
    RealmTotpKeyServiceImpl::new(Arc::new(PostgresRealmTotpKeyRepository::new(
        ctx._app_state.db.clone(),
    )))
    .ensure_realm_key(realm_id)
    .await
    .expect("realm TOTP DEK must provision")
}
