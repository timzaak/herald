use std::future::Future;

use herald_domain::telemetry::external_http::timed_external_http_span;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

pub const DEFAULT_EMAIL_LOCALE: &str = "en";
pub const ZH_CN_EMAIL_LOCALE: &str = "zh-CN";

/// Normalize `Accept-Language` to `"en"` or `"zh-CN"`, defaulting to `"en"`
/// when missing, blank, `q=0`, or only unsupported/Traditional Chinese tags.
/// An explicit Traditional Chinese tag at equal/higher `q` suppresses bare `zh`
/// so users do not silently receive Simplified Chinese.
pub fn resolve_email_locale(accept_language: Option<&str>) -> &'static str {
    let Some(header) = accept_language else {
        return DEFAULT_EMAIL_LOCALE;
    };
    if header.trim().is_empty() {
        return DEFAULT_EMAIL_LOCALE;
    }

    let mut max_traditional_zh_q: Option<f32> = None;
    let mut candidates: Vec<(f32, usize, &'static str, bool)> = Vec::new();
    for (quality, order, raw_tag) in
        herald_domain::common::locale::parse_accept_language_entries(header)
    {
        let tag = raw_tag.to_ascii_lowercase();
        if herald_domain::common::locale::is_traditional_chinese_tag(&tag) {
            max_traditional_zh_q =
                Some(max_traditional_zh_q.map_or(quality, |prev| prev.max(quality)));
            continue;
        }

        let (matched, is_bare_zh) = if tag == "zh" {
            (ZH_CN_EMAIL_LOCALE, true)
        } else if ["zh-cn", "zh-hans", "zh-sg"]
            .iter()
            .any(|simplified| tag == *simplified || tag.starts_with(&format!("{simplified}-")))
        {
            (ZH_CN_EMAIL_LOCALE, false)
        } else if tag == "en" || tag.starts_with("en-") {
            (DEFAULT_EMAIL_LOCALE, false)
        } else {
            continue;
        };

        candidates.push((quality, order, matched, is_bare_zh));
    }

    candidates.retain(|(quality, _, _, is_bare_zh)| {
        !(*is_bare_zh && max_traditional_zh_q.is_some_and(|tq| tq >= *quality))
    });
    candidates.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    candidates
        .first()
        .map(|(_, _, locale, _)| *locale)
        .unwrap_or(DEFAULT_EMAIL_LOCALE)
}

pub trait EmailProvider: Send + Sync {
    fn send(
        &self,
        to: &str,
        subject: &str,
        text: &str,
        html: &str,
        reply_to: Option<&str>,
    ) -> impl Future<Output = anyhow::Result<()>> + Send;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmailTemplateKind {
    VerifyEmail,
    ResetPassword,
    ChangeEmail,
    /// Best-effort notice to the previous address; action-URL family.
    EmailChanged,
    /// Email-OTP login code; `{{code}}` family (no action URL).
    LoginOtp,
    /// Realm-signup verification code; same `{{code}}` family.
    SignupVerify,
    /// Post-signup welcome mail; action-URL family + welcome-only variables
    /// (`realm_name`, `realm_id`, `contact_email`); never `{{code}}`.
    Welcome,
}

impl EmailTemplateKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::VerifyEmail => "verify_email",
            Self::ResetPassword => "reset_password",
            Self::ChangeEmail => "change_email",
            Self::EmailChanged => "email_changed",
            Self::LoginOtp => "login_otp",
            Self::SignupVerify => "signup_verify",
            Self::Welcome => "welcome",
        }
    }

    /// Parse an `email_templates.type` value: `kind` or `kind:locale`.
    /// Returns `None` for unknown kinds or an empty locale segment (`kind:`).
    pub fn from_type_str(value: &str) -> Option<(Self, Option<&str>)> {
        let (kind, locale) = match value.split_once(':') {
            Some((kind, locale)) => (kind, Some(locale)),
            None => (value, None),
        };
        let kind = Self::from_kind_str(kind)?;
        // An empty locale segment (`kind:`) is an unparseable dirty row, not a base slot.
        if locale.is_some_and(|l| l.is_empty()) {
            return None;
        }
        Some((kind, locale))
    }

    fn from_kind_str(value: &str) -> Option<Self> {
        Some(match value {
            "verify_email" => Self::VerifyEmail,
            "reset_password" => Self::ResetPassword,
            "change_email" => Self::ChangeEmail,
            "email_changed" => Self::EmailChanged,
            "login_otp" => Self::LoginOtp,
            "signup_verify" => Self::SignupVerify,
            "welcome" => Self::Welcome,
            _ => return None,
        })
    }

    /// An action-URL template referencing `{{code}}` must fail validation, not render empty.
    fn allows_code(self) -> bool {
        matches!(self, Self::LoginOtp | Self::SignupVerify)
    }
}

pub use herald_domain::common::canonical_locale_tag;

/// Kind of admin-initiated phone change used to build the best-effort security
/// notification email sent to the target user's trusted email address (US-SP-002).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdminPhoneChangeKind {
    Unbound,
    Rebound,
}

fn sanitize_header_text(value: &str) -> String {
    value
        .chars()
        .filter(|&c| c != '\r' && c != '\n')
        .collect::<String>()
        .trim()
        .to_string()
}

/// Pure renderer for the built-in localized admin phone-change security notice.
/// Never includes raw phone numbers; brand name and masked phone are header-sanitized
/// and HTML-escaped.
pub fn render_admin_phone_changed_notice(
    brand_name: &str,
    kind: AdminPhoneChangeKind,
    masked_new_phone: Option<&str>,
    locale: Option<&str>,
) -> EmailTemplateContent {
    let resolved_locale = resolve_email_locale(locale);
    let safe_brand = sanitize_header_text(brand_name);
    let brand_display = if safe_brand.is_empty() {
        "Herald".to_string()
    } else {
        safe_brand
    };
    let brand_html = escape_html(&brand_display);
    let safe_masked = masked_new_phone
        .map(sanitize_header_text)
        .filter(|s| !s.is_empty());

    match (resolved_locale, kind) {
        (ZH_CN_EMAIL_LOCALE, AdminPhoneChangeKind::Unbound) => {
            let subject = format!("[{brand_display}] 您的账号手机号已被管理员解绑");
            let text = format!(
                "您好，\n\n管理员已将您 {brand_display} 账号绑定的手机号解绑。\n如非本人知情或有疑问，请尽快联系管理员并检查您的账号安全。"
            );
            let html = format!(
                "<p>您好，</p><p>管理员已将您 <strong>{brand_html}</strong> 账号绑定的手机号解绑。</p><p>如非本人知情或有疑问，请尽快联系管理员并检查您的账号安全。</p>"
            );
            EmailTemplateContent {
                subject,
                text,
                html,
            }
        }
        (ZH_CN_EMAIL_LOCALE, AdminPhoneChangeKind::Rebound) => {
            let subject = format!("[{brand_display}] 您的账号手机号已被管理员更换");
            let phone_text = safe_masked
                .as_deref()
                .map(|m| format!("新手机号：{m}。"))
                .unwrap_or_default();
            let phone_html = safe_masked
                .as_deref()
                .map(|m| format!("新手机号：<strong>{}</strong>。", escape_html(m)))
                .unwrap_or_default();
            let text = format!(
                "您好，\n\n管理员已更换您 {brand_display} 账号绑定的手机号。{phone_text}\n如非本人知情或有疑问，请尽快联系管理员并检查您的账号安全。"
            );
            let html = format!(
                "<p>您好，</p><p>管理员已更换您 <strong>{brand_html}</strong> 账号绑定的手机号。{phone_html}</p><p>如非本人知情或有疑问，请尽快联系管理员并检查您的账号安全。</p>"
            );
            EmailTemplateContent {
                subject,
                text,
                html,
            }
        }
        (_, AdminPhoneChangeKind::Unbound) => {
            let subject = format!("[{brand_display}] Your bound phone number was removed");
            let text = format!(
                "Hello,\n\nAn administrator has removed the phone number bound to your {brand_display} account.\nIf you did not expect this change, please contact your administrator immediately."
            );
            let html = format!(
                "<p>Hello,</p><p>An administrator has removed the phone number bound to your <strong>{brand_html}</strong> account.</p><p>If you did not expect this change, please contact your administrator immediately.</p>"
            );
            EmailTemplateContent {
                subject,
                text,
                html,
            }
        }
        (_, AdminPhoneChangeKind::Rebound) => {
            let subject = format!("[{brand_display}] Your bound phone number was updated");
            let phone_text = safe_masked
                .as_deref()
                .map(|m| format!(" New phone number: {m}."))
                .unwrap_or_default();
            let phone_html = safe_masked
                .as_deref()
                .map(|m| format!(" New phone number: <strong>{}</strong>.", escape_html(m)))
                .unwrap_or_default();
            let text = format!(
                "Hello,\n\nAn administrator has updated the phone number bound to your {brand_display} account.{phone_text}\nIf you did not expect this change, please contact your administrator immediately."
            );
            let html = format!(
                "<p>Hello,</p><p>An administrator has updated the phone number bound to your <strong>{brand_html}</strong> account.{phone_html}</p><p>If you did not expect this change, please contact your administrator immediately.</p>"
            );
            EmailTemplateContent {
                subject,
                text,
                html,
            }
        }
    }
}

/// Storage and rendered-output shape of one email template: `{subject,text,html}` JSON.
/// The same type serializes admin-written rows and render results, so the write and read
/// shapes cannot drift.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct EmailTemplateContent {
    pub subject: String,
    pub text: String,
    pub html: String,
}

/// Where the effective template row of a tenant slot comes from (`builtin` is expressed
/// by the absence of a DB row and stays a caller-side concern).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmailTemplateSource {
    Tenant,
    Global,
}

/// Welcome-only template values; `contact_email` comes from the admin realm's
/// `welcome_email/reply_to` row ("" when unset).
struct WelcomeTemplateVars {
    realm_name: String,
    realm_id: String,
    contact_email: String,
}

/// Handler-built context for one welcome send (no contact/reply_to knowledge).
pub struct WelcomeEmailContext {
    pub realm_name: String,
    pub realm_id: String,
    /// Rendered as the template's `{{action_url}}` variable.
    pub console_url: String,
}

