use std::future::Future;

use herald_domain::telemetry::external_http::timed_external_http_span;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

/// Trait abstracting email delivery backends.
///
/// Implementors must be `Send + Sync` so they can be stored in shared state.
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
    /// Best-effort notification to the previous address after a successful
    /// email change. Action-URL family: brand_name + action_url.
    EmailChanged,
    /// Login verification code (email-OTP login). `{{code}}` variable
    /// family (no `{{action_url}}`).
    LoginOtp,
    /// Self-service realm-signup verification code. Same `{{code}}`
    /// variable family as the OTP login mail.
    SignupVerify,
    /// Post-signup welcome mail sent to the new realm admin. Action-URL
    /// family plus the welcome-only variables (`realm_name`, `realm_id`,
    /// `contact_email`); never carries `{{code}}`.
    Welcome,
}

impl EmailTemplateKind {
    fn as_str(self) -> &'static str {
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

    /// Whether `{{code}}` is a legal variable for this kind. Only the
    /// code-carrying kinds (OTP login, realm-signup verification) may use it;
    /// an action-URL template referencing `{{code}}` must fail validation
    /// instead of silently rendering empty.
    fn allows_code(self) -> bool {
        matches!(self, Self::LoginOtp | Self::SignupVerify)
    }
}

#[derive(Debug, Deserialize)]
struct StoredEmailTemplate {
    subject: String,
    text: String,
    html: String,
}

struct RenderedEmail {
    subject: String,
    text: String,
    html: String,
}

/// Values only the `welcome` kind may reference. Built internally by
/// `send_welcome_email`; `contact_email` comes from the admin realm's
/// `welcome_email/reply_to` config row ("" when unset).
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

/// Apply one channel transform to every welcome variable value, keeping the
/// per-channel builds (subject scrub / html escape) a single call each.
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

/// Wall-clock bound for one outbound email delivery (Resend HTTP or the full
/// SMTP dialogue). Generous for slow-but-alive providers, finite for silent
/// ones.
const EMAIL_SEND_TIMEOUT_SECS: u64 = 30;

#[derive(Clone)]
pub struct ResendClient {
    token: String,
    from: String,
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
        // Bounded outbound call (audit run-2:
        // unbounded-outbound-email-send-timeout): every send is awaited
        // inline in an anonymous request handler, and a connected-but-
        // silent upstream would park the handler future indefinitely —
        // every other realm-configured outbound channel in the codebase
        // is explicitly time-bounded. A builder failure must propagate,
        // not silently fall back to an unbounded `Client::new()`.
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(EMAIL_SEND_TIMEOUT_SECS))
            .connect_timeout(std::time::Duration::from_secs(10))
            // Refused redirects, matching every other outbound client: the
            // API host is fixed configuration, so a redirect response is
            // tampering/noise, not a path to follow.
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| anyhow::anyhow!("failed to build Resend HTTP client: {e}"))?;
        Ok(Self { token, from, http })
    }
}

/// Sends an HTML email via the Resend API.
///
/// # Errors
///
/// Returns an error if the API request fails or returns a non-success status.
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

        // external.http span + duration histogram. Host-only
        // (no path, no bearer token, no email HTML body) per governance.
        const RESEND_BASE: &str = "https://api.resend.com";
        let timing = timed_external_http_span(RESEND_BASE, "POST");
        let _span_enter = timing.span().enter();

        let resp = self
            .http
            .post("https://api.resend.com/emails")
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
    /// Upgrade the connection with STARTTLS after connecting (port 587)
    StartTls,
    /// Use implicit TLS from the start (port 465)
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

/// Sends an HTML email via SMTP using the `lettre` crate.
///
/// # Errors
///
/// Returns an error if the message cannot be built or the SMTP delivery fails.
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
            // An unparseable reply_to surfaces as a send failure (best-effort
            // callers trace it) rather than a silently dropped header.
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

        // Outer bound on the whole SMTP dialogue (connect + TLS + AUTH +
        // DATA): lettre's transport has no built-in request deadline, and the
        // send is awaited inline in a request handler — a silent upstream
        // must not park the handler indefinitely (audit run-2:
        // unbounded-outbound-email-send-timeout).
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

