// PrincipalRef: minimal authorization subject derived from `Identity`; never persisted —
// the backing entity (User or ClientApiKey) remains the source of truth.

/// Principal type constants — use these instead of bare string literals.
pub mod principal_types {
    pub const USER: &str = "user";
    pub const API_KEY: &str = "api_key";
    pub const CLIENT: &str = "client";
}

/// Authorization subject; users map to USER/user_id, API keys to API_KEY/client_api_keys.id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrincipalRef {
    /// Principal type (use `principal_types::*` constants)
    pub principal_type: &'static str,
    pub principal_id: String,
    pub realm_id: String,
}

impl std::fmt::Display for PrincipalRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "PrincipalRef(type={}, id={}, realm={})",
            self.principal_type, self.principal_id, self.realm_id
        )
    }
}