fn map_welcome_vars(
    welcome: Option<&WelcomeTemplateVars>,
    map: impl Fn(&str) -> String,
) -> Option<WelcomeTemplateVars> {
    welcome.map(|w| WelcomeTemplateVars {
        realm_name: map(&w.realm_name),
        realm_id: map(&w.realm_id),
        contact_email: map(&w.contact_email),
    })
}

/// Wall-clock bound for one outbound email (Resend HTTP or the full SMTP dialogue);
/// generous for slow-but-alive providers, finite for silent ones.
const EMAIL_SEND_TIMEOUT_SECS: u64 = 30;

#[derive(Clone)]
pub struct ResendClient {
    token: String,
    from: String,
    base_url: Option<String>,
    http: reqwest::Client,
}

#[derive(Serialize)]
struct SendEmailRequest<'a> {
    from: &'a str,
    to: Vec<&'a str>,
    subject: &'a str,
    text: &'a str,
    html: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    reply_to: Option<&'a str>,
}

impl ResendClient {
    pub fn new(token: String, from: String) -> anyhow::Result<Self> {
        Self::new_with_base_url(token, from, None)
    }

    pub fn new_with_base_url(
        token: String,
        from: String,
        base_url: Option<String>,
    ) -> anyhow::Result<Self> {
        if let Some(trimmed) = base_url.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            crate::domain::common::entities::provider_url::validate_provider_base_url(trimmed)?;
        }
        // Bounded send (audit run-2: unbounded-outbound-email-send-timeout): awaited inline in
        // request handlers. A builder failure must propagate, not fall back to unbounded Client::new().
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(EMAIL_SEND_TIMEOUT_SECS))
            .connect_timeout(std::time::Duration::from_secs(10))
            // The API host is fixed configuration: a redirect response is tampering, not a path to follow.
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| anyhow::anyhow!("failed to build Resend HTTP client: {e}"))?;
        Ok(Self {
            token,
            from,
            base_url,
            http,
        })
    }
}

impl EmailProvider for ResendClient {
    async fn send(
        &self,
        to: &str,
        subject: &str,
        text: &str,
        html: &str,
        reply_to: Option<&str>,
    ) -> anyhow::Result<()> {
        let body = SendEmailRequest {
            from: &self.from,
            to: vec![to],
            subject,
            text,
            html,
            reply_to,
        };

        // Host-only span (no path, no bearer token, no email body) per governance.
        const RESEND_BASE: &str = "https://api.resend.com";
        let base = self
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(RESEND_BASE)
            .trim_end_matches('/');
        let timing = timed_external_http_span(base, "POST");
        let _span_enter = timing.span().enter();

        let resp = self
            .http
            .post(format!("{base}/emails"))
            .bearer_auth(&self.token)
            .json(&body)
            .send()
            .await?;

        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            anyhow::bail!("resend send failed: {status} {text}");
        }
        Ok(())
    }
}

/// TLS mode for SMTP connections.
pub enum SmtpEncryption {
    /// STARTTLS upgrade after connecting (port 587)
    StartTls,
    /// Implicit TLS from the start (port 465)
    Ssl,
}

pub struct SmtpEmailProvider {
    host: String,
    port: u16,
    username: String,
    password: String,
    encryption: SmtpEncryption,
    from_address: String,
}

impl SmtpEmailProvider {
    pub fn new(
        host: String,
        port: u16,
        username: String,
        password: String,
        encryption: SmtpEncryption,
        from_address: String,
    ) -> Self {
        Self {
            host,
            port,
            username,
            password,
            encryption,
            from_address,
        }
    }
}

impl EmailProvider for SmtpEmailProvider {
    async fn send(
        &self,
        to: &str,
        subject: &str,
        text: &str,
        html: &str,
        reply_to: Option<&str>,
    ) -> anyhow::Result<()> {
        use lettre::message::{Mailbox, MultiPart};
        use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};

        let from_mailbox: Mailbox = self.from_address.parse()?;
        let to_mailbox: Mailbox = to.parse()?;

        let builder = Message::builder().from(from_mailbox).to(to_mailbox);
        let builder = match reply_to {
            // An unparseable reply_to surfaces as a send failure rather than a silently dropped header.
            Some(addr) => builder.reply_to(addr.parse::<Mailbox>()?),
            None => builder,
        };
        let email = builder
            .subject(subject)
            .multipart(MultiPart::alternative_plain_html(
                text.to_string(),
                html.to_string(),
            ))?;

        let creds = lettre::transport::smtp::authentication::Credentials::new(
            self.username.clone(),
            self.password.clone(),
        );

        let mailer: AsyncSmtpTransport<Tokio1Executor> = match self.encryption {
            SmtpEncryption::StartTls => {
                AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&self.host)?
                    .port(self.port)
                    .credentials(creds)
                    .build()
            }
            SmtpEncryption::Ssl => AsyncSmtpTransport::<Tokio1Executor>::relay(&self.host)?
                .port(self.port)
                .credentials(creds)
                .build(),
        };

        // Outer bound on the whole SMTP dialogue: lettre has no built-in deadline and the send is
        // awaited inline (audit run-2: unbounded-outbound-email-send-timeout).
        match tokio::time::timeout(
            std::time::Duration::from_secs(EMAIL_SEND_TIMEOUT_SECS),
            mailer.send(email),
        )
        .await
        {
            Ok(result) => {
                result?;
                Ok(())
            }
            Err(_) => Err(anyhow::anyhow!(
                "SMTP send timed out after {EMAIL_SEND_TIMEOUT_SECS}s"
            )),
        }
    }
}

/// Enum-dispatched email provider, avoiding the need for `Box<dyn EmailProvider>`.
pub enum EmailProviderKind {
    Resend(ResendClient),
    Smtp(SmtpEmailProvider),
}

impl EmailProvider for EmailProviderKind {
    async fn send(
        &self,
        to: &str,
        subject: &str,
        text: &str,
        html: &str,
        reply_to: Option<&str>,
    ) -> anyhow::Result<()> {
        match self {
            Self::Resend(p) => p.send(to, subject, text, html, reply_to).await,
            Self::Smtp(p) => p.send(to, subject, text, html, reply_to).await,
        }
    }
}

pub struct EmailConfig {
    pub provider: String,
    pub from_address: String,
    pub resend_api_key: Option<String>,
    pub base_url: Option<String>,
    pub smtp_host: Option<String>,
    pub smtp_port: Option<u16>,
    pub smtp_username: Option<String>,
    pub smtp_password: Option<String>,
    pub smtp_encryption: Option<String>,
}

