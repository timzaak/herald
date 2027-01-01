#[cfg(test)]
mod tests {
    use crate::tests::helpers::oauth_pkce_helpers::{
        MCP_LOOPBACK_REDIRECT_TEMPLATES, ensure_mcp_client_enabled, ensure_mcp_client_seeded,
    };
    use crate::tests::helpers::*;
    use crate::tests::response_json;
    use crate::tests::schema_test_context::SchemaTestContext;
    use axum::{body::Body, http::Request};
    use herald_core::domain::client_api_keys::ADMIN_API_CLIENT_ID;
    use serde_json::json;
    use sqlx::Row;
    use test_context::test_context;
    use tower::ServiceExt;

    use SchemaTestContext as ClientAppTestContext;

    async fn setup_admin_session(ctx: &mut ClientAppTestContext, email: &str) -> String {
        let (admin_token, user_id) = create_admin_session_with_user(ctx, email, 1800).await;

        grant_realm_admin_role(ctx, &user_id).await;

        admin_token
    }

    #[test_context(ClientAppTestContext)]
    #[tokio::test]
    async fn test_create_client_app_generates_secret(ctx: &mut ClientAppTestContext) {
        let app = ctx.create_unified_test_router();

        let admin_token = setup_admin_session(ctx, "test-generate-secret@test.com").await;

        let request = Request::builder()
            .method("POST")
            .uri("/api/client".to_string())
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {}", admin_token))
            .body(Body::from(
                json!({
                    "clientId": "test-app",
                    "name": "Test Application",
                    "description": "A test application",
                    "redirectUris": ["https://example.com/callback"],
                    "enabled": true,
                    "browserRefreshAbsoluteTtlSeconds": 86400
                })
                .to_string(),
            ))
            .unwrap();

        let response = app.oneshot(request).await.unwrap();
        assert_eq!(response.status(), 201);

        let json: serde_json::Value = response_json(response).await;
        assert!(
            json["clientSecret"].as_str().is_some(),
            "clientSecret should be returned on create"
        );

        let row = sqlx::query("SELECT client_secret FROM client_app WHERE client_id = $1")
            .bind("test-app")
            .fetch_one(&ctx.app_state.pool)
            .await
            .unwrap();

        let secret: Option<String> = row.get("client_secret");
        assert!(secret.is_some(), "client_secret should be auto-generated");
        assert!(
            !secret.unwrap().is_empty(),
            "client_secret should not be empty"
        );
    }

    #[test_context(ClientAppTestContext)]
    #[tokio::test]
    async fn test_create_client_app_rejects_invalid_redirect_uri(ctx: &mut ClientAppTestContext) {
        let app = ctx.create_unified_test_router();

        let admin_token = setup_admin_session(ctx, "test-redirect-uri@test.com").await;

        let request = Request::builder()
            .method("POST")
            .uri("/api/client".to_string())
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {}", admin_token))
            .body(Body::from(
                json!({
                    "clientId": "test-app",
                    "name": "Test Application",
                    "redirectUris": ["javascript:alert(1)"]
                })
                .to_string(),
            ))
            .unwrap();

        let response = app.oneshot(request).await.unwrap();

        assert_eq!(response.status(), 400);

        let json: serde_json::Value = response_json(response).await;
        assert_eq!(json["status"], 400);
        assert_eq!(json["code"], "bad_request");
        assert!(json["message"].as_str().is_some());
    }

    #[test_context(ClientAppTestContext)]
    #[tokio::test]
    async fn test_create_device_code_client_app_allows_empty_redirect_uri(
        ctx: &mut ClientAppTestContext,
    ) {
        let app = ctx.create_unified_test_router();

        let admin_token =
            setup_admin_session(ctx, "test-device-code-empty-redirect@test.com").await;

        let request = Request::builder()
            .method("POST")
            .uri("/api/client".to_string())
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {}", admin_token))
            .body(Body::from(
                json!({
                    "clientId": "test-device-code-app",
                    "name": "Test Device Code Application",
                    "redirectUris": [],
                    "deviceCodeGrantEnabled": true
                })
                .to_string(),
            ))
            .unwrap();

        let response = app.oneshot(request).await.unwrap();
        assert_eq!(response.status(), 201);

        let json: serde_json::Value = response_json(response).await;
        assert_eq!(json["deviceCodeGrantEnabled"], true);
        assert_eq!(json["redirectUris"].as_array().unwrap().len(), 0);
    }

