use std::sync::Mutex;

use herald_core::domain::ldap::{
    LdapAuthError, LdapAuthenticatedUser, LdapAuthenticator, LdapLoginConfig,
};
use serde_json::json;
use tower::ServiceExt;

use crate::tests::schema_test_context::SchemaTestContext as TestContext;

/// Multiple entries sharing a `username` reproduce the "search returned more
/// than one hit" directory shape (DEC-009).
#[derive(Debug, Clone)]
pub struct MockLdapUser {
    pub username: String,
    pub dn: String,
    pub email: Option<String>,
    pub display_name: Option<String>,
    pub password: String,
}

#[derive(Debug, Default)]
pub struct MockLdapState {
    pub users: Vec<MockLdapUser>,
    pub fail_with: Option<LdapAuthError>,
}

pub struct MockLdapAuthenticator {
    state: Mutex<MockLdapState>,
}

impl MockLdapAuthenticator {
    pub fn new(state: MockLdapState) -> Self {
        Self {
            state: Mutex::new(state),
        }
    }

    pub fn set_state(&self, state: MockLdapState) {
        *self.state.lock().expect("mock ldap state poisoned") = state;
    }
}

impl LdapAuthenticator for MockLdapAuthenticator {
    fn authenticate<'a>(
        &'a self,
        _config: &'a LdapLoginConfig,
        username: &'a str,
        password: &'a str,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<Output = Result<LdapAuthenticatedUser, LdapAuthError>>
                + Send
                + 'a,
        >,
    > {
        // Snapshot without holding the lock across the await below.
        let outcome = {
            let state = self.state.lock().expect("mock ldap state poisoned");
            if let Some(err) = &state.fail_with {
                Err(clone_auth_error(err))
            } else {
                let hits: Vec<&MockLdapUser> = state
                    .users
                    .iter()
                    .filter(|u| u.username == username)
                    .collect();
                match hits.as_slice() {
                    [only] if only.password == password => Ok(LdapAuthenticatedUser {
                        dn: only.dn.clone(),
                        email: only.email.clone(),
                        display_name: only.display_name.clone(),
                    }),
                    // Zero hits, multiple hits, or wrong password — all
                    // InvalidCredentials, like the real adapter.
                    _ => Err(LdapAuthError::InvalidCredentials),
                }
            }
        };
        Box::pin(async move { outcome })
    }
}

fn clone_auth_error(err: &LdapAuthError) -> LdapAuthError {
    match err {
        LdapAuthError::InvalidCredentials => LdapAuthError::InvalidCredentials,
        LdapAuthError::Unavailable(detail) => LdapAuthError::Unavailable(detail.clone()),
    }
}

pub fn one_mock_user(
    username: &str,
    dn: &str,
    email: Option<&str>,
    password: &str,
) -> MockLdapState {
    MockLdapState {
        users: vec![MockLdapUser {
            username: username.to_string(),
            dn: dn.to_string(),
            email: email.map(str::to_string),
            display_name: None,
            password: password.to_string(),
        }],
        fail_with: None,
    }
}

/// Shared `Arc` keeps `set_state` visible to subsequent requests of one test.
pub fn mock_dir(state: MockLdapState) -> std::sync::Arc<MockLdapAuthenticator> {
    std::sync::Arc::new(MockLdapAuthenticator::new(state))
}

pub async fn ldap_login(
    ctx: &TestContext,
    mock: &std::sync::Arc<MockLdapAuthenticator>,
    username: &str,
    password: &str,
    agreements: Option<Vec<serde_json::Value>>,
) -> axum::response::Response {
    ldap_login_ext(ctx, mock, username, password, agreements, json!({})).await
}

pub async fn ldap_login_ext(
    ctx: &TestContext,
    mock: &std::sync::Arc<MockLdapAuthenticator>,
    username: &str,
    password: &str,
    agreements: Option<Vec<serde_json::Value>>,
    oauth_fields: serde_json::Value,
) -> axum::response::Response {
    let mut payload = json!({
        "clientId": ctx._client_id,
        "username": username,
        "password": password,
    });
    if let Some(agreements) = agreements {
        payload["agreements"] = json!(agreements);
    }
    for (key, value) in oauth_fields.as_object().into_iter().flatten() {
        payload[key] = value.clone();
    }
    let request = axum::http::Request::builder()
        .method("POST")
        .uri(format!("/api/auth/{}/login/ldap", ctx._realm_id))
        .header("content-type", "application/json")
        .header("x-forwarded-for", "6.6.6.6")
        .body(axum::body::Body::from(payload.to_string()))
        .unwrap();
    ctx.create_unified_test_router_with_state(move |s| {
        s.ldap_authenticator = mock.clone();
    })
    .oneshot(request)
    .await
    .unwrap()
}

