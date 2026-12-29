// SMS delivery channel for phone login, multi-channel region routing, and
// per-channel locale template selection (US-SP-004, US-SP-005, US-SP-006).
// The `base_url` config override is test-only (wiremock); production writes are
// rejected at the configs API.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::sync::OnceLock;

use base64::Engine;
use herald_domain::common::canonical_locale_tag;
use herald_domain::common::locale::{is_traditional_chinese_tag, parse_accept_language_entries};
use herald_domain::telemetry::external_http::timed_external_http_span;
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use sha1::Sha1;
use sqlx::PgPool;

type HmacSha1 = Hmac<Sha1>;

const SMS_SEND_TIMEOUT_SECS: u64 = 30;

fn shared_sms_http_client() -> anyhow::Result<reqwest::Client> {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    if let Some(client) = CLIENT.get() {
        return Ok(client.clone());
    }
    let built = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(SMS_SEND_TIMEOUT_SECS))
        .connect_timeout(std::time::Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| anyhow::anyhow!("failed to build SMS HTTP client: {e}"))?;
    Ok(CLIENT.get_or_init(|| built).clone())
}

/// Realm config key storing the multi-channel & region-routing JSON blob under `config_type = 'sms'`.
pub const SMS_ROUTING_CONFIG_KEY: &str = "routing_v2";
/// Realm config key prefix storing sealed per-channel secrets under `config_type = 'sms'`.
pub const SMS_CHANNEL_SECRET_PREFIX: &str = "channel_secret:";

pub fn sms_channel_secret_key(channel_id: &str) -> String {
    format!("{SMS_CHANNEL_SECRET_PREFIX}{channel_id}")
}

pub trait SmsProvider: Send + Sync {
    fn send(&self, to_e164: &str, code: &str) -> impl Future<Output = Result<(), SmsError>> + Send;
}

#[derive(Debug, thiserror::Error)]
pub enum SmsError {
    #[error("sms channel not configured")]
    NotConfigured,
    #[error("destination not supported by provider")]
    UnsupportedDestination,
    #[error("destination region {0} is not allowed by sms routing")]
    RegionNotAllowed(String),
    #[error("sms channel unavailable: {0}")]
    ChannelUnavailable(String),
    /// Upstream failure, already redacted (no signature strings/credentials).
    #[error("upstream send failed: {0}")]
    Upstream(String),
}

/// 6-digit zero-padded OTP from the random tail of a UUIDv7 (74 random bits, no RNG dependency).
pub fn generate_sms_code() -> String {
    let id = uuid::Uuid::now_v7();
    let bytes = id.as_bytes();
    let tail = u64::from_le_bytes([
        bytes[8], bytes[9], bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15],
    ]);
    let n = (tail % 1_000_000) as u32;
    format!("{n:06}")
}

#[cfg(test)]
mod code_tests {
    use super::*;

    /// WHY: provider templates pin the code to exactly 6 digits; entrances enforce `^[0-9]{6}$`.
    #[test]
    fn sms_codes_are_six_ascii_digits() {
        for _ in 0..100 {
            let code = generate_sms_code();
            assert_eq!(code.len(), 6);
            assert!(code.bytes().all(|b| b.is_ascii_digit()));
        }
    }
}

const ALIYUN_DEFAULT_BASE_URL: &str = "https://dysmsapi.aliyuncs.com";

pub struct AliyunSmsClient {
    access_key_id: String,
    access_key_secret: String,
    sign_name: String,
    template_code: String,
    base_url: String,
    http: reqwest::Client,
}

/// RFC 3986 percent-encoding as the Aliyun RPC signature requires:
/// form-urlencoded is wrong here (`+` for space, `*` left unencoded).
fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for &byte in input.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn canonical_query<'a>(params: impl Iterator<Item = (&'a str, &'a str)>) -> String {
    let mut pairs: Vec<(String, String)> = params
        .map(|(k, v)| (percent_encode(k), percent_encode(v)))
        .collect();
    pairs.sort();
    pairs
        .into_iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&")
}

/// `GET & percentEncode("/") & percentEncode(sorted query)`.
fn aliyun_string_to_sign(canonical_query: &str) -> String {
    format!(
        "GET&{}&{}",
        percent_encode("/"),
        percent_encode(canonical_query)
    )
}

/// Signature = Base64(HMAC-SHA1(AccessKeySecret + "&", StringToSign)).
fn aliyun_signature(access_key_secret: &str, string_to_sign: &str) -> String {
    let mut mac = HmacSha1::new_from_slice(format!("{access_key_secret}&").as_bytes())
        .expect("HMAC accepts any key length");
    mac.update(string_to_sign.as_bytes());
    base64::engine::general_purpose::STANDARD.encode(mac.finalize().into_bytes())
}

/// `+86` becomes the 11-digit national form the domestic API requires;
/// other country codes are unsupported by design.
fn to_aliyun_domestic_number(to_e164: &str) -> Option<&str> {
    to_e164
        .strip_prefix("+86")
        .filter(|rest| rest.len() == 11 && rest.bytes().all(|b| b.is_ascii_digit()))
}

impl AliyunSmsClient {
    fn new(
        access_key_id: String,
        access_key_secret: String,
        sign_name: String,
        template_code: String,
        base_url: Option<String>,
    ) -> anyhow::Result<Self> {
        let resolved_base_url = base_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| ALIYUN_DEFAULT_BASE_URL.to_string());
        crate::domain::common::entities::provider_url::validate_provider_base_url(
            &resolved_base_url,
        )?;
        let http = shared_sms_http_client()?;
        Ok(Self {
            access_key_id,
            access_key_secret,
            sign_name,
            template_code,
            base_url: resolved_base_url,
            http,
        })
    }

    /// Nonce/timestamp are injected so tests get a reproducible signature.
    fn build_signed_query(&self, to: &str, code: &str, nonce: &str, timestamp: &str) -> String {
        let template_param = format!(r#"{{"code":"{code}"}}"#);
        let params: Vec<(&str, &str)> = vec![
            ("AccessKeyId", self.access_key_id.as_str()),
            ("Action", "SendSms"),
            ("Format", "JSON"),
            ("PhoneNumbers", to),
            ("RegionId", "cn-hangzhou"),
            ("SignName", self.sign_name.as_str()),
            ("SignatureMethod", "HMAC-SHA1"),
            ("SignatureNonce", nonce),
            ("SignatureVersion", "1.0"),
            ("TemplateCode", self.template_code.as_str()),
            ("TemplateParam", template_param.as_str()),
            ("Timestamp", timestamp),
            ("Version", "2017-05-25"),
        ];
        let canonical = canonical_query(params.iter().copied());
        let string_to_sign = aliyun_string_to_sign(&canonical);
        let signature = aliyun_signature(&self.access_key_secret, &string_to_sign);
        format!("Signature={}&{canonical}", percent_encode(&signature))
    }
}