/// Parsed email configuration extracted from realm_config key-value entries.
pub struct EmailConfig {
    /// Provider type: "resend" or "smtp"
    pub provider: String,
    /// Default sender address
    pub from_address: String,
    /// Resend API key (only set when provider == "resend")
    pub resend_api_key: Option<String>,
    /// SMTP host (only set when provider == "smtp")
    pub smtp_host: Option<String>,
    /// SMTP port (only set when provider == "smtp")
    pub smtp_port: Option<u16>,
    /// SMTP username (only set when provider == "smtp")
    pub smtp_username: Option<String>,
    /// SMTP password (only set when provider == "smtp")
    pub smtp_password: Option<String>,
    /// SMTP encryption mode: "starttls" or "ssl" (only set when provider == "smtp")
    pub smtp_encryption: Option<String>,
}

impl EmailConfig {
    /// Constructs the appropriate `EmailProviderKind` from this configuration.
    ///
    /// # Errors
    ///
    /// Returns an error if required fields for the chosen provider are missing.
    pub fn build_provider(&self) -> anyhow::Result<EmailProviderKind> {
        match self.provider.as_str() {
            "resend" => {
                let api_key = self.resend_api_key.as_deref().ok_or_else(|| {
                    anyhow::anyhow!("resend_api_key is required for Resend provider")
                })?;
                Ok(EmailProviderKind::Resend(ResendClient::new(
                    api_key.to_string(),
                    self.from_address.clone(),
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

/// Status of email configuration for a realm.
#[derive(Debug, Clone, Serialize)]
pub struct EmailConfigStatus {
    /// Whether the email configuration is complete and usable.
    pub configured: bool,
    /// Provider type if set (e.g., "resend" or "smtp").
    pub provider: Option<String>,
    /// Sender address if set.
    pub from_address: Option<String>,
    /// List of config keys that are missing or empty.
    pub missing_fields: Vec<String>,
}

/// Stateless service for reading email configuration from `realm_config` and
/// sending emails through the appropriate provider.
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

    /// Send the email-OTP login code through the template system: carries
    /// `{{code}}` instead of an action URL; the default template is English,
    /// matching the rest of the template family (per-locale stored templates
    /// resolve via `login_otp:{locale}`).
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

    /// Send the self-service realm-signup verification code through the
    /// template system: carries `{{code}}` like the OTP login mail; the
    /// default template is English, matching the rest of the template family
    /// (per-locale stored templates resolve via `signup_verify:{locale}`).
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

    /// Render a template of `kind` (action-URL or code variable) and dispatch
    /// it — the pipeline every templated sender shares.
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
            locale.unwrap_or("en"),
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
    ) -> anyhow::Result<RenderedEmail> {
        // The welcome mail speaks for the platform, not the admin realm:
        // the realm's seeded name ("Admin") is an internal identifier, so
        // the brand falls back straight to "Herald" instead of the realm name.
        let brand_name = if kind == EmailTemplateKind::Welcome {
            resolve_platform_brand(pool, realm_id).await?
        } else {
            resolve_realm_brand(pool, realm_id).await?
        };
        if kind == EmailTemplateKind::Welcome && welcome.is_none() {
            anyhow::bail!("welcome email rendered without welcome variables");
        }

        let localized_type = format!("{}:{locale}", kind.as_str());
        let stored = sqlx::query_scalar::<_, String>(
            "SELECT content FROM email_templates
             WHERE (realm_id = $1 OR realm_id IS NULL) AND type IN ($2, $3)
             ORDER BY COALESCE(realm_id = $1, false) DESC,
                      (type = $2) DESC,
                      updated_at DESC
             LIMIT 1",
        )
        .bind(realm_id)
        .bind(&localized_type)
        .bind(kind.as_str())
        .fetch_optional(pool)
        .await?;

        let template = match stored {
            Some(content) => {
                serde_json::from_str::<StoredEmailTemplate>(&content).map_err(|error| {
                    anyhow::anyhow!("invalid {} email template: {error}", kind.as_str())
                })?
            }
            None => default_email_template(kind),
        };
        let code = code.unwrap_or("");
        validate_template_variables(&template.subject, kind)?;
        validate_template_variables(&template.text, kind)?;
        validate_template_variables(&template.html, kind)?;

        // Channel treatment per variable: the subject scrubs CR/LF (header
        // injection), the html body escapes markup; the text body renders
        // values raw, matching how brand/action_url/code were handled before.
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
        let text = render_template(&template.text, &brand_name, action_url, code, welcome);
        let html = render_template(
            &template.html,
            &escape_html(&brand_name),
            &escape_html(action_url),
            &escape_html(code),
            html_welcome.as_ref(),
        );
        Ok(RenderedEmail {
            subject,
            text,
            html,
        })
    }

    /// Read email configuration key-value pairs from `realm_config` for a realm.
    ///
    /// Returns `Ok(None)` if no rows with `config_type = 'email'` exist.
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
                // Secret rows are sealed at rest — unseal on the
                // way out; legacy plaintext rows pass through unchanged.
                "resend_api_key" => {
                    cfg.resend_api_key = Some(
                        herald_infra::secret_sealing::unseal_secret_or_passthrough(&value),
                    )
                }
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
                _ => {} // ignore unknown keys
            }
        }

        Ok(Some(cfg))
    }

    /// Check whether email is fully configured for a realm.
    ///
    /// Returns a detailed status including which required fields are missing.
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

        // Common required fields
        if cfg.provider.is_empty() {
            missing.push("provider".to_string());
        }
        if cfg.from_address.is_empty() {
            missing.push("from_address".to_string());
        }

        // Provider-specific required fields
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
                // Unknown provider values can never send mail; without this
                // a typo'd provider would report the realm as configured.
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

    /// Send a multipart plain-text and HTML email for a realm.
    ///
    /// Reads the realm's email configuration, builds the appropriate provider,
    /// and sends the email. Returns `Ok(())` silently when email is not
    /// configured for the realm (callers can ignore the result).
    /// Returns `Err` on send failure so callers can decide propagation.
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

    /// Same as [`Self::send_email`] plus an optional Reply-To header.
    /// Existing callers route through `send_email` with `None`, so every
    /// pre-existing mail goes out byte-identical.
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
            // Not configured — silently skip.
            return Ok(());
        };

        // Basic sanity: need at least provider and from_address to attempt sending.
        if cfg.provider.is_empty() || cfg.from_address.is_empty() {
            return Ok(());
        }

        let provider = cfg.build_provider()?;
        provider.send(to, subject, text, html, reply_to).await?;

        Ok(())
    }

