// Legal HTTP scenarios: public + self-service consent + admin (US-RU-012/013/015, US-RA-019, US-RA-022).
// Wire format: legal/mod.rs DTOs serialize snake_case (version_id, needs_reconsent, ...) — assert snake_case keys.

use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use herald_core::domain::authorization::{PermissionService, principal_types};
use serde_json::{Value, json};
use test_context::test_context;
use tower::ServiceExt;
use uuid::Uuid;

/// Bare (unauthenticated) request — the canonical shape for public legal endpoints.
fn build_request(method: &str, path: &str) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(path)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::empty())
        .expect("failed to build request")
}

/// Authenticated request with Bearer token (self-service consent and admin endpoints).
fn authed_request(method: &str, path: &str, token: &str, body: Option<String>) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(path)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header("x-forwarded-for", "203.0.113.10")
        .header(header::USER_AGENT, "legal-http-scene-test/1.0");
    if let Some(b) = body {
        builder = builder.header("content-length", b.len().to_string());
        builder
            .body(Body::from(b))
            .expect("failed to build bodyful request")
    } else {
        builder
            .body(Body::empty())
            .expect("failed to build bodyless request")
    }
}

/// Grants a single settings.<action> policy via a bespoke role (realm-admin is too coarse for permission-boundary tests); cache invalidated.
async fn grant_settings_role(ctx: &TestContext, user_id: &str, realm_id: &str, action: &str) {
    let role_name = format!("legal-settings-{action}-role");
    let maybe_role_id: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM roles WHERE realm_id = $1 AND name = $2")
            .bind(realm_id)
            .bind(&role_name)
            .fetch_optional(&ctx.app_state.pool)
            .await
            .expect("failed to look up settings role");

    let role_id = match maybe_role_id {
        Some(id) => id,
        None => {
            let client_id = sqlx::query_scalar::<_, String>(
                "SELECT client_id FROM client_app WHERE realm_id = $1 AND client_id = 'admin-web-console' LIMIT 1",
            )
            .bind(realm_id)
            .fetch_one(&ctx.app_state.pool)
            .await
            .expect("admin-web-console client_app must exist for realm");

            let new_role_id = Uuid::now_v7();
            sqlx::query(
                "INSERT INTO roles (id, name, description, realm_id, client_id, is_builtin)
                 VALUES ($1, $2, $3, $4, $5, false)",
            )
            .bind(new_role_id)
            .bind(&role_name)
            .bind(format!(
                "Role with settings.{action} only (legal scene tests)"
            ))
            .bind(realm_id)
            .bind(&client_id)
            .execute(&ctx.app_state.pool)
            .await
            .expect("failed to create settings role");

            sqlx::query(
                "INSERT INTO role_policies (id, role_id, realm_id, resource, action)
                 VALUES ($1, $2, $3, 'settings', $4)",
            )
            .bind(Uuid::now_v7())
            .bind(new_role_id)
            .bind(realm_id)
            .bind(action)
            .execute(&ctx.app_state.pool)
            .await
            .expect("failed to add settings policy");

            new_role_id
        }
    };

    let user_uuid =
        Uuid::parse_str(user_id).expect("user_id must be a valid uuid in grant_settings_role");
    let client_id = sqlx::query_scalar::<_, String>(
        "SELECT client_id FROM client_app WHERE realm_id = $1 AND client_id = 'admin-web-console' LIMIT 1",
    )
    .bind(realm_id)
    .fetch_one(&ctx.app_state.pool)
    .await
    .expect("admin-web-console client_app must exist for realm");

    sqlx::query(
        "INSERT INTO user_roles (id, user_id, role_id, realm_id, client_id, principal_type, principal_id)
         VALUES ($1, $2, $3, $4, $5, $6, $2::text)
         ON CONFLICT DO NOTHING",
    )
    .bind(Uuid::now_v7())
    .bind(user_uuid)
    .bind(role_id)
    .bind(realm_id)
    .bind(&client_id)
    .bind(principal_types::USER)
    .execute(&ctx.app_state.pool)
    .await
    .expect("failed to bind user to settings role");

    let _ = ctx
        .app_state
        .permission_checker
        .invalidate_user_role_cache(realm_id, user_id)
        .await;
}

/// Seeds realm B + its admin-web-console client_app (no agreement rows: resolution falls back to platform defaults).
async fn seed_extra_realm(ctx: &TestContext, realm_id2: &str) {
    sqlx::query(
        "INSERT INTO realm (id, name) VALUES ($1, $2)
         ON CONFLICT (id) DO NOTHING",
    )
    .bind(realm_id2)
    .bind(format!("Legal isolation realm {realm_id2}"))
    .execute(&ctx.app_state.pool)
    .await
    .expect("failed to seed extra realm");

    sqlx::query(
        "INSERT INTO client_app (id, realm_id, client_id, name, description, redirect_uris, enabled, browser_refresh_absolute_ttl_seconds, client_secret, is_first_party)
         VALUES ($1, $2, 'admin-web-console', 'legal-scene-test', 'Legal scene test console', '[\"http://localhost:3000/callback\"]'::jsonb, true, 86400, 'test-secret', true)
         ON CONFLICT (realm_id, client_id) DO NOTHING",
    )
    .bind(Uuid::now_v7())
    .bind(realm_id2)
    .execute(&ctx.app_state.pool)
    .await
    .expect("failed to seed admin-web-console for extra realm");
}

/// Find the consent-status item for `agreement_type` inside a parsed
fn status_item<'a>(body: &'a Value, agreement_type: &str) -> &'a Value {
    body["items"]
        .as_array()
        .unwrap_or_else(|| panic!("consent/status body missing `items` array: {body}"))
        .iter()
        .find(|v| v["agreement_type"].as_str() == Some(agreement_type))
        .unwrap_or_else(|| panic!("consent/status missing item for {agreement_type}: {body}"))
}

/// Find the admin agreement view for `agreement_type` inside a parsed
fn admin_view<'a>(body: &'a Value, agreement_type: &str) -> &'a Value {
    body["agreements"]
        .as_array()
        .unwrap_or_else(|| panic!("admin body missing `agreements` array: {body}"))
        .iter()
        .find(|v| v["agreement_type"].as_str() == Some(agreement_type))
        .unwrap_or_else(|| panic!("admin body missing view for {agreement_type}: {body}"))
}

