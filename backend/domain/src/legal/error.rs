use crate::common::entities::app_errors::CoreError;

/// Legal-domain errors; converted to `CoreError` before crossing into application layers
#[derive(Debug, thiserror::Error)]
pub enum LegalError {
    #[error("agreement version not found")]
    VersionNotFound,
    #[error("specified agreement version is not the current effective version")]
    StaleVersion,
    #[error("no access to agreements in this realm")]
    Forbidden,
    #[error("no draft saved for this agreement type")]
    DraftNotFound,
    #[error("外部协议链接不合法")]
    InvalidExternalUrl,
}

impl From<LegalError> for CoreError {
    fn from(err: LegalError) -> Self {
        match err {
            LegalError::VersionNotFound => CoreError::NotFound,
            // Caller must re-read the current effective version before retrying
            LegalError::StaleVersion => CoreError::Conflict(err.to_string()),
            LegalError::Forbidden => CoreError::Forbidden(err.to_string()),
            // Caller must save a draft first; discarding a missing draft is idempotent and never errors
            LegalError::DraftNotFound => CoreError::NotFound,
            LegalError::InvalidExternalUrl => CoreError::BadRequest(err.to_string()),
        }
    }
}
