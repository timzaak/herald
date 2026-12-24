//! Organization authorization: tiers reuse the flat `roles`/`role_policies` metadata (a tier = a
//! `(realm, client_id)` roles row); membership/checks never read or write flat `user_roles`.

pub mod services;

pub use services::{
    OrgChangeFacts, OrganizationService, OrganizationServiceImpl, evaluate_removal_protections,
    evaluate_upsert_protections, policies_cover,
};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::future::Future;
use uuid::Uuid;

use crate::common::entities::app_errors::CoreError;

/// Seeded lazily per `(realm, client_id)` on first org creation; the `org-` prefix avoids collision
/// with app-defined flat role names.
pub const ORG_TIER_OWNER: &str = "org-owner";
pub const ORG_TIER_ADMIN: &str = "org-admin";
pub const ORG_TIER_MEMBER: &str = "org-member";

pub const BUILTIN_ORG_TIERS: [&str; 3] = [ORG_TIER_OWNER, ORG_TIER_ADMIN, ORG_TIER_MEMBER];

#[derive(Debug, Clone, PartialEq)]
pub struct Organization {
    pub id: Uuid,
    pub realm_id: String,
    pub client_app_id: Uuid,
    pub external_id: String,
    pub name: Option<String>,
    pub owner_user_id: Uuid,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OrgTier {
    pub role_id: Uuid,
    pub name: String,
}

pub type OrgPolicy = (String, String);

/// The application is the trust anchor with full management rights; passing an actor voluntarily
/// narrows it to that user's in-org authority.
#[derive(Debug, Clone)]
pub enum OrgActorOrigin {
    ClientCredential,
    OnBehalfOfUser { user_id: Uuid },
}

/// All repository queries are scoped to `(realm_id, client_app_id)`.
#[derive(Debug, Clone)]
pub struct OrgCallerScope {
    pub realm_id: String,
    pub client_app_id: Uuid,
    pub client_id: String,
    pub client_app_name: String,
    pub api_key_id: String,
    pub origin: OrgActorOrigin,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrgMemberRole {
    pub role_id: Uuid,
    pub role_name: String,
    pub is_owner: bool,
}

/// `MemberDenied` keeps `member: true` distinct from `NonMember` (a disabled account is a member
/// whose checks read as denied).
#[derive(Debug, Clone, PartialEq)]
pub enum OrgCheckOutcome {
    NonMember,
    MemberDenied,
    Member { allowed: bool, tier: OrgTier },
}

#[derive(Debug, Clone)]
pub struct CreateOrgDto {
    pub external_id: String,
    pub name: Option<String>,
    pub owner_user_id: Uuid,
}

#[derive(Debug, Clone)]
pub struct UpsertMemberDto {
    pub user_id: Uuid,
    pub role: String,
    pub actor_user_id: Option<Uuid>,
}

#[derive(Debug, Clone)]
pub struct OrgCreateOutcome {
    pub organization: Organization,
    pub created: bool,
}

#[derive(Debug, Clone)]
pub struct OrgMembershipView {
    pub org_id: Uuid,
    pub user_id: Uuid,
    pub tier: OrgTier,
    pub is_owner: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct OrgMemberDetail {
    pub user_id: Uuid,
    pub email: String,
    pub nickname: Option<String>,
    pub role_id: Uuid,
    pub role_name: String,
    pub created_at: DateTime<Utc>,
}

/// A user's membership joined with its organization, for the user-org list.
#[derive(Debug, Clone)]
pub struct UserOrgDetail {
    pub org_id: Uuid,
    pub external_id: String,
    pub name: Option<String>,
    pub role_id: Uuid,
    pub role_name: String,
    pub is_owner: bool,
    pub created_at: DateTime<Utc>,
}

/// Transactional inputs for `OrgMembershipRepository::upsert_member`. The
/// tier ids are resolved by the domain service; the repository re-evaluates
/// the protection predicates under the organization row lock using
/// [`evaluate_upsert_protections`] so concurrent changes cannot slip past
/// them.
#[derive(Debug, Clone)]
pub struct MemberUpsertPlan {
    pub user_id: Uuid,
    pub target_role_id: Uuid,
    /// Canonical tier name as resolved by the domain service; the repository
    pub target_role_name: String,
    pub admin_tier_role_ids: Vec<Uuid>,
    pub owner_tier_role_id: Uuid,
    /// Previous owner is demoted to the built-in `org-admin` tier
    pub admin_fallback_role_id: Uuid,
    /// `Some` = acting on behalf of a user; the transfer gate re-verifies against the locked owner row
    pub acting_user_id: Option<Uuid>,
}

#[derive(Debug, Clone)]
pub struct MemberRemovalPlan {
    pub user_id: Uuid,
    pub admin_tier_role_ids: Vec<Uuid>,
}

#[derive(Debug, Clone)]
pub struct AppliedMemberChange {
    pub membership: OrgMembershipView,
    pub previous_role_id: Option<Uuid>,
    pub previous_role_name: Option<String>,
    pub owner_transferred: bool,
    pub previous_owner_id: Option<Uuid>,
}

#[derive(Debug, Clone)]
pub struct AppliedRemoval {
    pub removed_role_id: Uuid,
}

#[derive(Debug, Clone)]
pub struct CreateOrgRepoRequest {
    pub realm_id: String,
    pub client_app_id: Uuid,
    pub client_id: String,
    pub external_id: String,
    pub name: Option<String>,
    pub owner_user_id: Uuid,
}

pub trait OrganizationRepository: Send + Sync {
    /// A miss is `CoreError::NotFound` — out-of-scope callers get the same 404 as a missing org
    /// (single implementation point of the existence-probing guard).
    fn find_by_id_in_scope(
        &self,
        realm_id: &str,
        client_app_id: Uuid,
        org_id: Uuid,
    ) -> impl Future<Output = Result<Organization, CoreError>> + Send;

