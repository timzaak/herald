use axum::{
    Extension, Json, Router,
    extract::{Path, State},
    routing::{get, post},
};
use herald_api_base::application::http::common::auth_utils::AdminIdentity;
use herald_api_base::application::http::server::api_entities::{ApiError, ApiResult};
use herald_api_base::application::http::state::AppState;
use herald_core::domain::audit::{
    ActorType, AuditAction, AuditCategory, AuditEventRepository, AuditResult, AuditTargetType,
    NewAuditEvent,
};
use herald_core::domain::authentication::Identity;
use herald_core::domain::enterprise_identity::{
    EnterpriseIdentityError, EnterpriseProtocol, OrgIdentityConnection, SamlConnectionConfig,
    SamlIdpCertificate, SamlIdpCertificateSummary, ScimConnectionConfig, error_codes,
    sp_metadata_xml, sp_urls, validate_saml_cert_count,
};
use herald_core::domain::ldap::{LdapDirectorySettings, validate_ldap_settings_json};
use herald_core::infrastructure::secret_sealing::seal_secret;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct EnterpriseAppItem {
    pub client_app_id: Uuid,
    pub client_id: String,
    pub name: String,
    pub enabled: bool,
    pub org_count: i64,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct EnterpriseAppsResponse {
    pub apps: Vec<EnterpriseAppItem>,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct EnterpriseOrgItem {
    pub org_id: Uuid,
    pub external_id: String,
    pub name: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct EnterpriseOrgsResponse {
    pub orgs: Vec<EnterpriseOrgItem>,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionOverviewItem {
    pub protocol: EnterpriseProtocol,
    pub configured: bool,
    pub enabled: bool,
    pub paused: bool,
    pub version: i32,
    pub updated_at: Option<String>,
    pub summary: serde_json::Value,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionsOverviewResponse {
    pub saml: ConnectionOverviewItem,
    pub scim: ConnectionOverviewItem,
    pub ldap: ConnectionOverviewItem,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ScimTokenStatusView {
    pub has_active_token: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token_prefix: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_used_at: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionDetailResponse {
    pub protocol: EnterpriseProtocol,
    pub configured: bool,
    pub enabled: bool,
    pub paused: bool,
    pub version: i32,
    pub updated_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sp_entity_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub acs_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sp_metadata_xml: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scim_base_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scim_token: Option<ScimTokenStatusView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub idp_certificates: Option<Vec<SamlIdpCertificateSummary>>,
    pub config: serde_json::Value,
    pub has_bind_password: bool,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpsertConnectionRequest {
    #[serde(default)]
    pub expected_version: Option<i32>,
    #[serde(default)]
    pub config: serde_json::Value,
    #[serde(default)]
    pub bind_password: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RotateScimTokenResponse {
    pub token: String,
    pub token_prefix: String,
    pub created_at: String,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RevokeScimTokenResponse {
    pub revoked: bool,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeleteConnectionResponse {
    pub deleted: bool,
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/apps", get(list_apps))
        .route("/apps/{clientAppId}/orgs", get(list_orgs))
        .route(
            "/apps/{clientAppId}/orgs/{orgId}/connections",
            get(list_connections),
        )
        .route(
            "/apps/{clientAppId}/orgs/{orgId}/connections/{protocol}",
            get(get_connection)
                .put(upsert_connection)
                .delete(delete_connection),
        )
        .route(
            "/apps/{clientAppId}/orgs/{orgId}/connections/{protocol}/enable",
            post(enable_connection),
        )
        .route(
            "/apps/{clientAppId}/orgs/{orgId}/connections/{protocol}/disable",
            post(disable_connection),
        )
        .route(
            "/apps/{clientAppId}/orgs/{orgId}/connections/scim/pause",
            post(pause_scim),
        )
        .route(
            "/apps/{clientAppId}/orgs/{orgId}/connections/scim/resume",
            post(resume_scim),
        )
        .route(
            "/apps/{clientAppId}/orgs/{orgId}/connections/scim/token/rotate",
            post(rotate_scim_token),
        )
        .route(
            "/apps/{clientAppId}/orgs/{orgId}/connections/scim/token/revoke",
            post(revoke_scim_token),
        )
}

async fn require_dual_read(
    state: &AppState,
    identity: Identity,
) -> Result<AdminIdentity, ApiError> {
    let admin = AdminIdentity::require(identity, "enterprise identity")?;
    admin.require_permission(state, "settings", "view").await?;
    admin.require_permission(state, "orgs", "view").await?;
    Ok(admin)
}

async fn require_dual_manage(
    state: &AppState,
    identity: Identity,
) -> Result<AdminIdentity, ApiError> {
    let admin = AdminIdentity::require(identity, "enterprise identity")?;
    admin
        .require_permission(state, "settings", "manage")
        .await?;
    admin.require_permission(state, "orgs", "manage").await?;
    Ok(admin)
}

fn parse_protocol(raw: &str) -> Result<EnterpriseProtocol, ApiError> {
    EnterpriseProtocol::parse(raw)
        .ok_or_else(|| ApiError::bad_request(format!("unsupported protocol '{raw}'")))
}

fn map_ent_err(err: EnterpriseIdentityError) -> ApiError {
    let code = err.error_code();
    let msg = format!("{code}: {err}");
    match err {
        EnterpriseIdentityError::Disabled | EnterpriseIdentityError::NotFound => {
            ApiError::not_found(msg)
        }
        EnterpriseIdentityError::VersionConflict
        | EnterpriseIdentityError::LoginMethodConflict
        | EnterpriseIdentityError::OrgAdminProtectionViolated
        | EnterpriseIdentityError::IdentityLinkConflict
        | EnterpriseIdentityError::UniquenessConflict(_) => ApiError::conflict(msg),
        EnterpriseIdentityError::ScimPaused => ApiError::forbidden(msg),
        EnterpriseIdentityError::InvalidInput(_) => ApiError::bad_request(msg),
        EnterpriseIdentityError::Database(_) => {
            tracing::error!(error = %err, "enterprise identity db error");
            ApiError::internal("Internal server error")
        }
    }
}

fn build_scim_base_url(base_url: &str, realm_id: &str, org_id: Uuid) -> String {
    format!(
        "{}/scim/v2/{realm_id}/{org_id}",
        base_url.trim_end_matches('/')
    )
}

fn summarize_connection(
    protocol: EnterpriseProtocol,
    conn: Option<&OrgIdentityConnection>,
) -> ConnectionOverviewItem {
    let Some(c) = conn else {
        return ConnectionOverviewItem {
            protocol,
            configured: false,
            enabled: false,
            paused: false,
            version: 0,
            updated_at: None,
            summary: serde_json::json!({}),
        };
    };

    let summary = match protocol {
        EnterpriseProtocol::Saml => {
            let parsed: SamlConnectionConfig =
                serde_json::from_value(c.config_json.clone()).unwrap_or_default();
            serde_json::json!({
                "idpEntityId": parsed.idp_entity_id,
                "ssoUrl": parsed.sso_url,
                "certificateCount": parsed.idp_certificates.len(),
            })
        }
        EnterpriseProtocol::Scim => {
            let parsed: ScimConnectionConfig =
                serde_json::from_value(c.config_json.clone()).unwrap_or_default();
            serde_json::json!({
                "everEnabled": parsed.ever_enabled,
                "stableIdSource": parsed.stable_id_source,
            })
        }
        EnterpriseProtocol::Ldap => {
            serde_json::json!({
                "url": c.config_json.get("url").cloned().unwrap_or(serde_json::Value::Null),
                "baseDn": c.config_json.get("baseDn").cloned().unwrap_or(serde_json::Value::Null),
            })
        }
    };

    ConnectionOverviewItem {
        protocol,
        configured: true,
        enabled: c.enabled,
        paused: c.paused,
        version: c.version,
        updated_at: Some(c.updated_at.to_rfc3339()),
        summary,
    }
}

fn redact_config_for_response(
    protocol: EnterpriseProtocol,
    config_json: &serde_json::Value,
) -> (serde_json::Value, Option<Vec<SamlIdpCertificateSummary>>) {
    match protocol {
        EnterpriseProtocol::Saml => {
            let parsed: SamlConnectionConfig =
                serde_json::from_value(config_json.clone()).unwrap_or_default();
            let cert_summaries = parsed
                .idp_certificates
                .iter()
                .map(|c| SamlIdpCertificateSummary {
                    fingerprint_sha256: c.fingerprint_sha256.clone(),
                    not_after: c.not_after.clone(),
                    added_at: c.added_at.clone(),
                })
                .collect();
            let redacted = serde_json::json!({
                "idpEntityId": parsed.idp_entity_id,
                "ssoUrl": parsed.sso_url,
                "nameIdFormat": parsed.name_id_format,
                "stableIdAttribute": parsed.stable_id_attribute,
                "emailAttribute": parsed.email_attribute,
                "displayNameAttribute": parsed.display_name_attribute,
                "hasIdpMetadataXml": parsed.idp_metadata_xml.as_ref().is_some_and(|s| !s.trim().is_empty()),
            });
            (redacted, Some(cert_summaries))
        }
        EnterpriseProtocol::Scim => (config_json.clone(), None),
        EnterpriseProtocol::Ldap => {
            let mut safe = config_json.clone();
            if let Some(obj) = safe.as_object_mut() {
                obj.remove("bind_password");
                obj.remove("bindPassword");
            }
            (safe, None)
        }
    }
}

async fn build_detail_response(
    state: &AppState,
    realm_id: &str,
    org_id: Uuid,
    protocol: EnterpriseProtocol,
    conn: Option<OrgIdentityConnection>,
) -> Result<ConnectionDetailResponse, ApiError> {
    let (sp_entity_id, acs_url, sp_metadata_xml) = if protocol == EnterpriseProtocol::Saml {
        let (e, a) = sp_urls(&state.public_base_url, realm_id, org_id);
        let m = sp_metadata_xml(&e, &a);
        (Some(e), Some(a), Some(m))
    } else {
        (None, None, None)
    };

    let (scim_base_url, scim_token) = if protocol == EnterpriseProtocol::Scim {
        let meta = state
            .enterprise_identity_repo
            .get_active_scim_token_meta(org_id)
            .await
            .map_err(map_ent_err)?;
        let view = match meta {
            Some(m) => ScimTokenStatusView {
                has_active_token: true,
                token_prefix: Some(m.token_prefix),
                last_used_at: m.last_used_at.map(|t| t.to_rfc3339()),
            },
            None => ScimTokenStatusView {
                has_active_token: false,
                token_prefix: None,
                last_used_at: None,
            },
        };
        (
            Some(build_scim_base_url(
                &state.public_base_url,
                realm_id,
                org_id,
            )),
            Some(view),
        )
    } else {
        (None, None)
    };

    let Some(c) = conn else {
        return Ok(ConnectionDetailResponse {
            protocol,
            configured: false,
            enabled: false,
            paused: false,
            version: 0,
            updated_at: None,
            sp_entity_id,
            acs_url,
            sp_metadata_xml,
            scim_base_url,
            scim_token,
            idp_certificates: if protocol == EnterpriseProtocol::Saml {
                Some(Vec::new())
            } else {
                None
            },
            config: serde_json::json!({}),
            has_bind_password: false,
        });
    };

    let has_bind_password = c.secret_ciphertext.is_some();
    let (config, idp_certificates) = redact_config_for_response(protocol, &c.config_json);

    Ok(ConnectionDetailResponse {
        protocol,
        configured: true,
        enabled: c.enabled,
        paused: c.paused,
        version: c.version,
        updated_at: Some(c.updated_at.to_rfc3339()),
        sp_entity_id,
        acs_url,
        sp_metadata_xml,
        scim_base_url,
        scim_token,
        idp_certificates,
        config,
        has_bind_password,
    })
}

async fn emit_admin_audit(
    state: &AppState,
    admin: &AdminIdentity,
    action: AuditAction,
    org_id: Uuid,
    client_app_id: Uuid,
    protocol: EnterpriseProtocol,
    extra: serde_json::Value,
) {
    let mut details = serde_json::json!({
        "org_id": org_id,
        "client_app_id": client_app_id,
        "protocol": protocol.as_str(),
    });
    if let (Some(dst), Some(src)) = (details.as_object_mut(), extra.as_object()) {
        for (k, v) in src {
            dst.insert(k.clone(), v.clone());
        }
    }
    let event = NewAuditEvent {
        realm_id: admin.realm_id().to_string(),
        category: AuditCategory::OAuth,
        action,
        actor_id: admin.user_id().to_string(),
        actor_type: Some(ActorType::Admin),
        actor_name: None,
        target_type: AuditTargetType::Organization,
        target_id: org_id.to_string(),
        target_name: None,
        result: AuditResult::Success,
        details: Some(details),
        ip_address: None,
        user_agent: None,
        trace_id: None,
    };
    let _ = state.audit_event_repository.create(event).await;
}

#[utoipa::path(
    get,
    path = "/api/admin/enterprise-identity/apps",
    tag = "enterprise-identity",
    security(("bearer_auth" = [])),
    responses(
        (status = 200, description = "Client apps available for enterprise identity config", body = EnterpriseAppsResponse),
        (status = 403, description = "Missing settings.view or orgs.view permission")
    )
)]
pub async fn list_apps(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<ApiResult<EnterpriseAppsResponse>, ApiError> {
    let admin = require_dual_read(&state, identity).await?;
    let apps = state
        .enterprise_identity_repo
        .list_apps(admin.realm_id())
        .await
        .map_err(map_ent_err)?;
    Ok(ApiResult::ok(EnterpriseAppsResponse {
        apps: apps
            .into_iter()
            .map(|a| EnterpriseAppItem {
                client_app_id: a.client_app_id,
                client_id: a.client_id,
                name: a.name,
                enabled: a.enabled,
                org_count: a.org_count,
            })
            .collect(),
    }))
}

#[utoipa::path(
    get,
    path = "/api/admin/enterprise-identity/apps/{clientAppId}/orgs",
    tag = "enterprise-identity",
    security(("bearer_auth" = [])),
    params(("clientAppId" = Uuid, Path, description = "Client App ID")),
    responses(
        (status = 200, description = "Organizations for the client app", body = EnterpriseOrgsResponse),
        (status = 404, description = "Client app not found")
    )
)]
pub async fn list_orgs(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path(client_app_id): Path<Uuid>,
) -> Result<ApiResult<EnterpriseOrgsResponse>, ApiError> {
    let admin = require_dual_read(&state, identity).await?;
    let Some(orgs) = state
        .enterprise_identity_repo
        .list_orgs(admin.realm_id(), client_app_id)
        .await
        .map_err(map_ent_err)?
    else {
        return Err(ApiError::not_found("Client app not found"));
    };
    Ok(ApiResult::ok(EnterpriseOrgsResponse {
        orgs: orgs
            .into_iter()
            .map(|o| EnterpriseOrgItem {
                org_id: o.org_id,
                external_id: o.external_id,
                name: o.name,
            })
            .collect(),
    }))
}

#[utoipa::path(
    get,
    path = "/api/admin/enterprise-identity/apps/{clientAppId}/orgs/{orgId}/connections",
    tag = "enterprise-identity",
    security(("bearer_auth" = [])),
    params(
        ("clientAppId" = Uuid, Path, description = "Client App ID"),
        ("orgId" = Uuid, Path, description = "Organization ID")
    ),
    responses(
        (status = 200, description = "Connection overview", body = ConnectionsOverviewResponse),
        (status = 404, description = "Organization not found")
    )
)]
pub async fn list_connections(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path((client_app_id, org_id)): Path<(Uuid, Uuid)>,
) -> Result<ApiResult<ConnectionsOverviewResponse>, ApiError> {
    let admin = require_dual_read(&state, identity).await?;
    let _org = state
        .enterprise_identity_repo
        .find_org_scope(admin.realm_id(), client_app_id, org_id)
        .await
        .map_err(map_ent_err)?
        .ok_or_else(|| ApiError::not_found("Organization not found"))?;

    let conns = state
        .enterprise_identity_repo
        .list_connections(admin.realm_id(), client_app_id, org_id)
        .await
        .map_err(map_ent_err)?;

    let saml = conns
        .iter()
        .find(|c| c.protocol == EnterpriseProtocol::Saml);
    let scim = conns
        .iter()
        .find(|c| c.protocol == EnterpriseProtocol::Scim);
    let ldap = conns
        .iter()
        .find(|c| c.protocol == EnterpriseProtocol::Ldap);

    Ok(ApiResult::ok(ConnectionsOverviewResponse {
        saml: summarize_connection(EnterpriseProtocol::Saml, saml),
        scim: summarize_connection(EnterpriseProtocol::Scim, scim),
        ldap: summarize_connection(EnterpriseProtocol::Ldap, ldap),
    }))
}

#[utoipa::path(
    get,
    path = "/api/admin/enterprise-identity/apps/{clientAppId}/orgs/{orgId}/connections/{protocol}",
    tag = "enterprise-identity",
    security(("bearer_auth" = [])),
    params(
        ("clientAppId" = Uuid, Path, description = "Client App ID"),
        ("orgId" = Uuid, Path, description = "Organization ID"),
        ("protocol" = String, Path, description = "Protocol: saml | scim | ldap")
    ),
    responses(
        (status = 200, description = "Connection detail", body = ConnectionDetailResponse),
        (status = 404, description = "Organization not found")
    )
)]
pub async fn get_connection(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path((client_app_id, org_id, protocol_raw)): Path<(Uuid, Uuid, String)>,
) -> Result<ApiResult<ConnectionDetailResponse>, ApiError> {
    let admin = require_dual_read(&state, identity).await?;
    let protocol = parse_protocol(&protocol_raw)?;
    let _org = state
        .enterprise_identity_repo
        .find_org_scope(admin.realm_id(), client_app_id, org_id)
        .await
        .map_err(map_ent_err)?
        .ok_or_else(|| ApiError::not_found("Organization not found"))?;

    let conn = state
        .enterprise_identity_repo
        .get_connection(admin.realm_id(), org_id, protocol)
        .await
        .map_err(map_ent_err)?;

    Ok(ApiResult::ok(
        build_detail_response(&state, admin.realm_id(), org_id, protocol, conn).await?,
    ))
}

#[utoipa::path(
    put,
    path = "/api/admin/enterprise-identity/apps/{clientAppId}/orgs/{orgId}/connections/{protocol}",
    tag = "enterprise-identity",
    security(("bearer_auth" = [])),
    params(
        ("clientAppId" = Uuid, Path, description = "Client App ID"),
        ("orgId" = Uuid, Path, description = "Organization ID"),
        ("protocol" = String, Path, description = "Protocol: saml | scim | ldap")
    ),
    request_body = UpsertConnectionRequest,
    responses(
        (status = 200, description = "Updated connection detail", body = ConnectionDetailResponse),
        (status = 409, description = "Version conflict")
    )
)]
pub async fn upsert_connection(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path((client_app_id, org_id, protocol_raw)): Path<(Uuid, Uuid, String)>,
    Json(req): Json<UpsertConnectionRequest>,
) -> Result<ApiResult<ConnectionDetailResponse>, ApiError> {
    let admin = require_dual_manage(&state, identity).await?;
    let protocol = parse_protocol(&protocol_raw)?;
    let _org = state
        .enterprise_identity_repo
        .find_org_scope(admin.realm_id(), client_app_id, org_id)
        .await
        .map_err(map_ent_err)?
        .ok_or_else(|| ApiError::not_found("Organization not found"))?;

    let (config_json, secret_ciphertext, cert_fingerprints) = match protocol {
        EnterpriseProtocol::Saml => {
            let mut saml_cfg: SamlConnectionConfig = serde_json::from_value(req.config)
                .map_err(|e| ApiError::bad_request(format!("invalid SAML config: {e}")))?;
            validate_saml_cert_count(saml_cfg.idp_certificates.len()).map_err(map_ent_err)?;
            let (sp_entity_id, acs_url) = sp_urls(&state.public_base_url, admin.realm_id(), org_id);
            saml_cfg.sp_entity_id = Some(sp_entity_id);
            saml_cfg.acs_url = Some(acs_url);
            let mut fps = Vec::new();
            let mut cleaned_certs = Vec::with_capacity(saml_cfg.idp_certificates.len());
            for cert in saml_cfg.idp_certificates {
                if cert.pem.trim().is_empty() {
                    return Err(ApiError::bad_request(
                        "SAML certificate PEM cannot be empty",
                    ));
                }
                fps.push(cert.fingerprint_sha256.clone());
                cleaned_certs.push(SamlIdpCertificate {
                    pem: cert.pem.trim().to_string(),
                    fingerprint_sha256: cert.fingerprint_sha256,
                    not_after: cert.not_after,
                    added_at: cert.added_at,
                });
            }
            saml_cfg.idp_certificates = cleaned_certs;
            let val = serde_json::to_value(&saml_cfg)
                .map_err(|e| ApiError::internal(format!("serialize SAML config failed: {e}")))?;
            (val, None, fps)
        }
        EnterpriseProtocol::Scim => {
            let mut scim_cfg: ScimConnectionConfig = serde_json::from_value(req.config)
                .map_err(|_| ApiError::bad_request("Invalid SCIM configuration"))?;
            if !matches!(
                scim_cfg.stable_id_source.as_str(),
                "externalId" | "userName"
            ) {
                return Err(ApiError::bad_request("Invalid SCIM stableIdSource"));
            }
            scim_cfg.ever_enabled = false;
            let val = serde_json::to_value(&scim_cfg)
                .map_err(|e| ApiError::internal(format!("serialize SCIM config failed: {e}")))?;
            (val, None, Vec::new())
        }
        EnterpriseProtocol::Ldap => {
            let raw = serde_json::to_string(&req.config)
                .map_err(|e| ApiError::bad_request(format!("invalid LDAP config: {e}")))?;
            validate_ldap_settings_json(&raw)
                .map_err(|e| ApiError::bad_request(format!("invalid LDAP settings: {e}")))?;
            let parsed: LdapDirectorySettings = serde_json::from_value(req.config)
                .map_err(|e| ApiError::bad_request(format!("invalid LDAP settings: {e}")))?;
            let val = serde_json::to_value(&parsed)
                .map_err(|e| ApiError::internal(format!("serialize LDAP config failed: {e}")))?;
            let sealed = if let Some(ref pw) = req.bind_password {
                if pw.is_empty() {
                    None
                } else {
                    let s = seal_secret(pw).map_err(|e| {
                        ApiError::internal(format!("seal bind password failed: {e}"))
                    })?;
                    Some(s.into_bytes())
                }
            } else {
                None
            };
            (val, sealed, Vec::new())
        }
    };

    let updated = state
        .enterprise_identity_repo
        .upsert_connection(
            admin.realm_id(),
            client_app_id,
            org_id,
            protocol,
            config_json,
            secret_ciphertext,
            req.bind_password.is_none(),
            req.expected_version,
        )
        .await
        .map_err(map_ent_err)?;

    emit_admin_audit(
        &state,
        &admin,
        AuditAction::EnterpriseIdentityConnectionUpdate,
        org_id,
        client_app_id,
        protocol,
        serde_json::json!({
            "version": updated.version,
            "cert_fingerprints": cert_fingerprints,
        }),
    )
    .await;

    Ok(ApiResult::ok(
        build_detail_response(&state, admin.realm_id(), org_id, protocol, Some(updated)).await?,
    ))
}

#[utoipa::path(
    post,
    path = "/api/admin/enterprise-identity/apps/{clientAppId}/orgs/{orgId}/connections/{protocol}/enable",
    tag = "enterprise-identity",
    security(("bearer_auth" = [])),
    params(
        ("clientAppId" = Uuid, Path, description = "Client App ID"),
        ("orgId" = Uuid, Path, description = "Organization ID"),
        ("protocol" = String, Path, description = "Protocol: saml | scim | ldap")
    ),
    responses(
        (status = 200, description = "Enabled connection", body = ConnectionDetailResponse),
        (status = 409, description = "Another login method is already enabled")
    )
)]
pub async fn enable_connection(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path((client_app_id, org_id, protocol_raw)): Path<(Uuid, Uuid, String)>,
) -> Result<ApiResult<ConnectionDetailResponse>, ApiError> {
    toggle_connection(state, identity, client_app_id, org_id, protocol_raw, true).await
}

