//! Tenant email template management endpoints (US-ET-001..004).
//!
//! Realm is derived from the admin token (no `{realmId}` path parameter — cross-tenant
//! access is unconstructible at the routing layer); permissions reuse the
//! `settings.view`/`settings.manage` baseline.

use std::collections::HashMap;

use axum::{
    Extension, Json,
    extract::{Path, State},
    http::HeaderMap,
};
use herald_api_base::application::http::auth::util::{ClientIp, user_agent_from_headers};
use herald_api_base::application::http::common::auth_utils::AdminIdentity;
use herald_core::domain::audit::{
    AuditAction, AuditCategory, AuditEventRepository, AuditResult, AuditTargetType, NewAuditEvent,
};
use herald_core::domain::authentication::Identity;
use herald_core::third::email::{
    EmailService, EmailTemplateKind, canonical_locale_tag, resolve_email_locale,
    validate_template_variables,
};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::application::http::server::api_entities::{ApiError, ErrorResponse};
use crate::application::http::state::AppState;

type StoredContent = herald_core::third::email::EmailTemplateContent;

// The five tenant-scoped kinds a Realm Admin may manage, in fixed display order;
// platform-scoped kinds (`signup_verify`, `welcome`) never enter the tenant surface.
const MANAGED_KINDS: [EmailTemplateKind; 5] = [
    EmailTemplateKind::VerifyEmail,
    EmailTemplateKind::ResetPassword,
    EmailTemplateKind::ChangeEmail,
    EmailTemplateKind::EmailChanged,
    EmailTemplateKind::LoginOtp,
];

// Sample `{{action_url}}` for previews; the reserved `.test` TLD keeps the link harmless.
const PREVIEW_ACTION_URL: &str = "https://preview.example.test/action";
const PREVIEW_CODE: &str = "123456";

#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct EmailTemplateContent {
    pub subject: String,
    pub text: String,
    pub html: String,
}

#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct EmailTemplateSlotResponse {
    /// The `type` column value (`kind` or `kind:locale`) — usable verbatim as the
    /// PUT/DELETE path segment.
    pub template_type: String,
    /// One of the five managed kinds.
    pub kind: String,
    /// `None` = the language-neutral default slot.
    pub locale: Option<String>,
    /// `"tenant" | "global" | "builtin"`.
    pub source: String,
    /// What this slot currently renders with (builtin/global content shown read-only).
    pub effective: EmailTemplateContent,
    /// This locale's builtin default (the starting point for customization).
    pub builtin_default: EmailTemplateContent,
    /// `updated_at` of this realm's own row (rfc3339), `None` when no tenant row exists.
    pub updated_at: Option<String>,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct EmailTemplatePreviewRequest {
    /// `kind` or `kind:locale`, same addressing as the PUT path.
    pub template_type: String,
    pub content: EmailTemplateContent,
}

#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct EmailTemplateDeleteResponse {
    pub template_type: String,
    /// What this slot will render with after the deletion, recomputed along the
    /// five-level lookup order.
    pub fallback_content: EmailTemplateContent,
    /// `"tenant" | "global" | "builtin"`.
    pub fallback_source: String,
}

/// Structured 400 body: exactly one offending field with the concrete reason.
#[derive(Debug, Deserialize, Serialize, ToSchema)]
pub struct EmailTemplateValidationErrorResponse {
    /// `"templateType" | "subject" | "text" | "html"`.
    pub field: String,
    pub message: String,
}

fn validation_error(field: &str, message: impl Into<String>) -> ApiError {
    ApiError::bad_request_json(EmailTemplateValidationErrorResponse {
        field: field.to_string(),
        message: message.into(),
    })
}

fn template_type_error(message: impl Into<String>) -> ApiError {
    validation_error("templateType", message)
}

// Charset shared with user-profile locale tags (`ensure_locale_tag`): anything outside
// ASCII letters, digits and '-' can never match a send-path lookup key, and would make
// the slot's type unusable verbatim as a PUT/DELETE path segment ('/', '?', '#', NUL...).
fn valid_locale_charset(locale: &str) -> bool {
    locale
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-')
}

// A stored variant locale the admin surface may show: it must stay re-addressable
// through PUT/DELETE exactly as displayed (charset, canonical casing, length cap).
fn addressable_locale_tag(locale: &str) -> bool {
    valid_locale_charset(locale)
        && canonical_locale_tag(locale) == locale
        && locale.chars().count() <= 35
}

