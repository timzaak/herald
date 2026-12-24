pub mod delete_account;
pub mod permissions;
pub mod profile;
pub mod profile_attributes;
pub mod profile_locale;
pub mod roles;

use crate::application::http::state::AppState;
use axum::{
    Router,
    routing::{delete, get, post, put},
};

use profile_attributes::{get_my_attributes, set_my_attributes};
use profile_locale::update_my_locale;

pub use delete_account::__path_delete_account;
pub use profile::__path_change_password;
pub use profile::__path_get_profile;
pub use profile::__path_update_profile;
pub use profile_attributes::__path_get_my_attributes;
pub use profile_attributes::__path_set_my_attributes;
pub use profile_locale::__path_update_my_locale;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/roles", get(roles::get_user_roles))
        .route("/permissions", get(permissions::get_user_permissions))
        .route(
            "/profile",
            get(profile::get_profile).put(profile::update_profile),
        )
        // Self-service attributes (US-UA-005): server filters to selfEditable only.
        .route(
            "/profile/attributes",
            get(get_my_attributes).put(set_my_attributes),
        )
        // Self-service preferred locale (US-I18N-004): email-language sync.
        .route("/profile/locale", put(update_my_locale))
        .route("/change-password", post(profile::change_password))
        // Self-service soft-delete (BE-D07); relies on the /api/user group's identity layer.
        .route("/", delete(delete_account::delete_account))
}