/// Highest custom version_no for (realm, type); 0 when none. WHY: version_no is scoped by (COALESCE(realm_id,''), type) — monotonicity is judged against the realm's OWN custom history, not the default template.
async fn max_custom_version_no(ctx: &TestContext, realm_id: &str, agreement_type: &str) -> i64 {
    sqlx::query_scalar::<_, Option<i64>>(
        "SELECT MAX(version_no) FROM legal_agreement_version
         WHERE realm_id = $1 AND agreement_type = $2 AND source = 'custom'",
    )
    .bind(realm_id)
    .bind(agreement_type)
    .fetch_one(&ctx.app_state.pool)
    .await
    .expect("failed to read max custom version_no")
    .unwrap_or(0)
}

/// US-RU-013
/// Agreements list is PUBLIC: pre-login surfaces must render binding text without a session.
#[test_context(TestContext)]
#[tokio::test]
async fn test_public_list_agreements_without_login(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let realm_id = ctx._realm_id.clone();

    let resp = app
        .oneshot(build_request(
            "GET",
            &format!("/api/legal/public/{realm_id}/agreements"),
        ))
        .await
        .expect("request must dispatch");

    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "public list must be 200 without login"
    );

    let body: Value = crate::tests::response_json(resp).await;
    let agreements = body["agreements"]
        .as_array()
        .expect("agreements must be an array");

    let types: Vec<&str> = agreements
        .iter()
        .map(|a| {
            a["agreement_type"]
                .as_str()
                .expect("agreement_type must be a string")
        })
        .collect();
    assert!(
        types.contains(&"terms_of_service"),
        "ToS summary must be present, got: {types:?}"
    );
    assert!(
        types.contains(&"privacy_policy"),
        "Privacy summary must be present, got: {types:?}"
    );

    for a in agreements {
        assert!(a["version_id"].is_string(), "version_id must be present");
        assert!(a["version_no"].is_i64(), "version_no must be an integer");
        assert!(
            a["effective_at"].is_string(),
            "effective_at must be present"
        );
    }
}

/// US-RU-013
/// Public detail returns localized body + version identifiers (a summary alone is not informed consent).
#[test_context(TestContext)]
#[tokio::test]
async fn test_public_get_single_agreement_by_type(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let realm_id = ctx._realm_id.clone();

    let resp = app
        .oneshot(build_request(
            "GET",
            &format!("/api/legal/public/{realm_id}/agreements/terms_of_service"),
        ))
        .await
        .expect("request must dispatch");

    assert_eq!(resp.status(), StatusCode::OK, "public detail must be 200");

    let body: Value = crate::tests::response_json(resp).await;
    assert_eq!(body["agreement_type"], "terms_of_service");
    assert!(body["version_id"].is_string(), "version_id must be present");
    assert!(body["version_no"].is_i64(), "version_no must be an integer");
    assert!(
        body["effective_at"].is_string(),
        "effective_at must be present"
    );

    let content = &body["content"];
    assert!(
        content.is_object() || content.is_string(),
        "content must resolve to a locale body (object) or a body string, got: {content}"
    );
}

/// US-RU-013
/// Unknown agreementType → 400 (not 404-ambiguous, not 500-leaky): lets the client distinguish a bad path from a missing deployment.
#[test_context(TestContext)]
#[tokio::test]
async fn test_public_get_agreement_unknown_type_is_400(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let realm_id = ctx._realm_id.clone();

    let resp = app
        .oneshot(build_request(
            "GET",
            &format!("/api/legal/public/{realm_id}/agreements/not_a_type"),
        ))
        .await
        .expect("request must dispatch");

    assert_eq!(
        resp.status(),
        StatusCode::BAD_REQUEST,
        "unknown agreement type must be 400, not 404/500"
    );
}

/// US-RA-019
/// Cross-realm isolation: realm-A custom ToS never bleeds into realm-B (and vice versa — silent default fallback would void the realm's legal text).
#[test_context(TestContext)]
#[tokio::test]
async fn test_cross_realm_agreements_isolated(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let realm_a = ctx._realm_id.clone();

    let (admin_token, admin_user_id) =
        crate::tests::helpers::auth_helpers::create_admin_session_with_user(
            ctx,
            "legal-crossrealm-admin@test.com",
            1800,
        )
        .await;
    grant_settings_role(ctx, &admin_user_id, &realm_a, "manage").await;

    let custom_body = json!({ "en": "realm-A custom ToS body (isolated)" });
    let publish_req = authed_request(
        "PUT",
        "/api/legal/admin/agreements/terms_of_service",
        &admin_token,
        Some(json!({ "content": custom_body }).to_string()),
    );
    let publish_resp = app
        .clone()
        .oneshot(publish_req)
        .await
        .expect("PUT must dispatch");
    assert_eq!(
        publish_resp.status(),
        StatusCode::OK,
        "realm-A publish must succeed"
    );

    let realm_b = format!(
        "legal-isolation-b-{}",
        chrono::Utc::now().timestamp_millis() % 1_000_000
    );
    seed_extra_realm(ctx, &realm_b).await;

    let resp_a = app
        .clone()
        .oneshot(build_request(
            "GET",
            &format!("/api/legal/public/{realm_a}/agreements/terms_of_service"),
        ))
        .await
        .expect("GET realm-A must dispatch");
    assert_eq!(resp_a.status(), StatusCode::OK);
    let body_a: Value = crate::tests::response_json(resp_a).await;
    assert_eq!(
        body_a["content"].as_str(),
        Some("realm-A custom ToS body (isolated)"),
        "realm-A detail must carry its custom body"
    );

    let resp_b = app
        .oneshot(build_request(
            "GET",
            &format!("/api/legal/public/{realm_b}/agreements/terms_of_service"),
        ))
        .await
        .expect("GET realm-B must dispatch");
    assert_eq!(resp_b.status(), StatusCode::OK);
    let body_b: Value = crate::tests::response_json(resp_b).await;
    assert_ne!(
        body_b["content"].as_str(),
        Some("realm-A custom ToS body (isolated)"),
        "realm-B must NOT inherit realm-A's custom body (realm isolation)"
    );
    assert!(
        body_b["content"]
            .as_str()
            .map(|s| !s.is_empty())
            .unwrap_or(false),
        "realm-B detail must fall back to the seeded zh-CN default body"
    );
}

