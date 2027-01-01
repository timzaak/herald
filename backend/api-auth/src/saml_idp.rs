use crate::eic_access_gate;
use axum::{
    Extension, Json,
    extract::{Path, RawQuery, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use herald_api_base::application::http::{
    auth::util::ClientIp,
    common::public_helper::{realm_exists, realm_public_url, saml_idp_urls},
    rate_limit::rate_limit_hit,
    server::api_entities::ApiError,
    state::AppState,
};
use herald_core::{
    domain::{
        audit::AuditAction,
        authentication::{Identity, ReauthFactor, TargetOperation, TokenCredentialContext},
        client::ports::ClientService,
        legal::LegalAgreementSummary,
    },
    infrastructure::saml_idp_crypto as crypto,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, Row};
use utoipa::ToSchema;
use uuid::Uuid;
#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SamlPostFormPayload {
    pub acs_url: String,
    pub saml_response: String,
    pub relay_state: Option<String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SamlDisclosureAttributeDto {
    pub attribute_key: String,
    pub saml_name: String,
    pub required: bool,
    pub newly_requested: bool,
    pub preview_value: Option<String>,
    pub will_send: bool,
    pub omitted_reason: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SamlIdpTransactionProbeResponse {
    pub tx_id: Uuid,
    pub realm_id: String,
    pub client_app_id: Uuid,
    pub client_id: String,
    pub client_app_name: String,
    pub client_app_icon_url: Option<String>,
    pub sp_entity_id: String,
    pub is_passive: bool,
    pub force_authn: bool,
    pub status: String,
    pub passive_error_form: Option<SamlPostFormPayload>,
    pub legal_consent_required: bool,
    pub pending_agreements: Vec<LegalAgreementSummary>,
    pub reauth_required: bool,
    pub force_fresh_login_required: bool,
    pub mfa_required: bool,
    pub mfa_enrollment_required: bool,
    pub allowed_reauth_factors: Vec<ReauthFactor>,
    pub disclosure_confirmation_required: bool,
    pub disclosure_attributes: Vec<SamlDisclosureAttributeDto>,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SamlIdpTransactionDecisionRequest {
    pub approved: bool,
    #[serde(default)]
    pub reauth_token: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SamlIdpTransactionDecisionResponse {
    pub status: String,
    pub form_post: Option<SamlPostFormPayload>,
}

fn failure<T>(_: T) -> ApiError {
    ApiError::internal("SAML operation failed")
}
fn stale() -> ApiError {
    let code = "EIC_SAML_TRANSACTION_CONSUMED_OR_EXPIRED";
    ApiError::with_error_code(StatusCode::CONFLICT, code, code)
}
fn invalid(code: &str) -> ApiError {
    ApiError::with_error_code(StatusCode::BAD_REQUEST, code, code)
}
fn digest(value: Value) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(value.to_string()))
}
#[utoipa::path(get,path="/api/saml/idp/{realmId}/metadata",operation_id="getSamlIdpMetadata",responses((status=200,body=String,content_type="application/samlmetadata+xml")))]
pub async fn metadata(
    State(state): State<AppState>,
    Path(r): Path<String>,
    ClientIp(ip): ClientIp,
) -> Result<Response, ApiError> {
    rate_limit_hit(&state, format!("rl:eic-saml-meta:ip:{ip}"), 60, 60).await?;
    if !realm_exists(&state.pool, &r).await.map_err(failure)? {
        return Err(ApiError::not_found("Realm not found"));
    }
    crypto::ensure_active(&state.pool, &r, &state.jwt_secret)
        .await
        .map_err(failure)?;
    let urls = saml_idp_urls(&state, &r).await?;
    let certs = sqlx::query_scalar(
        "SELECT certificate_pem
        FROM eic_saml_idp_certificates
        WHERE realm_id=$1 AND status<>'retired'
        ORDER BY status",
    )
    .bind(r)
    .fetch_all(&state.pool)
    .await
    .map_err(failure)?;
    let xml = crypto::metadata(&urls.metadata, &urls.sso, &certs).map_err(failure)?;
    Ok((
        [
            (
                header::CONTENT_TYPE,
                "application/samlmetadata+xml; charset=utf-8",
            ),
            (header::CACHE_CONTROL, "no-store"),
        ],
        xml,
    )
        .into_response())
}

#[derive(sqlx::FromRow, Serialize)]
struct Sp {
    client_app_id: Uuid,
    client_id: String,
    sp_entity_id: String,
    acs_url: String,
    sp_signing_certificates_pem: sqlx::types::Json<Vec<String>>,
    request_email: bool,
    request_display_name: bool,
    updated_at: DateTime<Utc>,
}
async fn sp(conn: &mut PgConnection, r: &str, entity: &str) -> Result<Sp, ApiError> {
    sqlx::query_as(
        "SELECT s.*,c.client_id
        FROM eic_saml_sp_apps s
        JOIN client_app c ON c.id=s.client_app_id AND c.realm_id=s.realm_id
        WHERE s.realm_id=$1 AND s.sp_entity_id=$2 AND s.enabled AND c.enabled FOR SHARE OF c,s",
    )
    .bind(r)
    .bind(entity)
    .fetch_optional(conn)
    .await
    .map_err(failure)?
    .filter(|s: &Sp| !herald_core::domain::client::is_system_builtin_client(&s.client_id))
    .ok_or_else(|| eic_access_gate::denied("EIC_SAML_SP_UNTRUSTED"))
}
#[utoipa::path(get,path="/api/saml/idp/{realmId}/sso",operation_id="handleSamlIdpSsoRedirect",responses((status=302,description="Continue SSO")))]
pub async fn sso(
    State(state): State<AppState>,
    Path(r): Path<String>,
    ClientIp(ip): ClientIp,
    RawQuery(raw): RawQuery,
) -> Result<Response, ApiError> {
    rate_limit_hit(&state, format!("rl:eic-saml-sso:ip:{ip}"), 30, 60).await?;
    let raw = raw.unwrap_or_default();
    if raw.len() > 32768 {
        return Err(ApiError::bad_request("SAML query too large"));
    }
    let mut continuation =
        url::Url::parse(&realm_public_url(&state, &r, "auth/saml-continue").await?)
            .map_err(failure)?;
    let params: Vec<_> = url::form_urlencoded::parse(raw.as_bytes()).collect();
    for name in ["SAMLRequest", "RelayState", "Signature", "SigAlg"] {
        let count = params.iter().filter(|(k, _)| k == name).count();
        if count > 1 {
            return Err(ApiError::bad_request("Duplicate SAML parameter"));
        }
    }
    if ["Signature", "SigAlg"]
        .iter()
        .any(|name| !params.iter().any(|(k, v)| k == name && !v.is_empty()))
    {
        continuation
            .query_pairs_mut()
            .append_pair("error", "EIC_SAML_REQUEST_UNSIGNED");
        return Ok((
            StatusCode::FOUND,
            [(header::LOCATION, continuation.as_str())],
        )
            .into_response());
    }
    let relay = params
        .iter()
        .find(|(k, _)| k == "RelayState")
        .map(|(_, v)| v.as_ref());
    if relay.is_some_and(|v| v.len() > 80 || v.chars().any(char::is_control)) {
        return Err(ApiError::bad_request("Invalid RelayState"));
    }
    let sig = || invalid("EIC_SAML_SIGNATURE_INVALID");
    let req = samael::UnverifiedAuthnRequest::from_redirect_query_with_max_bytes(&raw, 65536)
        .map_err(|_| sig())?;
    let entity = req.unverified_issuer().ok_or_else(sig)?;
    let destination = saml_idp_urls(&state, &r).await?.sso;
    let mut tx = state.pool.begin().await.map_err(failure)?;
    let sp = sp(&mut tx, &r, entity).await?;
    let certs = sp
        .sp_signing_certificates_pem
        .iter()
        .filter_map(|v| samael::Certificate::from_pem(v.as_bytes()).ok())
        .filter(|c| {
            c.not_before() <= samael::Timestamp::now() && c.not_after() > samael::Timestamp::now()
        })
        .collect::<Vec<_>>();
    let verified = req
        .verify_with_certs(&certs, &samael::SignaturePolicy::default())
        .map_err(|_| sig())?;
    let request = verified.request();
    if request
        .destination
        .as_ref()
        .is_some_and(|v| v != &destination)
        || request
            .assertion_consumer_service_url
            .as_ref()
            .is_some_and(|v| v != &sp.acs_url)
        || request
            .protocol_binding
            .as_deref()
            .is_some_and(|v| v != crypto::POST)
        || request.assertion_consumer_service_index.is_some()
    {
        return Err(invalid("EIC_SAML_ACS_MISMATCH"));
    }
    if request.version != "2.0"
        || request
            .name_id_policy
            .as_ref()
            .and_then(|p| p.format.as_deref())
            .is_some_and(|v| {
                !matches!(
                    v,
                    crypto::PERSISTENT | "urn:oasis:names:tc:SAML:1.1:nameid-format:unspecified"
                )
            })
    {
        return Err(ApiError::bad_request("Unsupported SAML request"));
    }
    let instant = DateTime::from_timestamp(request.issue_instant.as_second(), 0)
        .ok_or_else(|| invalid("EIC_SAML_REQUEST_EXPIRED"))?;
    if !(-60..=300).contains(&Utc::now().signed_duration_since(instant).num_seconds()) {
        return Err(invalid("EIC_SAML_REQUEST_EXPIRED"));
    }
    sqlx::query("DELETE FROM eic_saml_request_replays WHERE realm_id=$1 AND expires_at<=now()")
        .bind(&r)
        .execute(&mut *tx)
        .await
        .map_err(failure)?;
    let res = sqlx::query("INSERT INTO eic_saml_request_replays(realm_id,client_app_id,sp_entity_id,request_id,expires_at)
        VALUES($1,$2,$3,$4,now()+interval '7 minutes')
        ON CONFLICT DO NOTHING")
        .bind(&r)
        .bind(sp.client_app_id)
        .bind(&sp.sp_entity_id)
        .bind(&request.id)
        .execute(&mut *tx)
        .await
        .map_err(failure)?;
    if res.rows_affected() == 0 {
        sqlx::query("INSERT INTO audit_events(realm_id,category,action,actor_id,actor_type,target_type,target_id,
            result,details)
            VALUES($1,'auth',$2,$3,'system','client_app',$4,'failure',$5)")
            .bind(&r)
            .bind(json!(AuditAction::EicSamlSsoDenied).as_str())
            .bind(&sp.sp_entity_id)
            .bind(sp.client_app_id.to_string())
            .bind(json!({"reason":"EIC_SAML_REQUEST_REPLAYED"}))
            .execute(&mut *tx)
            .await
            .map_err(failure)?;
        continuation
            .query_pairs_mut()
            .append_pair("error", "EIC_SAML_REQUEST_REPLAYED");
    } else {
        let passive = request.is_passive.unwrap_or(false);
        let id: Uuid = sqlx::query_scalar("INSERT INTO eic_saml_authn_transactions(realm_id,client_app_id,request_id,sp_entity_id,acs_url,
            relay_state,sp_config_digest,force_authn,is_passive,issue_instant,status,expires_at)
            VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,'pending',now()+interval '5 minutes')
            RETURNING id")
            .bind(&r)
            .bind(sp.client_app_id)
            .bind(&request.id)
            .bind(&sp.sp_entity_id)
            .bind(&sp.acs_url)
            .bind(relay)
            .bind(digest(json!(sp)))
            .bind(request.force_authn.unwrap_or(false))
            .bind(passive)
            .bind(instant)
            .fetch_one(&mut *tx)
            .await
            .map_err(failure)?;
        continuation
            .query_pairs_mut()
            .append_pair("tx", &id.to_string());
        if passive {
            continuation.query_pairs_mut().append_pair("passive", "1");
        }
    }
    tx.commit().await.map_err(failure)?;
    Ok((
        StatusCode::FOUND,
        [
            (header::LOCATION, continuation.as_str()),
            (header::CACHE_CONTROL, "no-store"),
        ],
    )
        .into_response())
}

#[derive(sqlx::FromRow)]
struct Pending {
    id: Uuid,
    realm_id: String,
    client_app_id: Uuid,
    request_id: String,
    sp_entity_id: String,
    acs_url: String,
    relay_state: Option<String>,
    sp_config_digest: String,
    probe_digest: Option<String>,
    force_authn: bool,
    is_passive: bool,
    created_at: DateTime<Utc>,
}
async fn pending(conn: &mut PgConnection, r: &str, id: Uuid) -> Result<(Pending, Sp), ApiError> {
    let t: Pending = sqlx::query_as(
        "SELECT *
        FROM eic_saml_authn_transactions
        WHERE realm_id=$1 AND id=$2 AND status='pending' AND expires_at>now() FOR UPDATE",
    )
    .bind(r)
    .bind(id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(failure)?
    .ok_or_else(stale)?;
    let cfg = sp(conn, r, &t.sp_entity_id).await.map_err(|_| stale())?;
    if t.client_app_id != cfg.client_app_id || t.sp_config_digest != digest(json!(cfg)) {
        return Err(stale());
    }
    Ok((t, cfg))
}
async fn consume(
    conn: &mut PgConnection,
    t: &Pending,
    uid: Option<Uuid>,
    status: &str,
) -> Result<(), ApiError> {
    if sqlx::query(
        "UPDATE eic_saml_authn_transactions
        SET status=$2,consumed_by_user_id=$3,consumed_at=now()
        WHERE id=$1 AND status='pending' AND expires_at>clock_timestamp()",
    )
    .bind(t.id)
    .bind(status)
    .bind(uid)
    .execute(conn)
    .await
    .map_err(failure)?
    .rows_affected()
        != 1
    {
        return Err(stale());
    }
    Ok(())
}
async fn form(
    state: &AppState,
    conn: &mut PgConnection,
    t: &Pending,
    name: Option<&str>,
    attrs: Vec<samael::ResponseAttribute<'_>>,
) -> Result<SamlPostFormPayload, ApiError> {
    let issuer = saml_idp_urls(state, &t.realm_id).await?.metadata;
    let saml_response = crypto::sign(
        conn,
        &state.jwt_secret,
        crypto::ResponseInput {
            realm: &t.realm_id,
            issuer: &issuer,
            audience: &t.sp_entity_id,
            acs: &t.acs_url,
            request: &t.request_id,
            name_id: name,
            attrs,
        },
    )
    .await
    .map_err(failure)?;
    Ok(SamlPostFormPayload {
        acs_url: t.acs_url.clone(),
        saml_response,
        relay_state: t.relay_state.clone(),
    })
}
#[utoipa::path(post,path="/api/saml/idp/{realmId}/transactions/{txId}/passive-abort",operation_id="abortPassiveSamlIdpTransaction",responses((status=200,body=SamlPostFormPayload)))]
pub async fn abort(
    State(state): State<AppState>,
    Path((r, id)): Path<(String, Uuid)>,
    ClientIp(ip): ClientIp,
) -> Result<Json<SamlPostFormPayload>, ApiError> {
    rate_limit_hit(&state, format!("rl:eic-saml-abort:ip:{ip}"), 30, 60).await?;
    let mut tx = state.pool.begin().await.map_err(failure)?;
    let (t, _) = pending(&mut tx, &r, id).await?;
    if !t.is_passive {
        return Err(ApiError::bad_request("Not a passive transaction"));
    }
    consume(&mut tx, &t, None, "passive_failed").await?;
    let payload = form(&state, &mut tx, &t, None, vec![]).await?;
    tx.commit().await.map_err(failure)?;
    Ok(Json(payload))
}

async fn inspect(
    state: &AppState,
    identity: &Identity,
    ctx: &TokenCredentialContext,
    headers: &axum::http::HeaderMap,
    conn: &mut PgConnection,
    t: &Pending,
    cfg: &Sp,
) -> Result<(SamlIdpTransactionProbeResponse, String), ApiError> {
    let user = identity
        .as_user()
        .filter(|u| u.realm_id == t.realm_id)
        .ok_or_else(|| ApiError::forbidden("Employee session required"))?;
    let r = &t.realm_id;
    // Password login also issues CustomUserUi for the employee portal.
    let trusted: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM client_app
        WHERE id=$1 AND realm_id=$2 AND enabled AND is_first_party)",
    )
    .bind(ctx.client_app_id)
    .bind(r)
    .fetch_one(&mut *conn)
    .await
    .map_err(failure)?;
    if !trusted {
        return Err(ApiError::forbidden("Employee portal session required"));
    }
    let app = state
        .service
        .client_service()
        .get_client_app_by_client_id(r, &cfg.client_id)
        .await?;
    let family = state
        .browser_token_service
        .family_auth_state(ctx.family_id)
        .await?
        .ok_or_else(|| ApiError::unauthorized("Session expired"))?;
    let mfa_required = eic_access_gate::enforce_client_app_access(state, r, user.id, &app).await?
        && !family.mfa_verified;
    let account = sqlx::query(
        "SELECT a.email,a.email_verified,p.nickname
        FROM account a LEFT JOIN profile p ON p.id=a.id AND p.realm_id=a.realm_id
        WHERE a.realm_id=$1 AND a.id=$2 AND a.status IN (0,1) FOR SHARE OF a",
    )
    .bind(r)
    .bind(user.id)
    .fetch_one(&mut *conn)
    .await
    .map_err(failure)?;
    let grant: Option<(bool, bool)> = sqlx::query_as(
        "SELECT consented_email,consented_display_name
        FROM eic_saml_disclosure_grants
        WHERE realm_id=$1 AND client_app_id=$2 AND sp_entity_id=$3 AND user_id=$4 FOR UPDATE",
    )
    .bind(r)
    .bind(app.id)
    .bind(&cfg.sp_entity_id)
    .bind(user.id)
    .fetch_optional(&mut *conn)
    .await
    .map_err(failure)?;
    let mut attrs = vec![SamlDisclosureAttributeDto {
        attribute_key: "persistent_name_id".into(),
        saml_name: "NameID".into(),
        required: true,
        newly_requested: grant.is_none(),
        preview_value: None,
        will_send: true,
        omitted_reason: None,
    }];
    if cfg.request_email {
        let email: String = account.get("email");
        let send = account.get::<bool, _>("email_verified")
            && !email.is_empty()
            && !herald_core::domain::oauth::is_placeholder_email(&email)
            && !crate::ldap_login::is_ldap_placeholder_email(&email);
        attrs.push(SamlDisclosureAttributeDto {
            attribute_key: "email".into(),
            saml_name: "email".into(),
            required: false,
            newly_requested: send && !grant.is_some_and(|g| g.0),
            preview_value: send.then_some(email),
            will_send: send,
            omitted_reason: (!send).then(|| "EMAIL_NOT_VERIFIED".into()),
        });
    }
    if cfg.request_display_name {
        let nick = account
            .get::<Option<String>, _>("nickname")
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty());
        attrs.push(SamlDisclosureAttributeDto {
            attribute_key: "display_name".into(),
            saml_name: "displayName".into(),
            required: false,
            newly_requested: nick.is_some() && !grant.is_some_and(|g| g.1),
            will_send: nick.is_some(),
            preview_value: nick,
            omitted_reason: None,
        });
    }
    let hash = digest(json!([r, app.id, user.id, grant, attrs]));
    let disclosure_confirmation_required = attrs.iter().any(|v| v.newly_requested);
    let fresh = t.force_authn && family.auth_ceremony_at.is_none_or(|v| v < t.created_at);
    let reauth_required = fresh
        || !herald_api_base::application::http::auth::util::client_allows_session_auth_method(
            state,
            r,
            app.phone_policy,
            family.auth_method,
        )
        .await?;
    let mut allowed_reauth_factors = Vec::new();
    if mfa_required || reauth_required {
        if !mfa_required && user.password_hash.is_some() {
            allowed_reauth_factors.push(ReauthFactor::Password)
        }
        for v in
            eic_access_gate::strong_factors(state, r, user.id, Some((headers, ctx.client_app_id)))
                .await?
        {
            allowed_reauth_factors.push(if v == "totp" {
                ReauthFactor::Totp
            } else {
                ReauthFactor::Passkey
            });
        }
    }
    let pending_agreements =
        crate::consent_gate::evaluate_login_consent_gate(state, user, r, None, None, None)
            .await
            .unwrap_or_default();
    Ok((
        SamlIdpTransactionProbeResponse {
            tx_id: t.id,
            realm_id: r.clone(),
            client_app_id: app.id,
            client_id: cfg.client_id.clone(),
            client_app_name: app.name,
            client_app_icon_url: app.icon_url,
            sp_entity_id: cfg.sp_entity_id.clone(),
            is_passive: t.is_passive,
            force_authn: t.force_authn,
            status: "ready_to_decide".into(),
            passive_error_form: None,
            legal_consent_required: !pending_agreements.is_empty(),
            pending_agreements,
            reauth_required,
            force_fresh_login_required: fresh && allowed_reauth_factors.is_empty(),
            mfa_required,
            mfa_enrollment_required: mfa_required && allowed_reauth_factors.is_empty(),
            allowed_reauth_factors,
            disclosure_confirmation_required,
            disclosure_attributes: attrs,
        },
        hash,
    ))
}
fn interaction(p: &SamlIdpTransactionProbeResponse) -> bool {
    p.mfa_required
        || p.reauth_required
        || p.legal_consent_required
        || p.disclosure_confirmation_required
}
#[utoipa::path(get,path="/api/auth/{realmId}/saml-idp/transactions/{txId}",operation_id="probeSamlIdpTransaction",responses((status=200,body=SamlIdpTransactionProbeResponse)),security(("bearer_auth"=[])))]
pub async fn probe(
    State(state): State<AppState>,
    Path((r, id)): Path<(String, Uuid)>,
    Extension(identity): Extension<Identity>,
    Extension(ctx): Extension<TokenCredentialContext>,
    headers: axum::http::HeaderMap,
) -> Result<Json<SamlIdpTransactionProbeResponse>, ApiError> {
    let mut tx = state.pool.begin().await.map_err(failure)?;
    let (t, cfg) = pending(&mut tx, &r, id).await?;
    let (mut p, hash) = inspect(&state, &identity, &ctx, &headers, &mut tx, &t, &cfg).await?;
    if t.probe_digest.as_ref().is_some_and(|v| v != &hash) {
        consume(&mut tx, &t, None, "expired").await?;
        tx.commit().await.map_err(failure)?;
        return Err(stale());
    }
    if t.is_passive && interaction(&p) {
        consume(&mut tx, &t, None, "passive_failed").await?;
        p.status = "passive_error".into();
        p.passive_error_form = Some(form(&state, &mut tx, &t, None, vec![]).await?);
    } else {
        sqlx::query("UPDATE eic_saml_authn_transactions SET probe_digest=$2 WHERE id=$1 AND probe_digest IS NULL")
            .bind(id)
            .bind(hash)
            .execute(&mut *tx)
            .await
            .map_err(failure)?;
    }
    tx.commit().await.map_err(failure)?;
    Ok(Json(p))
}
#[utoipa::path(post,path="/api/auth/{realmId}/saml-idp/transactions/{txId}/decision",operation_id="decideSamlIdpTransaction",request_body=SamlIdpTransactionDecisionRequest,responses((status=200,body=SamlIdpTransactionDecisionResponse)),security(("bearer_auth"=[])))]
pub async fn decide(
    State(state): State<AppState>,
    Path((r, id)): Path<(String, Uuid)>,
    Extension(identity): Extension<Identity>,
    Extension(ctx): Extension<TokenCredentialContext>,
    headers: axum::http::HeaderMap,
    Json(q): Json<SamlIdpTransactionDecisionRequest>,
) -> Result<Json<SamlIdpTransactionDecisionResponse>, ApiError> {
    let uid = identity
        .as_user()
        .filter(|u| u.realm_id == r)
        .ok_or_else(|| ApiError::forbidden("Employee session required"))?
        .id;
    let mut tx = state.pool.begin().await.map_err(failure)?;
    let (t, cfg) = pending(&mut tx, &r, id).await?;
    let (p, hash) = inspect(&state, &identity, &ctx, &headers, &mut tx, &t, &cfg).await?;
    if t.probe_digest.as_ref() != Some(&hash) {
        consume(&mut tx, &t, None, "expired").await?;
        tx.commit().await.map_err(failure)?;
        return Err(stale());
    }
    if t.is_passive && interaction(&p) {
        consume(&mut tx, &t, None, "passive_failed").await?;
        let payload = form(&state, &mut tx, &t, None, vec![]).await?;
        tx.commit().await.map_err(failure)?;
        return Ok(Json(SamlIdpTransactionDecisionResponse {
            status: "passive_error".into(),
            form_post: Some(payload),
        }));
    }
    let form_post = if q.approved {
        if p.legal_consent_required {
            return Err(ApiError::forbidden("Legal consent required"));
        }
        if p.mfa_enrollment_required {
            return Err(eic_access_gate::denied("EIC_MFA_ENROLLMENT_REQUIRED"));
        }
        if p.force_fresh_login_required {
            return Err(eic_access_gate::denied("EIC_SAML_FRESH_LOGIN_REQUIRED"));
        }
        if p.reauth_required || p.mfa_required {
            let token = q.reauth_token.as_deref().ok_or_else(|| {
                eic_access_gate::denied(if p.mfa_required {
                    "EIC_MFA_STEP_UP_REQUIRED"
                } else {
                    "EIC_SAML_FRESH_LOGIN_REQUIRED"
                })
            })?;
            let meta = crate::reauth::consume_reauth(
                &state,
                &identity,
                &ctx,
                token,
                TargetOperation::SsoReauth,
            )
            .await?;
            if t.force_authn && meta.verified_at < t.created_at {
                return Err(eic_access_gate::denied("EIC_SAML_FRESH_LOGIN_REQUIRED"));
            }
            eic_access_gate::apply_step_up(&state, ctx.family_id, &meta, p.mfa_required).await?;
        }
        consume(&mut tx, &t, Some(uid), "approved").await?;
        let mut random = [0; 32];
        getrandom::fill(&mut random).map_err(failure)?;
        let name: String = sqlx::query_scalar("INSERT INTO eic_saml_subjects(realm_id,client_app_id,user_id,sp_entity_id,persistent_name_id)
            VALUES($1,$2,$3,$4,$5) ON CONFLICT(client_app_id,sp_entity_id,user_id) DO UPDATE
            SET user_id=EXCLUDED.user_id
            RETURNING persistent_name_id")
            .bind(&r)
            .bind(t.client_app_id)
            .bind(uid)
            .bind(&t.sp_entity_id)
            .bind(format!("hpid_{}", URL_SAFE_NO_PAD.encode(random)))
            .fetch_one(&mut *tx)
            .await
            .map_err(failure)?;
        let sends = |key: &str| {
            p.disclosure_attributes
                .iter()
                .any(|v| v.will_send && v.attribute_key == key)
        };
        sqlx::query(
            "INSERT INTO eic_saml_disclosure_grants(realm_id,client_app_id,user_id,sp_entity_id,
            consented_email,consented_display_name)
            VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT(client_app_id,sp_entity_id,user_id) DO UPDATE
            SET consented_email=eic_saml_disclosure_grants.consented_email OR $5,
            consented_display_name=eic_saml_disclosure_grants.consented_display_name OR $6,
            updated_at=now()",
        )
        .bind(&r)
        .bind(t.client_app_id)
        .bind(uid)
        .bind(&t.sp_entity_id)
        .bind(sends("email"))
        .bind(sends("display_name"))
        .execute(&mut *tx)
        .await
        .map_err(failure)?;
        let attrs = p
            .disclosure_attributes
            .iter()
            .filter(|v| v.will_send)
            .filter_map(|v| {
                v.preview_value
                    .as_ref()
                    .map(|value| samael::ResponseAttribute::new(&v.saml_name, value))
            })
            .collect();
        Some(form(&state, &mut tx, &t, Some(&name), attrs).await?)
    } else {
        consume(&mut tx, &t, Some(uid), "denied").await?;
        None
    };
    let audit_action = if q.approved {
        json!(AuditAction::EicSamlAssertionIssue)
    } else {
        json!(AuditAction::EicSamlSsoDenied)
    };
    sqlx::query("INSERT INTO audit_events(realm_id,category,action,actor_id,actor_type,target_type,target_id,
        result,details)
        VALUES($1,'auth',$2,$3,'user','client_app',$4,$5,$6)").bind(&r).bind(audit_action.as_str()).bind(uid.to_string()).bind(t.client_app_id.to_string()).bind(if q.approved{"success"}else{"failure"}).bind(json!({"sp_entity_id":t.sp_entity_id,"disclosed_attributes":p.disclosure_attributes.iter().filter(|v|q.approved&&v.will_send).map(|v|&v.attribute_key).collect::<Vec<_>>()})).execute(&mut *tx).await.map_err(failure)?;
    tx.commit().await.map_err(failure)?;
    Ok(Json(SamlIdpTransactionDecisionResponse {
        status: if q.approved { "issued" } else { "denied" }.into(),
        form_post,
    }))
}
