use crate::audit::ActorType;
use crate::authentication::Identity;

/// Request-scoped audit metadata derived from the current HTTP request.
#[derive(Debug, Clone)]
pub struct AuditContext {
    /// Best-available identifier for pre-auth failures (e.g. attempted email) or "unknown"
    pub actor_id: String,
    /// `None` when the actor type cannot be determined (e.g. pre-identification failed login)
    pub actor_type: Option<ActorType>,
    pub actor_name: Option<String>,
    pub ip_address: Option<String>,
    pub user_agent: Option<String>,
    /// Currently always `None` (no trace-id middleware yet); carried to avoid re-threading signatures later
    pub trace_id: Option<String>,
}

impl AuditContext {
    /// Context for an admin operation. `ip` is the `ClientIp` extractor value (always `Some`, possibly empty).
    pub fn admin(identity: &Identity, ip: String, user_agent: Option<String>) -> Self {
        Self {
            actor_id: identity.user_id(),
            actor_type: Some(ActorType::Admin),
            actor_name: identity.as_user().map(|u| u.email.clone()),
            ip_address: Some(ip),
            user_agent,
            trace_id: None,
        }
    }

    /// Context for a self-service (end-user) operation.
    pub fn user(identity: &Identity, ip: String, user_agent: Option<String>) -> Self {
        Self {
            actor_id: identity.user_id(),
            actor_type: Some(ActorType::User),
            actor_name: identity.as_user().map(|u| u.email.clone()),
            ip_address: Some(ip),
            user_agent,
            trace_id: None,
        }
    }

    /// Context for an app backend calling through a Client-App-bound API key: the actor is the
    /// app itself; the API key id goes in event `details` (`viaApiKeyId`), never in `actor_id`.
    pub fn ext_client(
        client_id: &str,
        app_name: Option<String>,
        ip: String,
        user_agent: Option<String>,
    ) -> Self {
        Self {
            actor_id: client_id.to_string(),
            actor_type: Some(ActorType::Client),
            actor_name: app_name,
            ip_address: Some(ip),
            user_agent,
            trace_id: None,
        }
    }
}
