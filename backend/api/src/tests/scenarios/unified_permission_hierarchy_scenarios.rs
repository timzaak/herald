/// 统一权限层级验证（US-RA-009）：manage 含 view、view 不含 manage、非层级权限精确匹配、多权限层级；API 与 PermissionChecker 双通道。
#[cfg(test)]
mod tests {
    use crate::tests::helpers::*;
    use crate::tests::schema_test_context::SchemaTestContext;
    use herald_core::domain::authorization::PermissionService;
    use test_context::test_context;

    use SchemaTestContext as PermissionHierarchyTestContext;

    #[derive(Clone, Copy, Debug)]
    pub enum PermissionTestCase {
        ManageIncludesView,      // manage 包含 view
        ViewNotIncludesManage,   // view 不包含 manage
        CustomRequireExactMatch, // 自定义权限需要精确匹配
        MultiplePermissions,     // 多权限层级验证
    }

    #[allow(dead_code)]
    #[derive(Clone, Copy, Debug)]
    pub enum TestMethod {
        Api,    // 通过 HTTP API 测试
        Direct, // 直接调用 PermissionChecker
    }

    // Common Setup Helpers

    async fn assign_permission_to_role(
        ctx: &mut PermissionHierarchyTestContext,
        role_id: uuid::Uuid,
        resource: &str,
        action: &str,
    ) {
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
        .expect("Failed to assign permission to role");
    }

    async fn clear_permission_cache(ctx: &mut PermissionHierarchyTestContext, user_id: &str) {
        let _ = ctx
            ._app_state
            .permission_checker
            .invalidate_user_role_cache(&ctx._realm_id, user_id)
            .await;
    }

    async fn setup_test_environment(
        ctx: &mut PermissionHierarchyTestContext,
        user_email: &str,
        role_name: &str,
        role_desc: &str,
        permissions: Vec<(&str, &str)>, // (resource, action) tuples
    ) -> (String, String, uuid::Uuid) {
        let (admin_token, user_id_str) =
            create_admin_session_with_user(ctx, user_email, 1800).await;

        grant_realm_admin_role(ctx, &user_id_str).await;

        let role_id = create_role(ctx, &ctx._realm_id, &admin_token, role_name, role_desc).await;

        sqlx::query("DELETE FROM user_roles WHERE user_id = $1::uuid")
            .bind(&user_id_str)
            .execute(&ctx._app_state.pool)
            .await
            .expect("Failed to revoke realm-admin role");

        clear_permission_cache(ctx, &user_id_str).await;

        for (resource, action) in permissions {
            assign_permission_to_role(ctx, role_id, resource, action).await;
        }

        assign_role_to_user(
            ctx,
            &ctx._realm_id,
            &admin_token,
            uuid::Uuid::parse_str(&user_id_str).unwrap(),
            role_id,
        )
        .await;

        clear_permission_cache(ctx, &user_id_str).await;

        (admin_token, user_id_str, role_id)
    }

    async fn check_permission_via_api(
        ctx: &mut PermissionHierarchyTestContext,
        admin_token: &str,
        resource: &str,
        action: &str,
    ) -> bool {
        let result = check_permission(ctx, admin_token, resource, action).await;
        result["allowed"].as_bool().unwrap_or(false)
    }

    async fn check_permission_direct(
        ctx: &mut PermissionHierarchyTestContext,
        user_id: &str,
        resource: &str,
        action: &str,
    ) -> bool {
        let permission_checker = &ctx._app_state.permission_checker;

        let result: Result<bool, _> = permission_checker
            .check_permission(&ctx._realm_id, user_id, resource, action)
            .await;

        assert!(
            result.is_ok(),
            "Permission check should succeed: {:?}",
            result
        );
        result.unwrap()
    }

