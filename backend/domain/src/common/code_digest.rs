/// One-way at-rest representation for verification codes (the OTP family and
/// the `email_verification_code` table): the sha256 hex digest.
///
/// Producers store `hash_verification_code(code)`; claim paths hash the
/// presented code and compare digests, so a read-only leak exposes nothing
/// directly redeemable. This is the single shared implementation — api-base's
/// `hash_otp_code` (Redis OTP family) and infra's `email_verification_code`
/// repository (DB rows) both route through it, so the two write paths can
/// never drift apart.
pub fn hash_verification_code(code: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(code.as_bytes());
    hex::encode(hasher.finalize())
}
