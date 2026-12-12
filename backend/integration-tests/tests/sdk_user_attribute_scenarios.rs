// Test the SDK user-attribute surface (get_user_attributes /
// set_user_attributes) against the real API. Covers US-UA-003: read
// returns every declared attribute regardless of thirdPartyVisible
// (permission face, DEC-user-attributes-006), merge round-trip,
// undeclared-name loud rejection, required clear rejection, the
// users.manage write gate, and cross-realm isolation.

use herald_core::domain::authorization::permission_service::PermissionService;
use herald_core::domain::client_api_keys::services::ClientApiKeyService;
use herald_sdk::{
    Client, CreateUserSdkRequest, Error, SetUserAttributesRequest, UserAttributeValue,
};
use herald_test_support::SchemaTestContext;
use sqlx::query;
use std::collections::BTreeMap;
use test_context::test_context;
use uuid::Uuid;

// Helpers are local copies per the sdk_* file convention — no shared
// module.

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

/// Seed one attribute definition.
#[allow(clippy::too_many_arguments)]
async fn declare_attribute(
    ctx: &SchemaTestContext,
    realm_id: &str,
    name: &str,
    value_type: &str,
    enum_options: Option<Vec<String>>,
    multi_value: bool,
    required: bool,
    third_party_visible: bool,
) {
    query(
        r#"
        INSERT INTO user_attribute_definition
            (realm_id, name, display_name, value_type, required, max_length,
             enum_options, regex, multi_value, self_editable, third_party_visible)
        VALUES ($1, $2, $3, $4, $5, NULL, $6, NULL, $7, false, $8)
        "#,
    )
    .bind(realm_id)
    .bind(name)
    .bind(name)
    .bind(value_type)
    .bind(required)
    .bind(&enum_options)
    .bind(multi_value)
    .bind(third_party_visible)
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to seed attribute definition");
}

async fn create_sdk_user(client: &Client, realm_id: &str) -> herald_sdk::UserInfo {
    client
        .create_user(
            realm_id,
            CreateUserSdkRequest {
                email: format!("ua-sdk-{}@test.com", Uuid::now_v7()),
                password: "Password123!".to_string(),
                nickname: None,
            },
        )
        .await
        .expect("SDK user creation must succeed")
}

fn payload(entries: &[(&str, UserAttributeValue)]) -> SetUserAttributesRequest {
    let mut attributes = BTreeMap::new();
    for (name, value) in entries {
        attributes.insert(name.to_string(), value.clone());
    }
    SetUserAttributesRequest { attributes }
}

// User Story: US-UA-003 场景 1 + 2
// Covers: merge write + read-back round trip; omitted keys stay untouched
// (merge semantics: 'level' stays unset).
//
// WHY: the SDK is the merge contract's most programmatic consumer — a
// partial update that erased unmentioned keys would destroy data on every
// integration that "just updates one field".
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_sdk_user_attributes_roundtrip(ctx: &mut SchemaTestContext) {
    let (api_key, _key_id, realm) = setup_api_key_with_permissions(
        ctx,
        &ctx._realm_id,
        &ctx._client_id,
        &[("users", "view"), ("users", "manage")],
    )
    .await;

    declare_attribute(
        ctx,
        &realm,
        "plan",
        "string",
        Some(vec!["free".into(), "pro".into()]),
        false,
        false,
        false,
    )
    .await;
    declare_attribute(ctx, &realm, "tags", "string", None, true, false, false).await;
    declare_attribute(ctx, &realm, "level", "string", None, false, false, false).await;

    let (base_url, handle) = start_test_server(ctx).await;
    let client = Client::new(base_url, api_key, None);
    let user = create_sdk_user(&client, &realm).await;

    // Merge-write plan + tags; 'level' stays untouched.
    let written = client
        .set_user_attributes(
            &realm,
            &user.id,
            payload(&[
                ("plan", UserAttributeValue::Single("pro".into())),
                (
                    "tags",
                    UserAttributeValue::Multiple(vec!["vip".into(), "beta".into()]),
                ),
            ]),
        )
        .await
        .expect("merge write must succeed");

    fn find<'a>(
        attrs: &'a herald_sdk::UserAttributes,
        name: &str,
    ) -> &'a herald_sdk::UserAttributeEntry {
        attrs
            .attributes
            .iter()
            .find(|a| a.name == name)
            .unwrap_or_else(|| panic!("attribute {name} missing"))
    }
    assert_eq!(find(&written, "plan").values, vec!["pro".to_string()]);
    assert_eq!(
        find(&written, "tags").values,
        vec!["vip".to_string(), "beta".to_string()]
    );
    assert_eq!(find(&written, "level").values, Vec::<String>::new());

    // GET agrees with the write response.
    let read = client
        .get_user_attributes(&realm, &user.id)
        .await
        .expect("read must succeed");
    assert_eq!(find(&read, "plan").values, vec!["pro".to_string()]);
    assert_eq!(
        find(&read, "tags").values,
        vec!["vip".to_string(), "beta".to_string()]
    );
    assert_eq!(find(&read, "level").values, Vec::<String>::new());

    handle.abort();
}