// Platform-scoped kinds are rejected here so no admin endpoint can touch them.
fn validate_template_type(
    template_type: &str,
) -> Result<(EmailTemplateKind, Option<String>), ApiError> {
    let Some((kind, locale)) = EmailTemplateKind::from_type_str(template_type) else {
        return Err(template_type_error(format!(
            "unknown or unparseable email template type: {template_type}"
        )));
    };
    // The kinds absent from MANAGED_KINDS are exactly the platform-scoped ones.
    if !MANAGED_KINDS.contains(&kind) {
        return Err(template_type_error(
            "platform-scoped template types cannot be managed here",
        ));
    }
    let Some(locale) = locale else {
        return Ok((kind, None));
    };
    if !valid_locale_charset(locale) {
        return Err(template_type_error(
            "locale tag may only contain ASCII letters, digits and '-'",
        ));
    }
    if locale.chars().count() > 35 {
        return Err(template_type_error(
            "locale tag must not exceed 35 characters (RFC 5646)",
        ));
    }
    // Canonical casing (RFC 5646 tags are case-insensitive): the row is stored and
    // reported under its canonical key so exact-match lookups still find it.
    Ok((kind, Some(canonical_locale_tag(locale))))
}

// Subject CR/LF is rejected (not scrubbed at send time): the send path only scrubs
// variable values — the subject literal enters mail headers verbatim.
fn validate_template_content(
    kind: EmailTemplateKind,
    subject: &str,
    text: &str,
    html: &str,
) -> Result<(), ApiError> {
    for (field, value, max) in [
        ("subject", subject, 255usize),
        ("text", text, 65_536),
        ("html", html, 262_144),
    ] {
        if value.trim().is_empty() {
            return Err(validation_error(
                field,
                format!("{field} must not be blank"),
            ));
        }
        if value.chars().count() > max {
            return Err(validation_error(
                field,
                format!("{field} must not exceed {max} characters"),
            ));
        }
    }
    if subject.contains(['\r', '\n']) {
        return Err(validation_error(
            "subject",
            "subject must not contain CR/LF characters",
        ));
    }
    for (field, value) in [("subject", subject), ("text", text), ("html", html)] {
        validate_template_variables(value, kind)
            .map_err(|error| validation_error(field, error.to_string()))?;
    }
    Ok(())
}

fn source_string(source: herald_core::third::email::EmailTemplateSource) -> &'static str {
    match source {
        herald_core::third::email::EmailTemplateSource::Tenant => "tenant",
        herald_core::third::email::EmailTemplateSource::Global => "global",
    }
}

fn to_wire(content: StoredContent) -> EmailTemplateContent {
    EmailTemplateContent {
        subject: content.subject,
        text: content.text,
        html: content.html,
    }
}

fn to_stored(content: EmailTemplateContent) -> StoredContent {
    StoredContent {
        subject: content.subject,
        text: content.text,
        html: content.html,
    }
}

// Builtin fallback for a slot, normalized exactly like the send path's builtin fallback
// (`render_email`: only en/zh-CN builtins exist; unknown locales fall back to English).
fn builtin_default(kind: EmailTemplateKind, locale: Option<&str>) -> StoredContent {
    herald_core::third::email::default_email_template(kind, resolve_email_locale(locale))
}

async fn effective_slot_content(
    state: &AppState,
    realm_id: &str,
    kind: EmailTemplateKind,
    locale: Option<&str>,
) -> Result<(StoredContent, &'static str), ApiError> {
    match EmailService::fetch_effective_template(&state.pool, realm_id, kind, locale)
        .await
        .map_err(|e| {
            tracing::error!("Failed to fetch effective email template: {e}");
            ApiError::internal("Failed to load email template")
        })? {
        Some((content, source)) => Ok((content, source_string(source))),
        None => Ok((builtin_default(kind, locale), "builtin")),
    }
}

// Best-effort audit for template writes/deletes; an audit failure must not fail the
// already-succeeded write (mirrors `audit_realm_config_change`).
async fn audit_email_template_change(
    state: &AppState,
    identity: &Identity,
    realm_id: &str,
    template_type: &str,
    action: AuditAction,
    ip: String,
    user_agent: Option<String>,
) {
    if let Err(e) = state
        .audit_event_repository
        .create(NewAuditEvent {
            realm_id: realm_id.to_string(),
            category: AuditCategory::RealmManagement,
            action,
            actor_id: identity.user_id(),
            actor_type: None,
            actor_name: identity.as_user().map(|u| u.email.clone()),
            target_type: AuditTargetType::Realm,
            target_id: realm_id.to_string(),
            target_name: Some(template_type.to_string()),
            result: AuditResult::Success,
            details: Some(serde_json::json!({
                "template_type": template_type,
            })),
            ip_address: Some(ip),
            user_agent,
            trace_id: None,
        })
        .await
    {
        tracing::warn!(
            error = %e,
            realm_id = %realm_id,
            template_type = %template_type,
            "Failed to record email template audit event"
        );
    }
}

