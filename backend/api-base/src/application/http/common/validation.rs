/// Idempotent-call helper: true when a DB error is a duplicate key/unique-constraint violation.
pub fn is_duplicate_key_error(error: &dyn std::error::Error) -> bool {
    let error_str = error.to_string().to_lowercase();
    error_str.contains("duplicate key") || error_str.contains("unique constraint")
}
