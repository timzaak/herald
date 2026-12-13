/// 场景测试：委派管理员（次管理员）提权路径封堵
///
/// 测试目标：持有受限权限（roles.manage / policies.manage）的次管理员
/// 不能通过任何 RBAC 管理端点获得自己未持有的权限：
/// - POST /api/permission/roles/{roleId}/policies（add_policy_to_role）
///   只能附加自己持有的权限
/// - PUT /api/roles/define/{roleId}/permissions
///   （assign_permission_to_role）只能附加自己持有的权限
/// - POST /api/permission/users/{userId}/roles（assign_roles_to_user）
///   不能授予自己未持有其全部权限的 builtin 角色
///
/// 自定义权限例外（permissions.md §4.1 规则 5）：被授予权限的 resource
/// 不属于内置平台资源清单时，持 `permissions.manage` 的调用者豁免自持
/// （自定义权限首次授予前无人可能自持，严格自持使其永远无法授予）；
/// 内置平台资源在任何路径上均不豁免。四条授予路径的正反行为分别由
/// 下方场景钉死，防止豁免边界（`is_builtin_platform_resource` 白名单）
/// 漂移时测试照常通过。
///
/// 正向对照：realm-admin（持有全部权限）的相同操作必须成功。
#[cfg(test)]
mod tests {
    use crate::tests::helpers::*;
    use crate::tests::schema_test_context::SchemaTestContext;
    use axum::{
        body::Body,
        http::{Request, StatusCode, header},
    };
    use herald_core::domain::authorization::permission_service::PermissionService;
    use serde_json::json;
    use test_context::test_context;
    use tower::ServiceExt;

    use SchemaTestContext as DelegatedAdminTestContext;

    /// 创建一个只持有 `grants` 中列出的权限的次管理员会话。
    ///
    /// 实现：借 realm-admin 之力创建一个自定义角色并按 grants 写入
    /// role_policies，然后撤销 realm-admin、把自定义角色赋予该用户。
    async fn create_sub_admin_session(
        ctx: &mut DelegatedAdminTestContext,
        email: &str,
        grants: &[(&str, &str)],
    ) -> (String, String) {
        let (token, user_id) = create_admin_session_with_user(ctx, email, 1800).await;
        grant_realm_admin_role(ctx, &user_id).await;

        let role_id = create_role(
            ctx,
            &ctx._realm_id,
            &token,
            &format!("sub-admin-{}", email),
            "Delegated sub-admin with limited grants",
        )
        .await;

        for (resource, action) in grants {
            sqlx::query(
                "INSERT INTO role_policies (id, realm_id, role_id, resource, action, created_at)
                 VALUES ($1, $2, $3, $4, $5, NOW())",
            )
            .bind(uuid::Uuid::now_v7())
            .bind(&ctx._realm_id)
            .bind(role_id)
            .bind(resource)
            .bind(action)
            .execute(&ctx._app_state.pool)
            .await
            .expect("Failed to insert sub-admin policy");
        }

        // 撤销 realm-admin，只保留受限自定义角色
        sqlx::query("DELETE FROM user_roles WHERE user_id = $1::uuid AND role_id <> $2")
            .bind(&user_id)
            .bind(role_id)
            .execute(&ctx._app_state.pool)
            .await
            .expect("Failed to revoke realm-admin role");

        assign_role_to_user(
            ctx,
            &ctx._realm_id,
            &token,
            user_id.parse().unwrap(),
            role_id,
        )
        .await;

        let _ = ctx
            ._app_state
            .permission_checker
            .invalidate_user_role_cache(&ctx._realm_id, &user_id)
            .await;

        (token, user_id)
    }

