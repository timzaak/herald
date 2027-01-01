use sqlx::PgPool;
use std::sync::Arc;
use std::time::Instant;

use herald_core::application::{ApplicationService, WebhookService};
use herald_core::domain::legal::LegalService;
use herald_core::domain::organization::services::OrganizationServiceImpl;
use herald_core::domain::payment_attempt::PaymentAttemptService;
use herald_core::domain::user::services::SelfDeleteService;
use herald_core::domain::user::services::admin::{
    AdminUserServiceImpl, RoleAssignmentServiceImpl, UserPermissionServiceImpl,
};
use herald_core::infrastructure::PostgresCustomDomainMappingRepository;
use herald_core::infrastructure::audit::PostgresAuditEventRepository;

use herald_core::infrastructure::authentication::{BrowserTokenStore, ReauthStore};
use herald_core::infrastructure::authorization::CachedPermissionChecker;
use herald_core::infrastructure::authorization::PermissionCache;
use herald_core::infrastructure::authorization::PostgresRoleRepository;
use herald_core::infrastructure::authorization::policies::{
    PermissionBasedBillingPolicy, PermissionBasedPointsPolicy,
};
use herald_core::infrastructure::billing::{
    ConfiguredProviderProductApi, PostgresBillingRepository, PostgresCreditNoteRepository,
    PostgresInvoiceRepository,
};
use herald_core::infrastructure::cache::CacheBackend;
use herald_core::infrastructure::client_api_keys::{ApiKeyCache, ClientApiKeyRepository};
use herald_core::infrastructure::legal::{
    PostgresLegalAgreementRepository, PostgresUserConsentRepository,
};
use herald_core::infrastructure::organization::{
    CachedOrgAuthorizationChecker, PostgresOrgMembershipRepository, PostgresOrganizationRepository,
};
use herald_core::infrastructure::payment_attempt::PostgresPaymentAttemptRepository;
use herald_core::infrastructure::points::PostgresPointsRepository;
use herald_core::infrastructure::purchase::PostgresFulfillmentService;
use herald_core::infrastructure::purchase::PurchaseService;
use herald_core::infrastructure::realm_config::PostgresRealmConfigRepository;
use herald_core::infrastructure::user::{
    PostgresAdminUserRepository, PostgresRolePolicyRepository, PostgresUserRoleRepository,
    repositories::PostgresUserRepository,
};
use herald_core::infrastructure::user_totp::PostgresUserTotpRepository;
use herald_core::infrastructure::webhook_outbound::{
    PostgresOutboundEventRepository, PostgresWebhookSubscriptionRepository,
};
use sea_orm::DatabaseConnection;

pub type AppWebhookOutboundService = herald_core::domain::webhook_outbound::WebhookOutboundService<
    PostgresWebhookSubscriptionRepository,
    PostgresOutboundEventRepository,
>;

pub type AppUserAttributeService = herald_core::domain::user_attributes::UserAttributeService<
    herald_core::infrastructure::user_attributes::PostgresUserAttributeRepository,
    PostgresUserRepository,
    PostgresAuditEventRepository,
>;

type PurchaseServiceImpl = PurchaseService<
    PostgresBillingRepository,
    PostgresPaymentAttemptRepository,
    PostgresFulfillmentService<
        PostgresPointsRepository,
        PostgresBillingRepository,
        PostgresPaymentAttemptRepository,
        PostgresUserRoleRepository,
        CachedPermissionChecker,
    >,
    PostgresUserRoleRepository,
>;

type ProviderProductSyncServiceImpl = herald_core::domain::billing::ProviderProductSyncService<
    PostgresBillingRepository,
    PermissionBasedBillingPolicy,
    ConfiguredProviderProductApi,
>;

pub type AppOrganizationService = OrganizationServiceImpl<
    PostgresOrganizationRepository,
    PostgresOrgMembershipRepository,
    PostgresRoleRepository,
    CachedOrgAuthorizationChecker,
    PostgresAuditEventRepository,
    PostgresUserRepository,
>;

