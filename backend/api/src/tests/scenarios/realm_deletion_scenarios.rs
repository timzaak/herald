// Realm deletion wipes EVERY realm-scoped table: a deleted realm must leave
// no residual credentials or PII — an orphaned account/client_secret/OTP row
// would be a live credential for a realm that no longer exists.

#[cfg(test)]
mod tests {
    use crate::tests::helpers::auth_helpers::{
        create_admin_session_with_user, grant_realm_admin_role,
    };
    use crate::tests::schema_test_context::SchemaTestContext;
    use axum::{
        body::Body,
        http::{Request, StatusCode, header},
    };
    use serde_json::json;
    use test_context::test_context;
    use tower::ServiceExt;

    use SchemaTestContext as RealmDeletionTestContext;

    async fn create_realm_via_api(
        ctx: &RealmDeletionTestContext,
        admin_token: &str,
        realm_id: &str,
    ) {
        let app = ctx.create_unified_test_router();
        let payload = json!({
            "id": realm_id,
            "name": format!("Wipe Test {realm_id}"),
            "adminUser": {
                "email": format!("admin-{realm_id}@wipe-test.com"),
                "password": "password123"
            }
        });
        let req = Request::builder()
            .method("POST")
            .uri("/api/realms")
            .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
            .header("content-type", "application/json")
            .body(Body::from(payload.to_string()))
            .unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::CREATED,
            "realm creation must succeed before the wipe test"
        );
    }

    /// Seeds one row per wiped table family for the realm (direct SQL — the
    /// wipe is data-driven, not flow-driven: any row left behind fails the test).
    async fn seed_wipe_probe_rows(ctx: &RealmDeletionTestContext, realm_id: &str) {
        let pool = &ctx.app_state.pool;
        let uid = uuid::Uuid::now_v7();
        let org_id = uuid::Uuid::now_v7();

        // account + profile (credentials: bcrypt hash, provider binding columns)
        sqlx::query(
            "INSERT INTO account (id, realm_id, email, password, status) VALUES ($1, $2, $3, '$2a$12$wipeprobe', 1)",
        )
        .bind(uid)
        .bind(realm_id)
        .bind(format!("probe-{realm_id}@wipe-test.com"))
        .execute(pool)
        .await
        .expect("seed account");
        sqlx::query("INSERT INTO profile (id, realm_id, nickname) VALUES ($1, $2, 'Probe')")
            .bind(uid)
            .bind(realm_id)
            .execute(pool)
            .await
            .expect("seed profile");

        // client_app with a secret + client_api_keys (is_first_party=false: the
        // first-party flag is reserved for the built-in console client ids).
        let client_id = uuid::Uuid::now_v7();
        sqlx::query(
            "INSERT INTO client_app (id, realm_id, client_id, name, is_first_party, enabled, client_secret, redirect_uris, allowed_origins, browser_refresh_absolute_ttl_seconds, device_code_grant_enabled, turnstile_enabled, mcp_token_generation, phone_policy, allow_phone_read, created_at, updated_at)
             VALUES ($1, $2, 'wipe-probe-client', 'Wipe Probe', false, true, 'wipe-probe-secret', '[]'::jsonb, '[]'::jsonb, 2592000, false, false, 0, 'inherit', false, NOW(), NOW())",
        )
        .bind(client_id)
        .bind(realm_id)
        .execute(pool)
        .await
        .expect("seed client_app");
        // Seed every identity-center table, including retained keys and pending work.
        sqlx::query(
            "WITH row0 AS (INSERT INTO eic_employee_groups(id,realm_id,name) VALUES ($3,$1,'probe')),
             row1 AS (INSERT INTO eic_employee_group_members(realm_id,group_id,user_id) VALUES ($1,$3,$3)),
             row2 AS (INSERT INTO eic_app_assignments(realm_id,client_app_id,principal_type,user_id) VALUES ($1,$2,'user',$3)),
             row3 AS (INSERT INTO eic_saml_idp_certificates(realm_id,key_id,status,certificate_pem,private_key_ciphertext,fingerprint_sha256,subject_dn,not_before,not_after) VALUES ($1,'probe','active','pem','sealed','hash','cn',now(),now()+interval '1 day')),
             row4 AS (INSERT INTO eic_saml_sp_apps(realm_id,client_app_id,sp_entity_id,acs_url) VALUES ($1,$2,'sp','https://sp.example/acs')),
             row5 AS (INSERT INTO eic_saml_subjects(realm_id,client_app_id,user_id,sp_entity_id,persistent_name_id) VALUES ($1,$2,$3,'sp','subject')),
             row6 AS (INSERT INTO eic_saml_disclosure_grants(realm_id,client_app_id,user_id,sp_entity_id) VALUES ($1,$2,$3,'sp')),
             row7 AS (INSERT INTO eic_saml_authn_transactions(realm_id,client_app_id,request_id,sp_entity_id,acs_url,sp_config_digest,issue_instant,status,expires_at) VALUES ($1,$2,'req','sp','https://sp.example/acs','digest',now(),'pending',now()+interval '1 hour')),
             row8 AS (INSERT INTO eic_saml_request_replays(realm_id,client_app_id,sp_entity_id,request_id,expires_at) VALUES ($1,$2,'sp','req',now()+interval '1 hour')),
             row9 AS (INSERT INTO eic_scim_outbound_configs(realm_id,client_app_id,base_url,bearer_token_ciphertext) VALUES ($1,$2,'https://scim.example','sealed')),
             row10 AS (INSERT INTO eic_scim_user_links(id,realm_id,client_app_id,user_id,external_id,link_status) VALUES ($3,$1,$2,$3,'probe','provisioning'))
             INSERT INTO eic_scim_outbound_tasks(realm_id,client_app_id,user_id,link_id,operation,intent_version,status) VALUES ($1,$2,$3,$3,'provision',1,'pending')",
        )
        .bind(realm_id).bind(client_id).bind(uid)
        .execute(pool).await.expect("seed identity center");
        sqlx::query(
            "INSERT INTO client_api_keys (name, api_key_hash, realm_id, client_app_id) VALUES ('wipe-probe-key', 'wipe-probe-api-key-hash', $1, $2)",
        )
        .bind(realm_id)
        .bind(client_id)
        .execute(pool)
        .await
        .expect("seed client_api_keys");

        let role_id = uuid::Uuid::now_v7();
        sqlx::query(
            "INSERT INTO roles (id, name, description, realm_id, client_id, is_builtin) VALUES ($1, 'wipe-probe-role', 'probe', $2, 'wipe-probe-client', false)",
        )
        .bind(role_id)
        .bind(realm_id)
        .execute(pool)
        .await
        .expect("seed roles");
        sqlx::query(
            "INSERT INTO permissions (id, name, resource, action, realm_id) VALUES ($1, 'wipe.probe', 'wipe', 'probe', $2)",
        )
        .bind(uuid::Uuid::now_v7())
        .bind(realm_id)
        .execute(pool)
        .await
        .expect("seed permissions");
        sqlx::query(
            "INSERT INTO user_roles (id, user_id, role_id, realm_id, client_id, principal_type, principal_id) VALUES ($1, $2, $3, $4, 'wipe-probe-client', 'user', $2::text)",
        )
        .bind(uuid::Uuid::now_v7())
        .bind(uid)
        .bind(role_id)
        .bind(realm_id)
        .execute(pool)
        .await
        .expect("seed user_roles");

        sqlx::query(
            "INSERT INTO audit_events (id, realm_id, category, action, actor_id, target_type, target_id, result, created_at) VALUES ($1, $2, 'auth', 'auth.login', $3, 'session', 'probe', 'success', NOW())",
        )
        .bind(uuid::Uuid::now_v7())
        .bind(realm_id)
        .bind(uid.to_string())
        .execute(pool)
        .await
        .expect("seed audit_events");
        sqlx::query(
            "INSERT INTO realm_config (realm_id, config_type, config_key, config_value) VALUES ($1, 'wipeprobe', 'k', 'v')",
        )
        .bind(realm_id)
        .execute(pool)
        .await
        .expect("seed realm_config");
        sqlx::query(
            "INSERT INTO payment_event (id, realm_id, external_event_id, payment_provider, event_type, payload) VALUES ($1, $2, 'evt-wipe-probe', 'stripe', 'probe', '{}'::jsonb)",
        )
        .bind(uuid::Uuid::now_v7())
        .bind(realm_id)
        .execute(pool)
        .await
        .expect("seed payment_event");
        sqlx::query(
            "INSERT INTO credit_buckets (id, realm_id, bucket_key, name) VALUES ($1, $2, 'wipe-probe-bucket', 'Wipe Probe')",
        )
        .bind(uuid::Uuid::now_v7())
        .bind(realm_id)
        .execute(pool)
        .await
        .expect("seed credit_buckets");
        sqlx::query(
            "INSERT INTO user_attribute_definition (id, realm_id, name, display_name, value_type) VALUES ($1, $2, 'wipe_probe_key', 'Probe', 'string')",
        )
        .bind(uuid::Uuid::now_v7())
        .bind(realm_id)
        .execute(pool)
        .await
        .expect("seed attribute definition");
        sqlx::query(
            "INSERT INTO user_attribute_value (id, realm_id, user_id, attribute_name, values) VALUES ($1, $2, $3, 'wipe_probe_key', ARRAY['probe-value'])",
        )
        .bind(uuid::Uuid::now_v7())
        .bind(realm_id)
        .bind(uid)
        .execute(pool)
        .await
        .expect("seed attribute value");
        sqlx::query(
            "INSERT INTO legal_agreement_version (id, realm_id, agreement_type, version_no, content) VALUES ($1, $2, 'tos', 1, '{}'::jsonb)",
        )
        .bind(uuid::Uuid::now_v7())
        .bind(realm_id)
        .execute(pool)
        .await
        .expect("seed legal agreement version");
        sqlx::query(
            "INSERT INTO webhook_subscription (id, realm_id, endpoint_url, secret, event_categories) VALUES ($1, $2, 'https://wipe-probe.invalid/hook', 'whsec-probe', ARRAY['user_lifecycle'])",
        )
        .bind(uuid::Uuid::now_v7())
        .bind(realm_id)
        .execute(pool)
        .await
        .expect("seed webhook subscription");
        sqlx::query(
            "INSERT INTO organizations (id, realm_id, client_app_id, external_id, name, owner_user_id) VALUES ($1, $2, $3, 'wipe-probe-ext', 'Wipe Probe Org', $4)",
        )
        .bind(org_id)
        .bind(realm_id)
        .bind(client_id)
        .bind(uid)
        .execute(pool)
        .await
        .expect("seed organizations");
        sqlx::query(
            "INSERT INTO org_memberships (id, org_id, user_id, role_id) VALUES ($1, $2, $3, $4)",
        )
        .bind(uuid::Uuid::now_v7())
        .bind(org_id)
        .bind(uid)
        .bind(role_id)
        .execute(pool)
        .await
        .expect("seed org_memberships");
    }

    /// Every probed table and the realm row must be empty after deletion;
    /// the full 52-statement wipe lives in the repository — this pins the
    /// representative families, including every RESTRICT-guarded parent.
    const PROBE_TABLES: &[&str] = &[
        "account",
        "profile",
        "client_app",
        "client_api_keys",
        "eic_employee_groups",
        "eic_employee_group_members",
        "eic_app_assignments",
        "eic_saml_idp_certificates",
        "eic_saml_sp_apps",
        "eic_saml_subjects",
        "eic_saml_disclosure_grants",
        "eic_saml_authn_transactions",
        "eic_saml_request_replays",
        "eic_scim_outbound_configs",
        "eic_scim_user_links",
        "eic_scim_outbound_tasks",
        "roles",
        "permissions",
        "user_roles",
        "audit_events",
        "realm_config",
        "payment_event",
        "credit_buckets",
        "user_attribute_definition",
        "user_attribute_value",
        "legal_agreement_version",
        "webhook_subscription",
        "organizations",
        // org_memberships has no realm_id column (realm-scoped via
        // organizations, ON DELETE CASCADE) — its wipe follows the orgs row.
    ];

    #[test_context(RealmDeletionTestContext)]
    #[tokio::test]
    async fn test_scenario_delete_realm_wipes_all_scoped_data(ctx: &mut RealmDeletionTestContext) {
        let (admin_token, admin_user_id) =
            create_admin_session_with_user(ctx, "wipe-admin@cas.com", 1800).await;
        grant_realm_admin_role(ctx, &admin_user_id).await;
        let app = ctx.create_unified_test_router();

        let realm_id = format!(
            "wipe-probe-{}",
            &uuid::Uuid::now_v7().simple().to_string()[..8]
        );
        create_realm_via_api(ctx, &admin_token, &realm_id).await;
        seed_wipe_probe_rows(ctx, &realm_id).await;

        for table in PROBE_TABLES {
            let count: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
                "SELECT COUNT(*) FROM {table} WHERE realm_id = $1"
            )))
            .bind(&realm_id)
            .fetch_one(&ctx.app_state.pool)
            .await
            .expect("probe count before delete");
            assert!(count > 0, "probe must seed {table} before deletion");
        }

        let req = Request::builder()
            .method("DELETE")
            .uri(format!("/api/realms/{realm_id}"))
            .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
            .body(Body::empty())
            .unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::NO_CONTENT,
            "deletion of a data-bearing realm must succeed (FK order is correct)"
        );

        for table in PROBE_TABLES {
            let count: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
                "SELECT COUNT(*) FROM {table} WHERE realm_id = $1"
            )))
            .bind(&realm_id)
            .fetch_one(&ctx.app_state.pool)
            .await
            .expect("probe count after delete");
            assert_eq!(
                count, 0,
                "deleted realm must leave zero rows in {table} (no residual credentials or PII)"
            );
        }
        let realm_gone: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM realm WHERE id = $1")
            .bind(&realm_id)
            .fetch_one(&ctx.app_state.pool)
            .await
            .expect("realm row count");
        assert_eq!(realm_gone, 0, "the realm row itself must be deleted");

        // The deletion is auditable under the ACTOR's realm (admin), which survives.
        let audit_rows: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM audit_events WHERE realm_id = $1 AND action = 'realm.delete' AND target_id = $2",
        )
        .bind(&ctx._realm_id)
        .bind(&realm_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .expect("deletion audit count");
        assert_eq!(
            audit_rows, 1,
            "the deletion must be audited under the actor's realm (audit trail survives the wipe)"
        );
    }

    #[test_context(RealmDeletionTestContext)]
    #[tokio::test]
    async fn test_scenario_delete_realm_is_denied_without_manage(
        ctx: &mut RealmDeletionTestContext,
    ) {
        let (admin_token, admin_user_id) =
            create_admin_session_with_user(ctx, "wipe-noperm@cas.com", 1800).await;
        grant_realm_admin_role(ctx, &admin_user_id).await;
        let app = ctx.create_unified_test_router();

        let realm_id = format!(
            "wipe-deny-{}",
            &uuid::Uuid::now_v7().simple().to_string()[..8]
        );
        create_realm_via_api(ctx, &admin_token, &realm_id).await;

        // A second admin-realm session WITHOUT realm.manage.
        let (plain_token, _plain_user_id) =
            create_admin_session_with_user(ctx, "wipe-plain@cas.com", 1800).await;

        let req = Request::builder()
            .method("DELETE")
            .uri(format!("/api/realms/{realm_id}"))
            .header(header::AUTHORIZATION, format!("Bearer {plain_token}"))
            .body(Body::empty())
            .unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::FORBIDDEN,
            "without realm.manage the deletion must be refused"
        );

        let realm_exists: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM realm WHERE id = $1")
            .bind(&realm_id)
            .fetch_one(&ctx.app_state.pool)
            .await
            .expect("realm exists check");
        assert_eq!(
            realm_exists, 1,
            "a denied deletion must not remove the realm"
        );
    }
}
