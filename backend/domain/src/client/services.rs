use std::sync::Arc;
use uuid::Uuid;

use crate::authentication::Identity;
use crate::client::{
    MCP_CLIENT_ID,
    entities::ClientApp,
    is_system_builtin_client, normalize_origins,
    ports::{ClientRepository, ClientService},
    validate_icon_url, validate_redirect_uri, validate_redirect_uris,
    value_objects::{CreateClientAppRequest, UpdateClientAppRequest},
};

fn is_development_env() -> bool {
    // Defaults to NOT-development when `ENV` is unset: no deployment artifact sets `ENV`, and the
    // old "development" default silently disabled the loopback-only guard in production. Only an
    // explicit `ENV=development` opts in (the authoritative production signal `app_env` is not
    // visible to this low-level check).
    std::env::var("ENV").is_ok_and(|env| env == "development")
}

fn validate_redirect_uris_if_needed(redirect_uris: &[String]) -> Result<(), CoreError> {
    validate_redirect_uris(redirect_uris, is_development_env())
        .map_err(|e| CoreError::BadRequest(format!("Redirect URI validation failed: {}", e)))
}
use crate::common::entities::app_errors::CoreError;
use crate::common::locale::{canonical_locale_tag, is_valid_locale_tag};
use crate::common::policies::{ClientPolicy, ensure_policy};
use crate::security_constants::{
    BROWSER_REFRESH_ABSOLUTE_TTL_MAX_SECONDS, BROWSER_REFRESH_ABSOLUTE_TTL_MIN_SECONDS,
};

// EIC-governed policy switches on built-in clients are seeded contracts, not tenant
// config: they cannot be enabled through create or update.
fn ensure_eic_policy_immutable(
    client_id: &str,
    require_mfa: Option<bool>,
    assignment_required: Option<bool>,
) -> Result<(), CoreError> {
    if is_system_builtin_client(client_id)
        && (require_mfa == Some(true) || assignment_required == Some(true))
    {
        return Err(CoreError::BadRequest("EIC_BUILTIN_CLIENT_IMMUTABLE".into()));
    }
    Ok(())
}

pub struct ClientServiceImpl<R, P>
where
    R: ClientRepository,
    P: ClientPolicy,
{
    client_repository: Arc<R>,
    policy: Arc<P>,
}

impl<R, P> ClientServiceImpl<R, P>
where
    R: ClientRepository,
    P: ClientPolicy,
{
    pub fn new(client_repository: Arc<R>, policy: Arc<P>) -> Self {
        Self {
            client_repository,
            policy,
        }
    }

    /// Internal method: get client by client_id without permission check
    pub async fn get_client_by_id_internal(
        &self,
        realm_id: &str,
        client_id: &str,
    ) -> Result<ClientApp, CoreError> {
        self.client_repository
            .get_client_app_by_client_id(realm_id, client_id)
            .await
    }
}

