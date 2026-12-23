use serde::{Deserialize, Serialize};

/// High-level category for audit events.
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

/// Specific action that was performed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AuditAction {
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
    /// An authenticated caller was denied an operation by the permission
    /// gate (403). Recorded best-effort by the `require_permission` choke
    /// points so failed authorization attempts are auditable (audit PRD
    /// §4.2: 权限不足等失败操作同样产生审计事件).
    #[serde(rename = "rbac.permission_denied")]
    PermissionDenied,
    #[serde(rename = "realm.create")]
    RealmCreate,
    #[serde(rename = "realm.rbac_init")]
    RealmRbacInit,
    /// Non-payment realm config row written via the generic configs API
    /// (SMTP, LDAP, Turnstile, registration policy, white-label, ...).
    /// Payment providers keep their dedicated `payment_config.*` actions.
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
    /// IAP client receipt submission (Apple jwsRepresentation / Google
    /// purchaseToken) verified and fulfilled.
    #[serde(rename = "iap.receipt_submit")]
    IapReceiptSubmit,
    /// IAP server-driven lifecycle event processed (Apple notification or
    /// Google reconciliation replay): purchase / renewal / expiration /
    /// refund / status change.
    #[serde(rename = "iap.notification")]
    IapNotification,
    #[serde(rename = "oauth_config.create")]
    OAuthConfigCreate,
    #[serde(rename = "oauth_config.update")]
    OAuthConfigUpdate,
    #[serde(rename = "oauth_config.delete")]
    OAuthConfigDelete,
    /// An OIDC id_token was issued during an authorization-code exchange
    /// requested with the `openid` scope.
    #[serde(rename = "oidc.id_token_issue")]
    OidcIdTokenIssue,
    /// Platform-level OIDC signing key rotated (new Active key promoted,
    /// previous key enters its retained overlap window).
    #[serde(rename = "oidc.signing_key_rotate")]
    OidcSigningKeyRotate,
    #[serde(rename = "passkey_config.update")]
    PasskeyConfigUpdate,
    #[serde(rename = "totp_config.update")]
    TotpConfigUpdate,
    #[serde(rename = "email_otp_config.update")]
    EmailOtpConfigUpdate,
    /// Details carry the new `enabled` flag. A disable must stay traceable:
    /// it stops consent collection for the realm.
    #[serde(rename = "legal_consent_config.update")]
    LegalConsentConfigUpdate,
    /// Enable requires a configured SMS channel (fail-closed).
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
    /// Webhook subscription management face. Details carry the endpoint /
    /// categories / status transition — never the signing secret.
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
    /// System actor: delivery pipeline auto-paused a subscription after
    /// sustained failures. Details carry the failure count and a truncated
    /// last error.
    #[serde(rename = "webhook_subscription.auto_paused")]
    WebhookSubscriptionAutoPaused,
    /// Realm-level user-attribute definition lifecycle (user-attributes).
    /// Details carry the post-change switch summary — never user values.
    #[serde(rename = "user_attribute_definition.create")]
    UserAttributeDefinitionCreate,
    #[serde(rename = "user_attribute_definition.update")]
    UserAttributeDefinitionUpdate,
    #[serde(rename = "user_attribute_definition.delete")]
    UserAttributeDefinitionDelete,
    /// Realm-level whitelist row for a trusted external MCP server resource.
    /// Details carry the resourceUri and the changed fields — never scope
    /// contents beyond what an admin entered.
    #[serde(rename = "mcp_resource.create")]
    McpResourceCreate,
    #[serde(rename = "mcp_resource.update")]
    McpResourceUpdate,
    #[serde(rename = "mcp_resource.delete")]
    McpResourceDelete,
    /// User-attribute value writes. Details carry the changed attribute
    /// NAMES only — values never enter the audit log (audit PRD).
    #[serde(rename = "user_attribute.admin_set")]
    UserAttributeAdminSet,
    #[serde(rename = "user_attribute.ext_set")]
    UserAttributeExtSet,
    #[serde(rename = "user_attribute.self_set")]
    UserAttributeSelfSet,
}

/// Type of the target entity an audit event refers to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditTargetType {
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

/// Outcome of the audited operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditResult {
    Success,
    Failure,
}

/// What kind of actor performed the operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActorType {
    User,
    Admin,
    System,
    /// An application backend acting through its bound API key on the ext
    /// face. `actor_id` carries the bound Client App's `client_id`.
    Client,
}
