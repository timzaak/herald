// OAuth 测试依赖外部 Beeceptor Mock Server 模拟提供者；测试数据用独立
// Schema 隔离，OAuth 状态存于 Redis。

use crate::schema_test_context::SchemaTestContext as TestContext;
use serde_json::json;
use uuid::Uuid;

pub async fn create_mock_oauth_provider_config(
    ctx: &TestContext,
    provider_type: &str,
    client_id: &str,
    client_secret: &str,
    scopes: Vec<String>,
) -> String {
    let provider_uuid = Uuid::now_v7();

    let valid_types = [
        "google",
        "github",
        "facebook",
        "apple",
        "discord",
        "wechat",
        "wechat_miniprogram",
    ];
    if !valid_types.contains(&provider_type) {
        tracing::error!(
            provider_type = %provider_type,
            valid_types = ?valid_types,
            "Invalid provider type"
        );
        panic!(
            "Invalid provider type: {}. Must be one of: {:?}",
            provider_type, valid_types
        );
    }

    sqlx::query(
        r#"
        INSERT INTO oauth_providers (id, realm_id, provider_type, client_id, client_secret, scopes, enabled)
        VALUES ($1, $2, $3, $4, $5, $6, true)
        "#
    )
    .bind(provider_uuid)
    .bind(&ctx._realm_id)
    .bind(provider_type)
    .bind(client_id)
    .bind(client_secret)
    .bind(scopes)
    .execute(&ctx.app_state.pool)
    .await
    .expect("Failed to create OAuth provider config");

    tracing::debug!(
        provider_id = %provider_uuid,
        provider_type = %provider_type,
        realm_id = %ctx._realm_id,
        "Created OAuth provider configuration"
    );

    provider_uuid.to_string()
}

pub async fn create_google_oauth_provider_config(ctx: &TestContext) -> String {
    create_mock_oauth_provider_config(
        ctx,
        "google",
        "google-test-client-id",
        "google-test-client-secret",
        vec![
            "openid".to_string(),
            "email".to_string(),
            "profile".to_string(),
        ],
    )
    .await
}

pub async fn create_github_oauth_provider_config(ctx: &TestContext) -> String {
    create_mock_oauth_provider_config(
        ctx,
        "github",
        "github-test-client-id",
        "github-test-client-secret",
        vec!["user:email".to_string(), "read:user".to_string()],
    )
    .await
}

pub async fn create_wechat_oauth_provider_config(ctx: &TestContext) -> String {
    create_mock_oauth_provider_config(
        ctx,
        "wechat",
        "wechat-test-app-id",
        "wechat-test-app-secret",
        vec!["snsapi_userinfo".to_string()],
    )
    .await
}

pub async fn create_wechat_miniprogram_provider_config(ctx: &TestContext) -> String {
    create_mock_oauth_provider_config(
        ctx,
        "wechat_miniprogram",
        "wx-test-app-id",
        "wx-test-app-secret",
        vec![],
    )
    .await
}

pub fn generate_oauth_auth_url_request(
    ctx: &TestContext,
    provider_type: &str,
    redirect_uri: Option<String>,
) -> (String, serde_json::Value) {
    let url = format!("/api/{}/oauth/{}", ctx._realm_id, provider_type);

    let body = if let Some(uri) = redirect_uri {
        json!({
            "redirect_uri": uri
        })
    } else {
        json!({})
    };

    (url, body)
}

pub async fn verify_oauth_user_created(ctx: &TestContext, email: &str) -> Option<String> {
    let user_id: Option<String> =
        sqlx::query_scalar("SELECT id::text FROM account WHERE email = $1 AND realm_id = $2")
            .bind(email)
            .bind(&ctx._realm_id)
            .fetch_optional(&ctx.app_state.pool)
            .await
            .unwrap();

    if let Some(id) = &user_id {
        tracing::debug!(
            user_id = %id,
            email = %email,
            "Verified OAuth user exists"
        );
    } else {
        tracing::debug!(
            email = %email,
            "OAuth user not found"
        );
    }

    user_id
}

pub async fn verify_oauth_user_details(
    ctx: &TestContext,
    user_id: &str,
) -> (String, i32, chrono::DateTime<chrono::Utc>) {
    let row = sqlx::query_as::<_, (String, i32, chrono::DateTime<chrono::Utc>)>(
        "SELECT email, status, created_at FROM account WHERE id = $1 AND realm_id = $2",
    )
    .bind(user_id)
    .bind(&ctx._realm_id)
    .fetch_one(&ctx.app_state.pool)
    .await
    .expect("User not found");

    tracing::debug!(
        user_id = %user_id,
        email = %row.0,
        status = %row.1,
        "Verified OAuth user details"
    );

    row
}

/// Extracts the auth code from a Beeceptor mock response. Formats:
/// HTML `<a href="/callback?code=AUTH_CODE&state=STATE">`, or JSON `{"code": ...}`.
pub fn extract_mock_auth_code(response_body: &str) -> Option<String> {
    if response_body.contains("<a href")
        && let Some(start) = response_body.find("code=")
    {
        let code_part = &response_body[start + 5..];
        if let Some(end) = code_part.find('&') {
            return Some(code_part[..end].to_string());
        } else if let Some(end) = code_part.find('"') {
            return Some(code_part[..end].to_string());
        }
    }

    if let Ok(json) = serde_json::from_str::<serde_json::Value>(response_body)
        && let Some(code) = json.get("code").and_then(|c| c.as_str())
    {
        return Some(code.to_string());
    }

    None
}

/// Extracts the state parameter from a Beeceptor mock response (HTML or JSON).
pub fn extract_mock_state(response_body: &str) -> Option<String> {
    if response_body.contains("<a href")
        && let Some(start) = response_body.find("state=")
    {
        let state_part = &response_body[start + 6..];
        if let Some(end) = state_part.find('"') {
            return Some(state_part[..end].to_string());
        }
    }

    if let Ok(json) = serde_json::from_str::<serde_json::Value>(response_body)
        && let Some(state) = json.get("state").and_then(|s| s.as_str())
    {
        return Some(state.to_string());
    }

    None
}

pub fn generate_mock_google_user_info(email: &str, name: Option<&str>) -> serde_json::Value {
    let google_id = uuid::Uuid::now_v7().to_string();

    json!({
        "id": google_id,
        "email": email,
        "verified_email": true,
        "picture": format!("https://example.com/avatar/{}", google_id),
        "name": name.unwrap_or("Test User")
    })
}

pub fn generate_mock_github_user_info(email: &str, login: Option<&str>) -> serde_json::Value {
    let github_id = uuid::Uuid::now_v7().to_string();

    json!({
        "id": github_id.parse::<i64>().unwrap_or(123456),
        "login": login.unwrap_or("testuser"),
        "email": email,
        "avatar_url": format!("https://example.com/avatar/{}", github_id),
        "name": "Test User"
    })
}

pub async fn cleanup_oauth_provider_config(ctx: &TestContext, provider_id: &str) {
    let result = sqlx::query("DELETE FROM oauth_providers WHERE id = $1 AND realm_id = $2")
        .bind(provider_id)
        .bind(&ctx._realm_id)
        .execute(&ctx.app_state.pool)
        .await;

    match result {
        Ok(rows_affected) => {
            if rows_affected.rows_affected() > 0 {
                tracing::debug!(
                    provider_id = %provider_id,
                    "Cleaned up OAuth provider config"
                );
            }
        }
        Err(e) => {
            tracing::warn!(
                provider_id = %provider_id,
                error = %e,
                "Failed to clean up OAuth provider config"
            );
        }
    }
}