    /// One transaction: seed built-in tiers (first time only), insert org + owner membership.
    /// A replayed `(client_app_id, external_id)` returns the existing org with `created = false`
    /// and does not apply the replayed payload.
    fn create_org(
        &self,
        req: CreateOrgRepoRequest,
    ) -> impl Future<Output = Result<(Organization, bool), CoreError>> + Send;

    fn delete_org(
        &self,
        realm_id: &str,
        client_app_id: Uuid,
        org_id: Uuid,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;
}

pub trait OrgMembershipRepository: Send + Sync {
    fn get_detail(
        &self,
        org_id: Uuid,
        user_id: Uuid,
    ) -> impl Future<Output = Result<Option<OrgMemberDetail>, CoreError>> + Send;

    fn list_by_org(
        &self,
        org_id: Uuid,
        page: u64,
        page_size: u64,
    ) -> impl Future<Output = Result<(Vec<OrgMemberDetail>, i64), CoreError>> + Send;

    fn list_by_user(
        &self,
        realm_id: &str,
        client_app_id: Uuid,
        user_id: Uuid,
        page: u64,
        page_size: u64,
    ) -> impl Future<Output = Result<(Vec<UserOrgDetail>, i64), CoreError>> + Send;

    /// Locks the org row and re-evaluates protection predicates on locked facts before writing.
    fn upsert_member(
        &self,
        org: &Organization,
        plan: MemberUpsertPlan,
    ) -> impl Future<Output = Result<AppliedMemberChange, OrgError>> + Send;

    fn remove_member(
        &self,
        org: &Organization,
        plan: MemberRemovalPlan,
    ) -> impl Future<Output = Result<AppliedRemoval, OrgError>> + Send;
}

/// Check path with its own short-lived cache family (`org_membership:*` / `org_role_policies:*`),
/// isolated from `principal_perm:*`. Account status never cached; the 60s TTL bounds staleness if
/// a DEL fails.
pub trait OrgAuthorizationChecker: Send + Sync {
    fn check(
        &self,
        org: &Organization,
        user_id: Uuid,
        rules: &[OrgPolicy],
    ) -> impl Future<Output = Result<OrgCheckOutcome, CoreError>> + Send;

    fn member_role(
        &self,
        realm_id: &str,
        org_id: Uuid,
        user_id: Uuid,
    ) -> impl Future<Output = Result<Option<OrgMemberRole>, CoreError>> + Send;

    /// Uncached: the granting decision must judge fresh data, never the check path's cache
    fn role_policies(
        &self,
        realm_id: &str,
        role_id: Uuid,
    ) -> impl Future<Output = Result<Vec<OrgPolicy>, CoreError>> + Send;

    fn invalidate_member(
        &self,
        realm_id: &str,
        org_id: Uuid,
        user_id: Uuid,
    ) -> impl Future<Output = ()> + Send;

    fn invalidate_org(&self, realm_id: &str, org_id: Uuid) -> impl Future<Output = ()> + Send;
}

#[derive(Debug, thiserror::Error)]
pub enum OrgError {
    #[error("organization not found within caller scope")]
    NotFound,
    #[error("owner membership is protected; transfer ownership instead")]
    OwnerProtected,
    #[error("operation would leave the organization without an admin-tier member")]
    LastAdminProtected,
    #[error("requested org role does not exist for this client app")]
    RoleNotFound,
    #[error("membership not found")]
    MemberNotFound,
    #[error("user account is outside the organization's realm")]
    AccountScopeMismatch,
    #[error("acting user is not an admin-tier member of this organization")]
    ActorNotManager,
    #[error("acting user does not self-hold the granted role's capabilities")]
    ActorSelfHoldRequired,
    #[error("ownership transfer requires the current owner")]
    OwnershipTransferDenied,
    #[error(transparent)]
    Core(#[from] CoreError),
}