    #[test_context(ClientAppTestContext)]
    #[tokio::test]
    async fn test_update_client_app_redirect_uris(ctx: &mut ClientAppTestContext) {
        let app = ctx.create_unified_test_router();

        let admin_token = setup_admin_session(ctx, "test-update-redirect@test.com").await;

        let create_request = Request::builder()
            .method("POST")
            .uri("/api/client".to_string())
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {}", admin_token))
            .body(Body::from(
                json!({
                    "clientId": "test-app",
                    "name": "Test Application",
                    "redirectUris": ["https://example.com/callback"]
                })
                .to_string(),
            ))
            .unwrap();

        let create_response = app.clone().oneshot(create_request).await.unwrap();
        assert_eq!(create_response.status(), 201);

        let json: serde_json::Value = response_json(create_response).await;
        let client_app_id = json["id"].as_str().unwrap();

        let update_request = Request::builder()
            .method("PUT")
            .uri(format!("/api/client/{}", client_app_id))
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {}", admin_token))
            .body(Body::from(
                json!({
                    "redirectUris": ["https://example.com/callback", "https://app.example.com/auth"]
                })
                .to_string(),
            ))
            .unwrap();

        let update_response = app.clone().oneshot(update_request).await.unwrap();
        assert_eq!(update_response.status(), 200);

        let update_json: serde_json::Value = response_json(update_response).await;
        assert!(
            update_json["clientSecret"].is_null(),
            "clientSecret should be hidden on normal update"
        );

        let row = sqlx::query("SELECT redirect_uris FROM client_app WHERE id::text = $1")
            .bind(client_app_id)
            .fetch_one(&ctx.app_state.pool)
            .await
            .unwrap();

        let redirect_uris: serde_json::Value = row.get("redirect_uris");
        assert_eq!(
            redirect_uris.as_array().unwrap().len(),
            2,
            "Should have 2 redirect URIs"
        );
    }

    #[test_context(ClientAppTestContext)]
    #[tokio::test]
    async fn test_enable_disable_client_app(ctx: &mut ClientAppTestContext) {
        let app = ctx.create_unified_test_router();

        let admin_token = setup_admin_session(ctx, "test-enable-disable@test.com").await;

        let create_request = Request::builder()
            .method("POST")
            .uri("/api/client".to_string())
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {}", admin_token))
            .body(Body::from(
                json!({
                    "clientId": "test-app",
                    "name": "Test Application",
                    "redirectUris": ["https://example.com/callback"],
                    "enabled": true
                })
                .to_string(),
            ))
            .unwrap();

        let create_response = app.clone().oneshot(create_request).await.unwrap();
        assert_eq!(create_response.status(), 201);

        let json: serde_json::Value = response_json(create_response).await;
        let client_app_id = json["id"].as_str().unwrap();

        let disable_request = Request::builder()
            .method("PUT")
            .uri(format!("/api/client/{}", client_app_id))
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {}", admin_token))
            .body(Body::from(
                json!({
                    "enabled": false
                })
                .to_string(),
            ))
            .unwrap();

        let disable_response = app.clone().oneshot(disable_request).await.unwrap();
        assert_eq!(disable_response.status(), 200);

        let row = sqlx::query("SELECT enabled FROM client_app WHERE id::text = $1")
            .bind(client_app_id)
            .fetch_one(&ctx.app_state.pool)
            .await
            .unwrap();

        let enabled: bool = row.get("enabled");
        assert!(!enabled, "Client app should be disabled");

        let enable_request = Request::builder()
            .method("PUT")
            .uri(format!("/api/client/{}", client_app_id))
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {}", admin_token))
            .body(Body::from(
                json!({
                    "enabled": true
                })
                .to_string(),
            ))
            .unwrap();

        let enable_response = app.clone().oneshot(enable_request).await.unwrap();
        assert_eq!(enable_response.status(), 200);

        let row = sqlx::query("SELECT enabled FROM client_app WHERE id::text = $1")
            .bind(client_app_id)
            .fetch_one(&ctx.app_state.pool)
            .await
            .unwrap();

        let enabled: bool = row.get("enabled");
        assert!(enabled, "Client app should be enabled");
    }

