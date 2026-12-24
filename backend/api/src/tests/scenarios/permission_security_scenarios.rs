/// 权限安全性验证（US-RA-002, US-RA-010）：删除权限/角色定义需 manage 权限；内置权限/角色不可删除。
#[cfg(test)]
mod tests {
    use crate::application::http::admin::permission_definitions::types::PermissionCreateRequest;
    use crate::tests::helpers::*;
    use crate::tests::schema_test_context::SchemaTestContext;
    use axum::{
        body::Body,
        http::{Request, StatusCode, header},
    };
    use herald_core::domain::authorization::PermissionService;
    use serde_json::json;
    use test_context::test_context;
    use tower::ServiceExt;

    use SchemaTestContext as PermissionSecurityTestContext;

    #[test_context(PermissionSecurityTestContext)]
    #[tokio::test]
    async fn test_scenario_delete_permission_requires_manage_permission(
        ctx: &mut PermissionSecurityTestContext,
    ) {
        let (admin_token, user_id_str) =
            create_admin_session_with_user(ctx, "test-view-perm@test.com", 1800).await;
        let _user_id = uuid::Uuid::parse_str(&user_id_str).expect("Invalid user_id UUID");

        grant_realm_admin_role(ctx, &user_id_str).await;

        let role_name = "test-perm-view-role";
        let role_id = create_role(
            ctx,
            &ctx._realm_id,
            &admin_token,
            role_name,
            "Role with permissions:view only",
        )
        .await;

        sqlx::query("DELETE FROM user_roles WHERE user_id = $1::uuid")
            .bind(&user_id_str)
            .execute(&ctx._app_state.pool)
            .await
            .expect("Failed to revoke realm-admin role");

        let _ = ctx
            ._app_state
            .permission_checker
            .invalidate_user_role_cache(&ctx._realm_id, &user_id_str)
            .await;

        sqlx::query(
            "INSERT INTO role_policies (id, realm_id, role_id, resource, action, created_at)
             VALUES ($1, $2, $3, $4, $5, NOW())",
        )
        .bind(uuid::Uuid::now_v7())
        .bind(&ctx._realm_id)
        .bind(role_id)
        .bind("permissions")
        .bind("view")
        .execute(&ctx._app_state.pool)
        .await
        .expect("Failed to assign permission to role");

        assign_role_to_user(
            ctx,
            &ctx._realm_id,
            &admin_token,
            uuid::Uuid::parse_str(&user_id_str).unwrap(),
            role_id,
        )
        .await;

        let _ = ctx
            ._app_state
            .permission_checker
            .invalidate_user_role_cache(&ctx._realm_id, &user_id_str)
            .await;

        let app = ctx.create_unified_test_router();
        let create_req = Request::builder()
            .method("POST")
            .uri("/api/permission/define".to_string())
            .header("content-type", "application/json")
            .header(header::AUTHORIZATION, format!("Bearer {}", admin_token))
            .body(Body::from(
                json!(PermissionCreateRequest {
                    name: "test.delete".to_string(),
                    description: Some("Test permission to delete".to_string()),
                })
                .to_string(),
            ))
            .unwrap();

        let _ = sqlx::query(
            "INSERT INTO role_policies (id, realm_id, role_id, resource, action, created_at)
             VALUES ($1, $2, $3, $4, $5, NOW())",
        )
        .bind(uuid::Uuid::now_v7())
        .bind(&ctx._realm_id)
        .bind(role_id)
        .bind("permissions")
        .bind("manage")
        .execute(&ctx._app_state.pool)
        .await;

        let create_response = app.clone().oneshot(create_req).await.unwrap();
        assert_eq!(create_response.status(), StatusCode::CREATED);

        let created_permission: serde_json::Value =
            crate::tests::response_json(create_response).await;
        let permission_id = created_permission["id"].as_str().unwrap();

        sqlx::query("DELETE FROM role_policies WHERE role_id = $1 AND resource = 'permissions' AND action = 'manage'")
            .bind(role_id)
            .execute(&ctx._app_state.pool)
            .await
            .expect("Failed to revoke permission");

        let _ = ctx
            ._app_state
            .permission_checker
            .invalidate_role_policy_cache(&ctx._realm_id, &role_id.to_string())
            .await;

        let _ = ctx
            ._app_state
            .permission_checker
            .invalidate_user_role_cache(&ctx._realm_id, &user_id_str)
            .await;

        let app = ctx.create_unified_test_router();
        let delete_response = Request::builder()
            .method("DELETE")
            .uri(format!("/api/permission/define/{}", permission_id))
            .header("authorization", format!("Bearer {}", admin_token))
            .body(Body::empty())
            .unwrap();

        let delete_response = app.oneshot(delete_response).await.unwrap();

        assert_eq!(
            delete_response.status(),
            StatusCode::FORBIDDEN,
            "Delete should be forbidden without permissions.manage"
        );

        let error_body: serde_json::Value = crate::tests::response_json(delete_response).await;
        let error_message = error_body["message"].as_str().unwrap();

        assert!(
            error_message.contains("permissions") && error_message.contains("manage"),
            "Error message should mention missing permissions.manage permission, got: {}",
            error_message
        );

        tracing::info!("✓ Delete permission correctly requires permissions.manage");
    }