pub async fn current_effective_agreements(ctx: &TestContext) -> Vec<serde_json::Value> {
    let mut items = Vec::new();
    for agreement_type in ["terms_of_service", "privacy_policy"] {
        let version_id: uuid::Uuid = sqlx::query_scalar(
            "SELECT id FROM legal_agreement_version
             WHERE agreement_type = $1
               AND (realm_id = $2 OR realm_id IS NULL)
             ORDER BY CASE WHEN realm_id = $2 THEN 0 ELSE 1 END, version_no DESC
             LIMIT 1",
        )
        .bind(agreement_type)
        .bind(&ctx._realm_id)
        .fetch_one(&ctx._app_state.pool)
        .await
        .expect("expected a seeded platform-default agreement version");
        items.push(json!({
            "agreementType": agreement_type,
            "versionId": version_id.to_string(),
        }));
    }
    items
}

/// Writes the exact realm_config rows production `load_ldap_config` reads.
pub async fn enable_ldap(ctx: &TestContext) {
    insert_ldap_settings(
        ctx,
        &json!({
            "enabled": true,
            "url": "ldaps://ldap.example.com:636",
            "starttls": false,
            "baseDn": "dc=example,dc=com",
            "bindDn": "cn=admin,dc=example,dc=com",
            "userFilter": "(&(objectClass=user)(sAMAccountName={login}))",
            "mailAttribute": "mail",
        }),
    )
    .await;
    sqlx::query(
        "INSERT INTO realm_config (realm_id, config_type, config_key, config_value, is_secret, enabled, metadata, created_at, updated_at)
         VALUES ($1, 'ldap', 'bind_password', $2, true, true, '{}'::jsonb, NOW(), NOW())
         ON CONFLICT (realm_id, config_type, config_key)
         DO UPDATE SET config_value = EXCLUDED.config_value, updated_at = NOW()",
    )
    .bind(&ctx._realm_id)
    .bind("svc-password")
    .execute(&ctx._app_state.pool)
    .await
    .expect("failed to insert ldap bind_password config");
}

/// Row-level `enabled` column mirrors the JSON `enabled` value, as the admin
/// UI would submit it.
pub async fn insert_ldap_settings(ctx: &TestContext, settings: &serde_json::Value) {
    let row_enabled = settings
        .get("enabled")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    sqlx::query(
        "INSERT INTO realm_config (realm_id, config_type, config_key, config_value, is_secret, enabled, metadata, created_at, updated_at)
         VALUES ($1, 'ldap', 'settings', $2, false, $3, '{}'::jsonb, NOW(), NOW())
         ON CONFLICT (realm_id, config_type, config_key)
         DO UPDATE SET config_value = EXCLUDED.config_value, enabled = EXCLUDED.enabled, updated_at = NOW()",
    )
    .bind(&ctx._realm_id)
    .bind(settings.to_string())
    .bind(row_enabled)
    .execute(&ctx._app_state.pool)
    .await
    .expect("failed to insert ldap settings config");
}

pub async fn disable_ldap(ctx: &TestContext) {
    insert_ldap_settings(
        ctx,
        &json!({
            "enabled": false,
            "url": "ldaps://ldap.example.com:636",
            "starttls": false,
            "baseDn": "dc=example,dc=com",
            "userFilter": "(&(objectClass=user)(sAMAccountName={login}))",
        }),
    )
    .await;
}

pub async fn delete_ldap_settings(ctx: &TestContext) {
    sqlx::query("DELETE FROM realm_config WHERE realm_id = $1 AND config_type = 'ldap'")
        .bind(&ctx._realm_id)
        .execute(&ctx._app_state.pool)
        .await
        .expect("failed to delete ldap config rows");
}