/// List manageable tenant email template slots with effective content and source.
#[utoipa::path(
    get,
    path = "/api/configs/email/templates",
    tag = "realm_config",
    responses(
        (status = 200, description = "Email template slots", body = Vec<EmailTemplateSlotResponse>),
        (status = 401, description = "Unauthorized", body = ErrorResponse),
        (status = 403, description = "Forbidden", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
pub async fn list_email_templates(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
) -> Result<Json<Vec<EmailTemplateSlotResponse>>, ApiError> {
    let admin = AdminIdentity::require(identity, "email templates")?;
    admin.require_permission(&state, "settings", "view").await?;
    let realm_id = admin.realm_id().to_string();

    let rows = EmailService::list_realm_email_template_rows(&state.pool, &realm_id)
        .await
        .map_err(|e| {
            tracing::error!("Failed to list email template rows: {e}");
            ApiError::internal("Failed to list email templates")
        })?;
    // Unparseable / platform-scoped / empty-locale rows are skipped, and the variant
    // loop below drops dirty tags too: directly inserted dirty rows must not enter
    // the admin surface.
    let tenant_rows: HashMap<String, String> = rows.into_iter().collect();

    let mut slots = Vec::new();
    for kind in MANAGED_KINDS {
        let kind_prefix = format!("{}:", kind.as_str());
        let mut variant_locales: Vec<String> = tenant_rows
            .keys()
            .filter_map(|template_type| {
                EmailTemplateKind::from_type_str(template_type).and_then(|(row_kind, locale)| {
                    (row_kind == kind)
                        .then_some(())
                        .and(locale)
                        .map(|l| l.to_string())
                })
            })
            // A variant that could not be re-saved or deleted through its displayed
            // type (bad charset or non-canonical casing) would be a ghost slot.
            .filter(|l| addressable_locale_tag(l))
            .collect();
        variant_locales.sort();

        for locale in std::iter::once(None).chain(variant_locales.into_iter().map(Some)) {
            let template_type = match &locale {
                Some(l) => format!("{kind_prefix}{l}"),
                None => kind.as_str().to_string(),
            };
            let (effective, source) =
                effective_slot_content(&state, &realm_id, kind, locale.as_deref()).await?;
            slots.push(EmailTemplateSlotResponse {
                builtin_default: to_wire(builtin_default(kind, locale.as_deref())),
                updated_at: tenant_rows.get(&template_type).cloned(),
                template_type,
                kind: kind.as_str().to_string(),
                locale,
                source: source.to_string(),
                effective: to_wire(effective),
            });
        }
    }

    Ok(Json(slots))
}

/// Create or update this realm's custom email template for one slot.
#[utoipa::path(
    put,
    path = "/api/configs/email/templates/{templateType}",
    tag = "realm_config",
    request_body = EmailTemplateContent,
    responses(
        (status = 200, description = "Template saved", body = EmailTemplateSlotResponse),
        (status = 400, description = "Validation failed", body = EmailTemplateValidationErrorResponse),
        (status = 401, description = "Unauthorized", body = ErrorResponse),
        (status = 403, description = "Forbidden", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
pub async fn upsert_email_template(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Path(template_type): Path<String>,
    Json(payload): Json<EmailTemplateContent>,
) -> Result<Json<EmailTemplateSlotResponse>, ApiError> {
    let admin = AdminIdentity::require(identity.clone(), "email templates")?;
    admin
        .require_permission(&state, "settings", "manage")
        .await?;
    let realm_id = admin.realm_id().to_string();

    let (kind, locale) = validate_template_type(&template_type)?;
    validate_template_content(kind, &payload.subject, &payload.text, &payload.html)?;

    let template_type = match &locale {
        Some(l) => format!("{}:{l}", kind.as_str()),
        None => kind.as_str().to_string(),
    };

    let content = to_stored(payload);
    let updated_at =
        EmailService::upsert_realm_email_template(&state.pool, &realm_id, &template_type, &content)
            .await
            .map_err(|e| {
                tracing::error!("Failed to upsert email template: {e}");
                ApiError::internal("Failed to save email template")
            })?;

    audit_email_template_change(
        &state,
        &identity,
        &realm_id,
        &template_type,
        AuditAction::RealmConfigUpdate,
        ip,
        user_agent_from_headers(&headers),
    )
    .await;

    Ok(Json(EmailTemplateSlotResponse {
        builtin_default: to_wire(builtin_default(kind, locale.as_deref())),
        updated_at: Some(updated_at),
        template_type,
        kind: kind.as_str().to_string(),
        locale,
        source: "tenant".to_string(),
        effective: to_wire(content),
    }))
}

/// Delete this realm's custom email template for one slot and report the fallback
/// this slot will use afterwards.
#[utoipa::path(
    delete,
    path = "/api/configs/email/templates/{templateType}",
    tag = "realm_config",
    responses(
        (status = 200, description = "Template deleted with fallback content", body = EmailTemplateDeleteResponse),
        (status = 400, description = "Invalid template type", body = EmailTemplateValidationErrorResponse),
        (status = 401, description = "Unauthorized", body = ErrorResponse),
        (status = 403, description = "Forbidden", body = ErrorResponse),
        (status = 404, description = "No custom template for this realm", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
pub async fn delete_email_template(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Path(template_type): Path<String>,
) -> Result<Json<EmailTemplateDeleteResponse>, ApiError> {
    let admin = AdminIdentity::require(identity.clone(), "email templates")?;
    admin
        .require_permission(&state, "settings", "manage")
        .await?;
    let realm_id = admin.realm_id().to_string();

    let (kind, locale) = validate_template_type(&template_type)?;
    let template_type = match &locale {
        Some(l) => format!("{}:{l}", kind.as_str()),
        None => kind.as_str().to_string(),
    };

    let deleted = EmailService::delete_realm_email_template(&state.pool, &realm_id, &template_type)
        .await
        .map_err(|e| {
            tracing::error!("Failed to delete email template: {e}");
            ApiError::internal("Failed to delete email template")
        })?;
    if !deleted {
        return Err(ApiError::not_found("Email template not found"));
    }

    let (fallback_content, fallback_source) =
        effective_slot_content(&state, &realm_id, kind, locale.as_deref()).await?;

    audit_email_template_change(
        &state,
        &identity,
        &realm_id,
        &template_type,
        AuditAction::RealmConfigDelete,
        ip,
        user_agent_from_headers(&headers),
    )
    .await;

    Ok(Json(EmailTemplateDeleteResponse {
        template_type,
        fallback_content: to_wire(fallback_content),
        fallback_source: fallback_source.to_string(),
    }))
}

/// Render an admin draft with sample variables; no send, no DB write, independent of the
/// email channel configuration.
#[utoipa::path(
    post,
    path = "/api/configs/email/templates/preview",
    tag = "realm_config",
    request_body = EmailTemplatePreviewRequest,
    responses(
        (status = 200, description = "Rendered preview", body = EmailTemplateContent),
        (status = 400, description = "Validation failed", body = EmailTemplateValidationErrorResponse),
        (status = 401, description = "Unauthorized", body = ErrorResponse),
        (status = 403, description = "Forbidden", body = ErrorResponse),
        (status = 500, description = "Server error", body = ErrorResponse)
    )
)]
pub async fn preview_email_template(
    State(state): State<AppState>,
    Extension(identity): Extension<Identity>,
    Json(payload): Json<EmailTemplatePreviewRequest>,
) -> Result<Json<EmailTemplateContent>, ApiError> {
    let admin = AdminIdentity::require(identity, "email templates")?;
    admin.require_permission(&state, "settings", "view").await?;
    let realm_id = admin.realm_id().to_string();

    let (kind, _) = validate_template_type(&payload.template_type)?;
    validate_template_content(
        kind,
        &payload.content.subject,
        &payload.content.text,
        &payload.content.html,
    )?;

    let rendered = EmailService::render_preview(
        &state.pool,
        &realm_id,
        kind,
        &to_stored(payload.content),
        PREVIEW_ACTION_URL,
        PREVIEW_CODE,
    )
    .await
    .map_err(|e| {
        tracing::error!("Failed to render email template preview: {e}");
        ApiError::internal("Failed to render email template preview")
    })?;

    Ok(Json(to_wire(rendered)))
}
