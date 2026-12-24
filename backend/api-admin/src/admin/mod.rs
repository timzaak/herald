use axum::Router;
use axum::middleware::from_fn_with_state;
use herald_api_base::application::http::auth::identity_middleware::{
    inject_token_identity, require_admin_console_token,
};
use herald_api_base::application::http::state::AppState;

pub mod admin_users;
pub mod middleware;
pub mod permission;
pub mod permission_definitions;

/// Admin router; permission checks live in the service layer / handlers,
/// realm is session-derived from the admin console token.
pub fn admin_router_with_middleware(state: AppState) -> Router<AppState> {
    use crate::role_definitions;

    Router::new()
        // RBAC metadata management, main-admin only.
        .nest(
            "/define",
            role_definitions::role_defs_router()
                .layer(axum::middleware::from_fn(require_admin_console_token))
                .layer(from_fn_with_state(state.clone(), inject_token_identity)),
        )
}
