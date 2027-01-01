use chrono::{DateTime, Utc};
use herald_core::domain::user::UserStatus;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;
use validator::Validate;
#[derive(Debug, Deserialize, Validate, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ListEmployeeGroupsQuery {
    pub page: Option<u32>,      // 默认 1
    pub page_size: Option<u32>, // 默认 20，上限 100
    pub search: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
#[derive(sqlx::FromRow)]
pub struct EmployeeGroupSummary {
    pub id: Uuid,
    pub name: String,
    pub description: Option<String>,
    pub member_count: i64,
    pub assigned_app_count: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PaginatedEmployeeGroupsResponse {
    pub items: Vec<EmployeeGroupSummary>,
    pub total: i64,
    pub page: u32,
    pub page_size: u32,
}

#[derive(Debug, Deserialize, Validate, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpsertEmployeeGroupRequest {
    #[validate(length(min = 1, max = 100))]
    pub name: String,
    #[validate(length(max = 500))]
    pub description: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct EmployeeGroupMemberDto {
    pub user_id: Uuid,
    pub email: String,
    pub nickname: Option<String>,
    pub status: UserStatus,
    pub joined_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct EmployeeGroupDetailResponse {
    pub group: EmployeeGroupSummary,
    pub members: Vec<EmployeeGroupMemberDto>,
    pub total_members: i64,
    pub page: u32,
    pub page_size: u32,
}

#[derive(Debug, Deserialize, Validate, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AddEmployeeGroupMembersRequest {
    #[validate(length(min = 1, max = 200))]
    pub user_ids: Vec<Uuid>,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct GroupMemberMutationResponse {
    pub group_id: Uuid,
    pub added_count: usize,
    pub skipped_existing_count: usize,
    pub affected_app_ids: Vec<Uuid>,
    pub enqueued_scim_tasks: usize,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct OffboardingAppResultItem {
    pub client_app_id: Uuid,
    pub client_id: String,
    pub client_name: String,
    pub herald_access_status: String,
    pub outbound_scim_enabled: bool,
    pub scim_link_id: Option<Uuid>,
    pub downstream_account_status: String,
    pub outcome_unknown: bool,
    pub can_retry: bool,
    pub downstream_session_note: String,
    pub last_error_code: Option<String>,
    pub last_error_message: Option<String>,
    pub updated_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UserOffboardingSummaryResponse {
    pub user_id: Uuid,
    pub email: String,
    pub user_status: UserStatus,
    pub herald_sessions_revoked: bool,
    pub apps: Vec<OffboardingAppResultItem>,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RestorePreviewAppItem {
    pub client_app_id: Uuid,
    pub client_id: String,
    pub client_name: String,
    pub protocol: EicAppProtocol,
    pub assignment_required: bool,
    pub sources: Vec<AssignmentSourceDto>,
    pub outbound_scim_enabled: bool,
    pub existing_remote_user_id: Option<String>,
    pub restore_action: String,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UserRestorePreviewResponse {
    pub preview_version: String,
    pub user_id: Uuid,
    pub email: String,
    pub current_status: UserStatus,
    pub requires_confirmation: bool,
    pub retained_apps: Vec<RestorePreviewAppItem>,
}

#[derive(Debug, Deserialize, Validate, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConfirmUserRestoreRequest {
    pub preview_version: String,
    pub confirmed: bool,
    #[validate(length(max = 50))]
    pub nickname: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UserRestoreResponse {
    pub user_id: Uuid,
    pub status: UserStatus,
    pub immediate_ready_app_count: usize,
    pub scim_reactivating_app_count: usize,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EicAppProtocol {
    Oidc,
    Saml,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AssignmentPrincipalType {
    User,
    Group,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
#[derive(sqlx::FromRow)]
pub struct AssignmentSourceDto {
    pub source_type: String,
    pub assignment_id: Uuid,
    pub group_id: Option<Uuid>,
    pub group_name: Option<String>,
    pub assigned_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize, Validate, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateAppAssignmentsRequest {
    #[serde(default)]
    pub user_ids: Vec<Uuid>,
    #[serde(default)]
    pub group_ids: Vec<Uuid>,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DirectOrGroupAssignmentDto {
    pub assignment_id: Uuid,
    pub principal_type: AssignmentPrincipalType,
    pub user_id: Option<Uuid>,
    pub user_email: Option<String>,
    pub user_nickname: Option<String>,
    pub user_status: Option<UserStatus>,
    pub group_id: Option<Uuid>,
    pub group_name: Option<String>,
    pub group_member_count: Option<i64>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct EffectiveAssignedEmployeeDto {
    pub user_id: Uuid,
    pub email: String,
    pub nickname: Option<String>,
    pub user_status: UserStatus,
    pub sources: Vec<AssignmentSourceDto>,
    pub access_status: String,
    pub access_reason_code: String,
    pub scim_link_id: Option<Uuid>,
    pub scim_link_status: Option<String>,
    pub downstream_session_note: String,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AppAssignmentsResponse {
    pub client_app_id: Uuid,
    pub assignment_required: bool,
    pub outbound_scim_enabled: bool,
    pub direct_and_group_assignments: Vec<DirectOrGroupAssignmentDto>,
    pub effective_employees: Vec<EffectiveAssignedEmployeeDto>,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UserAssignedAppDto {
    pub client_app_id: Uuid,
    pub client_id: String,
    pub client_name: String,
    pub enabled: bool,
    pub protocol: EicAppProtocol,
    pub assignment_required: bool,
    pub require_mfa: bool,
    pub sources: Vec<AssignmentSourceDto>,
    pub herald_access_status: String,
    pub access_reason_code: String,
    pub outbound_scim_enabled: bool,
    pub scim_link: Option<ScimProvisioningLinkDto>,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UserAppAssignmentsResponse {
    pub user_id: Uuid,
    pub user_status: UserStatus,
    pub groups: Vec<EmployeeGroupSummary>,
    pub apps: Vec<UserAssignedAppDto>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SamlIdpCertStatus {
    Active,
    Standby,
    Previous,
    Retired,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SamlIdpCertificateDto {
    pub id: Uuid,
    pub key_id: String,
    pub status: SamlIdpCertStatus,
    pub fingerprint_sha256: String,
    pub subject_dn: String,
    pub certificate_pem: String,
    pub published_in_metadata: bool,
    pub is_current_signer: bool,
    pub not_before: DateTime<Utc>,
    pub not_after: DateTime<Utc>,
    pub activated_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
#[derive(sqlx::FromRow)]
pub struct AffectedSamlSpAppSummary {
    pub client_app_id: Uuid,
    pub client_id: String,
    pub client_name: String,
    pub sp_entity_id: String,
    pub enabled: bool,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RealmSamlIdpConfigResponse {
    pub realm_id: String,
    pub idp_entity_id: String,
    pub sso_redirect_url: String,
    pub metadata_url: String,
    pub name_id_format: String, // "urn:oasis:names:tc:SAML:2.0:nameid-format:persistent"
    pub rotation_stage: String,
    pub active_certificate: SamlIdpCertificateDto,
    pub standby_certificate: Option<SamlIdpCertificateDto>,
    pub previous_certificate: Option<SamlIdpCertificateDto>,
    pub affected_sp_app_count: usize,
    pub affected_sp_apps: Vec<AffectedSamlSpAppSummary>,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConfirmCertRotationRequest {
    pub confirmed: bool,
}
#[derive(Debug, Deserialize, Validate, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ParseSamlSpMetadataRequest {
    #[validate(length(min = 1, max = 262144))]
    pub metadata_xml: String,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ParsedSpCertificateItem {
    pub certificate_pem: String,
    pub fingerprint_sha256: String,
    pub not_after: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ParseSamlSpMetadataResponse {
    pub sp_entity_id: String,
    pub candidate_acs_urls: Vec<String>,
    pub selected_acs_url: Option<String>,
    pub signing_certificates: Vec<ParsedSpCertificateItem>,
}

#[derive(Debug, Deserialize, Validate, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpsertAppSamlSpConfigRequest {
    pub enabled: bool,
    #[validate(length(min = 1, max = 1024))]
    pub sp_entity_id: String,
    #[validate(length(min = 1, max = 2048))]
    pub acs_url: String,
    #[validate(length(min = 1, max = 8))]
    pub sp_signing_certificates_pem: Vec<String>,
    #[serde(default)]
    pub request_email: bool,
    #[serde(default)]
    pub request_display_name: bool,
    #[validate(length(max = 262144))]
    pub source_metadata_xml: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AppSamlSpConfigResponse {
    pub client_app_id: Uuid,
    pub configured: bool,
    pub enabled: bool,
    pub sp_entity_id: Option<String>,
    pub acs_url: Option<String>,
    pub signing_certificates: Vec<ParsedSpCertificateItem>,
    pub request_email: bool,
    pub request_display_name: bool,
    pub idp_entity_id: String,
    pub idp_sso_redirect_url: String,
    pub idp_metadata_url: String,
    pub updated_at: Option<DateTime<Utc>>,
}
#[derive(Deserialize, Validate, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpsertAppScimOutboundConfigRequest {
    pub enabled: bool,
    #[validate(length(min = 1, max = 2048))]
    pub base_url: String,
    #[validate(length(max = 4096))]
    pub bearer_token: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AppScimOutboundConfigResponse {
    pub client_app_id: Uuid,
    pub configured: bool,
    pub enabled: bool,
    pub base_url: Option<String>,
    pub has_bearer_token: bool,
    pub credentials_updated_at: Option<DateTime<Utc>>,
    pub updated_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ScimConflictSummaryDto {
    pub remote_id: String,
    pub remote_user_name: String,
    pub remote_email: Option<String>,
    pub remote_display_name: Option<String>,
    pub remote_external_id: Option<String>,
    pub remote_active: Option<bool>,
    pub already_linked_to_another_user: bool,
    pub detected_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ScimProvisioningLinkDto {
    pub link_id: Uuid,
    pub client_app_id: Uuid,
    pub user_id: Uuid,
    pub herald_email: String,
    pub herald_nickname: Option<String>,
    pub herald_user_status: UserStatus,
    pub has_effective_assignment: bool,
    pub herald_access_status: String,
    pub external_id: String,
    pub remote_user_id: Option<String>,
    pub remote_user_name: Option<String>,
    pub remote_active: Option<bool>,
    pub link_status: String,
    pub task_status: Option<String>,
    pub task_operation: Option<String>,
    pub attempt_count: i32,
    pub outcome_unknown: bool,
    pub next_run_at: Option<DateTime<Utc>>,
    pub downstream_session_note: String,
    pub conflict_summary: Option<ScimConflictSummaryDto>,
    pub can_retry: bool,
    pub can_resolve_conflict: bool,
    pub last_error_code: Option<String>,
    pub last_error_message: Option<String>,
    pub last_synced_at: Option<DateTime<Utc>>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize, Validate, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ListScimProvisioningLinksQuery {
    pub page: Option<u32>,
    pub page_size: Option<u32>,
    pub status: Option<String>,
    pub search: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PaginatedScimProvisioningLinksResponse {
    pub items: Vec<ScimProvisioningLinkDto>,
    pub total: i64,
    pub page: u32,
    pub page_size: u32,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConfirmScimConflictRequest {
    pub expected_remote_id: String,
    pub confirmed: bool,
}

#[derive(Debug, Serialize, ToSchema, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct GroupAppAssignmentDto {
    pub client_app_id: Uuid,
    pub client_id: String,
    pub client_name: String,
    pub assignment_id: Uuid,
    pub protocol: String,
    pub assignment_required: bool,
    pub outbound_scim_enabled: bool,
}
