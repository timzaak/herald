// User-attribute scenario helpers: declaration + value seeding via direct
// SQL (the API path is what the scenarios exercise; the seed must not go
// through it), plus an audit-row reader for action assertions.

use crate::tests::schema_test_context::SchemaTestContext as TestContext;
use sqlx::Row;
use uuid::Uuid;

/// Insert one attribute definition row (validator columns nullable).
#[allow(clippy::too_many_arguments)]
pub async fn declare_user_attribute(
    ctx: &TestContext,
    name: &str,
    display_name: &str,
    value_type: &str,
    required: bool,
    max_length: Option<i32>,
    enum_options: Option<Vec<String>>,
    regex: Option<&str>,
    multi_value: bool,
    self_editable: bool,
    third_party_visible: bool,
) {
    sqlx::query(
        r#"
        INSERT INTO user_attribute_definition
            (realm_id, name, display_name, value_type, required, max_length,
             enum_options, regex, multi_value, self_editable, third_party_visible)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
        "#,
    )
    .bind(&ctx._realm_id)
    .bind(name)
    .bind(display_name)
    .bind(value_type)
    .bind(required)
    .bind(max_length)
    .bind(&enum_options)
    .bind(regex)
    .bind(multi_value)
    .bind(self_editable)
    .bind(third_party_visible)
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to seed user attribute definition");
}

/// Insert (or replace) one user's value row for one attribute name.
/// Works for hidden values too — no definition row is consulted.
pub async fn seed_user_attribute_value(
    ctx: &TestContext,
    user_id: Uuid,
    attribute_name: &str,
    values: &[&str],
) {
    let owned: Vec<String> = values.iter().map(|v| v.to_string()).collect();
    sqlx::query(
        r#"
        INSERT INTO user_attribute_value (realm_id, user_id, attribute_name, values)
        VALUES ($1, $2, $3, $4)
        ON CONFLICT (realm_id, user_id, attribute_name)
        DO UPDATE SET values = EXCLUDED.values, updated_at = NOW()
        "#,
    )
    .bind(&ctx._realm_id)
    .bind(user_id)
    .bind(attribute_name)
    .bind(&owned)
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to seed user attribute value");
}

/// All stored value rows of one user (name, values) — direct persistence
/// assertions without going through the API under test.
pub async fn stored_user_attribute_rows(
    ctx: &TestContext,
    user_id: Uuid,
) -> Vec<(String, Vec<String>)> {
    let rows = sqlx::query(
        "SELECT attribute_name, values FROM user_attribute_value \
         WHERE realm_id = $1 AND user_id = $2 ORDER BY attribute_name",
    )
    .bind(&ctx._realm_id)
    .bind(user_id)
    .fetch_all(&ctx._app_state.pool)
    .await
    .expect("Failed to read user attribute values");
    rows.iter()
        .map(|row| {
            (
                row.try_get::<String, _>("attribute_name").unwrap(),
                row.try_get::<Vec<String>, _>("values").unwrap(),
            )
        })
        .collect()
}

/// Count audit rows for one action in this test realm.
pub async fn count_audit_actions(ctx: &TestContext, action: &str) -> i64 {
    sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM audit_events WHERE realm_id = $1 AND action = $2",
    )
    .bind(&ctx._realm_id)
    .bind(action)
    .fetch_one(&ctx._app_state.pool)
    .await
    .expect("Failed to count audit actions")
}

/// Fire one JSON-ready request against the scenario router. `auth` selects
/// the credential: ("bearer", token) or ("api-key", key) — the superset the
/// value/oidc faces need; definition scenarios use [`bearer_req`].
pub async fn scenario_req(
    app: &axum::Router,
    auth: Option<(&str, &str)>,
    method: &str,
    uri: String,
    body: Option<String>,
) -> axum::response::Response {
    use axum::body::Body;
    use axum::http::{Request, header};
    use tower::ServiceExt;

    let mut builder = Request::builder().method(method).uri(uri);
    if let Some((kind, value)) = auth {
        match kind {
            "bearer" => builder = builder.header(header::AUTHORIZATION, format!("Bearer {value}")),
            "api-key" => builder = builder.header("X-API-Key", value.to_string()),
            _ => unreachable!(),
        }
    }
    if body.is_some() {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
    }
    app.clone()
        .oneshot(builder.body(Body::from(body.unwrap_or_default())).unwrap())
        .await
        .unwrap()
}

/// Bearer-only convenience wrapper (admin definition scenarios).
pub async fn bearer_req(
    app: &axum::Router,
    token: &str,
    method: &str,
    uri: String,
    body: Option<String>,
) -> axum::response::Response {
    scenario_req(app, Some(("bearer", token)), method, uri, body).await
}

/// Read a response body as JSON (all-or-nothing assertions read it once).
pub async fn response_json(response: axum::response::Response) -> serde_json::Value {
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    serde_json::from_slice(&body).unwrap()
}