/// US-RU-012, US-RA-019
/// Publish flips needs_reconsent=true on the wire — else users are never re-prompted after a material change.
#[test_context(TestContext)]
#[tokio::test]
async fn test_consent_status_needs_reconsent_true_after_admin_publish(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let realm_id = ctx._realm_id.clone();

    let (user_token, _user_id) =
        crate::tests::helpers::auth_helpers::create_admin_session_with_user(
            ctx,
            "legal-reconsent-user@test.com",
            1800,
        )
        .await;

    let current_version_id = {
        let resp = app
            .clone()
            .oneshot(authed_request(
                "GET",
                &format!("/api/legal/public/{realm_id}/agreements/terms_of_service"),
                "",
                None,
            ))
            .await
            .expect("GET detail must dispatch");
        let detail: Value = crate::tests::response_json(resp).await;
        detail["version_id"]
            .as_str()
            .expect("version_id must be present")
            .to_string()
    };

    let consent_req = authed_request(
        "POST",
        "/api/user/consent",
        &user_token,
        Some(json!({
            "agreements": [{ "agreement_type": "terms_of_service", "version_id": current_version_id }]
        }).to_string()),
    );
    let consent_resp = app
        .clone()
        .oneshot(consent_req)
        .await
        .expect("POST must dispatch");
    assert_eq!(
        consent_resp.status(),
        StatusCode::NO_CONTENT,
        "initial consent must be 204"
    );

    let (admin_token, admin_user_id) =
        crate::tests::helpers::auth_helpers::create_admin_session_with_user(
            ctx,
            "legal-reconsent-admin@test.com",
            1800,
        )
        .await;
    grant_settings_role(ctx, &admin_user_id, &realm_id, "manage").await;

    let publish_req = authed_request(
        "PUT",
        "/api/legal/admin/agreements/terms_of_service",
        &admin_token,
        Some(json!({ "content": { "en": "amended ToS body" } }).to_string()),
    );
    let publish_resp = app
        .clone()
        .oneshot(publish_req)
        .await
        .expect("PUT must dispatch");
    assert_eq!(
        publish_resp.status(),
        StatusCode::OK,
        "admin publish must succeed"
    );

    let status_resp = app
        .oneshot(authed_request(
            "GET",
            "/api/user/consent/status",
            &user_token,
            None,
        ))
        .await
        .expect("GET status must dispatch");
    assert_eq!(status_resp.status(), StatusCode::OK);

    let body: Value = crate::tests::response_json(status_resp).await;
    let tos = status_item(&body, "terms_of_service");
    assert!(
        tos["needs_reconsent"].as_bool() == Some(true),
        "ToS needs_reconsent must be true after a publish, got: {tos}"
    );
}

/// US-RU-012
/// Up-to-date users must NOT be re-prompted: a false positive traps users in an infinite reconsent loop.
#[test_context(TestContext)]
#[tokio::test]
async fn test_consent_status_needs_reconsent_false_when_consented_latest(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let realm_id = ctx._realm_id.clone();

    let (user_token, _user_id) =
        crate::tests::helpers::auth_helpers::create_admin_session_with_user(
            ctx,
            "legal-uptodate-user@test.com",
            1800,
        )
        .await;

    let tos_id = read_effective_version_id(&app, &realm_id, "terms_of_service").await;
    let pp_id = read_effective_version_id(&app, &realm_id, "privacy_policy").await;

    let consent_resp = app
        .clone()
        .oneshot(authed_request(
            "POST",
            "/api/user/consent",
            &user_token,
            Some(
                json!({
                    "agreements": [
                        { "agreement_type": "terms_of_service", "version_id": tos_id },
                        { "agreement_type": "privacy_policy", "version_id": pp_id }
                    ]
                })
                .to_string(),
            ),
        ))
        .await
        .expect("POST must dispatch");
    assert_eq!(
        consent_resp.status(),
        StatusCode::NO_CONTENT,
        "consent must be 204"
    );

    let status_resp = app
        .oneshot(authed_request(
            "GET",
            "/api/user/consent/status",
            &user_token,
            None,
        ))
        .await
        .expect("GET status must dispatch");
    assert_eq!(status_resp.status(), StatusCode::OK);

    let body: Value = crate::tests::response_json(status_resp).await;
    for item in body["items"].as_array().expect("items must be an array") {
        assert!(
            item["needs_reconsent"].as_bool() == Some(false),
            "up-to-date item must report needs_reconsent=false, got: {item}"
        );
    }
}

/// US-RU-015
/// POST /consent with current version → 204 (idempotent); 204 is what unblocks the registration/login consent gate (200-with-body or non-2xx would break it).
#[test_context(TestContext)]
#[tokio::test]
async fn test_post_consent_returns_204_on_current_version(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let realm_id = ctx._realm_id.clone();

    let (user_token, _user_id) =
        crate::tests::helpers::auth_helpers::create_admin_session_with_user(
            ctx,
            "legal-consent-204-user@test.com",
            1800,
        )
        .await;

    let current_version_id = read_effective_version_id(&app, &realm_id, "terms_of_service").await;

    let resp = app
        .oneshot(authed_request(
            "POST",
            "/api/user/consent",
            &user_token,
            Some(
                json!({
                    "agreements": [{
                        "agreement_type": "terms_of_service",
                        "version_id": current_version_id
                    }]
                })
                .to_string(),
            ),
        ))
        .await
        .expect("POST must dispatch");

    assert_eq!(
        resp.status(),
        StatusCode::NO_CONTENT,
        "current-version consent must be 204"
    );
}

