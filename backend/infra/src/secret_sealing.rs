//! Secret `realm_config` rows are AES-256-GCM ciphertext
//! (`"enc1:" || base64(nonce(12B) || ct)`), KEK = SHA256(prefix + `[jwt] secret`)
//! — rotating `[jwt] secret` invalidates stored ciphertexts. The KEK is
//! process-global (init at startup), so raw-SQL readers need no threading.
//! Legacy plaintext rows pass through unchanged (`enc1:` prefix detection; the
//! base64 alphabet never emits `:`); re-sealing is lazy on the next write.

use aes_gcm::{
    Aes256Gcm,
    aead::{Aead, Generate, KeyInit, Nonce},
};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};
use std::sync::OnceLock;

/// `:` never appears in the base64 payload, so prefix detection is unambiguous.
const CIPHERTEXT_PREFIX: &str = "enc1:";

/// Distinct from the OIDC signing-key KEK prefix.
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

/// Idempotent for the same secret; a DIFFERENT secret would corrupt every
/// stored ciphertext, so it fails loud.
pub fn init_secret_sealing(jwt_secret: &str) -> Result<(), SecretSealingError> {
    if jwt_secret.is_empty() {
        return Err(SecretSealingError::Crypto(
            "jwt secret is empty — refusing to derive the secret-sealing KEK".to_string(),
        ));
    }
    let kek = derive_kek(jwt_secret);
    // OnceLock::set's Err carries the REJECTED value — re-read to compare.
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
    // aead 0.6: generate_nonce was replaced by the `Generate` trait, which
    // draws from the ambient OS RNG directly.
    let nonce = Nonce::<Aes256Gcm>::generate();
    let ciphertext = cipher
        .encrypt(&nonce, plaintext.as_bytes())
        .map_err(|e| SecretSealingError::Crypto(format!("encryption failed: {e}")))?;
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
    let (nonce_bytes, ciphertext) = bytes.split_at(12);
    let cipher = Aes256Gcm::new_from_slice(kek)
        .map_err(|e| SecretSealingError::Crypto(format!("KEK invalid: {e}")))?;
    // hybrid-array 0.4 dropped `From<&[u8]>` for the nonce reference; go through TryFrom.
    let nonce: &Nonce<Aes256Gcm> = nonce_bytes
        .try_into()
        .map_err(|_| SecretSealingError::Crypto("stored nonce has invalid length".to_string()))?;
    let plaintext = cipher.decrypt(nonce, ciphertext).map_err(|_| {
        SecretSealingError::Crypto(
            "secret decryption failed (was [jwt] secret rotated?)".to_string(),
        )
    })?;
    String::from_utf8(plaintext)
        .map_err(|e| SecretSealingError::Crypto(format!("decrypted secret not UTF-8: {e}")))
}

pub fn seal_secret(plaintext: &str) -> Result<String, SecretSealingError> {
    encrypt_value(&global_kek()?, plaintext)
}

/// Legacy plaintext passes through; a prefixed value that fails to decrypt is a loud error.
pub fn unseal_secret(stored: &str) -> Result<String, SecretSealingError> {
    if !stored.starts_with(CIPHERTEXT_PREFIX) {
        return Ok(stored.to_string());
    }
    decrypt_value(&global_kek()?, stored)
}

