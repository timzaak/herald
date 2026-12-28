// US-I18N-004: self-service preferred-locale write (the update path — the
// signup-time seed in mailflow is write-once).

use axum::{
    Json,
    extract::{Extension, State},
};
use herald_api_base::application::http::valid::Valid;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use validator::Validate;

use crate::application::http::common::auth_utils::require_token_scope;
use crate::application::http::server::api_entities::{ApiError, ApiResult};
use crate::application::http::state::AppState;
use herald_core::domain::audit::{
    ActorType, AuditAction, AuditCategory, AuditEventRepository, AuditResult, AuditTargetType,
    NewAuditEvent,
};
use herald_core::domain::authentication::{CredentialScope, Identity, TokenCredentialContext};
use herald_core::domain::user::ports::UserRepository;
use herald_core::infrastructure::user::repositories::PostgresUserRepository;

use super::profile::{UserProfile, parse_user_id, profile_response, resolve_nickname};

#[derive(Debug, Serialize, Deserialize, ToSchema, Validate)]
pub struct UpdateMyLocaleRequest {
    /// Preferred BCP 47 tag for auth emails (e.g. `en`, `zh-CN`, `zh-TW`).
    #[validate(length(min = 2, max = 35))]
    pub locale: String,
}

/// Post-trim gate: junk tags must not ride verbatim into `{email kind}:{locale}`
/// template and cache keys. Only the lower bound is re-checked — trim shrinks,
/// so the wire `max = 35` still holds but the `min = 2` can be violated.
fn ensure_locale_tag(locale: &str) -> Result<(), ApiError> {
    if locale.len() >= 2
        && locale
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        Ok(())
    } else {
        Err(ApiError::bad_request("Invalid locale".to_string()))
    }
}

#[utoipa::path(
    put,
    path = "/api/user/profile/locale",
    tag = "user",
    operation_id = "update_my_locale",
    request_body = UpdateMyLocaleRequest,
    responses(
        (status = 200, description = "Locale updated (post-write profile, same shape as the GET)", body = UserProfile),
        (status = 400, description = "Invalid locale", body = crate::application::http::server::api_entities::ErrorResponse),
        (status = 401, description = "Unauthorized", body = crate::application::http::server::api_entities::ErrorResponse),
        (status = 403, description = "Missing the profile locale write scope", body = crate::application::http::server::api_entities::ErrorResponse),
        (status = 500, description = "Internal server error", body = crate::application::http::server::api_entities::ErrorResponse)
    )
)]
pub async fn update_my_locale(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Extension(context): Extension<TokenCredentialContext>,
    Valid(Json(payload)): Valid<Json<UpdateMyLocaleRequest>>,
) -> Result<ApiResult<UserProfile>, ApiError> {
    require_token_scope(&identity, &context, CredentialScope::ProfileWriteLocale)?;

    let locale = payload.locale.trim();
    ensure_locale_tag(locale)?;

    let user_repo = PostgresUserRepository::new(state.db.clone());
    let user_id = parse_user_id(&identity)?;
    let realm_id = identity.realm_id();

    // Load-before-write keeps same-value re-syncs (the frontend fires one on
    // every login/restore) idempotent: no UPDATE and no audit row per page
    // load; the write only sets `locale`, so respond from this read.
    let user = user_repo.get_user_by_id(user_id).await.map_err(|e| {
        tracing::error!("Failed to get user profile: {}", e);
        ApiError::internal("Failed to get user profile")
    })?;
    if user.locale.as_deref() == Some(locale) {
        let nickname = resolve_nickname(&user_repo, user_id, &user).await;
        return Ok(ApiResult::ok(profile_response(user, nickname)));
    }

    user_repo
        .set_user_locale(&realm_id, user_id, Some(locale.to_string()))
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "Failed to update user locale");
            ApiError::internal("Failed to update user locale".to_string())
        })?;

    // Best-effort: the write already succeeded, a recording failure must not
    // fail the response. Data minimization: record field + actor id only —
    // never the locale value or ip/user_agent.
    if let Err(error) = state
        .audit_event_repository
        .create(NewAuditEvent {
            realm_id: realm_id.clone(),
            category: AuditCategory::UserManagement,
            action: AuditAction::UserUpdate,
            actor_id: user_id.to_string(),
            actor_type: Some(ActorType::User),
            actor_name: None,
            target_type: AuditTargetType::User,
            target_id: user_id.to_string(),
            target_name: None,
            result: AuditResult::Success,
            details: Some(serde_json::json!({ "field": "locale" })),
            ip_address: None,
            user_agent: None,
            trace_id: None,
        })
        .await
    {
        tracing::warn!(%error, "Failed to record user locale update audit event");
    }

    let nickname = resolve_nickname(&user_repo, user_id, &user).await;
    Ok(ApiResult::ok(UserProfile {
        locale: Some(locale.to_string()),
        ..profile_response(user, nickname)
    }))
}
