//! At-rest sealing for secret `realm_config` values.
//!
//! Secret rows (`is_secret = true`: SMTP/Resend credentials, SMS keys,
//! WeChat merchant material, Stripe/Creem API keys, webhook secrets, OAuth
//! client secrets, realm TOTP keys) are stored as AES-256-GCM ciphertext,
//! mirroring the OIDC signing-key envelope (`oidc_signing_key.rs`): the KEK
//! is derived as SHA256(domain-separation prefix + `[jwt] secret`), and the
//! stored value is `"enc1:" || URL_SAFE_NO_PAD(nonce(12B) || ciphertext)`.
//! Deriving the KEK from the existing `[jwt] secret` adds no configuration
//! surface; the cost is that rotating `[jwt] secret` invalidates stored
//! ciphertexts — the same trade-off the OIDC signing-key store documents.
//!
//! The KEK is process-global and initialized once at startup
//! ([`init_secret_sealing`], called from `build_app_state`) so the raw-SQL
//! config readers scattered across `core/third`, `infra`, `api-billing` and
//! the worker can seal/unseal without threading the secret through dozens of
//! call signatures.
//!
//! Compatibility: rows written before this change hold plaintext. Detection
//! is by the `enc1:` prefix (the URL_SAFE_NO_PAD alphabet never emits `:`),
//! so [`unseal_secret`] passes legacy plaintext through unchanged — readers
//! work across the deploy window without a data migration. Re-sealing legacy
//! rows happens lazily on their next admin write.

use aes_gcm::{
    Aes256Gcm,
    aead::{Aead, AeadCore, KeyInit, OsRng},
};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};
use std::sync::OnceLock;

/// Ciphertext version prefix. The `:` separator cannot appear in the
/// URL_SAFE_NO_PAD base64 payload, so prefix detection is unambiguous.
const CIPHERTEXT_PREFIX: &str = "enc1:";

/// Domain-separation prefix for the realm-config KEK. Keeps the derived key
/// independent from any other direct use of the raw `[jwt] secret` (distinct
/// from the OIDC signing-key KEK prefix).
const REALM_CONFIG_SECRET_KEK_PREFIX: &str = "herald:v1:realm-config-secret:";

static GLOBAL_KEK: OnceLock<[u8; 32]> = OnceLock::new();

#[derive(Debug, thiserror::Error)]
pub enum SecretSealingError {
    #[error("secret sealing not initialized (missing init_secret_sealing at startup)")]
    NotInitialized,
    #[error("secret crypto error: {0}")]
    Crypto(String),
}

fn derive_kek(jwt_secret: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(REALM_CONFIG_SECRET_KEK_PREFIX.as_bytes());
    hasher.update(jwt_secret.as_bytes());
    hasher.finalize().into()
}

/// Initialize the process-global KEK from the configured `[jwt] secret`.
/// Called from `build_app_state` — every binary and test context that builds
/// an AppState gets it. Idempotent: re-initialization with the SAME secret is
/// a no-op; a DIFFERENT secret would silently corrupt every stored
/// ciphertext written under the first KEK, so it fails loud.
pub fn init_secret_sealing(jwt_secret: &str) -> Result<(), SecretSealingError> {
    if jwt_secret.is_empty() {
        return Err(SecretSealingError::Crypto(
            "jwt secret is empty — refusing to derive the secret-sealing KEK".to_string(),
        ));
    }
    let kek = derive_kek(jwt_secret);
    // OnceLock::set's Err carries back the REJECTED value, not the stored
    // one — re-read the stored KEK to compare against it.
    if GLOBAL_KEK.set(kek).is_ok() {
        return Ok(());
    }
    match GLOBAL_KEK.get() {
        Some(stored) if *stored == kek => Ok(()),
        _ => Err(SecretSealingError::Crypto(
            "secret sealing already initialized with a different jwt secret".to_string(),
        )),
    }
}

fn global_kek() -> Result<[u8; 32], SecretSealingError> {
    GLOBAL_KEK
        .get()
        .copied()
        .ok_or(SecretSealingError::NotInitialized)
}