    async fn execute_permission_hierarchy_test(
        ctx: &mut PermissionHierarchyTestContext,
        test_case: PermissionTestCase,
        method: TestMethod,
    ) {
        match test_case {
            PermissionTestCase::ManageIncludesView => {
                let (admin_token, user_id_str, _) = setup_test_environment(
                    ctx,
                    "test-manage-user@test.com",
                    "test-manage-role",
                    "Role with users:manage permission",
                    vec![("users", "manage")],
                )
                .await;

                let allowed = match method {
                    TestMethod::Api => {
                        check_permission_via_api(ctx, &admin_token, "users", "view").await
                    }
                    TestMethod::Direct => {
                        check_permission_direct(ctx, &user_id_str, "users", "view").await
                    }
                };

                assert!(allowed, "users:manage should grant access to users:view");
                tracing::info!(
                    "✓ Manage permission correctly includes view permission (via {:?})",
                    method
                );
            }

            PermissionTestCase::ViewNotIncludesManage => {
                let (admin_token, user_id_str, _) = setup_test_environment(
                    ctx,
                    "test-view-user@test.com",
                    "test-view-role",
                    "Role with users:view permission",
                    vec![("users", "view")],
                )
                .await;

                let allowed = match method {
                    TestMethod::Api => {
                        check_permission_via_api(ctx, &admin_token, "users", "manage").await
                    }
                    TestMethod::Direct => {
                        check_permission_direct(ctx, &user_id_str, "users", "manage").await
                    }
                };

                assert!(
                    !allowed,
                    "users:view should NOT grant access to users:manage"
                );
                tracing::info!(
                    "✓ View permission correctly does not include manage permission (via {:?})",
                    method
                );
            }

            PermissionTestCase::CustomRequireExactMatch => {
                let (admin_token, user_id_str, _) = setup_test_environment(
                    ctx,
                    "test-create-user@test.com",
                    "test-create-role",
                    "Role with users:create permission",
                    vec![("users", "create")],
                )
                .await;

                let allowed = match method {
                    TestMethod::Api => {
                        check_permission_via_api(ctx, &admin_token, "users", "view").await
                    }
                    TestMethod::Direct => {
                        check_permission_direct(ctx, &user_id_str, "users", "view").await
                    }
                };

                assert!(
                    !allowed,
                    "users:create should NOT grant access to users:view (non-hierarchy actions require exact match)"
                );
                tracing::info!(
                    "OK Non-hierarchy permission correctly requires exact match (via {:?})",
                    method
                );
            }

            PermissionTestCase::MultiplePermissions => {
                let (admin_token, user_id_str, _) = setup_test_environment(
                    ctx,
                    "test-multi-user@test.com",
                    "test-multi-role",
                    "Role with multiple permissions",
                    vec![("users", "manage"), ("realm", "view")],
                )
                .await;

                let allowed_1 = match method {
                    TestMethod::Api => {
                        check_permission_via_api(ctx, &admin_token, "users", "view").await
                    }
                    TestMethod::Direct => {
                        check_permission_direct(ctx, &user_id_str, "users", "view").await
                    }
                };
                assert!(allowed_1, "users:manage should grant access to users:view");

                let allowed_2 = match method {
                    TestMethod::Api => {
                        check_permission_via_api(ctx, &admin_token, "realm", "view").await
                    }
                    TestMethod::Direct => {
                        check_permission_direct(ctx, &user_id_str, "realm", "view").await
                    }
                };
                assert!(allowed_2, "realm:view should grant access to realm:view");

                tracing::info!(
                    "✓ Multiple permissions with hierarchy work correctly (via {:?})",
                    method
                );
            }
        }
    }

    #[test_context(PermissionHierarchyTestContext)]
    #[tokio::test]
    async fn test_scenario_manage_permission_includes_view_api(
        ctx: &mut PermissionHierarchyTestContext,
    ) {
        execute_permission_hierarchy_test(
            ctx,
            PermissionTestCase::ManageIncludesView,
            TestMethod::Api,
        )
        .await;
    }

    #[test_context(PermissionHierarchyTestContext)]
    #[tokio::test]
    async fn test_scenario_view_permission_does_not_include_manage_api(
        ctx: &mut PermissionHierarchyTestContext,
    ) {
        execute_permission_hierarchy_test(
            ctx,
            PermissionTestCase::ViewNotIncludesManage,
            TestMethod::Api,
        )
        .await;
    }

    #[test_context(PermissionHierarchyTestContext)]
    #[tokio::test]
    async fn test_scenario_custom_permissions_require_exact_match_api(
        ctx: &mut PermissionHierarchyTestContext,
    ) {
        execute_permission_hierarchy_test(
            ctx,
            PermissionTestCase::CustomRequireExactMatch,
            TestMethod::Api,
        )
        .await;
    }

    #[test_context(PermissionHierarchyTestContext)]
    #[tokio::test]
    async fn test_scenario_multiple_permissions_with_hierarchy_api(
        ctx: &mut PermissionHierarchyTestContext,
    ) {
        execute_permission_hierarchy_test(
            ctx,
            PermissionTestCase::MultiplePermissions,
            TestMethod::Api,
        )
        .await;
    }
}