impl EmailConfig {
    pub fn build_provider(&self) -> anyhow::Result<EmailProviderKind> {
        match self.provider.as_str() {
            "resend" => {
                let api_key = self.resend_api_key.as_deref().ok_or_else(|| {
                    anyhow::anyhow!("resend_api_key is required for Resend provider")
                })?;
                Ok(EmailProviderKind::Resend(ResendClient::new_with_base_url(
                    api_key.to_string(),
                    self.from_address.clone(),
                    self.base_url.clone(),
                )?))
            }
            "smtp" => {
                let host = self
                    .smtp_host
                    .as_deref()
                    .ok_or_else(|| anyhow::anyhow!("smtp_host is required for SMTP provider"))?;
                let port = self
                    .smtp_port
                    .ok_or_else(|| anyhow::anyhow!("smtp_port is required for SMTP provider"))?;
                let username = self.smtp_username.as_deref().ok_or_else(|| {
                    anyhow::anyhow!("smtp_username is required for SMTP provider")
                })?;
                let password = self.smtp_password.as_deref().ok_or_else(|| {
                    anyhow::anyhow!("smtp_password is required for SMTP provider")
                })?;
                let encryption = match self.smtp_encryption.as_deref().unwrap_or("starttls") {
                    "ssl" => SmtpEncryption::Ssl,
                    _ => SmtpEncryption::StartTls,
                };
                Ok(EmailProviderKind::Smtp(SmtpEmailProvider::new(
                    host.to_string(),
                    port,
                    username.to_string(),
                    password.to_string(),
                    encryption,
                    self.from_address.clone(),
                )))
            }
            other => anyhow::bail!("unknown email provider: {other}"),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct EmailConfigStatus {
    pub configured: bool,
    pub provider: Option<String>,
    pub from_address: Option<String>,
    pub missing_fields: Vec<String>,
}

pub struct EmailService;

impl EmailService {
    pub async fn send_templated_email(
        pool: &PgPool,
        realm_id: &str,
        to: &str,
        kind: EmailTemplateKind,
        action_url: &str,
        locale: Option<&str>,
    ) -> anyhow::Result<()> {
        Self::send_rendered_email(pool, realm_id, to, kind, action_url, locale, None).await
    }

    /// Carries `{{code}}` instead of an action URL; per-locale templates resolve via `login_otp:{locale}`.
    pub async fn send_login_otp_email(
        pool: &PgPool,
        realm_id: &str,
        to: &str,
        code: &str,
        locale: Option<&str>,
    ) -> anyhow::Result<()> {
        Self::send_rendered_email(
            pool,
            realm_id,
            to,
            EmailTemplateKind::LoginOtp,
            "",
            locale,
            Some(code),
        )
        .await
    }

    /// Carries `{{code}}` like the OTP login mail; per-locale templates resolve via `signup_verify:{locale}`.
    pub async fn send_signup_verify_email(
        pool: &PgPool,
        realm_id: &str,
        to: &str,
        code: &str,
        locale: Option<&str>,
    ) -> anyhow::Result<()> {
        Self::send_rendered_email(
            pool,
            realm_id,
            to,
            EmailTemplateKind::SignupVerify,
            "",
            locale,
            Some(code),
        )
        .await
    }

    /// The render-and-dispatch pipeline every templated sender shares.
    async fn send_rendered_email(
        pool: &PgPool,
        realm_id: &str,
        to: &str,
        kind: EmailTemplateKind,
        action_url: &str,
        locale: Option<&str>,
        code: Option<&str>,
    ) -> anyhow::Result<()> {
        let message = Self::render_email(
            pool,
            realm_id,
            kind,
            action_url,
            locale.unwrap_or(DEFAULT_EMAIL_LOCALE),
            code,
            None,
        )
        .await?;
        Self::send_email(
            pool,
            realm_id,
            to,
            &message.subject,
            &message.text,
            &message.html,
        )
        .await
    }

    async fn render_email(
        pool: &PgPool,
        realm_id: &str,
        kind: EmailTemplateKind,
        action_url: &str,
        locale: &str,
        code: Option<&str>,
        welcome: Option<&WelcomeTemplateVars>,
    ) -> anyhow::Result<EmailTemplateContent> {
        // The welcome mail speaks for the platform, not the admin realm: the realm's seeded name
        // ("Admin") is an internal identifier, so the brand falls back straight to "Herald".
        let brand_name = if kind == EmailTemplateKind::Welcome {
            resolve_platform_brand(pool, realm_id).await?
        } else {
            resolve_realm_brand(pool, realm_id).await?
        };
        if kind == EmailTemplateKind::Welcome && welcome.is_none() {
            anyhow::bail!("welcome email rendered without welcome variables");
        }

        // Preserve explicit locale tags (e.g. `zh-TW`, `fr`) for DB template
        // lookup; only normalize when falling back to built-in defaults.
        let lookup_locale = {
            let trimmed = locale.trim();
            if trimmed.is_empty() {
                DEFAULT_EMAIL_LOCALE
            } else {
                trimmed
            }
        };
        let template =
            match EmailService::fetch_effective_template(pool, realm_id, kind, Some(lookup_locale))
                .await?
            {
                Some((content, _source)) => content,
                None => default_email_template(kind, resolve_email_locale(Some(lookup_locale))),
            };
        render_stored(&template, kind, &brand_name, action_url, code, welcome)
    }

    /// Five-level lookup levels 1-4 for (kind, Some(locale)); `locale = None` restricts to the
    /// language-neutral levels (tenant base → global base). `None` result means builtin —
    /// the caller falls back via `default_email_template` like the send path does.
    pub async fn fetch_effective_template(
        pool: &PgPool,
        realm_id: &str,
        kind: EmailTemplateKind,
        locale: Option<&str>,
    ) -> anyhow::Result<Option<(EmailTemplateContent, EmailTemplateSource)>> {
        let base_type = kind.as_str();
        let localized = locale.map(|l| format!("{base_type}:{}", canonical_locale_tag(l)));
        let row = fetch_effective_row(
            pool,
            realm_id,
            localized.as_deref().unwrap_or(base_type),
            base_type,
        )
        .await?;
        match row {
            Some((content_json, is_tenant_row)) => {
                let content = serde_json::from_str::<EmailTemplateContent>(&content_json).map_err(
                    |error| anyhow::anyhow!("invalid {} email template: {error}", kind.as_str()),
                )?;
                let source = if is_tenant_row {
                    EmailTemplateSource::Tenant
                } else {
                    EmailTemplateSource::Global
                };
                Ok(Some((content, source)))
            }
            None => Ok(None),
        }
    }

    /// Last-write-wins upsert of one tenant row (partial unique index conflict target).
    /// Returns the surviving row's `updated_at` as rfc3339 (read as UTC, like the list query)
    /// so callers need no read-back. `clock_timestamp()` (not `now()`) so a writer that
    /// waited on the row lock stamps its actual write time, keeping updatedAt monotone.
    pub async fn upsert_realm_email_template(
        pool: &PgPool,
        realm_id: &str,
        template_type: &str,
        content: &EmailTemplateContent,
    ) -> anyhow::Result<String> {
        let content_json = serde_json::to_string(content)?;
        let updated_at: chrono::DateTime<chrono::Utc> = sqlx::query_scalar(
            "INSERT INTO email_templates (realm_id, type, content) VALUES ($1, $2, $3)
             ON CONFLICT (realm_id, type) WHERE realm_id IS NOT NULL
             DO UPDATE SET content = EXCLUDED.content, updated_at = clock_timestamp()
             RETURNING updated_at AT TIME ZONE 'UTC'",
        )
        .bind(realm_id)
        .bind(template_type)
        .bind(content_json)
        .fetch_one(pool)
        .await?;
        Ok(updated_at.to_rfc3339())
    }

    /// Deletes only this realm's row; `false` when no such row.
    pub async fn delete_realm_email_template(
        pool: &PgPool,
        realm_id: &str,
        template_type: &str,
    ) -> anyhow::Result<bool> {
        let result = sqlx::query("DELETE FROM email_templates WHERE realm_id = $1 AND type = $2")
            .bind(realm_id)
            .bind(template_type)
            .execute(pool)
            .await?;
        Ok(result.rows_affected() > 0)
    }

    /// (type, updated_at as rfc3339) of every tenant row; the list endpoint expands slots
    /// and stamps `updatedAt` from this. `updated_at` is a plain timestamp, so it is read
    /// as UTC before formatting.
    pub async fn list_realm_email_template_rows(
        pool: &PgPool,
        realm_id: &str,
    ) -> anyhow::Result<Vec<(String, String)>> {
        let rows: Vec<(String, chrono::DateTime<chrono::Utc>)> = sqlx::query_as(
            "SELECT type, updated_at AT TIME ZONE 'UTC' FROM email_templates
             WHERE realm_id = $1
             ORDER BY updated_at DESC",
        )
        .bind(realm_id)
        .fetch_all(pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(template_type, updated_at)| (template_type, updated_at.to_rfc3339()))
            .collect())
    }

    /// Renders admin draft content with sample variables; no DB write, no send. Same
    /// `render_stored` treatment (validation, subject CR/LF scrub, html escaping) as a
    /// real send, so preview problems are exactly the send-time problems.
    pub async fn render_preview(
        pool: &PgPool,
        realm_id: &str,
        kind: EmailTemplateKind,
        content: &EmailTemplateContent,
        sample_action_url: &str,
        sample_code: &str,
    ) -> anyhow::Result<EmailTemplateContent> {
        let brand_name = resolve_realm_brand(pool, realm_id).await?;
        // Parameter pairing mirrors `send_rendered_email`: code kinds carry no action URL,
        // action kinds carry no code.
        let (action_url, code) = if kind.allows_code() {
            ("", Some(sample_code))
        } else {
            (sample_action_url, None)
        };
        render_stored(content, kind, &brand_name, action_url, code, None)
    }

    /// `Ok(None)` when no `config_type = 'email'` rows exist.
    async fn read_email_config(
        pool: &PgPool,
        realm_id: &str,
    ) -> anyhow::Result<Option<EmailConfig>> {
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT config_key, config_value FROM realm_config
             WHERE realm_id = $1 AND config_type = 'email'",
        )
        .bind(realm_id)
        .fetch_all(pool)
        .await?;

        if rows.is_empty() {
            return Ok(None);
        }

        let mut cfg = EmailConfig {
            provider: String::new(),
            from_address: String::new(),
            resend_api_key: None,
            base_url: None,
            smtp_host: None,
            smtp_port: None,
            smtp_username: None,
            smtp_password: None,
            smtp_encryption: None,
        };

        for (key, value) in rows {
            match key.as_str() {
                "provider" => cfg.provider = value,
                "from_address" => cfg.from_address = value,
                // Secret rows are sealed at rest — unseal on the way out; legacy plaintext passes through.
                "resend_api_key" => {
                    cfg.resend_api_key = Some(
                        herald_infra::secret_sealing::unseal_secret_or_passthrough(&value),
                    )
                }
                "base_url" => cfg.base_url = Some(value),
                "smtp_host" => cfg.smtp_host = Some(value),
                "smtp_port" => {
                    cfg.smtp_port = value.parse::<u16>().ok();
                }
                "smtp_username" => cfg.smtp_username = Some(value),
                "smtp_password" => {
                    cfg.smtp_password = Some(
                        herald_infra::secret_sealing::unseal_secret_or_passthrough(&value),
                    )
                }
                "smtp_encryption" => cfg.smtp_encryption = Some(value),
                _ => {}
            }
        }

        Ok(Some(cfg))
    }

    pub async fn is_email_configured(
        pool: &PgPool,
        realm_id: &str,
    ) -> anyhow::Result<EmailConfigStatus> {
        let cfg = Self::read_email_config(pool, realm_id).await?;

        let Some(cfg) = cfg else {
            return Ok(EmailConfigStatus {
                configured: false,
                provider: None,
                from_address: None,
                missing_fields: vec!["provider".to_string(), "from_address".to_string()],
            });
        };

        let provider_str = if cfg.provider.is_empty() {
            None
        } else {
            Some(cfg.provider.clone())
        };

        let from_address_str = if cfg.from_address.is_empty() {
            None
        } else {
            Some(cfg.from_address.clone())
        };

        let mut missing = Vec::new();

        if cfg.provider.is_empty() {
            missing.push("provider".to_string());
        }
        if cfg.from_address.is_empty() {
            missing.push("from_address".to_string());
        }

        match cfg.provider.as_str() {
            "resend" if cfg.resend_api_key.as_deref().unwrap_or("").is_empty() => {
                missing.push("resend_api_key".to_string());
            }
            "resend" => {}
            "smtp" => {
                if cfg.smtp_host.as_deref().unwrap_or("").is_empty() {
                    missing.push("smtp_host".to_string());
                }
                if cfg.smtp_port.is_none() {
                    missing.push("smtp_port".to_string());
                }
                if cfg.smtp_username.as_deref().unwrap_or("").is_empty() {
                    missing.push("smtp_username".to_string());
                }
                if cfg.smtp_password.as_deref().unwrap_or("").is_empty() {
                    missing.push("smtp_password".to_string());
                }
            }
            _ => {
                // A typo'd provider would otherwise report the realm as configured.
                missing.push("provider".to_string());
            }
        }

        let configured = missing.is_empty();

        Ok(EmailConfigStatus {
            configured,
            provider: provider_str,
            from_address: from_address_str,
            missing_fields: missing,
        })
    }

    /// Fail-open: silent `Ok(())` when email is not configured; `Err` on send failure.
    pub async fn send_email(
        pool: &PgPool,
        realm_id: &str,
        to: &str,
        subject: &str,
        text: &str,
        html: &str,
    ) -> anyhow::Result<()> {
        Self::send_email_with_reply_to(pool, realm_id, to, subject, text, html, None).await
    }

    /// Best-effort localized security notification sent to a user's email after an
    /// admin unbinds or rebinds their phone (US-SP-002). Uses built-in zh-CN/en copy
    /// without expanding the 5 tenant-customizable email template kinds.
    pub async fn send_admin_phone_changed_notice(
        pool: &PgPool,
        realm_id: &str,
        to: &str,
        kind: AdminPhoneChangeKind,
        masked_new_phone: Option<&str>,
        locale: Option<&str>,
    ) -> anyhow::Result<()> {
        let brand = resolve_realm_brand(pool, realm_id).await?;
        let msg = render_admin_phone_changed_notice(&brand, kind, masked_new_phone, locale);
        Self::send_email(pool, realm_id, to, &msg.subject, &msg.text, &msg.html).await
    }

    /// Same as [`Self::send_email`] plus an optional Reply-To header.
    pub async fn send_email_with_reply_to(
        pool: &PgPool,
        realm_id: &str,
        to: &str,
        subject: &str,
        text: &str,
        html: &str,
        reply_to: Option<&str>,
    ) -> anyhow::Result<()> {
        let cfg = Self::read_email_config(pool, realm_id).await?;

        let Some(cfg) = cfg else {
            return Ok(());
        };

        if cfg.provider.is_empty() || cfg.from_address.is_empty() {
            return Ok(());
        }

        let provider = cfg.build_provider()?;
        provider.send(to, subject, text, html, reply_to).await?;

        Ok(())
    }

    /// Post-signup welcome mail through the platform realm's channel + template store; Reply-To from
    /// `welcome_email/reply_to` (`None` = no header). Shares `send_email`'s fail-open semantics.
    pub async fn send_welcome_email(
        pool: &PgPool,
        platform_realm_id: &str,
        to: &str,
        ctx: &WelcomeEmailContext,
        locale: Option<&str>,
    ) -> anyhow::Result<()> {
        let reply_to = read_welcome_reply_to(pool, platform_realm_id).await?;
        let vars = WelcomeTemplateVars {
            realm_name: ctx.realm_name.clone(),
            realm_id: ctx.realm_id.clone(),
            contact_email: reply_to.as_deref().unwrap_or("").to_string(),
        };
        let message = Self::render_email(
            pool,
            platform_realm_id,
            EmailTemplateKind::Welcome,
            &ctx.console_url,
            locale.unwrap_or(DEFAULT_EMAIL_LOCALE),
            None,
            Some(&vars),
        )
        .await?;
        Self::send_email_with_reply_to(
            pool,
            platform_realm_id,
            to,
            &message.subject,
            &message.text,
            &message.html,
            reply_to.as_deref(),
        )
        .await
    }
}

/// Valid iff the SMTP transport can parse it into a mailbox — the same grammar the send path
/// applies, so a stored reply_to can never fail every later send.
pub fn is_smtp_parsable_address(value: &str) -> bool {
    value.parse::<lettre::message::Mailbox>().is_ok()
}

/// Enabled `welcome_email/reply_to` row; missing or blank yields `None` (mail goes out without the header).
async fn read_welcome_reply_to(pool: &PgPool, realm_id: &str) -> anyhow::Result<Option<String>> {
    let row: Option<(String,)> = sqlx::query_as(
        "SELECT config_value FROM realm_config
         WHERE realm_id = $1 AND config_type = 'welcome_email'
           AND config_key = 'reply_to' AND enabled = true",
    )
    .bind(realm_id)
    .fetch_optional(pool)
    .await?;
    Ok(row
        .map(|(value,)| value)
        .filter(|value| !value.trim().is_empty()))
}

/// White-label `brandName` when set and non-empty; `None` when missing/malformed/blank.
async fn read_white_label_brand(pool: &PgPool, realm_id: &str) -> anyhow::Result<Option<String>> {
    let config = sqlx::query_scalar::<_, String>(
        "SELECT config_value FROM realm_config
         WHERE realm_id = $1 AND config_type = 'white_label'
           AND config_key = 'settings' AND enabled = true",
    )
    .bind(realm_id)
    .fetch_optional(pool)
    .await?;
    Ok(config
        .as_deref()
        .and_then(|value| serde_json::from_str::<serde_json::Value>(value).ok())
        .and_then(|value| {
            value
                .get("brandName")
                .and_then(|name| name.as_str())
                .map(str::to_owned)
        })
        .filter(|name| !name.trim().is_empty()))
}

/// White-label `brandName` else "Herald"; skips the realm-name rung because the admin realm's
/// seeded name is an internal identifier, not a brand.
async fn resolve_platform_brand(pool: &PgPool, realm_id: &str) -> anyhow::Result<String> {
    Ok(read_white_label_brand(pool, realm_id)
        .await?
        .unwrap_or_else(|| "Herald".to_string()))
}

pub fn default_email_template(kind: EmailTemplateKind, locale: &str) -> EmailTemplateContent {
    if locale == ZH_CN_EMAIL_LOCALE {
        return match kind {
            EmailTemplateKind::LoginOtp => EmailTemplateContent {
                subject: "{{brand_name}} 登录验证码".to_string(),
                text: "{{brand_name}}\n\n您的登录验证码：{{code}}".to_string(),
                html: "<p>{{brand_name}}</p><p>您的登录验证码：<strong>{{code}}</strong></p>"
                    .to_string(),
            },
            EmailTemplateKind::SignupVerify => EmailTemplateContent {
                subject: "{{brand_name}} 注册验证码".to_string(),
                text: "{{brand_name}}\n\n您的注册验证码：{{code}}".to_string(),
                html: "<p>{{brand_name}}</p><p>您的注册验证码：<strong>{{code}}</strong></p>"
                    .to_string(),
            },
            EmailTemplateKind::VerifyEmail => {
                action_url_default("验证您的 {{brand_name}} 邮箱", "验证邮箱")
            }
            EmailTemplateKind::ResetPassword => {
                action_url_default("重置您的 {{brand_name}} 密码", "重置密码")
            }
            EmailTemplateKind::ChangeEmail => {
                action_url_default("确认更改您的 {{brand_name}} 邮箱", "确认更改邮箱")
            }
            EmailTemplateKind::EmailChanged => {
                action_url_default("您的 {{brand_name}} 账号邮箱已更改", "登录")
            }
            EmailTemplateKind::Welcome => EmailTemplateContent {
                subject: "欢迎使用 {{brand_name}} —— 您的租户 {{realm_name}} 已就绪".to_string(),
                text: "{{brand_name}}\n\n您的租户已就绪，以下是常用入口：\n\n- 租户：{{realm_name}} ({{realm_id}})\n- 管理控制台：{{action_url}}\n- 快速上手指南：https://www.fornetcode.com/en/docs/getting-started\n\n需要帮助？直接回复此邮件即可联系我们（{{contact_email}}），我们会阅读每一封来信。".to_string(),
                html: "<p>{{brand_name}}</p><p>您的租户已就绪，以下是常用入口：</p><ul><li>租户：{{realm_name}} ({{realm_id}})</li><li>管理控制台：<a href=\"{{action_url}}\">打开管理控制台</a></li><li>快速上手指南：<a href=\"https://www.fornetcode.com/en/docs/getting-started\">快速上手</a></li></ul><p>需要帮助？直接回复此邮件即可联系我们（{{contact_email}}），我们会阅读每一封来信。</p>".to_string(),
            },
        };
    }
    match kind {
        EmailTemplateKind::LoginOtp => EmailTemplateContent {
            subject: "{{brand_name}} login verification code".to_string(),
            text: "{{brand_name}}\n\nYour login verification code: {{code}}".to_string(),
            html: "<p>{{brand_name}}</p><p>Your login verification code: <strong>{{code}}</strong></p>".to_string(),
        },
        EmailTemplateKind::SignupVerify => EmailTemplateContent {
            subject: "{{brand_name}} signup verification code".to_string(),
            text: "{{brand_name}}\n\nYour signup verification code: {{code}}".to_string(),
            html: "<p>{{brand_name}}</p><p>Your signup verification code: <strong>{{code}}</strong></p>".to_string(),
        },
        EmailTemplateKind::VerifyEmail => action_url_default(
            "Verify your email for {{brand_name}}",
            "Verify email",
        ),
        EmailTemplateKind::ResetPassword => action_url_default(
            "Reset your {{brand_name}} password",
            "Reset password",
        ),
        EmailTemplateKind::ChangeEmail => action_url_default(
            "Confirm your email change for {{brand_name}}",
            "Confirm email change",
        ),
        EmailTemplateKind::EmailChanged => action_url_default(
            "Your {{brand_name}} account email has been changed",
            "Sign in",
        ),
        EmailTemplateKind::Welcome => EmailTemplateContent {
            subject: "Welcome to {{brand_name}} — your realm {{realm_name}} is ready".to_string(),
            text: "{{brand_name}}\n\nYour realm is ready. Here is everything in one place:\n\n- Realm: {{realm_name}} ({{realm_id}})\n- Admin console: {{action_url}}\n- Quick start guide: https://www.fornetcode.com/en/docs/getting-started\n\nNeed a hand? Just reply to this email — it goes straight to us ({{contact_email}}). We read every message.".to_string(),
            html: "<p>{{brand_name}}</p><p>Your realm is ready. Here is everything in one place:</p><ul><li>Realm: {{realm_name}} ({{realm_id}})</li><li>Admin console: <a href=\"{{action_url}}\">Open your admin console</a></li><li>Quick start guide: <a href=\"https://www.fornetcode.com/en/docs/getting-started\">Getting started</a></li></ul><p>Need a hand? Just reply to this email — it goes straight to us ({{contact_email}}). We read every message.</p>".to_string(),
        },
    }
}

fn action_url_default(subject: &str, action: &str) -> EmailTemplateContent {
    EmailTemplateContent {
        subject: subject.to_string(),
        text: format!("{{{{brand_name}}}}\n\n{action}: {{{{action_url}}}}"),
        html: format!(
            "<p>{{{{brand_name}}}}</p><p><a href=\"{{{{action_url}}}}\">{action}</a></p>"
        ),
    }
}

/// Variable-legality check shared by the send path and the admin save/preview validation.
pub fn validate_template_variables(template: &str, kind: EmailTemplateKind) -> anyhow::Result<()> {
    let mut remainder = template;
    while let Some(start) = remainder.find("{{") {
        let after = remainder
            .get(start.saturating_add(2)..)
            .expect("find(\"{{\") keeps start+2 in bounds");
        let end = after
            .find("}}")
            .ok_or_else(|| anyhow::anyhow!("unclosed email template variable"))?;
        let variable = after[..end].trim();
        let legal = match variable {
            "brand_name" | "action_url" => true,
            "code" => kind.allows_code(),
            // Welcome-only variables: other kinds fail loud instead of rendering empty.
            "realm_name" | "realm_id" | "contact_email" => kind == EmailTemplateKind::Welcome,
            _ => false,
        };
        if !legal {
            anyhow::bail!("unsupported email template variable: {variable}");
        }
        remainder = after
            .get(end.saturating_add(2)..)
            .expect("find(\"}}\") keeps end+2 in bounds");
    }
    Ok(())
}

// The single five-level lookup row for a (localized, base) type pair, shared verbatim by
// the send path and the admin effective-source computation.
async fn fetch_effective_row(
    pool: &PgPool,
    realm_id: &str,
    localized_type: &str,
    base_type: &str,
) -> anyhow::Result<Option<(String, bool)>> {
    let row = sqlx::query_as::<_, (String, bool)>(
        "SELECT content, COALESCE(realm_id = $1, false) FROM email_templates
         WHERE (realm_id = $1 OR realm_id IS NULL) AND type IN ($2, $3)
         ORDER BY COALESCE(realm_id = $1, false) DESC,
                  (type = $2) DESC,
                  updated_at DESC
         LIMIT 1",
    )
    .bind(realm_id)
    .bind(localized_type)
    .bind(base_type)
    .fetch_optional(pool)
    .await?;
    Ok(row)
}

fn render_stored(
    template: &EmailTemplateContent,
    kind: EmailTemplateKind,
    brand_name: &str,
    action_url: &str,
    code: Option<&str>,
    welcome: Option<&WelcomeTemplateVars>,
) -> anyhow::Result<EmailTemplateContent> {
    let code = code.unwrap_or("");
    validate_template_variables(&template.subject, kind)?;
    validate_template_variables(&template.text, kind)?;
    validate_template_variables(&template.html, kind)?;

    // Subject scrubs CR/LF (header injection), html escapes markup; text renders values raw.
    let subject_welcome = map_welcome_vars(welcome, |value| value.replace(['\r', '\n'], " "));
    let html_welcome = map_welcome_vars(welcome, escape_html);

    let subject_brand = brand_name.replace(['\r', '\n'], " ");
    let subject = render_template(
        &template.subject,
        &subject_brand,
        action_url,
        code,
        subject_welcome.as_ref(),
    );
    let text = render_template(&template.text, brand_name, action_url, code, welcome);
    let html = render_template(
        &template.html,
        &escape_html(brand_name),
        &escape_html(action_url),
        &escape_html(code),
        html_welcome.as_ref(),
    );
    Ok(EmailTemplateContent {
        subject,
        text,
        html,
    })
}

/// White-label `brandName` when set, else the realm's `name`, else "Herald". Shared source of
/// truth for the templated renderer and the email-OTP sender (api-auth).
pub async fn resolve_realm_brand(pool: &PgPool, realm_id: &str) -> anyhow::Result<String> {
    let realm_name = sqlx::query_scalar::<_, String>("SELECT name FROM realm WHERE id = $1")
        .bind(realm_id)
        .fetch_optional(pool)
        .await?
        .unwrap_or_else(|| "Herald".to_string());
    Ok(read_white_label_brand(pool, realm_id)
        .await?
        .unwrap_or(realm_name))
}

fn render_template(
    template: &str,
    brand_name: &str,
    action_url: &str,
    code: &str,
    welcome: Option<&WelcomeTemplateVars>,
) -> String {
    let mut output = String::with_capacity(template.len());
    let mut remainder = template;
    while let Some(start) = remainder.find("{{") {
        output.push_str(&remainder[..start]);
        let after = remainder
            .get(start.saturating_add(2)..)
            .expect("find(\"{{\") keeps start+2 in bounds");
        let Some(end) = after.find("}}") else {
            output.push_str(&remainder[start..]);
            return output;
        };
        output.push_str(match after[..end].trim() {
            "brand_name" => brand_name,
            "action_url" => action_url,
            "code" => code,
            "realm_name" => welcome.map(|w| w.realm_name.as_str()).unwrap_or(""),
            "realm_id" => welcome.map(|w| w.realm_id.as_str()).unwrap_or(""),
            "contact_email" => welcome.map(|w| w.contact_email.as_str()).unwrap_or(""),
            _ => "",
        });
        remainder = after
            .get(end.saturating_add(2)..)
            .expect("find(\"}}\") keeps end+2 in bounds");
    }
    output.push_str(remainder);
    output
}

fn escape_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

#[cfg(test)]
mod template_tests {
    use super::*;