#[utoipa::path(
    post,
    path = "/api/admin/enterprise-identity/apps/{clientAppId}/orgs/{orgId}/connections/{protocol}/disable",
    tag = "enterprise-identity",
    security(("bearer_auth" = [])),
    params(
        ("clientAppId" = Uuid, Path, description = "Client App ID"),
        ("orgId" = Uuid, Path, description = "Organization ID"),
        ("protocol" = String, Path, description = "Protocol: saml | scim | ldap")
    ),
    responses(
        (status = 200, description = "Disabled connection", body = ConnectionDetailResponse)
    )
)]
pub async fn disable_connection(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path((client_app_id, org_id, protocol_raw)): Path<(Uuid, Uuid, String)>,
) -> Result<ApiResult<ConnectionDetailResponse>, ApiError> {
    toggle_connection(state, identity, client_app_id, org_id, protocol_raw, false).await
}

async fn toggle_connection(
    state: AppState,
    identity: Identity,
    client_app_id: Uuid,
    org_id: Uuid,
    protocol_raw: String,
    enabled: bool,
) -> Result<ApiResult<ConnectionDetailResponse>, ApiError> {
    let admin = require_dual_manage(&state, identity).await?;
    let protocol = parse_protocol(&protocol_raw)?;
    let _org = state
        .enterprise_identity_repo
        .find_org_scope(admin.realm_id(), client_app_id, org_id)
        .await
        .map_err(map_ent_err)?
        .ok_or_else(|| ApiError::not_found("Organization not found"))?;

    let updated = state
        .enterprise_identity_repo
        .set_connection_enabled(admin.realm_id(), client_app_id, org_id, protocol, enabled)
        .await
        .map_err(map_ent_err)?;

    emit_admin_audit(
        &state,
        &admin,
        AuditAction::EnterpriseIdentityConnectionToggle,
        org_id,
        client_app_id,
        protocol,
        serde_json::json!({ "enabled": enabled }),
    )
    .await;

    Ok(ApiResult::ok(
        build_detail_response(&state, admin.realm_id(), org_id, protocol, Some(updated)).await?,
    ))
}

