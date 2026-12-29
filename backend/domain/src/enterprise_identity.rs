use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

pub mod error_codes {
    pub const ENTERPRISE_IDENTITY_DISABLED: &str = "enterprise_identity_disabled";
    pub const NO_LOGIN_METHOD_AVAILABLE: &str = "no_login_method_available";
    pub const LOGIN_METHOD_CONFLICT: &str = "login_method_conflict";
    pub const ORG_ADMIN_PROTECTION_VIOLATED: &str = "org_admin_protection_violated";
    pub const ENTERPRISE_ORG_ACCESS_DENIED: &str = "enterprise_org_access_denied";
    pub const SCIM_USER_NOT_PROVISIONED: &str = "scim_user_not_provisioned";
    pub const SCIM_PAUSED: &str = "scim_paused";
    pub const IDENTITY_LINK_CONFLICT: &str = "identity_link_conflict";
    pub const SAML_RESPONSE_INVALID: &str = "saml_response_invalid";
    pub const SAML_RESPONSE_REPLAYED: &str = "saml_response_replayed";
    pub const ORG_LDAP_UNAVAILABLE: &str = "org_ldap_unavailable";
    pub const EMAIL_DELIVERY_FAILED: &str = "email_delivery_failed";
    pub const VERSION_CONFLICT: &str = "version_conflict";
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum EnterpriseProtocol {
    Saml,
    Scim,
    Ldap,
}

impl EnterpriseProtocol {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Saml => "saml",
            Self::Scim => "scim",
            Self::Ldap => "ldap",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "saml" => Some(Self::Saml),
            "scim" => Some(Self::Scim),
            "ldap" => Some(Self::Ldap),
            _ => None,
        }
    }

    pub const fn is_login_method(self) -> bool {
        matches!(self, Self::Saml | Self::Ldap)
    }

    pub const fn conflicting_login_method(self) -> Option<Self> {
        match self {
            Self::Saml => Some(Self::Ldap),
            Self::Ldap => Some(Self::Saml),
            Self::Scim => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SamlIdpCertificate {
    pub pem: String,
    pub fingerprint_sha256: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub not_after: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub added_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SamlIdpCertificateSummary {
    pub fingerprint_sha256: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub not_after: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub added_at: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SamlConnectionConfig {
    #[serde(default)]
    pub idp_entity_id: Option<String>,
    #[serde(default)]
    pub sso_url: Option<String>,
    #[serde(default)]
    pub idp_metadata_xml: Option<String>,
    #[serde(default)]
    pub idp_certificates: Vec<SamlIdpCertificate>,
    #[serde(default)]
    pub name_id_format: Option<String>,
    #[serde(default)]
    pub stable_id_attribute: Option<String>,
    #[serde(default)]
    pub email_attribute: Option<String>,
    #[serde(default)]
    pub display_name_attribute: Option<String>,
    #[serde(default)]
    pub sp_entity_id: Option<String>,
    #[serde(default)]
    pub acs_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScimConnectionConfig {
    /// True once SCIM has ever been enabled for this organization; keeps login
    /// gated by directory records even when paused.
    #[serde(default)]
    pub ever_enabled: bool,
    #[serde(default = "default_scim_stable_id_source")]
    pub stable_id_source: String,
}

impl Default for ScimConnectionConfig {
    fn default() -> Self {
        Self {
            ever_enabled: false,
            stable_id_source: default_scim_stable_id_source(),
        }
    }
}

fn default_scim_stable_id_source() -> String {
    "externalId".to_string()
}

#[derive(Debug, Clone)]
pub struct OrgIdentityConnection {
    pub id: Uuid,
    pub realm_id: String,
    pub client_app_id: Uuid,
    pub org_id: Uuid,
    pub protocol: EnterpriseProtocol,
    pub enabled: bool,
    pub paused: bool,
    pub config_json: serde_json::Value,
    pub secret_ciphertext: Option<Vec<u8>>,
    pub secret_key_version: i32,
    pub version: i32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct ScimTokenMetadata {
    pub id: Uuid,
    pub connection_id: Uuid,
    pub token_prefix: String,
    pub status: String,
    pub last_used_at: Option<DateTime<Utc>>,
    pub revoked_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct IssuedScimToken {
    pub token: String,
    pub token_prefix: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct ScimAuthContext {
    pub token_id: Uuid,
    pub connection_id: Uuid,
    pub realm_id: String,
    pub client_app_id: Uuid,
    pub org_id: Uuid,
    pub enabled: bool,
    pub paused: bool,
}

#[derive(Debug, Clone)]
pub struct OrgIdentityLink {
    pub id: Uuid,
    pub realm_id: String,
    pub client_app_id: Uuid,
    pub org_id: Uuid,
    pub protocol: EnterpriseProtocol,
    pub external_subject: String,
    pub user_id: Uuid,
    pub email_at_link: Option<String>,
    pub display_name: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct ScimUserRecord {
    pub id: Uuid,
    pub org_id: Uuid,
    pub realm_id: String,
    pub external_id: Option<String>,
    pub user_name: String,
    pub directory_email: Option<String>,
    pub display_name: Option<String>,
    pub active: bool,
    pub deleted_at: Option<DateTime<Utc>>,
    pub linked_user_id: Option<Uuid>,
    pub pending_link_conflict: bool,
    pub is_placeholder_account: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct ScimGroupRecord {
    pub id: Uuid,
    pub org_id: Uuid,
    pub realm_id: String,
    pub external_id: Option<String>,
    pub display_name: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DenialReason {
    ScimDeactivated,
    ScimDeleted,
}

impl DenialReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ScimDeactivated => "scim_deactivated",
            Self::ScimDeleted => "scim_deleted",
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum EnterpriseIdentityError {
    #[error("enterprise identity is disabled")]
    Disabled,
    #[error("organization or connection not found")]
    NotFound,
    #[error("version conflict: connection has been modified by another request")]
    VersionConflict,
    #[error("another login method is already enabled for this organization")]
    LoginMethodConflict,
    #[error("operation would remove the organization owner or last admin")]
    OrgAdminProtectionViolated,
    #[error("identity link conflict: subject or account already linked")]
    IdentityLinkConflict,
    #[error("uniqueness conflict: {0}")]
    UniquenessConflict(String),
    #[error("scim directory is paused or disabled")]
    ScimPaused,
    #[error("invalid request: {0}")]
    InvalidInput(String),
    #[error("database error: {0}")]
    Database(String),
}

impl EnterpriseIdentityError {
    pub const fn error_code(&self) -> &'static str {
        match self {
            Self::Disabled => error_codes::ENTERPRISE_IDENTITY_DISABLED,
            Self::NotFound => error_codes::NO_LOGIN_METHOD_AVAILABLE,
            Self::VersionConflict => error_codes::VERSION_CONFLICT,
            Self::LoginMethodConflict => error_codes::LOGIN_METHOD_CONFLICT,
            Self::OrgAdminProtectionViolated => error_codes::ORG_ADMIN_PROTECTION_VIOLATED,
            Self::IdentityLinkConflict => error_codes::IDENTITY_LINK_CONFLICT,
            Self::UniquenessConflict(_) => "uniqueness_conflict",
            Self::ScimPaused => error_codes::SCIM_PAUSED,
            Self::InvalidInput(_) => "invalid_input",
            Self::Database(_) => "database_error",
        }
    }
}

pub fn ensure_login_method_exclusive(
    target: EnterpriseProtocol,
    other_enabled: bool,
) -> Result<(), EnterpriseIdentityError> {
    if target.is_login_method() && other_enabled {
        return Err(EnterpriseIdentityError::LoginMethodConflict);
    }
    Ok(())
}

pub fn sp_urls(base_url: &str, realm_id: &str, org_id: Uuid) -> (String, String) {
    let base = base_url.trim_end_matches('/');
    let entity_id = format!("{base}/api/auth/saml/{realm_id}/{org_id}");
    let acs_url = format!("{entity_id}/acs");
    (entity_id, acs_url)
}

pub fn sp_metadata_xml(entity_id: &str, acs_url: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<md:EntityDescriptor xmlns:md="urn:oasis:names:tc:SAML:2.0:metadata" entityID="{entity_id}">
  <md:SPSSODescriptor AuthnRequestsSigned="false" WantAssertionsSigned="true" protocolSupportEnumeration="urn:oasis:names:tc:SAML:2.0:protocol">
    <md:NameIDFormat>urn:oasis:names:tc:SAML:1.1:nameid-format:unspecified</md:NameIDFormat>
    <md:AssertionConsumerService Binding="urn:oasis:names:tc:SAML:2.0:bindings:HTTP-POST" Location="{acs_url}" index="0" isDefault="true"/>
  </md:SPSSODescriptor>
</md:EntityDescriptor>"#
    )
}

pub fn normalize_email(raw: &str) -> String {
    raw.trim().to_ascii_lowercase()
}

pub fn validate_saml_cert_count(count: usize) -> Result<(), EnterpriseIdentityError> {
    if count > 2 {
        return Err(EnterpriseIdentityError::InvalidInput(
            "at most 2 IdP signing certificates may be active simultaneously".to_string(),
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScimEqualityFilter {
    ExternalId(String),
    UserName(String),
    DisplayName(String),
}

pub fn parse_scim_user_filter(raw: &str) -> Result<ScimEqualityFilter, EnterpriseIdentityError> {
    let (attr, value) = parse_single_eq_filter(raw)?;
    match attr.to_ascii_lowercase().as_str() {
        "externalid" => Ok(ScimEqualityFilter::ExternalId(value)),
        "username" => Ok(ScimEqualityFilter::UserName(value)),
        _ => Err(EnterpriseIdentityError::InvalidInput(format!(
            "unsupported Users filter attribute '{attr}'"
        ))),
    }
}

pub fn parse_scim_group_filter(raw: &str) -> Result<ScimEqualityFilter, EnterpriseIdentityError> {
    let (attr, value) = parse_single_eq_filter(raw)?;
    match attr.to_ascii_lowercase().as_str() {
        "displayname" => Ok(ScimEqualityFilter::DisplayName(value)),
        _ => Err(EnterpriseIdentityError::InvalidInput(format!(
            "unsupported Groups filter attribute '{attr}'"
        ))),
    }
}

fn parse_single_eq_filter(raw: &str) -> Result<(String, String), EnterpriseIdentityError> {
    let trimmed = raw.trim();
    let mut parts = trimmed.splitn(3, char::is_whitespace);
    let attr = parts
        .next()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| EnterpriseIdentityError::InvalidInput("empty filter".to_string()))?;
    let op = parts.next().ok_or_else(|| {
        EnterpriseIdentityError::InvalidInput("invalid filter syntax".to_string())
    })?;
    if !op.eq_ignore_ascii_case("eq") {
        return Err(EnterpriseIdentityError::InvalidInput(format!(
            "unsupported filter operator '{op}'; only 'eq' is allowed"
        )));
    }
    let rhs = parts
        .next()
        .map(str::trim)
        .ok_or_else(|| EnterpriseIdentityError::InvalidInput("missing filter value".to_string()))?;
    let value = serde_json::from_str::<String>(rhs).map_err(|_| {
        EnterpriseIdentityError::InvalidInput("filter requires one quoted string".to_string())
    })?;
    Ok((attr.to_string(), value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scim_user_filter_allows_only_external_id_and_user_name_eq() {
        assert_eq!(
            parse_scim_user_filter(r#"externalId eq "ext-123""#).unwrap(),
            ScimEqualityFilter::ExternalId("ext-123".to_string())
        );
        assert_eq!(
            parse_scim_user_filter(r#"userName eq "alice@acme.com""#).unwrap(),
            ScimEqualityFilter::UserName("alice@acme.com".to_string())
        );
        assert!(parse_scim_user_filter(r#"userName eq "a\"b" or externalId eq "x""#).is_err());
        assert!(parse_scim_user_filter(r#"emails.value eq "a@b.com""#).is_err());
        assert!(parse_scim_user_filter(r#"userName co "alice""#).is_err());
        assert!(parse_scim_user_filter(r#"userName eq "a" and active eq true"#).is_err());
    }

    #[test]
    fn scim_group_filter_allows_only_display_name_eq() {
        assert_eq!(
            parse_scim_group_filter(r#"displayName eq "Engineering""#).unwrap(),
            ScimEqualityFilter::DisplayName("Engineering".to_string())
        );
        assert!(parse_scim_group_filter(r#"externalId eq "g-1""#).is_err());
    }

    #[test]
    fn login_method_exclusivity_rejects_second_enabled_login_method() {
        assert!(ensure_login_method_exclusive(EnterpriseProtocol::Saml, true).is_err());
        assert!(ensure_login_method_exclusive(EnterpriseProtocol::Ldap, true).is_err());
        assert!(ensure_login_method_exclusive(EnterpriseProtocol::Saml, false).is_ok());
        assert!(ensure_login_method_exclusive(EnterpriseProtocol::Scim, true).is_ok());
    }
}
