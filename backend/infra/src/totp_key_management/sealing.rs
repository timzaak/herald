//! Realm TOTP DEK sealing (`dek1:` domain).
//!
//! Each realm's DEK is a random 32-byte key sealed with a dedicated KEK derived
//! from `TOTP_SECRET_KEY` (pure KEK material — never encrypts user ciphertext
//! directly). The `dek1:` prefix is deliberately distinct from `secret_sealing`'s
//! `enc1:` so a JWT-secret rotation never surfaces as a TOTP decryption failure
//! and vice versa. Unwrapping is strict: no plaintext passthrough — a malformed
//! or unauthenticated value is data corruption and must fail loud.

use aes_gcm::{
    Aes256Gcm,
    aead::{Aead, Generate, KeyInit, Nonce},
};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};

const TOTP_REALM_DEK_KEK_PREFIX: &str = "herald:v1:totp-realm-dek:";
const DEK_CIPHERTEXT_PREFIX: &str = "dek1:";

const ENV_VAR_NAME: &str = "TOTP_SECRET_KEY";
const MIN_ENV_BYTES: usize = 32;

#[derive(Debug, thiserror::Error)]
pub enum TotpRealmDekSealingError {
    #[error("TOTP_SECRET_KEY environment variable not set")]
    MissingEnv,
    #[error("TOTP_SECRET_KEY must be at least 32 bytes")]
    EnvTooShort,
    #[error("stored DEK is not in dek1: sealed format")]
    InvalidFormat,
    #[error("failed to unwrap stored DEK (was TOTP_SECRET_KEY rotated?)")]
    UnwrapFailed,
}

pub struct TotpRealmDekSealing {
    kek: [u8; 32],
}

impl TotpRealmDekSealing {
    /// Derives the KEK from the full `TOTP_SECRET_KEY` value (≥ 32 bytes),
    /// per operation so the env var is read at use time.
    pub fn from_env() -> Result<Self, TotpRealmDekSealingError> {
        let value =
            std::env::var(ENV_VAR_NAME).map_err(|_| TotpRealmDekSealingError::MissingEnv)?;
        if value.len() < MIN_ENV_BYTES {
            return Err(TotpRealmDekSealingError::EnvTooShort);
        }

        let mut hasher = Sha256::new();
        hasher.update(TOTP_REALM_DEK_KEK_PREFIX.as_bytes());
        hasher.update(value.as_bytes());
        Ok(Self {
            kek: hasher.finalize().into(),
        })
    }

    /// Seals a raw 32-byte DEK as `dek1:` + URL-safe base64 of `nonce(12B) || ct`.
    pub fn wrap_dek(&self, dek: &[u8; 32]) -> Result<String, TotpRealmDekSealingError> {
        let cipher = Aes256Gcm::new(&self.kek.into());
        let nonce = Nonce::<Aes256Gcm>::generate();
        let ciphertext = cipher
            .encrypt(&nonce, dek.as_ref())
            .map_err(|_| TotpRealmDekSealingError::UnwrapFailed)?;

        let mut stored = nonce.to_vec();
        stored.extend_from_slice(&ciphertext);
        Ok(format!(
            "{DEK_CIPHERTEXT_PREFIX}{}",
            URL_SAFE_NO_PAD.encode(stored)
        ))
    }

