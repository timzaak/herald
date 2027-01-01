use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditCategory {
    UserManagement,
    Rbac,
    RealmManagement,
    Auth,
    Billing,
    OAuth,
    Compliance,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AuditAction {
    #[serde(rename = "identity_center.group_create")]
    EicGroupCreate,
    #[serde(rename = "identity_center.group_update")]
    EicGroupUpdate,
    #[serde(rename = "identity_center.group_delete")]
    EicGroupDelete,
    #[serde(rename = "identity_center.group_member_add")]
    EicGroupMemberAdd,
    #[serde(rename = "identity_center.group_member_remove")]
    EicGroupMemberRemove,
    #[serde(rename = "identity_center.assignment_create")]
    EicAppAssignmentCreate,
    #[serde(rename = "identity_center.assignment_delete")]
    EicAppAssignmentDelete,
    #[serde(rename = "identity_center.user_restore")]
    EicUserRestore,
    #[serde(rename = "identity_center.saml_cert_generate")]
    EicSamlIdpCertGenerate,
    #[serde(rename = "identity_center.saml_cert_activate")]
    EicSamlIdpCertActivate,
    #[serde(rename = "identity_center.saml_cert_retire")]
    EicSamlIdpCertRetire,
    #[serde(rename = "identity_center.saml_sp_upsert")]
    EicSamlSpUpsert,
    #[serde(rename = "identity_center.saml_sp_delete")]
    EicSamlSpDelete,
    #[serde(rename = "identity_center.saml_assertion_issue")]
    EicSamlAssertionIssue,
    #[serde(rename = "identity_center.saml_sso_denied")]
    EicSamlSsoDenied,
    #[serde(rename = "identity_center.scim_config_upsert")]
    EicScimConfigUpsert,
    #[serde(rename = "identity_center.scim_conflict_confirm")]
    EicScimConflictConfirm,
    #[serde(rename = "identity_center.scim_conflict_cancel")]
    EicScimConflictCancel,
    #[serde(rename = "identity_center.scim_task_transition")]
    EicScimTaskTransition,

    #[serde(rename = "user.create")]
    UserCreate,
    #[serde(rename = "user.update")]
    UserUpdate,
    #[serde(rename = "user.delete")]
    UserDelete,
    #[serde(rename = "role.create")]
    RoleCreate,
    #[serde(rename = "role.update")]
    RoleUpdate,
    #[serde(rename = "role.delete")]
    RoleDelete,
    #[serde(rename = "permission.create")]
    PermissionCreate,
    #[serde(rename = "permission.update")]
    PermissionUpdate,
    #[serde(rename = "permission.delete")]
    PermissionDelete,
    #[serde(rename = "role.assign")]
    RoleAssign,
    #[serde(rename = "role.unassign")]
    RoleUnassign,
    #[serde(rename = "permission.grant")]
    PermissionGrant,
    #[serde(rename = "permission.revoke")]
    PermissionRevoke,
    /// Denied by the permission gate (403); recorded best-effort by `require_permission` choke points
    #[serde(rename = "rbac.permission_denied")]
    PermissionDenied,
    #[serde(rename = "realm.create")]
    RealmCreate,
    #[serde(rename = "realm.rbac_init")]
    RealmRbacInit,
    #[serde(rename = "realm.delete")]
    RealmDelete,
    /// Non-payment realm config via the generic configs API (payment providers keep dedicated `payment_config.*` actions)
    #[serde(rename = "realm_config.update")]
    RealmConfigUpdate,
    #[serde(rename = "realm_config.delete")]
    RealmConfigDelete,
    #[serde(rename = "auth.login")]
    AuthLogin,
    #[serde(rename = "auth.logout")]
    AuthLogout,
    #[serde(rename = "auth.client_switch")]
    AuthClientSwitch,
    #[serde(rename = "auth.login_failed")]
    AuthLoginFailed,
    #[serde(rename = "payment_config.update")]
    PaymentConfigUpdate,
    #[serde(rename = "payment_config.delete")]
    PaymentConfigDelete,
    #[serde(rename = "payment.webhook")]
    PaymentWebhook,
    #[serde(rename = "payment.replay")]
    PaymentReplay,
    /// IAP client receipt (Apple jwsRepresentation / Google purchaseToken) verified and fulfilled
    #[serde(rename = "iap.receipt_submit")]
    IapReceiptSubmit,
    /// IAP server-driven lifecycle event (Apple notification / Google reconciliation replay)
    #[serde(rename = "iap.notification")]
    IapNotification,
    #[serde(rename = "oauth_config.create")]
    OAuthConfigCreate,
    #[serde(rename = "oauth_config.update")]
    OAuthConfigUpdate,
    #[serde(rename = "oauth_config.delete")]
    OAuthConfigDelete,
    /// OIDC id_token issued during an authorization-code exchange with the `openid` scope
    #[serde(rename = "oidc.id_token_issue")]
    OidcIdTokenIssue,
    /// Platform signing key rotated: new Active key promoted, previous key enters retained overlap window
    #[serde(rename = "oidc.signing_key_rotate")]
    OidcSigningKeyRotate,
    #[serde(rename = "passkey_config.update")]
    PasskeyConfigUpdate,
    #[serde(rename = "totp_config.update")]
    TotpConfigUpdate,
    #[serde(rename = "email_otp_config.update")]
    EmailOtpConfigUpdate,
    /// Details carry the new `enabled` flag; a disable must stay traceable (stops consent collection)
    #[serde(rename = "legal_consent_config.update")]
    LegalConsentConfigUpdate,
    #[serde(rename = "phone_login_config.update")]
    PhoneLoginConfigUpdate,
    /// Details carry the masked phone only — never the raw number.
    #[serde(rename = "phone.bind")]
    PhoneBind,
    /// Reauth ticket consumed.
    #[serde(rename = "phone.unbind")]
    PhoneUnbind,
    /// Details carry the masked old phone and the acting operator.
    #[serde(rename = "phone.admin_unbind")]
    PhoneAdminUnbind,
    /// Details carry masked old → new phones.
    #[serde(rename = "phone.admin_rebind")]
    PhoneAdminRebind,
    #[serde(rename = "passkey.register")]
    PasskeyRegister,
    #[serde(rename = "passkey.delete")]
    PasskeyDelete,
    #[serde(rename = "agreement.consent")]
    AgreementConsent,
    #[serde(rename = "agreement.published")]
    AgreementPublished,
    #[serde(rename = "agreement.reverted")]
    AgreementReverted,
    #[serde(rename = "org.create")]
    OrgCreate,
    #[serde(rename = "org.delete")]
    OrgDelete,
    #[serde(rename = "org.member.upsert")]
    OrgMemberUpsert,
    #[serde(rename = "org.member.remove")]
    OrgMemberRemove,
    /// Details carry endpoint / categories / status transition — never the signing secret
    #[serde(rename = "webhook_subscription.create")]
    WebhookSubscriptionCreate,
    #[serde(rename = "webhook_subscription.update")]
    WebhookSubscriptionUpdate,
    #[serde(rename = "webhook_subscription.delete")]
    WebhookSubscriptionDelete,
    #[serde(rename = "webhook_subscription.rotate_secret")]
    WebhookSubscriptionRotateSecret,
    #[serde(rename = "webhook_subscription.status")]
    WebhookSubscriptionStatus,
    /// System actor: delivery pipeline auto-paused after sustained failures; details carry failure count + truncated last error
    #[serde(rename = "webhook_subscription.auto_paused")]
    WebhookSubscriptionAutoPaused,
    /// Details carry the post-change switch summary — never user values
    #[serde(rename = "user_attribute_definition.create")]
    UserAttributeDefinitionCreate,
    #[serde(rename = "user_attribute_definition.update")]
    UserAttributeDefinitionUpdate,
    #[serde(rename = "user_attribute_definition.delete")]
    UserAttributeDefinitionDelete,
    /// Details carry the resourceUri and changed fields — never scope contents
    #[serde(rename = "mcp_resource.create")]
    McpResourceCreate,
    #[serde(rename = "mcp_resource.update")]
    McpResourceUpdate,
    #[serde(rename = "mcp_resource.delete")]
    McpResourceDelete,
    /// Details carry the changed attribute NAMES only — values never enter the audit log
    #[serde(rename = "user_attribute.admin_set")]
    UserAttributeAdminSet,
    #[serde(rename = "user_attribute.ext_set")]
    UserAttributeExtSet,
    #[serde(rename = "user_attribute.self_set")]
    UserAttributeSelfSet,
    /// Enterprise identity connection configuration updates (secrets excluded)
    #[serde(rename = "enterprise_identity.connection_update")]
    EnterpriseIdentityConnectionUpdate,
    #[serde(rename = "enterprise_identity.connection_toggle")]
    EnterpriseIdentityConnectionToggle,
    #[serde(rename = "enterprise_identity.connection_delete")]
    EnterpriseIdentityConnectionDelete,
    #[serde(rename = "enterprise_identity.scim_token_issue")]
    EnterpriseIdentityScimTokenIssue,
    #[serde(rename = "enterprise_identity.scim_token_revoke")]
    EnterpriseIdentityScimTokenRevoke,
    #[serde(rename = "enterprise_identity.scim_sync")]
    EnterpriseIdentityScimSync,
    #[serde(rename = "enterprise_identity.login")]
    EnterpriseIdentityLogin,
    #[serde(rename = "enterprise_identity.login_denied")]
    EnterpriseIdentityLoginDenied,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditTargetType {
    EmployeeGroup,
    ClientApp,
    SamlIdpCertificate,
    ScimUserLink,
    User,
    Role,
    Permission,
    Realm,
    Session,
    Product,
    OAuthConfig,
    Payment,
    Organization,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditResult {
    Success,
    Failure,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActorType {
    User,
    Admin,
    System,
    /// App backend acting through its bound API key; `actor_id` is the Client App's `client_id`
    Client,
}
