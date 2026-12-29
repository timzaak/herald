use herald_api_base::application::http::auth::util::legal_consent_enabled_or_default;
use herald_api_base::application::http::state::AppState;
use herald_core::domain::audit::{ActorType, AuditContext};
use herald_core::domain::authentication::BrowserTokenSet;
use herald_core::domain::client::entities::ClientApp;
use herald_core::domain::common::entities::app_errors::CoreError;
use herald_core::domain::legal::{AgreementType, ConsentSource, LegalAgreementSummary};
use herald_core::domain::user::entities::User;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AuthConsentAgreement {
    pub agreement_type: String,
    pub version_id: Uuid,
}

pub async fn evaluate_login_consent_gate(
    state: &AppState,
    user: &User,
    realm_id: &str,
    accepted_agreements: Option<&[AuthConsentAgreement]>,
    ip_address: Option<String>,
    user_agent: Option<String>,
) -> Option<Vec<LegalAgreementSummary>> {
    if !legal_consent_enabled_or_default(state, realm_id).await {
        return None;
    }

    let actor_meta = AuditContext {
        actor_id: user.id.to_string(),
        actor_type: Some(ActorType::User),
        actor_name: Some(user.email.clone()),
        ip_address,
        user_agent,
        trace_id: None,
    };

    let status_items = match state.legal_service.consent_status(user.id, realm_id).await {
        Ok(items) => items,
        Err(e) => {
            tracing::warn!(
                user_id = %user.id,
                realm_id = %realm_id,
                error = %e,
                "consent_status lookup failed; skipping consent gate (fail-open)"
            );
            Vec::new()
        }
    };

    let needs_reconsent = status_items.iter().any(|i| i.needs_reconsent);
    if needs_reconsent {
        let mut summaries = Vec::with_capacity(status_items.len());
        for item in &status_items {
            if let Ok(Some(version)) = state
                .legal_service
                .current_effective(realm_id, item.agreement_type.clone())
                .await
            {
                summaries.push(LegalAgreementSummary {
                    agreement_type: item.agreement_type.as_str().to_string(),
                    version_id: version.id,
                    version_no: version.version_no,
                    effective_at: version.published_at,
                    title: None,
                    summary: None,
                    mode: version.mode,
                    external_url: version.external_url,
                });
            }
        }

        if let Some(accepted_agreements) = accepted_agreements
            && !accepted_agreements.is_empty()
        {
            if accepted_agreements.len() > 2 {
                tracing::warn!(
                    user_id = %user.id,
                    realm_id = %realm_id,
                    count = accepted_agreements.len(),
                    "Rejecting oversized login re-consent agreements array"
                );
                return Some(summaries);
            }
            let mut record_items = Vec::with_capacity(accepted_agreements.len());
            for item in accepted_agreements {
                let Ok(agreement_type) = AgreementType::try_from(item.agreement_type.as_str())
                else {
                    tracing::warn!(
                        user_id = %user.id,
                        realm_id = %realm_id,
                        agreement_type = %item.agreement_type,
                        "Invalid agreement type in login re-consent payload"
                    );
                    return Some(summaries);
                };
                record_items.push((agreement_type, item.version_id));
            }

            match state
                .legal_service
                .record_consent(
                    user.id,
                    realm_id,
                    record_items,
                    ConsentSource::Reconsent,
                    actor_meta.clone(),
                )
                .await
            {
                Ok(()) => match state.legal_service.consent_status(user.id, realm_id).await {
                    Ok(items) if !items.iter().any(|i| i.needs_reconsent) => {
                        tracing::info!(
                            user_id = %user.id,
                            realm_id = %realm_id,
                            "Login re-consent recorded; continuing login"
                        );
                        return None;
                    }
                    Ok(_) => {
                        tracing::warn!(
                            user_id = %user.id,
                            realm_id = %realm_id,
                            "Login re-consent payload did not satisfy all current agreements"
                        );
                    }
                    Err(e) => {
                        tracing::warn!(
                            user_id = %user.id,
                            realm_id = %realm_id,
                            error = %e,
                            "consent_status lookup failed after login re-consent"
                        );
                    }
                },
                Err(e) => {
                    tracing::warn!(
                        user_id = %user.id,
                        realm_id = %realm_id,
                        error = %e,
                        "record_consent(Reconsent) failed during login"
                    );
                }
            }
        }

        tracing::info!(
            user_id = %user.id,
            realm_id = %realm_id,
            "Login blocked at consent gate (stale consent); returning consent_required"
        );

        return Some(summaries);
    }

    // A normal login is not a new affirmative consent action: it must not
    // refresh consent or emit agreement.consent audit events.
    None
}

/// Restricted browser family for consent-gated logins; every `consent_required`
/// entrance mints the same limited family, keeping the pairing a single policy here.
pub async fn mint_consent_restricted_session(
    state: &AppState,
    user: &User,
    client_app: &ClientApp,
    user_agent: Option<String>,
    client_ip: Option<String>,
    auth_method: herald_core::domain::authentication::entities::AuthMethod,
) -> Result<BrowserTokenSet, CoreError> {
    state
        .browser_token_service
        .create_consent_restricted_token_family_with_auth_method(
            user,
            client_app,
            user_agent,
            client_ip,
            auth_method,
        )
        .await
}