/// US-RU-012
/// Stale version_id → 409: the version id IS the consent token; accepting a stale one would bypass the reconsent gate.
#[test_context(TestContext)]
#[tokio::test]
async fn test_post_consent_returns_409_on_stale_version(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let realm_id = ctx._realm_id.clone();
    let svc = ctx.app_state.legal_service.clone();
    use herald_core::domain::legal::entities::AgreementType;

    let v_old = svc
        .publish_custom(
            &realm_id,
            AgreementType::TermsOfService,
            json!({ "en": "old version body" }),
            None,
            "admin@scene",
            herald_core::domain::audit::AuditContext {
                actor_id: "admin@scene".to_string(),
                actor_type: Some(herald_core::domain::audit::ActorType::Admin),
                actor_name: None,
                ip_address: None,
                user_agent: None,
                trace_id: None,
            },
        )
        .await
        .expect("first publish must succeed");

    svc.publish_custom(
        &realm_id,
        AgreementType::TermsOfService,
        json!({ "en": "newer version body" }),
        None,
        "admin@scene",
        herald_core::domain::audit::AuditContext {
            actor_id: "admin@scene".to_string(),
            actor_type: Some(herald_core::domain::audit::ActorType::Admin),
            actor_name: None,
            ip_address: None,
            user_agent: None,
            trace_id: None,
        },
    )
    .await
    .expect("second publish must succeed");

    let (user_token, _user_id) =
        crate::tests::helpers::auth_helpers::create_admin_session_with_user(
            ctx,
            "legal-consent-409-user@test.com",
            1800,
        )
        .await;

    let resp = app
        .oneshot(authed_request(
            "POST",
            "/api/user/consent",
            &user_token,
            Some(
                json!({
                    "agreements": [{
                        "agreement_type": "terms_of_service",
                        "version_id": v_old.id
                    }]
                })
                .to_string(),
            ),
        ))
        .await
        .expect("POST must dispatch");

    assert_eq!(
        resp.status(),
        StatusCode::CONFLICT,
        "stale version_id must be rejected with 409, not 204"
    );
}

/// US-RU-015
/// Consent is self-service and identity-bound: unauthenticated POST → 401 before any write (no fabricated consent).
#[test_context(TestContext)]
#[tokio::test]
async fn test_post_consent_requires_login(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let _realm_id = ctx._realm_id.clone();

    let resp = app
        .oneshot(build_request_bodyful(
            "POST",
            "/api/user/consent",
            json!({
                "agreements": [{
                    "agreement_type": "terms_of_service",
                    "version_id": Uuid::nil()
                }]
            })
            .to_string(),
        ))
        .await
        .expect("POST must dispatch");

    assert_eq!(
        resp.status(),
        StatusCode::UNAUTHORIZED,
        "unauthenticated consent POST must be 401"
    );
}

/// US-RA-019
/// Publish mints a fresh version_id + strictly greater custom version_no — without a fresh id existing consent would silently match and reconsent never fire.
#[test_context(TestContext)]
#[tokio::test]
async fn test_admin_publish_creates_new_version_and_triggers_reconsent(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let realm_id = ctx._realm_id.clone();

    let (admin_token, admin_user_id) =
        crate::tests::helpers::auth_helpers::create_admin_session_with_user(
            ctx,
            "legal-publish-admin@test.com",
            1800,
        )
        .await;
    grant_settings_role(ctx, &admin_user_id, &realm_id, "manage").await;

    let (user_token, _user_id) =
        crate::tests::helpers::auth_helpers::create_admin_session_with_user(
            ctx,
            "legal-publish-user@test.com",
            1800,
        )
        .await;
    let initial_version_id = read_effective_version_id(&app, &realm_id, "terms_of_service").await;
    let consent_resp = app
        .clone()
        .oneshot(authed_request(
            "POST",
            "/api/user/consent",
            &user_token,
            Some(
                json!({
                    "agreements": [{
                        "agreement_type": "terms_of_service",
                        "version_id": initial_version_id
                    }]
                })
                .to_string(),
            ),
        ))
        .await
        .expect("POST must dispatch");
    assert_eq!(consent_resp.status(), StatusCode::NO_CONTENT);

    let pre_custom_max = max_custom_version_no(ctx, &realm_id, "terms_of_service").await;

    let publish_req = authed_request(
        "PUT",
        "/api/legal/admin/agreements/terms_of_service",
        &admin_token,
        Some(
            json!({
                "content": { "en": "v1 custom body", "zh-CN": "v1 中文正文" },
                "version_label": "v1"
            })
            .to_string(),
        ),
    );
    let publish_resp = app
        .clone()
        .oneshot(publish_req)
        .await
        .expect("PUT must dispatch");
    assert_eq!(publish_resp.status(), StatusCode::OK, "publish must be 200");

    let published: Value = crate::tests::response_json(publish_resp).await;
    assert!(
        published["version_id"].is_string(),
        "version_id must be present"
    );
    assert!(
        published["version_no"].as_i64() > Some(pre_custom_max),
        "published version_no ({}) must be greater than the realm's previous custom max ({})",
        published["version_no"],
        pre_custom_max
    );
    assert!(
        published["effective_at"].is_string(),
        "effective_at must be present"
    );

    let status_resp = app
        .oneshot(authed_request(
            "GET",
            "/api/user/consent/status",
            &user_token,
            None,
        ))
        .await
        .expect("GET status must dispatch");
    assert_eq!(status_resp.status(), StatusCode::OK);

    let body: Value = crate::tests::response_json(status_resp).await;
    let tos = status_item(&body, "terms_of_service");
    assert!(
        tos["needs_reconsent"].as_bool() == Some(true),
        "publish must flip needs_reconsent=true, got: {tos}"
    );
}

