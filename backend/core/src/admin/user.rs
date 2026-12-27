use herald_domain::authorization::principal_types;
use herald_domain::client::ADMIN_WEB_CONSOLE_CLIENT_ID;
use herald_domain::realm::ADMIN_REALM_ID;
use herald_domain::security_constants::DEFAULT_BCRYPT_COST;
use sqlx::{PgPool, Row};
use std::env;
use tracing::info;
use uuid::Uuid;

/// Built-in role names (must match the names in the roles table)
pub const BUILTIN_ROLE_REALM_ADMIN: &str = "realm-admin";
pub const BUILTIN_ROLE_USER: &str = "user";

/// Resolves the admin realm id and admin-web-console client id used to seed
/// platform RBAC and the admin user. `ADMIN_REALM_ID` overrides the realm; it
/// must reference a realm whose `client_app` contains the seeded
/// `admin-web-console` client — otherwise startup aborts fail-closed.
pub async fn get_admin_root_id(pg: &PgPool) -> anyhow::Result<(String, String)> {
    let realm_id: String = match env::var("ADMIN_REALM_ID") {
        Ok(admin_realm) => admin_realm,
        Err(_) => {
            // Deterministic: migration 0001 seeds this realm id — an
            // unordered LIMIT 1 returns an arbitrary realm once user realms
            // exist.
            sqlx::query("select id from realm where id = $1")
                .bind(ADMIN_REALM_ID)
                .fetch_one(pg)
                .await
                .map(|x| x.get::<String, _>("id"))?
        }
    };

    // roles.client_id stores the client identifier string (e.g. 'admin-web-console'), not the UUID.
    // Scoped to the admin realm: an unordered cross-realm LIMIT 1 could return
    // any realm's client app.
    let client_id: String =
        sqlx::query("select client_id from client_app where realm_id = $1 and client_id = $2")
            .bind(&realm_id)
            .bind(ADMIN_WEB_CONSOLE_CLIENT_ID)
            .fetch_one(pg)
            .await
            .map(|x| x.get::<String, _>("client_id"))?;
    Ok((realm_id, client_id))
}

async fn get_role_id_by_name(
    pool: &PgPool,
    role_name: &str,
    realm_id: &str,
) -> anyhow::Result<Option<Uuid>> {
    let result = sqlx::query_scalar("SELECT id FROM roles WHERE name = $1 AND realm_id = $2")
        .bind(role_name)
        .bind(realm_id)
        .fetch_optional(pool)
        .await?;

    Ok(result)
}

pub async fn init_admin_user(pool: &PgPool, app_env: &str) -> anyhow::Result<()> {
    let count: i64 = sqlx::query("SELECT count(*) as count FROM account limit 1")
        .fetch_one(pool)
        .await?
        .get("count");

    if count == 0 {
        info!("No users found, attempting to create admin user.");
        let admin_email = env::var("ADMIN_EMAIL").unwrap_or_else(|_| "admin@cas.com".to_string());
        let admin_password = match env::var("ADMIN_PASSWORD") {
            // An explicitly-set-but-empty value would seed a usable empty password, so it counts as unset.
            Ok(pw) if !pw.trim().is_empty() => pw,
            _ => {
                if crate::config::is_production(app_env) {
                    anyhow::bail!(
                        "ADMIN_PASSWORD environment variable is required in production. \
                         Refusing to use default password."
                    );
                }
                tracing::warn!(
                    "ADMIN_PASSWORD not set, using default password (only allowed in {})",
                    app_env
                );
                "password".to_string()
            }
        };

        let hashed_password = bcrypt::hash(&admin_password, DEFAULT_BCRYPT_COST)?;

        let (realm_id, client_id) = get_admin_root_id(pool).await?;

        // init_admin_realm_rbac must run first so the realm-admin role exists.
        let realm_admin_role_id =
            get_role_id_by_name(pool, BUILTIN_ROLE_REALM_ADMIN, &realm_id)
                .await?
                .ok_or_else(|| anyhow::anyhow!("realm-admin role not found. Make sure init_admin_realm_rbac is called before init_admin_user"))?;

        let mut tx = pool.begin().await?;

        let user_id: Uuid = sqlx::query(
            "INSERT INTO account (realm_id, email, password, status) VALUES ($1, $2, $3, 1) RETURNING id",
        )
        .bind(&realm_id)
        .bind(&admin_email)
        .bind(&hashed_password)
        .fetch_one(&mut *tx)
        .await?
        .get("id");

        sqlx::query("INSERT INTO profile (id, realm_id, nickname) VALUES ($1, $2, 'Admin')")
            .bind(user_id)
            .bind(&realm_id)
            .execute(&mut *tx)
            .await?;

        sqlx::query(
            "INSERT INTO user_roles (id, user_id, role_id, realm_id, client_id, principal_type, principal_id) VALUES ($1, $2, $3, $4, $5, $6, $2::text)"
        )
        .bind(Uuid::now_v7())
        .bind(user_id)
        .bind(realm_admin_role_id)
        .bind(&realm_id)
        .bind(&client_id)
        .bind(principal_types::USER)
        .execute(&mut *tx)
        .await?;

        tx.commit().await?;

        info!(
            "Successfully created admin user with email: {}",
            admin_email
        );
    }

    Ok(())
}
