use crate::util::rate_limit_hit;
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    routing::{get, post},
};
use herald_api_base::application::http::auth::util::is_email_configured;
use herald_api_base::application::http::server::api_entities::{ApiError, ApiResult};
use herald_api_base::application::http::state::AppState;
use herald_core::domain::audit::{
    ActorType, AuditAction, AuditCategory, AuditEventRepository, AuditResult, AuditTargetType,
    NewAuditEvent,
};
use herald_core::domain::common::code_digest::hash_verification_code;
use herald_core::domain::enterprise_identity::{EnterpriseProtocol, error_codes, normalize_email};
use herald_core::domain::security_constants::{
    LOGIN_IDENTIFIER_RATE_LIMIT, OTP_SEND_EMAIL_RATE_LIMIT, OTP_VERIFY_EMAIL_RATE_LIMIT,
};

use herald_core::domain::user::entities::User;
use herald_core::domain::user::ports::UserRepository;
use herald_core::third::email::EmailService;
use rand::RngExt as _;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

const PENDING_TTL_SECS: u64 = 600;
const OTP_TTL_SECS: u64 = 600;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnterprisePendingChallenge {
    pub realm_id: String,
    pub client_app_id: Uuid,
    pub org_id: Uuid,
    pub org_display_name: Option<String>,
    pub protocol: EnterpriseProtocol,
    pub external_subject: String,
    pub connection_id: Uuid,
    pub connection_version: i32,
    pub scim_user_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub second_factors: Vec<String>,
    pub asserted_email: Option<String>,
    pub display_name: Option<String>,
    pub status: String,
    pub target_email: Option<String>,
    pub target_user_id: Option<Uuid>,
    /// The entry client app's client_id — same application as `client_app_id`
    /// (an org belongs to exactly one client app), so it always exists.
    pub oauth_client_id: String,
    pub redirect_uri: Option<String>,
    pub state: Option<String>,
}