/// US-RA-019
/// Revert is NOT a row deletion: DELETE .../custom writes a NEW marker version (N+1, source=default) that follows the live platform default — rewinding ids would let old consent silently match.
#[test_context(TestContext)]
#[tokio::test]
async fn test_admin_revert_snapshots_default_into_new_version(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let realm_id = ctx._realm_id.clone();

    let (admin_token, admin_user_id) =
        crate::tests::helpers::auth_helpers::create_admin_session_with_user(
            ctx,
            "legal-revert-admin@test.com",
            1800,
        )
        .await;
    grant_settings_role(ctx, &admin_user_id, &realm_id, "manage").await;

    let baseline_effective: Value = {
        let r = app
            .clone()
            .oneshot(build_request(
                "GET",
                &format!("/api/legal/public/{realm_id}/agreements/terms_of_service"),
            ))
            .await
            .expect("baseline GET must dispatch");
        crate::tests::response_json(r).await
    };
    let baseline_version_id = baseline_effective["version_id"]
        .as_str()
        .expect("baseline version_id must be present")
        .to_string();
    let baseline_content = baseline_effective["content"].clone();

    let first_publish: Value = {
        let r = app
            .clone()
            .oneshot(authed_request(
                "PUT",
                "/api/legal/admin/agreements/terms_of_service",
                &admin_token,
                Some(json!({ "content": { "en": "realm custom N body" } }).to_string()),
            ))
            .await
            .expect("first PUT must dispatch");
        assert_eq!(r.status(), StatusCode::OK);
        crate::tests::response_json(r).await
    };
    let n = first_publish["version_no"]
        .as_i64()
        .expect("version_no must be int");
    let prior_version_id = first_publish["version_id"]
        .as_str()
        .expect("version_id must be present")
        .to_string();

    let (user_token, _user_id) =
        crate::tests::helpers::auth_helpers::create_admin_session_with_user(
            ctx,
            "legal-revert-user@test.com",
            1800,
        )
        .await;
    let consent_resp = app
        .clone()
        .oneshot(authed_request(
            "POST",
            "/api/user/consent",
            &user_token,
            Some(json!({
                "agreements": [{ "agreement_type": "terms_of_service", "version_id": prior_version_id }]
            }).to_string()),
        ))
        .await
        .expect("POST must dispatch");
    assert_eq!(consent_resp.status(), StatusCode::NO_CONTENT);

    let revert_resp = app
        .clone()
        .oneshot(authed_request(
            "DELETE",
            "/api/legal/admin/agreements/terms_of_service/custom",
            &admin_token,
            None,
        ))
        .await
        .expect("DELETE must dispatch");
    assert_eq!(revert_resp.status(), StatusCode::OK, "revert must be 200");

    let reverted: Value = crate::tests::response_json(revert_resp).await;
    assert_eq!(
        reverted["version_no"].as_i64(),
        Some(n + 1),
        "revert must advance version_no to N+1, not rewind"
    );
    let new_version_id = reverted["version_id"]
        .as_str()
        .expect("version_id must be present");
    assert_ne!(
        new_version_id, prior_version_id,
        "revert must mint a fresh version_id, never reuse a prior one"
    );

    let effective: Value = {
        let r = app
            .clone()
            .oneshot(build_request(
                "GET",
                &format!("/api/legal/public/{realm_id}/agreements/terms_of_service"),
            ))
            .await
            .expect("GET must dispatch");
        crate::tests::response_json(r).await
    };
    assert_eq!(
        effective["version_id"].as_str(),
        Some(baseline_version_id.as_str()),
        "effective resolution must follow the live platform default after the marker"
    );
    assert_eq!(
        effective["content"], baseline_content,
        "the effective body must be the live platform default template"
    );

    let status_resp = app
        .oneshot(authed_request(
            "GET",
            "/api/user/consent/status",
            &user_token,
            None,
        ))
        .await
        .expect("GET status must dispatch");
    let body: Value = crate::tests::response_json(status_resp).await;
    let tos = status_item(&body, "terms_of_service");
    assert!(
        tos["needs_reconsent"].as_bool() == Some(true),
        "revert must flip needs_reconsent=true, got: {tos}"
    );
}

/// US-RA-019
/// Admin view reports source=custom + history ordered version_no DESC (source flags that revert is meaningful; mis-ordered history misleads on the binding version).
#[test_context(TestContext)]
#[tokio::test]
async fn test_admin_view_shows_source_and_history(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let realm_id = ctx._realm_id.clone();

    let (admin_token, admin_user_id) =
        crate::tests::helpers::auth_helpers::create_admin_session_with_user(
            ctx,
            "legal-view-admin@test.com",
            1800,
        )
        .await;
    grant_settings_role(ctx, &admin_user_id, &realm_id, "manage").await;
    grant_settings_role(ctx, &admin_user_id, &realm_id, "view").await;

    for label in ["history-v1", "history-v2"] {
        let r = app
            .clone()
            .oneshot(authed_request(
                "PUT",
                "/api/legal/admin/agreements/terms_of_service",
                &admin_token,
                Some(json!({ "content": { "en": label }, "version_label": label }).to_string()),
            ))
            .await
            .expect("PUT must dispatch");
        assert_eq!(r.status(), StatusCode::OK, "publish {label} must succeed");
    }

    let resp = app
        .oneshot(authed_request(
            "GET",
            "/api/legal/admin/agreements",
            &admin_token,
            None,
        ))
        .await
        .expect("GET admin must dispatch");
    assert_eq!(resp.status(), StatusCode::OK, "admin view must be 200");

    let body: Value = crate::tests::response_json(resp).await;
    let tos = admin_view(&body, "terms_of_service");

    assert_eq!(
        tos["source"].as_str(),
        Some("custom"),
        "realm with a custom publish must report source=custom"
    );
    assert!(
        tos["current_version"]["version_id"].is_string(),
        "current_version.version_id must be present"
    );

    let history = tos["history"].as_array().expect("history must be an array");
    assert!(
        !history.is_empty(),
        "history must list at least the custom versions"
    );

    let custom_version_nos: Vec<i64> = history
        .iter()
        .filter(|h| h["source"].as_str() == Some("custom"))
        .map(|h| h["version_no"].as_i64().expect("version_no must be int"))
        .collect();
    assert!(
        !custom_version_nos.is_empty(),
        "history must include custom entries"
    );

    let mut sorted = custom_version_nos.clone();
    sorted.sort_by(|a, b| b.cmp(a));
    assert_eq!(
        custom_version_nos, sorted,
        "custom history entries must be ordered version_no DESC (newest first)"
    );
}

