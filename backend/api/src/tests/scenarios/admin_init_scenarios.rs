#[cfg(test)]
mod tests {
    use crate::tests::schema_test_context::SchemaTestContext;
    use herald_core::admin::user::{BUILTIN_ROLE_REALM_ADMIN, init_admin_user};
    use sqlx::Row;
    use test_context::test_context;
    use uuid::Uuid;

    use SchemaTestContext as AdminInitTestContext;

    #[test_context(AdminInitTestContext)]
    #[tokio::test]
    async fn test_empty_database_creates_admin_user(ctx: &mut AdminInitTestContext) {
        // SchemaTestContext already ran init_admin_user.
        let count: i64 = sqlx::query("SELECT count(*) as count FROM account")
            .fetch_one(&ctx.app_state.pool)
            .await
            .unwrap()
            .get("count");
        assert_eq!(count, 1, "Should have exactly 1 admin user");

        // 2. 验证邮箱正确
        let email: String = sqlx::query("SELECT email FROM account LIMIT 1")
            .fetch_one(&ctx.app_state.pool)
            .await
            .unwrap()
            .get("email");
        assert_eq!(email, "admin@cas.com");

        let nickname: String = sqlx::query("SELECT nickname FROM profile LIMIT 1")
            .fetch_one(&ctx.app_state.pool)
            .await
            .unwrap()
            .get("nickname");
        assert_eq!(nickname, "Admin");

        let role_id: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM roles WHERE name = $1 AND realm_id = $2")
                .bind(BUILTIN_ROLE_REALM_ADMIN)
                .bind(&ctx._realm_id)
                .fetch_optional(&ctx.app_state.pool)
                .await
                .unwrap();

        assert!(
            role_id.is_some(),
            "super-admin role should exist after initialization"
        );

        // roles.client_id stores client_app.client_id (string identifier), not a UUID.
        let client_app_client_id: String = sqlx::query("SELECT client_id FROM client_app LIMIT 1")
            .fetch_one(&ctx.app_state.pool)
            .await
            .unwrap()
            .get("client_id");

        let role_client_id: String = sqlx::query("SELECT client_id FROM roles WHERE name = $1")
            .bind(BUILTIN_ROLE_REALM_ADMIN)
            .fetch_one(&ctx.app_state.pool)
            .await
            .unwrap()
            .get("client_id");

        assert_eq!(
            role_client_id, client_app_client_id,
            "Role client_id should match client_app.client_id (string identifier)"
        );

        // System-created admin must have no consent recorded on its behalf;
        // its first login goes through the consent gate.
        let consent_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM user_agreement_consent WHERE user_id = (SELECT id FROM account LIMIT 1)",
        )
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();
        assert_eq!(
            consent_count, 0,
            "system-created admin must not have consent recorded on its behalf"
        );
    }
    #[test_context(AdminInitTestContext)]
    #[tokio::test]
    async fn test_rerunning_init_does_not_duplicate_admin(ctx: &mut AdminInitTestContext) {
        // SchemaTestContext already ran init_admin_user once.
        let initial_count: i64 = sqlx::query("SELECT count(*) as count FROM account")
            .fetch_one(&ctx.app_state.pool)
            .await
            .unwrap()
            .get("count");

        let initial_role_count: i64 = sqlx::query("SELECT count(*) as count FROM roles")
            .fetch_one(&ctx.app_state.pool)
            .await
            .unwrap()
            .get("count");

        let initial_policy_count: i64 = sqlx::query("SELECT count(*) as count FROM role_policies")
            .fetch_one(&ctx.app_state.pool)
            .await
            .unwrap()
            .get("count");
        let initial_grouping_count: i64 = sqlx::query("SELECT count(*) as count FROM user_roles")
            .fetch_one(&ctx.app_state.pool)
            .await
            .unwrap()
            .get("count");

        init_admin_user(&ctx.app_state.pool, "test")
            .await
            .expect("Second init should succeed");

        let final_count: i64 = sqlx::query("SELECT count(*) as count FROM account")
            .fetch_one(&ctx.app_state.pool)
            .await
            .unwrap()
            .get("count");

        assert_eq!(
            initial_count, final_count,
            "Should not create duplicate admin users"
        );

        let final_role_count: i64 = sqlx::query("SELECT count(*) as count FROM roles")
            .fetch_one(&ctx.app_state.pool)
            .await
            .unwrap()
            .get("count");

        assert_eq!(
            initial_role_count, final_role_count,
            "Should not create duplicate roles"
        );

        let final_policy_count: i64 = sqlx::query("SELECT count(*) as count FROM role_policies")
            .fetch_one(&ctx.app_state.pool)
            .await
            .unwrap()
            .get("count");
        let final_grouping_count: i64 = sqlx::query("SELECT count(*) as count FROM user_roles")
            .fetch_one(&ctx.app_state.pool)
            .await
            .unwrap()
            .get("count");

        assert_eq!(
            initial_policy_count, final_policy_count,
            "Should not create duplicate policies"
        );

        assert_eq!(
            initial_grouping_count, final_grouping_count,
            "Should not create duplicate grouping policies"
        );
    }

    #[test_context(AdminInitTestContext)]
    #[tokio::test]
    async fn test_init_with_existing_users_does_nothing(ctx: &mut AdminInitTestContext) {
        let realm_id: String = sqlx::query("SELECT id FROM realm LIMIT 1")
            .fetch_one(&ctx.app_state.pool)
            .await
            .unwrap()
            .get("id");

        let hashed_password = bcrypt::hash("testpassword", 10).unwrap();

        sqlx::query(
            "INSERT INTO account (realm_id, email, password, status) VALUES ($1, $2, $3, 1)",
        )
        .bind(&realm_id)
        .bind("test@cas.com")
        .bind(&hashed_password)
        .execute(&ctx.app_state.pool)
        .await
        .unwrap();

        let user_count_before: i64 = sqlx::query("SELECT count(*) as count FROM account")
            .fetch_one(&ctx.app_state.pool)
            .await
            .unwrap()
            .get("count");

        // 再次运行 init_admin_user
        init_admin_user(&ctx.app_state.pool, "test")
            .await
            .expect("Init should succeed when users already exist");

        let user_count_after: i64 = sqlx::query("SELECT count(*) as count FROM account")
            .fetch_one(&ctx.app_state.pool)
            .await
            .unwrap()
            .get("count");

        assert_eq!(
            user_count_before, user_count_after,
            "Should not create new admin users when users already exist"
        );
    }
}