/// Deemed consent for third-party logins: the login page surfaces agreements
/// before the provider redirect, so the callback counts as acceptance.
/// Best-effort — failures never block the entrance.
pub async fn record_oauth_callback_consent(
    state: &AppState,
    user: &User,
    realm_id: &str,
    summaries: &[LegalAgreementSummary],
    ip_address: Option<String>,
    user_agent: Option<String>,
) {
    // Disabled window records nothing; the login gate covers these users once consent is re-enabled.
    if !legal_consent_enabled_or_default(state, realm_id).await {
        return;
    }

    let mut items = Vec::with_capacity(summaries.len());
    for summary in summaries {
        match AgreementType::try_from(summary.agreement_type.as_str()) {
            Ok(agreement_type) => items.push((agreement_type, summary.version_id)),
            Err(_) => tracing::warn!(
                user_id = %user.id,
                realm_id = %realm_id,
                agreement_type = %summary.agreement_type,
                "Invalid agreement type in OAuth callback summaries; skipping deemed consent for this type"
            ),
        }
    }
    if items.is_empty() {
        return;
    }

    let actor_meta = AuditContext {
        actor_id: user.id.to_string(),
        actor_type: Some(ActorType::User),
        actor_name: Some(user.email.clone()),
        ip_address,
        user_agent,
        trace_id: None,
    };
    if let Err(e) = state
        .legal_service
        .record_consent(
            user.id,
            realm_id,
            items,
            ConsentSource::OAuthCallback,
            actor_meta,
        )
        .await
    {
        tracing::warn!(
            user_id = %user.id,
            realm_id = %realm_id,
            error = %e,
            "record_consent(OAuthCallback) failed; entrance proceeds (user re-consents at next credential login)"
        );
    }
}

/// Called only after an enterprise session or authorization code was issued.
/// A failed write is retried naturally on the next successful enterprise login.
pub(crate) async fn record_enterprise_login_consent(
    state: &AppState,
    realm_id: &str,
    user_id: Uuid,
) {
    if !legal_consent_enabled_or_default(state, realm_id).await {
        return;
    }
    let status = match state.legal_service.consent_status(user_id, realm_id).await {
        Ok(status) => status,
        Err(error) => {
            tracing::warn!(%error, %user_id, %realm_id, "Enterprise consent status lookup failed");
            return;
        }
    };
    let items: Vec<_> = status
        .into_iter()
        .filter(|item| item.needs_reconsent)
        .map(|item| (item.agreement_type, item.current_version_id))
        .collect();
    if items.is_empty() {
        return;
    }
    let ctx = AuditContext {
        actor_id: user_id.to_string(),
        actor_type: Some(ActorType::User),
        actor_name: None,
        ip_address: None,
        user_agent: None,
        trace_id: None,
    };
    if let Err(error) = state
        .legal_service
        .record_consent(
            user_id,
            realm_id,
            items,
            ConsentSource::EnterpriseLogin,
            ctx,
        )
        .await
    {
        tracing::warn!(%error, %user_id, %realm_id, "Enterprise consent recording failed");
    }
}

/// Best-effort "registration = consent": records Register-source consent for
/// ToS + Privacy. Failures never block the entrance; the login gate re-prompts.
pub async fn record_register_consent(
    state: &AppState,
    user_id: Uuid,
    realm_id: &str,
    email: &str,
    ip: Option<&str>,
) {
    // Disabled window records nothing; the login gate covers these users once consent is re-enabled.
    if !legal_consent_enabled_or_default(state, realm_id).await {
        return;
    }

    let mut items = Vec::new();
    for agreement_type in [AgreementType::TermsOfService, AgreementType::PrivacyPolicy] {
        match state
            .legal_service
            .current_effective(realm_id, agreement_type.clone())
            .await
        {
            Ok(Some(version)) => items.push((agreement_type, version.id)),
            Ok(None) => tracing::warn!(
                realm_id = %realm_id,
                agreement_type = %agreement_type.as_ref(),
                user_id = %user_id,
                "No effective agreement version; skipping register-as-consent for this type"
            ),
            Err(e) => tracing::warn!(
                realm_id = %realm_id,
                agreement_type = %agreement_type.as_ref(),
                user_id = %user_id,
                error = %e,
                "current_effective lookup failed; skipping register-as-consent for this type"
            ),
        }
    }

    if items.is_empty() {
        return;
    }

    let actor_meta = AuditContext {
        actor_id: user_id.to_string(),
        actor_type: Some(ActorType::User),
        actor_name: Some(email.to_string()),
        ip_address: ip.map(str::to_string),
        user_agent: None,
        trace_id: None,
    };
    if let Err(e) = state
        .legal_service
        .record_consent(
            user_id,
            realm_id,
            items,
            ConsentSource::Register,
            actor_meta,
        )
        .await
    {
        tracing::warn!(
            realm_id = %realm_id,
            user_id = %user_id,
            error = %e,
            "record_consent(Register) failed; entrance proceeds (user will re-consent at login)"
        );
    }
}