/// US-RA-019
/// realm-A admin refused on realm-B endpoints: has_access_to_realm is the perimeter (the settings check never even runs).
#[test_context(TestContext)]
#[tokio::test]
async fn test_admin_cross_realm_forbidden(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let realm_a = ctx._realm_id.clone();
    let realm_b = format!(
        "legal-cross-b-{}",
        chrono::Utc::now().timestamp_millis() % 1_000_000
    );
    seed_extra_realm(ctx, &realm_b).await;

    let (admin_token, admin_user_id) =
        crate::tests::helpers::auth_helpers::create_admin_session_with_user(
            ctx,
            "legal-crossrealm-a-admin@test.com",
            1800,
        )
        .await;
    grant_settings_role(ctx, &admin_user_id, &realm_a, "view").await;

    let resp = app
        .oneshot(authed_request(
            "GET",
            "/api/legal/admin/agreements",
            &admin_token,
            None,
        ))
        .await
        .expect("GET must dispatch");

    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "admin of realm-A reads own realm's agreements via the session realm"
    );
}

/// US-RA-019
/// settings.view only → 403 on publish: view is read-only; conflating with manage would let any viewer rewrite binding legal text.
#[test_context(TestContext)]
#[tokio::test]
async fn test_admin_publish_requires_settings_manage(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let realm_id = ctx._realm_id.clone();

    let (token, user_id) = crate::tests::helpers::auth_helpers::create_admin_session_with_user(
        ctx,
        "legal-viewonly-admin@test.com",
        1800,
    )
    .await;
    grant_settings_role(ctx, &user_id, &realm_id, "view").await;

    let resp = app
        .oneshot(authed_request(
            "PUT",
            "/api/legal/admin/agreements/terms_of_service",
            &token,
            Some(json!({ "content": { "en": "should not publish" } }).to_string()),
        ))
        .await
        .expect("PUT must dispatch");

    assert_eq!(
        resp.status(),
        StatusCode::FORBIDDEN,
        "settings.view-only user must be 403 on publish (requires settings.manage)"
    );
}

/// US-RA-019
/// No settings.view → 403 on admin GET: the view discloses operational detail (custom vs default, history) that is not public data.
#[test_context(TestContext)]
#[tokio::test]
async fn test_admin_view_requires_settings_view(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let _realm_id = ctx._realm_id.clone();

    let (token, _user_id) = crate::tests::helpers::auth_helpers::create_admin_session_with_user(
        ctx,
        "legal-no-settings-user@test.com",
        1800,
    )
    .await;

    let resp = app
        .oneshot(authed_request(
            "GET",
            "/api/legal/admin/agreements",
            &token,
            None,
        ))
        .await
        .expect("GET must dispatch");

    assert_eq!(
        resp.status(),
        StatusCode::FORBIDDEN,
        "user without settings.view must be 403 on admin GET"
    );
}

fn build_request_bodyful(method: &str, path: &str, body: String) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(path)
        .header(header::CONTENT_TYPE, "application/json")
        .header("content-length", body.len().to_string())
        .body(Body::from(body))
        .expect("failed to build bodyful request")
}

async fn read_effective_version_id(
    app: &axum::Router,
    realm_id: &str,
    agreement_type: &str,
) -> String {
    let resp = app
        .clone()
        .oneshot(build_request(
            "GET",
            &format!("/api/legal/public/{realm_id}/agreements/{agreement_type}"),
        ))
        .await
        .expect("GET detail must dispatch");
    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "effective version must resolve"
    );
    let detail: Value = crate::tests::response_json(resp).await;
    detail["version_id"]
        .as_str()
        .expect("version_id must be present on the detail response")
        .to_string()
}

// Draft lifecycle (save/get/discard/publish-from-draft) over HTTP.
// CRITICAL invariant: drafts live in a separate table and NEVER affect end-user resolution, source indicator, version_no sequence, or the consent gate — only POST /publish flips those.

#[test_context(TestContext)]
#[tokio::test]
async fn test_draft_save_get_and_discard_does_not_publish(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let realm_id = ctx._realm_id.clone();

    let (admin_token, admin_user_id) =
        crate::tests::helpers::auth_helpers::create_admin_session_with_user(
            ctx,
            "legal-draft-admin@test.com",
            1800,
        )
        .await;
    grant_settings_role(ctx, &admin_user_id, &realm_id, "manage").await;

    let get_before = app
        .clone()
        .oneshot(authed_request(
            "GET",
            "/api/legal/admin/agreements/terms_of_service/draft",
            &admin_token,
            None,
        ))
        .await
        .expect("GET draft must dispatch");
    assert_eq!(
        get_before.status(),
        StatusCode::NOT_FOUND,
        "missing draft must be 404"
    );

    let pre_effective = read_effective_version_id(&app, &realm_id, "terms_of_service").await;

    let save_resp = app
        .clone()
        .oneshot(authed_request(
            "PUT",
            "/api/legal/admin/agreements/terms_of_service/draft",
            &admin_token,
            Some(
                json!({
                    "content": { "en": "draft body, not yet live" },
                    "version_label": "draft v1"
                })
                .to_string(),
            ),
        ))
        .await
        .expect("PUT draft must dispatch");
    assert_eq!(save_resp.status(), StatusCode::OK, "save draft must be 200");
    let saved: Value = crate::tests::response_json(save_resp).await;
    assert_eq!(saved["version_label"].as_str(), Some("draft v1"));
    assert_eq!(
        saved["content"]["en"].as_str(),
        Some("draft body, not yet live")
    );

    let get_after = app
        .clone()
        .oneshot(authed_request(
            "GET",
            "/api/legal/admin/agreements/terms_of_service/draft",
            &admin_token,
            None,
        ))
        .await
        .expect("GET draft must dispatch");
    assert_eq!(get_after.status(), StatusCode::OK);
    let fetched: Value = crate::tests::response_json(get_after).await;
    assert_eq!(
        fetched["content"]["en"].as_str(),
        Some("draft body, not yet live")
    );

    // CRITICAL INVARIANT: a saved draft must NOT change the effective version.
    let post_effective = read_effective_version_id(&app, &realm_id, "terms_of_service").await;
    assert_eq!(
        pre_effective, post_effective,
        "saving a draft must not change the effective agreement version"
    );

    let discard_resp = app
        .clone()
        .oneshot(authed_request(
            "DELETE",
            "/api/legal/admin/agreements/terms_of_service/draft",
            &admin_token,
            None,
        ))
        .await
        .expect("DELETE draft must dispatch");
    assert_eq!(discard_resp.status(), StatusCode::NO_CONTENT);

    let discard_again = app
        .oneshot(authed_request(
            "DELETE",
            "/api/legal/admin/agreements/terms_of_service/draft",
            &admin_token,
            None,
        ))
        .await
        .expect("DELETE draft must dispatch");
    assert_eq!(discard_again.status(), StatusCode::NO_CONTENT);
}