#[utoipa::path(
    post,
    path = "/api/admin/enterprise-identity/apps/{clientAppId}/orgs/{orgId}/connections/scim/pause",
    tag = "enterprise-identity",
    security(("bearer_auth" = [])),
    params(
        ("clientAppId" = Uuid, Path, description = "Client App ID"),
        ("orgId" = Uuid, Path, description = "Organization ID")
    ),
    responses(
        (status = 200, description = "SCIM directory paused", body = ConnectionDetailResponse)
    )
)]
pub async fn pause_scim(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path((client_app_id, org_id)): Path<(Uuid, Uuid)>,
) -> Result<ApiResult<ConnectionDetailResponse>, ApiError> {
    toggle_scim_pause(state, identity, client_app_id, org_id, true).await
}

#[utoipa::path(
    post,
    path = "/api/admin/enterprise-identity/apps/{clientAppId}/orgs/{orgId}/connections/scim/resume",
    tag = "enterprise-identity",
    security(("bearer_auth" = [])),
    params(
        ("clientAppId" = Uuid, Path, description = "Client App ID"),
        ("orgId" = Uuid, Path, description = "Organization ID")
    ),
    responses(
        (status = 200, description = "SCIM directory resumed", body = ConnectionDetailResponse)
    )
)]
pub async fn resume_scim(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path((client_app_id, org_id)): Path<(Uuid, Uuid)>,
) -> Result<ApiResult<ConnectionDetailResponse>, ApiError> {
    toggle_scim_pause(state, identity, client_app_id, org_id, false).await
}