impl SmsProvider for AliyunSmsClient {
    async fn send(&self, to_e164: &str, code: &str) -> Result<(), SmsError> {
        let to = to_aliyun_domestic_number(to_e164).ok_or(SmsError::UnsupportedDestination)?;
        let nonce = uuid::Uuid::now_v7().to_string();
        let timestamp = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
        let query = self.build_signed_query(to, code, &nonce, &timestamp);
        let url = format!("{}/?{}", self.base_url.trim_end_matches('/'), query);

        let timing = timed_external_http_span(&self.base_url, "GET");
        let _span_enter = timing.span().enter();

        let resp = self.http.get(&url).send().await.map_err(|e| {
            SmsError::Upstream(format!("aliyun request failed: {}", e.without_url()))
        })?;
        let status = resp.status();
        // Aliyun answers 200 with a JSON body whose Code must be "OK"; body fields carry no
        // credentials, so they are safe in error text.
        let body: AliyunSendResponse = resp.json().await.map_err(|e| {
            SmsError::Upstream(format!("aliyun response unreadable: {}", e.without_url()))
        })?;
        if status.is_success() && body.code.as_deref() == Some("OK") {
            Ok(())
        } else {
            let safe_msg = body
                .message
                .unwrap_or_else(|| body.code.unwrap_or_default())
                .replace(&self.access_key_secret, "[REDACTED]");
            Err(SmsError::Upstream(format!(
                "aliyun send failed: {} {}",
                status.as_u16(),
                safe_msg
            )))
        }
    }
}

#[derive(Debug, Deserialize)]
struct AliyunSendResponse {
    // Aliyun keys are capitalized; serde is case-sensitive.
    #[serde(rename = "Code")]
    code: Option<String>,
    #[serde(rename = "Message")]
    message: Option<String>,
}

const TWILIO_DEFAULT_BASE_URL: &str = "https://api.twilio.com";

pub struct TwilioSmsClient {
    account_sid: String,
    auth_token: String,
    from: String,
    content_sid: String,
    base_url: String,
    http: reqwest::Client,
}

impl TwilioSmsClient {
    fn new(
        account_sid: String,
        auth_token: String,
        from: String,
        content_sid: String,
        base_url: Option<String>,
    ) -> anyhow::Result<Self> {
        let resolved_base_url = base_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| TWILIO_DEFAULT_BASE_URL.to_string());
        crate::domain::common::entities::provider_url::validate_provider_base_url(
            &resolved_base_url,
        )?;
        let http = shared_sms_http_client()?;
        Ok(Self {
            account_sid,
            auth_token,
            from,
            content_sid,
            base_url: resolved_base_url,
            http,
        })
    }

    fn messages_url(&self) -> String {
        format!(
            "{}/2010-04-01/Accounts/{}/Messages.json",
            self.base_url.trim_end_matches('/'),
            percent_encode(&self.account_sid)
        )
    }

    fn authorization_header(&self) -> String {
        let raw = format!("{}:{}", self.account_sid, self.auth_token);
        format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode(raw)
        )
    }
}

impl SmsProvider for TwilioSmsClient {
    async fn send(&self, to_e164: &str, code: &str) -> Result<(), SmsError> {
        let timing = timed_external_http_span(&self.base_url, "POST");
        let _span_enter = timing.span().enter();

        let content_variables = format!(r#"{{"1":"{code}"}}"#);
        let resp = self
            .http
            .post(self.messages_url())
            .header("Authorization", self.authorization_header())
            // US-SP-004: Twilio Content API requires `ContentVariables`, never `Variables`.
            .form(&[
                ("To", to_e164),
                ("From", self.from.as_str()),
                ("ContentSid", self.content_sid.as_str()),
                ("ContentVariables", content_variables.as_str()),
            ])
            .send()
            .await
            .map_err(|e| {
                SmsError::Upstream(format!("twilio request failed: {}", e.without_url()))
            })?;

        let status = resp.status();
        if status.is_success() {
            Ok(())
        } else {
            Err(SmsError::Upstream(format!(
                "twilio send failed: {}",
                status.as_u16()
            )))
        }
    }
}

pub enum SmsProviderKind {
    Aliyun(AliyunSmsClient),
    Twilio(TwilioSmsClient),
}

impl SmsProvider for SmsProviderKind {
    async fn send(&self, to_e164: &str, code: &str) -> Result<(), SmsError> {
        match self {
            Self::Aliyun(p) => p.send(to_e164, code).await,
            Self::Twilio(p) => p.send(to_e164, code).await,
        }
    }
}

/// Persisted multi-channel & region-routing configuration stored in `realm_config`
/// (`config_type = 'sms', config_key = 'routing_v2'`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SmsRoutingConfigStored {
    pub channels: Vec<SmsChannelStored>,
    pub routes: Vec<SmsRegionRouteStored>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SmsChannelStored {
    pub id: String,
    pub name: String,
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aliyun_access_key_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aliyun_sign_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub twilio_account_sid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub twilio_from: Option<String>,
    pub default_locale: String,
    pub default_template_id: String,
    #[serde(default)]
    pub templates: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SmsRegionRouteStored {
    pub id: String,
    pub name: String,
    pub regions: Vec<String>,
    pub channel_id: String,
}

/// Locale signals passed to the unified template resolver (US-SP-006).
/// Admin rebind and SMS test pass `request_accept_language: None` so the admin's
/// browser locale never leaks into the recipient's SMS.
#[derive(Debug, Clone, Copy, Default)]
pub struct SmsLocalePreference<'a> {
    pub user_locale: Option<&'a str>,
    pub request_accept_language: Option<&'a str>,
    pub client_default_locale: Option<&'a str>,
}

/// Dispatch metadata returned after a successful SMS send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmsDispatchResult {
    /// `None` for legacy single-channel mode; `Some(id)` for routed mode.
    pub channel_id: Option<String>,
    pub provider: String,
    pub resolved_locale: String,
    pub template_id: String,
}

/// Pre-checked SMS route returned by [`SmsService::resolve_route`], ready to execute
/// without re-reading the database.
pub enum ResolvedSmsRoute {
    Legacy(SmsConfig),
    Routed {
        channel: SmsChannelStored,
        secret: String,
    },
}

/// Parse an HTTP `Accept-Language` header into tags ordered by descending `q` weight,
/// ignoring wildcards (`*`), zero weights (`q=0`), and invalid weights.
fn parse_accept_language_tags(header: &str) -> Vec<String> {
    parse_accept_language_entries(header)
        .into_iter()
        .map(|(_, _, tag)| tag)
        .collect()
}