    #[test_context(ClientAppTestContext)]
    #[tokio::test]
    async fn test_regenerate_client_secret(ctx: &mut ClientAppTestContext) {
        let app = ctx.create_unified_test_router();

        let admin_token = setup_admin_session(ctx, "test-regenerate-secret@test.com").await;

        let create_request = Request::builder()
            .method("POST")
            .uri("/api/client".to_string())
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {}", admin_token))
            .body(Body::from(
                json!({
                    "clientId": "test-app",
                    "name": "Test Application",
                    "redirectUris": ["https://example.com/callback"]
                })
                .to_string(),
            ))
            .unwrap();

        let create_response = app.clone().oneshot(create_request).await.unwrap();
        assert_eq!(create_response.status(), 201);

        let json: serde_json::Value = response_json(create_response).await;
        let client_app_id = json["id"].as_str().unwrap();
        let original_secret = json["clientSecret"].as_str().unwrap();

        let update_request = Request::builder()
            .method("PUT")
            .uri(format!("/api/client/{}", client_app_id))
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {}", admin_token))
            .body(Body::from(
                json!({
                    "regenerateSecret": true
                })
                .to_string(),
            ))
            .unwrap();

        let update_response = app.clone().oneshot(update_request).await.unwrap();
        assert_eq!(update_response.status(), 200);

        let json: serde_json::Value = response_json(update_response).await;
        let new_secret = json["clientSecret"].as_str().unwrap();

        assert_ne!(
            original_secret, new_secret,
            "Client secret should be regenerated"
        );
    }
    #[test_context(ClientAppTestContext)]
    #[tokio::test]
    async fn test_browser_refresh_absolute_ttl_validation(ctx: &mut ClientAppTestContext) {
        let app = ctx.create_unified_test_router();

        let admin_token = setup_admin_session(ctx, "test-ttl-validation@test.com").await;

        let request = Request::builder()
            .method("POST")
            .uri("/api/client".to_string())
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {}", admin_token))
            .body(Body::from(
                json!({
                    "clientId": "test-app",
                    "name": "Test Application",
                    "redirectUris": ["https://example.com/callback"],
                    "browserRefreshAbsoluteTtlSeconds": 30
                })
                .to_string(),
            ))
            .unwrap();

        let response = app.oneshot(request).await.unwrap();

        assert_eq!(response.status(), 400);
    }

    /// 内置 admin-api-client 仅在 Realm 创建时播种、无自动重建路径；删除后该 Realm 的 API Key 失去可绑定宿主（client-app PRD §4.1）。
    #[test_context(ClientAppTestContext)]
    #[tokio::test]
    async fn test_cannot_delete_builtin_api_key_client_app(ctx: &mut ClientAppTestContext) {
        let app = ctx.create_unified_test_router();

        let admin_token = setup_admin_session(ctx, "test-delete-api-client@test.com").await;

        let builtin_id = seed_realm_api_key_client(ctx).await;

        let request = Request::builder()
            .method("DELETE")
            .uri(format!("/api/client/{}", builtin_id))
            .header("authorization", format!("Bearer {}", admin_token))
            .body(Body::empty())
            .unwrap();

        let response = app.oneshot(request).await.unwrap();
        assert_eq!(
            response.status(),
            400,
            "deleting the builtin API Key client app must be rejected"
        );

        let count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM client_app WHERE id = $1 AND client_id = $2")
                .bind(builtin_id)
                .bind(ADMIN_API_CLIENT_ID)
                .fetch_one(&ctx.app_state.pool)
                .await
                .unwrap();
        assert_eq!(count, 1, "the builtin API Key client app must survive");
    }

    /// 共用 arrange：以 super admin 走真实 POST /api/realms 创建全新 realm 并断言 201；请求契约钉在这一处，两个 seed 测试同步演化。
    async fn create_realm_for_seed_test(
        ctx: &mut ClientAppTestContext,
        super_admin_email: &str,
        new_realm_id: &str,
        realm_name: &str,
        admin_user_email: &str,
    ) {
        let (super_admin_token, super_admin_user_id) =
            create_admin_session_with_user(ctx, super_admin_email, 1800).await;
        grant_realm_admin_role(ctx, &super_admin_user_id).await;

        let app = ctx.create_unified_test_router();
        let create_request = Request::builder()
            .method("POST")
            .uri("/api/realms".to_string())
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {}", super_admin_token))
            .body(Body::from(
                json!({
                    "id": new_realm_id,
                    "name": realm_name,
                    "adminUser": { "email": admin_user_email, "password": "Password123" }
                })
                .to_string(),
            ))
            .unwrap();
        let create_response = app.oneshot(create_request).await.unwrap();
        assert_eq!(
            create_response.status(),
            201,
            "realm creation must succeed so the real seed path runs"
        );
    }

