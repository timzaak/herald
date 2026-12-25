use crate::tests::helpers::email_config_helpers::*;
use crate::tests::helpers::*;
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use serde_json::json;
use test_context::test_context;
use tower::ServiceExt;

// US-ET-001..004

// The five manageable base slots in fixed display order.
const MANAGED_BASE_TYPES: [&str; 5] = [
    "verify_email",
    "reset_password",
    "change_email",
    "email_changed",
    "login_otp",
];

fn get_list_request(token: &str) -> Request<Body> {
    Request::builder()
        .method("GET")
        .uri("/api/configs/email/templates")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap()
}

fn template_request(
    method: &str,
    token: &str,
    template_type: &str,
    body: Option<serde_json::Value>,
) -> Request<Body> {
    // Whitespace tags travel percent-encoded (a raw space is an invalid URI); axum decodes
    // the path segment back, so the server still sees the raw `kind:locale` value.
    let encoded = template_type.replace(' ', "%20");
    let builder = Request::builder()
        .method(method)
        .uri(format!("/api/configs/email/templates/{encoded}"))
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header("x-forwarded-for", "9.9.9.9");
    match body {
        Some(body) => builder
            .header("content-type", "application/json")
            .body(Body::from(body.to_string())),
        None => builder.body(Body::empty()),
    }
    .unwrap()
}

fn preview_request(token: &str, template_type: &str, body: serde_json::Value) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri("/api/configs/email/templates/preview")
        .header("content-type", "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::from(
            json!({ "templateType": template_type, "content": body }).to_string(),
        ))
        .unwrap()
}

fn template_body(subject: &str, text: &str, html: &str) -> serde_json::Value {
    json!({ "subject": subject, "text": text, "html": html })
}

fn login_otp_body(subject: &str) -> serde_json::Value {
    template_body(
        subject,
        "{{brand_name}}\n\n您的登录验证码：{{code}}",
        "<p>{{brand_name}}</p><p>您的登录验证码：<strong>{{code}}</strong></p>",
    )
}

// US-ET-001
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_email_template_list_defaults_all_builtin(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let (token, user_id) =
        create_admin_session_with_user(ctx, "tmpl-list-builtin@test.com", 1800).await;
    grant_realm_admin_role(ctx, &user_id).await;

    let resp = app.clone().oneshot(get_list_request(&token)).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK, "list should return 200");
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    let slots = body.as_array().expect("list body should be an array");

    let types: Vec<&str> = slots
        .iter()
        .map(|s| s["templateType"].as_str().unwrap_or(""))
        .collect();
    assert_eq!(
        types, MANAGED_BASE_TYPES,
        "fresh realms list exactly the five base slots in fixed order"
    );
    for slot in slots {
        assert_eq!(slot["source"], "builtin", "fresh realm slots are builtin");
        assert!(slot["locale"].is_null(), "base slots carry no locale");
        for part in ["subject", "text", "html"] {
            assert!(
                !slot["effective"][part].as_str().unwrap_or("").is_empty(),
                "builtin default content must be fully visible as the customization starting point"
            );
            assert!(
                !slot["builtinDefault"][part]
                    .as_str()
                    .unwrap_or("")
                    .is_empty(),
                "builtinDefault must be non-empty"
            );
        }
        assert_eq!(
            slot["effective"], slot["builtinDefault"],
            "effective content equals the builtin default when nothing is customized"
        );
        assert!(
            slot["updatedAt"].is_null(),
            "no tenant row means no updatedAt"
        );
    }
}