async fn toggle_scim_pause(
    state: AppState,
    identity: Identity,
    client_app_id: Uuid,
    org_id: Uuid,
    paused: bool,
) -> Result<ApiResult<ConnectionDetailResponse>, ApiError> {
    let admin = require_dual_manage(&state, identity).await?;
    let updated = state
        .enterprise_identity_repo
        .set_scim_paused(admin.realm_id(), client_app_id, org_id, paused)
        .await
        .map_err(map_ent_err)?;

    emit_admin_audit(
        &state,
        &admin,
        AuditAction::EnterpriseIdentityConnectionToggle,
        org_id,
        client_app_id,
        EnterpriseProtocol::Scim,
        serde_json::json!({ "paused": paused }),
    )
    .await;

    Ok(ApiResult::ok(
        build_detail_response(
            &state,
            admin.realm_id(),
            org_id,
            EnterpriseProtocol::Scim,
            Some(updated),
        )
        .await?,
    ))
}

#[utoipa::path(
    delete,
    path = "/api/admin/enterprise-identity/apps/{clientAppId}/orgs/{orgId}/connections/{protocol}",
    tag = "enterprise-identity",
    security(("bearer_auth" = [])),
    params(
        ("clientAppId" = Uuid, Path, description = "Client App ID"),
        ("orgId" = Uuid, Path, description = "Organization ID"),
        ("protocol" = String, Path, description = "Protocol: saml | scim | ldap")
    ),
    responses(
        (status = 200, description = "Connection deleted", body = DeleteConnectionResponse),
        (status = 409, description = "Admin protection violated")
    )
)]
pub async fn delete_connection(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path((client_app_id, org_id, protocol_raw)): Path<(Uuid, Uuid, String)>,
) -> Result<ApiResult<DeleteConnectionResponse>, ApiError> {
    let admin = require_dual_manage(&state, identity).await?;
    let protocol = parse_protocol(&protocol_raw)?;
    let affected_users = state
        .enterprise_identity_repo
        .delete_connection(admin.realm_id(), client_app_id, org_id, protocol)
        .await
        .map_err(|err| {
            if matches!(err, EnterpriseIdentityError::OrgAdminProtectionViolated) {
                return ApiError::conflict(error_codes::ORG_ADMIN_PROTECTION_VIOLATED);
            }
            map_ent_err(err)
        })?;

    let cache_keys: Vec<String> = affected_users
        .into_iter()
        .map(|uid| format!("org_membership:{}:{org_id}:{uid}", admin.realm_id()))
        .collect();
    if !cache_keys.is_empty() {
        let _ = state.cache.delete_keys(&cache_keys).await;
    }

    emit_admin_audit(
        &state,
        &admin,
        AuditAction::EnterpriseIdentityConnectionDelete,
        org_id,
        client_app_id,
        protocol,
        serde_json::json!({ "deleted": true }),
    )
    .await;

    Ok(ApiResult::ok(DeleteConnectionResponse { deleted: true }))
}

