// Lint ratchet (2026-12 cleanup): both lints are fixed to zero in this
// crate's non-test code; test code is exempt because clippy has no
// allow-in-tests switch for them. CI's -D warnings now blocks regressions.
#![cfg_attr(
    not(test),
    warn(clippy::indexing_slicing, clippy::arithmetic_side_effects)
)]

pub mod account;
pub mod audit_event;
pub mod client_api_key;
pub mod client_app;
pub mod credit_bucket;
pub mod credit_bucket_client_app;
pub mod custom_domain_mapping;
pub mod email_templates;
pub mod email_verification_code;
pub mod external_mcp_resource;
pub mod external_resource_grant;
pub mod legal_agreement_draft;
pub mod legal_agreement_version;
pub mod org_memberships;
pub mod organizations;
pub mod payment_attempt;
pub mod payment_attempt_point_rule;
pub mod payment_event;
pub mod payment_refund;
pub mod permissions;
pub mod points_consumption_allocation;
pub mod points_credit_ledger;
pub mod points_distribution_event;
pub mod points_distribution_rule;
pub mod points_grant_record;
pub mod points_grant_schedule;
pub mod points_revocation_record;
pub mod points_transaction;
pub mod points_wallet;
pub mod profile;
pub mod provider;
pub mod provider_entitlement_mapping;
pub mod realm;
pub mod realm_config;
pub mod role_permissions;
pub mod role_policies;
pub mod roles;
pub mod subscription;
pub mod subscription_history;
pub mod user_agreement_consent;
pub mod user_passkey_credential;
pub mod user_roles;
pub mod user_totp_backup_codes;
pub mod user_totp_config;

pub use account::Entity as AccountEntity;
pub use audit_event::Entity as AuditEventEntity;
pub use client_api_key::Entity as ClientApiKeyEntity;
pub use client_app::Entity as ClientAppEntity;
pub use credit_bucket::Entity as CreditBucketEntity;
pub use credit_bucket_client_app::Entity as CreditBucketClientAppEntity;
pub use custom_domain_mapping::Entity as CustomDomainMappingEntity;
pub use email_templates::Entity as EmailTemplatesEntity;
pub use email_verification_code::Entity as EmailVerificationCodeEntity;
pub use legal_agreement_draft::Entity as LegalAgreementDraftEntity;
pub use legal_agreement_version::Entity as LegalAgreementVersionEntity;
pub use org_memberships::Entity as OrgMembershipsEntity;
pub use organizations::Entity as OrganizationsEntity;
pub use payment_attempt::Entity as PaymentAttemptEntity;
pub use payment_attempt_point_rule::Entity as PaymentAttemptPointRuleEntity;
pub use payment_event::Entity as PaymentEventEntity;
pub use payment_refund::Entity as PaymentRefundEntity;
pub use permissions::Entity as PermissionsEntity;
pub use points_consumption_allocation::Entity as PointsConsumptionAllocationEntity;
pub use points_credit_ledger::Entity as PointsCreditLedgerEntity;
pub use points_distribution_event::Entity as PointsDistributionEventEntity;
pub use points_distribution_rule::Entity as PointsDistributionRuleEntity;
pub use points_grant_record::Entity as PointsGrantRecordEntity;
pub use points_grant_schedule::Entity as PointsGrantScheduleEntity;
pub use points_revocation_record::Entity as PointsRevocationRecordEntity;
pub use points_transaction::Entity as PointsTransactionEntity;
pub use points_wallet::Entity as PointsWalletEntity;
pub use profile::Entity as ProfileEntity;
pub use provider::Entity as ProviderEntity;
pub use provider_entitlement_mapping::Entity as ProviderEntitlementMappingEntity;
pub use realm::Entity as RealmEntity;
pub use realm_config::Entity as RealmConfigEntity;
pub use role_permissions::Entity as RolePermissionsEntity;
pub use role_policies::Entity as RolePoliciesEntity;
pub use roles::Entity as RolesEntity;
pub use subscription::Entity as SubscriptionEntity;
pub use subscription_history::Entity as SubscriptionHistoryEntity;
pub use user_agreement_consent::Entity as UserAgreementConsentEntity;
pub use user_passkey_credential::Entity as UserPasskeyCredentialEntity;
pub use user_roles::Entity as UserRolesEntity;
pub use user_totp_backup_codes::Entity as UserTotpBackupCodesEntity;
pub use user_totp_config::Entity as UserTotpConfigEntity;