#[derive(Debug)]
pub enum EnterpriseResolveOutcome {
    Authenticated { user_id: Uuid },
    PendingChallenge { token: String, status: String },
    Denied { code: &'static str },
}

#[derive(Debug, Deserialize)]
pub struct OrgStatusQuery {
    pub client_id: String,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct OrgLoginStatusResponse {
    pub available: bool,
    pub protocol: Option<EnterpriseProtocol>,
    pub org_display_name: Option<String>,
    pub reason_code: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PendingStatusResponse {
    pub status: String,
    pub org_display_name: Option<String>,
    pub masked_email: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub second_factors: Vec<String>,
    pub email_required: bool,
    pub protocol: EnterpriseProtocol,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SubmitEmailRequest {
    pub email: String,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SubmitEmailResponse {
    pub next_step: String,
    pub masked_email: String,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct VerifyEmailOtpRequest {
    pub code: String,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct VerifyExistingAccountRequest {
    pub method: String,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub code: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PendingCompleteResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub challenge_token: Option<String>,
    pub next_step: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub access_token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub redirect_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub masked_email: Option<String>,
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/{realmId}/{orgId}/status", get(org_login_status))
        .route("/pending/{challengeToken}", get(get_pending_status))
        .route(
            "/pending/{challengeToken}/submit-email",
            post(submit_pending_email),
        )
        .route(
            "/pending/{challengeToken}/verify-email-otp",
            post(verify_pending_email_otp),
        )
        .route(
            "/pending/{challengeToken}/verify-existing-account",
            post(verify_existing_account),
        )
}

pub fn pending_cache_key(token: &str) -> String {
    format!("ent:pending:{token}")
}

fn otp_cache_key(token: &str) -> String {
    format!("ent:pending:otp:{token}")
}

fn mask_email(email: &str) -> String {
    let Some((local, domain)) = email.split_once('@') else {
        return "***".to_string();
    };
    let head: String = local.chars().take(1).collect();
    format!("{head}***@{domain}")
}

fn generate_token() -> String {
    format!("{}{}", Uuid::now_v7().simple(), Uuid::now_v7().simple())
}

fn generate_6_digit_otp() -> String {
    let n: u32 = rand::rng().random_range(100_000..1_000_000);
    n.to_string()
}

pub async fn emit_login_audit(
    state: &AppState,
    realm_id: &str,
    org_id: Uuid,
    protocol: EnterpriseProtocol,
    user_id: Option<Uuid>,
    success: bool,
    reason_code: Option<&str>,
) {
    let mut details = serde_json::json!({
        "org_id": org_id,
        "protocol": protocol.as_str(),
    });
    if let Some(code) = reason_code
        && let Some(obj) = details.as_object_mut()
    {
        obj.insert("reason_code".to_string(), serde_json::json!(code));
    }
    let event = NewAuditEvent {
        realm_id: realm_id.to_string(),
        category: AuditCategory::Auth,
        action: if success {
            AuditAction::EnterpriseIdentityLogin
        } else {
            AuditAction::EnterpriseIdentityLoginDenied
        },
        actor_id: user_id
            .map(|u| u.to_string())
            .unwrap_or_else(|| "anonymous".to_string()),
        actor_type: Some(ActorType::User),
        actor_name: None,
        target_type: AuditTargetType::Organization,
        target_id: org_id.to_string(),
        target_name: None,
        result: if success {
            AuditResult::Success
        } else {
            AuditResult::Failure
        },
        details: Some(details),
        ip_address: None,
        user_agent: None,
        trace_id: None,
    };
    let _ = state.audit_event_repository.create(event).await;
}

pub async fn resolve_enterprise_identity(
    state: &AppState,
    realm_id: &str,
    client_app_id: Uuid,
    org_id: Uuid,
    org_display_name: Option<String>,
    protocol: EnterpriseProtocol,
    external_subject: &str,
    asserted_email: Option<String>,
    display_name: Option<String>,
    oauth_client_id: String,
    redirect_uri: Option<String>,
    oauth_state: Option<String>,
) -> Result<EnterpriseResolveOutcome, ApiError> {
    if !state.enterprise_identity_enabled {
        return Ok(EnterpriseResolveOutcome::Denied {
            code: error_codes::ENTERPRISE_IDENTITY_DISABLED,
        });
    }

    let connection = state
        .enterprise_identity_repo
        .get_enabled_login_connection(realm_id, org_id)
        .await
        .map_err(|_| ApiError::internal("Connection lookup failed"))?
        .filter(|c| c.protocol == protocol && c.client_app_id == client_app_id)
        .ok_or_else(|| ApiError::forbidden(error_codes::NO_LOGIN_METHOD_AVAILABLE))?;
    // Check existing link first so we also catch user_id-keyed denials.
    let existing_link = state
        .enterprise_identity_repo
        .find_link_by_subject(org_id, protocol, external_subject)
        .await
        .map_err(|e| ApiError::internal(format!("identity link lookup failed: {e}")))?;

    let linked_user_id = existing_link.as_ref().map(|l| l.user_id);

    let denied = state
        .enterprise_identity_repo
        .is_denied(org_id, Some(external_subject), linked_user_id)
        .await
        .map_err(|e| ApiError::internal(format!("denial lookup failed: {e}")))?;
    if denied {
        emit_login_audit(
            state,
            realm_id,
            org_id,
            protocol,
            linked_user_id,
            false,
            Some(error_codes::ENTERPRISE_ORG_ACCESS_DENIED),
        )
        .await;
        return Ok(EnterpriseResolveOutcome::Denied {
            code: error_codes::ENTERPRISE_ORG_ACCESS_DENIED,
        });
    }

    let scim_ever_enabled = state
        .enterprise_identity_repo
        .is_scim_ever_enabled(org_id)
        .await
        .map_err(|e| ApiError::internal(format!("scim status check failed: {e}")))?;

    let linked = if scim_ever_enabled {
        let scim_user = state
            .enterprise_identity_repo
            .find_scim_user_for_login(org_id, external_subject)
            .await
            .map_err(|e| ApiError::internal(format!("scim user lookup failed: {e}")))?;

        let Some(su) = scim_user else {
            emit_login_audit(
                state,
                realm_id,
                org_id,
                protocol,
                None,
                false,
                Some(error_codes::SCIM_USER_NOT_PROVISIONED),
            )
            .await;
            return Ok(EnterpriseResolveOutcome::Denied {
                code: error_codes::SCIM_USER_NOT_PROVISIONED,
            });
        };

        if !su.active {
            emit_login_audit(
                state,
                realm_id,
                org_id,
                protocol,
                su.linked_user_id,
                false,
                Some(error_codes::ENTERPRISE_ORG_ACCESS_DENIED),
            )
            .await;
            return Ok(EnterpriseResolveOutcome::Denied {
                code: error_codes::ENTERPRISE_ORG_ACCESS_DENIED,
            });
        }

        if su.pending_link_conflict {
            let existing_account: Option<(Uuid, String)> = if let Some(ref em) = su.directory_email
            {
                sqlx::query_as(
                    "SELECT id, email FROM account WHERE realm_id = $1 AND LOWER(email) = LOWER($2) LIMIT 1",
                )
                .bind(realm_id)
                .bind(em)
                .fetch_optional(&state.pool)
                .await
                .map_err(|e| ApiError::internal(format!("account lookup failed: {e}")))?
            } else {
                None
            };
            let token = generate_token();
            let challenge = EnterprisePendingChallenge {
                realm_id: realm_id.to_string(),
                client_app_id,
                org_id,
                org_display_name,
                protocol,
                connection_id: connection.id,
                connection_version: connection.version,
                scim_user_id: Some(su.id),
                external_subject: external_subject.to_string(),
                second_factors: vec![],
                asserted_email: su.directory_email.clone(),
                display_name: su.display_name.clone(),
                status: "needs_existing_account_verification".to_string(),
                target_email: existing_account.as_ref().map(|(_, e)| normalize_email(e)),
                target_user_id: existing_account.map(|(id, _)| id),
                oauth_client_id,
                redirect_uri,
                state: oauth_state,
            };
            save_pending(state, &token, &challenge).await?;
            return Ok(EnterpriseResolveOutcome::PendingChallenge {
                token,
                status: challenge.status,
            });
        }

        let Some(uid) = su.linked_user_id else {
            return Ok(EnterpriseResolveOutcome::Denied {
                code: error_codes::SCIM_USER_NOT_PROVISIONED,
            });
        };

        Some((uid, Some(su)))
    } else {
        linked_user_id.map(|uid| (uid, None))
    };

    if let Some((uid, directory)) = linked {
        let (user, second_factors) = login_gates(state, realm_id, client_app_id, uid).await?;
        if !second_factors.is_empty() {
            let challenge = EnterprisePendingChallenge {
                realm_id: realm_id.to_string(),
                client_app_id,
                org_id,
                org_display_name,
                protocol,
                connection_id: connection.id,
                connection_version: connection.version,
                scim_user_id: directory.as_ref().map(|su| su.id),
                external_subject: external_subject.to_string(),
                asserted_email,
                display_name,
                status: "needs_linked_mfa".into(),
                second_factors,
                target_email: Some(normalize_email(&user.email)),
                target_user_id: Some(uid),
                oauth_client_id,
                redirect_uri,
                state: oauth_state,
            };
            let token = start_mfa(state, &challenge, uid).await?;
            return Ok(EnterpriseResolveOutcome::PendingChallenge {
                token,
                status: challenge.status,
            });
        }
        if let Some(su) = directory {
            state
                .enterprise_identity_repo
                .create_identity_link(
                    realm_id,
                    client_app_id,
                    org_id,
                    protocol,
                    external_subject,
                    uid,
                    su.directory_email.as_deref(),
                    su.display_name.as_deref(),
                )
                .await
                .map_err(|_| ApiError::conflict("Identity link failed"))?;
        }
        emit_login_audit(state, realm_id, org_id, protocol, Some(uid), true, None).await;
        return Ok(EnterpriseResolveOutcome::Authenticated { user_id: uid });
    }

    let norm_email = asserted_email
        .as_deref()
        .map(normalize_email)
        .filter(|e| !e.is_empty());

    let (status, target_user_id) = if let Some(ref email) = norm_email {
        let existing: Option<(Uuid,)> = sqlx::query_as(
            "SELECT id FROM account WHERE realm_id = $1 AND LOWER(email) = LOWER($2) LIMIT 1",
        )
        .bind(realm_id)
        .bind(email)
        .fetch_optional(&state.pool)
        .await
        .map_err(|e| ApiError::internal(format!("account lookup failed: {e}")))?;
        if let Some((uid,)) = existing {
            ("needs_existing_account_verification".to_string(), Some(uid))
        } else {
            ("needs_email_otp".to_string(), None)
        }
    } else {
        ("needs_email".to_string(), None)
    };

    let token = generate_token();
    let challenge = EnterprisePendingChallenge {
        realm_id: realm_id.to_string(),
        client_app_id,
        org_id,
        org_display_name,
        protocol,
        connection_id: connection.id,
        connection_version: connection.version,
        scim_user_id: None,
        external_subject: external_subject.to_string(),
        second_factors: vec![],
        asserted_email: norm_email.clone(),
        display_name,
        status: status.clone(),
        target_email: norm_email.clone(),
        target_user_id,
        oauth_client_id,
        redirect_uri,
        state: oauth_state,
    };

    if status == "needs_email_otp"
        && let Some(ref email) = norm_email
    {
        let _ = send_pending_otp(state, realm_id, &token, email).await;
    }

    save_pending(state, &token, &challenge).await?;
    Ok(EnterpriseResolveOutcome::PendingChallenge { token, status })
}

async fn save_pending(
    state: &AppState,
    token: &str,
    challenge: &EnterprisePendingChallenge,
) -> Result<(), ApiError> {
    let json = serde_json::to_string(challenge)
        .map_err(|e| ApiError::internal(format!("serialize pending challenge failed: {e}")))?;
    state
        .cache
        .set_ex(
            &pending_cache_key(token),
            json.into_bytes(),
            PENDING_TTL_SECS,
        )
        .await
        .map_err(|e| ApiError::internal(format!("save pending challenge failed: {e}")))?;
    Ok(())
}

async fn load_pending(
    state: &AppState,
    token: &str,
) -> Result<EnterprisePendingChallenge, ApiError> {
    let raw = state
        .cache
        .get(&pending_cache_key(token))
        .await
        .map_err(|e| ApiError::internal(format!("load pending challenge failed: {e}")))?
        .ok_or_else(|| ApiError::not_found("Pending challenge expired or not found"))?;
    let ch: EnterprisePendingChallenge = serde_json::from_str(&raw)
        .map_err(|_| ApiError::bad_request("Invalid pending challenge"))?;
    let repo = &state.enterprise_identity_repo;
    let denied = || ApiError::forbidden(error_codes::ENTERPRISE_ORG_ACCESS_DENIED);
    let conn = repo
        .get_enabled_login_connection(&ch.realm_id, ch.org_id)
        .await
        .map_err(|_| denied())?
        .ok_or_else(denied)?;
    if conn.id != ch.connection_id
        || conn.version != ch.connection_version
        || repo
            .is_denied(ch.org_id, Some(&ch.external_subject), ch.target_user_id)
            .await
            .map_err(|_| denied())?
    {
        return Err(denied());
    }
    if repo
        .is_scim_ever_enabled(ch.org_id)
        .await
        .map_err(|_| denied())?
    {
        let su = repo
            .find_scim_user_for_login(ch.org_id, &ch.external_subject)
            .await
            .map_err(|_| denied())?
            .ok_or_else(denied)?;
        if Some(su.id) != ch.scim_user_id
            || !su.active
            || if ch.status == "needs_linked_mfa" {
                su.pending_link_conflict || su.linked_user_id != ch.target_user_id
            } else {
                !su.pending_link_conflict || su.directory_email != ch.target_email
            }
        {
            return Err(denied());
        }
    } else if ch.scim_user_id.is_some() {
        return Err(denied());
    }
    if ch.status == "needs_linked_mfa" && ch.scim_user_id.is_none() {
        let link = repo
            .find_link_by_subject(ch.org_id, ch.protocol, &ch.external_subject)
            .await
            .map_err(|_| denied())?
            .ok_or_else(denied)?;
        if Some(link.user_id) != ch.target_user_id {
            return Err(denied());
        }
    }
    Ok(ch)
}

async fn send_pending_otp(
    state: &AppState,
    realm_id: &str,
    challenge_token: &str,
    email: &str,
) -> Result<(), ApiError> {
    let code = generate_6_digit_otp();
    rate_limit_hit(
        state,
        format!("rl:enterprise:send:{realm_id}:{email}"),
        OTP_SEND_EMAIL_RATE_LIMIT.0,
        OTP_SEND_EMAIL_RATE_LIMIT.1,
    )
    .await?;
    let digest = hash_verification_code(&format!("{email}\0{code}"));
    state
        .cache
        .set_ex(
            &otp_cache_key(challenge_token),
            digest.into_bytes(),
            OTP_TTL_SECS,
        )
        .await
        .map_err(|e| ApiError::internal(format!("save OTP digest failed: {e}")))?;

    if !is_email_configured(state, realm_id).await? {
        return Err(ApiError::internal(error_codes::EMAIL_DELIVERY_FAILED));
    }
    EmailService::send_login_otp_email(&state.pool, realm_id, email, &code, None)
        .await
        .map_err(|e| {
            tracing::warn!(error = %e, "enterprise pending OTP email delivery failed");
            ApiError::internal(error_codes::EMAIL_DELIVERY_FAILED)
        })?;
    Ok(())
}

async fn consume_pending_otp(
    state: &AppState,
    challenge_token: &str,
    email: &str,
    submitted_code: &str,
) -> Result<bool, ApiError> {
    rate_limit_hit(
        state,
        format!("rl:enterprise:verify:{challenge_token}"),
        OTP_VERIFY_EMAIL_RATE_LIMIT.0,
        OTP_VERIFY_EMAIL_RATE_LIMIT.1,
    )
    .await?;
    let Some(stored) = state
        .cache
        .get(&otp_cache_key(challenge_token))
        .await
        .map_err(|e| ApiError::internal(format!("read OTP digest failed: {e}")))?
    else {
        return Ok(false);
    };
    let candidate = hash_verification_code(&format!("{email}\0{}", submitted_code.trim()));
    if stored != candidate {
        return Ok(false);
    }
    let consumed = state
        .cache
        .get_del(&otp_cache_key(challenge_token))
        .await
        .map_err(|_| ApiError::internal("OTP consumption failed"))?;
    Ok(consumed.as_deref() == Some(candidate.as_bytes()))
}

async fn login_gates(
    state: &AppState,
    realm: &str,
    app: Uuid,
    id: Uuid,
) -> Result<(User, Vec<String>), ApiError> {
    use herald_core::domain::user_totp::UserTotpRepository;
    use herald_core::infrastructure::user_totp::PostgresUserTotpRepository;
    let user = state.user_repository.get_user_by_id(id).await?;
    if user.realm_id != realm || !user.is_active() {
        return Err(ApiError::forbidden(
            error_codes::ENTERPRISE_ORG_ACCESS_DENIED,
        ));
    }
    let totp = PostgresUserTotpRepository::new(state.db.clone())
        .get_config_by_user_id(id)
        .await?;
    let mut factors = Vec::new();
    if totp.is_some_and(|t| t.enabled) {
        factors.push("totp".into());
    }
    if crate::passkey_rp::login_second_factor_has_passkey(
        state,
        realm,
        id,
        &axum::http::HeaderMap::new(),
        Some(app),
    )
    .await?
    {
        factors.push("passkey".into());
    }
    Ok((user, factors))
}

pub(crate) async fn oauth_redirect(
    state: &AppState,
    realm: &str,
    client: &str,
    uri: &str,
    nonce: &str,
    user: Uuid,
    protocol: EnterpriseProtocol,
    strong: bool,
) -> Result<String, ApiError> {
    use crate::oauth_oidc;
    use herald_core::domain::{
        authentication::AuthMethod, security_constants::DEFAULT_OAUTH_CODE_TTL_SECONDS,
    };
    if !herald_core::domain::client::is_cimd_client_id(client) {
        let app = crate::mailflow::require_enabled_client(state, realm, client).await?;
        crate::eic_access_gate::enforce_issuance(state, realm, user, &app, strong).await?;
    }
    oauth_oidc::ensure_mcp_client_still_enabled(state, realm, client).await?;
    let data =
        oauth_oidc::load_and_match_state(&state.cache, client, uri, nonce, realm, true).await?;
    let pkce = data
        .get("code_challenge")
        .and_then(|v| v.as_str())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| ApiError::bad_request("Missing PKCE challenge"))?;
    let method = if protocol == EnterpriseProtocol::Ldap {
        AuthMethod::Ldap
    } else {
        AuthMethod::Oauth
    };
    let code = format!("ac_{}", Uuid::now_v7());
    let record = oauth_oidc::build_oauth_code_record_from_state(
        pkce,
        client,
        uri,
        &user.to_string(),
        realm,
        &data,
        Some(method.as_str()),
    );
    state
        .cache
        .set_ex(
            &format!("oauth:code:{code}"),
            if strong {
                crate::eic_access_gate::strong_code(&record, true, None)?
            } else {
                record
            }
            .into_bytes(),
            DEFAULT_OAUTH_CODE_TTL_SECONDS,
        )
        .await
        .map_err(|_| ApiError::internal("Authorization code storage failed"))?;
    crate::consent_gate::record_enterprise_login_consent(state, realm, user).await;
    Ok(oauth_oidc::append_code_and_state(
        uri,
        &code,
        nonce,
        oauth_oidc::state_iss(&data),
    ))
}

pub async fn issue_enterprise_browser_token(
    state: &AppState,
    realm_id: &str,
    user_id: Uuid,
    client_id: Option<&str>,
    protocol: EnterpriseProtocol,
    strong: bool,
) -> Result<herald_core::domain::authentication::BrowserTokenSet, ApiError> {
    let user = state
        .user_repository
        .get_user_by_id(user_id)
        .await
        .map_err(|e| ApiError::internal(format!("load user failed: {e}")))?;

    let client_app = if let Some(cid) = client_id.map(str::trim).filter(|s| !s.is_empty()) {
        crate::mailflow::require_enabled_client(state, realm_id, cid).await?
    } else {
        return Err(ApiError::bad_request(
            "client_id is required to issue session token",
        ));
    };

    // Removal takes FOR UPDATE before committing the revocation intent. Read access
    // in a fresh statement after acquiring the lock and hold it through minting.
    let db_error = |_| ApiError::internal("Cannot lock enterprise application");
    let mut tx = state.pool.begin().await.map_err(db_error)?;
    sqlx::query("SELECT id FROM client_app WHERE id=$1 AND realm_id=$2 FOR SHARE")
        .bind(client_app.id)
        .bind(realm_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(db_error)?;
    let row = herald_core::infrastructure::identity_center::access_rows(
        &mut *tx,
        realm_id,
        user_id,
        Some(client_app.id),
    )
    .await
    .map_err(db_error)?
    .pop()
    .ok_or_else(|| crate::eic_access_gate::denied("EIC_USER_DISABLED"))?;
    if let Some(code) = row.eligibility().error_code() {
        return Err(crate::eic_access_gate::denied(code));
    }
    if row.require_mfa && !strong {
        // Denial is final. Release the connection before classifying enrollment.
        tx.rollback().await.map_err(db_error)?;
        return Err(crate::eic_access_gate::mfa_denial(state, realm_id, user_id, None).await);
    }
    let auth_method = match protocol {
        EnterpriseProtocol::Ldap => herald_core::domain::authentication::AuthMethod::Ldap,
        _ => herald_core::domain::authentication::AuthMethod::Oauth,
    };

    let tokens = state
        .browser_token_service
        .create_oauth_token_family(
            &user,
            &client_app,
            None,
            None,
            false,
            false,
            auth_method,
            Some(chrono::Utc::now()),
        )
        .await
        .map_err(|e| ApiError::internal(format!("create browser token failed: {e}")))?;
    tx.commit().await.map_err(db_error)?;
    if strong {
        crate::eic_access_gate::mark_issued_family(state, &tokens.access_token).await?;
    }
    crate::consent_gate::record_enterprise_login_consent(state, realm_id, user_id).await;
    Ok(tokens)
}

async fn consume_pending(
    state: &AppState,
    token: &str,
    challenge: &EnterprisePendingChallenge,
) -> Result<(), ApiError> {
    let consumed = state
        .cache
        .get_del(&pending_cache_key(token))
        .await
        .map_err(|_| ApiError::internal("Challenge consumption failed"))?;
    let expected =
        serde_json::to_vec(challenge).map_err(|_| ApiError::internal("Invalid challenge"))?;
    if consumed.as_deref() != Some(expected.as_slice()) {
        return Err(ApiError::conflict("Challenge expired or changed"));
    }
    Ok(())
}

async fn complete_link<'a>(
    state: &AppState,
    token: &str,
    challenge: &'a EnterprisePendingChallenge,
    user: &User,
) -> Result<&'a str, ApiError> {
    let user_id = user.id;
    if challenge.target_email.as_deref() != Some(normalize_email(&user.email).as_str()) {
        return Err(ApiError::forbidden(
            error_codes::ENTERPRISE_ORG_ACCESS_DENIED,
        ));
    }

    let client_id = challenge.oauth_client_id.as_str();
    let app =
        crate::mailflow::require_enabled_client(state, &challenge.realm_id, client_id).await?;
    if app.id != challenge.client_app_id
        || challenge
            .redirect_uri
            .as_ref()
            .is_some_and(|uri| !app.redirect_uris.contains(uri))
    {
        return Err(ApiError::bad_request(
            "Invalid enterprise login client or redirect",
        ));
    }
    if let Some(nonce) = challenge.state.as_deref() {
        crate::oauth_oidc::load_and_match_state(
            &state.cache,
            client_id,
            challenge.redirect_uri.as_deref().unwrap_or_default(),
            nonce,
            &challenge.realm_id,
            false,
        )
        .await?;
    }
    consume_pending(state, token, challenge).await?;
    if challenge.status != "needs_linked_mfa" || challenge.scim_user_id.is_some() {
        state
            .enterprise_identity_repo
            .create_identity_link(
                &challenge.realm_id,
                challenge.client_app_id,
                challenge.org_id,
                challenge.protocol,
                &challenge.external_subject,
                user_id,
                challenge.target_email.as_deref(),
                challenge.display_name.as_deref(),
            )
            .await
            .map_err(|e| ApiError::conflict(format!("{}: {e}", e.error_code())))?;
    }
    Ok(client_id)
}

async fn start_mfa(
    state: &AppState,
    ch: &EnterprisePendingChallenge,
    user_id: Uuid,
) -> Result<String, ApiError> {
    let token = generate_token();
    let session = crate::temp_session::TempSessionData {
        user_id: user_id.to_string(),
        realm_id: ch.realm_id.clone(),
        client_id: ch.oauth_client_id.clone(),
        client_app_id: ch.client_app_id,
        client_ip: String::new(),
        flow: "enterprise".into(),
        oauth_client_id: None,
        redirect_uri: None,
        state: None,
        pending_ldap_link: None,
        auth_method: None,
    };
    let payload = serde_json::to_vec(&session)
        .map_err(|e| ApiError::internal(format!("serialize temp session failed: {e}")))?;
    // The two cache keys are independent; either failing aborts the start.
    tokio::try_join!(save_pending(state, &token, ch), async {
        state
            .cache
            .set_ex(&crate::temp_session::temp_session_key(&token), payload, 300)
            .await
            .map_err(|_| ApiError::internal("Cannot start enterprise second factor"))
    },)?;
    Ok(token)
}

pub(crate) enum EnterpriseCompletion {
    Redirect(String),
    Tokens(herald_core::domain::authentication::BrowserTokenSet),
    DeferredConsent {
        tokens: herald_core::domain::authentication::BrowserTokenSet,
        redirect_url: String,
    },
}

async fn complete_enterprise_session(
    state: &AppState,
    realm: &str,
    client: &str,
    user_id: Uuid,
    redirect_uri: Option<&String>,
    oauth_state: Option<&String>,
    protocol: EnterpriseProtocol,
    strong: bool,
) -> Result<EnterpriseCompletion, ApiError> {
    if let (Some(uri), Some(nonce)) = (redirect_uri, oauth_state) {
        if let Some(consent_url) = crate::oauth_oidc::oauth_consent_redirect_if_needed(
            state, realm, user_id, client, client, uri, nonce,
        )
        .await?
        {
            let tokens = issue_enterprise_browser_token(
                state,
                realm,
                user_id,
                Some(client),
                protocol,
                strong,
            )
            .await?;
            return Ok(EnterpriseCompletion::DeferredConsent {
                tokens,
                redirect_url: consent_url,
            });
        }
        let url =
            oauth_redirect(state, realm, client, uri, nonce, user_id, protocol, strong).await?;
        Ok(EnterpriseCompletion::Redirect(url))
    } else {
        Ok(EnterpriseCompletion::Tokens(
            issue_enterprise_browser_token(state, realm, user_id, Some(client), protocol, strong)
                .await?,
        ))
    }
}

/// Unlike `login_gates`: probes only the claimed factor — probing the other
/// listed factor is redundant I/O on the login completion path.
async fn finish_gates(
    state: &AppState,
    realm: &str,
    app: Uuid,
    id: Uuid,
    factor: &str,
) -> Result<User, ApiError> {
    let user = state.user_repository.get_user_by_id(id).await?;
    if user.realm_id != realm || !user.is_active() {
        return Err(ApiError::forbidden(
            error_codes::ENTERPRISE_ORG_ACCESS_DENIED,
        ));
    }
    let enabled = if factor == "passkey" {
        crate::passkey_rp::login_second_factor_has_passkey(
            state,
            realm,
            id,
            &axum::http::HeaderMap::new(),
            Some(app),
        )
        .await?
    } else {
        use herald_core::domain::user_totp::UserTotpRepository;
        use herald_core::infrastructure::user_totp::PostgresUserTotpRepository;
        PostgresUserTotpRepository::new(state.db.clone())
            .get_config_by_user_id(id)
            .await?
            .is_some_and(|t| t.enabled)
    };
    if !enabled {
        return Err(ApiError::forbidden(
            error_codes::ENTERPRISE_ORG_ACCESS_DENIED,
        ));
    }
    Ok(user)
}

pub(crate) async fn finish_mfa(
    state: &AppState,
    token: &str,
    user_id: Uuid,
    realm: &str,
    app: Uuid,
    factor: &str,
) -> Result<EnterpriseCompletion, ApiError> {
    if !state.enterprise_identity_enabled {
        return Err(ApiError::not_found(
            error_codes::ENTERPRISE_IDENTITY_DISABLED,
        ));
    }
    let ch = load_pending(state, token).await?;
    let user = finish_gates(state, realm, app, user_id, factor).await?;
    if ch.target_user_id != Some(user_id)
        || ch.realm_id != realm
        || ch.client_app_id != app
        || !ch.second_factors.iter().any(|f| f == factor)
    {
        return Err(ApiError::forbidden(
            error_codes::ENTERPRISE_ORG_ACCESS_DENIED,
        ));
    }
    let client = complete_link(state, token, &ch, &user).await?;
    let outcome = complete_enterprise_session(
        state,
        realm,
        client,
        user_id,
        ch.redirect_uri.as_ref(),
        ch.state.as_ref(),
        ch.protocol,
        true,
    )
    .await?;
    emit_login_audit(
        state,
        realm,
        ch.org_id,
        ch.protocol,
        Some(user_id),
        true,
        None,
    )
    .await;
    Ok(outcome)
}

async fn finalize_pending_login(
    state: &AppState,
    token: &str,
    challenge: &EnterprisePendingChallenge,
    user_id: Uuid,
) -> Result<PendingCompleteResponse, ApiError> {
    let (user, factors) =
        login_gates(state, &challenge.realm_id, challenge.client_app_id, user_id).await?;
    if !factors.is_empty() {
        // The challenge link may have been shared; it must not become a
        // credential for the account the user just proved they own.
        consume_pending(state, token, challenge).await?;
        let mut mfa = challenge.clone();
        mfa.status = "needs_mfa".into();
        mfa.target_user_id = Some(user_id);
        mfa.second_factors = factors;
        return Ok(PendingCompleteResponse {
            challenge_token: Some(start_mfa(state, &mfa, user_id).await?),
            next_step: mfa.status,
            access_token: None,
            refresh_token: None,
            redirect_url: None,
            masked_email: None,
        });
    }
    let client_id = complete_link(state, token, challenge, &user).await?;
    match complete_enterprise_session(
        state,
        &challenge.realm_id,
        client_id,
        user_id,
        challenge.redirect_uri.as_ref(),
        challenge.state.as_ref(),
        challenge.protocol,
        false,
    )
    .await?
    {
        EnterpriseCompletion::Redirect(url) => Ok(PendingCompleteResponse {
            challenge_token: None,
            next_step: "completed".into(),
            access_token: None,
            refresh_token: None,
            redirect_url: Some(url),
            masked_email: Some(mask_email(&user.email)),
        }),
        EnterpriseCompletion::DeferredConsent {
            tokens,
            redirect_url,
        } => {
            emit_login_audit(
                state,
                &challenge.realm_id,
                challenge.org_id,
                challenge.protocol,
                Some(user_id),
                true,
                None,
            )
            .await;

            Ok(PendingCompleteResponse {
                challenge_token: None,
                next_step: "completed".to_string(),
                access_token: Some(tokens.access_token),
                refresh_token: Some(tokens.refresh_token),
                redirect_url: Some(redirect_url),
                masked_email: Some(mask_email(&user.email)),
            })
        }
        EnterpriseCompletion::Tokens(tokens) => {
            emit_login_audit(
                state,
                &challenge.realm_id,
                challenge.org_id,
                challenge.protocol,
                Some(user_id),
                true,
                None,
            )
            .await;

            Ok(PendingCompleteResponse {
                challenge_token: None,
                next_step: "completed".to_string(),
                access_token: Some(tokens.access_token),
                refresh_token: Some(tokens.refresh_token),
                redirect_url: challenge.redirect_uri.clone(),
                masked_email: Some(mask_email(&user.email)),
            })
        }
    }
}

#[utoipa::path(
    get,
    path = "/api/auth/enterprise/{realmId}/{orgId}/status",
    tag = "enterprise-identity",
    params(
        ("realmId" = String, Path, description = "Realm ID"),
        ("orgId" = Uuid, Path, description = "Organization ID"),
        ("client_id" = String, Query, description = "Application client ID")
    ),
    responses((status = 200, description = "Organization direct login availability", body = OrgLoginStatusResponse))
)]
pub async fn org_login_status(
    State(state): State<AppState>,
    Path((realm_id, org_id)): Path<(String, Uuid)>,
    Query(query): Query<OrgStatusQuery>,
) -> Result<ApiResult<OrgLoginStatusResponse>, ApiError> {
    if !state.enterprise_identity_enabled {
        return Err(ApiError::not_found(
            error_codes::ENTERPRISE_IDENTITY_DISABLED,
        ));
    }
    let Some((_app_id, _ext_id, org_name, _cid)) = state
        .enterprise_identity_repo
        .find_org_for_login(&realm_id, org_id, Some(query.client_id.trim()))
        .await
        .map_err(|_| ApiError::internal("Internal server error"))?
    else {
        return Ok(ApiResult::ok(OrgLoginStatusResponse {
            available: false,
            protocol: None,
            org_display_name: None,
            reason_code: Some("org_login_unavailable".to_string()),
        }));
    };

    let conn = state
        .enterprise_identity_repo
        .get_enabled_login_connection(&realm_id, org_id)
        .await
        .map_err(|_| ApiError::internal("Internal server error"))?;

    match conn {
        Some(c) => Ok(ApiResult::ok(OrgLoginStatusResponse {
            available: true,
            protocol: Some(c.protocol),
            org_display_name: org_name,
            reason_code: None,
        })),
        None => Ok(ApiResult::ok(OrgLoginStatusResponse {
            available: false,
            protocol: None,
            org_display_name: org_name,
            reason_code: Some(error_codes::NO_LOGIN_METHOD_AVAILABLE.to_string()),
        })),
    }
}

#[utoipa::path(
    get,
    path = "/api/auth/enterprise/pending/{challengeToken}",
    tag = "enterprise-identity",
    params(("challengeToken" = String, Path, description = "Pending login challenge")),
    responses((status = 200, description = "Enterprise login step", body = PendingStatusResponse))
)]
pub async fn get_pending_status(
    State(state): State<AppState>,
    Path(challenge_token): Path<String>,
) -> Result<ApiResult<PendingStatusResponse>, ApiError> {
    if !state.enterprise_identity_enabled {
        return Err(ApiError::not_found(
            error_codes::ENTERPRISE_IDENTITY_DISABLED,
        ));
    }
    let ch = load_pending(&state, &challenge_token).await?;
    Ok(ApiResult::ok(PendingStatusResponse {
        second_factors: ch.second_factors,
        email_required: ch.status == "needs_email",
        masked_email: ch.target_email.as_deref().map(mask_email),
        status: ch.status,
        org_display_name: ch.org_display_name,
        protocol: ch.protocol,
    }))
}

#[utoipa::path(
    post,
    path = "/api/auth/enterprise/pending/{challengeToken}/submit-email",
    tag = "enterprise-identity",
    params(("challengeToken" = String, Path, description = "Pending login challenge")),
    request_body = SubmitEmailRequest,
    responses((status = 200, description = "Enterprise login step", body = SubmitEmailResponse))
)]
pub async fn submit_pending_email(
    State(state): State<AppState>,
    Path(challenge_token): Path<String>,
    Json(req): Json<SubmitEmailRequest>,
) -> Result<ApiResult<SubmitEmailResponse>, ApiError> {
    if !state.enterprise_identity_enabled {
        return Err(ApiError::not_found(
            error_codes::ENTERPRISE_IDENTITY_DISABLED,
        ));
    }
    let mut ch = load_pending(&state, &challenge_token).await?;
    if !ch.second_factors.is_empty() {
        return Err(ApiError::bad_request("Already awaiting second factor"));
    }
    if ch.scim_user_id.is_some() {
        return Err(ApiError::bad_request("Directory email cannot be changed"));
    }
    let email = normalize_email(&req.email);
    if !email.contains('@') || email.len() < 5 {
        return Err(ApiError::bad_request(
            "Please provide a valid email address",
        ));
    }

    let existing: Option<(Uuid,)> = sqlx::query_as(
        "SELECT id FROM account WHERE realm_id = $1 AND LOWER(email) = LOWER($2) LIMIT 1",
    )
    .bind(&ch.realm_id)
    .bind(&email)
    .fetch_optional(&state.pool)
    .await
    .map_err(|e| ApiError::internal(format!("account lookup failed: {e}")))?;

    ch.target_email = Some(email.clone());
    if let Some((uid,)) = existing {
        ch.target_user_id = Some(uid);
        ch.status = "needs_existing_account_verification".to_string();
        save_pending(&state, &challenge_token, &ch).await?;
        return Ok(ApiResult::ok(SubmitEmailResponse {
            next_step: "verify_existing_account".to_string(),
            masked_email: mask_email(&email),
        }));
    }

    // Send OTP before updating status so delivery failures keep the email retryable without creating an account.
    send_pending_otp(&state, &ch.realm_id, &challenge_token, &email).await?;
    ch.target_user_id = None;
    ch.status = "needs_email_otp".to_string();
    save_pending(&state, &challenge_token, &ch).await?;

    Ok(ApiResult::ok(SubmitEmailResponse {
        next_step: "verify_email_otp".to_string(),
        masked_email: mask_email(&email),
    }))
}

