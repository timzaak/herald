pub mod api_keys;
pub mod audit;
pub mod client_apps;
pub mod common;
pub mod dashboard;
pub mod legal;
pub mod public_config;
pub mod rate_limit;
pub mod realm;
pub mod realm_config;
pub mod server;
pub mod user;
pub mod users;

pub mod state;

pub mod admin {
    pub use herald_api_admin::admin::*;
    pub use herald_api_admin::admin_router_with_middleware;
}

pub use herald_api_admin::permission;

pub use herald_api_admin::role_definitions;

pub mod auth {
    pub use herald_api_auth::*;
}

pub use herald_api_billing as billing;

pub mod ext {
    pub use herald_api_ext::*;
}

pub mod mcp {
    pub use herald_api_mcp::*;
}

pub mod oauth {
    pub use herald_api_oauth::*;
}

pub mod points {
    pub use herald_api_points::*;
}