// US-ET-001
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_email_template_list_global_source_and_platform_hidden(
    ctx: &mut TestContext,
) {
    let app = ctx.create_unified_test_router();
    let (token, user_id) =
        create_admin_session_with_user(ctx, "tmpl-list-global@test.com", 1800).await;
    grant_realm_admin_role(ctx, &user_id).await;

    sqlx::query("INSERT INTO email_templates (realm_id, type, content) VALUES (NULL, 'verify_email', $1)")
        .bind(json!({"subject": "global verify subject", "text": "{{brand_name}}", "html": "<p>{{brand_name}}</p>"}).to_string())
        .execute(&ctx._app_state.pool)
        .await
        .unwrap();
    for platform_type in ["signup_verify", "welcome"] {
        sqlx::query("INSERT INTO email_templates (realm_id, type, content) VALUES ($1, $2, $3)")
            .bind(&ctx._realm_id)
            .bind(platform_type)
            .bind(json!({"subject": "platform row", "text": "t", "html": "<p>h</p>"}).to_string())
            .execute(&ctx._app_state.pool)
            .await
            .unwrap();
    }
    // Dirty variant rows (residual ':', non-canonical casing) are equally unmanageable
    // through the API — showing them would create slots that can never be saved or
    // deleted as displayed.
    for dirty_type in ["verify_email:zh:CN", "login_otp:ZH-cn"] {
        sqlx::query("INSERT INTO email_templates (realm_id, type, content) VALUES ($1, $2, $3)")
            .bind(&ctx._realm_id)
            .bind(dirty_type)
            .bind(json!({"subject": "dirty row", "text": "t", "html": "<p>h</p>"}).to_string())
            .execute(&ctx._app_state.pool)
            .await
            .unwrap();
    }

    let resp = app.oneshot(get_list_request(&token)).await.unwrap();
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    let slots = body.as_array().unwrap();

    let all_types: Vec<&str> = slots
        .iter()
        .map(|s| s["templateType"].as_str().unwrap_or(""))
        .collect();
    assert!(
        all_types.iter().all(|t| MANAGED_BASE_TYPES.contains(t)),
        "platform-scoped rows must not appear in the tenant list, got: {all_types:?}"
    );
    let verify = slots
        .iter()
        .find(|s| s["templateType"] == "verify_email")
        .expect("verify_email slot must be listed");
    assert_eq!(
        verify["source"], "global",
        "global row must be labeled global"
    );
    assert_eq!(verify["effective"]["subject"], "global verify subject");
}