fn encrypt_value(kek: &[u8; 32], plaintext: &str) -> Result<String, SecretSealingError> {
    let cipher = Aes256Gcm::new_from_slice(kek)
        .map_err(|e| SecretSealingError::Crypto(format!("KEK invalid: {e}")))?;
    let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
    let ciphertext = cipher
        .encrypt(&nonce, plaintext.as_bytes())
        .map_err(|e| SecretSealingError::Crypto(format!("encryption failed: {e}")))?;
    // Stored layout: "enc1:" || base64(nonce(12B) || ciphertext).
    let mut stored = nonce.to_vec();
    stored.extend_from_slice(&ciphertext);
    Ok(format!(
        "{CIPHERTEXT_PREFIX}{}",
        URL_SAFE_NO_PAD.encode(stored)
    ))
}

fn decrypt_value(kek: &[u8; 32], stored: &str) -> Result<String, SecretSealingError> {
    let encoded = stored
        .strip_prefix(CIPHERTEXT_PREFIX)
        .ok_or_else(|| SecretSealingError::Crypto("missing enc1: prefix".to_string()))?;
    let bytes = URL_SAFE_NO_PAD
        .decode(encoded)
        .map_err(|e| SecretSealingError::Crypto(format!("ciphertext not base64: {e}")))?;
    if bytes.len() < 12 {
        return Err(SecretSealingError::Crypto(
            "stored secret material too short".to_string(),
        ));
    }
    let (nonce, ciphertext) = bytes.split_at(12);
    let cipher = Aes256Gcm::new_from_slice(kek)
        .map_err(|e| SecretSealingError::Crypto(format!("KEK invalid: {e}")))?;
    let plaintext = cipher.decrypt(nonce.into(), ciphertext).map_err(|_| {
        // Most common cause: [jwt] secret changed after this row was written.
        SecretSealingError::Crypto(
            "secret decryption failed (was [jwt] secret rotated?)".to_string(),
        )
    })?;
    String::from_utf8(plaintext)
        .map_err(|e| SecretSealingError::Crypto(format!("decrypted secret not UTF-8: {e}")))
}

/// Seal a secret value for at-rest storage. Plaintext never hits the DB.
pub fn seal_secret(plaintext: &str) -> Result<String, SecretSealingError> {
    encrypt_value(&global_kek()?, plaintext)
}

/// Unseal a stored secret value. Values without the `enc1:` prefix are
/// legacy plaintext rows and pass through unchanged (compat read across the
/// deploy window; see the module docs). A prefixed value that fails to
/// decrypt is a loud error — most commonly a rotated `[jwt] secret`.
pub fn unseal_secret(stored: &str) -> Result<String, SecretSealingError> {
    if !stored.starts_with(CIPHERTEXT_PREFIX) {
        return Ok(stored.to_string());
    }
    decrypt_value(&global_kek()?, stored)
}

