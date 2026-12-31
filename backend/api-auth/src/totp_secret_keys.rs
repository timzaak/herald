// Single construction point for the realm TOTP DEK used by api-auth handlers:
// every call site resolves the active DEK here and passes it explicitly into
// the domain crypto functions — encryption and decryption always share the
// same active DEK (no version dispatch, no legacy fallback).

use std::sync::Arc;

use herald_api_base::application::http::state::AppState;
use herald_core::domain::common::entities::app_errors::CoreError;
use herald_core::domain::totp_key_management::RealmTotpKey;
use herald_core::domain::totp_key_management::RealmTotpKeyService;
use herald_core::domain::totp_key_management::RealmTotpKeyServiceImpl;
use herald_core::infrastructure::totp_key_management::PostgresRealmTotpKeyRepository;

pub(crate) async fn ensure_realm_dek(
    state: &AppState,
    realm_id: &str,
) -> Result<RealmTotpKey, CoreError> {
    let service = RealmTotpKeyServiceImpl::new(Arc::new(PostgresRealmTotpKeyRepository::new(
        state.db.clone(),
    )));
    service.ensure_realm_key(realm_id).await
}