// US-ET-002
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_email_template_upsert_variant_tenant_source_and_last_write_wins(
    ctx: &mut TestContext,
) {
    let app = ctx.create_unified_test_router();
    let (token, user_id) = create_admin_session_with_user(ctx, "tmpl-upsert@test.com", 1800).await;
    grant_realm_admin_role(ctx, &user_id).await;

    let resp = app
        .clone()
        .oneshot(template_request(
            "PUT",
            &token,
            "login_otp:zh-CN",
            Some(login_otp_body("第一次 {{brand_name}}")),
        ))
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "valid upsert should return 200"
    );
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    assert_eq!(body["source"], "tenant", "saved slot reports tenant source");
    assert_eq!(body["templateType"], "login_otp:zh-CN");
    assert_eq!(body["locale"], "zh-CN");
    assert_eq!(body["effective"]["subject"], "第一次 {{brand_name}}");
    assert!(
        body["updatedAt"].is_string(),
        "tenant row carries updatedAt"
    );

    let realm_rows: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM email_templates WHERE realm_id = $1 AND type = 'login_otp:zh-CN'",
    )
    .bind(&ctx._realm_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .unwrap();
    assert_eq!(realm_rows, 1, "the tenant row must land in this realm");

    // Concurrent-edit semantics: the later write wins, no merge.
    let resp = app
        .clone()
        .oneshot(template_request(
            "PUT",
            &token,
            "login_otp:zh-CN",
            Some(login_otp_body("第二次 {{brand_name}}")),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    assert_eq!(body["effective"]["subject"], "第二次 {{brand_name}}");

    let resp = app.oneshot(get_list_request(&token)).await.unwrap();
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    let variant = body
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["templateType"] == "login_otp:zh-CN")
        .expect("variant slot must appear after upsert");
    assert_eq!(variant["source"], "tenant");
    assert_eq!(variant["effective"]["subject"], "第二次 {{brand_name}}");
}

// US-ET-002
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_email_template_upsert_normalizes_locale_case(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let (token, user_id) = create_admin_session_with_user(ctx, "tmpl-case@test.com", 1800).await;
    grant_realm_admin_role(ctx, &user_id).await;

    let resp = app
        .clone()
        .oneshot(template_request(
            "PUT",
            &token,
            "login_otp:zh-cn",
            Some(login_otp_body("小写保存 {{brand_name}}")),
        ))
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "case-variant tag is accepted and canonicalized"
    );
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    assert_eq!(
        body["templateType"], "login_otp:zh-CN",
        "the saved slot must be addressed by its canonical tag"
    );
    assert_eq!(body["locale"], "zh-CN");

    // The write must land on the canonical row — the one a zh-CN lookup key reads —
    // not on a dead lowercase twin.
    let stored: String = sqlx::query_scalar(
        "SELECT content FROM email_templates WHERE realm_id = $1 AND type = 'login_otp:zh-CN'",
    )
    .bind(&ctx._realm_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .unwrap();
    assert!(stored.contains("小写保存"));

    let dead_twins: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM email_templates WHERE realm_id = $1 AND type = 'login_otp:zh-cn'",
    )
    .bind(&ctx._realm_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .unwrap();
    assert_eq!(dead_twins, 0, "no non-canonical twin row may be created");
}

// US-ET-002
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_email_template_upsert_invalid_rejected_old_row_intact(
    ctx: &mut TestContext,
) {
    let app = ctx.create_unified_test_router();
    let (token, user_id) = create_admin_session_with_user(ctx, "tmpl-invalid@test.com", 1800).await;
    grant_realm_admin_role(ctx, &user_id).await;

    let resp = app
        .clone()
        .oneshot(template_request(
            "PUT",
            &token,
            "login_otp:zh-CN",
            Some(login_otp_body("有效模板 {{brand_name}} {{code}}")),
        ))
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "baseline valid save must pass"
    );

    // Unsupported variable → 400 locating the offending field.
    for (field, body) in [
        ("subject", login_otp_body("x {{user_email}}")),
        (
            "text",
            template_body(
                "有效主题",
                "{{brand_name}} {{realm_name}}",
                "<p>{{brand_name}}</p><p>{{code}}</p>",
            ),
        ),
    ] {
        let resp = app
            .clone()
            .oneshot(template_request(
                "PUT",
                &token,
                "login_otp:zh-CN",
                Some(body),
            ))
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::BAD_REQUEST,
            "unsupported variable must be rejected"
        );
        let body: serde_json::Value = crate::tests::response_json(resp).await;
        assert_eq!(body["field"], field, "400 must locate the offending field");
        assert!(
            body["message"]
                .as_str()
                .unwrap_or("")
                .contains("unsupported email template variable"),
            "message must carry the concrete reason, got: {body}"
        );
    }

    let resp = app
        .clone()
        .oneshot(template_request(
            "PUT",
            &token,
            "login_otp:zh-CN",
            Some(login_otp_body("x {{code")),
        ))
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::BAD_REQUEST,
        "unclosed placeholder must be rejected"
    );
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    assert_eq!(body["field"], "subject");
    assert!(body["message"].as_str().unwrap_or("").contains("unclosed"));

    let stored: String = sqlx::query_scalar(
        "SELECT content FROM email_templates WHERE realm_id = $1 AND type = 'login_otp:zh-CN'",
    )
    .bind(&ctx._realm_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .unwrap();
    assert!(
        stored.contains("有效模板"),
        "rejected saves must not touch the last valid row, got: {stored}"
    );
}

// US-ET-001
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_email_template_upsert_rejects_platform_and_bad_tags(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let (token, user_id) = create_admin_session_with_user(ctx, "tmpl-badtags@test.com", 1800).await;
    grant_realm_admin_role(ctx, &user_id).await;

    let long_tag = format!("verify_email:{}", "a".repeat(36));
    for template_type in [
        "signup_verify",
        "welcome",
        "verify_email:",
        "verify_email:zh:CN",
        "verify_email:zh CN",
        long_tag.as_str(),
    ] {
        let resp = app
            .clone()
            .oneshot(template_request(
                "PUT",
                &token,
                template_type,
                Some(template_body(
                    "s",
                    "{{brand_name}} {{action_url}}",
                    "<p>{{brand_name}}</p>",
                )),
            ))
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::BAD_REQUEST,
            "template type {template_type} must be rejected"
        );
        let body: serde_json::Value = crate::tests::response_json(resp).await;
        assert_eq!(
            body["field"], "templateType",
            "type/tag rejections must point at templateType, got: {body}"
        );
    }

    let resp = app
        .clone()
        .oneshot(template_request(
            "PUT",
            &token,
            "not_a_kind",
            Some(template_body("s", "t", "<p>h</p>")),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

    // Subject CR/LF (header injection vector) → 400 on subject; html keeps its newlines.
    let resp = app
        .oneshot(template_request(
            "PUT",
            &token,
            "verify_email",
            Some(json!({
                "subject": "line one\r\nBcc: victim@example.test",
                "text": "{{brand_name}} {{action_url}}",
                "html": "<p>{{brand_name}}</p>"
            })),
        ))
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::BAD_REQUEST,
        "subject CR/LF must be rejected at save"
    );
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    assert_eq!(body["field"], "subject");
    assert!(body["message"].as_str().unwrap_or("").contains("CR/LF"));
}