// User Story: US-UA-003 场景 1 (DEC-user-attributes-006)
// Covers: a view-only key reads an attribute declared NOT third-party
// visible — the SDK read is a permission-granted surface, the visibility
// flag never filters it.
//
// WHY: confusing the passive-exposure face (OIDC claims) with the
// permission face here would silently hide data integrations paid for
// with users.view — the exact DEC-006 confusion.
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_sdk_user_attributes_read_all_declared(ctx: &mut SchemaTestContext) {
    // Manage key seeds; view-only key reads.
    let (manage_key, _m, realm) = setup_api_key_with_permissions(
        ctx,
        &ctx._realm_id,
        &ctx._client_id,
        &[("users", "view"), ("users", "manage")],
    )
    .await;
    let (view_key, _v, _) =
        setup_api_key_with_permissions(ctx, &ctx._realm_id, &ctx._client_id, &[("users", "view")])
            .await;

    declare_attribute(
        ctx,
        &realm,
        "internal_score",
        "string",
        None,
        false,
        false,
        false,
    )
    .await;

    let (base_url, handle) = start_test_server(ctx).await;
    let manage_client = Client::new(base_url.clone(), manage_key, None);
    let user = create_sdk_user(&manage_client, &realm).await;
    manage_client
        .set_user_attributes(
            &realm,
            &user.id,
            payload(&[("internal_score", UserAttributeValue::Single("42".into()))]),
        )
        .await
        .expect("seed write must succeed");

    let view_client = Client::new(base_url, view_key, None);
    let read = view_client
        .get_user_attributes(&realm, &user.id)
        .await
        .expect("view-only key reads attributes");
    let entry = read
        .attributes
        .iter()
        .find(|a| a.name == "internal_score")
        .expect("not-third-party-visible attribute must be readable");
    assert_eq!(entry.values, vec!["42".to_string()]);
    assert!(!entry.third_party_visible);

    handle.abort();
}

// User Story: US-UA-003 (权限)
// Covers: a view-only key cannot write (Error::Forbidden).
//
// WHY: the write gate must be users.manage — a read grant widening into
// attribute writes would break the RBAC contract integrations rely on.
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_sdk_user_attributes_write_requires_users_manage(
    ctx: &mut SchemaTestContext,
) {
    // The target user is created through a manage-capable key; the
    // write attempt itself runs with the view-only key.
    let (manage_key, _m, realm) = setup_api_key_with_permissions(
        ctx,
        &ctx._realm_id,
        &ctx._client_id,
        &[("users", "view"), ("users", "manage")],
    )
    .await;
    let (view_key, _key_id, _) =
        setup_api_key_with_permissions(ctx, &ctx._realm_id, &ctx._client_id, &[("users", "view")])
            .await;
    declare_attribute(
        ctx,
        &realm,
        "plan",
        "string",
        Some(vec!["free".into()]),
        false,
        false,
        false,
    )
    .await;

    let (base_url, handle) = start_test_server(ctx).await;
    let client = Client::new(base_url.clone(), manage_key, None);
    let user = create_sdk_user(&client, &realm).await;

    let write_client = Client::new(base_url, view_key, None);
    let result = write_client
        .set_user_attributes(
            &realm,
            &user.id,
            payload(&[("plan", UserAttributeValue::Single("free".into()))]),
        )
        .await;
    assert!(
        matches!(result, Err(Error::Forbidden(_))),
        "view-only key must not write: {:?}",
        result.err().map(|e| e.to_string())
    );

    handle.abort();
}

