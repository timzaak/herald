pub mod detail;
pub mod list;
pub mod types;

use axum::Router;
use herald_api_base::application::http::state::AppState;
use herald_core::domain::audit::{
    ActorType, AuditAction, AuditCategory, AuditEventRepository, AuditResult, AuditTargetType,
    NewAuditEvent,
};

pub fn audit_router() -> Router<AppState> {
    Router::new()
        .route("/", axum::routing::get(list::list_audit_events))
        .route("/{eventId}", axum::routing::get(detail::get_audit_event))
}

pub(crate) async fn record_rbac_audit(
    state: &AppState,
    realm_id: &str,
    actor_id: String,
    actor_name: Option<String>,
    target_type: AuditTargetType,
    target_id: String,
    action: AuditAction,
    result: AuditResult,
    details: serde_json::Value,
) {
    if let Err(e) = state
        .audit_event_repository
        .create(NewAuditEvent {
            realm_id: realm_id.to_string(),
            category: AuditCategory::Rbac,
            action,
            actor_id,
            actor_type: Some(ActorType::Admin),
            actor_name,
            target_type,
            target_id,
            target_name: None,
            result,
            details: Some(details),
            ip_address: None,
            user_agent: None,
            trace_id: None,
        })
        .await
    {
        tracing::warn!(error = %e, "Failed to record RBAC audit event");
    }
}