    /// Strictly unwraps a `dek1:` sealed DEK back to raw 32 bytes.
    pub fn unwrap_dek(&self, stored: &str) -> Result<[u8; 32], TotpRealmDekSealingError> {
        let sealed = stored
            .strip_prefix(DEK_CIPHERTEXT_PREFIX)
            .ok_or(TotpRealmDekSealingError::InvalidFormat)?;
        let sealed = URL_SAFE_NO_PAD
            .decode(sealed)
            .map_err(|_| TotpRealmDekSealingError::InvalidFormat)?;

        // 12-byte nonce + at least the 16-byte GCM tag
        if sealed.len() < 12 + 16 {
            return Err(TotpRealmDekSealingError::InvalidFormat);
        }
        let (nonce_bytes, ciphertext) = sealed.split_at(12);
        let nonce: &Nonce<Aes256Gcm> = nonce_bytes
            .try_into()
            .map_err(|_| TotpRealmDekSealingError::InvalidFormat)?;
        let cipher = Aes256Gcm::new(&self.kek.into());
        let dek = cipher
            .decrypt(nonce, ciphertext)
            .map_err(|_| TotpRealmDekSealingError::UnwrapFailed)?;

        dek.try_into()
            .map_err(|_| TotpRealmDekSealingError::InvalidFormat)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEST_KEK_MATERIAL: &str = "test-kek-material-0123456789abcdef";

    /// Direct KEK derivation (same formula as `from_env`) so these tests never
    /// touch the process env: in-process parallel runs (plain `cargo test`
    /// executes tests on threads) must not race on TOTP_SECRET_KEY.
    fn sealing_from(material: &str) -> TotpRealmDekSealing {
        let mut hasher = Sha256::new();
        hasher.update(TOTP_REALM_DEK_KEK_PREFIX.as_bytes());
        hasher.update(material.as_bytes());
        TotpRealmDekSealing {
            kek: hasher.finalize().into(),
        }
    }

    fn kek_of_other_domain(prefix: &str, material: &str) -> [u8; 32] {
        let mut hasher = Sha256::new();
        hasher.update(prefix.as_bytes());
        hasher.update(material.as_bytes());
        hasher.finalize().into()
    }

    #[test]
    fn kek_prefix_domain_is_separated() {
        // Same material under the realm-config / oidc-signing-key prefixes
        // must derive a different KEK: a JWT-secret rotation (enc1: domain) or
        // an OIDC key rotation must never surface as a TOTP DEK failure.
        let sealing = sealing_from(TEST_KEK_MATERIAL);
        assert_ne!(
            sealing.kek,
            kek_of_other_domain("herald:v1:realm-config-secret:", TEST_KEK_MATERIAL)
        );
        assert_ne!(
            sealing.kek,
            kek_of_other_domain("herald:v1:oidc-signing-key:", TEST_KEK_MATERIAL)
        );
    }

    #[test]
    fn wrap_unwrap_roundtrip_uses_fresh_nonce() {
        let sealing = sealing_from(TEST_KEK_MATERIAL);
        let dek = [42u8; 32];

        let first = sealing.wrap_dek(&dek).expect("wrap must succeed");
        let second = sealing.wrap_dek(&dek).expect("wrap must succeed");
        assert!(first.starts_with("dek1:"));
        assert_ne!(first, second, "each seal must draw a fresh nonce");

        assert_eq!(sealing.unwrap_dek(&first).unwrap(), dek);
        assert_eq!(sealing.unwrap_dek(&second).unwrap(), dek);
    }

    #[test]
    fn unwrap_with_wrong_kek_fails_loud() {
        let encrypter = sealing_from(TEST_KEK_MATERIAL);
        let decrypter = sealing_from("other-kek-material-0123456789abcdef");
        let sealed = encrypter.wrap_dek(&[7u8; 32]).unwrap();
        // Typical cause: TOTP_SECRET_KEY rotated after the row was written.
        assert!(matches!(
            decrypter.unwrap_dek(&sealed),
            Err(TotpRealmDekSealingError::UnwrapFailed)
        ));
    }

    #[test]
    fn unwrap_rejects_non_dek1_values_strictly() {
        // No plaintext passthrough: anything that is not a well-formed dek1:
        // seal is data corruption and must fail loudly.
        let sealing = sealing_from(TEST_KEK_MATERIAL);
        assert!(sealing.unwrap_dek("SGVsbG8gV29ybGQ=").is_err()); // legacy bare base64
        assert!(sealing.unwrap_dek("enc1:AAAABBBB").is_err()); // secret_sealing domain
        assert!(sealing.unwrap_dek("dek1:").is_err()); // empty payload
        assert!(sealing.unwrap_dek("dek1:!!!not-base64").is_err()); // bad base64
        assert!(sealing.unwrap_dek("dek1:AAAA").is_err()); // shorter than nonce+tag
    }

    #[test]
    fn from_env_rejects_missing_and_short_values() {
        // Sole env manipulator in this binary (every other test derives its
        // KEK directly), so these writes cannot race a sibling read under
        // plain `cargo test`; nextest additionally isolates per process.
        unsafe {
            std::env::remove_var("TOTP_SECRET_KEY");
        }
        assert!(matches!(
            TotpRealmDekSealing::from_env(),
            Err(TotpRealmDekSealingError::MissingEnv)
        ));

        unsafe {
            std::env::set_var("TOTP_SECRET_KEY", "too-short");
        }
        assert!(matches!(
            TotpRealmDekSealing::from_env(),
            Err(TotpRealmDekSealingError::EnvTooShort)
        ));
    }
}