// US-ET-003
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_email_template_delete_fallback_chain_and_repeat_404(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let (token, user_id) = create_admin_session_with_user(ctx, "tmpl-delete@test.com", 1800).await;
    grant_realm_admin_role(ctx, &user_id).await;

    // A global row gives the base-slot fallback a non-builtin level to land on.
    sqlx::query("INSERT INTO email_templates (realm_id, type, content) VALUES (NULL, 'verify_email', $1)")
        .bind(json!({"subject": "global fallback", "text": "{{brand_name}}", "html": "<p>{{brand_name}}</p>"}).to_string())
        .execute(&ctx._app_state.pool)
        .await
        .unwrap();
    let base_body = template_body(
        "租户基础模板",
        "{{brand_name}} {{action_url}}",
        "<p>{{brand_name}}</p>",
    );
    for template_type in ["verify_email", "verify_email:zh-CN"] {
        let resp = app
            .clone()
            .oneshot(template_request(
                "PUT",
                &token,
                template_type,
                Some(base_body.clone()),
            ))
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::OK,
            "setup upsert for {template_type}"
        );
    }

    let resp = app
        .clone()
        .oneshot(template_request(
            "DELETE",
            &token,
            "verify_email:zh-CN",
            None,
        ))
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "deleting an existing variant returns 200"
    );
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    assert_eq!(
        body["fallbackSource"], "tenant",
        "variant delete falls back to the tenant base row"
    );
    assert_eq!(body["fallbackContent"]["subject"], "租户基础模板");
    assert_eq!(body["templateType"], "verify_email:zh-CN");

    let resp = app
        .clone()
        .oneshot(template_request("DELETE", &token, "verify_email", None))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    assert_eq!(
        body["fallbackSource"], "global",
        "base delete falls back to the global row"
    );
    assert_eq!(body["fallbackContent"]["subject"], "global fallback");

    let resp = app
        .oneshot(template_request("DELETE", &token, "verify_email", None))
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::NOT_FOUND,
        "deleting a missing row must 404"
    );
}

// US-ET-001..004
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_email_template_regular_user_forbidden_on_all_endpoints(
    ctx: &mut TestContext,
) {
    let app = ctx.create_unified_test_router();
    // No realm-admin role granted: settings.view/manage must both refuse.
    let (token, _user_id) =
        create_admin_session_with_user(ctx, "tmpl-forbidden@test.com", 1800).await;

    let cases = [
        ("GET", get_list_request(&token)),
        (
            "PUT",
            template_request(
                "PUT",
                &token,
                "verify_email",
                Some(template_body("s", "t", "<p>h</p>")),
            ),
        ),
        (
            "DELETE",
            template_request("DELETE", &token, "verify_email", None),
        ),
        (
            "PREVIEW",
            preview_request(&token, "login_otp", login_otp_body("s")),
        ),
    ];
    for (label, request) in cases {
        let resp = app.clone().oneshot(request).await.unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::FORBIDDEN,
            "{label} without settings permission must be 403"
        );
    }
}

// US-ET-002
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_email_template_cross_tenant_rows_isolated(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let (token, user_id) =
        create_admin_session_with_user(ctx, "tmpl-isolation@test.com", 1800).await;
    grant_realm_admin_role(ctx, &user_id).await;

    sqlx::query("INSERT INTO email_templates (realm_id, type, content) VALUES ('other-realm-tmpl', 'verify_email', $1)")
        .bind(json!({"subject": "other tenant secret subject", "text": "t", "html": "<p>h</p>"}).to_string())
        .execute(&ctx._app_state.pool)
        .await
        .unwrap();

    let resp = app.clone().oneshot(get_list_request(&token)).await.unwrap();
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    let serialized = body.to_string();
    assert!(
        !serialized.contains("other tenant secret subject"),
        "other realms' template content must never appear in this realm's list"
    );
    let verify = body
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["templateType"] == "verify_email")
        .unwrap();
    assert_eq!(
        verify["source"], "builtin",
        "another realm's row must not count as this realm's source"
    );

    // Deleting "our" type when only another realm owns a row → 404 (existence not leaked).
    let resp = app
        .clone()
        .oneshot(template_request("DELETE", &token, "verify_email", None))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);

    let other_rows: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM email_templates WHERE realm_id = 'other-realm-tmpl'",
    )
    .fetch_one(&ctx._app_state.pool)
    .await
    .unwrap();
    assert_eq!(other_rows, 1, "the other realm's row must be untouched");
}

