// US-TP-012
use herald_core::domain::authorization::permission_service::PermissionService;
use herald_core::domain::client_api_keys::services::ClientApiKeyService;
use herald_sdk::{AdminUserSdkInput, Client, CreateRealmSdkRequest, Error};
use herald_test_support::SchemaTestContext;
use sqlx::query;
use test_context::test_context;
use uuid::Uuid;

async fn setup_api_key_with_permissions(
    ctx: &SchemaTestContext,
    realm_id: &str,
    client_id: &str,
    permissions: &[(&str, &str)],
) -> (String, String, String) {
    let role_id = Uuid::now_v7();
    query(
        "INSERT INTO roles (id, name, realm_id, client_id, is_builtin)
         VALUES ($1, $2, $3, $4, false)",
    )
    .bind(role_id)
    .bind(format!("test-role-{}", Uuid::now_v7()))
    .bind(realm_id)
    .bind(client_id)
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to create role");

    for (resource, action) in permissions {
        query(
            "INSERT INTO role_policies (id, role_id, realm_id, resource, action)
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(Uuid::now_v7())
        .bind(role_id)
        .bind(realm_id)
        .bind(resource)
        .bind(action)
        .execute(&ctx.app_state.pool)
        .await
        .expect("Failed to insert role policy");
    }

    let api_key_id = Uuid::now_v7();
    let api_key_plaintext = ClientApiKeyService::generate_api_key();
    let api_key_hash = ClientApiKeyService::hash_api_key(&api_key_plaintext);

    query(
        "INSERT INTO client_api_keys (id, name, api_key_hash, realm_id, client_app_id, enabled, expires_at, created_at, last_used_at)
         VALUES ($1, $2, $3, $4, NULL, true, NULL, NOW(), NULL)",
    )
    .bind(api_key_id)
    .bind(format!("test-key-{}", Uuid::now_v7()))
    .bind(&api_key_hash)
    .bind(realm_id)
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to create API key");

    query(
        "INSERT INTO user_roles (id, user_id, role_id, realm_id, client_id, principal_type, principal_id)
         VALUES ($1, $2, $3, $4, $5, 'api_key', $2::text)",
    )
    .bind(api_key_id)
    .bind(api_key_id)
    .bind(role_id)
    .bind(realm_id)
    .bind(client_id)
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to bind role to API key principal");

    let _ = ctx
        .app_state
        .permission_checker
        .invalidate_user_role_cache(realm_id, &api_key_id.to_string())
        .await;

    (
        api_key_plaintext,
        api_key_id.to_string(),
        realm_id.to_string(),
    )
}

/// The template schema has no "admin" realm row, but the ext API checks
/// against the literal "admin".
async fn ensure_admin_realm(ctx: &SchemaTestContext) {
    query("INSERT INTO realm (id, name) VALUES ('admin', 'Admin') ON CONFLICT (id) DO NOTHING")
        .execute(&ctx.app_state.pool)
        .await
        .expect("Failed to ensure admin realm");
}

fn make_second_realm_id() -> String {
    format!("realm-b-{}", Uuid::now_v7())
}

async fn start_test_server(ctx: &SchemaTestContext) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base_url = format!("http://{}", addr);

    let router = ctx.create_unified_test_router();
    let handle = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });

    (base_url, handle)
}

// US-TP-012 Scenario 1

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_sdk_realm_create_success(ctx: &mut SchemaTestContext) {
    ensure_admin_realm(ctx).await;

    let (api_key, _key_id, _realm) =
        setup_api_key_with_permissions(ctx, "admin", &ctx._client_id, &[("realm", "manage")]).await;

    let (base_url, handle) = start_test_server(ctx).await;
    let client = Client::new(base_url, api_key, None);

    let request = CreateRealmSdkRequest {
        name: "test-realm-scenario".to_string(),
        description: Some("Created by scenario test".to_string()),
        admin_user: AdminUserSdkInput {
            email: "realm-admin-scenario@test.com".to_string(),
            password: "password123".to_string(),
        },
    };

    let result = client.create_realm(request).await;

    if let Err(e) = &result {
        eprintln!("create_realm error: {:?}", e);
    }
    assert!(
        result.is_ok(),
        "create_realm should succeed: {:?}",
        result.err()
    );
    let realm = result.unwrap();
    assert_eq!(realm.name, "test-realm-scenario");
    assert!(!realm.id.is_empty(), "Realm ID should be populated");

    handle.abort();
}