    /// Send the post-signup welcome mail through the platform (admin) realm's
    /// mail channel + template store. Renders `kind = Welcome` with
    /// `action_url = console_url`, attaches Reply-To from the admin realm's
    /// `welcome_email/reply_to` row (`None` => no header), and shares
    /// `send_email`'s fail-open semantics: silent `Ok(())` when the platform
    /// realm has no usable email config.
    pub async fn send_welcome_email(
        pool: &PgPool,
        platform_realm_id: &str,
        to: &str,
        ctx: &WelcomeEmailContext,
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
            // The welcome mail ships English-only; stored admin-realm
            // templates still resolve via the `welcome:{locale}` mechanism.
            "en",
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

/// Write-side acceptance for operator reply addresses: an address is valid
/// iff the SMTP transport can actually parse it into a mailbox — the same
/// grammar the send path applies ([`SmtpEmailProvider::send`]'s
/// `Mailbox::parse`), so a stored reply_to can never fail every later send.
pub fn is_smtp_parsable_address(value: &str) -> bool {
    value.parse::<lettre::message::Mailbox>().is_ok()
}

/// Admin realm `welcome_email/reply_to` row (enabled rows only); a missing or
/// blank row yields `None`, and the mail goes out without the Reply-To header.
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

/// The realm's white-label `brandName` (enabled `settings` row) when set and
/// non-empty; `None` when the row is missing, malformed, or blank. Shared
/// source of truth for every brand resolution below.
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

/// Platform brand for the welcome mail: the white-label `brandName` when set
/// and non-empty, else `"Herald"`. Skips the realm-name rung of
/// [`resolve_realm_brand`] because the admin realm's seeded name is an
/// internal identifier, not a brand.
async fn resolve_platform_brand(pool: &PgPool, realm_id: &str) -> anyhow::Result<String> {
    Ok(read_white_label_brand(pool, realm_id)
        .await?
        .unwrap_or_else(|| "Herald".to_string()))
}

fn default_email_template(kind: EmailTemplateKind) -> StoredEmailTemplate {
    // Each branch is self-contained: the OTP login mail carries the code
    // instead of an action URL, so it does not ride the action-URL builder.
    match kind {
        EmailTemplateKind::LoginOtp => StoredEmailTemplate {
            subject: "{{brand_name}} login verification code".to_string(),
            text: "{{brand_name}}\n\nYour login verification code: {{code}}".to_string(),
            html: "<p>{{brand_name}}</p><p>Your login verification code: <strong>{{code}}</strong></p>".to_string(),
        },
        EmailTemplateKind::SignupVerify => StoredEmailTemplate {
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
        // Self-contained: the welcome mail carries the welcome-only variables
        // and the docs quick-start link, so it does not ride the action-URL
        // builder. Operators override it with a `welcome` (or
        // `welcome:{locale}`) stored template.
        EmailTemplateKind::Welcome => StoredEmailTemplate {
            subject: "Welcome to {{brand_name}} — your realm {{realm_name}} is ready".to_string(),
            text: "{{brand_name}}\n\nYour realm is ready. Here is everything in one place:\n\n- Realm: {{realm_name}} ({{realm_id}})\n- Admin console: {{action_url}}\n- Quick start guide: https://www.fornetcode.com/en/docs/getting-started\n\nNeed a hand? Just reply to this email — it goes straight to us ({{contact_email}}). We read every message.".to_string(),
            html: "<p>{{brand_name}}</p><p>Your realm is ready. Here is everything in one place:</p><ul><li>Realm: {{realm_name}} ({{realm_id}})</li><li>Admin console: <a href=\"{{action_url}}\">Open your admin console</a></li><li>Quick start guide: <a href=\"https://www.fornetcode.com/en/docs/getting-started\">Getting started</a></li></ul><p>Need a hand? Just reply to this email — it goes straight to us ({{contact_email}}). We read every message.</p>".to_string(),
        },
    }
}

/// Default template for the action-URL family: brand line plus one action
/// line linking the URL, same shape for every kind.
fn action_url_default(subject: &str, action: &str) -> StoredEmailTemplate {
    StoredEmailTemplate {
        subject: subject.to_string(),
        text: format!("{{{{brand_name}}}}\n\n{action}: {{{{action_url}}}}"),
        html: format!(
            "<p>{{{{brand_name}}}}</p><p><a href=\"{{{{action_url}}}}\">{action}</a></p>"
        ),
    }
}

fn validate_template_variables(template: &str, kind: EmailTemplateKind) -> anyhow::Result<()> {
    let mut remainder = template;
    while let Some(start) = remainder.find("{{") {
        // find() guarantees the full marker fits, so start+2 is in bounds.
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
            // Welcome-only variables: only the welcome kind may reference
            // them, so other templates fail loud instead of rendering empty.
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

/// Resolve the display brand name for a realm: the white-label `brandName`
/// when set and non-empty, else the realm's `name`, else `"Herald"`. Shared by
/// the templated email renderer and the email-OTP sender (see `api-auth`) so
/// the two share one source of truth for the brand.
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
        // find() guarantees the full marker fits, so start+2 is in bounds.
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
        // {{code}} is legal only for the OTP login kind; an action-URL
        // template referencing it must fail loud instead of rendering empty.
        assert!(
            validate_template_variables("{{code}}", EmailTemplateKind::LoginOtp).is_ok(),
            "login_otp templates may use the code variable"
        );
        assert!(
            validate_template_variables("{{code}}", EmailTemplateKind::VerifyEmail).is_err(),
            "action-URL templates must not use the code variable"
        );
    }

    #[test]
    fn html_variables_are_escaped_before_rendering() {
        let template = default_email_template(EmailTemplateKind::VerifyEmail);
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
            let template = default_email_template(kind);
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
        // The OTP login email rides the template system like every other
        // backend mail: default English, brand + code variables, no
        // hardcoded locale (the pre-fix sender shipped fixed Chinese text).
        let template = default_email_template(EmailTemplateKind::LoginOtp);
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
        // The realm-signup verification mail rides the same code-variable
        // family as the OTP login mail: default English, brand + code
        // variables, never an action URL (there is no link to follow — the
        // code is typed back into the signup form). If it regressed to the
        // action-URL family, {{code}} validation would fail or the code
        // would render empty and the whole signup gate would silently break.
        let template = default_email_template(EmailTemplateKind::SignupVerify);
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
        // Code-variable legality is per-kind: SignupVerify may use {{code}},
        // the action-URL kinds still must not.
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
        // The welcome mail is the platform's outbound reachability: it must
        // render every content element the product promises (realm identity,
        // console entry, docs quick start, operator contact) and stay inside
        // the welcome variable whitelist. A regression to the action-URL
        // family would drop the realm/contact content; a stray {{code}} would
        // fail validation and kill the send.
        let template = default_email_template(EmailTemplateKind::Welcome);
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
        // The subject stays a one-line mail header: brand + realm identity,
        // no URL payload.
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
        // Variable legality is per-kind: the welcome-only variables must fail
        // loud for every other template kind instead of rendering empty.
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
        // realm_name is raw user input (no charset restriction): a CR/LF in
        // the subject would inject mail headers and a <script> in the html
        // body would ride into the reader's client, so both channels must
        // neutralize it. The stored admin-realm `welcome` template must win
        // over the builtin default (same fallback order as every kind).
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
        // Each CR and LF becomes its own space, so the header line stays
        // unfoldable.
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
        // The Reply-To header is the product's reply channel: an absent or
        // disabled row must drop the header (None), not send to a stale or
        // half-removed address.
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
        // send_welcome_email keeps send_email's fail-open contract: with no
        // email config rows the send is a silent Ok (best-effort, never a
        // surfaced error). With a config pointing at a refused port, the
        // error proves the mail got past rendering and the config gates all
        // the way to a real provider send attempt — offline deterministic.
        let (handle, pool, _sea) = herald_test_db::create_isolated_schema_database(1).await;
        let realm_id = "email-welcome-realm";
        let ctx = WelcomeEmailContext {
            realm_name: "Acme".to_string(),
            realm_id: "acme".to_string(),
            console_url: "https://console.example.test/manage".to_string(),
        };

        EmailService::send_welcome_email(&pool, realm_id, "admin@example.test", &ctx)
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
            EmailService::send_welcome_email(&pool, realm_id, "admin@example.test", &ctx)
                .await
                .is_err(),
            "an unreachable SMTP channel must surface as Err, proving the send attempt happened"
        );

        handle.teardown().await;
    }
}
