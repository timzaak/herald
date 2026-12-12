pub mod delete_account;
pub mod permissions;
pub mod profile;
pub mod profile_attributes;
pub mod roles;

use crate::application::http::state::AppState;
use axum::{
    Router,
    routing::{delete, get, post},
};

use profile_attributes::{get_my_attributes, set_my_attributes};

// Re-export for utoipa
pub use delete_account::__path_delete_account;
pub use profile::__path_change_password;
pub use profile::__path_get_profile;
pub use profile::__path_update_profile;
pub use profile_attributes::__path_get_my_attributes;
pub use profile_attributes::__path_set_my_attributes;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/roles", get(roles::get_user_roles))
        .route("/permissions", get(permissions::get_user_permissions))
        .route(
            "/profile",
            get(profile::get_profile).put(profile::update_profile),
        )
        // Self-service user attributes (user-attributes, US-UA-005):
        // scope-gated self face; server filters to selfEditable only.
        .route(
            "/profile/attributes",
            get(get_my_attributes).put(set_my_attributes),
        )
        .route("/change-password", post(profile::change_password))
        // Self-service account deletion (soft-delete) — BE-D07.
        // Mounted on the existing `/api/user` group, which already carries the
        // `inject_token_identity` layer (server/mod.rs); no extra layer needed.
        .route("/", delete(delete_account::delete_account))
}
