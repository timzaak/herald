// 角色定义列表 clientId 过滤（permissions.md §7）：client_id 是管理命名空间/溯源字段，不构成授权边界——
// 列表默认返回 Realm 全集，按 client 过滤仅为管理端下钻视图；空白值不是魔法值。

use crate::tests::helpers::*;
use crate::tests::response_json;
use crate::tests::schema_test_context::SchemaTestContext;
use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use test_context::test_context;
use tower::ServiceExt;

async fn insert_role_in_client(ctx: &SchemaTestContext, name: &str, client_id: &str) -> uuid::Uuid {
    let id = uuid::Uuid::now_v7();
    sqlx::query(
        "INSERT INTO roles (id, name, description, realm_id, client_id, is_builtin)
         VALUES ($1, $2, $3, $4, $5, false)",
    )
    .bind(id)
    .bind(name)
    .bind(format!("Seed role {name} for clientId filter scenarios"))
    .bind(&ctx._realm_id)
    .bind(client_id)
    .execute(&ctx._app_state.pool)
    .await
    .expect("Failed to insert role in client namespace");
    id
}

async fn list_roles(app: &axum::Router, token: &str, query: &str) -> (StatusCode, Vec<String>) {
    let req = Request::builder()
        .method("GET")
        .uri(format!("/api/roles/define{query}"))
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let body: serde_json::Value = response_json(resp).await;
    let ids = body
        .as_array()
        .expect("role list response is an array")
        .iter()
        .map(|r| r["id"].as_str().expect("role id is a string").to_string())
        .collect();
    (status, ids)
}

/// 过滤 → 仅该 client 的角色；省略/空白 → Realm 全集（空白不是魔法值——client 名恰为空串者不存在，也不代表"全部"）。
#[test_context(SchemaTestContext)]
#[tokio::test]
async fn test_scenario_list_roles_client_id_filter(ctx: &mut SchemaTestContext) {
    let (token, user_id) = create_admin_session_with_user(ctx, "roles-filter-admin", 1800).await;
    grant_realm_admin_role(ctx, &user_id).await;

    let app = ctx.create_unified_test_router();

    let a1 = insert_role_in_client(ctx, "filter-a-1", "filter-client-a").await;
    let a2 = insert_role_in_client(ctx, "filter-a-2", "filter-client-a").await;
    let b1 = insert_role_in_client(ctx, "filter-b-1", "filter-client-b").await;
    let (a1, a2, b1) = (a1.to_string(), a2.to_string(), b1.to_string());

    let (status, ids) = list_roles(&app, &token, "?clientId=filter-client-a").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        ids.len(),
        2,
        "clientId filter must return exactly that client's roles"
    );
    assert!(ids.contains(&a1) && ids.contains(&a2));
    assert!(
        !ids.contains(&b1),
        "other clients' roles must be filtered out"
    );

    let (status, ids) = list_roles(&app, &token, "").await;
    assert_eq!(status, StatusCode::OK);
    assert!(ids.contains(&a1) && ids.contains(&a2) && ids.contains(&b1));
    assert!(
        ids.len() > 3,
        "unfiltered list must also include roles from other clients (builtin namespace)"
    );

    let (status, ids_blank) = list_roles(&app, &token, "?clientId=%20%20").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        ids_blank.len(),
        ids.len(),
        "blank clientId must behave like omission"
    );
    assert!(ids_blank.contains(&a1) && ids_blank.contains(&b1));
}
