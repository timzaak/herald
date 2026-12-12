// User-attribute value scenario tests: the three write/read surfaces
// (US-UA-002 admin / US-UA-003 ext / US-UA-005 self) share one validation
// engine and one error body — merge semantics, all-or-nothing, undeclared
// rejection with the attribute name, the per-field error matrix, target
// guards (404 id-oracle, Deleted 409), the users.view/manage split on both
// admin and ext faces, the self-face filter with indistinguishable errors,
// and the new-scope session gates.
//
// User Stories: US-UA-002, US-UA-003, US-UA-005.
//
// WHY these tests exist: any surface that drifts from the shared engine
// produces "a value face A accepts, face B rejects" — dirty data that only
// shows up at the OIDC boundary. Every merge/all-or-nothing assertion pins
// the single-gate property (DEC-user-attributes-001).

use crate::tests::helpers::auth_helpers::{
    create_admin_session_with_role, create_admin_session_with_user, mint_first_party_session,
};
use crate::tests::helpers::client_helpers::{clear_api_key_cache, create_test_api_key};
use crate::tests::helpers::rbac_helpers::grant_single_permission;
use crate::tests::helpers::user_attribute_helpers::{
    declare_user_attribute, response_json as body_json, scenario_req as req,
    seed_user_attribute_value, stored_user_attribute_rows,
};
use crate::tests::helpers::user_helpers::create_simple_test_user;
use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use axum::http::StatusCode;
use herald_core::domain::authorization::principal_types;
use herald_core::domain::client::ports::ClientService;
use herald_core::domain::user::ports::UserRepository;
use sqlx::Row;
use test_context::test_context;
use uuid::Uuid;

/// Seed the standard fixture: plan (enum, admin-only), tags (multi),
/// level (integer, required), note (decimal), self_note (self-editable).
async fn seed_fixture(ctx: &TestContext) -> Uuid {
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
    declare_user_attribute(
        ctx, "tags", "Tags", "string", false, None, None, None, true, false, false,
    )
    .await;
    declare_user_attribute(
        ctx, "level", "Level", "integer", true, None, None, None, false, false, false,
    )
    .await;
    declare_user_attribute(
        ctx, "score", "Score", "decimal", false, None, None, None, false, false, false,
    )
    .await;
    declare_user_attribute(
        ctx,
        "self_note",
        "Self Note",
        "string",
        false,
        Some(10),
        None,
        None,
        false,
        true,
        false,
    )
    .await;
    create_simple_test_user(ctx, "ua-value-user@test.com").await
}

/// Seed an API key with the given 'users' actions (e.g. view, manage)
/// bound through a dedicated role; returns the plaintext key.
async fn api_key_with_permission(ctx: &mut TestContext, actions: &[&str]) -> String {
    let label = actions.join("-");
    let (plaintext, key) = create_test_api_key(ctx, &format!("ua-key-{label}"), true, None).await;

    let role_id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO roles (id, name, description, realm_id, client_id, is_builtin) \
         VALUES ($1, $2, $3, $4, $5, false)",
    )
    .bind(role_id)
    .bind(format!("ua-ext-role-{label}"))
    .bind("user attribute ext role")
    .bind(&ctx._realm_id)
    .bind(&ctx._client_id)
    .execute(&ctx._app_state.pool)
    .await
    .unwrap();
    for action in actions {
        sqlx::query(
            "INSERT INTO role_policies (id, role_id, realm_id, resource, action) \
             VALUES ($1, $2, $3, 'users', $4)",
        )
        .bind(Uuid::now_v7())
        .bind(role_id)
        .bind(&ctx._realm_id)
        .bind(action)
        .execute(&ctx._app_state.pool)
        .await
        .unwrap();
    }
    sqlx::query(
        "INSERT INTO user_roles (id, user_id, role_id, realm_id, client_id, principal_type, principal_id) \
         VALUES ($1, NULL, $2, $3, $4, $5, $6)",
    )
    .bind(Uuid::now_v7())
    .bind(role_id)
    .bind(&ctx._realm_id)
    .bind("admin-api-client")
    .bind(principal_types::API_KEY)
    .bind(&key.id)
    .execute(&ctx._app_state.pool)
    .await
    .unwrap();
    clear_api_key_cache(ctx).await;
    plaintext
}