/// Shared assembly of the organization service; the checker gets a dedicated Redis cache with
/// keys/TTL independent from the flat permission cache. Used by production state assembly and the
/// schema-scoped test contexts (only connection handles differ).
pub fn build_org_service(
    db: DatabaseConnection,
    pool: PgPool,
    cache: CacheBackend,
    audit_event_repository: Arc<PostgresAuditEventRepository>,
    user_repository: Arc<PostgresUserRepository>,
) -> anyhow::Result<Arc<AppOrganizationService>> {
    let org_repository = Arc::new(PostgresOrganizationRepository::new(Arc::new(db.clone())));
    let org_membership_repository =
        Arc::new(PostgresOrgMembershipRepository::new(Arc::new(db.clone())));
    let org_role_repository = Arc::new(PostgresRoleRepository::new(Arc::new(db)));
    let org_cache = PermissionCache::new(cache);
    let org_checker = Arc::new(CachedOrgAuthorizationChecker::new(
        pool,
        Arc::new(org_cache),
    ));
    Ok(Arc::new(AppOrganizationService::new(
        org_repository,
        org_membership_repository,
        org_role_repository,
        org_checker,
        audit_event_repository,
        user_repository,
    )))
}

/// AppState for API handlers
#[derive(Clone)]
pub struct AppState {
    pub service: ApplicationService,

    pub pool: PgPool,

    pub db: Arc<DatabaseConnection>,

    pub http_client: reqwest::Client,

    /// Cache backend (Redis by default; in-process moka when
    /// `[cache] backend = "memory"`).
    pub cache: CacheBackend,

    /// Browser-token store backend (Redis Functions or in-process memory).
    pub browser_token_service: Arc<BrowserTokenStore>,

    /// Reauth ticket store backend.
    pub reauth_store: Arc<ReauthStore>,

    pub billing_repository: Arc<PostgresBillingRepository>,

    pub invoice_repository: Arc<PostgresInvoiceRepository>,

    pub credit_note_repository: Arc<PostgresCreditNoteRepository>,

    pub audit_event_repository: Arc<PostgresAuditEventRepository>,

    pub entitlement_mapping_service: Arc<
        herald_core::domain::billing::EntitlementMappingService<
            PostgresBillingRepository,
            PermissionBasedBillingPolicy,
        >,
    >,

    pub provider_product_sync_service: Arc<ProviderProductSyncServiceImpl>,

    pub points_repository: Arc<PostgresPointsRepository>,

    pub points_service: Arc<
        herald_core::domain::points::PointsService<
            PostgresPointsRepository,
            PermissionBasedPointsPolicy,
        >,
    >,

    pub subscription_service: Arc<
        herald_core::domain::points::SubscriptionService<
            PostgresPointsRepository,
            PermissionBasedPointsPolicy,
            PostgresUserRoleRepository,
            CachedPermissionChecker,
        >,
    >,

    pub registration_service:
        Arc<herald_core::domain::points::services::RegistrationService<PostgresPointsRepository>>,

    pub public_base_url: String,

    pub permission_checker: Arc<CachedPermissionChecker>,

    pub app_env: String,

    /// Identity middleware loads the user from here; HTTP handlers should use `Extension<Identity>`.
    pub user_repository: Arc<PostgresUserRepository>,

    pub api_key_cache: ApiKeyCache,

    pub api_key_repo: Arc<ClientApiKeyRepository>,

    pub idempotency_service: Arc<
        herald_core::domain::points::IdempotencyService<
            herald_core::infrastructure::points::CachedIdempotencyStore,
        >,
    >,

    pub webhook_service: Arc<WebhookService>,

    pub startup_time: Instant,

    pub admin_user_service: Arc<
        AdminUserServiceImpl<
            PostgresAdminUserRepository,
            PostgresUserRoleRepository,
            PostgresRolePolicyRepository,
            CachedPermissionChecker,
            PostgresAuditEventRepository,
            BrowserTokenStore,
        >,
    >,

    pub role_assignment_service: Arc<
        RoleAssignmentServiceImpl<
            PostgresUserRoleRepository,
            PostgresRolePolicyRepository,
            CachedPermissionChecker,
        >,
    >,

    pub user_permission_service: Arc<
        UserPermissionServiceImpl<
            PostgresUserRoleRepository,
            PostgresRolePolicyRepository,
            CachedPermissionChecker,
        >,
    >,

    pub payment_attempt_service: Arc<PaymentAttemptService<PostgresPaymentAttemptRepository>>,

    pub payment_attempt_repository: Arc<PostgresPaymentAttemptRepository>,

