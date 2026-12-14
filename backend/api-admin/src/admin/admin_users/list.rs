use crate::admin::admin_users::types::{
    ErrorResponse, ListUsersQuery, UserResponse, UserRoleDetail,
};
use axum::{
    Extension,
    extract::{Query, State},
    http::HeaderMap,
};
use herald_api_base::application::http::auth::util::{
    load_phone_login_settings, mask_phone, normalize_phone,
};
use herald_api_base::application::http::common::auth_utils::AdminIdentity;
use herald_api_base::application::http::common::pagination;
use herald_api_base::application::http::server::api_entities::PageResponse;
use herald_api_base::application::http::server::api_entities::{ApiError, ApiResult};
use herald_api_base::application::http::state::AppState;
use herald_core::domain::authentication::Identity;
use herald_core::domain::user::UserService;
use herald_core::domain::user::UserStatus;
use sqlx::Row;

/// List users by realm_id with pagination
///
/// Realm boundary check is enforced in Service layer
#[utoipa::path(
    get,
    path = "/api/users",
    tag = "users",
    summary = "List users in the realm",
    description = "List users with pagination. Requires `users.view` permission.",
    params(
        ("page" = Option<i32>, Query, description = "Page number (0-based)"),
        ("pageSize" = Option<i32>, Query, description = "Page size"),
        ("email" = Option<String>, Query, description = "Filter users by email (partial match)"),
        ("phone" = Option<String>, Query, description = "Filter by bound phone (exact match on the normalized E.164 form)"),
        ("status" = Option<UserStatus>, Query, description = "Filter by user status"),
    ),
    responses(
        (status = 200, description = "List of users", body = PageResponse<UserResponse>),
        (status = 400, description = "Bad request", body = ErrorResponse),
        (status = 403, description = "Forbidden - Insufficient permissions (requires users.view) or realm boundary violation", body = ErrorResponse),
        (status = 500, description = "Internal server error", body = ErrorResponse)
    ),
    security(("bearer_auth" = []))
)]
pub async fn list_users(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Query(query): Query<ListUsersQuery>,
    _headers: HeaderMap,
) -> Result<ApiResult<PageResponse<UserResponse>>, ApiError> {
    let admin = AdminIdentity::require(identity, "user management")?;
    let realm_id = admin.realm_id().to_string();
    admin
        .require_permission(&state, "users", "view")
        .await
        .inspect_err(|_e| {
            tracing::warn!(
                realm_id = %realm_id,
                user_id = %admin.user_id(),
                "User list permission denied"
            );
        })?;

    // Normalize pagination parameters
    let norm = pagination::PaginationRequest {
        page: query.page.unwrap_or(0) as i64,
        page_size: query.page_size.unwrap_or(10) as i64,
    }
    .normalize();

    // Phone search is an exact match on the normalized form: the input is
    // normalized with the realm's default country code.
    let phone_filter = match query.phone.as_deref() {
        Some(raw) if !raw.trim().is_empty() => {
            let settings = load_phone_login_settings(&state, &realm_id).await?;
            Some(
                normalize_phone(raw, &settings.default_country_code)
                    .ok_or_else(|| ApiError::bad_request("Invalid phone number"))?,
            )
        }
        _ => None,
    };

    // Call user service directly (Policy and Realm checks already done above)
    let user_service = state.service.user_service();
    let (users, total_count) = user_service
        .list_users(
            admin.identity().clone(),
            realm_id.clone(),
            norm.page as u64,
            norm.page_size as u64,
            query.email,
            query.status.map(i16::from),
            phone_filter,
        )
        .await
        .map_err(|e| {
            tracing::error!("Failed to list users: {e}");
            ApiError::internal("Failed to list users")
        })?;

    // Fetch nicknames for all users using LEFT JOIN
    // Following pattern from backend/api/src/application/http/user/profile.rs:54
    let user_ids: Vec<uuid::Uuid> = users.iter().map(|u| u.id).collect();

    // Nickname and role lookups are independent; run them concurrently instead
    // of stacking serial round trips on this management-console path.
    let (nicknames_query, roles_query) = tokio::join!(
        async {
            sqlx::query(
                r#"
                SELECT p.id, p.nickname
                FROM profile p
                WHERE p.id = ANY($1)
                "#,
            )
            .bind(&user_ids)
            .fetch_all(&state.pool)
            .await
            .map_err(|e| {
                tracing::error!("Failed to fetch user nicknames: {e}");
                ApiError::internal("Failed to fetch user nicknames")
            })
        },
        async {
            // Batch-fetch bound roles for the whole page in one query: the
            // roles column shows every binding, so a per-user fetch would be
            // N+1. Same join as the repository's get_user_roles (infra
            // admin_repositories), with the realm filter applied directly on
            // user_roles.
            sqlx::query(
                r#"
                SELECT ur.user_id, r.id AS role_id, r.name, r.description,
                       ur.source, ur.source_id, ur.expires_at
                FROM user_roles ur
                INNER JOIN roles r ON r.id = ur.role_id
                WHERE ur.user_id = ANY($1) AND ur.realm_id = $2
                ORDER BY r.name
                "#,
            )
            .bind(&user_ids)
            .bind(&realm_id)
            .fetch_all(&state.pool)
            .await
            .map_err(|e| {
                tracing::error!("Failed to fetch user roles: {e}");
                ApiError::internal("Failed to list users")
            })
        },
    );
    let nicknames_query = nicknames_query?;

    // Build a hashmap of user_id -> nickname
    let nickname_map: std::collections::HashMap<uuid::Uuid, Option<String>> = nicknames_query
        .into_iter()
        .map(|row| (row.get("id"), row.get("nickname")))
        .collect();

    let roles_query = roles_query?;

    let mut roles_map: std::collections::HashMap<uuid::Uuid, Vec<UserRoleDetail>> =
        std::collections::HashMap::new();
    for row in roles_query {
        let user_id: uuid::Uuid = row.get("user_id");
        roles_map.entry(user_id).or_default().push(UserRoleDetail {
            id: row.get("role_id"),
            name: row.get("name"),
            description: row.get("description"),
            source: row.get("source"),
            source_id: row.get("source_id"),
            expires_at: row
                .get::<Option<chrono::DateTime<chrono::Utc>>, _>("expires_at")
                .map(|dt| dt.to_rfc3339()),
        });
    }

    // Map User entities to UserResponse
    let user_responses: Vec<UserResponse> = users
        .into_iter()
        .map(|user| {
            let nickname = nickname_map.get(&user.id).cloned().flatten();
            // remove() avoids cloning each user's vec out of the map.
            let roles = roles_map.remove(&user.id).unwrap_or_default();
            UserResponse {
                id: user.id,
                realm_id: user.realm_id,
                email: user.email,
                nickname,
                status: user.status,
                phone_masked: user.phone.as_deref().and_then(mask_phone),
                created_at: user.created_at.to_rfc3339(),
                roles,
            }
        })
        .collect();

    Ok(ApiResult::ok(PageResponse {
        items: user_responses,
        page: norm.page,
        page_size: norm.page_size,
        total: total_count,
    }))
}
