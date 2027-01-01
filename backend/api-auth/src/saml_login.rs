use axum::{
    Form, Router,
    extract::{Path, Query, State},
    http::{StatusCode, header},
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
};
use herald_api_base::application::http::state::AppState;
use herald_core::domain::enterprise_identity::{
    EnterpriseProtocol, SamlConnectionConfig, error_codes, sp_metadata_xml, sp_urls,
};
use samael::{
    AuthnRequestBindingExt, Binding, Certificate, EntityDescriptor, ExpectedRequest,
    ServiceProvider, SignedDuration,
    key_info::{KeyInfo, X509Data},
    metadata::{Endpoint, IdpSsoDescriptor, KeyDescriptor},
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::enterprise_pending::{
    EnterpriseResolveOutcome, emit_login_audit, resolve_enterprise_identity,
};

const AUTHN_STATE_TTL_SECS: u64 = 300;
const CLOCK_SKEW_SECS: i64 = 60;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/{realmId}/{orgId}/metadata", get(sp_metadata))
        .route("/{realmId}/{orgId}/login", get(saml_login))
        .route("/{realmId}/{orgId}/acs", post(saml_acs))
}

#[derive(Debug, Deserialize)]
pub struct SamlLoginQuery {
    #[serde(default)]
    pub oauth_client_id: Option<String>,
    #[serde(default)]
    pub redirect_uri: Option<String>,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub code_challenge: Option<String>,
    #[serde(default)]
    pub code_challenge_method: Option<String>,
    #[serde(default)]
    pub scope: Option<String>,
    #[serde(default)]
    pub nonce: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct SamlAcsForm {
    #[serde(rename = "SAMLResponse")]
    pub saml_response: String,
    #[serde(rename = "RelayState", default)]
    pub relay_state: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SamlAuthnState {
    pub realm_id: String,
    pub client_app_id: Uuid,
    pub org_id: Uuid,
    pub org_display_name: Option<String>,
    pub connection_id: Uuid,
    pub request_id: String,
    pub oauth_client_id: String,
    pub redirect_uri: Option<String>,
    pub state: Option<String>,
    pub code_challenge: Option<String>,
    pub code_challenge_method: Option<String>,
    pub scope: Option<String>,
    pub nonce: Option<String>,
}

fn authn_state_key(relay_state: &str) -> String {
    format!("saml:authn:{relay_state}")
}

fn replay_guard_key(connection_id: Uuid, assertion_id: &str) -> String {
    format!("saml:assert:{connection_id}:{assertion_id}")
}

fn redirect_login_error(
    frontend_url: &str,
    org_id: Uuid,
    code: &str,
    oauth_client_id: Option<&str>,
) -> Response {
    let base = frontend_url.trim_end_matches('/');
    let mut url = format!("{base}/login?enterprise_error={code}&org_id={org_id}");
    if let Some(cid) = oauth_client_id
        && !cid.trim().is_empty()
    {
        url.push_str("&client_id=");
        url.extend(url::form_urlencoded::byte_serialize(cid.as_bytes()));
    }
    Redirect::to(&url).into_response()
}

fn build_idp_descriptor(cfg: &SamlConnectionConfig) -> Result<EntityDescriptor, String> {
    if let Some(ref xml) = cfg.idp_metadata_xml
        && !xml.trim().is_empty()
    {
        return xml
            .parse::<EntityDescriptor>()
            .map_err(|e| format!("failed to parse IdP metadata XML: {e}"));
    }

    let entity_id = cfg
        .idp_entity_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing idpEntityId".to_string())?;
    let sso_url = cfg
        .sso_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing ssoUrl".to_string())?;

    let mut key_descriptors = Vec::with_capacity(cfg.idp_certificates.len());
    for cert in &cfg.idp_certificates {
        let parsed = Certificate::from_pem(cert.pem.as_bytes())
            .map_err(|e| format!("invalid IdP X.509 certificate: {e}"))?;
        let der_b64 =
            base64::Engine::encode(&base64::engine::general_purpose::STANDARD, parsed.as_der());
        key_descriptors.push(KeyDescriptor {
            key_use: Some("signing".to_string()),
            key_info: KeyInfo {
                id: None,
                x509_data: vec![X509Data {
                    certificates: vec![der_b64],
                }],
            },
            encryption_methods: Vec::new(),
        });
    }

    Ok(EntityDescriptor {
        entity_id: entity_id.to_string(),
        id: None,
        valid_until: None,
        cache_duration: None,
        signature: None,
        role_descriptors: Vec::new(),
        idp_sso_descriptors: vec![IdpSsoDescriptor {
            id: None,
            valid_until: None,
            cache_duration: None,
            protocol_support_enumeration: Some("urn:oasis:names:tc:SAML:2.0:protocol".to_string()),
            error_url: None,
            signature: None,
            extensions: None,
            key_descriptors,
            organization: None,
            contact_people: Vec::new(),
            want_authn_requests_signed: None,
            artifact_resolution_services: Vec::new(),
            single_logout_services: Vec::new(),
            manage_name_id_services: Vec::new(),
            name_id_formats: Vec::new(),
            single_sign_on_services: vec![Endpoint {
                binding: Binding::HttpRedirect.uri().to_string(),
                location: sso_url.to_string(),
                response_location: None,
            }],
            name_id_mapping_services: Vec::new(),
            assertion_id_request_services: Vec::new(),
            attribute_profiles: Vec::new(),
            attributes: Vec::new(),
        }],
        sp_sso_descriptors: Vec::new(),
        attribute_authority_descriptors: Vec::new(),
        authn_authority_descriptors: Vec::new(),
        pdp_descriptors: Vec::new(),
        affiliation_descriptor: None,
        organization: None,
        contact_people: Vec::new(),
    })
}

fn build_sp(
    entity_id: &str,
    acs_url: &str,
    idp: EntityDescriptor,
) -> Result<ServiceProvider, String> {
    ServiceProvider::builder(entity_id, acs_url)
        .max_clock_skew(SignedDuration::from_secs(CLOCK_SKEW_SECS))
        .build_with_idp(idp)
        .map_err(|e| format!("failed to build SAML SP: {e}"))
}

fn extract_attribute_value(
    assertion: &samael::VerifiedAssertion,
    attr_name: Option<&str>,
) -> Option<String> {
    let target = attr_name?.trim();
    if target.is_empty() {
        return None;
    }
    for stmt in &assertion.attribute_statements {
        for attr in &stmt.attributes {
            let matches_name = attr.name.eq_ignore_ascii_case(target)
                || attr
                    .friendly_name
                    .as_deref()
                    .is_some_and(|f| f.eq_ignore_ascii_case(target));
            if matches_name
                && let Some(val) = attr.values.first()
                && let Some(text) = val.value.as_deref()
            {
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_string());
                }
            }
        }
    }
    None
}