#[utoipa::path(
    post,
    path = "/api/auth/enterprise/pending/{challengeToken}/verify-email-otp",
    tag = "enterprise-identity",
    params(("challengeToken" = String, Path, description = "Pending login challenge")),
    request_body = VerifyEmailOtpRequest,
    responses((status = 200, description = "Enterprise login step", body = PendingCompleteResponse))
)]
pub async fn verify_pending_email_otp(
    State(state): State<AppState>,
    Path(challenge_token): Path<String>,
    Json(req): Json<VerifyEmailOtpRequest>,
) -> Result<ApiResult<PendingCompleteResponse>, ApiError> {
    if !state.enterprise_identity_enabled {
        return Err(ApiError::not_found(
            error_codes::ENTERPRISE_IDENTITY_DISABLED,
        ));
    }
    let ch = load_pending(&state, &challenge_token).await?;
    if ch.status != "needs_email_otp" {
        return Err(ApiError::bad_request(
            "Pending challenge is not awaiting email OTP",
        ));
    }
    let email = ch
        .target_email
        .clone()
        .ok_or_else(|| ApiError::bad_request("No email address associated with challenge"))?;

    if !consume_pending_otp(&state, &challenge_token, &email, &req.code).await? {
        return Err(ApiError::unauthorized(
            "Invalid or expired verification code",
        ));
    }

    // Verified enterprise signups are allowed even when public signup is disabled.
    let (user_id,): (Uuid,) = sqlx::query_as(
        r#"
        INSERT INTO account (realm_id, email, password, status, email_verified)
        VALUES ($1, $2, NULL, 1, TRUE)
        RETURNING id
        "#,
    )
    .bind(&ch.realm_id)
    .bind(&email)
    .fetch_one(&state.pool)
    .await
    .map_err(|e| ApiError::conflict(format!("account creation failed: {e}")))?;

    Ok(ApiResult::ok(
        finalize_pending_login(&state, &challenge_token, &ch, user_id).await?,
    ))
}