#[utoipa::path(
    post,
    path = "/api/admin/enterprise-identity/apps/{clientAppId}/orgs/{orgId}/connections/scim/token/rotate",
    tag = "enterprise-identity",
    security(("bearer_auth" = [])),
    params(
        ("clientAppId" = Uuid, Path, description = "Client App ID"),
        ("orgId" = Uuid, Path, description = "Organization ID")
    ),
    responses(
        (status = 200, description = "Issued SCIM token (plaintext returned once)", body = RotateScimTokenResponse)
    )
)]
pub async fn rotate_scim_token(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path((client_app_id, org_id)): Path<(Uuid, Uuid)>,
) -> Result<ApiResult<RotateScimTokenResponse>, ApiError> {
    let admin = require_dual_manage(&state, identity).await?;
    let issued = state
        .enterprise_identity_repo
        .rotate_scim_token(
            admin.realm_id(),
            client_app_id,
            org_id,
            Some(admin.user_id()),
        )
        .await
        .map_err(map_ent_err)?;

    emit_admin_audit(
        &state,
        &admin,
        AuditAction::EnterpriseIdentityScimTokenIssue,
        org_id,
        client_app_id,
        EnterpriseProtocol::Scim,
        serde_json::json!({ "token_prefix": issued.token_prefix }),
    )
    .await;

    Ok(ApiResult::ok(RotateScimTokenResponse {
        token: issued.token,
        token_prefix: issued.token_prefix,
        created_at: issued.created_at.to_rfc3339(),
    }))
}