    #[test_context(PermissionSecurityTestContext)]
    #[tokio::test]
    async fn test_scenario_delete_role_requires_manage_permission(
        ctx: &mut PermissionSecurityTestContext,
    ) {
        let (admin_token, user_id_str) =
            create_admin_session_with_user(ctx, "test-view-role@test.com", 1800).await;
        let _user_id = uuid::Uuid::parse_str(&user_id_str).expect("Invalid user_id UUID");

        grant_realm_admin_role(ctx, &user_id_str).await;

        let role_name = "test-role-view-role";
        let role_id = create_role(
            ctx,
            &ctx._realm_id,
            &admin_token,
            role_name,
            "Role with roles:view only",
        )
        .await;

        sqlx::query("DELETE FROM user_roles WHERE user_id = $1::uuid")
            .bind(&user_id_str)
            .execute(&ctx._app_state.pool)
            .await
            .expect("Failed to revoke realm-admin role");

        let _ = ctx
            ._app_state
            .permission_checker
            .invalidate_user_role_cache(&ctx._realm_id, &user_id_str)
            .await;

        sqlx::query(
            "INSERT INTO role_policies (id, realm_id, role_id, resource, action, created_at)
             VALUES ($1, $2, $3, $4, $5, NOW())",
        )
        .bind(uuid::Uuid::now_v7())
        .bind(&ctx._realm_id)
        .bind(role_id)
        .bind("roles")
        .bind("view")
        .execute(&ctx._app_state.pool)
        .await
        .expect("Failed to assign permission to role");

        assign_role_to_user(
            ctx,
            &ctx._realm_id,
            &admin_token,
            uuid::Uuid::parse_str(&user_id_str).unwrap(),
            role_id,
        )
        .await;

        let _ = ctx
            ._app_state
            .permission_checker
            .invalidate_user_role_cache(&ctx._realm_id, &user_id_str)
            .await;

        let _app = ctx.create_unified_test_router();

        let _ = sqlx::query(
            "INSERT INTO role_policies (id, realm_id, role_id, resource, action, created_at)
             VALUES ($1, $2, $3, $4, $5, NOW())",
        )
        .bind(uuid::Uuid::now_v7())
        .bind(&ctx._realm_id)
        .bind(role_id)
        .bind("roles")
        .bind("manage")
        .execute(&ctx._app_state.pool)
        .await;

        let test_role_id = create_role(
            ctx,
            &ctx._realm_id,
            &admin_token,
            "test-role-to-delete",
            "Test role to delete",
        )
        .await;

        sqlx::query("DELETE FROM role_policies WHERE role_id = $1 AND resource = 'roles' AND action = 'manage'")
            .bind(role_id)
            .execute(&ctx._app_state.pool)
            .await
            .expect("Failed to revoke permission");

        let _ = ctx
            ._app_state
            .permission_checker
            .invalidate_role_policy_cache(&ctx._realm_id, &role_id.to_string())
            .await;

        let _ = ctx
            ._app_state
            .permission_checker
            .invalidate_user_role_cache(&ctx._realm_id, &user_id_str)
            .await;

        let app = ctx.create_unified_test_router();
        let delete_response = Request::builder()
            .method("DELETE")
            .uri(format!("/api/roles/define/{}", test_role_id))
            .header("authorization", format!("Bearer {}", admin_token))
            .body(Body::empty())
            .unwrap();

        let delete_response = app.oneshot(delete_response).await.unwrap();

        assert_eq!(
            delete_response.status(),
            StatusCode::FORBIDDEN,
            "Delete should be forbidden without roles.manage"
        );

        let error_body: serde_json::Value = crate::tests::response_json(delete_response).await;
        let error_message = error_body["message"].as_str().unwrap();

        assert!(
            error_message.contains("roles") && error_message.contains("manage"),
            "Error message should mention missing roles.manage permission, got: {}",
            error_message
        );

        tracing::info!("✓ Delete role correctly requires roles.manage");
    }