#[utoipa::path(
    get,
    path = "/api/auth/saml/{realmId}/{orgId}/metadata",
    tag = "enterprise-identity",
    params(
        ("realmId" = String, Path, description = "Realm ID"),
        ("orgId" = Uuid, Path, description = "Organization ID")
    ),
    responses((status = 200, description = "SP metadata", body = String, content_type = "application/samlmetadata+xml"))
)]
pub async fn sp_metadata(
    State(state): State<AppState>,
    Path((realm_id, org_id)): Path<(String, Uuid)>,
) -> Response {
    if !state.enterprise_identity_enabled {
        return (
            StatusCode::NOT_FOUND,
            error_codes::ENTERPRISE_IDENTITY_DISABLED,
        )
            .into_response();
    }
    let (entity_id, acs_url) = sp_urls(&state.public_base_url, &realm_id, org_id);
    let xml = sp_metadata_xml(&entity_id, &acs_url);
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/samlmetadata+xml")],
        xml,
    )
        .into_response()
}

pub async fn saml_login(
    State(state): State<AppState>,
    Path((realm_id, org_id)): Path<(String, Uuid)>,
    Query(query): Query<SamlLoginQuery>,
) -> Response {
    if !state.enterprise_identity_enabled {
        return redirect_login_error(
            &state.public_base_url,
            org_id,
            error_codes::ENTERPRISE_IDENTITY_DISABLED,
            query.oauth_client_id.as_deref(),
        );
    }

    let Ok(Some((client_app_id, _ext_id, org_display_name, cid))) = state
        .enterprise_identity_repo
        .find_org_for_login(&realm_id, org_id, query.oauth_client_id.as_deref())
        .await
    else {
        return redirect_login_error(
            &state.public_base_url,
            org_id,
            error_codes::NO_LOGIN_METHOD_AVAILABLE,
            query.oauth_client_id.as_deref(),
        );
    };

    let (Some(uri), Some(nonce)) = (&query.redirect_uri, &query.state) else {
        return (StatusCode::BAD_REQUEST, "Missing OAuth context").into_response();
    };
    if let Err(e) =
        crate::oauth_oidc::load_and_match_state(&state.cache, &cid, uri, nonce, &realm_id, false)
            .await
    {
        return e.into_response();
    }
    let Ok(Some(conn)) = state
        .enterprise_identity_repo
        .get_connection(&realm_id, org_id, EnterpriseProtocol::Saml)
        .await
    else {
        return redirect_login_error(
            &state.public_base_url,
            org_id,
            error_codes::NO_LOGIN_METHOD_AVAILABLE,
            query.oauth_client_id.as_deref(),
        );
    };

    if !conn.enabled {
        return redirect_login_error(
            &state.public_base_url,
            org_id,
            error_codes::NO_LOGIN_METHOD_AVAILABLE,
            query.oauth_client_id.as_deref(),
        );
    }

    let cfg: SamlConnectionConfig = match serde_json::from_value(conn.config_json) {
        Ok(c) => c,
        Err(_) => {
            return redirect_login_error(
                &state.public_base_url,
                org_id,
                error_codes::SAML_RESPONSE_INVALID,
                query.oauth_client_id.as_deref(),
            );
        }
    };

    let (entity_id, acs_url) = sp_urls(&state.public_base_url, &realm_id, org_id);
    let idp_desc = match build_idp_descriptor(&cfg) {
        Ok(d) => d,
        Err(err) => {
            tracing::warn!(%org_id, error = %err, "failed to build SAML IdP descriptor");
            return redirect_login_error(
                &state.public_base_url,
                org_id,
                error_codes::NO_LOGIN_METHOD_AVAILABLE,
                query.oauth_client_id.as_deref(),
            );
        }
    };
    let sso_url = idp_desc
        .idp_sso_descriptors
        .first()
        .and_then(|d| d.single_sign_on_services.first())
        .map(|ep| ep.location.clone())
        .or(cfg.sso_url.clone())
        .unwrap_or_default();

    let sp = match build_sp(&entity_id, &acs_url, idp_desc) {
        Ok(s) => s,
        Err(err) => {
            tracing::warn!(%org_id, error = %err, "failed to build SAML SP");
            return redirect_login_error(
                &state.public_base_url,
                org_id,
                error_codes::NO_LOGIN_METHOD_AVAILABLE,
                query.oauth_client_id.as_deref(),
            );
        }
    };

    let authn_req = match sp.make_authn_request(&sso_url) {
        Ok(r) => r,
        Err(err) => {
            tracing::warn!(%org_id, error = %err, "failed to build AuthnRequest");
            return redirect_login_error(
                &state.public_base_url,
                org_id,
                error_codes::NO_LOGIN_METHOD_AVAILABLE,
                query.oauth_client_id.as_deref(),
            );
        }
    };

    // SAML Bindings 2.0 caps RelayState at 80 bytes; UUIDv7 simple hex is 32 bytes.
    let relay_state = Uuid::now_v7().simple().to_string();
    let stored = SamlAuthnState {
        realm_id,
        client_app_id,
        org_id,
        org_display_name,
        connection_id: conn.id,
        request_id: authn_req.id.clone(),
        oauth_client_id: cid,
        redirect_uri: query.redirect_uri,
        state: query.state,
        code_challenge: query.code_challenge,
        code_challenge_method: query.code_challenge_method,
        scope: query.scope,
        nonce: query.nonce,
    };

    if let Ok(json) = serde_json::to_string(&stored)
        && state
            .cache
            .set_ex(
                &authn_state_key(&relay_state),
                json.into_bytes(),
                AUTHN_STATE_TTL_SECS,
            )
            .await
            .is_err()
    {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            "failed to store authn state",
        )
            .into_response();
    }

    match authn_req.redirect(&relay_state) {
        Ok(redirect_url) => Redirect::to(&redirect_url).into_response(),
        Err(err) => {
            tracing::warn!(%org_id, error = %err, "failed to encode SAML redirect binding");
            redirect_login_error(
                &state.public_base_url,
                org_id,
                error_codes::SAML_RESPONSE_INVALID,
                Some(stored.oauth_client_id.as_str()),
            )
        }
    }
}