/// Unseal that degrades to the stored value when sealing is not initialized.
///
/// WHY this exists: unit tests (and any code path that runs without
/// `build_app_state`) may exercise repos before [`init_secret_sealing`] ran.
/// Reads must not fail there — the passthrough keeps legacy-shaped values
/// intact, and ciphertext-shaped values only exist after a sealing write,
/// which itself requires initialization.
///
/// BEHAVIOR for a prefixed value that fails to decrypt (e.g. a rotated
/// `[jwt] secret`): the failure is logged loudly, then the STORED STRING IS
/// RETURNED VERBATIM — the caller receives the `enc1:...` ciphertext, not a
/// usable credential, and the upstream provider auth will fail with a
/// confusing "wrong credential" error. Callers that must distinguish
/// decryption failure from a merely-unconfigured deployment should use
/// [`unseal_secret`] (which returns the error) instead of this wrapper.
pub fn unseal_secret_or_passthrough(stored: &str) -> String {
    unseal_secret(stored).unwrap_or_else(|error| {
        if matches!(error, SecretSealingError::NotInitialized) {
            return stored.to_string();
        }
        // A prefixed value that cannot decrypt is unusable either way, but
        // this wrapper has no error channel: log loudly (the log line names
        // the real cause, which the caller-side "invalid credential" error
        // will hide) and return the stored string as-is.
        tracing::error!(error = %error, "Failed to unseal realm-config secret");
        stored.to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // WHY: the KEK must be a pure function of the configured secret — two
    // processes built from the same secret must decrypt each other's rows,
    // or a restart/redeploy would lock every stored credential.
    /// All global-init tests share ONE secret: the process-global KEK is
    /// set once, and under in-process parallel test runners every
    /// init with the same secret is the idempotent path regardless of
    /// which test runs first.
    const SEALING_TEST_SECRET: &str = "sealing-test-shared-secret";

    #[test]
    fn kek_derivation_is_deterministic_and_secret_sensitive() {
        assert_eq!(derive_kek("secret-a"), derive_kek("secret-a"));
        assert_ne!(derive_kek("secret-a"), derive_kek("secret-b"));
        // Domain separation from the OIDC signing-key KEK (same [jwt] secret
        // must derive different KEKs for the two subsystems).
        assert_ne!(derive_kek("shared-secret"), {
            let mut hasher = Sha256::new();
            hasher.update(b"herald:v1:oidc-signing-key:");
            hasher.update(b"shared-secret");
            let out: [u8; 32] = hasher.finalize().into();
            out
        });
    }

    #[test]
    fn seal_unseal_roundtrip_recovers_plaintext() {
        init_secret_sealing(SEALING_TEST_SECRET).unwrap();
        let sealed = seal_secret("smtp-password-123").unwrap();
        assert!(sealed.starts_with(CIPHERTEXT_PREFIX));
        assert!(!sealed.contains("smtp-password-123"));
        assert_eq!(unseal_secret(&sealed).unwrap(), "smtp-password-123");
    }

    #[test]
    fn ciphertext_is_non_deterministic_per_write() {
        init_secret_sealing(SEALING_TEST_SECRET).unwrap();
        let a = seal_secret("same-value").unwrap();
        let b = seal_secret("same-value").unwrap();
        assert_ne!(a, b, "fresh nonce per write");
        assert_eq!(unseal_secret(&a).unwrap(), "same-value");
        assert_eq!(unseal_secret(&b).unwrap(), "same-value");
    }

    // WHY: material sealed under one [jwt] secret must be unreadable under
    // another — a rotated secret must fail loud, not yield garbage.
    #[test]
    fn unseal_under_wrong_secret_fails_loud() {
        let kek = derive_kek("secret-a");
        let sealed = encrypt_value(&kek, "value").unwrap();
        let wrong = derive_kek("secret-b");
        assert!(decrypt_value(&wrong, &sealed).is_err());
    }

    #[test]
    fn legacy_plaintext_passes_through() {
        // No init needed: the passthrough path is KEK-free by design.
        assert_eq!(
            unseal_secret("legacy-plaintext").unwrap(),
            "legacy-plaintext"
        );
        assert_eq!(
            unseal_secret_or_passthrough("legacy-plaintext"),
            "legacy-plaintext"
        );
    }

    #[test]
    fn malformed_ciphertext_is_rejected() {
        init_secret_sealing(SEALING_TEST_SECRET).unwrap();
        assert!(unseal_secret("enc1:not-base64!!!").is_err());
        assert!(unseal_secret("enc1:AAAA").is_err(), "truncated material");
    }

    #[test]
    fn reinitialization_with_same_secret_is_idempotent() {
        init_secret_sealing(SEALING_TEST_SECRET).unwrap();
        init_secret_sealing(SEALING_TEST_SECRET).unwrap();
        let sealed = seal_secret("v").unwrap();
        assert_eq!(unseal_secret(&sealed).unwrap(), "v");
    }

    #[test]
    fn reinitialization_with_different_secret_fails() {
        init_secret_sealing(SEALING_TEST_SECRET).unwrap();
        assert!(init_secret_sealing("second-secret").is_err());
    }

    #[test]
    fn empty_secret_is_rejected() {
        assert!(init_secret_sealing("").is_err());
    }
}
