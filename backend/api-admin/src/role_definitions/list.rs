use crate::role_definitions::types::{ErrorResponse, RoleResponse};
use axum::{
    Extension,
    extract::{Query, State},
};
use herald_api_base::application::http::common::auth_utils::AdminIdentity;
use herald_api_base::application::http::server::api_entities::{ApiError, ApiResult};
use herald_api_base::application::http::state::AppState;
use herald_core::domain::authentication::Identity;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListRolesQuery {
    pub client_id: Option<String>,
}

/// List roles by realm_id (omit clientId to list roles from all clients)
#[utoipa::path(
    get,
    path = "/api/roles/define",
    tag = "role-definitions",
    params(
        ("clientId" = Option<String>, Query, description = "Client ID filter (omit to list roles from all clients in the realm)")
    ),
    summary = "List roles in the realm",
    description = "List role definitions in the realm. Omit clientId to list roles from all clients; pass clientId to filter to a specific client. Requires `roles.view` permission.",
        responses(
        (status = 200, description = "List of roles", body = Vec<RoleResponse>),
        (status = 403, description = "Forbidden - Insufficient permissions (requires roles.view)", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    ),
    security(("bearer_auth" = []))
)]
pub async fn list_roles(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Query(query): Query<ListRolesQuery>,
) -> Result<ApiResult<Vec<RoleResponse>>, ApiError> {
    let admin = AdminIdentity::require(identity, "role definitions")?;
    let realm_id = admin.realm_id().to_string();
    admin.require_permission(&state, "roles", "view").await?;
    // Absent/blank clientId = no client filter (all clients in the realm).
    // No magic values: a client literally named "all" filters like any other.
    let client_filter = query
        .client_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let rows = if let Some(client_id) = client_filter {
        sqlx::query_as::<_, RoleResponse>(
            r#"
            SELECT id, name, description, realm_id, client_id, is_builtin
            FROM roles
            WHERE realm_id = $1 AND client_id = $2
            ORDER BY created_at DESC
            "#,
        )
        .bind(&realm_id)
        .bind(client_id)
        .fetch_all(&state.pool)
        .await
    } else {
        sqlx::query_as::<_, RoleResponse>(
            r#"
            SELECT id, name, description, realm_id, client_id, is_builtin
            FROM roles
            WHERE realm_id = $1
            ORDER BY created_at DESC
            "#,
        )
        .bind(&realm_id)
        .fetch_all(&state.pool)
        .await
    }
    .map_err(|e| {
        tracing::error!("Failed to list roles for realm {}: {e}", realm_id);
        ApiError::internal("Failed to list roles")
    })?;

    tracing::info!(
        "Listed {} roles for realm {} with client_id filter={:?}",
        rows.len(),
        realm_id,
        client_filter
    );

    if rows.is_empty() {
        tracing::warn!(
            "No roles found for realm {} (client_id filter={:?}). \
             This may indicate RBAC initialization did not complete successfully.",
            realm_id,
            client_filter
        );
    }

    Ok(ApiResult::ok(rows))
}
