use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use std::sync::OnceLock;

type HmacSha256 = Hmac<Sha256>;

const PEPPER_DOMAIN_CONTEXT: &[u8] = b"herald-verification-code-pepper-v1";
const FALLBACK_TEST_PEPPER: [u8; 32] = *b"herald-test-code-digest-pepper!!";

static CODE_DIGEST_PEPPER: OnceLock<[u8; 32]> = OnceLock::new();

/// Initialize the deployment-scoped pepper used by [`hash_verification_code`].
/// Called once at server startup from the deployment secret so a read-only Redis
/// or DB dump cannot offline-brute-force short 6-digit OTP codes.
pub fn init_code_digest_pepper(deployment_secret: &str) {
    let mut mac = HmacSha256::new_from_slice(deployment_secret.as_bytes())
        .expect("HMAC-SHA256 accepts any key length");
    mac.update(PEPPER_DOMAIN_CONTEXT);
    let derived: [u8; 32] = mac.finalize().into_bytes().into();
    let _ = CODE_DIGEST_PEPPER.set(derived);
}

/// One-way at-rest representation for verification codes (OTP family + `email_verification_code`
/// rows): keyed HMAC-SHA256 hex digest using the deployment pepper. Claim paths compare digests,
/// so a read-only Redis/DB leak exposes nothing directly redeemable or offline-enumerable.
/// Single shared implementation for api-base and infra — the write paths cannot drift apart.
#[allow(clippy::panic)] // intentional fail-fast: production must not digest with the public test pepper
pub fn hash_verification_code(code: &str) -> String {
    let key = CODE_DIGEST_PEPPER.get().unwrap_or_else(|| {
        if cfg!(test) {
            &FALLBACK_TEST_PEPPER
        } else {
            panic!("CODE_DIGEST_PEPPER must be initialized via init_code_digest_pepper before hashing verification codes")
        }
    });
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC-SHA256 accepts any key length");
    mac.update(code.as_bytes());
    hex::encode(mac.finalize().into_bytes())
}