// US-TP-012 Scenario 4

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_sdk_realm_create_forbidden(ctx: &mut SchemaTestContext) {
    ensure_admin_realm(ctx).await;

    // Subcase A: non-admin realm key.
    let (api_key_non_admin, _, _) = setup_api_key_with_permissions(
        ctx,
        &ctx._realm_id,
        &ctx._client_id,
        &[("realm", "manage")],
    )
    .await;

    let (base_url_a, handle_a) = start_test_server(ctx).await;
    let client_a = Client::new(base_url_a, api_key_non_admin, None);

    let request = CreateRealmSdkRequest {
        name: "forbidden-realm-a".to_string(),
        description: None,
        admin_user: AdminUserSdkInput {
            email: "forbidden-a@test.com".to_string(),
            password: "password123".to_string(),
        },
    };

    let result_a = client_a.create_realm(request).await;

    assert!(result_a.is_err(), "Non-admin realm key should be forbidden");
    match result_a.unwrap_err() {
        Error::Forbidden(_) => {}
        other => panic!("Expected Forbidden, got: {:?}", other),
    }

    handle_a.abort();

    // Subcase B: admin-realm key without realm:create.
    let (api_key_no_create, _, _) =
        setup_api_key_with_permissions(ctx, "admin", &ctx._client_id, &[("realm", "view")]).await;

    let (base_url_b, handle_b) = start_test_server(ctx).await;
    let client_b = Client::new(base_url_b, api_key_no_create, None);

    let request = CreateRealmSdkRequest {
        name: "forbidden-realm-b".to_string(),
        description: None,
        admin_user: AdminUserSdkInput {
            email: "forbidden-b@test.com".to_string(),
            password: "password123".to_string(),
        },
    };

    let result_b = client_b.create_realm(request).await;

    assert!(
        result_b.is_err(),
        "Admin realm key without realm:create should be forbidden"
    );
    match result_b.unwrap_err() {
        Error::Forbidden(_) => {}
        other => panic!("Expected Forbidden, got: {:?}", other),
    }

    handle_b.abort();
}

// US-TP-012 Scenario 4 (validation)

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_sdk_realm_create_validation_error(ctx: &mut SchemaTestContext) {
    ensure_admin_realm(ctx).await;

    let (api_key, _, _) =
        setup_api_key_with_permissions(ctx, "admin", &ctx._client_id, &[("realm", "manage")]).await;

    let (base_url, handle) = start_test_server(ctx).await;
    let client = Client::new(base_url, api_key, None);

    let request = CreateRealmSdkRequest {
        name: "ab".to_string(), // too short, min is 3
        description: None,
        admin_user: AdminUserSdkInput {
            email: "validation@test.com".to_string(),
            password: "password123".to_string(),
        },
    };

    let result = client.create_realm(request).await;

    assert!(result.is_err(), "Short name should return validation error");
    match result.unwrap_err() {
        Error::ApiError { status, message } => {
            assert_eq!(
                status, 400,
                "Expected 400 status, got {}: {}",
                status, message
            );
        }
        other => panic!("Expected ApiError with 400, got: {:?}", other),
    }

    handle.abort();
}

// US-TP-012 Scenario 2

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_sdk_realm_list_admin(ctx: &mut SchemaTestContext) {
    ensure_admin_realm(ctx).await;

    let (api_key, _, _) =
        setup_api_key_with_permissions(ctx, "admin", &ctx._client_id, &[("realm", "view")]).await;

    let (base_url, handle) = start_test_server(ctx).await;
    let client = Client::new(base_url, api_key, None);

    let result = client.list_realms().await;

    if let Err(e) = &result {
        eprintln!("list_realms error: {:?}", e);
    }
    assert!(
        result.is_ok(),
        "list_realms should succeed: {:?}",
        result.err()
    );
    let realms = result.unwrap();
    assert!(
        realms.len() >= 2,
        "Admin should see at least 2 realms, got {}",
        realms.len()
    );

    handle.abort();
}