/// Passthrough wrapper: reads before init (unit tests without
/// `build_app_state`) must not fail. An undecryptable prefixed value is logged
/// loudly and returned verbatim — the caller gets the ciphertext, and provider
/// auth fails downstream; use [`unseal_secret`] to see the error itself.
pub fn unseal_secret_or_passthrough(stored: &str) -> String {
    unseal_secret(stored).unwrap_or_else(|error| {
        if matches!(error, SecretSealingError::NotInitialized) {
            return stored.to_string();
        }
        // No error channel here: log the real cause, return the stored string as-is.
        tracing::error!(error = %error, "Failed to unseal realm-config secret");
        stored.to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // The KEK is a pure function of the secret — cross-process decrypt must hold.
    const SEALING_TEST_SECRET: &str = "sealing-test-shared-secret";

    #[test]
    fn kek_derivation_is_deterministic_and_secret_sensitive() {
        assert_eq!(derive_kek("secret-a"), derive_kek("secret-a"));
        assert_ne!(derive_kek("secret-a"), derive_kek("secret-b"));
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

    // A rotated secret must fail loud, not yield garbage.
    #[test]
    fn unseal_under_wrong_secret_fails_loud() {
        let kek = derive_kek("secret-a");
        let sealed = encrypt_value(&kek, "value").unwrap();
        let wrong = derive_kek("secret-b");
        assert!(decrypt_value(&wrong, &sealed).is_err());
    }

    #[test]
    fn legacy_plaintext_passes_through() {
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

pub enum SecretScope<'a> {
    Idp(&'a str),
    Scim(&'a str, uuid::Uuid),
}
impl SecretScope<'_> {
    fn material(
        &self,
        secret: &str,
    ) -> Result<(&'static str, Aes256Gcm, String), SecretSealingError> {
        if secret.is_empty() {
            return Err(SecretSealingError::NotInitialized);
        }
        let (prefix, domain, aad) = match self {
            Self::Idp(r) => ("eic_saml1:", "herald:v1:eic-saml-idp:", r.to_string()),
            Self::Scim(r, id) => (
                "eic_scim1:",
                "herald:v1:eic-scim-outbound:",
                format!("{r}:{id}"),
            ),
        };
        let key = Sha256::new()
            .chain_update(domain)
            .chain_update(secret)
            .finalize();
        Ok((prefix, Aes256Gcm::new(&key), aad))
    }
}
pub fn seal_scoped_secret(
    secret: &str,
    scope: SecretScope<'_>,
    value: &str,
) -> Result<String, SecretSealingError> {
    let (prefix, cipher, aad) = scope.material(secret)?;
    let nonce = Nonce::<Aes256Gcm>::generate();
    let encrypted = cipher
        .encrypt(
            &nonce,
            aes_gcm::aead::Payload {
                msg: value.as_bytes(),
                aad: aad.as_bytes(),
            },
        )
        .map_err(|_| SecretSealingError::Crypto("Encryption failed".into()))?;
    let mut bytes = nonce.to_vec();
    bytes.extend(encrypted);
    Ok(format!("{prefix}{}", URL_SAFE_NO_PAD.encode(bytes)))
}
pub fn unseal_scoped_secret(
    secret: &str,
    scope: SecretScope<'_>,
    value: &str,
) -> Result<String, SecretSealingError> {
    let (prefix, cipher, aad) = scope.material(secret)?;
    let invalid = || SecretSealingError::Crypto("Invalid scoped ciphertext".into());
    let bytes = URL_SAFE_NO_PAD
        .decode(value.strip_prefix(prefix).ok_or_else(invalid)?)
        .map_err(|_| invalid())?;
    let (nonce, msg) = bytes.split_at_checked(12).ok_or_else(invalid)?;
    let plain = cipher
        .decrypt(
            nonce.try_into().map_err(|_| invalid())?,
            aes_gcm::aead::Payload {
                msg,
                aad: aad.as_bytes(),
            },
        )
        .map_err(|_| invalid())?;
    String::from_utf8(plain).map_err(|_| invalid())
}

#[test]
fn identity_center_sealed_credentials_cannot_move_between_realms_apps_or_purposes() {
    let id = uuid::Uuid::now_v7();
    let scope = || SecretScope::Scim("a", id);
    let sealed = seal_scoped_secret("secret", scope(), "token").unwrap();
    assert_eq!(
        unseal_scoped_secret("secret", scope(), &sealed).unwrap(),
        "token"
    );
    for other in [
        SecretScope::Idp("a"),
        SecretScope::Scim("b", id),
        SecretScope::Scim("a", uuid::Uuid::now_v7()),
    ] {
        assert!(unseal_scoped_secret("secret", other, &sealed).is_err());
    }
    assert!(unseal_scoped_secret("secret", scope(), "plaintext").is_err());
}