    pub fulfillment_service: Arc<
        PostgresFulfillmentService<
            PostgresPointsRepository,
            PostgresBillingRepository,
            PostgresPaymentAttemptRepository,
            PostgresUserRoleRepository,
            CachedPermissionChecker,
        >,
    >,

    pub purchase_service: Arc<PurchaseServiceImpl>,

    pub outbound_scim_config: herald_core::domain::identity_center::OutboundScimConfig,
    pub jwt_secret: String,

    pub user_role_repository: Arc<PostgresUserRoleRepository>,

    /// Direct reads validating that `granted_role_ids` on an entitlement mapping belong to the realm
    /// (BE-D02). Direct AppState field, not the `state.service` registry.
    pub role_policy_repository: Arc<PostgresRolePolicyRepository>,

    pub realm_config_repository: Arc<PostgresRealmConfigRepository>,

    pub legal_repository: Arc<PostgresLegalAgreementRepository>,

    pub user_consent_repository: Arc<PostgresUserConsentRepository>,

    /// Public agreements + self consent gate (BE-D08 reuses this from api-auth). Direct AppState
    /// field, not the `state.service` registry.
    pub legal_service: Arc<
        LegalService<
            PostgresLegalAgreementRepository,
            PostgresUserConsentRepository,
            PostgresAuditEventRepository,
        >,
    >,

    /// Soft-delete pipeline (BE-D07): user/profile anonymization + TOTP wipe in-tx, then subscription
    /// cancellation, session revocation and `user.delete` audit post-tx.
    pub self_delete_service: Arc<
        SelfDeleteService<
            PostgresUserRepository,
            PostgresUserTotpRepository,
            PostgresBillingRepository,
            BrowserTokenStore,
            PostgresAuditEventRepository,
        >,
    >,

    /// Request-time query surface for `custom_domain_mapping`, shared by lifecycle handlers (BE-D03)
    /// and host→realm middleware / CORS / ask / resolve (BE-D04/D06/D07). Concrete infra type because
    /// api-base depends on herald-core (which re-exports herald-infra).
    pub custom_domain_mapping_repo: Arc<PostgresCustomDomainMappingRepository>,

    /// CNAME target hostname tenants point their custom login domain at (`cnameTarget`); empty when unset.
    pub custom_domain_cname_target: String,

    /// Shared secret for the Caddy On-Demand TLS ask endpoint; `X-Herald-Ask-Key` is compared against
    /// it (mismatch/missing → 401) and it is validated non-empty at startup.
    pub custom_domain_ask_key: String,

    /// Google JWKS endpoint for One Tap ID Token validation; on AppState (not an env var) so scenario
    /// tests override it on a private copy with wiremock, without process-wide mutation.
    pub google_jwks_url: String,

    /// Apple JWKS endpoint; same overridable-in-tests pattern as `google_jwks_url`.
    pub apple_jwks_url: String,

    /// LDAP authenticator as a trait object so scenario tests swap in a mock.
    pub ldap_authenticator: std::sync::Arc<dyn herald_core::domain::ldap::LdapAuthenticator>,

    /// Platform OIDC signing key store (RS256 id_token signing / JWKS / rotation).
    pub oidc_signing_key_store:
        std::sync::Arc<herald_core::infrastructure::oidc_signing_key::OidcSigningKeyStore>,

    pub org_service: std::sync::Arc<AppOrganizationService>,

    /// Outbound webhook fan-out + subscription management; also injected as
    /// `Arc<dyn OutboundEventPublisher>` into deep billing services that cannot reach handler-layer state.
    pub webhook_outbound: std::sync::Arc<AppWebhookOutboundService>,

    /// User-attribute definition + value service: the single gate behind the admin/ext/self surfaces,
    /// the definition-save conflict check, and the OIDC claim read.
    pub user_attribute_service: std::sync::Arc<AppUserAttributeService>,

    pub external_mcp_resource_repo:
        Arc<herald_core::infrastructure::mcp_resources::PostgresExternalMcpResourceRepository>,

    /// CIMD metadata fetcher as a trait object so scenario tests replace it with a stub.
    pub cimd_metadata_fetcher:
        std::sync::Arc<dyn herald_core::domain::client::cimd::CimdMetadataFetcher>,

    pub enterprise_identity_enabled: bool,

    pub enterprise_identity_repo:
        Arc<herald_core::infrastructure::enterprise_identity::PostgresEnterpriseIdentityRepository>,
}