    #[test]
    fn render_template_supports_whitespace_without_leaking_template_syntax() {
        let rendered = render_template(
            "{{  brand_name }}: {{ action_url }}",
            "Acme",
            "https://example.test/action",
            "",
            None,
        );
        assert_eq!(rendered, "Acme: https://example.test/action");
    }

    #[test]
    fn validate_template_rejects_unknown_and_unclosed_variables() {
        assert!(
            validate_template_variables("{{user_email}}", EmailTemplateKind::VerifyEmail).is_err()
        );
        assert!(
            validate_template_variables("{{brand_name", EmailTemplateKind::VerifyEmail).is_err()
        );
        // {{code}} is legal only for the code-carrying kinds.
        assert!(
            validate_template_variables("{{code}}", EmailTemplateKind::LoginOtp).is_ok(),
            "login_otp templates may use the code variable"
        );
        assert!(
            validate_template_variables("{{code}}", EmailTemplateKind::VerifyEmail).is_err(),
            "action-URL templates must not use the code variable"
        );
    }

    /// WHY: US-SP-002 — admin phone-change notices must localize from the target user's
    /// locale, strip CR/LF from headers, escape HTML in brand/masked phone, and never expose raw phones.
    #[test]
    fn admin_phone_changed_notice_renders_localized_and_escapes_html() {
        let zh_unbind = render_admin_phone_changed_notice(
            "Acme <Corp>\r\nInjected",
            AdminPhoneChangeKind::Unbound,
            None,
            Some("zh-CN"),
        );
        assert!(!zh_unbind.subject.contains('\r'));
        assert!(!zh_unbind.subject.contains('\n'));
        assert!(zh_unbind.subject.contains("解绑"));
        assert!(zh_unbind.html.contains("Acme &lt;Corp&gt;Injected"));
        assert!(!zh_unbind.html.contains("<Corp>"));

        let en_rebind = render_admin_phone_changed_notice(
            "Herald & Co",
            AdminPhoneChangeKind::Rebound,
            Some("138****8000"),
            Some("en-US"),
        );
        assert!(en_rebind.subject.contains("updated"));
        assert!(en_rebind.text.contains("138****8000"));
        assert!(en_rebind.html.contains("Herald &amp; Co"));
        assert!(en_rebind.html.contains("138****8000"));

        let fallback_rebind = render_admin_phone_changed_notice(
            "Herald",
            AdminPhoneChangeKind::Rebound,
            Some("212****1234"),
            None,
        );
        assert!(fallback_rebind.subject.contains("updated"));
        assert!(fallback_rebind.text.contains("212****1234"));
    }