/// Match a single BCP 47 tag against `channel.templates`.
/// - Exact canonical match first.
/// - Simplified Chinese (`zh`, `zh-Hans*`, `zh-SG`) maps to `zh-CN` (never `zh-TW`).
/// - Traditional Chinese (`zh-Hant*`, `zh-HK`, `zh-MO`) maps to `zh-TW` (never `zh-CN`).
/// - Non-Chinese regional tags (e.g. `en-US`, `ja-JP`) fall back to their primary subtag (`en`, `ja`).
fn match_channel_template(channel: &SmsChannelStored, raw_tag: &str) -> Option<(String, String)> {
    let trimmed = raw_tag.trim();
    if trimmed.is_empty() || trimmed == "*" {
        return None;
    }
    let canonical = canonical_locale_tag(trimmed);
    if let Some(tpl) = channel.templates.get(&canonical)
        && !tpl.trim().is_empty()
    {
        return Some((canonical, tpl.clone()));
    }

    let lower = canonical.to_ascii_lowercase();
    let is_zh = lower == "zh" || lower.starts_with("zh-");
    if is_zh {
        if is_traditional_chinese_tag(&lower) {
            for candidate in ["zh-TW", "zh-Hant"] {
                if let Some(tpl) = channel.templates.get(candidate)
                    && !tpl.trim().is_empty()
                {
                    return Some((candidate.to_string(), tpl.clone()));
                }
            }
            return None;
        }
        for candidate in ["zh-CN", "zh-Hans", "zh"] {
            if let Some(tpl) = channel.templates.get(candidate)
                && !tpl.trim().is_empty()
            {
                return Some((candidate.to_string(), tpl.clone()));
            }
        }
        return None;
    }

    if let Some((primary, _)) = canonical.split_once('-') {
        let primary_canon = canonical_locale_tag(primary);
        if let Some(tpl) = channel.templates.get(&primary_canon)
            && !tpl.trim().is_empty()
        {
            return Some((primary_canon, tpl.clone()));
        }
    }

    None
}

/// Resolve `(resolved_locale, template_id)` within the already-selected channel
/// according to US-SP-006 priority:
/// 1. Recipient `account.locale`
/// 2. Current login/bind `Accept-Language` (by `q` weight descending)
/// 3. Client App `default_locale`
/// 4. Channel `default_locale` (if mapped in `channel.templates`)
/// 5. Channel fallback `(channel.default_locale, channel.default_template_id)`.
pub fn resolve_channel_template(
    channel: &SmsChannelStored,
    pref: &SmsLocalePreference<'_>,
) -> (String, String) {
    if let Some(user_locale) = pref.user_locale
        && let Some(hit) = match_channel_template(channel, user_locale)
    {
        return hit;
    }

    if let Some(header) = pref.request_accept_language {
        for tag in parse_accept_language_tags(header) {
            if let Some(hit) = match_channel_template(channel, &tag) {
                return hit;
            }
        }
    }

    if let Some(client_locale) = pref.client_default_locale
        && let Some(hit) = match_channel_template(channel, client_locale)
    {
        return hit;
    }

    let default_locale = if channel.default_locale.trim().is_empty() {
        "en".to_string()
    } else {
        canonical_locale_tag(channel.default_locale.trim())
    };
    if let Some(hit) = match_channel_template(channel, &default_locale) {
        return hit;
    }

    (default_locale, channel.default_template_id.clone())
}

fn channel_missing_fields(channel: &SmsChannelStored, secret: Option<&str>) -> Vec<String> {
    let mut missing = Vec::new();
    if channel.default_template_id.trim().is_empty() {
        missing.push(format!("{}.defaultTemplateId", channel.id));
    }
    if secret.map(str::trim).unwrap_or("").is_empty() {
        missing.push(format!("{}.secret", channel.id));
    }
    match channel.provider.as_str() {
        "aliyun" => {
            if channel
                .aliyun_access_key_id
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
            {
                missing.push(format!("{}.aliyunAccessKeyId", channel.id));
            }
            if channel
                .aliyun_sign_name
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
            {
                missing.push(format!("{}.aliyunSignName", channel.id));
            }
        }
        "twilio" => {
            if channel
                .twilio_account_sid
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
            {
                missing.push(format!("{}.twilioAccountSid", channel.id));
            }
            if channel
                .twilio_from
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
            {
                missing.push(format!("{}.twilioFrom", channel.id));
            }
        }
        _ => {
            missing.push(format!("{}.provider", channel.id));
        }
    }
    missing
}

fn build_channel_provider(
    channel: &SmsChannelStored,
    secret: &str,
    template_id: &str,
) -> Result<SmsProviderKind, SmsError> {
    if secret.trim().is_empty() || template_id.trim().is_empty() {
        return Err(SmsError::ChannelUnavailable(channel.id.clone()));
    }
    match channel.provider.as_str() {
        "aliyun" => {
            let access_key_id = channel
                .aliyun_access_key_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| SmsError::ChannelUnavailable(channel.id.clone()))?
                .to_string();
            let sign_name = channel
                .aliyun_sign_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| SmsError::ChannelUnavailable(channel.id.clone()))?
                .to_string();
            let client = AliyunSmsClient::new(
                access_key_id,
                secret.to_string(),
                sign_name,
                template_id.to_string(),
                channel.base_url.clone(),
            )
            .map_err(|e| SmsError::Upstream(format!("aliyun client init failed: {e}")))?;
            Ok(SmsProviderKind::Aliyun(client))
        }
        "twilio" => {
            let account_sid = channel
                .twilio_account_sid
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| SmsError::ChannelUnavailable(channel.id.clone()))?
                .to_string();
            let from = channel
                .twilio_from
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| SmsError::ChannelUnavailable(channel.id.clone()))?
                .to_string();
            let client = TwilioSmsClient::new(
                account_sid,
                secret.to_string(),
                from,
                template_id.to_string(),
                channel.base_url.clone(),
            )
            .map_err(|e| SmsError::Upstream(format!("twilio client init failed: {e}")))?;
            Ok(SmsProviderKind::Twilio(client))
        }
        _ => Err(SmsError::ChannelUnavailable(channel.id.clone())),
    }
}

/// Kept in sync with `is_sensitive_config_key` and the frontend form.
const ALIYUN_REQUIRED_KEYS: [&str; 4] = [
    "aliyun_access_key_id",
    "aliyun_access_key_secret",
    "aliyun_sign_name",
    "aliyun_template_code",
];
const TWILIO_REQUIRED_KEYS: [&str; 3] = [
    "twilio_account_sid",
    "twilio_auth_token",
    "twilio_content_sid",
];
/// E.164 sender or Messaging Service SID; separate from the auth tuple so the missing-field list
/// stays provider-idiomatic.
const TWILIO_FROM_KEY: &str = "twilio_from";

#[derive(Default, Clone)]
pub struct SmsConfig {
    pub provider: String,
    pub aliyun_access_key_id: Option<String>,
    pub aliyun_access_key_secret: Option<String>,
    pub aliyun_sign_name: Option<String>,
    pub aliyun_template_code: Option<String>,
    pub twilio_account_sid: Option<String>,
    pub twilio_auth_token: Option<String>,
    pub twilio_from: Option<String>,
    pub twilio_content_sid: Option<String>,
    pub base_url: Option<String>,
}

