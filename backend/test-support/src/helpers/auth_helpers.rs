//
// ## 权限授予方式（基于 RBAC 角色）
//
// - `grant_realm_admin_role` - 授予 Realm Admin 角色（获得所有标准权限）
//
// ## ⚠️ 重要：Realm 严格隔离
//
// - **没有跨 Realm 访问**：所有用户只能访问自己所属的 Realm
// - **admin realm 是普通 realm**：只有 `realm.manage` 权限可以创建新 Realm
// - **权限验证在 Service 层**：不在 HTTP middleware
//
// ## 参考
// - 权限标准文档: `docs/permission-standard.md`
// - RBAC 产品文档: `docs/permission.md`
// - RBAC 初始化: `core/src/domain/rbac_init/services.rs`

#![allow(dead_code)]

use crate::schema_test_context::SchemaTestContext as TestContext;
use herald_core::domain::authentication::BrowserTokenService;
use herald_core::domain::authorization::permission_service::PermissionService;
use herald_core::domain::authorization::principal_types;
use herald_core::domain::client::ports::ClientService;
use herald_core::domain::user::UserRepository;

///
/// 创建管理员会话并在数据库中创建对应的测试用户
///
/// # Arguments
/// * `ctx` - 测试上下文
/// * `email` - 用户邮箱（用作标识）
/// * `ttl_seconds` - 会话过期时间（秒）
///
/// # 返回
/// 返回 (token, user_id) 元组，其中 user_id 是有效的 UUID
///
/// # 注意
/// 此函数会在数据库中创建一个测试用户，适用于需要用户身份验证的路由。
pub async fn create_admin_session_with_user(
    ctx: &TestContext,
    email: &str,
    ttl_seconds: usize,
) -> (String, String) {
    use uuid::Uuid;

    let existing_user: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM account WHERE email = $1 AND realm_id = $2")
            .bind(email)
            .bind(&ctx._realm_id)
            .fetch_optional(&ctx.app_state.pool)
            .await
            .unwrap();

    let user_uuid = if let Some(uuid) = existing_user {
        uuid
    } else {
        let new_user_uuid = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO account (id, realm_id, email, password, status) VALUES ($1, $2, $3, $4, 1)"
        )
        .bind(new_user_uuid)
        .bind(&ctx._realm_id)
        .bind(email)
        .bind("$2a$12$dummy_password_hash") // 假密码哈希
        .execute(&ctx.app_state.pool)
        .await
        .unwrap();
        new_user_uuid
    };

    let user_id_str = user_uuid.to_string();
    let _ = ttl_seconds;
    let user = ctx
        .app_state
        .user_repository
        .get_user_by_id(user_uuid)
        .await
        .unwrap();
    let client_app = ctx
        .app_state
        .service
        .client_service()
        .get_client_app_by_client_id(&ctx._realm_id, &ctx._client_id)
        .await
        .unwrap();
    let token = ctx
        .app_state
        .browser_token_service
        .create_first_party_token_family(&user, &client_app, None, None)
        .await
        .unwrap()
        .access_token;

    (token, user_id_str)
}

///
/// 创建管理员会话（简化版）
///
/// **返回**: token (String)
///
pub async fn create_admin_session(ctx: &TestContext, email: &str, ttl_seconds: usize) -> String {
    let (token, _user_id) = create_admin_session_with_user(ctx, email, ttl_seconds).await;
    token
}

/// Adds the user to the realm-admin role, creating the role (with the standard permission set;
/// realm.manage only in the admin realm) and its policies when absent.
pub async fn grant_realm_admin_role(ctx: &TestContext, user_id: &str) {
    let realm_admin_role_id: String = match sqlx::query_scalar(
        "SELECT id::text FROM roles WHERE realm_id = $1 AND name = 'realm-admin'",
    )
    .bind(&ctx._realm_id)
    .fetch_optional(&ctx.app_state.pool)
    .await
    .unwrap()
    {
        Some(id) => {
            tracing::debug!(realm_id = %ctx._realm_id, "realm-admin role exists: {}", id);
            id
        }
        None => {
            tracing::debug!(realm_id = %ctx._realm_id, "realm-admin role not found, creating it");
            let role_uuid = uuid::Uuid::now_v7();
            sqlx::query(
                "INSERT INTO roles (id, name, description, realm_id, client_id, is_builtin)
                 VALUES ($1, 'realm-admin', 'Realm Administrator with full access to this realm', $2, $3, false)"
            )
            .bind(role_uuid)
            .bind(&ctx._realm_id)
            .bind(&ctx._client_id)
            .execute(&ctx.app_state.pool)
            .await
            .expect("Failed to create realm-admin role");
            let role_id = role_uuid.to_string();

            let mut permissions = vec![
                ("realm", "view"),
                ("dashboard", "view"),
                ("audit", "view"),
                ("users", "view"),
                ("users", "manage"),
                ("clients", "view"),
                ("clients", "manage"),
                ("roles", "view"),
                ("roles", "manage"),
                ("permissions", "view"),
                ("permissions", "manage"),
                ("policies", "view"),
                ("policies", "manage"),
                ("settings", "view"),
                ("settings", "manage"),
                ("api_keys", "view"),
                ("api_keys", "manage"),
                ("billing", "view"),
                ("billing", "manage"),
                ("points", "view"),
                ("points", "manage"),
            ];

            // Only the admin realm may manage realms.
            if ctx._realm_id == "admin" {
                permissions.push(("realm", "manage"));
            }

            for (resource, action) in &permissions {
                let policy_id = uuid::Uuid::now_v7();
                let role_uuid =
                    uuid::Uuid::parse_str(&role_id).expect("Failed to parse role_id as UUID");
                sqlx::query(
                    "INSERT INTO role_policies (id, role_id, realm_id, resource, action)
                     VALUES ($1, $2, $3, $4, $5)",
                )
                .bind(policy_id)
                .bind(role_uuid)
                .bind(&ctx._realm_id)
                .bind(resource)
                .bind(action)
                .execute(&ctx.app_state.pool)
                .await
                .expect("Failed to add policy for realm-admin role");
            }

            let permission_count = if ctx._realm_id == "admin" { 23 } else { 22 };
            tracing::debug!(
                realm_id = %ctx._realm_id,
                role_id = %role_id,
                "Created realm-admin role with {} standard permissions{}",
                permission_count,
                if ctx._realm_id == "admin" { " (including realm.manage)" } else { "" }
            );

            role_id
        }
    };

    let user_role_id = uuid::Uuid::now_v7();
    let user_uuid = uuid::Uuid::parse_str(user_id).expect("Failed to parse user_id as UUID");
    let role_uuid =
        uuid::Uuid::parse_str(&realm_admin_role_id).expect("Failed to parse role_id as UUID");
    sqlx::query(
        "INSERT INTO user_roles (id, user_id, role_id, realm_id, client_id, principal_type, principal_id)
         VALUES ($1, $2, $3, $4, $5, $6, $2::text)
         ON CONFLICT DO NOTHING",
    )
    .bind(user_role_id)
    .bind(user_uuid)
    .bind(role_uuid)
    .bind(&ctx._realm_id)
    .bind(&ctx._client_id)
    .bind(principal_types::USER)
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to add user to realm-admin role");

    let _ = ctx
        .app_state
        .permission_checker
        .invalidate_user_role_cache(&ctx._realm_id, user_id)
        .await;

    tracing::debug!(
        user_id = %user_id,
        realm_id = %ctx._realm_id,
        role_id = %realm_admin_role_id,
        "Granted realm-admin role to user"
    );
}