    #[test]
    fn html_variables_are_escaped_before_rendering() {
        let template = default_email_template(EmailTemplateKind::VerifyEmail, DEFAULT_EMAIL_LOCALE);
        let rendered = render_template(
            &template.html,
            &escape_html("<Acme & Co>"),
            &escape_html("https://example.test/?a=1&b=2"),
            "",
            None,
        );
        assert!(rendered.contains("&lt;Acme &amp; Co&gt;"));
        assert!(rendered.contains("a=1&amp;b=2"));
        assert!(!rendered.contains("<Acme"));
    }

    #[test]
    fn every_builtin_template_uses_brand_and_action_url() {
        for kind in [
            EmailTemplateKind::VerifyEmail,
            EmailTemplateKind::ResetPassword,
            EmailTemplateKind::ChangeEmail,
            EmailTemplateKind::EmailChanged,
        ] {
            let template = default_email_template(kind, DEFAULT_EMAIL_LOCALE);
            assert!(template.subject.contains("{{brand_name}}"));
            assert!(template.text.contains("{{brand_name}}"));
            assert!(template.text.contains("{{action_url}}"));
            assert!(template.html.contains("{{brand_name}}"));
            assert!(template.html.contains("{{action_url}}"));
            validate_template_variables(&template.subject, kind).unwrap();
            validate_template_variables(&template.text, kind).unwrap();
            validate_template_variables(&template.html, kind).unwrap();
        }
    }

    #[test]
    fn login_otp_default_template_is_english_and_code_variable_only() {
        let template = default_email_template(EmailTemplateKind::LoginOtp, DEFAULT_EMAIL_LOCALE);
        assert!(template.subject.contains("{{brand_name}}"));
        assert!(template.text.contains("{{code}}"));
        assert!(template.html.contains("{{code}}"));
        assert!(!template.text.contains("{{action_url}}"));
        validate_template_variables(&template.subject, EmailTemplateKind::LoginOtp).unwrap();
        validate_template_variables(&template.text, EmailTemplateKind::LoginOtp).unwrap();
        validate_template_variables(&template.html, EmailTemplateKind::LoginOtp).unwrap();
        let rendered = render_template(
            &template.html,
            &escape_html("Acme"),
            "",
            &escape_html("654321"),
            None,
        );
        assert!(rendered.contains("654321"));
    }

    #[test]
    fn signup_verify_default_template_is_english_and_code_variable_only() {
        // A regression to the action-URL family would fail {{code}} validation or render the
        // code empty, silently breaking the whole signup gate.
        let template =
            default_email_template(EmailTemplateKind::SignupVerify, DEFAULT_EMAIL_LOCALE);
        assert!(template.subject.contains("{{brand_name}}"));
        assert!(template.text.contains("{{code}}"));
        assert!(template.html.contains("{{code}}"));
        assert!(!template.text.contains("{{action_url}}"));
        validate_template_variables(&template.subject, EmailTemplateKind::SignupVerify).unwrap();
        validate_template_variables(&template.text, EmailTemplateKind::SignupVerify).unwrap();
        validate_template_variables(&template.html, EmailTemplateKind::SignupVerify).unwrap();
        let rendered = render_template(
            &template.html,
            &escape_html("Acme"),
            "",
            &escape_html("765432"),
            None,
        );
        assert!(rendered.contains("765432"));
        assert!(
            validate_template_variables("{{code}}", EmailTemplateKind::SignupVerify).is_ok(),
            "signup_verify templates may use the code variable"
        );
    }

