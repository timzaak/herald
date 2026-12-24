use sqlx::{PgPool, Row};
use std::sync::Arc;
use tracing::info;

use crate::domain::rbac_init::RealmInitializationService;

/// Idempotent default-RBAC initialization for the admin realm.
pub async fn init_admin_realm_rbac<R>(
    pool: &PgPool,
    rbac_init_service: Arc<R>,
) -> anyhow::Result<()>
where
    R: RealmInitializationService,
{
    let (realm_id, client_id) = get_admin_root_id(pool).await?;

    let permission_count: i64 =
        sqlx::query("SELECT COUNT(*) FROM permissions WHERE realm_id = $1 AND is_builtin = true")
            .bind(&realm_id)
            .fetch_one(pool)
            .await?
            .get("count");

    // 24 = 23 realm-admin permissions + admin-only realm.manage; the user role reuses points.view.
    const EXPECTED_BUILTIN_PERMISSIONS: i64 = 24;

    if permission_count >= EXPECTED_BUILTIN_PERMISSIONS {
        info!(
            "Admin realm RBAC already initialized ({} permissions found)",
            permission_count
        );
        return Ok(());
    }

    info!(
        "Initializing admin realm RBAC (current: {} permissions, expected: {})",
        permission_count, EXPECTED_BUILTIN_PERMISSIONS
    );

    rbac_init_service
        .init_default_rbac(crate::domain::rbac_init::RealmRBACInitRequest {
            realm_id,
            admin_web_console_client_id: client_id,
        })
        .await?;

    info!("Admin realm RBAC initialized successfully");
    Ok(())
}

async fn get_admin_root_id(pg: &PgPool) -> anyhow::Result<(String, String)> {
    let realm_id: String = sqlx::query("SELECT id FROM realm LIMIT 1")
        .fetch_one(pg)
        .await
        .map(|x| x.get("id"))?;
    // roles.client_id stores the client identifier string (e.g. 'admin-web-console'), not the UUID.
    let client_id: String = sqlx::query("SELECT client_id FROM client_app LIMIT 1")
        .fetch_one(pg)
        .await
        .map(|x| x.get("client_id"))?;
    Ok((realm_id, client_id))
}
