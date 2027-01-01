use axum::extract::{Extension, State};
use herald_api_base::application::http::{
    common::auth_utils::{SelfIdentity, require_first_party_credential},
    server::api_entities::{ApiError, ApiResult},
    state::AppState,
};
use herald_core::{
    domain::{
        authentication::{Identity, TokenCredentialContext},
        client::is_system_builtin_client,
        identity_center::Access,
    },
    infrastructure::identity_center::access_rows,
};
use serde::Serialize;
use utoipa::ToSchema;
use uuid::Uuid;
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PortalAccessStatus {
    Ready,
    Provisioning,
    Blocked,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PortalAppItemDto {
    pub id: Uuid,
    pub client_id: String,
    pub name: String,
    pub description: Option<String>,
    pub icon_url: Option<String>,
    pub protocol: String,
    pub login_url: Option<String>,
    pub require_mfa: bool,
    pub access_status: PortalAccessStatus,
    /// "READY" | "SCIM_PROVISIONING_IN_PROGRESS" | "SCIM_OUTCOME_VERIFYING" | "SCIM_CONFLICT_ADMIN_REVIEW" | "SCIM_PROVISIONING_FAILED"
    pub status_reason_code: String,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ListPortalAppsResponse {
    pub realm_id: String,
    pub session_mfa_verified: bool,
    pub apps: Vec<PortalAppItemDto>,
}
#[utoipa::path(get,path="/api/user/portal/apps",operation_id="listPortalApps",responses((status=200,body=ListPortalAppsResponse)),security(("bearer_auth"=[])))]
pub async fn list_portal_apps(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Extension(ctx): Extension<TokenCredentialContext>,
) -> Result<ApiResult<ListPortalAppsResponse>, ApiError> {
    require_first_party_credential(&ctx)?;
    let employee = SelfIdentity::require(identity)?;
    let realm_id = employee.realm_id();
    let rows = access_rows(&state.pool, &realm_id, employee.user_id(), None)
        .await
        .map_err(|_| ApiError::internal("Cannot load employee apps"))?;
    let mut apps = Vec::new();
    for row in rows {
        if !row.active {
            return Err(crate::eic_access_gate::denied("EIC_USER_DISABLED"));
        }
        if !row.assigned || !row.enabled || is_system_builtin_client(&row.client_id) {
            continue;
        }
        let (access_status, reason) = match row.eligibility() {
            Access::Ready => (PortalAccessStatus::Ready, "READY"),
            Access::Pending => (
                PortalAccessStatus::Provisioning,
                "SCIM_PROVISIONING_IN_PROGRESS",
            ),
            _ => (
                PortalAccessStatus::Blocked,
                if row.outcome_unknown {
                    "SCIM_OUTCOME_VERIFYING"
                } else if row
                    .link_status
                    .as_deref()
                    .is_some_and(|s| s.starts_with("conflict_"))
                {
                    "SCIM_CONFLICT_ADMIN_REVIEW"
                } else {
                    "SCIM_PROVISIONING_FAILED"
                },
            ),
        };
        apps.push(PortalAppItemDto {
            id: row.id,
            client_id: row.client_id,
            name: row.name,
            description: row.description,
            icon_url: row.icon_url,
            protocol: if row.saml { "saml" } else { "oidc" }.into(),
            login_url: row.login_url,
            require_mfa: row.require_mfa,
            access_status,
            status_reason_code: reason.into(),
        });
    }
    Ok(ApiResult::ok(ListPortalAppsResponse {
        realm_id,
        session_mfa_verified: ctx.mfa_verified,
        apps,
    }))
}