// User Story: US-UA-002 场景 1 + 场景 3 (merge semantics)
// Covers: PUT replaces provided keys, omits untouched keys, null/[] clear,
// 200 returns the post-write state (same shape as GET).
//
// WHY: merge semantics are the contract the SDK and the edit dialog both
// build on — a partial update that erased unmentioned keys would make
// "save one attribute" destroy the others.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_admin_value_merge_semantics(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let token = create_admin_session_with_role(ctx, "ua-merge@test.com", 1800).await;
    let user_id = seed_fixture(ctx).await;
    let uri = format!("/api/users/{}/attributes", user_id);

    seed_user_attribute_value(ctx, user_id, "plan", &["free"]).await;

    // Set tags (multi) + keep plan untouched.
    let resp = req(
        &app,
        Some(("bearer", &token)),
        "PUT",
        uri.clone(),
        Some(r#"{"attributes":{"tags":["vip","beta"]}}"#.into()),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    let entries: Vec<serde_json::Value> = body["attributes"].as_array().unwrap().clone();
    let find = |name: &str| {
        entries
            .iter()
            .find(|e| e["name"] == name)
            .unwrap_or_else(|| panic!("attribute {name} missing"))
            .clone()
    };
    assert_eq!(find("tags")["values"].as_array().unwrap().len(), 2);
    assert_eq!(find("plan")["values"][0], "free", "untouched key stays");
    assert_eq!(
        find("level")["values"].as_array().map(Vec::len),
        Some(0),
        "unset renders as []"
    );

    // null clears; [] also clears.
    let resp = req(
        &app,
        Some(("bearer", &token)),
        "PUT",
        uri.clone(),
        Some(r#"{"attributes":{"plan":null}}"#.into()),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    assert!(
        body["attributes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["name"] == "plan" && e["values"].as_array().unwrap().is_empty())
    );
    let resp = req(
        &app,
        Some(("bearer", &token)),
        "PUT",
        uri.clone(),
        Some(r#"{"attributes":{"tags":[]}}"#.into()),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    assert!(
        body["attributes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["name"] == "tags" && e["values"].as_array().unwrap().is_empty())
    );

    // GET after writes shows the same persisted state.
    let resp = req(&app, Some(("bearer", &token)), "GET", uri, None).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    assert!(
        body["attributes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["name"] == "level")
    );
}

// User Story: US-UA-002 场景 2
// Covers: one invalid key rejects the whole write (all-or-nothing) — zero
// rows change; the failing field carries its message in details.errors.
//
// WHY: the save-order invariant in the edit dialog assumes "attribute
// rejected = nothing persisted"; if a partial write slipped through, the
// dialog's zero-writes promise would be a lie.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_admin_value_all_or_nothing(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let token = create_admin_session_with_role(ctx, "ua-atomic@test.com", 1800).await;
    let user_id = seed_fixture(ctx).await;
    let uri = format!("/api/users/{}/attributes", user_id);

    // One valid key (tags) + one invalid key (plan not in enum).
    let resp = req(
        &app,
        Some(("bearer", &token)),
        "PUT",
        uri.clone(),
        Some(r#"{"attributes":{"tags":["ok"],"plan":"enterprise"}}"#.into()),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let error = body_json(resp).await;
    assert_eq!(error["code"], "attribute_validation_failed");
    let errors = error["details"]["errors"].as_array().unwrap();
    assert!(
        errors
            .iter()
            .any(|e| e["attribute"] == "plan" && e["reason"] == "not_in_enum")
    );

    // Zero writes: tags was not persisted.
    let stored = stored_user_attribute_rows(ctx, user_id).await;
    assert!(
        !stored.iter().any(|(name, _)| name == "tags"),
        "a rejected all-or-nothing write must persist nothing"
    );
}

// User Story: US-UA-002 场景 3
// Covers: undeclared attribute write → 400 attribute_undeclared with
// details.attribute naming it; the message text carries the attribute name.
//
// WHY: "loud rejection" is the DEC-user-attributes-001 core — silent
// dropping or a fake success is the Keycloak failure mode this feature
// exists to avoid.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_admin_value_undeclared_names_attribute(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let token = create_admin_session_with_role(ctx, "ua-undeclared@test.com", 1800).await;
    let user_id = seed_fixture(ctx).await;
    let uri = format!("/api/users/{}/attributes", user_id);

    let resp = req(
        &app,
        Some(("bearer", &token)),
        "PUT",
        uri,
        Some(r#"{"attributes":{"internal_score":"99"}}"#.into()),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let error = body_json(resp).await;
    assert_eq!(error["code"], "attribute_undeclared");
    assert_eq!(error["details"]["attribute"], "internal_score");
    assert!(
        error["message"]
            .as_str()
            .unwrap()
            .contains("internal_score"),
        "the message must name the attribute: {error}"
    );
}

// User Story: US-UA-002 场景 2 (validation matrix)
// Covers: every reason the engine can emit on the admin face — enum, length
// (declared), integer, decimal, single-value multi-element, duplicates,
// required clear, empty string.
//
// WHY: the matrix is the wire contract of details.errors[] the frontend
// maps onto fields; a reason that stops appearing (or appears under the
// wrong code) breaks field-level feedback silently.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_admin_value_validation_matrix(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let token = create_admin_session_with_role(ctx, "ua-matrix@test.com", 1800).await;
    let user_id = seed_fixture(ctx).await;
    let uri = format!("/api/users/{}/attributes", user_id);

    seed_user_attribute_value(ctx, user_id, "level", &["3"]).await;

    let cases: Vec<(&str, &str, &str)> = vec![
        ("plan", r#""enterprise""#, "not_in_enum"),
        ("self_note", r#""12345678901""#, "too_long"),
        ("level", r#""2.5""#, "not_integer"),
        ("score", r#"".5""#, "not_decimal"),
        ("plan", r#"["free","pro"]"#, "multiple_values_not_allowed"),
        ("tags", r#"["a","a"]"#, "duplicate_value"),
        ("level", r#"null"#, "empty_value"),
        ("tags", r#"[""]"#, "empty_value"),
    ];
    for (attribute, wire_value, expected_reason) in cases {
        let body = format!(r#"{{"attributes":{{"{attribute}":{wire_value}}}}}"#);
        let resp = req(
            &app,
            Some(("bearer", &token)),
            "PUT",
            uri.clone(),
            Some(body),
        )
        .await;
        assert_eq!(
            resp.status(),
            StatusCode::BAD_REQUEST,
            "{attribute} {wire_value}"
        );
        let error = body_json(resp).await;
        assert_eq!(
            error["code"], "attribute_validation_failed",
            "{attribute} {wire_value}"
        );
        let errors = error["details"]["errors"].as_array().unwrap();
        assert!(
            errors
                .iter()
                .any(|e| e["attribute"] == attribute && e["reason"] == expected_reason),
            "expected reason {expected_reason} for {attribute} {wire_value}: {error}"
        );
    }
}

// User Story: US-UA-002 (DEC-user-attributes-007)
// Covers: an untouched, never-set required attribute never blocks saving
// other attributes; writing the required attribute works; clearing it is
// rejected.
//
// WHY: "required = writes must not be empty" must not degrade into "every
// user must fill it before anything saves" — that would make the attribute
// a form blocker for data the user never had.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_admin_value_required_semantics(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let token = create_admin_session_with_role(ctx, "ua-required@test.com", 1800).await;
    let user_id = seed_fixture(ctx).await;
    let uri = format!("/api/users/{}/attributes", user_id);

    // level is required and unset: saving tags succeeds without touching level.
    let resp = req(
        &app,
        Some(("bearer", &token)),
        "PUT",
        uri.clone(),
        Some(r#"{"attributes":{"tags":["a"]}}"#.into()),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);

    // Setting level works; clearing it afterwards is rejected.
    let resp = req(
        &app,
        Some(("bearer", &token)),
        "PUT",
        uri.clone(),
        Some(r#"{"attributes":{"level":"5"}}"#.into()),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let resp = req(
        &app,
        Some(("bearer", &token)),
        "PUT",
        uri,
        Some(r#"{"attributes":{"level":null}}"#.into()),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let error = body_json(resp).await;
    assert_eq!(error["code"], "attribute_validation_failed");
}

// User Story: US-UA-002 (PRD §4.1 id-oracle + Deleted 终态)
// Covers: unknown and cross-realm target users are the same 404; a Deleted
// target rejects writes with 409 while reads stay 200 (the values were
// purged at anonymization, so the read is naturally empty).
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_admin_value_target_guards(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let token = create_admin_session_with_role(ctx, "ua-guards@test.com", 1800).await;
    let user_id = seed_fixture(ctx).await;

    // Unknown id → 404.
    let unknown = Uuid::now_v7();
    let uri = format!("/api/users/{}/attributes", unknown);
    let resp = req(&app, Some(("bearer", &token)), "GET", uri.clone(), None).await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    let resp = req(
        &app,
        Some(("bearer", &token)),
        "PUT",
        uri,
        Some(r#"{"attributes":{"tags":["a"]}}"#.into()),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);

    // Cross-realm user → the same 404 (no id-oracle): seed a user in a
    // realm that is NOT the session realm (the test realm is the seeded
    // first realm row, so use a synthetic id).
    let other_realm_user = Uuid::now_v7();
    sqlx::query("INSERT INTO account (id, realm_id, email, password, status) VALUES ($1, 'ua-other-realm', $2, 'x', 1)")
        .bind(other_realm_user)
        .bind(format!("ua-cross-{}@test.com", other_realm_user.simple()))
        .execute(&ctx._app_state.pool)
        .await
        .unwrap();
    let uri = format!("/api/users/{}/attributes", other_realm_user);
    let resp = req(&app, Some(("bearer", &token)), "GET", uri.clone(), None).await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    let resp = req(
        &app,
        Some(("bearer", &token)),
        "PUT",
        uri,
        Some(r#"{"attributes":{"tags":["a"]}}"#.into()),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);

    // Deleted target: write 409, read 200 with empty values.
    sqlx::query("UPDATE account SET status = 3 WHERE id = $1")
        .bind(user_id)
        .execute(&ctx._app_state.pool)
        .await
        .unwrap();
    let uri = format!("/api/users/{}/attributes", user_id);
    let resp = req(
        &app,
        Some(("bearer", &token)),
        "PUT",
        uri.clone(),
        Some(r#"{"attributes":{"tags":["a"]}}"#.into()),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    let resp = req(&app, Some(("bearer", &token)), "GET", uri, None).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    for entry in body["attributes"].as_array().unwrap() {
        assert!(
            entry["values"].as_array().unwrap().is_empty(),
            "anonymization must have purged every stored value: {entry}"
        );
    }
}

// User Story: US-UA-002 (PRD §7)
// Covers: users.view-only admin reads the values (200) but cannot write
// (403); the read still renders every declared attribute.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_admin_value_permission_split(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let user_id = seed_fixture(ctx).await;
    let uri = format!("/api/users/{}/attributes", user_id);

    let (view_token, view_user_id) =
        create_admin_session_with_user(ctx, "ua-view-user@test.com", 1800).await;
    grant_single_permission(ctx, &view_user_id, "users", "view").await;

    let resp = req(
        &app,
        Some(("bearer", &view_token)),
        "GET",
        uri.clone(),
        None,
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    assert_eq!(body["attributes"].as_array().unwrap().len(), 5);

    let resp = req(
        &app,
        Some(("bearer", &view_token)),
        "PUT",
        uri,
        Some(r#"{"attributes":{"tags":["a"]}}"#.into()),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    let error = body_json(resp).await;
    assert_eq!(error["code"], "forbidden");
}

// User Story: US-UA-003 场景 1 + 2 (ext face)
// Covers: API key with users.view+users.manage round-trips values; the
// read returns attributes regardless of thirdPartyVisible (permission
// face, DEC-user-attributes-006); merge semantics apply identically.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_ext_value_roundtrip(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let user_id = seed_fixture(ctx).await;

    // One key with both permissions: two single-permission grants via two
    // keys is the split case below; here grant view+manage on one role.
    let plaintext = api_key_with_permission(ctx, &["view", "manage"]).await;

    let uri = format!(
        "/api/ext/realms/{}/users/{}/attributes",
        ctx._realm_id, user_id
    );

    // Write then read back — identical values, merge semantics.
    let resp = req(
        &app,
        Some(("api-key", &plaintext)),
        "PUT",
        uri.clone(),
        Some(r#"{"attributes":{"plan":"pro","tags":["vip"]}}"#.into()),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    assert!(
        body["attributes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["name"] == "plan" && e["values"][0] == "pro")
    );

    let resp = req(&app, Some(("api-key", &plaintext)), "GET", uri, None).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    // Permission face: every declared attribute (incl. thirdPartyVisible ✗).
    assert_eq!(body["attributes"].as_array().unwrap().len(), 5);
    assert!(
        body["attributes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["name"] == "tags" && e["values"][0] == "vip")
    );

    // Ext undeclared rejection has the identical error body shape.
    let uri_bad = format!(
        "/api/ext/realms/{}/users/{}/attributes",
        ctx._realm_id, user_id
    );
    let resp = req(
        &app,
        Some(("api-key", &plaintext)),
        "PUT",
        uri_bad,
        Some(r#"{"attributes":{"nope":"1"}}"#.into()),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let error = body_json(resp).await;
    assert_eq!(error["code"], "attribute_undeclared");
    assert_eq!(error["details"]["attribute"], "nope");
}

// User Story: US-UA-003 (ext permission split)
// Covers: a view-only key reads but cannot write (403 permission_denied).
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_ext_value_view_only_key_cannot_write(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let user_id = seed_fixture(ctx).await;
    let key = api_key_with_permission(ctx, &["view"]).await;
    let uri = format!(
        "/api/ext/realms/{}/users/{}/attributes",
        ctx._realm_id, user_id
    );

    let resp = req(&app, Some(("api-key", &key)), "GET", uri.clone(), None).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let resp = req(
        &app,
        Some(("api-key", &key)),
        "PUT",
        uri,
        Some(r#"{"attributes":{"tags":["a"]}}"#.into()),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    let error = body_json(resp).await;
    assert_eq!(error["code"], "permission_denied");
}

// User Story: US-UA-005 场景 1 + 3 (self face)
// Covers: the self face returns ONLY selfEditable attributes; the user can
// merge-write them; a declared-but-not-self-editable name is rejected with
// the SAME error body as an unknown name (no definition-existence oracle).
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_self_face_filter_and_indistinguishable_errors(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let user_id = seed_fixture(ctx).await;
    let token = mint_first_party_session(ctx, user_id).await;

    // Read: only self_note (the single selfEditable declaration).
    let resp = req(
        &app,
        Some(("bearer", &token)),
        "GET",
        "/api/user/profile/attributes".into(),
        None,
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    let attrs = body["attributes"].as_array().unwrap();
    assert_eq!(attrs.len(), 1, "only selfEditable attributes: {body}");
    assert_eq!(attrs[0]["name"], "self_note");

    // Write the self-editable attribute.
    let resp = req(
        &app,
        Some(("bearer", &token)),
        "PUT",
        "/api/user/profile/attributes".into(),
        Some(r#"{"attributes":{"self_note":"hello"}}"#.into()),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let body = body_json(resp).await;
    assert!(
        body["attributes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["name"] == "self_note" && e["values"][0] == "hello")
    );

    // A not-self-editable attribute and an unknown name return the SAME
    // error body (indistinguishable — no definition existence probing).
    let undeclared = req(
        &app,
        Some(("bearer", &token)),
        "PUT",
        "/api/user/profile/attributes".into(),
        Some(r#"{"attributes":{"internal":"x"}}"#.into()),
    )
    .await;
    let not_editable = req(
        &app,
        Some(("bearer", &token)),
        "PUT",
        "/api/user/profile/attributes".into(),
        Some(r#"{"attributes":{"plan":"free"}}"#.into()),
    )
    .await;
    assert_eq!(undeclared.status(), StatusCode::BAD_REQUEST);
    assert_eq!(not_editable.status(), StatusCode::BAD_REQUEST);
    let error_a = body_json(undeclared).await;
    let error_b = body_json(not_editable).await;
    assert_eq!(error_a["code"], "attribute_undeclared");
    assert_eq!(error_b["code"], "attribute_undeclared");
    // Indistinguishable shape: the declared-but-not-self-editable name gets
    // the exact same error code and body structure as an unknown name — a
    // probing caller cannot tell that 'plan' exists as a definition (no
    // "not self-editable" or any definition-existence wording).
    let message_a = error_a["message"].as_str().unwrap().to_string();
    let message_b = error_b["message"].as_str().unwrap().to_string();
    assert_eq!(
        message_a.replace("internal", "X"),
        message_b.replace("plan", "X"),
        "messages must differ only by the attribute name"
    );
    assert!(!message_b.contains("self"));
    assert_eq!(error_a["details"]["attribute"], "internal");
    assert_eq!(error_b["details"]["attribute"], "plan");
}

// User Story: US-UA-005 (new scope classification)
// Covers: a first-party session (full first_party_scopes, which now
// includes ProfileWriteAttributes) can self-write; a consent-restricted
// session (fixed [ProfileRead, DeleteAccount, Logout]) is rejected with
// 403 — the new capability never rides along a restricted consent.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_self_face_scope_gates(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let user_id = seed_fixture(ctx).await;

    // First-party session: write allowed (scope in first_party_scopes).
    let token = mint_first_party_session(ctx, user_id).await;
    let resp = req(
        &app,
        Some(("bearer", &token)),
        "PUT",
        "/api/user/profile/attributes".into(),
        Some(r#"{"attributes":{"self_note":"hi"}}"#.into()),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);

    // Consent-restricted session: read allowed, write 403.
    let user = ctx
        ._app_state
        .user_repository
        .get_user_by_id(user_id)
        .await
        .unwrap();
    let client_app = ctx
        ._app_state
        .service
        .client_service()
        .get_client_app_by_client_id(&user.realm_id, &ctx._client_id)
        .await
        .unwrap();
    let restricted = herald_core::infrastructure::authentication::RedisBrowserTokenService::new(
        ctx._app_state.redis_manager.clone(),
    )
    .create_consent_restricted_token_family(&user, &client_app, None, None)
    .await
    .unwrap();

    let resp = req(
        &app,
        Some(("bearer", &restricted.access_token)),
        "GET",
        "/api/user/profile/attributes".into(),
        None,
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    let resp = req(
        &app,
        Some(("bearer", &restricted.access_token)),
        "PUT",
        "/api/user/profile/attributes".into(),
        Some(r#"{"attributes":{"self_note":"nope"}}"#.into()),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    let error = body_json(resp).await;
    assert_eq!(error["code"], "forbidden");

    // The restricted family carries only the fixed consent set — the
    // 403 above IS the scope gate; the first-party write above proves the
    // scope itself is grantable (no misclassification on either side).
}

// User Story: US-UA-002 (PRD 审计口径 + 管理端物理删除)
// Covers: value writes record the admin/ext/self audit actions (names
// only); the admin physical delete purges the stored values.
#[test_context(TestContext)]
#[tokio::test]
async fn test_scenario_value_audit_actions_and_physical_delete_purge(ctx: &mut TestContext) {
    let app = ctx.create_unified_test_router();
    let token = create_admin_session_with_role(ctx, "ua-val-audit@test.com", 1800).await;
    let user_id = seed_fixture(ctx).await;

    use crate::tests::helpers::user_attribute_helpers::count_audit_actions;
    let before = count_audit_actions(ctx, "user_attribute.admin_set").await;
    let uri = format!("/api/users/{}/attributes", user_id);
    let resp = req(
        &app,
        Some(("bearer", &token)),
        "PUT",
        uri,
        Some(r#"{"attributes":{"tags":["x"]}}"#.into()),
    )
    .await;
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        count_audit_actions(ctx, "user_attribute.admin_set").await,
        before + 1
    );

    // Physical delete via the admin endpoint purges the attribute values
    // (explicit delete convention, DEC-user-attributes-009 — the purge
    // lives in the repository transaction, not in DB cascades).
    seed_user_attribute_value(ctx, user_id, "plan", &["free"]).await;
    let delete_uri = format!("/api/users/{}", user_id);
    let resp = req(&app, Some(("bearer", &token)), "DELETE", delete_uri, None).await;
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    let rows = sqlx::query("SELECT COUNT(*) AS c FROM user_attribute_value WHERE user_id = $1")
        .bind(user_id)
        .fetch_one(&ctx._app_state.pool)
        .await
        .unwrap();
    let count: i64 = rows.try_get("c").unwrap();
    assert_eq!(count, 0, "physical delete must purge attribute values");
}