pub async fn saml_acs(
    State(state): State<AppState>,
    Path((realm_id, org_id)): Path<(String, Uuid)>,
    Form(form): Form<SamlAcsForm>,
) -> Response {
    if !state.enterprise_identity_enabled {
        return redirect_login_error(
            &state.public_base_url,
            org_id,
            error_codes::ENTERPRISE_IDENTITY_DISABLED,
            None,
        );
    }

    if form.relay_state.trim().is_empty() {
        return redirect_login_error(
            &state.public_base_url,
            org_id,
            error_codes::SAML_RESPONSE_INVALID,
            None,
        );
    }

    let raw_state = match state
        .cache
        .get_del(&authn_state_key(&form.relay_state))
        .await
    {
        Ok(Some(s)) => s,
        _ => {
            return redirect_login_error(
                &state.public_base_url,
                org_id,
                error_codes::SAML_RESPONSE_REPLAYED,
                None,
            );
        }
    };

    let authn_state: SamlAuthnState = match serde_json::from_slice(&raw_state) {
        Ok(s) => s,
        Err(_) => {
            return redirect_login_error(
                &state.public_base_url,
                org_id,
                error_codes::SAML_RESPONSE_INVALID,
                None,
            );
        }
    };

    if authn_state.realm_id != realm_id || authn_state.org_id != org_id {
        return redirect_login_error(
            &state.public_base_url,
            org_id,
            error_codes::SAML_RESPONSE_INVALID,
            Some(authn_state.oauth_client_id.as_str()),
        );
    }

    // Re-check connection is still enabled (prevents completing in-flight login after disable).
    let Ok(Some(conn)) = state
        .enterprise_identity_repo
        .get_connection(&realm_id, org_id, EnterpriseProtocol::Saml)
        .await
    else {
        return redirect_login_error(
            &state.public_base_url,
            org_id,
            error_codes::NO_LOGIN_METHOD_AVAILABLE,
            Some(authn_state.oauth_client_id.as_str()),
        );
    };

    if !conn.enabled || conn.id != authn_state.connection_id {
        return redirect_login_error(
            &state.public_base_url,
            org_id,
            error_codes::NO_LOGIN_METHOD_AVAILABLE,
            Some(authn_state.oauth_client_id.as_str()),
        );
    }

    let cfg: SamlConnectionConfig = match serde_json::from_value(conn.config_json) {
        Ok(c) => c,
        Err(_) => {
            return redirect_login_error(
                &state.public_base_url,
                org_id,
                error_codes::SAML_RESPONSE_INVALID,
                Some(authn_state.oauth_client_id.as_str()),
            );
        }
    };

    let (entity_id, acs_url) = sp_urls(&state.public_base_url, &realm_id, org_id);
    let idp_desc = match build_idp_descriptor(&cfg) {
        Ok(d) => d,
        Err(_) => {
            return redirect_login_error(
                &state.public_base_url,
                org_id,
                error_codes::SAML_RESPONSE_INVALID,
                Some(authn_state.oauth_client_id.as_str()),
            );
        }
    };
    let sp = match build_sp(&entity_id, &acs_url, idp_desc) {
        Ok(s) => s,
        Err(_) => {
            return redirect_login_error(
                &state.public_base_url,
                org_id,
                error_codes::SAML_RESPONSE_INVALID,
                Some(authn_state.oauth_client_id.as_str()),
            );
        }
    };

    let assertion = match sp.parse_post_response(
        &form.saml_response,
        ExpectedRequest::One(&authn_state.request_id),
    ) {
        Ok(a) => a,
        Err(err) => {
            tracing::warn!(%org_id, error = %err, "SAML response validation failed");
            emit_login_audit(
                &state,
                &realm_id,
                org_id,
                EnterpriseProtocol::Saml,
                None,
                false,
                Some(error_codes::SAML_RESPONSE_INVALID),
            )
            .await;
            return redirect_login_error(
                &state.public_base_url,
                org_id,
                error_codes::SAML_RESPONSE_INVALID,
                Some(authn_state.oauth_client_id.as_str()),
            );
        }
    };

    let guard_key = replay_guard_key(conn.id, &assertion.id);
    let fresh = state
        .cache
        .consume_replay_guard(&guard_key, &assertion.id, AUTHN_STATE_TTL_SECS)
        .await
        .unwrap_or(false);
    if !fresh {
        emit_login_audit(
            &state,
            &realm_id,
            org_id,
            EnterpriseProtocol::Saml,
            None,
            false,
            Some(error_codes::SAML_RESPONSE_REPLAYED),
        )
        .await;
        return redirect_login_error(
            &state.public_base_url,
            org_id,
            error_codes::SAML_RESPONSE_REPLAYED,
            Some(authn_state.oauth_client_id.as_str()),
        );
    }

    let external_subject = extract_attribute_value(&assertion, cfg.stable_id_attribute.as_deref())
        .or_else(|| {
            assertion
                .subject
                .as_ref()
                .and_then(|s| s.name_id.as_ref())
                .map(|n| n.value.trim().to_string())
                .filter(|s| !s.is_empty())
        });

    let Some(subject) = external_subject else {
        return redirect_login_error(
            &state.public_base_url,
            org_id,
            error_codes::SAML_RESPONSE_INVALID,
            Some(authn_state.oauth_client_id.as_str()),
        );
    };

    let asserted_email = extract_attribute_value(&assertion, cfg.email_attribute.as_deref())
        .or_else(|| extract_attribute_value(&assertion, Some("email")))
        .or_else(|| extract_attribute_value(&assertion, Some("mail")));
    let display_name = extract_attribute_value(&assertion, cfg.display_name_attribute.as_deref())
        .or_else(|| extract_attribute_value(&assertion, Some("displayName")));

    match resolve_enterprise_identity(
        &state,
        &realm_id,
        authn_state.client_app_id,
        org_id,
        authn_state.org_display_name,
        EnterpriseProtocol::Saml,
        &subject,
        asserted_email,
        display_name,
        authn_state.oauth_client_id.clone(),
        authn_state.redirect_uri.clone(),
        authn_state.state.clone(),
    )
    .await
    {
        Ok(EnterpriseResolveOutcome::Authenticated { user_id }) => {
            let (client, Some(uri), Some(nonce)) = (
                &authn_state.oauth_client_id,
                &authn_state.redirect_uri,
                &authn_state.state,
            ) else {
                return (StatusCode::BAD_REQUEST, "Missing OAuth context").into_response();
            };
            match crate::oauth_oidc::oauth_consent_redirect_if_needed(
                &state, &realm_id, user_id, client, client, uri, nonce,
            )
            .await
            {
                Ok(Some(_)) => {
                    let tokens = match crate::enterprise_pending::issue_enterprise_browser_token(
                        &state,
                        &realm_id,
                        user_id,
                        Some(client),
                        EnterpriseProtocol::Saml,
                        false,
                    )
                    .await
                    {
                        Ok(t) => t,
                        Err(e) => return e.into_response(),
                    };
                    match crate::oauth_oidc::store_consent_ticket_and_build_url(
                        &state, &realm_id, client, client, uri, nonce, tokens,
                    )
                    .await
                    {
                        Ok(consent_url) => return Redirect::to(&consent_url).into_response(),
                        Err(e) => return e.into_response(),
                    }
                }
                Ok(None) => {}
                Err(e) => return e.into_response(),
            }
            match crate::enterprise_pending::oauth_redirect(
                &state,
                &realm_id,
                client,
                uri,
                nonce,
                user_id,
                EnterpriseProtocol::Saml,
                false,
            )
            .await
            {
                Ok(url) => Redirect::to(&url).into_response(),
                Err(e) => e.into_response(),
            }
        }
        Ok(EnterpriseResolveOutcome::PendingChallenge { token, status: _ }) => {
            let base = state.public_base_url.trim_end_matches('/');
            Redirect::to(&format!(
                "{base}/login?org_challenge={token}&org_id={org_id}"
            ))
            .into_response()
        }
        Ok(EnterpriseResolveOutcome::Denied { code }) => redirect_login_error(
            &state.public_base_url,
            org_id,
            code,
            Some(authn_state.oauth_client_id.as_str()),
        ),
        Err(err) => {
            tracing::error!(%org_id, error = %err, "SAML identity resolution failed");
            redirect_login_error(
                &state.public_base_url,
                org_id,
                error_codes::SAML_RESPONSE_INVALID,
                Some(authn_state.oauth_client_id.as_str()),
            )
        }
    }
}