// User Story: US-UA-003 场景 3 (DEC-user-attributes-001)
// Covers: writing an undeclared attribute rejects with the 400 raw-body
// error that NAMES the attribute — never a fake success, never dropped.
//
// WHY: loud rejection is the whole reason the declarative model exists
// (the Keycloak silent-drop failure mode); the SDK's passthrough is the
// contract's carrier.
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_sdk_user_attributes_undeclared_rejected(ctx: &mut SchemaTestContext) {
    let (api_key, _key_id, realm) = setup_api_key_with_permissions(
        ctx,
        &ctx._realm_id,
        &ctx._client_id,
        &[("users", "view"), ("users", "manage")],
    )
    .await;

    let (base_url, handle) = start_test_server(ctx).await;
    let client = Client::new(base_url, api_key, None);
    let user = create_sdk_user(&client, &realm).await;

    let result = client
        .set_user_attributes(
            &realm,
            &user.id,
            payload(&[("internal", UserAttributeValue::Single("99".into()))]),
        )
        .await;
    match result {
        Err(Error::ApiError { status, message }) => {
            assert_eq!(status, 400);
            assert!(
                message.contains("internal") && message.contains("attribute_undeclared"),
                "the raw body must name the attribute and carry the code: {message}"
            );
        }
        other => panic!("expected 400 ApiError, got {:?}", other.map(|_| ())),
    }

    handle.abort();
}

// User Story: DEC-user-attributes-007 (via PRD §4.1)
// Covers: clearing a required attribute rejects with 400
// attribute_validation_failed in the raw body.
//
// WHY: "required = writes must not clear" is the boundary that keeps a
// required attribute's data meaningful without forcing every user to
// hold one.
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_sdk_user_attributes_required_clear_rejected(ctx: &mut SchemaTestContext) {
    let (api_key, _key_id, realm) = setup_api_key_with_permissions(
        ctx,
        &ctx._realm_id,
        &ctx._client_id,
        &[("users", "view"), ("users", "manage")],
    )
    .await;

    declare_attribute(ctx, &realm, "level", "string", None, false, true, false).await;

    let (base_url, handle) = start_test_server(ctx).await;
    let client = Client::new(base_url, api_key, None);
    let user = create_sdk_user(&client, &realm).await;

    // Set the required value, then try to clear it.
    client
        .set_user_attributes(
            &realm,
            &user.id,
            payload(&[("level", UserAttributeValue::Single("5".into()))]),
        )
        .await
        .expect("setting the required attribute must succeed");

    let result = client
        .set_user_attributes(
            &realm,
            &user.id,
            payload(&[("level", UserAttributeValue::Clear)]),
        )
        .await;
    match result {
        Err(Error::ApiError { status, message }) => {
            assert_eq!(status, 400);
            assert!(
                message.contains("attribute_validation_failed"),
                "the raw body must carry the validation code: {message}"
            );
        }
        other => panic!("expected 400 ApiError, got {:?}", other.map(|_| ())),
    }

    handle.abort();
}

// User Story: US-UA-003 (Realm 隔离，US-TP-013 场景 5 同口径)
// Covers: a key of realm A targeting realm B's attribute path is 403
// Forbidden — cross-realm attribute access is structurally impossible.
//
// WHY: the ext attribute face must not become a cross-tenant probe: the
// realm membership gate runs before any attribute data is read.
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_sdk_user_attributes_cross_realm_forbidden(ctx: &mut SchemaTestContext) {
    let other_realm_id = format!("realm-b-{}", Uuid::now_v7());
    query("INSERT INTO realm (id, name) VALUES ($1, 'Other Realm')")
        .bind(&other_realm_id)
        .execute(&ctx.app_state.pool)
        .await
        .expect("Failed to create second realm");

    let (api_key, _key_id, realm) = setup_api_key_with_permissions(
        ctx,
        &ctx._realm_id,
        &ctx._client_id,
        &[("users", "view"), ("users", "manage")],
    )
    .await;

    let (base_url, handle) = start_test_server(ctx).await;
    let client = Client::new(base_url.clone(), api_key, None);
    let user = create_sdk_user(&client, &realm).await;

    // Cross-realm read and write both reject with Forbidden.
    let read = client.get_user_attributes(&other_realm_id, &user.id).await;
    assert!(matches!(read, Err(Error::Forbidden(_))));

    let write = client
        .set_user_attributes(
            &other_realm_id,
            &user.id,
            payload(&[("any", UserAttributeValue::Single("x".into()))]),
        )
        .await;
    assert!(matches!(write, Err(Error::Forbidden(_))));

    handle.abort();
}