// US-TP-012 Scenario 2

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_sdk_realm_list_non_admin_own_only(ctx: &mut SchemaTestContext) {
    ensure_admin_realm(ctx).await;

    let (api_key, _, _) =
        setup_api_key_with_permissions(ctx, &ctx._realm_id, &ctx._client_id, &[("realm", "view")])
            .await;

    let (base_url, handle) = start_test_server(ctx).await;
    let client = Client::new(base_url, api_key, None);

    let result = client.list_realms().await;

    if let Err(e) = &result {
        eprintln!("list_realms error: {:?}", e);
    }
    assert!(
        result.is_ok(),
        "list_realms should succeed: {:?}",
        result.err()
    );
    let realms = result.unwrap();
    assert_eq!(
        realms.len(),
        1,
        "Non-admin should see exactly 1 realm (own), got {}",
        realms.len()
    );
    assert_eq!(
        realms[0].id, ctx._realm_id,
        "The visible realm should be the API key's own realm"
    );

    handle.abort();
}

// US-TP-012 Scenario 3

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_sdk_realm_detail_success(ctx: &mut SchemaTestContext) {
    let (api_key, _, _) =
        setup_api_key_with_permissions(ctx, &ctx._realm_id, &ctx._client_id, &[("realm", "view")])
            .await;

    let (base_url, handle) = start_test_server(ctx).await;
    let client = Client::new(base_url, api_key, None);

    let result = client.get_realm(&ctx._realm_id).await;

    if let Err(e) = &result {
        eprintln!("get_realm error: {:?}", e);
    }
    assert!(
        result.is_ok(),
        "get_realm should succeed: {:?}",
        result.err()
    );
    let realm = result.unwrap();
    assert_eq!(realm.id, ctx._realm_id);
    assert!(!realm.name.is_empty(), "Realm name should be populated");

    handle.abort();
}

// US-TP-012 Scenario 4

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_sdk_realm_detail_cross_realm_forbidden(ctx: &mut SchemaTestContext) {
    let other_realm_id = make_second_realm_id();
    query("INSERT INTO realm (id, name) VALUES ($1, 'Other Realm')")
        .bind(&other_realm_id)
        .execute(&ctx.app_state.pool)
        .await
        .expect("Failed to create second realm");

    let (api_key, _, _) =
        setup_api_key_with_permissions(ctx, &ctx._realm_id, &ctx._client_id, &[("realm", "view")])
            .await;

    let (base_url, handle) = start_test_server(ctx).await;
    let client = Client::new(base_url, api_key, None);

    let result = client.get_realm(&other_realm_id).await;

    assert!(result.is_err(), "Cross-realm access should be forbidden");
    match result.unwrap_err() {
        Error::Forbidden(_) => {}
        other => panic!("Expected Forbidden, got: {:?}", other),
    }

    handle.abort();
}

// US-TP-012 Scenario 5: the membership check runs before any existence
// lookup — a 404 would leak realm existence to foreign-realm callers, so any
// realm outside the caller's own is 403.

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_sdk_realm_detail_not_found(ctx: &mut SchemaTestContext) {
    ensure_admin_realm(ctx).await;

    let (api_key, _, _) =
        setup_api_key_with_permissions(ctx, "admin", &ctx._client_id, &[("realm", "manage")]).await;

    let (base_url, handle) = start_test_server(ctx).await;
    let client = Client::new(base_url, api_key, None);

    let nonexistent_id = Uuid::now_v7().to_string();
    let result = client.get_realm(&nonexistent_id).await;

    assert!(result.is_err(), "Non-existent realm should return error");
    match result.unwrap_err() {
        Error::Forbidden(_) => {}
        other => panic!("Expected Forbidden, got: {:?}", other),
    }

    handle.abort();
}

// US-TP-012 (cross-cutting)

#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_sdk_realm_unauthenticated(ctx: &mut SchemaTestContext) {
    let (base_url, handle) = start_test_server(ctx).await;
    let client = Client::new(base_url, "invalid-nonexistent-key".to_string(), None);

    let result = client.list_realms().await;

    assert!(result.is_err(), "Invalid API key should return error");
    match result.unwrap_err() {
        Error::Unauthorized(_) => {}
        other => panic!("Expected Unauthorized, got: {:?}", other),
    }

    handle.abort();
}