    #[tokio::test]
    async fn database_fallback_prefers_realm_locale_and_never_crosses_realms() {
        let (handle, pool, _sea) = herald_test_db::create_isolated_schema_database(2).await;
        let realm_a = "email-template-realm-a";
        let realm_b = "email-template-realm-b";
        for (id, name) in [(realm_a, "Realm A"), (realm_b, "Realm B")] {
            sqlx::query("INSERT INTO realm (id, name) VALUES ($1, $2)")
                .bind(id)
                .bind(name)
                .execute(&pool)
                .await
                .unwrap();
        }
        sqlx::query(
            "INSERT INTO realm_config
             (realm_id, config_type, config_key, config_value, enabled)
             VALUES ($1, 'white_label', 'settings', $2, true)",
        )
        .bind(realm_a)
        .bind(r#"{"brandName":"Brand A"}"#)
        .execute(&pool)
        .await
        .unwrap();

        let content = |subject: &str| {
            serde_json::json!({
                "subject": subject,
                "text": "{{brand_name}} {{action_url}}",
                "html": "<p>{{brand_name}}</p><a href=\"{{action_url}}\">go</a>"
            })
            .to_string()
        };
        for (realm_id, template_type, subject) in [
            (None, "verify_email:zh-CN", "global localized"),
            (Some(realm_a), "verify_email", "realm default"),
            (Some(realm_a), "verify_email:zh-CN", "realm localized"),
        ] {
            sqlx::query(
                "INSERT INTO email_templates (realm_id, type, content) VALUES ($1, $2, $3)",
            )
            .bind(realm_id)
            .bind(template_type)
            .bind(content(subject))
            .execute(&pool)
            .await
            .unwrap();
        }

        let realm_message = EmailService::render_email(
            &pool,
            realm_a,
            EmailTemplateKind::VerifyEmail,
            "https://example.test/a?x=1&y=2",
            "zh-CN",
            None,
            None,
        )
        .await
        .unwrap();
        assert_eq!(realm_message.subject, "realm localized");
        assert!(realm_message.text.contains("Brand A"));
        assert!(realm_message.html.contains("x=1&amp;y=2"));

        let other_message = EmailService::render_email(
            &pool,
            realm_b,
            EmailTemplateKind::VerifyEmail,
            "https://example.test/b",
            "zh-CN",
            None,
            None,
        )
        .await
        .unwrap();
        assert_eq!(other_message.subject, "global localized");
        assert!(other_message.text.contains("Realm B"));
        assert!(!other_message.text.contains("Brand A"));

        handle.teardown().await;
    }

    #[test]
    fn welcome_default_template_is_english_with_welcome_variables_only() {
        // A regression to the action-URL family would drop realm/contact content; a stray
        // {{code}} would fail validation and kill the send.
        let template = default_email_template(EmailTemplateKind::Welcome, DEFAULT_EMAIL_LOCALE);
        for body in [&template.subject, &template.text, &template.html] {
            assert!(!body.contains("{{code}}"));
        }
        for body in [&template.text, &template.html] {
            for variable in [
                "{{brand_name}}",
                "{{action_url}}",
                "{{realm_name}}",
                "{{realm_id}}",
                "{{contact_email}}",
            ] {
                assert!(
                    body.contains(variable),
                    "welcome template missing {variable}"
                );
            }
        }
        // The subject stays a one-line mail header: no URL payload.
        assert!(template.subject.contains("{{brand_name}}"));
        assert!(template.subject.contains("{{realm_name}}"));
        assert!(!template.subject.contains("{{action_url}}"));
        assert!(
            template
                .text
                .contains("https://www.fornetcode.com/en/docs/getting-started")
        );
        assert!(
            template
                .html
                .contains("https://www.fornetcode.com/en/docs/getting-started")
        );
        validate_template_variables(&template.subject, EmailTemplateKind::Welcome).unwrap();
        validate_template_variables(&template.text, EmailTemplateKind::Welcome).unwrap();
        validate_template_variables(&template.html, EmailTemplateKind::Welcome).unwrap();
    }

    #[test]
    fn welcome_variables_are_illegal_outside_the_welcome_kind() {
        // Welcome-only variables must fail loud for every other kind.
        for kind in [
            EmailTemplateKind::VerifyEmail,
            EmailTemplateKind::ResetPassword,
            EmailTemplateKind::ChangeEmail,
            EmailTemplateKind::EmailChanged,
            EmailTemplateKind::LoginOtp,
            EmailTemplateKind::SignupVerify,
        ] {
            assert!(
                validate_template_variables("{{realm_name}}", kind).is_err(),
                "{kind:?} templates must not accept welcome variables"
            );
            assert!(validate_template_variables("{{contact_email}}", kind).is_err());
        }
        assert!(validate_template_variables("{{realm_id}}", EmailTemplateKind::Welcome).is_ok());
    }

    #[tokio::test]
    async fn welcome_render_prefers_stored_template_and_neutralizes_injection() {
        // realm_name is raw user input: CR/LF would inject mail headers, <script> would ride into
        // the reader's client; the stored template must win over the builtin default.
        let (handle, pool, _sea) = herald_test_db::create_isolated_schema_database(1).await;
        let realm_id = "email-welcome-realm";
        sqlx::query(
            "INSERT INTO email_templates (realm_id, type, content) VALUES ($1, 'welcome', $2)",
        )
        .bind(realm_id)
        .bind(
            serde_json::json!({
                "subject": "Stored {{brand_name}} mail for {{realm_name}}",
                "text": "Realm {{realm_name}} ({{realm_id}}) reply to {{contact_email}}",
                "html": "<p>{{realm_name}}</p><a href=\"{{action_url}}\">console</a><p>{{contact_email}}</p>"
            })
            .to_string(),
        )
        .execute(&pool)
        .await
        .unwrap();

        let vars = WelcomeTemplateVars {
            realm_name: "Evil\r\nBcc: victim@example.test<script>".to_string(),
            realm_id: "realm-123".to_string(),
            contact_email: "operator@example.test".to_string(),
        };
        let message = EmailService::render_email(
            &pool,
            realm_id,
            EmailTemplateKind::Welcome,
            "https://console.example.test/manage",
            "en",
            None,
            Some(&vars),
        )
        .await
        .unwrap();

        assert!(
            message.subject.contains("Stored"),
            "stored template must win"
        );
        assert!(!message.subject.contains('\r'));
        assert!(!message.subject.contains('\n'));
        // Each CR and LF becomes its own space, so the header line stays unfoldable.
        assert!(
            message
                .subject
                .contains("Evil  Bcc: victim@example.test<script>")
        );
        assert!(message.html.contains("&lt;script&gt;"));
        assert!(!message.html.contains("<script>"));
        assert!(
            message
                .text
                .contains("Evil\r\nBcc: victim@example.test<script>")
        );
        assert!(message.text.contains("operator@example.test"));

        handle.teardown().await;
    }

    #[tokio::test]
    async fn welcome_reply_to_reads_only_enabled_nonblank_rows() {
        // An absent or disabled row must drop the header, not send to a stale address.
        let (handle, pool, _sea) = herald_test_db::create_isolated_schema_database(1).await;
        let realm_id = "email-welcome-realm";

        assert!(
            read_welcome_reply_to(&pool, realm_id)
                .await
                .unwrap()
                .is_none()
        );

        sqlx::query(
            "INSERT INTO realm_config (realm_id, config_type, config_key, config_value, enabled)
             VALUES ($1, 'welcome_email', 'reply_to', 'operator@example.test', false)",
        )
        .bind(realm_id)
        .execute(&pool)
        .await
        .unwrap();
        assert!(
            read_welcome_reply_to(&pool, realm_id)
                .await
                .unwrap()
                .is_none()
        );

        sqlx::query("UPDATE realm_config SET enabled = true WHERE realm_id = $1")
            .bind(realm_id)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            read_welcome_reply_to(&pool, realm_id).await.unwrap(),
            Some("operator@example.test".to_string())
        );

        handle.teardown().await;
    }

    #[tokio::test]
    async fn welcome_send_gates_follow_email_config_fail_open_and_real_send_attempt() {
        // No config rows = silent Ok; a refused-port config must surface as Err, proving the send
        // attempt happened (offline deterministic).
        let (handle, pool, _sea) = herald_test_db::create_isolated_schema_database(1).await;
        let realm_id = "email-welcome-realm";
        let ctx = WelcomeEmailContext {
            realm_name: "Acme".to_string(),
            realm_id: "acme".to_string(),
            console_url: "https://console.example.test/manage".to_string(),
        };

        EmailService::send_welcome_email(&pool, realm_id, "admin@example.test", &ctx, None)
            .await
            .unwrap();

        for (key, value) in [
            ("provider", "smtp"),
            ("from_address", "platform@example.test"),
            ("smtp_host", "127.0.0.1"),
            ("smtp_port", "9"),
            ("smtp_username", "user"),
            ("smtp_password", "pass"),
        ] {
            sqlx::query(
                "INSERT INTO realm_config (realm_id, config_type, config_key, config_value, enabled)
                 VALUES ($1, 'email', $2, $3, true)",
            )
            .bind(realm_id)
            .bind(key)
            .bind(value)
            .execute(&pool)
            .await
            .unwrap();
        }
        sqlx::query(
            "INSERT INTO realm_config (realm_id, config_type, config_key, config_value, enabled)
             VALUES ($1, 'welcome_email', 'reply_to', 'operator@example.test', true)",
        )
        .bind(realm_id)
        .execute(&pool)
        .await
        .unwrap();

        assert!(
            EmailService::send_welcome_email(&pool, realm_id, "admin@example.test", &ctx, None)
                .await
                .is_err(),
            "an unreachable SMTP channel must surface as Err, proving the send attempt happened"
        );

        handle.teardown().await;
    }

