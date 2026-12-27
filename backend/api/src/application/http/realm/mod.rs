pub mod crud;
pub mod custom_domain_config;
pub mod email_otp_config;
pub mod passkey_config;
pub mod phone_login_config;
pub mod totp_config;
pub mod validators;
pub mod white_label_config;

pub use crud::{AdminUserResponse, ListRealmsResponse, RealmResponse};
pub use validators::{CreateRealmValidator, ListRealmsPaginatedQuery, UpdateRealmValidator};

use crate::application::http::state::AppState;
use axum::Router;

pub fn realm_router() -> Router<AppState> {
    let router = Router::new()
        .route(
            "/",
            axum::routing::get(crud::list_realms).post(crud::create_realm),
        )
        .route(
            "/paginated",
            axum::routing::get(crud::list_realms_paginated),
        )
        .route(
            "/{realmId}",
            axum::routing::get(crud::get_realm).put(crud::update_realm),
        )
        .route(
            "/{realmId}/config/totp",
            axum::routing::put(totp_config::handle_update_realm_totp_config),
        )
        .route(
            "/{realmId}/config/totp",
            axum::routing::get(totp_config::handle_get_realm_totp_config),
        )
        .route(
            "/{realmId}/config/passkey",
            axum::routing::put(passkey_config::handle_update_realm_passkey_config),
        )
        .route(
            "/{realmId}/config/passkey",
            axum::routing::get(passkey_config::handle_get_realm_passkey_config),
        )
        .route(
            "/{realmId}/config/email-otp",
            axum::routing::put(email_otp_config::handle_update_realm_email_otp_config),
        )
        .route(
            "/{realmId}/config/email-otp",
            axum::routing::get(email_otp_config::handle_get_realm_email_otp_config),
        )
        .route(
            "/{realmId}/config/phone-login",
            axum::routing::put(phone_login_config::handle_update_realm_phone_login_config),
        )
        .route(
            "/{realmId}/config/phone-login",
            axum::routing::get(phone_login_config::handle_get_realm_phone_login_config),
        )
        .route(
            "/{realmId}/config/white-label",
            axum::routing::get(white_label_config::handle_get_white_label_config),
        )
        .route(
            "/{realmId}/config/white-label/draft",
            axum::routing::put(white_label_config::handle_save_white_label_draft)
                .delete(white_label_config::handle_discard_white_label_draft),
        )
        .route(
            "/{realmId}/config/white-label/publish",
            axum::routing::post(white_label_config::handle_publish_white_label_config),
        )
        .route(
            "/{realmId}/config/white-label/restore",
            axum::routing::post(white_label_config::handle_restore_white_label_config),
        )
        .route(
            "/{realmId}/config/custom-domain",
            axum::routing::get(custom_domain_config::handle_get_custom_domain_config)
                .put(custom_domain_config::handle_update_custom_domain_config),
        );

    // Realm deletion is dormant: NOT exposed in prod. To ship it, move this
    // route into the chain above and restore the OpenAPI entry in
    // server/mod.rs; cfg(test) keeps the wipe tests running meanwhile.
    #[cfg(test)]
    let router = router.route("/{realmId}", axum::routing::delete(crud::delete_realm));

    router
}