    /// **Given**: 次管理员只持有 policies.manage（不持有 users.manage）
    /// **When**: 向一个自定义角色附加 ("users","manage") 策略
    /// **Then**: HTTP 403 Forbidden，且 role_policies 无新行
    /// **And**: realm-admin 执行相同操作返回 201（守卫不阻断合法操作）
    #[test_context(DelegatedAdminTestContext)]
    #[tokio::test]
    async fn test_scenario_add_policy_to_role_requires_holding_the_permission(
        ctx: &mut DelegatedAdminTestContext,
    ) {
        let (sub_token, _) =
            create_sub_admin_session(ctx, "sub-policy@test.com", &[("policies", "manage")]).await;
        let (admin_token, admin_user_id) =
            create_admin_session_with_user(ctx, "esc-admin-1@test.com", 1800).await;
        grant_realm_admin_role(ctx, &admin_user_id).await;

        let app = ctx.create_unified_test_router();

        // 受害角色：由主管理员创建的普通自定义角色
        let victim_role = create_role(
            ctx,
            &ctx._realm_id,
            &admin_token,
            "escalation-victim-policy",
            "Role the sub-admin tries to widen",
        )
        .await;

        let req = Request::builder()
            .method("POST")
            .uri(format!("/api/permission/roles/{}/policies", victim_role))
            .header("content-type", "application/json")
            .header(header::AUTHORIZATION, format!("Bearer {}", sub_token))
            .body(Body::from(
                json!({"resource": "users", "action": "manage"}).to_string(),
            ))
            .unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::FORBIDDEN,
            "a policies.manage holder must not attach a permission they do not hold"
        );

        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM role_policies WHERE role_id = $1 AND resource = 'users' AND action = 'manage'",
        )
        .bind(victim_role)
        .fetch_one(&ctx._app_state.pool)
        .await
        .unwrap();
        assert_eq!(count, 0, "no policy row may be written for a denied grant");

        // 正向对照：realm-admin（持有 users.manage）附加成功
        let req = Request::builder()
            .method("POST")
            .uri(format!("/api/permission/roles/{}/policies", victim_role))
            .header("content-type", "application/json")
            .header(header::AUTHORIZATION, format!("Bearer {}", admin_token))
            .body(Body::from(
                json!({"resource": "users", "action": "manage"}).to_string(),
            ))
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::CREATED,
            "a caller holding the permission must still be able to attach it"
        );
    }

    /// **Given**: 次管理员只持有 roles.manage（不持有 users.manage）
    /// **When**: 通过角色定义端点把 users.manage 权限定义挂到自定义角色
    /// **Then**: HTTP 403 Forbidden
    /// **And**: realm-admin 执行相同操作成功（守卫不阻断合法操作）
    #[test_context(DelegatedAdminTestContext)]
    #[tokio::test]
    async fn test_scenario_assign_permission_to_role_requires_holding_the_permission(
        ctx: &mut DelegatedAdminTestContext,
    ) {
        let (sub_token, _) =
            create_sub_admin_session(ctx, "sub-roles@test.com", &[("roles", "manage")]).await;
        let (admin_token, admin_user_id) =
            create_admin_session_with_user(ctx, "esc-admin-2@test.com", 1800).await;
        grant_realm_admin_role(ctx, &admin_user_id).await;

        let app = ctx.create_unified_test_router();

        let victim_role = create_role(
            ctx,
            &ctx._realm_id,
            &admin_token,
            "escalation-victim-perm",
            "Role the sub-admin tries to widen",
        )
        .await;

        // 本 realm 的 users.manage 权限定义行
        let users_manage_perm: uuid::Uuid = sqlx::query_scalar(
            "SELECT id FROM permissions WHERE realm_id = $1 AND resource = 'users' AND action = 'manage'",
        )
        .bind(&ctx._realm_id)
        .fetch_one(&ctx._app_state.pool)
        .await
        .expect("realm should seed a users.manage permission definition");

        let req = Request::builder()
            .method("POST")
            .uri(format!("/api/roles/define/{}/permissions", victim_role))
            .header("content-type", "application/json")
            .header(header::AUTHORIZATION, format!("Bearer {}", sub_token))
            .body(Body::from(
                json!({"permissionId": users_manage_perm}).to_string(),
            ))
            .unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::FORBIDDEN,
            "a roles.manage holder must not attach a permission they do not hold"
        );

        let count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM role_permissions WHERE role_id = $1")
                .bind(victim_role)
                .fetch_one(&ctx._app_state.pool)
                .await
                .unwrap();
        assert_eq!(
            count, 0,
            "no role_permissions row may be written for a denied grant"
        );

        // 正向对照：realm-admin 挂载成功
        let req = Request::builder()
            .method("POST")
            .uri(format!("/api/roles/define/{}/permissions", victim_role))
            .header("content-type", "application/json")
            .header(header::AUTHORIZATION, format!("Bearer {}", admin_token))
            .body(Body::from(
                json!({"permissionId": users_manage_perm}).to_string(),
            ))
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::OK,
            "a caller holding the permission must still be able to attach it"
        );
    }

    /// **Given**: 次管理员只持有 roles.manage（不持有 realm-admin 角色的任何权限）
    /// **When**: 通过 POST /api/permission/users/{userId}/roles
    /// 把 builtin realm-admin 角色分配给自己
    /// **Then**: HTTP 403 Forbidden，且 user_roles 无新行
    /// **And**: realm-admin 执行相同分配返回 201（守卫不阻断合法操作）
    #[test_context(DelegatedAdminTestContext)]
    #[tokio::test]
    async fn test_scenario_assign_roles_to_user_blocks_builtin_self_escalation(
        ctx: &mut DelegatedAdminTestContext,
    ) {
        let (sub_token, sub_user_id) =
            create_sub_admin_session(ctx, "sub-wrap@test.com", &[("roles", "manage")]).await;
        let (admin_token, admin_user_id) =
            create_admin_session_with_user(ctx, "esc-admin-3@test.com", 1800).await;
        grant_realm_admin_role(ctx, &admin_user_id).await;

        let app = ctx.create_unified_test_router();

        let realm_admin_role: uuid::Uuid = sqlx::query_scalar(
            "SELECT id FROM roles WHERE realm_id = $1 AND name = 'realm-admin' AND is_builtin = true",
        )
        .bind(&ctx._realm_id)
        .fetch_optional(&ctx._app_state.pool)
        .await
        .expect("Failed to query realm-admin role")
        .expect("realm should have a builtin realm-admin role");

        let req = Request::builder()
            .method("POST")
            .uri(format!("/api/permission/users/{}/roles", sub_user_id))
            .header("content-type", "application/json")
            .header(header::AUTHORIZATION, format!("Bearer {}", sub_token))
            .body(Body::from(
                json!({"roleIds": [realm_admin_role]}).to_string(),
            ))
            .unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::FORBIDDEN,
            "a roles.manage holder must not self-assign the builtin realm-admin role"
        );

        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM user_roles WHERE user_id = $1 AND role_id = $2",
        )
        .bind(sub_user_id.parse::<uuid::Uuid>().unwrap())
        .bind(realm_admin_role)
        .fetch_one(&ctx._app_state.pool)
        .await
        .unwrap();
        assert_eq!(
            count, 0,
            "no user_roles row may be written for a denied grant"
        );

        // 正向对照：realm-admin（持有全部权限）分配同一 builtin 角色成功
        let req = Request::builder()
            .method("POST")
            .uri(format!("/api/permission/users/{}/roles", sub_user_id))
            .header("content-type", "application/json")
            .header(header::AUTHORIZATION, format!("Bearer {}", admin_token))
            .body(Body::from(
                json!({"roleIds": [realm_admin_role]}).to_string(),
            ))
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::CREATED,
            "a caller holding every permission of the role must still be able to assign it"
        );
    }

    /// 在本 realm 插入一个自定义权限定义（resource 不在内置平台资源
    /// 清单内，is_builtin=false），返回权限定义 id。
    async fn create_custom_permission(
        ctx: &DelegatedAdminTestContext,
        resource: &str,
        action: &str,
    ) -> uuid::Uuid {
        sqlx::query_scalar::<_, uuid::Uuid>(
            "INSERT INTO permissions (name, resource, action, description, realm_id, is_builtin)
             VALUES ($1, $2, $3, $4, $5, false)
             RETURNING id",
        )
        .bind(format!("{resource}.{action}"))
        .bind(resource)
        .bind(action)
        .bind(Option::<String>::None)
        .bind(&ctx._realm_id)
        .fetch_one(&ctx._app_state.pool)
        .await
        .expect("Failed to insert custom permission definition")
    }

    /// **Given**: 次管理员 A 持 roles.manage + permissions.manage，
    /// 次管理员 B 仅持 roles.manage；两者都不持有自定义权限 reports.view
    /// **When**: 通过 /api/roles/define/{roleId}/permissions 把 reports.view
    /// 挂到自定义角色
    /// **Then**: A 成功（自定义权限豁免自持，permissions.md §4.1 规则 5）；
    /// B 被拒 403（未持 permissions.manage 时仍须自持，而无人持有过 reports.view）
    #[test_context(DelegatedAdminTestContext)]
    #[tokio::test]
    async fn test_scenario_custom_permission_grant_exempt_with_permissions_manage(
        ctx: &mut DelegatedAdminTestContext,
    ) {
        let (sub_a_token, _) = create_sub_admin_session(
            ctx,
            "sub-custom-a@test.com",
            &[("roles", "manage"), ("permissions", "manage")],
        )
        .await;
        let (sub_b_token, _) =
            create_sub_admin_session(ctx, "sub-custom-b@test.com", &[("roles", "manage")]).await;
        let (admin_token, admin_user_id) =
            create_admin_session_with_user(ctx, "esc-admin-4@test.com", 1800).await;
        grant_realm_admin_role(ctx, &admin_user_id).await;

        let app = ctx.create_unified_test_router();

        let victim_role = create_role(
            ctx,
            &ctx._realm_id,
            &admin_token,
            "custom-perm-victim",
            "Role receiving a custom permission",
        )
        .await;
        let custom_perm = create_custom_permission(ctx, "reports", "view").await;

        // B（无 permissions.manage）：拒绝，且不写任何行
        let req = Request::builder()
            .method("POST")
            .uri(format!("/api/roles/define/{}/permissions", victim_role))
            .header("content-type", "application/json")
            .header(header::AUTHORIZATION, format!("Bearer {}", sub_b_token))
            .body(Body::from(json!({"permissionId": custom_perm}).to_string()))
            .unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::FORBIDDEN,
            "without permissions.manage the self-hold rule still applies to custom permissions"
        );

        // A（持 permissions.manage）：豁免自持，挂载成功
        let req = Request::builder()
            .method("POST")
            .uri(format!("/api/roles/define/{}/permissions", victim_role))
            .header("content-type", "application/json")
            .header(header::AUTHORIZATION, format!("Bearer {}", sub_a_token))
            .body(Body::from(json!({"permissionId": custom_perm}).to_string()))
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::OK,
            "a permissions.manage holder must be able to grant a custom permission"
        );

        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM role_policies WHERE role_id = $1 AND resource = 'reports' AND action = 'view'",
        )
        .bind(victim_role)
        .fetch_one(&ctx._app_state.pool)
        .await
        .unwrap();
        assert_eq!(
            count, 1,
            "the exempted custom grant must sync a role_policies row"
        );
    }

    /// **Given**: 次管理员持 policies.manage + permissions.manage（不持有 reports.view）
    /// **When**: 通过 POST /api/permission/roles/{roleId}/policies 附加自定义
    /// 策略 ("reports","view")
    /// **Then**: HTTP 201（自定义权限豁免与 /define 路径一致——同一"授予
    /// 自定义权限"语义不能因入口不同而结果不同）
    #[test_context(DelegatedAdminTestContext)]
    #[tokio::test]
    async fn test_scenario_add_policy_custom_permission_exempt_with_permissions_manage(
        ctx: &mut DelegatedAdminTestContext,
    ) {
        let (sub_token, _) = create_sub_admin_session(
            ctx,
            "sub-custom-policy@test.com",
            &[("policies", "manage"), ("permissions", "manage")],
        )
        .await;
        let (admin_token, admin_user_id) =
            create_admin_session_with_user(ctx, "esc-admin-5@test.com", 1800).await;
        grant_realm_admin_role(ctx, &admin_user_id).await;

        let app = ctx.create_unified_test_router();

        let victim_role = create_role(
            ctx,
            &ctx._realm_id,
            &admin_token,
            "custom-policy-victim",
            "Role the sub-admin attaches a custom policy to",
        )
        .await;

        let req = Request::builder()
            .method("POST")
            .uri(format!("/api/permission/roles/{}/policies", victim_role))
            .header("content-type", "application/json")
            .header(header::AUTHORIZATION, format!("Bearer {}", sub_token))
            .body(Body::from(
                json!({"resource": "reports", "action": "view"}).to_string(),
            ))
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::CREATED,
            "custom-policy attachment must honor the same permissions.manage exemption as /define"
        );

        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM role_policies WHERE role_id = $1 AND resource = 'reports' AND action = 'view'",
        )
        .bind(victim_role)
        .fetch_one(&ctx._app_state.pool)
        .await
        .unwrap();
        assert_eq!(count, 1, "the custom policy row must be written");
    }

    /// **Given**: 次管理员持 policies.manage + permissions.manage（不持有 users.manage）
    /// **When**: 通过 POST /api/permission/roles/{roleId}/policies 附加内置
    /// 平台资源策略 ("users","manage")
    /// **Then**: HTTP 403——permissions.manage 只解锁自定义权限，内置平台
    /// 资源永不豁免自持；若 `is_builtin_platform_resource` 白名单误纳/漏纳
    /// 资源，本场景必须失败
    #[test_context(DelegatedAdminTestContext)]
    #[tokio::test]
    async fn test_scenario_add_policy_builtin_resource_never_exempt_with_permissions_manage(
        ctx: &mut DelegatedAdminTestContext,
    ) {
        // NOTE: email 拼上 "sub-admin-" 前缀后是角色名，受 max=36 校验约束
        let (sub_token, _) = create_sub_admin_session(
            ctx,
            "sub-builtin@test.com",
            &[("policies", "manage"), ("permissions", "manage")],
        )
        .await;
        let (admin_token, admin_user_id) =
            create_admin_session_with_user(ctx, "esc-admin-6@test.com", 1800).await;
        grant_realm_admin_role(ctx, &admin_user_id).await;

        let app = ctx.create_unified_test_router();

        let victim_role = create_role(
            ctx,
            &ctx._realm_id,
            &admin_token,
            "builtin-policy-victim",
            "Role the sub-admin tries to widen with a builtin policy",
        )
        .await;

        let req = Request::builder()
            .method("POST")
            .uri(format!("/api/permission/roles/{}/policies", victim_role))
            .header("content-type", "application/json")
            .header(header::AUTHORIZATION, format!("Bearer {}", sub_token))
            .body(Body::from(
                json!({"resource": "users", "action": "manage"}).to_string(),
            ))
            .unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::FORBIDDEN,
            "permissions.manage must never unlock grants of builtin platform permissions"
        );

        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM role_policies WHERE role_id = $1 AND resource = 'users' AND action = 'manage'",
        )
        .bind(victim_role)
        .fetch_one(&ctx._app_state.pool)
        .await
        .unwrap();
        assert_eq!(count, 0, "no policy row may be written for a denied grant");
    }

    /// **Given**: 次管理员 A 持 policies.manage + permissions.manage，
    /// 次管理员 B 仅持 policies.manage；两者都不持有 reports.view
    /// **When**: 通过 POST /api/users/{userId}/permissions 直接给用户授予
    /// ("reports","view")
    /// **Then**: A 成功（豁免与角色挂载路径一致）；B 被拒 403
    #[test_context(DelegatedAdminTestContext)]
    #[tokio::test]
    async fn test_scenario_direct_user_permission_custom_exempt_with_permissions_manage(
        ctx: &mut DelegatedAdminTestContext,
    ) {
        let (sub_a_token, _) = create_sub_admin_session(
            ctx,
            "sub-direct-a@test.com",
            &[("policies", "manage"), ("permissions", "manage")],
        )
        .await;
        let (sub_b_token, _) =
            create_sub_admin_session(ctx, "sub-direct-b@test.com", &[("policies", "manage")]).await;

        let app = ctx.create_unified_test_router();

        let target_user = create_simple_test_user(ctx, "direct-grant-target@test.com").await;

        // B（无 permissions.manage）：拒绝
        let req = Request::builder()
            .method("POST")
            .uri(format!("/api/users/{}/permissions", target_user))
            .header("content-type", "application/json")
            .header(header::AUTHORIZATION, format!("Bearer {}", sub_b_token))
            .body(Body::from(
                json!({"resource": "reports", "action": "view"}).to_string(),
            ))
            .unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::FORBIDDEN,
            "without permissions.manage the self-hold rule still applies to custom permissions"
        );

        // A（持 permissions.manage）：直接授予成功
        let req = Request::builder()
            .method("POST")
            .uri(format!("/api/users/{}/permissions", target_user))
            .header("content-type", "application/json")
            .header(header::AUTHORIZATION, format!("Bearer {}", sub_a_token))
            .body(Body::from(
                json!({"resource": "reports", "action": "view"}).to_string(),
            ))
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::OK,
            "a permissions.manage holder must be able to directly grant a custom permission"
        );

        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM role_policies WHERE role_id = $1 AND resource = 'reports' AND action = 'view'",
        )
        .bind(target_user)
        .fetch_one(&ctx._app_state.pool)
        .await
        .unwrap();
        assert_eq!(
            count, 1,
            "direct grants are stored as role_policies rows keyed by user id"
        );
    }

    /// **Given**: 自定义角色的策略含 ("reports","view")（内置平台资源之外）；
    /// 次管理员 A 持 roles.manage + permissions.manage，B 仅持 roles.manage
    /// **When**: 通过 POST /api/permission/users/{userId}/roles 把该角色分配给用户
    /// **Then**: A 成功（角色分配路径的自定义权限豁免，domain
    /// require_role_grant_hierarchy_for_roles）；B 被拒 403
    #[test_context(DelegatedAdminTestContext)]
    #[tokio::test]
    async fn test_scenario_assign_role_with_custom_permission_exempt_with_permissions_manage(
        ctx: &mut DelegatedAdminTestContext,
    ) {
        let (sub_a_token, _) = create_sub_admin_session(
            ctx,
            "sub-role-custom-a@test.com",
            &[("roles", "manage"), ("permissions", "manage")],
        )
        .await;
        let (sub_b_token, _) =
            create_sub_admin_session(ctx, "sub-role-custom-b@test.com", &[("roles", "manage")])
                .await;
        let (admin_token, admin_user_id) =
            create_admin_session_with_user(ctx, "esc-admin-8@test.com", 1800).await;
        grant_realm_admin_role(ctx, &admin_user_id).await;

        let app = ctx.create_unified_test_router();

        // 角色含一个自定义权限策略（由主管理员经 DB 准备，等价于经豁免路径挂载后的状态）
        let custom_role = create_role(
            ctx,
            &ctx._realm_id,
            &admin_token,
            "role-with-custom-perm",
            "Role whose only policy is a custom permission",
        )
        .await;
        sqlx::query(
            "INSERT INTO role_policies (id, realm_id, role_id, resource, action)
             VALUES ($1, $2, $3, 'reports', 'view')",
        )
        .bind(uuid::Uuid::now_v7())
        .bind(&ctx._realm_id)
        .bind(custom_role)
        .execute(&ctx._app_state.pool)
        .await
        .expect("Failed to seed custom policy on role");

        let target_user = create_simple_test_user(ctx, "custom-role-target@test.com").await;

        // B（无 permissions.manage）：拒绝
        let req = Request::builder()
            .method("POST")
            .uri(format!("/api/permission/users/{}/roles", target_user))
            .header("content-type", "application/json")
            .header(header::AUTHORIZATION, format!("Bearer {}", sub_b_token))
            .body(Body::from(json!({"roleIds": [custom_role]}).to_string()))
            .unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::FORBIDDEN,
            "without permissions.manage a role granting an unheld custom permission is rejected"
        );

        // A（持 permissions.manage）：豁免自持，分配成功
        let req = Request::builder()
            .method("POST")
            .uri(format!("/api/permission/users/{}/roles", target_user))
            .header("content-type", "application/json")
            .header(header::AUTHORIZATION, format!("Bearer {}", sub_a_token))
            .body(Body::from(json!({"roleIds": [custom_role]}).to_string()))
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::CREATED,
            "a permissions.manage holder must be able to assign a role granting custom permissions"
        );
    }
}