    #[test]
    fn resolve_email_locale_handles_case_weights_exclusions_and_fallbacks() {
        assert_eq!(resolve_email_locale(None), "en");
        assert_eq!(resolve_email_locale(Some("")), "en");
        assert_eq!(resolve_email_locale(Some("   ")), "en");

        assert_eq!(resolve_email_locale(Some("zh")), "zh-CN");
        assert_eq!(resolve_email_locale(Some("ZH-cn")), "zh-CN");
        assert_eq!(resolve_email_locale(Some("zh-Hans")), "zh-CN");
        assert_eq!(resolve_email_locale(Some("zh-Hans-CN")), "zh-CN");
        assert_eq!(
            resolve_email_locale(Some("zh-Hans-CN,en-CN;q=0.8")),
            "zh-CN"
        );
        assert_eq!(resolve_email_locale(Some("zh-SG")), "zh-CN");
        assert_eq!(resolve_email_locale(Some("en")), "en");
        assert_eq!(resolve_email_locale(Some("en-US")), "en");
        assert_eq!(resolve_email_locale(Some("EN-gb")), "en");

        assert_eq!(resolve_email_locale(Some("zh;q=0.5,en;q=0.9")), "en");
        assert_eq!(resolve_email_locale(Some("en;q=0.5,zh-CN;q=0.9")), "zh-CN");
        assert_eq!(resolve_email_locale(Some("en-US;q=0.9,zh-CN;q=0.9")), "en");
        assert_eq!(
            resolve_email_locale(Some("zh-CN;q=0.9,en-US;q=0.9")),
            "zh-CN"
        );

        assert_eq!(resolve_email_locale(Some("zh-CN;q=0,en;q=0.5")), "en");
        assert_eq!(resolve_email_locale(Some("zh-CN;q=0")), "en");
        assert_eq!(resolve_email_locale(Some("*,zh-CN;q=0.8")), "zh-CN");
        assert_eq!(
            resolve_email_locale(Some("zh-TW,zh-HK,zh-Hant,zh-MO")),
            "en"
        );
        // Traditional Chinese suppresses lower/equal-q bare `zh`, not explicit Simplified or excluded Traditional.
        assert_eq!(resolve_email_locale(Some("zh-TW,zh;q=0.9")), "en");
        assert_eq!(resolve_email_locale(Some("zh-TW,zh;q=0.9,en;q=0.8")), "en");
        assert_eq!(resolve_email_locale(Some("zh-Hant,zh;q=0.9")), "en");
        assert_eq!(
            resolve_email_locale(Some("zh-TW;q=0.5,zh-CN;q=0.9")),
            "zh-CN"
        );
        assert_eq!(resolve_email_locale(Some("zh-TW;q=0,zh;q=0.9")), "zh-CN");
        assert_eq!(
            resolve_email_locale(Some("fr-FR,de;q=0.8,zh-Hans;q=0.3")),
            "zh-CN"
        );

        assert_eq!(resolve_email_locale(Some("zh-CN;q=1.5,en;q=0.5")), "en");
        assert_eq!(resolve_email_locale(Some("zh-CN;q=-0.1,en;q=0.5")), "en");
        assert_eq!(resolve_email_locale(Some("zh-CN;q=NaN,en;q=0.5")), "en");
        assert_eq!(resolve_email_locale(Some("zh-CN;q=abc")), "en");
    }

    #[test]
    fn every_zh_cn_builtin_template_is_localized_and_passes_variable_validation() {
        let welcome = WelcomeTemplateVars {
            realm_name: "测试租户\r\n<script>".to_string(),
            realm_id: "acme".to_string(),
            contact_email: "ops@example.test".to_string(),
        };
        for kind in [
            EmailTemplateKind::LoginOtp,
            EmailTemplateKind::SignupVerify,
            EmailTemplateKind::VerifyEmail,
            EmailTemplateKind::ResetPassword,
            EmailTemplateKind::ChangeEmail,
            EmailTemplateKind::EmailChanged,
            EmailTemplateKind::Welcome,
        ] {
            let tpl = default_email_template(kind, ZH_CN_EMAIL_LOCALE);
            validate_template_variables(&tpl.subject, kind).unwrap();
            validate_template_variables(&tpl.text, kind).unwrap();
            validate_template_variables(&tpl.html, kind).unwrap();

            assert!(tpl.subject.contains("{{brand_name}}"));
            assert!(
                !tpl.subject.is_ascii() && !tpl.text.is_ascii() && !tpl.html.is_ascii(),
                "{kind:?} zh-CN template must contain localized Chinese copy in all parts"
            );

            let subject = render_template(
                &tpl.subject,
                &"品牌\r\nBcc".replace(['\r', '\n'], " "),
                "https://example.test/a?x=1&y=2",
                "123456",
                Some(&welcome)
                    .map(|w| WelcomeTemplateVars {
                        realm_name: w.realm_name.replace(['\r', '\n'], " "),
                        realm_id: w.realm_id.clone(),
                        contact_email: w.contact_email.clone(),
                    })
                    .as_ref(),
            );
            assert!(!subject.contains('\r') && !subject.contains('\n'));

            let html = render_template(
                &tpl.html,
                &escape_html("<品牌 & Co>"),
                &escape_html("https://example.test/a?x=1&y=2"),
                &escape_html("123456"),
                Some(&welcome)
                    .map(|w| WelcomeTemplateVars {
                        realm_name: escape_html(&w.realm_name),
                        realm_id: escape_html(&w.realm_id),
                        contact_email: escape_html(&w.contact_email),
                    })
                    .as_ref(),
            );
            assert!(html.contains("&lt;品牌 &amp; Co&gt;"));
            if kind == EmailTemplateKind::Welcome {
                assert!(html.contains("&lt;script&gt;"));
                assert!(!html.contains("<script>"));
                assert!(html.contains("ops@example.test"));
            }
        }
    }

    #[tokio::test]
    async fn database_template_lookup_follows_five_level_priority() {
        let (handle, pool, _sea) = herald_test_db::create_isolated_schema_database(1).await;
        let realm_id = "priority-realm";
        sqlx::query("INSERT INTO realm (id, name) VALUES ($1, 'Priority Realm')")
            .bind(realm_id)
            .execute(&pool)
            .await
            .unwrap();

        let content = |subject: &str| {
            serde_json::json!({
                "subject": subject,
                "text": "{{brand_name}} {{action_url}}",
                "html": "<p>{{brand_name}}</p><a href=\"{{action_url}}\">go</a>"
            })
            .to_string()
        };

        // Level 5: no stored rows -> builtin zh-CN when requested, builtin en otherwise.
        let zh_builtin = EmailService::render_email(
            &pool,
            realm_id,
            EmailTemplateKind::VerifyEmail,
            "https://example.test/v",
            "zh",
            None,
            None,
        )
        .await
        .unwrap();
        assert!(zh_builtin.subject.contains("验证"));

        let en_builtin = EmailService::render_email(
            &pool,
            realm_id,
            EmailTemplateKind::VerifyEmail,
            "https://example.test/v",
            "fr-FR",
            None,
            None,
        )
        .await
        .unwrap();
        assert!(en_builtin.subject.contains("Verify your email"));

        // Level 4: global default beats builtin zh-CN.
        sqlx::query(
            "INSERT INTO email_templates (realm_id, type, content) VALUES (NULL, 'verify_email', $1)",
        )
        .bind(content("global-default"))
        .execute(&pool)
        .await
        .unwrap();
        let msg = EmailService::render_email(
            &pool,
            realm_id,
            EmailTemplateKind::VerifyEmail,
            "https://example.test/v",
            "zh-CN",
            None,
            None,
        )
        .await
        .unwrap();
        assert_eq!(msg.subject, "global-default");

        // Level 3: global localized beats global default.
        sqlx::query(
            "INSERT INTO email_templates (realm_id, type, content) VALUES (NULL, 'verify_email:zh-CN', $1)",
        )
        .bind(content("global-zh"))
        .execute(&pool)
        .await
        .unwrap();
        let msg = EmailService::render_email(
            &pool,
            realm_id,
            EmailTemplateKind::VerifyEmail,
            "https://example.test/v",
            "zh-CN",
            None,
            None,
        )
        .await
        .unwrap();
        assert_eq!(msg.subject, "global-zh");

        // Level 2: realm default beats global localized.
        sqlx::query(
            "INSERT INTO email_templates (realm_id, type, content) VALUES ($1, 'verify_email', $2)",
        )
        .bind(realm_id)
        .bind(content("realm-default"))
        .execute(&pool)
        .await
        .unwrap();
        let msg = EmailService::render_email(
            &pool,
            realm_id,
            EmailTemplateKind::VerifyEmail,
            "https://example.test/v",
            "zh-CN",
            None,
            None,
        )
        .await
        .unwrap();
        assert_eq!(msg.subject, "realm-default");

        // Level 1: realm localized beats realm default.
        sqlx::query(
            "INSERT INTO email_templates (realm_id, type, content) VALUES ($1, 'verify_email:zh-CN', $2)",
        )
        .bind(realm_id)
        .bind(content("realm-zh"))
        .execute(&pool)
        .await
        .unwrap();
        let msg = EmailService::render_email(
            &pool,
            realm_id,
            EmailTemplateKind::VerifyEmail,
            "https://example.test/v",
            "zh-CN",
            None,
            None,
        )
        .await
        .unwrap();
        assert_eq!(msg.subject, "realm-zh");

        handle.teardown().await;
    }

    #[test]
    fn template_type_from_type_str_parses_and_rejects() {
        assert_eq!(
            EmailTemplateKind::from_type_str("verify_email"),
            Some((EmailTemplateKind::VerifyEmail, None))
        );
        assert_eq!(
            EmailTemplateKind::from_type_str("verify_email:zh-CN"),
            Some((EmailTemplateKind::VerifyEmail, Some("zh-CN")))
        );
        // Unknown kinds, empty locale segments and case mismatches are unparseable dirty
        // rows: the admin surface must skip them, not guess.
        assert_eq!(EmailTemplateKind::from_type_str("foo"), None);
        assert_eq!(EmailTemplateKind::from_type_str("verify_email:"), None);
        assert_eq!(EmailTemplateKind::from_type_str("SignupVerify"), None);
    }