fn field_of<'a>(config: &'a SmsConfig, key: &str) -> Option<&'a str> {
    match key {
        "aliyun_access_key_id" => config.aliyun_access_key_id.as_deref(),
        "aliyun_access_key_secret" => config.aliyun_access_key_secret.as_deref(),
        "aliyun_sign_name" => config.aliyun_sign_name.as_deref(),
        "aliyun_template_code" => config.aliyun_template_code.as_deref(),
        "twilio_account_sid" => config.twilio_account_sid.as_deref(),
        "twilio_auth_token" => config.twilio_auth_token.as_deref(),
        "twilio_from" => config.twilio_from.as_deref(),
        "twilio_content_sid" => config.twilio_content_sid.as_deref(),
        _ => None,
    }
}

impl SmsConfig {
    /// Errors carry no credentials.
    pub fn build_provider(&self) -> Result<SmsProviderKind, SmsError> {
        match self.provider.as_str() {
            "aliyun" => {
                let get = |key: &str| {
                    field_of(self, key)
                        .filter(|v| !v.is_empty())
                        .map(str::to_string)
                        .ok_or(SmsError::NotConfigured)
                };
                let client = AliyunSmsClient::new(
                    get("aliyun_access_key_id")?,
                    get("aliyun_access_key_secret")?,
                    get("aliyun_sign_name")?,
                    get("aliyun_template_code")?,
                    self.base_url.clone(),
                )
                .map_err(|e| SmsError::Upstream(format!("aliyun client init failed: {e}")))?;
                Ok(SmsProviderKind::Aliyun(client))
            }
            "twilio" => {
                let get = |key: &str| {
                    field_of(self, key)
                        .filter(|v| !v.is_empty())
                        .map(str::to_string)
                        .ok_or(SmsError::NotConfigured)
                };
                let client = TwilioSmsClient::new(
                    get("twilio_account_sid")?,
                    get("twilio_auth_token")?,
                    get("twilio_from")?,
                    get("twilio_content_sid")?,
                    self.base_url.clone(),
                )
                .map_err(|e| SmsError::Upstream(format!("twilio client init failed: {e}")))?;
                Ok(SmsProviderKind::Twilio(client))
            }
            _ => Err(SmsError::NotConfigured),
        }
    }

    pub fn template_id(&self) -> String {
        match self.provider.as_str() {
            "aliyun" => self.aliyun_template_code.clone().unwrap_or_default(),
            "twilio" => self.twilio_content_sid.clone().unwrap_or_default(),
            _ => String::new(),
        }
    }

    pub fn missing_fields(&self) -> Vec<String> {
        let mut missing = Vec::new();
        if self.provider.is_empty() {
            missing.push("provider".to_string());
            return missing;
        }
        let required: &[&str] = match self.provider.as_str() {
            "aliyun" => &ALIYUN_REQUIRED_KEYS,
            "twilio" => &TWILIO_REQUIRED_KEYS,
            _ => &["provider"],
        };
        missing.extend(
            required
                .iter()
                .filter(|key| field_of(self, key).unwrap_or("").is_empty())
                .map(|key| key.to_string()),
        );
        if self.provider == "twilio" && field_of(self, TWILIO_FROM_KEY).unwrap_or("").is_empty() {
            missing.push(TWILIO_FROM_KEY.to_string());
        }
        missing
    }
}

/// An unknown/missing provider counts as unconfigured and is listed in
/// `missing_fields` (mirrors `EmailConfigStatus`).
#[derive(Debug, Clone, serde::Serialize)]
pub struct SmsConfigStatus {
    pub configured: bool,
    pub provider: Option<String>,
    pub missing_fields: Vec<String>,
    pub mode: String,
    pub channel_count: usize,
    pub route_count: usize,
    pub allowed_regions: Vec<String>,
}

pub struct SmsService;