    /// 构造更新权限定义的 PUT 请求（in-use 重命名场景复用）。
    fn put_permission_request(
        token: &str,
        _realm_id: &str,
        permission_id: &str,
        name: &str,
        description: &str,
    ) -> Request<Body> {
        Request::builder()
            .method("PUT")
            .uri(format!("/api/permission/define/{permission_id}"))
            .header("content-type", "application/json")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::from(
                json!({ "name": name, "description": description }).to_string(),
            ))
            .unwrap()
    }

    /// 使用中的权限定义不可修改 resource/action：409（运行时授权读 role_policies 快照，放行会导致展示与授权漂移）；
    /// 仅 description 不受影响；解除引用后重命名恢复允许。
    #[test_context(PermissionSecurityTestContext)]
    #[tokio::test]
    async fn test_scenario_update_in_use_permission_resource_action_conflict(
        ctx: &mut PermissionSecurityTestContext,
    ) {
        let (admin_token, user_id_str) =
            create_admin_session_with_user(ctx, "test-update-perm@test.com", 1800).await;
        grant_realm_admin_role(ctx, &user_id_str).await;

        let role_id = create_role(
            ctx,
            &ctx._realm_id,
            &admin_token,
            "test-perm-update-role",
            "Role referencing an updatable permission",
        )
        .await;

        let app = ctx.create_unified_test_router();
        let create_req = Request::builder()
            .method("POST")
            .uri("/api/permission/define".to_string())
            .header("content-type", "application/json")
            .header(header::AUTHORIZATION, format!("Bearer {}", admin_token))
            .body(Body::from(
                json!(PermissionCreateRequest {
                    name: "test.update".to_string(),
                    description: Some("Test permission to update".to_string()),
                })
                .to_string(),
            ))
            .unwrap();
        let create_response = app.clone().oneshot(create_req).await.unwrap();
        assert_eq!(create_response.status(), StatusCode::CREATED);
        let created: serde_json::Value = crate::tests::response_json(create_response).await;
        let permission_id = created["id"].as_str().unwrap();

        sqlx::query(
            "INSERT INTO role_permissions (role_id, permission_id) VALUES ($1::uuid, $2::uuid)",
        )
        .bind(role_id)
        .bind(uuid::Uuid::parse_str(permission_id).unwrap())
        .execute(&ctx._app_state.pool)
        .await
        .expect("Failed to link permission to role");

        let rename_response = app
            .clone()
            .oneshot(put_permission_request(
                &admin_token,
                &ctx._realm_id,
                permission_id,
                "test.renamed",
                "Renamed while in use",
            ))
            .await
            .unwrap();

        assert_eq!(
            rename_response.status(),
            StatusCode::CONFLICT,
            "Renaming an in-use permission's resource/action must conflict"
        );

        let desc_response = app
            .clone()
            .oneshot(put_permission_request(
                &admin_token,
                &ctx._realm_id,
                permission_id,
                "test.update",
                "Description-only change while in use",
            ))
            .await
            .unwrap();
        assert_eq!(desc_response.status(), StatusCode::OK);

        sqlx::query("DELETE FROM role_permissions WHERE role_id = $1 AND permission_id = $2")
            .bind(role_id)
            .bind(uuid::Uuid::parse_str(permission_id).unwrap())
            .execute(&ctx._app_state.pool)
            .await
            .expect("Failed to unlink permission");

        let rename_after_response = app
            .clone()
            .oneshot(put_permission_request(
                &admin_token,
                &ctx._realm_id,
                permission_id,
                "test.renamed",
                "Renamed after unlink",
            ))
            .await
            .unwrap();
        assert_eq!(rename_after_response.status(), StatusCode::OK);

        tracing::info!("✓ In-use permission resource/action updates conflict until unassigned");
    }

    /// 使用中的权限定义不可删除：409——role_policies 是运行时授权快照，删除会留下无主运行时授权；
    /// 直接策略镜像（无 role_permissions 关联）同样阻止；解除引用后删除恢复允许。
    #[test_context(PermissionSecurityTestContext)]
    #[tokio::test]
    async fn test_scenario_delete_in_use_permission_conflicts(
        ctx: &mut PermissionSecurityTestContext,
    ) {
        let (admin_token, user_id_str) =
            create_admin_session_with_user(ctx, "test-delete-perm@test.com", 1800).await;
        grant_realm_admin_role(ctx, &user_id_str).await;

        let role_id = create_role(
            ctx,
            &ctx._realm_id,
            &admin_token,
            "test-perm-delete-role",
            "Role referencing a deletable permission",
        )
        .await;

        let app = ctx.create_unified_test_router();
        let create_req = Request::builder()
            .method("POST")
            .uri("/api/permission/define".to_string())
            .header("content-type", "application/json")
            .header(header::AUTHORIZATION, format!("Bearer {}", admin_token))
            .body(Body::from(
                json!(PermissionCreateRequest {
                    name: "test.delete-me".to_string(),
                    description: Some("Test permission to delete".to_string()),
                })
                .to_string(),
            ))
            .unwrap();
        let create_response = app.clone().oneshot(create_req).await.unwrap();
        assert_eq!(create_response.status(), StatusCode::CREATED);
        let created: serde_json::Value = crate::tests::response_json(create_response).await;
        let permission_id = uuid::Uuid::parse_str(created["id"].as_str().unwrap()).unwrap();

        sqlx::query(
            "INSERT INTO role_permissions (role_id, permission_id) VALUES ($1::uuid, $2::uuid)",
        )
        .bind(role_id)
        .bind(permission_id)
        .execute(&ctx._app_state.pool)
        .await
        .expect("Failed to link permission to role");

        let delete_uri = format!("/api/permission/define/{}", permission_id);
        let delete_req = Request::builder()
            .method("DELETE")
            .uri(&delete_uri)
            .header(header::AUTHORIZATION, format!("Bearer {}", admin_token))
            .body(Body::empty())
            .unwrap();
        let delete_response = app.clone().oneshot(delete_req).await.unwrap();
        assert_eq!(
            delete_response.status(),
            StatusCode::CONFLICT,
            "Deleting an assigned permission must conflict"
        );

        sqlx::query("DELETE FROM role_permissions WHERE role_id = $1 AND permission_id = $2")
            .bind(role_id)
            .bind(permission_id)
            .execute(&ctx._app_state.pool)
            .await
            .expect("Failed to unlink permission");

        sqlx::query(
            "INSERT INTO role_policies (id, role_id, realm_id, resource, action)
             VALUES ($1, $2, $3, 'test', 'delete-me')",
        )
        .bind(uuid::Uuid::new_v4())
        .bind(role_id)
        .bind(&ctx._realm_id)
        .execute(&ctx._app_state.pool)
        .await
        .expect("Failed to mirror permission into role_policies");

        let mirror_only_req = Request::builder()
            .method("DELETE")
            .uri(&delete_uri)
            .header(header::AUTHORIZATION, format!("Bearer {}", admin_token))
            .body(Body::empty())
            .unwrap();
        let mirror_only_response = app.clone().oneshot(mirror_only_req).await.unwrap();
        assert_eq!(
            mirror_only_response.status(),
            StatusCode::CONFLICT,
            "A role_policies runtime mirror must block deletion even without a role_permissions link"
        );

        sqlx::query("DELETE FROM role_policies WHERE role_id = $1 AND resource = 'test' AND action = 'delete-me'")
            .bind(role_id)
            .execute(&ctx._app_state.pool)
            .await
            .expect("Failed to remove policy mirror");

        let unlink_req = Request::builder()
            .method("DELETE")
            .uri(&delete_uri)
            .header(header::AUTHORIZATION, format!("Bearer {}", admin_token))
            .body(Body::empty())
            .unwrap();
        let unlink_response = app.clone().oneshot(unlink_req).await.unwrap();
        assert_eq!(unlink_response.status(), StatusCode::NO_CONTENT);

        tracing::info!("✓ In-use permission deletion conflicts until fully unreferenced");
    }

    /// 非 admin realm 不可重命名出敏感权限定义（如 realm.manage）→ 403（permissions.md §4.1；create 侧同守卫，重命名是同一污染入口）；
    /// 重命名为普通名称仍成功（守卫只针对敏感名）。
    #[test_context(PermissionSecurityTestContext)]
    #[tokio::test]
    async fn test_scenario_rename_to_sensitive_name_outside_admin_realm_forbidden(
        ctx: &mut PermissionSecurityTestContext,
    ) {
        let app = ctx.create_unified_test_router();

        let (root_token, root_user_id) =
            create_admin_session_with_user(ctx, "sensitive-rename-root@test.com", 1800).await;
        grant_realm_admin_role(ctx, &root_user_id).await;

        let create_realm_req = Request::builder()
            .method("POST")
            .uri("/api/realms")
            .header("content-type", "application/json")
            .header(header::AUTHORIZATION, format!("Bearer {}", root_token))
            .body(Body::from(
                json!({
                    "name": "Sensitive Rename Realm",
                    "adminUser": { "email": "admin@sensitive-realm.com", "password": "password123" }
                })
                .to_string(),
            ))
            .unwrap();
        let create_realm_resp = app.clone().oneshot(create_realm_req).await.unwrap();
        assert_eq!(create_realm_resp.status(), StatusCode::CREATED);
        let realm_b: serde_json::Value = crate::tests::response_json(create_realm_resp).await;
        let realm_b_id = realm_b["id"].as_str().expect("realm id").to_string();
        // adminUser is contractually null on this face (RealmResponse reserves it; repository never populates) — the initial admin's id comes from the DB.
        let realm_b_admin_id: uuid::Uuid =
            sqlx::query_scalar("SELECT id FROM account WHERE realm_id = $1 AND email = $2")
                .bind(&realm_b_id)
                .bind("admin@sensitive-realm.com")
                .fetch_optional(&ctx._app_state.pool)
                .await
                .unwrap()
                .expect("realm-b initial admin must exist in DB");
        assert_ne!(
            realm_b_id, "admin",
            "fixture realm must not be the admin realm"
        );

        let realm_b_token = mint_first_party_session(ctx, realm_b_admin_id).await;

        let create_req = Request::builder()
            .method("POST")
            .uri("/api/permission/define")
            .header("content-type", "application/json")
            .header(header::AUTHORIZATION, format!("Bearer {}", realm_b_token))
            .body(Body::from(
                json!({ "name": "test.rename-me", "description": "Rename target" }).to_string(),
            ))
            .unwrap();
        let create_resp = app.clone().oneshot(create_req).await.unwrap();
        assert_eq!(
            create_resp.status(),
            StatusCode::CREATED,
            "realm-b admin with permissions.manage must create ordinary definitions"
        );
        let created: serde_json::Value = crate::tests::response_json(create_resp).await;
        let permission_id = created["id"].as_str().unwrap();

        let rename_resp = app
            .clone()
            .oneshot(put_permission_request(
                &realm_b_token,
                &realm_b_id,
                permission_id,
                "realm.manage",
                "Escalation attempt",
            ))
            .await
            .unwrap();

        assert_eq!(
            rename_resp.status(),
            StatusCode::FORBIDDEN,
            "Renaming to realm.manage outside the admin realm must be forbidden"
        );
        let error_body: serde_json::Value = crate::tests::response_json(rename_resp).await;
        assert!(
            error_body["message"]
                .as_str()
                .unwrap_or_default()
                .contains("admin realm"),
            "Error should name the admin-realm-only constraint, got: {}",
            error_body["message"]
        );

        let leaked: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM permissions WHERE realm_id = $1 AND name = 'realm.manage'",
        )
        .bind(&realm_b_id)
        .fetch_one(&ctx._app_state.pool)
        .await
        .unwrap();
        assert_eq!(leaked, 0, "No realm.manage definition may exist in realm-b");

        let ordinary_resp = app
            .clone()
            .oneshot(put_permission_request(
                &realm_b_token,
                &realm_b_id,
                permission_id,
                "test.ordinary",
                "Ordinary rename",
            ))
            .await
            .unwrap();
        assert_eq!(
            ordinary_resp.status(),
            StatusCode::OK,
            "Renaming to an ordinary name must stay allowed"
        );
        let renamed: serde_json::Value = crate::tests::response_json(ordinary_resp).await;
        assert_eq!(renamed["name"], "test.ordinary");

        tracing::info!("✓ Sensitive-name rename guard matches the create-side constraint");
    }

    /// 重命名通配/All 守卫覆盖 action 段（test.vie*、test.All、resource 段 All.manage 回归）→ 403：通配/All 为平台保留，守卫与 create/角色策略/直接授权面共用同一规则；
    /// 数据库不出现这些名称。
    #[test_context(PermissionSecurityTestContext)]
    #[tokio::test]
    async fn test_scenario_permission_definition_rename_rejects_wildcard_in_either_segment(
        ctx: &mut PermissionSecurityTestContext,
    ) {
        let (admin_token, user_id_str) =
            create_admin_session_with_user(ctx, "test-wildcard-rename@test.com", 1800).await;
        grant_realm_admin_role(ctx, &user_id_str).await;

        let app = ctx.create_unified_test_router();
        let create_req = Request::builder()
            .method("POST")
            .uri("/api/permission/define")
            .header("content-type", "application/json")
            .header(header::AUTHORIZATION, format!("Bearer {}", admin_token))
            .body(Body::from(
                json!({ "name": "test.guard", "description": "Wildcard guard target" }).to_string(),
            ))
            .unwrap();
        let create_resp = app.clone().oneshot(create_req).await.unwrap();
        assert_eq!(create_resp.status(), StatusCode::CREATED);
        let created: serde_json::Value = crate::tests::response_json(create_resp).await;
        let permission_id = created["id"].as_str().unwrap();

        for rejected_name in ["test.vie*", "test.All", "All.manage"] {
            let resp = app
                .clone()
                .oneshot(put_permission_request(
                    &admin_token,
                    &ctx._realm_id,
                    permission_id,
                    rejected_name,
                    "Must be rejected",
                ))
                .await
                .unwrap();
            assert_eq!(
                resp.status(),
                StatusCode::FORBIDDEN,
                "Rename to '{rejected_name}' must hit the shared wildcard guard"
            );
        }

        let leaked: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM permissions WHERE realm_id = $1 AND (action = 'All' OR action LIKE '%*%' OR resource = 'All')",
        )
        .bind(&ctx._realm_id)
        .fetch_one(&ctx._app_state.pool)
        .await
        .unwrap();
        assert_eq!(leaked, 0, "No wildcard/All definition may be written");

        tracing::info!("✓ Definition rename rejects All/* in both resource and action segments");
    }

    /// 直接授权面通配/All 守卫：action 段 All/manage*、resource 段 All → 403 且无直接策略行——
    /// 三个策略创建面共用同一守卫，action 段不得成为绕过口（permissions.md §4.2）。
    #[test_context(PermissionSecurityTestContext)]
    #[tokio::test]
    async fn test_scenario_direct_user_permission_rejects_wildcard_in_either_segment(
        ctx: &mut PermissionSecurityTestContext,
    ) {
        let (admin_token, user_id_str) =
            create_admin_session_with_user(ctx, "test-direct-wildcard@test.com", 1800).await;
        grant_realm_admin_role(ctx, &user_id_str).await;
        let target_user_id = create_simple_test_user(ctx, "direct-wildcard-target@test.com").await;

        let app = ctx.create_unified_test_router();
        for (resource, action) in [("users", "All"), ("users", "manage*"), ("All", "manage")] {
            let resp = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri(format!("/api/users/{}/permissions", target_user_id))
                        .header("content-type", "application/json")
                        .header(header::AUTHORIZATION, format!("Bearer {}", admin_token))
                        .body(Body::from(
                            json!({ "resource": resource, "action": action }).to_string(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(
                resp.status(),
                StatusCode::FORBIDDEN,
                "Direct grant ({resource},{action}) must hit the shared wildcard guard"
            );
        }

        let leaked: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM role_policies WHERE role_id = $1::uuid")
                .bind(target_user_id)
                .fetch_one(&ctx._app_state.pool)
                .await
                .unwrap();
        assert_eq!(
            leaked, 0,
            "No direct policy row may be written for the target"
        );

        tracing::info!("✓ Direct user-permission grants reject All/* in both segments");
    }
}
