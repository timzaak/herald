//! Read-only reconciliation of payment attempts. Never infer fulfillment from a
//! current product configuration or from another purchase by the same account.
use axum::{
    Json,
    extract::{Extension, Path, Query, State},
};
use chrono::{DateTime, Utc};
use herald_api_base::application::http::{
    common::auth_utils::AdminIdentity, server::api_entities::ApiError, state::AppState,
};
use herald_core::domain::authentication::Identity;
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

#[derive(Deserialize, IntoParams)]
#[serde(rename_all = "camelCase")]
#[into_params(parameter_in=Query, rename_all="camelCase")]
pub struct OrderFilters {
    page: Option<u32>,
    search: Option<String>,
    provider: Option<String>,
    status: Option<String>,
    refunded: Option<bool>,
}

#[derive(Serialize, FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PaymentOrder {
    id: Uuid,
    user_id: Uuid,
    target_id: Uuid,
    product: Option<String>,
    payment_provider: String,
    provider_reference: Option<String>,
    amount: i64,
    currency: String,
    status: String,
    refunded: i64,
    created_at: DateTime<Utc>,
    completed_at: Option<DateTime<Utc>>,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct OrderPage {
    items: Vec<PaymentOrder>,
    has_more: bool,
}

#[derive(Serialize, FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct OrderRefund {
    refund_id: String,
    amount: i64,
    created_at: DateTime<Utc>,
}

#[derive(Serialize, FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct OrderInvoice {
    id: Uuid,
    invoice_number: String,
    status: String,
}

#[derive(Serialize, FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct OrderGrant {
    bucket: String,
    granted: Option<i64>,
    revoked: Option<i64>,
    status: String,
    created_at: DateTime<Utc>,
}

#[derive(Serialize, FromRow, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct OrderSubscription {
    id: Uuid,
    status: String,
    current_period_end: Option<DateTime<Utc>>,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct OrderDetail {
    order: PaymentOrder,
    refunds: Vec<OrderRefund>,
    invoices: Vec<OrderInvoice>,
    subscriptions: Vec<OrderSubscription>,
    grants: Option<Vec<OrderGrant>>,
    roles: Option<Vec<String>>,
}

fn db_error(error: sqlx::Error) -> ApiError {
    tracing::error!(%error, "Order lookup failed");
    ApiError::internal("Order lookup failed")
}

const ORDER_SELECT: &str =
    "SELECT p.id,p.user_id,p.target_id,p.payment_provider,p.provider_reference,
    p.amount,p.currency,p.status,p.created_at,p.completed_at,
    COALESCE(m.provider_product_info->>'name',m.entitlement_key) AS product,
    COALESCE((SELECT SUM(r.amount)::bigint FROM payment_refunds r
        WHERE r.realm_id=p.realm_id AND r.payment_attempt_id=p.id),0) AS refunded
    FROM payment_attempts p LEFT JOIN provider_entitlement_mappings m
    ON m.realm_id=p.realm_id AND m.id=p.target_id WHERE p.realm_id=$1";

#[utoipa::path(get,path="/api/bill/orders",tag="billing",params(OrderFilters),
    responses((status=200,body=OrderPage,description="Payment attempts, newest first")),
    security(("bearer_auth"=[])))]
pub async fn list_orders(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Query(filters): Query<OrderFilters>,
) -> Result<Json<OrderPage>, ApiError> {
    let admin = AdminIdentity::require(identity, "orders")?;
    admin.require_permission(&state, "billing", "view").await?;
    let search = filters.search.as_deref().unwrap_or_default().trim();
    let page = filters.page.unwrap_or(1).max(1);
    let sql = format!(
        "{ORDER_SELECT}
        AND ($2::text IS NULL OR p.payment_provider=$2)
        AND ($3::text IS NULL OR p.status=$3)
        AND ($4='' OR p.id=$5 OR p.user_id=$5 OR p.provider_reference=$4
             OR EXISTS (SELECT 1 FROM payment_refunds r WHERE r.realm_id=p.realm_id
                AND r.payment_attempt_id=p.id AND r.refund_id=$4))
        AND (NOT $6 OR EXISTS (SELECT 1 FROM payment_refunds r WHERE r.realm_id=p.realm_id AND r.payment_attempt_id=p.id))
        ORDER BY p.created_at DESC,p.id DESC LIMIT 21 OFFSET $7"
    );
    let mut items = sqlx::query_as::<_, PaymentOrder>(sqlx::AssertSqlSafe(sql))
        .bind(admin.realm_id())
        .bind(filters.provider)
        .bind(filters.status)
        .bind(search)
        .bind(Uuid::parse_str(search).ok())
        .bind(filters.refunded.unwrap_or(false))
        .bind(i64::from(page.saturating_sub(1)).saturating_mul(20))
        .fetch_all(&state.pool)
        .await
        .map_err(db_error)?;
    let has_more = items.len() > 20;
    items.truncate(20);
    Ok(Json(OrderPage { items, has_more }))
}

#[utoipa::path(get,path="/api/bill/orders/{orderId}",tag="billing",params(("orderId"=Uuid,Path,description="Payment attempt ID")),
    responses((status=200,body=OrderDetail,description="Order and directly attributed records"),(status=404,description="Order not found")),
    security(("bearer_auth"=[])))]