    /// 通过真实 POST /api/realms 链路创建的新 Realm，其内置 admin-api-client 必须是禁用的。
    #[test_context(ClientAppTestContext)]
    #[tokio::test]
    async fn test_new_realm_seeds_builtin_api_key_client_disabled(ctx: &mut ClientAppTestContext) {
        let new_realm_id = format!(
            "apikeyrealm{}",
            chrono::Utc::now().timestamp_millis() % 1000000000
        );
        create_realm_for_seed_test(
            ctx,
            "apikey-seed-superadmin@test.com",
            &new_realm_id,
            "API Key Seed Realm",
            "seed-admin@apikeyrealm.com",
        )
        .await;

        let row = sqlx::query(
            "SELECT enabled FROM client_app
             WHERE realm_id = $1 AND client_id = 'admin-api-client'",
        )
        .bind(&new_realm_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();
        assert!(
            !row.get::<bool, _>("enabled"),
            "the built-in API Key client must be seeded disabled — machine credentials are opt-in"
        );
    }

    // US-MCP-001, US-MCP-011（内置 MCP 客户端：只可查看与停用）

    /// 新 Realm 恰好 seed 一行 herald-mcp：PKCE 公共客户端契约（禁用默认、无 secret、非 first-party、generation 0、三条 loopback 模板）。
    /// 该行是整个 MCP 授权面的锚点；seed 漂移会静默改变 authorize/token 处的安全边界，默认禁用是 opt-in 契约。
    #[test_context(ClientAppTestContext)]
    #[tokio::test]
    async fn test_new_realm_seeds_exactly_one_builtin_mcp_client(ctx: &mut ClientAppTestContext) {
        let new_realm_id = format!(
            "mcprealm{}",
            chrono::Utc::now().timestamp_millis() % 1000000000
        );
        create_realm_for_seed_test(
            ctx,
            "mcp-seed-superadmin@test.com",
            &new_realm_id,
            "MCP Seed Realm",
            "seed-admin@mcprealm.com",
        )
        .await;

        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM client_app WHERE realm_id = $1 AND client_id = 'herald-mcp'",
        )
        .bind(&new_realm_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();
        assert_eq!(
            count, 1,
            "a fresh realm must seed exactly one herald-mcp row"
        );

        let row = sqlx::query(
            "SELECT enabled, client_secret, is_first_party, mcp_token_generation, redirect_uris
             FROM client_app WHERE realm_id = $1 AND client_id = 'herald-mcp'",
        )
        .bind(&new_realm_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();
        assert!(
            !row.get::<bool, _>("enabled"),
            "the MCP client must be seeded disabled — agent access is opt-in"
        );
        assert!(
            row.get::<Option<String>, _>("client_secret").is_none(),
            "a PKCE-only public client must be seeded without a secret"
        );
        assert!(
            !row.get::<bool, _>("is_first_party"),
            "the MCP client is not a first-party UI client"
        );
        assert_eq!(
            row.get::<i64, _>("mcp_token_generation"),
            0,
            "a fresh seed has generation 0"
        );
        let redirect_uris: serde_json::Value = row.get("redirect_uris");
        assert_eq!(
            redirect_uris
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|v| v.as_str())
                .collect::<std::collections::BTreeSet<_>>(),
            MCP_LOOPBACK_REDIRECT_TEMPLATES
                .into_iter()
                .collect::<std::collections::BTreeSet<_>>(),
            "the seed must register exactly the three loopback /callback templates"
        );
    }

    /// isSystemBuiltin 只读标记（herald-mcp=true、普通应用=false）：资源保护标记而非用户权限，前端据此隐藏删除/编辑入口。
    #[test_context(ClientAppTestContext)]
    #[tokio::test]
    async fn test_client_app_list_and_detail_mark_system_builtin(ctx: &mut ClientAppTestContext) {
        let app = ctx.create_unified_test_router();
        let admin_token = setup_admin_session(ctx, "mcp-builtin-marker@test.com").await;
        let mcp_app_id = ensure_mcp_client_seeded(ctx).await;

        let list_request = Request::builder()
            .method("GET")
            .uri("/api/client?page=0&pageSize=100".to_string())
            .header("authorization", format!("Bearer {}", admin_token))
            .body(Body::empty())
            .unwrap();
        let list_response = app.clone().oneshot(list_request).await.unwrap();
        assert_eq!(list_response.status(), 200);
        let list_json: serde_json::Value = response_json(list_response).await;
        let mcp_item = list_json["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["clientId"].as_str() == Some("herald-mcp"))
            .expect("the built-in MCP client must appear in the realm's list")
            .clone();
        assert_eq!(
            mcp_item["isSystemBuiltin"], true,
            "herald-mcp must be marked isSystemBuiltin"
        );
        assert_eq!(
            mcp_item["isFirstParty"], false,
            "the MCP client is not a first-party client"
        );

        let create_request = Request::builder()
            .method("POST")
            .uri("/api/client".to_string())
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {}", admin_token))
            .body(Body::from(
                json!({
                    "clientId": "mcp-builtin-normal-app",
                    "name": "MCP Builtin Normal App",
                    "redirectUris": ["https://normal-mcp-app.com/callback"]
                })
                .to_string(),
            ))
            .unwrap();
        let create_response = app.clone().oneshot(create_request).await.unwrap();
        assert_eq!(create_response.status(), 201);
        let created: serde_json::Value = response_json(create_response).await;
        assert_eq!(
            created["isSystemBuiltin"], false,
            "an ordinary client app must not be marked system builtin"
        );
        let normal_app_id = created["id"].as_str().unwrap().to_string();

        let get_mcp = Request::builder()
            .method("GET")
            .uri(format!("/api/client/{}", mcp_app_id))
            .header("authorization", format!("Bearer {}", admin_token))
            .body(Body::empty())
            .unwrap();
        let get_response = app.clone().oneshot(get_mcp).await.unwrap();
        assert_eq!(get_response.status(), 200);
        let detail: serde_json::Value = response_json(get_response).await;
        assert_eq!(detail["isSystemBuiltin"], true);
        assert_eq!(detail["clientId"].as_str(), Some("herald-mcp"));
        assert!(
            detail["clientSecret"].is_null(),
            "the MCP client has no secret to show"
        );

        let get_normal = Request::builder()
            .method("GET")
            .uri(format!("/api/client/{}", normal_app_id))
            .header("authorization", format!("Bearer {}", admin_token))
            .body(Body::empty())
            .unwrap();
        let get_response = app.oneshot(get_normal).await.unwrap();
        assert_eq!(get_response.status(), 200);
        let detail: serde_json::Value = response_json(get_response).await;
        assert_eq!(detail["isSystemBuiltin"], false);
    }

    /// create 撞保留 client_id "herald-mcp" → 403，不产生第二行、不改写既有 redirect 白名单（占用保留 ID 可顶替 MCP 公共客户端身份）。
    #[test_context(ClientAppTestContext)]
    #[tokio::test]
    async fn test_create_client_app_cannot_shadow_builtin_mcp_client_id(
        ctx: &mut ClientAppTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let admin_token = setup_admin_session(ctx, "mcp-reserved-id@test.com").await;
        ensure_mcp_client_seeded(ctx).await;

        let request = Request::builder()
            .method("POST")
            .uri("/api/client".to_string())
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {}", admin_token))
            .body(Body::from(
                json!({
                    "clientId": "herald-mcp",
                    "name": "Shadow App",
                    "redirectUris": ["https://shadow.example/callback"]
                })
                .to_string(),
            ))
            .unwrap();
        let response = app.oneshot(request).await.unwrap();
        assert_eq!(
            response.status(),
            403,
            "occupying the reserved MCP client id must be forbidden"
        );
        let body: serde_json::Value = response_json(response).await;
        assert!(
            body["message"]
                .as_str()
                .is_some_and(|m| m.contains("Reserved")),
            "rejection must say the client id is reserved, got {body}"
        );

        let row = sqlx::query(
            "SELECT COUNT(*)::text, MIN(redirect_uris::text) FROM client_app
             WHERE realm_id = $1 AND client_id = 'herald-mcp'",
        )
        .bind(&ctx._realm_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();
        assert_eq!(
            row.get::<String, _>("count"),
            "1",
            "the reserved id must not create a second row"
        );
        let redirect_uris: Option<String> = row.get("min");
        assert!(
            redirect_uris.is_some_and(|uris| uris.contains("127.0.0.1/callback")),
            "the seeded loopback whitelist must survive the shadowing attempt"
        );
    }

    /// 内置 MCP 客户端不可删除（400 固定文案），普通应用删除不受影响；该行是 agent 接入锚点且无自动重建路径，文案是管理台契约。
    #[test_context(ClientAppTestContext)]
    #[tokio::test]
    async fn test_delete_builtin_mcp_client_rejected_but_normal_app_deletable(
        ctx: &mut ClientAppTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let admin_token = setup_admin_session(ctx, "mcp-delete-protection@test.com").await;
        let mcp_app_id = ensure_mcp_client_seeded(ctx).await;

        let delete_request = Request::builder()
            .method("DELETE")
            .uri(format!("/api/client/{}", mcp_app_id))
            .header("authorization", format!("Bearer {}", admin_token))
            .body(Body::empty())
            .unwrap();
        let delete_response = app.clone().oneshot(delete_request).await.unwrap();
        assert_eq!(
            delete_response.status(),
            400,
            "deleting the built-in MCP client must be rejected"
        );
        let body: serde_json::Value = response_json(delete_response).await;
        assert_eq!(
            body["message"].as_str(),
            Some("Cannot delete the built-in MCP client app"),
            "the delete rejection message is the admin-UI contract"
        );

        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM client_app WHERE id = $1 AND client_id = 'herald-mcp'",
        )
        .bind(mcp_app_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();
        assert_eq!(count, 1, "the built-in MCP client must survive the delete");

        let create_request = Request::builder()
            .method("POST")
            .uri("/api/client".to_string())
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {}", admin_token))
            .body(Body::from(
                json!({
                    "clientId": "mcp-deletable-normal-app",
                    "name": "MCP Deletable Normal App",
                    "redirectUris": ["https://deletable-mcp-app.com/callback"]
                })
                .to_string(),
            ))
            .unwrap();
        let create_response = app.clone().oneshot(create_request).await.unwrap();
        assert_eq!(create_response.status(), 201);
        let created: serde_json::Value = response_json(create_response).await;
        let normal_app_id = created["id"].as_str().unwrap();

        let delete_normal = Request::builder()
            .method("DELETE")
            .uri(format!("/api/client/{}", normal_app_id))
            .header("authorization", format!("Bearer {}", admin_token))
            .body(Body::empty())
            .unwrap();
        let delete_response = app.oneshot(delete_normal).await.unwrap();
        assert_eq!(
            delete_response.status(),
            204,
            "an ordinary app stays deletable"
        );
    }

    /// 内置 MCP 客户端只接受 enabled 开关（改 name/redirectUris 是 400 固定文案）；enable→disable 落库且递增 mcp_token_generation，幂等 enable 200，白名单始终未改。
    /// 400 固定文案；从禁用 seed 先 opt-in enable，disable 落库且递增
    #[test_context(ClientAppTestContext)]
    #[tokio::test]
    async fn test_update_builtin_mcp_client_only_allows_enabled_toggle(
        ctx: &mut ClientAppTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        let admin_token = setup_admin_session(ctx, "mcp-update-protection@test.com").await;
        let mcp_app_id = ensure_mcp_client_seeded(ctx).await;

        let update = |body: serde_json::Value| {
            let app = app.clone();
            let token = admin_token.clone();
            let id = mcp_app_id.to_string();
            async move {
                let request = Request::builder()
                    .method("PUT")
                    .uri(format!("/api/client/{}", id))
                    .header("content-type", "application/json")
                    .header("authorization", format!("Bearer {}", token))
                    .body(Body::from(body.to_string()))
                    .unwrap();
                app.oneshot(request).await.unwrap()
            }
        };

        for body in [
            json!({ "name": "Renamed MCP" }),
            json!({ "redirectUris": ["https://evil.example/callback"] }),
            json!({ "regenerateSecret": true }),
        ] {
            let response = update(body).await;
            assert_eq!(
                response.status(),
                400,
                "non-enabled fields must be rejected on the built-in MCP client"
            );
            let error: serde_json::Value = response_json(response).await;
            assert_eq!(
                error["message"].as_str(),
                Some("Built-in MCP client only supports enabled updates"),
                "the protection message is the admin-UI contract"
            );
        }

        // seed 默认禁用；先走管理员 opt-in 的 enable，后续 disable 断言才有真实的 true→false 转换可覆盖。
        let response = update(json!({ "enabled": true })).await;
        assert_eq!(
            response.status(),
            200,
            "the admin opt-in enable must be accepted"
        );

        let response = update(json!({ "enabled": false })).await;
        assert_eq!(
            response.status(),
            200,
            "the enabled toggle must be accepted"
        );
        let row = sqlx::query(
            "SELECT enabled, mcp_token_generation, redirect_uris FROM client_app WHERE id = $1",
        )
        .bind(mcp_app_id)
        .fetch_one(&ctx.app_state.pool)
        .await
        .unwrap();
        assert!(!row.get::<bool, _>("enabled"), "disable must persist");
        assert!(
            row.get::<i64, _>("mcp_token_generation") >= 1,
            "disable must bump the MCP token generation (DEC-006 anti-revival)"
        );
        let redirect_uris: serde_json::Value = row.get("redirect_uris");
        assert_eq!(
            redirect_uris
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|v| v.as_str())
                .collect::<std::collections::BTreeSet<_>>(),
            MCP_LOOPBACK_REDIRECT_TEMPLATES
                .into_iter()
                .collect::<std::collections::BTreeSet<_>>(),
            "the loopback whitelist must be untouched by the toggle"
        );
        let generation_after_disable: i64 =
            sqlx::query_scalar("SELECT mcp_token_generation FROM client_app WHERE id = $1")
                .bind(mcp_app_id)
                .fetch_one(&ctx.app_state.pool)
                .await
                .unwrap();

        let response = update(json!({ "enabled": true })).await;
        assert_eq!(response.status(), 200, "re-enable must be accepted");
        let enabled: bool = sqlx::query_scalar("SELECT enabled FROM client_app WHERE id = $1")
            .bind(mcp_app_id)
            .fetch_one(&ctx.app_state.pool)
            .await
            .unwrap();
        assert!(enabled, "re-enable must persist");

        let response = update(json!({ "enabled": true })).await;
        assert_eq!(
            response.status(),
            200,
            "a same-value enabled update is idempotent"
        );
        let generation_final: i64 =
            sqlx::query_scalar("SELECT mcp_token_generation FROM client_app WHERE id = $1")
                .bind(mcp_app_id)
                .fetch_one(&ctx.app_state.pool)
                .await
                .unwrap();
        assert_eq!(
            generation_final, generation_after_disable,
            "re-enable (and same-value repeats) must never bump or reset the generation"
        );
    }

    /// 无 clients.manage 权限 disable 内置 MCP 客户端 → 403 且零副作用（enabled/generation 不变）：拒绝必须发生在任何持久化之前。
    #[test_context(ClientAppTestContext)]
    #[tokio::test]
    async fn test_disable_builtin_mcp_client_requires_clients_manage_permission(
        ctx: &mut ClientAppTestContext,
    ) {
        let app = ctx.create_unified_test_router();
        // 先到"管理员已 opt-in"状态，让零副作用断言钉住的是启用态不被越权改动，而非 seed 初始值。
        let mcp_app_id = ensure_mcp_client_enabled(ctx).await;

        let (unprivileged_token, _user_id) =
            create_admin_session_with_user(ctx, "mcp-no-manage-permission@test.com", 1800).await;

        let request = Request::builder()
            .method("PUT")
            .uri(format!("/api/client/{}", mcp_app_id))
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {}", unprivileged_token))
            .body(Body::from(json!({ "enabled": false }).to_string()))
            .unwrap();
        let response = app.oneshot(request).await.unwrap();
        assert_eq!(
            response.status(),
            403,
            "a user without clients.manage must not disable the MCP client"
        );

        let row = sqlx::query("SELECT enabled, mcp_token_generation FROM client_app WHERE id = $1")
            .bind(mcp_app_id)
            .fetch_one(&ctx.app_state.pool)
            .await
            .unwrap();
        assert!(
            row.get::<bool, _>("enabled"),
            "the rejected disable must leave the client enabled (zero side effects)"
        );
        assert_eq!(
            row.get::<i64, _>("mcp_token_generation"),
            0,
            "the rejected disable must not bump the generation"
        );
    }
}