impl<R, P> ClientService for ClientServiceImpl<R, P>
where
    R: ClientRepository,
    P: ClientPolicy,
{
    async fn create_client_app(
        &self,
        identity: Identity,
        mut request: CreateClientAppRequest,
    ) -> Result<ClientApp, CoreError> {
        ensure_policy(
            self.policy.can_create_client(identity.clone()).await,
            "Insufficient permissions to create client",
        )?;

        if !identity.has_access_to_realm(&request.realm_id) {
            return Err(CoreError::Forbidden(
                "Access denied: cannot create client in a different realm".to_string(),
            ));
        }

        ensure_eic_policy_immutable(
            &request.client_id,
            request.require_mfa,
            request.assignment_required,
        )?;

        // Reserved client ids are seeded per realm and must not be shadowable through the public create path
        if is_system_builtin_client(&request.client_id) {
            return Err(CoreError::Forbidden(
                "Reserved client id cannot be used".to_string(),
            ));
        }

        // Field-level guards mirror the admin request validators so the ext endpoint (no Valid<>
        // layer) enforces the same bounds
        if request.name.trim().is_empty() || request.name.len() > 100 {
            return Err(CoreError::BadRequest(
                "Client app name must be 1-100 characters".to_string(),
            ));
        }
        if request
            .description
            .as_ref()
            .is_some_and(|description| description.len() > 500)
        {
            return Err(CoreError::BadRequest(
                "Client app description must be at most 500 characters".to_string(),
            ));
        }

        // Assignment-gated EIC apps legitimately carry no redirect URIs (access
        // never flows through /authorize), so only non-empty lists are validated.
        if let Some(ref redirect_uris) = request.redirect_uris
            && !redirect_uris.is_empty()
        {
            validate_redirect_uris_if_needed(redirect_uris)?;
        }
        if let Some(origins) = request.allowed_origins.take() {
            request.allowed_origins = Some(normalize_origins(&origins)?);
        }
        super::validation::validate_login_url(request.login_url.as_deref())?;
        validate_icon_url(request.icon_url.as_ref())?;
        for return_url in [
            &request.email_verify_return_url,
            &request.password_reset_return_url,
        ]
        .into_iter()
        .flatten()
        {
            validate_redirect_uri(return_url, is_development_env())?;
        }
        let ttl = request
            .browser_refresh_absolute_ttl_seconds
            .unwrap_or(2_592_000);
        if !(BROWSER_REFRESH_ABSOLUTE_TTL_MIN_SECONDS..=BROWSER_REFRESH_ABSOLUTE_TTL_MAX_SECONDS)
            .contains(&ttl)
        {
            return Err(CoreError::BadRequest(format!(
                "Browser refresh absolute TTL must be between {} and {} seconds",
                BROWSER_REFRESH_ABSOLUTE_TTL_MIN_SECONDS, BROWSER_REFRESH_ABSOLUTE_TTL_MAX_SECONDS
            )));
        }

        if let Some(raw_locale) = request.default_locale.take() {
            let trimmed = raw_locale.trim();
            if !trimmed.is_empty() {
                if !is_valid_locale_tag(trimmed) {
                    return Err(CoreError::BadRequest(
                        "Invalid default_locale: must be a valid BCP 47 tag (2-35 ASCII letters, digits, or '-')".to_string(),
                    ));
                }
                request.default_locale = Some(canonical_locale_tag(trimmed));
            }
        }

        self.client_repository.create_client_app(request).await
    }

    async fn get_client_app(&self, identity: Identity, id: Uuid) -> Result<ClientApp, CoreError> {
        ensure_policy(
            self.policy.can_read_client(identity.clone()).await,
            "Insufficient permissions to read client",
        )?;

        let client = self.client_repository.get_client_app_by_id(id).await?;

        if !identity.has_access_to_realm(&client.realm_id) {
            return Err(CoreError::Forbidden(
                "Access denied: client belongs to a different realm".to_string(),
            ));
        }

        Ok(client)
    }

    async fn get_client_app_by_client_id(
        &self,
        realm_id: &str,
        client_id: &str,
    ) -> Result<ClientApp, CoreError> {
        // No permission check: used in auth/login for client validation
        self.client_repository
            .get_client_app_by_client_id(realm_id, client_id)
            .await
    }

    async fn list_client_apps(
        &self,
        identity: Identity,
        realm_id: String,
    ) -> Result<Vec<ClientApp>, CoreError> {
        ensure_policy(
            self.policy.can_list_clients(identity.clone()).await,
            "Insufficient permissions to list clients",
        )?;

        if !identity.has_access_to_realm(&realm_id) {
            return Err(CoreError::Forbidden(
                "Access denied: cannot list clients from a different realm".to_string(),
            ));
        }

        self.client_repository.list_client_apps(&realm_id).await
    }

    async fn list_client_apps_paginated(
        &self,
        identity: Identity,
        realm_id: String,
        page: u64,
        page_size: u64,
    ) -> Result<(Vec<ClientApp>, u64), CoreError> {
        ensure_policy(
            self.policy.can_list_clients(identity.clone()).await,
            "Insufficient permissions to list clients",
        )?;

        if !identity.has_access_to_realm(&realm_id) {
            return Err(CoreError::Forbidden(
                "Access denied: cannot list clients from a different realm".to_string(),
            ));
        }

        self.client_repository
            .list_client_apps_paginated(&realm_id, page, page_size)
            .await
    }

    async fn update_client_app(
        &self,
        identity: Identity,
        id: Uuid,
        mut request: UpdateClientAppRequest,
    ) -> Result<ClientApp, CoreError> {
        ensure_policy(
            self.policy.can_update_client(identity.clone()).await,
            "Insufficient permissions to update client",
        )?;

        let client = self
            .client_repository
            .get_client_app_by_id(id)
            .await
            .map_err(|e| {
                if matches!(e, CoreError::NotFound) {
                    return CoreError::NotFound;
                }
                e
            })?;

        if !identity.has_access_to_realm(&client.realm_id) {
            return Err(CoreError::Forbidden(
                "Access denied: cannot update client from a different realm".to_string(),
            ));
        }

        ensure_eic_policy_immutable(
            &client.client_id,
            request.require_mfa,
            request.assignment_required,
        )?;

        // The built-in MCP client is administrable through `enabled` only — its redirect whitelist,
        // PKCE public shape and no-secret are the MCP authorization contract, not tenant config.
        // The repository guard re-checks so a bypassed service path cannot rewrite callbacks either.
        if client.client_id == MCP_CLIENT_ID {
            let only_enabled = request.name.is_none()
                && request.description.is_none()
                && request.redirect_uris.is_none()
                && request.allowed_origins.is_none()
                && request.email_verify_return_url.is_none()
                && request.password_reset_return_url.is_none()
                && request.browser_refresh_absolute_ttl_seconds.is_none()
                && request.icon_url.is_none()
                && request.regenerate_secret.is_none_or(|v| !v)
                && request.device_code_grant_enabled.is_none()
                && request.turnstile_enabled.is_none()
                && request.turnstile_site_key.is_none()
                && request.turnstile_secret_key.is_none()
                && request.phone_policy.is_none()
                && request.allow_phone_read.is_none()
                && request.login_url.is_none()
                && request.default_locale.is_none();
            if !only_enabled {
                return Err(CoreError::BadRequest(
                    "Built-in MCP client only supports enabled updates".to_string(),
                ));
            }
            let enabled = request.enabled.unwrap_or(client.enabled);
            return self
                .client_repository
                .update_enabled_with_mcp_generation(id, enabled)
                .await;
        }

        if let Some(ref redirect_uris) = request.redirect_uris
            && !redirect_uris.is_empty()
        {
            validate_redirect_uris_if_needed(redirect_uris)?;
        }
        if let Some(origins) = request.allowed_origins.take() {
            request.allowed_origins = Some(normalize_origins(&origins)?);
        }
        super::validation::validate_login_url(request.login_url.as_deref())?;
        validate_icon_url(request.icon_url.as_ref())?;
        for return_url in [
            &request.email_verify_return_url,
            &request.password_reset_return_url,
        ]
        .into_iter()
        .flatten()
        {
            validate_redirect_uri(return_url, is_development_env())?;
        }
        if let Some(ttl) = request.browser_refresh_absolute_ttl_seconds
            && !(BROWSER_REFRESH_ABSOLUTE_TTL_MIN_SECONDS
                ..=BROWSER_REFRESH_ABSOLUTE_TTL_MAX_SECONDS)
                .contains(&ttl)
        {
            return Err(CoreError::BadRequest(format!(
                "Browser refresh absolute TTL must be between {} and {} seconds",
                BROWSER_REFRESH_ABSOLUTE_TTL_MIN_SECONDS, BROWSER_REFRESH_ABSOLUTE_TTL_MAX_SECONDS
            )));
        }

        if let Some(raw_locale) = request.default_locale.take() {
            let trimmed = raw_locale.trim();
            if trimmed.is_empty() {
                // Empty string clears stored default_locale to NULL (matches turnstile_site_key convention).
                request.default_locale = Some(String::new());
            } else {
                if !is_valid_locale_tag(trimmed) {
                    return Err(CoreError::BadRequest(
                        "Invalid default_locale: must be a valid BCP 47 tag (2-35 ASCII letters, digits, or '-')".to_string(),
                    ));
                }
                request.default_locale = Some(canonical_locale_tag(trimmed));
            }
        }

        self.client_repository.update_client_app(id, request).await
    }

    async fn delete_client_app(&self, identity: Identity, id: Uuid) -> Result<(), CoreError> {
        ensure_policy(
            self.policy.can_delete_client(identity.clone()).await,
            "Insufficient permissions to delete client",
        )?;

        let client = self.client_repository.get_client_app_by_id(id).await?;

        if !identity.has_access_to_realm(&client.realm_id) {
            return Err(CoreError::Forbidden(
                "Access denied: cannot delete client from a different realm".to_string(),
            ));
        }

        self.client_repository.delete_client_app(id).await
    }
}

impl<R, P> std::fmt::Debug for ClientServiceImpl<R, P>
where
    R: ClientRepository,
    P: ClientPolicy,
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientServiceImpl").finish()
    }
}