pub async fn order_detail(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path(id): Path<Uuid>,
) -> Result<Json<OrderDetail>, ApiError> {
    let admin = AdminIdentity::require(identity, "orders")?;
    admin.require_permission(&state, "billing", "view").await?;
    let realm = admin.realm_id();
    let sql = format!("{ORDER_SELECT} AND p.id=$2");
    let viewer = admin.user_id();
    let allowed = |resource| {
        super::feature_availability::has_permission(&state, realm, &viewer, resource, "view")
    };
    // The order row, its refunds, its invoices and the attribute permission
    // checks are all independent reads of the same (realm, id); run them
    // concurrently. Only the attribution queries below need the loaded order
    // row (and, for roles, the subscription ids), so they stay sequenced.
    let (order, refunds, invoices, points_allowed, roles_allowed, users_allowed) = tokio::try_join!(
        async {
            sqlx::query_as::<_, PaymentOrder>(sqlx::AssertSqlSafe(sql))
                .bind(realm)
                .bind(id)
                .fetch_optional(&state.pool)
                .await
                .map_err(db_error)?
                .ok_or_else(|| ApiError::not_found("Order not found"))
        },
        async {
            sqlx::query_as::<_, OrderRefund>(
                "SELECT refund_id,amount,created_at FROM payment_refunds
        WHERE realm_id=$1 AND payment_attempt_id=$2 ORDER BY created_at,id",
            )
            .bind(realm)
            .bind(id)
            .fetch_all(&state.pool)
            .await
            .map_err(db_error)
        },
        async {
            sqlx::query_as::<_, OrderInvoice>(
                "SELECT id,invoice_number,status FROM invoice
        WHERE realm_id=$1 AND payment_attempt_id=$2 ORDER BY created_at,id",
            )
            .bind(realm)
            .bind(id)
            .fetch_all(&state.pool)
            .await
            .map_err(db_error)
        },
        allowed("points"),
        allowed("roles"),
        allowed("users"),
    )?;
    // A subscription is attributed to the order via its distribution events
    // or its invoice. The FIRST purchase grant keys on the payment attempt
    // (payment:<attempt_id>, so a replayed fulfillment cannot double-grant);
    // renewals/upgrades key on subscription:<id>:period:<start>/:upgrade:<id>.
    // Subscriptions and grants both read the order's user; they don't depend
    // on each other, so fetch them concurrently too.
    let (subscriptions, grants) = tokio::try_join!(
        async {
            sqlx::query_as::<_, OrderSubscription>(
                "SELECT s.id,s.status,s.current_period_end
        FROM subscription s WHERE s.realm_id=$1 AND s.user_id=$2 AND s.payment_provider=$3 AND (
          EXISTS (SELECT 1 FROM points_distribution_events e WHERE e.realm_id=$1 AND e.user_id=$2
              AND e.source_id=$4::uuid::text AND (
                  e.event_key = 'payment:'||$4::uuid::text
                  OR e.event_key LIKE 'subscription:'||s.id::text||':%'))
          OR EXISTS (SELECT 1 FROM invoice i WHERE i.realm_id=$1 AND i.payment_attempt_id=$4 AND i.subscription_id=s.id)
        ) ORDER BY s.id",
            )
            .bind(realm)
            .bind(order.user_id)
            .bind(&order.payment_provider)
            .bind(id)
            .fetch_all(&state.pool)
            .await
            .map_err(db_error)
        },
        async {
            if !points_allowed {
                return Ok(None);
            }
            let grants = sqlx::query_as::<_, OrderGrant>(
                "WITH events AS (
            SELECT id FROM points_distribution_events WHERE realm_id=$1 AND user_id=$2 AND source_id=$3
        ), grants AS (
            SELECT l.bucket_id,l.granted_amount AS granted,l.revoked_amount AS revoked,l.status,l.created_at
            FROM points_credit_ledger l JOIN events ON l.distribution_event_id=events.id
            WHERE l.realm_id=$1 AND l.user_id=$2
            UNION ALL
            SELECT q.bucket_id,NULL,NULL,q.status,q.created_at
            FROM points_quota_entitlements q JOIN events ON q.distribution_event_id=events.id
            WHERE q.realm_id=$1 AND q.user_id=$2
        ) SELECT b.name AS bucket,g.granted,g.revoked,g.status,g.created_at FROM grants g
            JOIN credit_buckets b ON b.realm_id=$1 AND b.id=g.bucket_id ORDER BY g.created_at",
            )
            .bind(realm)
            .bind(order.user_id)
            .bind(id.to_string())
            .fetch_all(&state.pool)
            .await
            .map_err(db_error)?;
            Ok(Some(grants))
        }
    )?;
    let roles = if roles_allowed && users_allowed {
        let mut sources = vec![id.to_string()];
        sources.extend(subscriptions.iter().map(|s| s.id.to_string()));
        Some(
            sqlx::query_scalar::<_, String>(
                "SELECT DISTINCT r.name FROM user_roles ur
                 JOIN roles r ON r.realm_id=ur.realm_id AND r.id=ur.role_id
                 WHERE ur.realm_id=$1 AND ur.principal_type='user' AND ur.principal_id=$2
                   AND ur.source='payment' AND ur.source_id=ANY($3) ORDER BY r.name",
            )
            .bind(realm)
            .bind(order.user_id.to_string())
            .bind(sources)
            .fetch_all(&state.pool)
            .await
            .map_err(db_error)?,
        )
    } else {
        None
    };
    Ok(Json(OrderDetail {
        order,
        refunds,
        invoices,
        subscriptions,
        grants,
        roles,
    }))
}
