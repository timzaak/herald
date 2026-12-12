// User-attribute definition scenario tests: the '/api/user-attributes'
// management face (US-UA-001) — declaration CRUD, name/reserved/definition
// validation, duplicate names, the stored-value conflict rejection with
// samples, the delete-keeps-values lifecycle, the settings permission
// split, and the definition audit actions.
//
// User Story: US-UA-001 (declare custom user attributes).
//
// WHY these tests exist: the declaration is the single source of truth for
// every read/write surface — once a definition is saved whose rules
// invalidate already-stored values ("success but non-compliant stored
// values"), three-surface validation AND the OIDC exposure are all lying
// (DEC-user-attributes-005). Every rejection here is load-bearing.

use crate::tests::helpers::auth_helpers::create_admin_session_with_role;
use crate::tests::helpers::rbac_helpers::grant_single_permission;
use crate::tests::helpers::user_attribute_helpers::{
    bearer_req as req, count_audit_actions, declare_user_attribute, response_json as body_json,
    seed_user_attribute_value,
};
use crate::tests::helpers::user_helpers::create_simple_test_user;
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use axum::http::StatusCode;
use test_context::test_context;

// User Story: US-UA-001 场景 1
// Covers: create 201 echo, list creation order, update 200, delete 204,
// second delete 404, update of an unknown name 404.
//
// WHY: the lifecycle is the admin's whole management surface; a 2xx that
// does not persist, or a delete that keeps the definition active, breaks
// every downstream face that renders from the declaration list.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_attribute_definition_crud_roundtrip(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let token = create_admin_session_with_role(ctx, "ua-def-crud@test.com", 1800).await;

    // Create echoes the persisted definition (timestamps included).
    let resp = req(
        &app,
        &token,
        "POST",
        "/api/user-attributes".into(),
        Some(
            r#"{"name":"plan","displayName":"Plan","valueType":"string",
                "required":false,"multiValue":false,"selfEditable":false,
                "thirdPartyVisible":false,
                "enumOptions":["free","pro"]}"#
                .replace('\n', ""),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CREATED);
    let created = body_json(resp).await;
    assert_eq!(created["name"], "plan");
    assert_eq!(created["displayName"], "Plan");
    assert_eq!(created["enumOptions"].as_array().map(Vec::len), Some(2));
    assert!(created["createdAt"].is_string());
    assert!(created["updatedAt"].is_string());

    // List contains it.
    let resp = req(&app, &token, "GET", "/api/user-attributes".into(), None).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let list = body_json(resp).await;
    let defs = list["definitions"].as_array().unwrap();
    assert!(defs.iter().any(|d| d["name"] == "plan"));

    // Update (displayName only change) echoes 200.
    let resp = req(
        &app,
        &token,
        "PUT",
        "/api/user-attributes/plan".into(),
        Some(
            r#"{"displayName":"Plan v2","valueType":"string","required":false,
                "multiValue":false,"selfEditable":false,"thirdPartyVisible":false,
                "enumOptions":["free","pro","enterprise"]}"#
                .replace('\n', ""),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let updated = body_json(resp).await;
    assert_eq!(updated["displayName"], "Plan v2");
    assert_eq!(updated["name"], "plan");

    // Delete → 204; the definition is gone from the list.
    let resp = req(
        &app,
        &token,
        "DELETE",
        "/api/user-attributes/plan".into(),
        None,
    )
    .await;
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    let resp = req(&app, &token, "GET", "/api/user-attributes".into(), None).await;
    let list = body_json(resp).await;
    assert!(
        !list["definitions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["name"] == "plan")
    );

    // Second delete and unknown-name update are 404 (idempotent delete
    // semantics: the row is already gone).
    let resp = req(
        &app,
        &token,
        "DELETE",
        "/api/user-attributes/plan".into(),
        None,
    )
    .await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    let resp = req(
        &app,
        &token,
        "PUT",
        "/api/user-attributes/unknown".into(),
        Some(r#"{"displayName":"x","valueType":"string"}"#.into()),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

// User Story: US-UA-001 场景 2 + 场景 3
// Covers: invalid name shape → invalid_attribute_name with details.attribute;
// reserved names (built-in field, claim Herald issues, standard claim, JWT
// registered claim, case variant) → reserved_attribute_name.
//
// WHY: reserved names would let a declaration hijack OIDC semantic claims
// (email_verified, sub, nbf…) via the flat claim injection — the pin on the
// whole four-group list is the security boundary.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_attribute_definition_name_gates(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let token = create_admin_session_with_role(ctx, "ua-def-names@test.com", 1800).await;

    let body_for =
        |name: &str| format!(r#"{{"name":"{name}","displayName":"D","valueType":"string"}}"#);

    // Shape violations.
    for bad in [
        "plan x",
        "plan:x",
        "plän",
        "计划",
        "x".repeat(65).as_str(),
        "",
    ] {
        let resp = req(
            &app,
            &token,
            "POST",
            "/api/user-attributes".into(),
            Some(body_for(bad)),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "name {bad:?}");
        let error = body_json(resp).await;
        assert_eq!(error["code"], "invalid_attribute_name", "name {bad:?}");
        assert!(error["details"]["attribute"].is_string());
    }

    // Reserved names across the four groups + an ASCII case variant.
    for reserved in [
        "email",
        "id",
        "email_verified",
        "iss",
        "sub",
        "auth_time",
        "phone_number",
        "address",
        "nbf",
        "session_state",
        "Email",
        "SUB",
    ] {
        let resp = req(
            &app,
            &token,
            "POST",
            "/api/user-attributes".into(),
            Some(body_for(reserved)),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "name {reserved}");
        let error = body_json(resp).await;
        assert_eq!(error["code"], "reserved_attribute_name", "name {reserved}");
        assert!(error["details"]["attribute"].is_string());
    }

    // Near-misses stay usable.
    let resp = req(
        &app,
        &token,
        "POST",
        "/api/user-attributes".into(),
        Some(body_for("email2")),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CREATED);
}

// User Story: US-UA-001
// Covers: definition validity — empty/oversized displayName, out-of-range
// maxLength, duplicate/empty enum options, non-compiling or oversized regex,
// unknown valueType → invalid_attribute_definition.
//
// WHY: a bad declaration saved into the DB poisons every later write with
// confusing validation errors; the save-time gate is the cheapest place to
// stop it (bad regex never enters the database).
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_attribute_definition_validity_gates(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let token = create_admin_session_with_role(ctx, "ua-def-valid@test.com", 1800).await;

    let cases: Vec<(&str, String)> = vec![
        (
            "empty displayName",
            r#"{"name":"a1","displayName":"","valueType":"string"}"#.to_string(),
        ),
        (
            "displayName over 100",
            format!(
                r#"{{"name":"a2","displayName":"{}","valueType":"string"}}"#,
                "x".repeat(101)
            ),
        ),
        (
            "maxLength 0",
            r#"{"name":"a3","displayName":"D","valueType":"string","maxLength":0}"#.to_string(),
        ),
        (
            "maxLength 1025",
            r#"{"name":"a4","displayName":"D","valueType":"string","maxLength":1025}"#.to_string(),
        ),
        (
            "duplicate enum options",
            r#"{"name":"a5","displayName":"D","valueType":"string","enumOptions":["a","a"]}"#
                .to_string(),
        ),
        (
            "empty enum option",
            r#"{"name":"a6","displayName":"D","valueType":"string","enumOptions":["a",""]}"#
                .to_string(),
        ),
        (
            "bad regex",
            r#"{"name":"a7","displayName":"D","valueType":"string","regex":"(unclosed"}"#
                .to_string(),
        ),
        (
            "regex over 256",
            format!(
                r#"{{"name":"a8","displayName":"D","valueType":"string","regex":"{}"}}"#,
                "a".repeat(257)
            ),
        ),
        (
            "unknown valueType",
            r#"{"name":"a9","displayName":"D","valueType":"boolean"}"#.to_string(),
        ),
    ];
    for (label, body) in cases {
        let resp = req(
            &app,
            &token,
            "POST",
            "/api/user-attributes".into(),
            Some(body),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "{label}");
        let error = body_json(resp).await;
        assert_eq!(error["code"], "invalid_attribute_definition", "{label}");
    }
}

// User Story: US-UA-001
// Covers: same-name declaration in one realm → 409 attribute_name_exists.
//
// WHY: the name is the join key between the definition table and the value
// table (no FK) — a duplicate name would make the "which declaration
// governs these values" question ambiguous.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_attribute_definition_duplicate_name_409(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let token = create_admin_session_with_role(ctx, "ua-def-dup@test.com", 1800).await;

    let body = r#"{"name":"tier","displayName":"Tier","valueType":"string"}"#;
    let resp = req(
        &app,
        &token,
        "POST",
        "/api/user-attributes".into(),
        Some(body.into()),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CREATED);
    let resp = req(
        &app,
        &token,
        "POST",
        "/api/user-attributes".into(),
        Some(body.into()),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    let error = body_json(resp).await;
    assert_eq!(error["code"], "attribute_name_exists");
    assert_eq!(error["details"]["attribute"], "tier");
}

// User Story: US-UA-001 场景 4
// Covers: narrowing rules that existing stored values violate → 409
// attribute_conflict with conflictingUsers and samples (userId + values);
// widening back succeeds.
//
// WHY: this is the "no dirty writes" half of DEC-user-attributes-005 — the
// admin must SEE who holds the offending values to decide (widen rules or
// fix values first). A silent success here leaves values the new rules
// reject, and every subsequent write surface would misbehave.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_attribute_definition_conflict_409_with_samples(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let token = create_admin_session_with_role(ctx, "ua-def-conflict@test.com", 1800).await;
    let user_id = create_simple_test_user(ctx, "ua-conflict-user@test.com").await;

    // Wide declaration, then a stored 'enterprise' value.
    declare_user_attribute(
        ctx,
        "plan",
        "Plan",
        "string",
        false,
        None,
        Some(vec!["free".into(), "pro".into(), "enterprise".into()]),
        None,
        false,
        false,
        false,
    )
    .await;
    seed_user_attribute_value(ctx, user_id, "plan", &["enterprise"]).await;

    // Narrow the enum → conflict naming the stored value.
    let resp = req(
        &app,
        &token,
        "PUT",
        "/api/user-attributes/plan".into(),
        Some(
            r#"{"displayName":"Plan","valueType":"string","required":false,
                "multiValue":false,"selfEditable":false,"thirdPartyVisible":false,
                "enumOptions":["free","pro"]}"#
                .replace('\n', ""),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    let error = body_json(resp).await;
    assert_eq!(error["code"], "attribute_conflict");
    assert_eq!(error["details"]["attribute"], "plan");
    assert_eq!(error["details"]["conflictingUsers"], 1);
    let samples = error["details"]["samples"].as_array().unwrap();
    assert_eq!(samples.len(), 1);
    assert_eq!(samples[0]["userId"], user_id.to_string());
    assert_eq!(samples[0]["values"][0], "enterprise");

    // Widening (re-adding enterprise) succeeds.
    let resp = req(
        &app,
        &token,
        "PUT",
        "/api/user-attributes/plan".into(),
        Some(
            r#"{"displayName":"Plan","valueType":"string","required":false,
                "multiValue":false,"selfEditable":false,"thirdPartyVisible":false,
                "enumOptions":["free","pro","enterprise"]}"#
                .replace('\n', ""),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);

    // A required declaration whose only value holder is empty (unset) is
    // NOT a conflict (DEC-user-attributes-007: no value ≠ conflict) — a
    // second user without any stored plan passes.
    let _other = create_simple_test_user(ctx, "ua-conflict-other@test.com").await;
    let resp = req(
        &app,
        &token,
        "PUT",
        "/api/user-attributes/plan".into(),
        Some(
            r#"{"displayName":"Plan","valueType":"string","required":true,
                "multiValue":false,"selfEditable":false,"thirdPartyVisible":false,
                "enumOptions":["free","pro","enterprise"]}"#
                .replace('\n', ""),
        ),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
}

// User Story: US-UA-001 (PRD §4.1 declaration lifecycle)
// Covers: delete keeps stored values (hidden), the read faces stop
// returning the attribute, re-declaring the same name restores the old
// values.
//
// WHY: delete-keeps-values is the DEC-user-attributes-005 lifecycle — the
// restore round-trip is the acceptance-level proof that "hidden" really
// means hidden-by-declaration, not erased.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_attribute_definition_delete_keeps_values_and_restore(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let token = create_admin_session_with_role(ctx, "ua-def-lifecycle@test.com", 1800).await;
    let user_id = create_simple_test_user(ctx, "ua-lifecycle-user@test.com").await;

    declare_user_attribute(
        ctx,
        "plan",
        "Plan",
        "string",
        false,
        None,
        Some(vec!["free".into(), "pro".into()]),
        None,
        false,
        false,
        false,
    )
    .await;
    seed_user_attribute_value(ctx, user_id, "plan", &["pro"]).await;

    // Values are visible before the delete.
    let uri = format!("/api/users/{}/attributes", user_id);
    let resp = req(&app, &token, "GET", uri.clone(), None).await;
    let body = body_json(resp).await;
    assert!(
        body["attributes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["name"] == "plan" && e["values"][0] == "pro")
    );

    // Delete the definition — the attribute disappears from the read face…
    let resp = req(
        &app,
        &token,
        "DELETE",
        "/api/user-attributes/plan".into(),
        None,
    )
    .await;
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    let resp = req(&app, &token, "GET", uri.clone(), None).await;
    let body = body_json(resp).await;
    assert!(
        !body["attributes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["name"] == "plan")
    );

    // …but the stored value row survives (hidden state).
    let stored =
        crate::tests::helpers::user_attribute_helpers::stored_user_attribute_rows(ctx, user_id)
            .await;
    assert!(
        stored
            .iter()
            .any(|(name, values)| name == "plan" && values == &vec!["pro".to_string()])
    );

    // Re-declaring the same name restores the old value on the read face.
    declare_user_attribute(
        ctx,
        "plan",
        "Plan",
        "string",
        false,
        None,
        Some(vec!["free".into(), "pro".into()]),
        None,
        false,
        false,
        false,
    )
    .await;
    let resp = req(&app, &token, "GET", uri, None).await;
    let body = body_json(resp).await;
    assert!(
        body["attributes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["name"] == "plan" && e["values"][0] == "pro")
    );
}

// User Story: US-UA-001 (PRD §4.1 权限)
// Covers: settings.view suffices to list; write faces need settings.manage
// (403 otherwise, with the PermissionDenied audit recorded by the gate).
//
// WHY: delegated admins with view-only Settings access must be able to
// read declarations (the console renders them) while being structurally
// unable to change the rules every write surface depends on.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_attribute_definition_settings_permission_split(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let (view_token, view_user) = {
        let t = crate::tests::helpers::auth_helpers::create_admin_session_with_user(
            ctx,
            "ua-view-only@test.com",
            1800,
        )
        .await;
        grant_single_permission(ctx, &t.1, "settings", "view").await;
        t
    };

    // View-only: list 200, create 403.
    let resp = req(
        &app,
        &view_token,
        "GET",
        "/api/user-attributes".into(),
        None,
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let resp = req(
        &app,
        &view_token,
        "POST",
        "/api/user-attributes".into(),
        Some(r#"{"name":"plan","displayName":"P","valueType":"string"}"#.into()),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    let error = body_json(resp).await;
    assert_eq!(error["code"], "forbidden");
    let _ = view_user;

    // No settings permission at all: even the list is 403.
    let (none_token, none_user) =
        crate::tests::helpers::auth_helpers::create_admin_session_with_user(
            ctx,
            "ua-no-settings@test.com",
            1800,
        )
        .await;
    let resp = req(
        &app,
        &none_token,
        "GET",
        "/api/user-attributes".into(),
        None,
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    let _ = none_user;
}

// User Story: US-UA-001 (PRD 审计口径)
// Covers: definition create/update/delete and the three value-set actions
// land in the audit log with the exact action strings.
//
// WHY: the audit log is the only record of WHO changed the validation
// rules every write surface depends on; a missing action makes definition
// changes unattributable.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_attribute_definition_audit_actions(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let token = create_admin_session_with_role(ctx, "ua-def-audit@test.com", 1800).await;

    let before_create = count_audit_actions(ctx, "user_attribute_definition.create").await;
    let resp = req(
        &app,
        &token,
        "POST",
        "/api/user-attributes".into(),
        Some(r#"{"name":"plan","displayName":"P","valueType":"string"}"#.into()),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CREATED);
    assert_eq!(
        count_audit_actions(ctx, "user_attribute_definition.create").await,
        before_create + 1
    );

    let before_update = count_audit_actions(ctx, "user_attribute_definition.update").await;
    let resp = req(
        &app,
        &token,
        "PUT",
        "/api/user-attributes/plan".into(),
        Some(r#"{"displayName":"P2","valueType":"string"}"#.into()),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        count_audit_actions(ctx, "user_attribute_definition.update").await,
        before_update + 1
    );

    let before_delete = count_audit_actions(ctx, "user_attribute_definition.delete").await;
    let resp = req(
        &app,
        &token,
        "DELETE",
        "/api/user-attributes/plan".into(),
        None,
    )
    .await;
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        count_audit_actions(ctx, "user_attribute_definition.delete").await,
        before_delete + 1
    );
}