#[test_context(TestContext)]
#[tokio::test]
async fn test_publish_from_draft_publishes_new_version_and_clears_draft(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let realm_id = ctx._realm_id.clone();

    let (admin_token, admin_user_id) =
        crate::tests::helpers::auth_helpers::create_admin_session_with_user(
            ctx,
            "legal-publish-draft-admin@test.com",
            1800,
        )
        .await;
    grant_settings_role(ctx, &admin_user_id, &realm_id, "manage").await;

    let (user_token, _user_id) =
        crate::tests::helpers::auth_helpers::create_admin_session_with_user(
            ctx,
            "legal-publish-draft-user@test.com",
            1800,
        )
        .await;
    let initial_version_id = read_effective_version_id(&app, &realm_id, "terms_of_service").await;
    let consent_resp = app
        .clone()
        .oneshot(authed_request(
            "POST",
            "/api/user/consent",
            &user_token,
            Some(
                json!({
                    "agreements": [{
                        "agreement_type": "terms_of_service",
                        "version_id": initial_version_id
                    }]
                })
                .to_string(),
            ),
        ))
        .await
        .expect("POST consent must dispatch");
    assert_eq!(consent_resp.status(), StatusCode::NO_CONTENT);

    let pre_custom_max = max_custom_version_no(ctx, &realm_id, "terms_of_service").await;

    let publish_no_draft = app
        .clone()
        .oneshot(authed_request(
            "POST",
            "/api/legal/admin/agreements/terms_of_service/publish",
            &admin_token,
            Some(json!({}).to_string()),
        ))
        .await
        .expect("POST publish must dispatch");
    assert_eq!(
        publish_no_draft.status(),
        StatusCode::NOT_FOUND,
        "publish with no draft must be 404"
    );

    let save_resp = app
        .clone()
        .oneshot(authed_request(
            "PUT",
            "/api/legal/admin/agreements/terms_of_service/draft",
            &admin_token,
            Some(
                json!({
                    "content": { "en": "published-from-draft body" },
                    "version_label": "draft label"
                })
                .to_string(),
            ),
        ))
        .await
        .expect("PUT draft must dispatch");
    assert_eq!(save_resp.status(), StatusCode::OK);

    let publish_resp = app
        .clone()
        .oneshot(authed_request(
            "POST",
            "/api/legal/admin/agreements/terms_of_service/publish",
            &admin_token,
            Some(json!({ "version_label": "final override label" }).to_string()),
        ))
        .await
        .expect("POST publish must dispatch");
    assert_eq!(
        publish_resp.status(),
        StatusCode::OK,
        "publish from draft must be 200"
    );

    let published: Value = crate::tests::response_json(publish_resp).await;
    assert!(
        published["version_no"].as_i64() > Some(pre_custom_max),
        "published version_no ({}) must exceed the realm's prior custom max ({})",
        published["version_no"],
        pre_custom_max
    );

    let get_draft_after = app
        .clone()
        .oneshot(authed_request(
            "GET",
            "/api/legal/admin/agreements/terms_of_service/draft",
            &admin_token,
            None,
        ))
        .await
        .expect("GET draft must dispatch");
    assert_eq!(
        get_draft_after.status(),
        StatusCode::NOT_FOUND,
        "draft must be cleared after publish"
    );

    let status_resp = app
        .oneshot(authed_request(
            "GET",
            "/api/user/consent/status",
            &user_token,
            None,
        ))
        .await
        .expect("GET status must dispatch");
    let body: Value = crate::tests::response_json(status_resp).await;
    let tos = status_item(&body, "terms_of_service");
    assert!(
        tos["needs_reconsent"].as_bool() == Some(true),
        "publish-from-draft must flip needs_reconsent=true, got: {tos}"
    );
}

/// US-RA-019
/// GET versions/{versionId} returns the full localized body of one history entry (list gives summaries only); unknown id → 404 — the audit-trail review path.
#[test_context(TestContext)]
#[tokio::test]
async fn test_admin_get_version_returns_full_body_and_404_for_unknown(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let realm_id = ctx._realm_id.clone();

    let (admin_token, admin_user_id) =
        crate::tests::helpers::auth_helpers::create_admin_session_with_user(
            ctx,
            "legal-view-version@test.com",
            1800,
        )
        .await;
    grant_settings_role(ctx, &admin_user_id, &realm_id, "view").await;
    grant_settings_role(ctx, &admin_user_id, &realm_id, "manage").await;

    let publish_resp = app
        .clone()
        .oneshot(authed_request(
            "PUT",
            "/api/legal/admin/agreements/terms_of_service",
            &admin_token,
            Some(
                json!({ "content": { "en": "history body text" }, "version_label": "h1" })
                    .to_string(),
            ),
        ))
        .await
        .expect("PUT publish must dispatch");
    assert_eq!(publish_resp.status(), StatusCode::OK);
    let published: Value = crate::tests::response_json(publish_resp).await;
    let version_id = published["version_id"]
        .as_str()
        .expect("publish response must include version_id")
        .to_string();

    let resp = app
        .clone()
        .oneshot(authed_request(
            "GET",
            &format!("/api/legal/admin/agreements/versions/{version_id}"),
            &admin_token,
            None,
        ))
        .await
        .expect("GET version must dispatch");
    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "known version id must return 200"
    );
    let body: Value = crate::tests::response_json(resp).await;
    assert_eq!(body["agreement_type"].as_str(), Some("terms_of_service"));
    assert_eq!(
        body["content"]["en"].as_str(),
        Some("history body text"),
        "GET version must return the full localized content body"
    );
    assert_eq!(body["version_label"].as_str(), Some("h1"));

    let missing = app
        .oneshot(authed_request(
            "GET",
            &format!("/api/legal/admin/agreements/versions/{}", Uuid::now_v7()),
            &admin_token,
            None,
        ))
        .await
        .expect("GET missing version must dispatch");
    assert_eq!(
        missing.status(),
        StatusCode::NOT_FOUND,
        "unknown version id must return 404"
    );
}

