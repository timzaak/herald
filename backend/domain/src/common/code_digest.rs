/// One-way at-rest representation for verification codes (OTP family + `email_verification_code`
/// rows): the sha256 hex digest. Claim paths compare digests, so a read-only leak exposes nothing
/// directly redeemable. Single shared implementation for api-base and infra — the write paths
/// cannot drift apart.
pub fn hash_verification_code(code: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(code.as_bytes());
    hex::encode(hasher.finalize())
}