    #[tokio::test]
    async fn admin_upsert_replaces_existing_row_last_write_wins() {
        // Two admins saving the same slot concurrently resolve to the later write;
        // no merge, no duplicate rows.
        let (handle, pool, _sea) = herald_test_db::create_isolated_schema_database(1).await;
        let realm_id = "admin-upsert-realm";

        let content = |subject: &str| EmailTemplateContent {
            subject: subject.to_string(),
            text: "{{brand_name}}\n\nYour login verification code: {{code}}".to_string(),
            html: "<p>{{brand_name}}</p><p>{{code}}</p>".to_string(),
        };
        EmailService::upsert_realm_email_template(
            &pool,
            realm_id,
            "login_otp:zh-CN",
            &content("first"),
        )
        .await
        .unwrap();
        EmailService::upsert_realm_email_template(
            &pool,
            realm_id,
            "login_otp:zh-CN",
            &content("second"),
        )
        .await
        .unwrap();

        let row_count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM email_templates WHERE realm_id = $1")
                .bind(realm_id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(row_count, 1, "upsert must replace, not duplicate the row");
        let (effective, source) = EmailService::fetch_effective_template(
            &pool,
            realm_id,
            EmailTemplateKind::LoginOtp,
            Some("zh-CN"),
        )
        .await
        .unwrap()
        .expect("row must be readable through the effective-template lookup");
        assert_eq!(effective.subject, "second");
        assert_eq!(source, EmailTemplateSource::Tenant);

        handle.teardown().await;
    }

    #[tokio::test]
    async fn upserted_admin_template_is_what_render_email_sends() {
        // The admin write path and the send path must consume the same row with the same
        // storage shape — a serialized-JSON mismatch would silently send the old template.
        let (handle, pool, _sea) = herald_test_db::create_isolated_schema_database(1).await;
        let realm_id = "admin-send-realm";

        EmailService::upsert_realm_email_template(
            &pool,
            realm_id,
            "login_otp:zh-CN",
            &EmailTemplateContent {
                subject: "{{brand_name}} 自定义登录验证码".to_string(),
                text: "您的验证码：{{code}}".to_string(),
                html: "<p>您的验证码：<strong>{{code}}</strong></p>".to_string(),
            },
        )
        .await
        .unwrap();

        let message = EmailService::render_email(
            &pool,
            realm_id,
            EmailTemplateKind::LoginOtp,
            "",
            "zh-CN",
            Some("654321"),
            None,
        )
        .await
        .unwrap();
        assert!(message.subject.contains("自定义登录验证码"));
        assert!(message.text.contains("654321"));
        assert!(message.html.contains("<strong>654321</strong>"));

        handle.teardown().await;
    }

    #[test]
    fn canonical_locale_tag_applies_rfc5646_casing() {
        // WHY: DB matching is exact-match, so write and lookup keys must share one
        // casing rule or a `zh-cn` save never meets a `zh-CN` lookup.
        assert_eq!(canonical_locale_tag("zh-cn"), "zh-CN");
        assert_eq!(canonical_locale_tag("ZH-CN"), "zh-CN");
        assert_eq!(canonical_locale_tag("en"), "en");
        assert_eq!(canonical_locale_tag("zh-HANS-cn"), "zh-Hans-CN");
        assert_eq!(canonical_locale_tag("fr-LATN-419"), "fr-Latn-419");
        // Idempotent on already-canonical input.
        assert_eq!(canonical_locale_tag("zh-CN"), "zh-CN");
    }

    #[tokio::test]
    async fn render_email_locale_lookup_is_case_insensitive() {
        // A user's account.locale may carry a lowercase tag ("zh-cn" passes the profile
        // grammar); the canonical row stored via the admin surface must still win.
        let (handle, pool, _sea) = herald_test_db::create_isolated_schema_database(1).await;
        let realm_id = "locale-case-realm";

        EmailService::upsert_realm_email_template(
            &pool,
            realm_id,
            "login_otp:zh-CN",
            &EmailTemplateContent {
                subject: "{{brand_name}} 规范键验证码".to_string(),
                text: "您的验证码：{{code}}".to_string(),
                html: "<p>您的验证码：<strong>{{code}}</strong></p>".to_string(),
            },
        )
        .await
        .unwrap();

        let message = EmailService::render_email(
            &pool,
            realm_id,
            EmailTemplateKind::LoginOtp,
            "",
            "zh-cn",
            Some("654321"),
            None,
        )
        .await
        .unwrap();
        assert!(
            message.subject.contains("规范键验证码"),
            "a lowercase lookup locale must hit the canonical-case row"
        );

        handle.teardown().await;
    }

    #[tokio::test]
    async fn delete_realm_email_template_only_removes_tenant_row() {
        let (handle, pool, _sea) = herald_test_db::create_isolated_schema_database(1).await;
        let realm_id = "admin-delete-realm";

        for (realm, template_type) in [(Some(realm_id), "login_otp"), (None, "login_otp")] {
            sqlx::query(
                "INSERT INTO email_templates (realm_id, type, content) VALUES ($1, $2, $3)",
            )
            .bind(realm)
            .bind(template_type)
            .bind(
                serde_json::json!({
                    "subject": "row",
                    "text": "{{brand_name}} {{code}}",
                    "html": "<p>{{brand_name}}</p>"
                })
                .to_string(),
            )
            .execute(&pool)
            .await
            .unwrap();
        }

        assert!(
            EmailService::delete_realm_email_template(&pool, realm_id, "login_otp")
                .await
                .unwrap(),
            "deleting the tenant row must report it existed"
        );
        // The global row serves other realms; deleting a tenant row must not touch it.
        let global_rows: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM email_templates WHERE realm_id IS NULL")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(global_rows, 1, "global row must survive the tenant delete");
        assert!(
            !EmailService::delete_realm_email_template(&pool, realm_id, "login_otp")
                .await
                .unwrap(),
            "deleting again must report absence, not re-delete"
        );

        handle.teardown().await;
    }

    #[tokio::test]
    async fn fetch_effective_template_base_slot_ignores_variants() {
        // The language-neutral slot shows what a no-locale lookup yields: variant rows
        // (tenant or global) must not shadow the base slot's display, or the delete
        // confirmation's fallback preview would lie.
        let (handle, pool, _sea) = herald_test_db::create_isolated_schema_database(1).await;
        let realm_id = "admin-base-slot-realm";

        let content = |subject: &str| {
            serde_json::json!({
                "subject": subject,
                "text": "{{brand_name}} {{action_url}}",
                "html": "<p>{{brand_name}}</p>"
            })
            .to_string()
        };
        for (realm, template_type) in [
            (Some(realm_id), "verify_email"),
            (Some(realm_id), "verify_email:zh-CN"),
            (None, "verify_email"),
            (None, "verify_email:zh-CN"),
        ] {
            sqlx::query(
                "INSERT INTO email_templates (realm_id, type, content) VALUES ($1, $2, $3)",
            )
            .bind(realm)
            .bind(template_type)
            .bind(content(template_type))
            .execute(&pool)
            .await
            .unwrap();
        }

        let (tenant_base, source) = EmailService::fetch_effective_template(
            &pool,
            realm_id,
            EmailTemplateKind::VerifyEmail,
            None,
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(tenant_base.subject, "verify_email");
        assert_eq!(source, EmailTemplateSource::Tenant);

        let (tenant_variant, _) = EmailService::fetch_effective_template(
            &pool,
            realm_id,
            EmailTemplateKind::VerifyEmail,
            Some("zh-CN"),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(tenant_variant.subject, "verify_email:zh-CN");

        sqlx::query("DELETE FROM email_templates WHERE realm_id = $1 AND type = 'verify_email'")
            .bind(realm_id)
            .execute(&pool)
            .await
            .unwrap();
        let (global_base, source) = EmailService::fetch_effective_template(
            &pool,
            realm_id,
            EmailTemplateKind::VerifyEmail,
            None,
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(global_base.subject, "verify_email");
        assert_eq!(source, EmailTemplateSource::Global);

        handle.teardown().await;
    }

    #[tokio::test]
    async fn render_preview_validates_and_escapes_like_send_path() {
        // Preview must refuse invalid drafts loud (never render empty) and apply the exact
        // send-path safety treatment — admin previews that differ from real mail are worse
        // than no preview.
        let (handle, pool, _sea) = herald_test_db::create_isolated_schema_database(1).await;
        let realm_id = "admin-preview-realm";

        for invalid in ["{{realm_name}}", "{{brand_name"] {
            let result = EmailService::render_preview(
                &pool,
                realm_id,
                EmailTemplateKind::VerifyEmail,
                &EmailTemplateContent {
                    subject: invalid.to_string(),
                    text: invalid.to_string(),
                    html: invalid.to_string(),
                },
                "https://preview.example.test/action",
                "123456",
            )
            .await;
            assert!(result.is_err(), "invalid draft {invalid} must fail preview");
        }

        sqlx::query(
            "INSERT INTO realm_config
             (realm_id, config_type, config_key, config_value, enabled)
             VALUES ($1, 'white_label', 'settings', $2, true)",
        )
        .bind(realm_id)
        .bind(r#"{"brandName":"Acme\r\nBcc: victim@example.test"}"#)
        .execute(&pool)
        .await
        .unwrap();

        let draft = EmailTemplateContent {
            subject: "Verify {{brand_name}}".to_string(),
            text: "{{brand_name}}: {{action_url}}".to_string(),
            html: "<p>{{brand_name}}</p><a href=\"{{action_url}}\">go</a>".to_string(),
        };
        let preview = EmailService::render_preview(
            &pool,
            realm_id,
            EmailTemplateKind::VerifyEmail,
            &draft,
            "https://preview.example.test/action",
            "123456",
        )
        .await
        .unwrap();
        // Store the same draft through the admin write path so the send path consumes the
        // identical row — that is the exact comparison an admin preview promises.
        EmailService::upsert_realm_email_template(&pool, realm_id, "verify_email", &draft)
            .await
            .unwrap();
        let sent = EmailService::render_email(
            &pool,
            realm_id,
            EmailTemplateKind::VerifyEmail,
            "https://preview.example.test/action",
            "en",
            None,
            None,
        )
        .await
        .unwrap();
        assert_eq!(preview, sent, "preview and send must render identically");
        // CR/LF become spaces (header line stays unfoldable) but the text itself remains.
        assert!(!preview.subject.contains('\r') && !preview.subject.contains('\n'));
        assert!(preview.subject.contains("Acme  Bcc: victim@example.test"));

        handle.teardown().await;
    }
}