#[utoipa::path(
    post,
    path = "/api/admin/enterprise-identity/apps/{clientAppId}/orgs/{orgId}/connections/scim/token/revoke",
    tag = "enterprise-identity",
    security(("bearer_auth" = [])),
    params(
        ("clientAppId" = Uuid, Path, description = "Client App ID"),
        ("orgId" = Uuid, Path, description = "Organization ID")
    ),
    responses(
        (status = 200, description = "SCIM token revoked", body = RevokeScimTokenResponse)
    )
)]
pub async fn revoke_scim_token(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Path((client_app_id, org_id)): Path<(Uuid, Uuid)>,
) -> Result<ApiResult<RevokeScimTokenResponse>, ApiError> {
    let admin = require_dual_manage(&state, identity).await?;
    let revoked = state
        .enterprise_identity_repo
        .revoke_scim_token(admin.realm_id(), client_app_id, org_id)
        .await
        .map_err(map_ent_err)?;

    emit_admin_audit(
        &state,
        &admin,
        AuditAction::EnterpriseIdentityScimTokenRevoke,
        org_id,
        client_app_id,
        EnterpriseProtocol::Scim,
        serde_json::json!({ "revoked": revoked }),
    )
    .await;

    Ok(ApiResult::ok(RevokeScimTokenResponse { revoked }))
}