// US-ET-004
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_email_template_preview_no_side_effects_and_channel_independent(
    ctx: &mut TestContext,
) {
    let app = ctx.create_unified_test_router();
    let (token, user_id) = create_admin_session_with_user(ctx, "tmpl-preview@test.com", 1800).await;
    grant_realm_admin_role(ctx, &user_id).await;

    let rows_before: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM email_templates WHERE realm_id = $1")
            .bind(&ctx._realm_id)
            .fetch_one(&ctx._app_state.pool)
            .await
            .unwrap();

    let resp = app
        .clone()
        .oneshot(preview_request(
            &token,
            "login_otp",
            login_otp_body("预览 {{brand_name}}"),
        ))
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "preview of a valid draft returns 200"
    );
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    assert!(
        body["text"].as_str().unwrap_or("").contains("123456"),
        "the sample code must be rendered into the preview body"
    );
    assert!(
        !body["text"].as_str().unwrap_or("").contains("{{code}}"),
        "preview renders variables, not placeholders"
    );
    assert!(
        body["subject"].as_str().unwrap_or("").contains("预览"),
        "subject renders the draft copy"
    );

    let rows_after: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM email_templates WHERE realm_id = $1")
            .bind(&ctx._realm_id)
            .fetch_one(&ctx._app_state.pool)
            .await
            .unwrap();
    assert_eq!(
        rows_after, rows_before,
        "preview must not write any template row"
    );

    // Channel independence: even with the email config removed, preview stays usable.
    delete_email_config_direct(&ctx._app_state.pool, &ctx._realm_id).await;
    let resp = app
        .clone()
        .oneshot(preview_request(
            &token,
            "login_otp",
            login_otp_body("预览 {{brand_name}}"),
        ))
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::OK,
        "preview must not depend on the email channel"
    );

    // invalid drafts get a deterministic field-level 400, not an empty render.
    let resp = app
        .oneshot(preview_request(
            &token,
            "login_otp",
            login_otp_body("x {{realm_name}}"),
        ))
        .await
        .unwrap();
    assert_eq!(
        resp.status(),
        StatusCode::BAD_REQUEST,
        "invalid preview content must be rejected"
    );
    let body: serde_json::Value = crate::tests::response_json(resp).await;
    assert_eq!(body["field"], "subject");
    assert!(
        body["message"]
            .as_str()
            .unwrap_or("")
            .contains("unsupported email template variable"),
        "preview rejection must explain why, got: {body}"
    );
}

// 审计沿既有 realm_config.update/delete 流。
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_email_template_upsert_and_delete_are_audited(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let (token, user_id) = create_admin_session_with_user(ctx, "tmpl-audit@test.com", 1800).await;
    grant_realm_admin_role(ctx, &user_id).await;

    let resp = app
        .clone()
        .oneshot(template_request(
            "PUT",
            &token,
            "reset_password:fr",
            Some(template_body(
                "Réinitialisez {{brand_name}}",
                "{{brand_name}} {{action_url}}",
                "<p>{{brand_name}}</p>",
            )),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let resp = app
        .clone()
        .oneshot(template_request(
            "DELETE",
            &token,
            "reset_password:fr",
            None,
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let updates: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit_events
         WHERE realm_id = $1 AND action = 'realm_config.update'
           AND details->>'template_type' = 'reset_password:fr'",
    )
    .bind(&ctx._realm_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .unwrap();
    assert_eq!(
        updates, 1,
        "template save must be audited like other realm config writes"
    );

    let deletes: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit_events
         WHERE realm_id = $1 AND action = 'realm_config.delete'
           AND details->>'template_type' = 'reset_password:fr'",
    )
    .bind(&ctx._realm_id)
    .fetch_one(&ctx._app_state.pool)
    .await
    .unwrap();
    assert_eq!(
        deletes, 1,
        "template delete must be audited like other realm config deletes"
    );
}