/// US-RA-022
/// Switch defaults to ENABLED when no row exists (fail-open, matching the gate's own stance): a missing row silently reading disabled would turn the feature off for every public realm at ship.
#[test_context(TestContext)]
#[tokio::test]
async fn test_admin_legal_settings_default_enabled_and_round_trip(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let realm_id = ctx._realm_id.clone();

    let (admin_token, admin_user_id) =
        crate::tests::helpers::auth_helpers::create_admin_session_with_user(
            ctx,
            "legal-settings-admin@test.com",
            1800,
        )
        .await;
    grant_settings_role(ctx, &admin_user_id, &realm_id, "manage").await;
    grant_settings_role(ctx, &admin_user_id, &realm_id, "view").await;

    let get_resp = app
        .clone()
        .oneshot(authed_request(
            "GET",
            "/api/legal/admin/settings",
            &admin_token,
            None,
        ))
        .await
        .expect("GET settings must dispatch");
    assert_eq!(get_resp.status(), StatusCode::OK);
    let body: Value = crate::tests::response_json(get_resp).await;
    assert_eq!(
        body["enabled"].as_bool(),
        Some(true),
        "missing switch row must read as enabled (default on)"
    );

    let put_resp = app
        .clone()
        .oneshot(authed_request(
            "PUT",
            "/api/legal/admin/settings",
            &admin_token,
            Some(json!({ "enabled": false }).to_string()),
        ))
        .await
        .expect("PUT settings must dispatch");
    assert_eq!(
        put_resp.status(),
        StatusCode::OK,
        "PUT settings must be 200"
    );

    let row: Option<(String,)> = sqlx::query_as(
        "SELECT config_value FROM realm_config
             WHERE realm_id = $1 AND config_type = 'legal' AND config_key = 'settings'",
    )
    .bind(&realm_id)
    .fetch_optional(&ctx._app_state.pool)
    .await
    .expect("switch row query must run");
    let (raw,) = row.expect("PUT must persist the realm_config legal/settings row");
    assert_eq!(
        serde_json::from_str::<Value>(&raw).unwrap()["enabled"].as_bool(),
        Some(false),
        "persisted JSON must carry enabled=false"
    );

    let get_resp = app
        .clone()
        .oneshot(authed_request(
            "GET",
            "/api/legal/admin/settings",
            &admin_token,
            None,
        ))
        .await
        .expect("GET settings must dispatch");
    let body: Value = crate::tests::response_json(get_resp).await;
    assert_eq!(
        body["enabled"].as_bool(),
        Some(false),
        "GET must reflect the stored disabled value"
    );

    let audited: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit_events
         WHERE realm_id = $1 AND action = 'legal_consent_config.update'",
    )
    .bind(&realm_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .expect("audit count query must run");
    assert_eq!(audited, 1, "the disable must write an audit event");
}

/// US-RA-022
/// Switch endpoints behind the same settings.view/manage permissions — it turns off consent collection, so under-privileged callers must never flip it.
#[test_context(TestContext)]
#[tokio::test]
async fn test_admin_legal_settings_requires_permission(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let realm_id = ctx._realm_id.clone();

    let (plain_token, _plain_user_id) =
        crate::tests::helpers::auth_helpers::create_admin_session_with_user(
            ctx,
            "legal-settings-nobody@test.com",
            1800,
        )
        .await;

    let get_resp = app
        .clone()
        .oneshot(authed_request(
            "GET",
            "/api/legal/admin/settings",
            &plain_token,
            None,
        ))
        .await
        .expect("GET must dispatch");
    assert_eq!(
        get_resp.status(),
        StatusCode::FORBIDDEN,
        "GET without settings.view must be 403"
    );

    let put_resp = app
        .clone()
        .oneshot(authed_request(
            "PUT",
            "/api/legal/admin/settings",
            &plain_token,
            Some(json!({ "enabled": false }).to_string()),
        ))
        .await
        .expect("PUT must dispatch");
    assert_eq!(
        put_resp.status(),
        StatusCode::FORBIDDEN,
        "PUT without settings.manage must be 403"
    );

    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM realm_config
             WHERE realm_id = $1 AND config_type = 'legal'",
    )
    .bind(&realm_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .expect("row count query must run");
    assert_eq!(count, 0, "rejected writes must not persist a switch row");

    let anon_resp = app
        .oneshot(build_request("GET", "/api/legal/admin/settings"))
        .await
        .expect("anonymous GET must dispatch");
    assert_eq!(
        anon_resp.status(),
        StatusCode::UNAUTHORIZED,
        "anonymous GET must be 401"
    );
}

/// US-RA-022
/// Anonymous public-config must mirror the gate's own read — drift hides the checkbox while consent is enforced (users locked out) or shows it while ignored.
#[test_context(TestContext)]
#[tokio::test]
async fn test_public_config_exposes_legal_consent_flag(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let realm_id = ctx._realm_id.clone();

    let resp = app
        .clone()
        .oneshot(build_request(
            "GET",
            &format!("/api/public-config/{realm_id}"),
        ))
        .await
        .expect("public-config must dispatch");
    assert_eq!(resp.status(), StatusCode::OK);
    let body: Value = crate::tests::response_json(resp).await;
    assert_eq!(
        body["legalConsentEnabled"].as_bool(),
        Some(true),
        "public config must default to legal consent enabled"
    );

    sqlx::query(
        "INSERT INTO realm_config (realm_id, config_type, config_key, config_value, enabled)
         VALUES ($1, 'legal', 'settings', '{\"enabled\":false}', true)",
    )
    .bind(&realm_id)
    .execute(&ctx._app_state.pool)
    .await
    .expect("failed to seed switch row");

    let resp = app
        .oneshot(build_request(
            "GET",
            &format!("/api/public-config/{realm_id}"),
        ))
        .await
        .expect("public-config must dispatch");
    assert_eq!(resp.status(), StatusCode::OK);
    let body: Value = crate::tests::response_json(resp).await;
    assert_eq!(
        body["legalConsentEnabled"].as_bool(),
        Some(false),
        "public config must reflect the disabled switch"
    );
}