impl SmsService {
    async fn read_sms_rows<'e, E>(
        executor: E,
        realm_id: &str,
    ) -> anyhow::Result<Vec<(String, String)>>
    where
        E: sqlx::Executor<'e, Database = sqlx::Postgres>,
    {
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT config_key, config_value FROM realm_config
             WHERE realm_id = $1 AND config_type = 'sms' AND enabled = true",
        )
        .bind(realm_id)
        .fetch_all(executor)
        .await?;
        Ok(rows)
    }

    fn parse_legacy_config(rows: &[(String, String)]) -> Option<SmsConfig> {
        let mut cfg = SmsConfig::default();
        let mut has_legacy_key = false;
        for (key, value) in rows {
            match key.as_str() {
                "provider" => {
                    cfg.provider = value.clone();
                    has_legacy_key = true;
                }
                "aliyun_access_key_id" => {
                    cfg.aliyun_access_key_id = Some(value.clone());
                    has_legacy_key = true;
                }
                "aliyun_access_key_secret" => {
                    cfg.aliyun_access_key_secret = Some(
                        herald_infra::secret_sealing::unseal_secret_or_passthrough(value),
                    );
                    has_legacy_key = true;
                }
                "aliyun_sign_name" => {
                    cfg.aliyun_sign_name = Some(value.clone());
                    has_legacy_key = true;
                }
                "aliyun_template_code" => {
                    cfg.aliyun_template_code = Some(value.clone());
                    has_legacy_key = true;
                }
                "twilio_account_sid" => {
                    cfg.twilio_account_sid = Some(value.clone());
                    has_legacy_key = true;
                }
                "twilio_auth_token" => {
                    cfg.twilio_auth_token = Some(
                        herald_infra::secret_sealing::unseal_secret_or_passthrough(value),
                    );
                    has_legacy_key = true;
                }
                "twilio_from" => {
                    cfg.twilio_from = Some(value.clone());
                    has_legacy_key = true;
                }
                "twilio_content_sid" => {
                    cfg.twilio_content_sid = Some(value.clone());
                    has_legacy_key = true;
                }
                "base_url" => {
                    cfg.base_url = Some(value.clone());
                    has_legacy_key = true;
                }
                _ => {}
            }
        }
        if has_legacy_key { Some(cfg) } else { None }
    }

    fn parse_routing_config(
        rows: &[(String, String)],
    ) -> anyhow::Result<Option<(SmsRoutingConfigStored, BTreeMap<&str, &str>)>> {
        let mut routing_json: Option<&str> = None;
        let mut raw_secrets: BTreeMap<&str, &str> = BTreeMap::new();
        for (key, value) in rows {
            if key == SMS_ROUTING_CONFIG_KEY {
                routing_json = Some(value.as_str());
            } else if let Some(channel_id) = key.strip_prefix(SMS_CHANNEL_SECRET_PREFIX)
                && !value.trim().is_empty()
            {
                raw_secrets.insert(channel_id, value.as_str());
            }
        }
        let Some(raw) = routing_json else {
            return Ok(None);
        };
        let parsed: SmsRoutingConfigStored = serde_json::from_str(raw)?;
        if parsed.channels.is_empty() {
            return Ok(None);
        }
        Ok(Some((parsed, raw_secrets)))
    }

    /// Reads routing configuration plus the set of channel IDs that have a non-empty secret
    /// without decrypting any channel secrets.
    pub async fn read_routing_config(
        pool: &PgPool,
        realm_id: &str,
    ) -> anyhow::Result<Option<(SmsRoutingConfigStored, BTreeSet<String>)>> {
        let rows = Self::read_sms_rows(pool, realm_id).await?;
        Ok(
            Self::parse_routing_config(&rows)?.map(|(routing, raw_secrets)| {
                let secret_ids = raw_secrets.into_keys().map(str::to_string).collect();
                (routing, secret_ids)
            }),
        )
    }

    /// True if the realm has a complete legacy single-channel SMS configuration
    /// (used to guard deleting active routing while `phone_login` is enabled).
    pub async fn has_complete_legacy_config<'e, E>(
        executor: E,
        realm_id: &str,
    ) -> anyhow::Result<bool>
    where
        E: sqlx::Executor<'e, Database = sqlx::Postgres>,
    {
        let rows = Self::read_sms_rows(executor, realm_id).await?;
        Ok(Self::parse_legacy_config(&rows).is_some_and(|cfg| cfg.missing_fields().is_empty()))
    }

    pub async fn config_status(pool: &PgPool, realm_id: &str) -> anyhow::Result<SmsConfigStatus> {
        let rows = Self::read_sms_rows(pool, realm_id).await?;

        if let Some((routing, secrets)) = Self::parse_routing_config(&rows)? {
            let mut missing = Vec::new();
            let mut allowed_regions_set = BTreeSet::new();
            let mut referenced_channel_ids = BTreeSet::new();
            for route in &routing.routes {
                referenced_channel_ids.insert(route.channel_id.as_str());
                for region in &route.regions {
                    allowed_regions_set.insert(region.to_ascii_uppercase());
                }
            }
            if routing.routes.is_empty() {
                missing.push("routes".to_string());
            }
            for ch_id in &referenced_channel_ids {
                match routing.channels.iter().find(|c| c.id == *ch_id) {
                    Some(ch) => {
                        let raw_secret = secrets.get(ch.id.as_str()).copied();
                        missing.extend(channel_missing_fields(ch, raw_secret));
                    }
                    None => missing.push(format!("route.channelId:{ch_id}")),
                }
            }
            let distinct_providers: BTreeSet<&str> = routing
                .channels
                .iter()
                .map(|c| c.provider.as_str())
                .collect();
            let provider = if distinct_providers.len() == 1 {
                distinct_providers.into_iter().next().map(str::to_string)
            } else {
                Some("multi".to_string())
            };
            let configured =
                !routing.channels.is_empty() && !routing.routes.is_empty() && missing.is_empty();
            return Ok(SmsConfigStatus {
                configured,
                provider,
                missing_fields: missing,
                mode: "routed".to_string(),
                channel_count: routing.channels.len(),
                route_count: routing.routes.len(),
                allowed_regions: allowed_regions_set.into_iter().collect(),
            });
        }

        let Some(cfg) = Self::parse_legacy_config(&rows) else {
            return Ok(SmsConfigStatus {
                configured: false,
                provider: None,
                missing_fields: vec!["provider".to_string()],
                mode: "legacy".to_string(),
                channel_count: 0,
                route_count: 0,
                allowed_regions: Vec::new(),
            });
        };

        let missing = cfg.missing_fields();
        let configured = missing.is_empty();
        Ok(SmsConfigStatus {
            configured,
            provider: if cfg.provider.is_empty() {
                None
            } else {
                Some(cfg.provider)
            },
            missing_fields: missing,
            mode: "legacy".to_string(),
            channel_count: usize::from(configured),
            route_count: 0,
            allowed_regions: Vec::new(),
        })
    }

    pub async fn is_sms_configured(pool: &PgPool, realm_id: &str) -> anyhow::Result<bool> {
        Ok(Self::config_status(pool, realm_id).await?.configured)
    }

    /// Resolve and statically validate the SMS route for `(realm_id, to_e164, region)`
    /// BEFORE any user lookup or budget debit (anti-enumeration gate, US-SP-003 & US-SP-005).
    pub async fn resolve_route(
        pool: &PgPool,
        realm_id: &str,
        to_e164: &str,
        region: &str,
    ) -> Result<ResolvedSmsRoute, SmsError> {
        let rows = Self::read_sms_rows(pool, realm_id)
            .await
            .map_err(|e| SmsError::Upstream(format!("failed to read sms config: {e}")))?;

        if let Some((routing, secrets)) = Self::parse_routing_config(&rows)
            .map_err(|e| SmsError::Upstream(format!("failed to parse sms routing config: {e}")))?
        {
            let region_upper = region.to_ascii_uppercase();
            let route = routing
                .routes
                .iter()
                .find(|r| {
                    r.regions
                        .iter()
                        .any(|reg| reg.eq_ignore_ascii_case(&region_upper))
                })
                .ok_or_else(|| SmsError::RegionNotAllowed(region_upper.clone()))?;

            let channel = routing
                .channels
                .iter()
                .find(|c| c.id == route.channel_id)
                .cloned()
                .ok_or_else(|| SmsError::ChannelUnavailable(route.channel_id.clone()))?;

            let raw_secret = secrets
                .get(channel.id.as_str())
                .copied()
                .ok_or_else(|| SmsError::ChannelUnavailable(channel.id.clone()))?;
            let secret = herald_infra::secret_sealing::unseal_secret_or_passthrough(raw_secret);
            if secret.trim().is_empty() {
                return Err(SmsError::ChannelUnavailable(channel.id.clone()));
            }

            if !channel_missing_fields(&channel, Some(&secret)).is_empty() {
                return Err(SmsError::ChannelUnavailable(channel.id.clone()));
            }
            if channel.provider == "aliyun" && to_aliyun_domestic_number(to_e164).is_none() {
                return Err(SmsError::UnsupportedDestination);
            }

            return Ok(ResolvedSmsRoute::Routed { channel, secret });
        }

        let cfg = Self::parse_legacy_config(&rows).ok_or(SmsError::NotConfigured)?;
        if !cfg.missing_fields().is_empty() {
            return Err(SmsError::NotConfigured);
        }
        if cfg.provider == "aliyun" && to_aliyun_domestic_number(to_e164).is_none() {
            return Err(SmsError::UnsupportedDestination);
        }
        Ok(ResolvedSmsRoute::Legacy(cfg))
    }

    /// Execute an already-resolved SMS route with locale-aware template selection.
    pub async fn send_otp_with_route(
        route: &ResolvedSmsRoute,
        to_e164: &str,
        code: &str,
        locale_pref: SmsLocalePreference<'_>,
    ) -> Result<SmsDispatchResult, SmsError> {
        match route {
            ResolvedSmsRoute::Legacy(cfg) => {
                let provider = cfg.build_provider()?;
                provider.send(to_e164, code).await?;
                Ok(SmsDispatchResult {
                    channel_id: None,
                    provider: cfg.provider.clone(),
                    resolved_locale: "default".to_string(),
                    template_id: cfg.template_id(),
                })
            }
            ResolvedSmsRoute::Routed { channel, secret } => {
                let (resolved_locale, template_id) =
                    resolve_channel_template(channel, &locale_pref);
                let provider = build_channel_provider(channel, secret, &template_id)?;
                provider.send(to_e164, code).await?;
                Ok(SmsDispatchResult {
                    channel_id: Some(channel.id.clone()),
                    provider: channel.provider.clone(),
                    resolved_locale,
                    template_id,
                })
            }
        }
    }

    /// Unified routed send entry: resolves region route, picks locale template within
    /// the resolved channel, sends OTP, and returns dispatch metadata.
    pub async fn send_otp_routed(
        pool: &PgPool,
        realm_id: &str,
        to_e164: &str,
        region: &str,
        code: &str,
        locale_pref: SmsLocalePreference<'_>,
    ) -> Result<SmsDispatchResult, SmsError> {
        let route = Self::resolve_route(pool, realm_id, to_e164, region).await?;
        Self::send_otp_with_route(&route, to_e164, code, locale_pref).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn percent_encode_encodes_space_as_percent20_not_plus() {
        // form-urlencoded emits `+` for space but Aliyun requires `%20`; a regression invalidates
        // every signature with a spaced value.
        assert_eq!(percent_encode(" "), "%20");
        assert_eq!(percent_encode("a b"), "a%20b");
    }

    #[test]
    fn percent_encode_encodes_star_and_slash_but_keeps_tilde() {
        // `*` must be %2A, `/` must be %2F; `~` is RFC3986 unreserved and must NOT be encoded
        // (encoding it is the other classic Aliyun signature failure).
        assert_eq!(percent_encode("*"), "%2A");
        assert_eq!(percent_encode("/"), "%2F");
        assert_eq!(percent_encode("~"), "~");
        assert_eq!(percent_encode("a+b"), "a%2Bb");
        assert_eq!(percent_encode("签名"), "%E7%AD%BE%E5%90%8D");
    }

    #[test]
    fn canonical_query_sorts_keys_before_encoding() {
        // Aliyun spec: sort by (encoded) parameter name.
        let canonical = canonical_query([("Format", "JSON"), ("Action", "SendSms")].into_iter());
        assert_eq!(canonical, "Action=SendSms&Format=JSON");
    }

    #[test]
    fn string_to_sign_wraps_get_and_encoded_slide() {
        let canonical = canonical_query([("Action", "SendSms"), ("Format", "JSON")].into_iter());
        let sts = aliyun_string_to_sign(&canonical);
        assert_eq!(sts, "GET&%2F&Action%3DSendSms%26Format%3DJSON");
    }

    /// Fixed vector computed independently (python hmac/sha1/base64); anchors signature composition.
    #[test]
    fn aliyun_signature_matches_independent_fixed_vector() {
        let sts = "GET&%2F&Action%3DSendSms%26Format%3DJSON";
        assert_eq!(
            aliyun_signature("testsecret", sts),
            "780EkZgUyhWEJx0pp/JJZyKHZNo="
        );
    }

    #[test]
    fn aliyun_signed_query_places_signature_first_and_signs_rest() {
        let client = AliyunSmsClient::new(
            "testid".to_string(),
            "testsecret".to_string(),
            "测试签名".to_string(),
            "SMS_123".to_string(),
            None,
        )
        .unwrap();
        let query =
            client.build_signed_query("13800138000", "123456", "nonce-1", "2016-02-23T12:46:24Z");
        assert!(query.starts_with("Signature="));
        let rest = &query["Signature=".len()..];
        let amp = rest
            .find('&')
            .expect("canonical query follows the signature");
        let (sig_value, canonical) = rest.split_at(amp);
        let canonical = &canonical[1..];
        let sts = aliyun_string_to_sign(canonical);
        let expected = percent_encode(&aliyun_signature("testsecret", &sts));
        assert_eq!(sig_value, expected);
        let names: Vec<&str> = canonical
            .split('&')
            .map(|p| p.split('=').next().unwrap())
            .collect();
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(names, sorted, "query pairs must stay canonically sorted");
        assert!(query.contains("TemplateParam="));
        assert!(canonical.contains("123456"));
    }

    #[test]
    fn aliyun_number_adaptation_strips_country_code_or_rejects() {
        assert_eq!(
            to_aliyun_domestic_number("+8613800138000"),
            Some("13800138000")
        );
        // International numbers are the Twilio channel's job.
        assert_eq!(to_aliyun_domestic_number("+12125551234"), None);
        assert_eq!(to_aliyun_domestic_number("+8612345"), None);
        assert_eq!(to_aliyun_domestic_number("13800138000"), None);
    }

    #[test]
    fn twilio_basic_auth_header_is_sid_colon_token() {
        let client = TwilioSmsClient::new(
            "ACsid".to_string(),
            "tok".to_string(),
            "+15550001111".to_string(),
            "HXabc".to_string(),
            None,
        )
        .unwrap();
        assert_eq!(client.authorization_header(), "Basic QUNzaWQ6dG9r");
    }

    #[test]
    fn twilio_messages_url_honors_base_url_override() {
        let client = TwilioSmsClient::new(
            "ACsid".to_string(),
            "tok".to_string(),
            "+15550001111".to_string(),
            "HXabc".to_string(),
            Some("http://127.0.0.1:9999".to_string()),
        )
        .unwrap();
        assert_eq!(
            client.messages_url(),
            "http://127.0.0.1:9999/2010-04-01/Accounts/ACsid/Messages.json"
        );
    }

    /// WHY: US-SP-004 — Twilio Content API requires `ContentVariables` in the form body;
    /// sending `Variables` silently fails to populate template placeholders.
    #[tokio::test]
    async fn twilio_send_uses_content_variables_not_variables() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/2010-04-01/Accounts/ACtest123/Messages.json"))
            .and(header(
                "Authorization",
                "Basic QUN0ZXN0MTIzOnN1cGVyLXNlY3JldC10b2tlbg==",
            ))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "sid": "SM12345"
            })))
            .expect(1)
            .mount(&server)
            .await;

        let client = TwilioSmsClient::new(
            "ACtest123".to_string(),
            "super-secret-token".to_string(),
            "+15550001111".to_string(),
            "HXtemplate01".to_string(),
            Some(server.uri()),
        )
        .unwrap();

        client
            .send("+12125551234", "123456")
            .await
            .expect("Twilio send must succeed");

        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 1);
        let body = String::from_utf8(requests[0].body.clone()).unwrap();
        let parsed: BTreeMap<String, String> =
            reqwest::Url::parse(&format!("http://twilio.test/?{body}"))
                .unwrap()
                .query_pairs()
                .into_owned()
                .collect();
        assert_eq!(parsed.get("To").map(String::as_str), Some("+12125551234"));
        assert_eq!(parsed.get("From").map(String::as_str), Some("+15550001111"));
        assert_eq!(
            parsed.get("ContentSid").map(String::as_str),
            Some("HXtemplate01")
        );
        assert_eq!(
            parsed.get("ContentVariables").map(String::as_str),
            Some(r#"{"1":"123456"}"#)
        );
        assert!(
            !parsed.contains_key("Variables"),
            "legacy invalid `Variables` key must never be sent"
        );
    }

    /// WHY: security — upstream errors from Twilio or Aliyun must never leak credentials.
    #[tokio::test]
    async fn twilio_and_aliyun_upstream_error_redacts_secrets() {
        let server = MockServer::start().await;
        let twilio_secret = "twilio-ultra-secret-xyz";
        let aliyun_secret = "aliyun-ultra-secret-abc";

        Mock::given(method("POST"))
            .and(path("/2010-04-01/Accounts/ACerr/Messages.json"))
            .respond_with(ResponseTemplate::new(500).set_body_string(twilio_secret))
            .mount(&server)
            .await;

        let twilio = TwilioSmsClient::new(
            "ACerr".to_string(),
            twilio_secret.to_string(),
            "+15550001111".to_string(),
            "HXerr".to_string(),
            Some(server.uri()),
        )
        .unwrap();
        let err = twilio.send("+12125551234", "123456").await.unwrap_err();
        assert!(
            !err.to_string().contains(twilio_secret),
            "twilio error leaked secret: {err}"
        );

        Mock::given(method("GET"))
            .and(path("/"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "Code": "InvalidAccessKeyId",
                "Message": format!("bad key {aliyun_secret}")
            })))
            .mount(&server)
            .await;

        let aliyun = AliyunSmsClient::new(
            "LTAIerr".to_string(),
            aliyun_secret.to_string(),
            "Sign".to_string(),
            "SMS_ERR".to_string(),
            Some(server.uri()),
        )
        .unwrap();
        let err = aliyun.send("+8613800138000", "123456").await.unwrap_err();
        assert!(
            !err.to_string().contains(aliyun_secret),
            "aliyun error leaked secret: {err}"
        );
    }

    /// WHY: US-SP-006 — template selection must strictly follow
    /// `account.locale > Accept-Language (q-sorted) > client.default_locale > channel.default_locale > default_template_id`,
    /// never mix Simplified and Traditional Chinese, and never switch providers on missing locale.
    #[test]
    fn sms_template_locale_precedence_and_fallback() {
        let mut templates = BTreeMap::new();
        templates.insert("en".to_string(), "HX_EN".to_string());
        templates.insert("zh-CN".to_string(), "HX_ZH_CN".to_string());
        templates.insert("zh-TW".to_string(), "HX_ZH_TW".to_string());
        templates.insert("ja".to_string(), "HX_JA".to_string());

        let channel = SmsChannelStored {
            id: "intl".to_string(),
            name: "International".to_string(),
            provider: "twilio".to_string(),
            aliyun_access_key_id: None,
            aliyun_sign_name: None,
            twilio_account_sid: Some("AC1".to_string()),
            twilio_from: Some("+15550001111".to_string()),
            default_locale: "en".to_string(),
            default_template_id: "HX_DEFAULT".to_string(),
            templates,
            base_url: None,
        };

        // 1. user_locale beats Accept-Language and client_default_locale.
        assert_eq!(
            resolve_channel_template(
                &channel,
                &SmsLocalePreference {
                    user_locale: Some("ja-JP"),
                    request_accept_language: Some("zh-CN,en;q=0.8"),
                    client_default_locale: Some("en"),
                }
            ),
            ("ja".to_string(), "HX_JA".to_string())
        );

        // 2. Accept-Language q-weight order wins when user_locale is absent.
        assert_eq!(
            resolve_channel_template(
                &channel,
                &SmsLocalePreference {
                    user_locale: None,
                    request_accept_language: Some("fr-FR;q=0.5,zh-Hant-HK;q=0.9,zh-CN;q=0.7"),
                    client_default_locale: Some("en"),
                }
            ),
            ("zh-TW".to_string(), "HX_ZH_TW".to_string())
        );

        // 3. client_default_locale used when user_locale & Accept-Language absent or unmapped.
        assert_eq!(
            resolve_channel_template(
                &channel,
                &SmsLocalePreference {
                    user_locale: Some("de-DE"),
                    request_accept_language: Some("es-ES"),
                    client_default_locale: Some("zh-Hans-SG"),
                }
            ),
            ("zh-CN".to_string(), "HX_ZH_CN".to_string())
        );

        // 4. Simplified vs Traditional Chinese must NOT mix.
        let mut simplified_only = channel.clone();
        simplified_only.templates.remove("zh-TW");
        assert_eq!(
            resolve_channel_template(
                &simplified_only,
                &SmsLocalePreference {
                    user_locale: Some("zh-TW"),
                    request_accept_language: None,
                    client_default_locale: None,
                }
            ),
            ("en".to_string(), "HX_EN".to_string())
        );

        // 5. Complete miss falls back to channel.default_template_id without failing.
        let mut bare_channel = channel;
        bare_channel.templates.clear();
        bare_channel.default_locale = "en".to_string();
        assert_eq!(
            resolve_channel_template(
                &bare_channel,
                &SmsLocalePreference {
                    user_locale: Some("ko-KR"),
                    request_accept_language: None,
                    client_default_locale: None,
                }
            ),
            ("en".to_string(), "HX_DEFAULT".to_string())
        );
    }

    fn full_aliyun_config() -> SmsConfig {
        SmsConfig {
            provider: "aliyun".to_string(),
            aliyun_access_key_id: Some("id".to_string()),
            aliyun_access_key_secret: Some("secret".to_string()),
            aliyun_sign_name: Some("sign".to_string()),
            aliyun_template_code: Some("SMS_1".to_string()),
            ..SmsConfig::default()
        }
    }

    #[test]
    fn complete_aliyun_config_builds_provider() {
        assert!(full_aliyun_config().build_provider().is_ok());
    }

    #[test]
    fn missing_aliyun_secret_cannot_build_provider() {
        let mut cfg = full_aliyun_config();
        cfg.aliyun_access_key_secret = None;
        assert!(matches!(cfg.build_provider(), Err(SmsError::NotConfigured)));
        // Empty string counts as missing (the masked-echo write path).
        cfg.aliyun_access_key_secret = Some(String::new());
        assert!(matches!(cfg.build_provider(), Err(SmsError::NotConfigured)));
    }

    #[test]
    fn unknown_provider_cannot_build() {
        let mut cfg = full_aliyun_config();
        cfg.provider = "tencent".to_string();
        assert!(matches!(cfg.build_provider(), Err(SmsError::NotConfigured)));
    }

    #[tokio::test]
    async fn sms_status_counts_missing_fields_per_provider() {
        let (handle, pool, _sea) = herald_test_db::create_isolated_schema_database(2).await;
        let realm = "sms-status-realm";
        sqlx::query("INSERT INTO realm (id, name) VALUES ($1, 'SMS Realm')")
            .bind(realm)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO realm_config (realm_id, config_type, config_key, config_value, enabled)
             VALUES ($1, 'sms', 'provider', 'aliyun', true)",
        )
        .bind(realm)
        .execute(&pool)
        .await
        .unwrap();

        let status = SmsService::config_status(&pool, realm).await.unwrap();
        assert!(!status.configured);
        assert_eq!(status.mode, "legacy");
        assert_eq!(status.provider.as_deref(), Some("aliyun"));
        assert!(
            status
                .missing_fields
                .contains(&"aliyun_access_key_id".to_string())
        );
        assert!(
            status
                .missing_fields
                .contains(&"aliyun_template_code".to_string())
        );

        for (key, value) in [
            ("aliyun_access_key_id", "id"),
            ("aliyun_access_key_secret", "secret"),
            ("aliyun_sign_name", "sign"),
            ("aliyun_template_code", "SMS_1"),
        ] {
            sqlx::query(
                "INSERT INTO realm_config (realm_id, config_type, config_key, config_value, enabled)
                 VALUES ($1, 'sms', $2, $3, true)",
            )
            .bind(realm)
            .bind(key)
            .bind(value)
            .execute(&pool)
            .await
            .unwrap();
        }
        let status = SmsService::config_status(&pool, realm).await.unwrap();
        assert!(status.configured, "missing: {:?}", status.missing_fields);
        assert_eq!(status.mode, "legacy");
        assert!(SmsService::is_sms_configured(&pool, realm).await.unwrap());

        sqlx::query("UPDATE realm_config SET config_value = 'pigeon' WHERE realm_id = $1 AND config_key = 'provider'")
            .bind(realm)
            .execute(&pool)
            .await
            .unwrap();
        let status = SmsService::config_status(&pool, realm).await.unwrap();
        assert!(!status.configured);

        handle.teardown().await;
    }

    /// WHY: US-SP-005 — routed mode matches destination region to its assigned channel,
    /// rejects unlisted regions fail-closed without switching channels, and leaves legacy
    /// single-channel realms untouched.
    #[tokio::test]
    async fn sms_routing_matches_region_and_blocks_unlisted_regions() {
        let (handle, pool, _sea) = herald_test_db::create_isolated_schema_database(2).await;
        let realm = "sms-routing-unit-realm";
        sqlx::query("INSERT INTO realm (id, name) VALUES ($1, 'Routing Realm')")
            .bind(realm)
            .execute(&pool)
            .await
            .unwrap();

        let aliyun_mock = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "Code": "OK",
                "Message": "OK"
            })))
            .expect(1)
            .mount(&aliyun_mock)
            .await;

        let twilio_mock = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/2010-04-01/Accounts/AC_INTL/Messages.json"))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "sid": "SM_INTL"
            })))
            .expect(1)
            .mount(&twilio_mock)
            .await;

        let routing = SmsRoutingConfigStored {
            channels: vec![
                SmsChannelStored {
                    id: "cn-aliyun".to_string(),
                    name: "China Aliyun".to_string(),
                    provider: "aliyun".to_string(),
                    aliyun_access_key_id: Some("LTAI_CN".to_string()),
                    aliyun_sign_name: Some("HeraldCN".to_string()),
                    twilio_account_sid: None,
                    twilio_from: None,
                    default_locale: "zh-CN".to_string(),
                    default_template_id: "SMS_CN_DEFAULT".to_string(),
                    templates: BTreeMap::from([("zh-CN".to_string(), "SMS_CN_ZH".to_string())]),
                    base_url: Some(aliyun_mock.uri()),
                },
                SmsChannelStored {
                    id: "intl-twilio".to_string(),
                    name: "Global Twilio".to_string(),
                    provider: "twilio".to_string(),
                    aliyun_access_key_id: None,
                    aliyun_sign_name: None,
                    twilio_account_sid: Some("AC_INTL".to_string()),
                    twilio_from: Some("+15550001111".to_string()),
                    default_locale: "en".to_string(),
                    default_template_id: "HX_EN_DEFAULT".to_string(),
                    templates: BTreeMap::from([("fr".to_string(), "HX_FR".to_string())]),
                    base_url: Some(twilio_mock.uri()),
                },
            ],
            routes: vec![
                SmsRegionRouteStored {
                    id: "route-cn".to_string(),
                    name: "Mainland China".to_string(),
                    regions: vec!["CN".to_string()],
                    channel_id: "cn-aliyun".to_string(),
                },
                SmsRegionRouteStored {
                    id: "route-na".to_string(),
                    name: "North America".to_string(),
                    regions: vec!["US".to_string(), "CA".to_string()],
                    channel_id: "intl-twilio".to_string(),
                },
            ],
        };

        let _ = herald_infra::secret_sealing::init_secret_sealing("unit-test-sms-sealing-secret");
        for (key, value, is_secret) in [
            (
                SMS_ROUTING_CONFIG_KEY.to_string(),
                serde_json::to_string(&routing).unwrap(),
                false,
            ),
            (
                sms_channel_secret_key("cn-aliyun"),
                herald_infra::secret_sealing::seal_secret("aliyun-secret").unwrap(),
                true,
            ),
            (
                sms_channel_secret_key("intl-twilio"),
                herald_infra::secret_sealing::seal_secret("twilio-secret").unwrap(),
                true,
            ),
        ] {
            sqlx::query(
                "INSERT INTO realm_config (realm_id, config_type, config_key, config_value, is_secret, enabled)
                 VALUES ($1, 'sms', $2, $3, $4, true)",
            )
            .bind(realm)
            .bind(key)
            .bind(value)
            .bind(is_secret)
            .execute(&pool)
            .await
            .unwrap();
        }

        let status = SmsService::config_status(&pool, realm).await.unwrap();
        assert!(status.configured);
        assert_eq!(status.mode, "routed");
        assert_eq!(status.channel_count, 2);
        assert_eq!(status.route_count, 2);
        assert_eq!(status.allowed_regions, vec!["CA", "CN", "US"]);

        // CN -> Aliyun
        let cn_res = SmsService::send_otp_routed(
            &pool,
            realm,
            "+8613800138000",
            "CN",
            "123456",
            SmsLocalePreference::default(),
        )
        .await
        .unwrap();
        assert_eq!(cn_res.channel_id.as_deref(), Some("cn-aliyun"));
        assert_eq!(cn_res.provider, "aliyun");
        assert_eq!(cn_res.template_id, "SMS_CN_ZH");

        // CA (+1 shared calling code) -> Twilio with fr template
        let ca_res = SmsService::send_otp_routed(
            &pool,
            realm,
            "+14165551234",
            "CA",
            "654321",
            SmsLocalePreference {
                user_locale: Some("fr-CA"),
                request_accept_language: None,
                client_default_locale: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(ca_res.channel_id.as_deref(), Some("intl-twilio"));
        assert_eq!(ca_res.provider, "twilio");
        assert_eq!(ca_res.resolved_locale, "fr");
        assert_eq!(ca_res.template_id, "HX_FR");

        // GB is NOT in the whitelist -> RegionNotAllowed, zero upstream calls.
        let gb_err = SmsService::resolve_route(&pool, realm, "+442079460958", "GB")
            .await
            .err()
            .expect("unlisted region GB must be rejected");
        assert!(
            matches!(gb_err, SmsError::RegionNotAllowed(ref r) if r == "GB"),
            "unexpected error: {gb_err}"
        );

        handle.teardown().await;
    }
}