#[utoipa::path(
    post,
    path = "/api/auth/enterprise/pending/{challengeToken}/verify-existing-account",
    tag = "enterprise-identity",
    params(("challengeToken" = String, Path, description = "Pending login challenge")),
    request_body = VerifyExistingAccountRequest,
    responses((status = 200, description = "Enterprise login step", body = PendingCompleteResponse))
)]
pub async fn verify_existing_account(
    State(state): State<AppState>,
    Path(challenge_token): Path<String>,
    Json(req): Json<VerifyExistingAccountRequest>,
) -> Result<ApiResult<PendingCompleteResponse>, ApiError> {
    if !state.enterprise_identity_enabled {
        return Err(ApiError::not_found(
            error_codes::ENTERPRISE_IDENTITY_DISABLED,
        ));
    }
    let ch = load_pending(&state, &challenge_token).await?;
    if ch.status != "needs_existing_account_verification" {
        return Err(ApiError::bad_request(
            "Pending challenge is not awaiting existing account verification",
        ));
    }
    let user_id = ch
        .target_user_id
        .ok_or_else(|| ApiError::bad_request("Missing target account for verification"))?;
    let email = ch
        .target_email
        .clone()
        .ok_or_else(|| ApiError::bad_request("Missing target email for verification"))?;

    match req.method.trim().to_ascii_lowercase().as_str() {
        "send_existing_otp" => {
            send_pending_otp(&state, &ch.realm_id, &challenge_token, &email).await?;
            Ok(ApiResult::ok(PendingCompleteResponse {
                challenge_token: None,
                next_step: "verify_existing_otp".to_string(),
                access_token: None,
                refresh_token: None,
                redirect_url: None,
                masked_email: Some(mask_email(&email)),
            }))
        }
        "email_otp" => {
            let code = req.code.as_deref().unwrap_or("");
            if !consume_pending_otp(&state, &challenge_token, &email, code).await? {
                return Err(ApiError::unauthorized(
                    "Invalid or expired verification code",
                ));
            }
            Ok(ApiResult::ok(
                finalize_pending_login(&state, &challenge_token, &ch, user_id).await?,
            ))
        }
        "password" => {
            rate_limit_hit(
                &state,
                format!("rl:login:identifier:{email}"),
                LOGIN_IDENTIFIER_RATE_LIMIT.0,
                LOGIN_IDENTIFIER_RATE_LIMIT.1,
            )
            .await?;
            let password = req.password.as_deref().unwrap_or("");
            let user = state
                .user_repository
                .get_user_by_id(user_id)
                .await
                .map_err(|e| ApiError::internal(format!("load user failed: {e}")))?;
            if user.password_hash.is_none() {
                return Err(ApiError::bad_request(
                    "This account does not have a password; use email OTP verification",
                ));
            }
            let ok = user.verify_password(password).unwrap_or(false);
            if !ok {
                return Err(ApiError::unauthorized("Invalid account credentials"));
            }
            Ok(ApiResult::ok(
                finalize_pending_login(&state, &challenge_token, &ch, user_id).await?,
            ))
        }
        _ => Err(ApiError::bad_request(
            "Unsupported verification method; expected 'password', 'email_otp', or 'send_existing_otp'",
        )),
    }
}
