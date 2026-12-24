use std::future::Future;

use uuid::Uuid;

use crate::common::entities::app_errors::CoreError;
use crate::legal::entities::{
    AgreementMode, AgreementType, LegalAgreementDraft, LegalAgreementVersion, UserAgreementConsent,
};

pub trait LegalAgreementRepository: Send + Sync {
    /// Latest realm-scoped row, else the platform default (`realm_id IS NULL`)
    fn current_effective(
        &self,
        realm_id: &str,
        agreement_type: AgreementType,
    ) -> impl Future<Output = Result<Option<LegalAgreementVersion>, CoreError>> + Send;

    /// Snapshot source when reverting a realm to defaults
    fn current_default(
        &self,
        agreement_type: AgreementType,
    ) -> impl Future<Output = Result<Option<LegalAgreementVersion>, CoreError>> + Send;

    /// Custom-priority with default fallback; drives the admin history view
    fn list_history(
        &self,
        realm_id: &str,
        agreement_type: AgreementType,
        limit: u64,
    ) -> impl Future<Output = Result<Vec<LegalAgreementVersion>, CoreError>> + Send;

    /// Includes the full localized `content` body; `None` → 404 at the handler
    fn get_version_by_id(
        &self,
        version_id: Uuid,
    ) -> impl Future<Output = Result<Option<LegalAgreementVersion>, CoreError>> + Send;

    /// Computes `version_no = max+1` within `(realm_id, agreement_type)`, retrying on the
    /// `(COALESCE(realm_id,''), agreement_type, version_no)` unique constraint.
    fn publish_custom_version(
        &self,
        realm_id: &str,
        agreement_type: AgreementType,
        content: serde_json::Value,
        label: Option<String>,
        published_by: &str,
    ) -> impl Future<Output = Result<LegalAgreementVersion, CoreError>> + Send;

    /// Appends a marker switching effective resolution back to the platform default, keeping history
    fn publish_default_follow_marker(
        &self,
        realm_id: &str,
        agreement_type: AgreementType,
        content: serde_json::Value,
        label: Option<String>,
        published_by: &str,
    ) -> impl Future<Output = Result<LegalAgreementVersion, CoreError>> + Send;

    fn publish_link_version(
        &self,
        realm_id: &str,
        agreement_type: AgreementType,
        external_url: String,
        label: Option<String>,
        published_by: &str,
    ) -> impl Future<Output = Result<LegalAgreementVersion, CoreError>> + Send;

    /// Drives the "default vs custom" indicator in the admin view
    fn has_custom(
        &self,
        realm_id: &str,
        agreement_type: AgreementType,
    ) -> impl Future<Output = Result<bool, CoreError>> + Send;

    /// Drafts never affect version resolution or the consent gate
    fn get_draft(
        &self,
        realm_id: &str,
        agreement_type: AgreementType,
    ) -> impl Future<Output = Result<Option<LegalAgreementDraft>, CoreError>> + Send;

    /// Last-write-wins via the `(realm_id, agreement_type)` unique constraint
    fn upsert_draft(
        &self,
        realm_id: &str,
        agreement_type: AgreementType,
        content: serde_json::Value,
        version_label: Option<String>,
        mode: AgreementMode,
        external_url: Option<String>,
        updated_by: &str,
    ) -> impl Future<Output = Result<LegalAgreementDraft, CoreError>> + Send;

    /// Deleting a missing draft is a no-op
    fn delete_draft(
        &self,
        realm_id: &str,
        agreement_type: AgreementType,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;
}

pub trait UserConsentRepository: Send + Sync {
    /// Re-consenting the same version is a no-op write
    fn upsert_consent(
        &self,
        user_id: Uuid,
        realm_id: &str,
        agreement_type: AgreementType,
        version_id: Uuid,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn get_consent(
        &self,
        user_id: Uuid,
        agreement_type: AgreementType,
    ) -> impl Future<Output = Result<Option<UserAgreementConsent>, CoreError>> + Send;
}
