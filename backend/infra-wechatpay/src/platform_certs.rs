//! Platform certificates (downloaded via `GET /v3/certificates`, AES-256-GCM
//! encrypted) verifying callback signatures; in-memory per-realm cache, no
//! persistence to `realm_config` (DEC-wechat-support-008). A manual
//! `platform_public_key` override is preferred over the cache.

use std::sync::Arc;

use chrono::{DateTime, Utc};
use moka::future::Cache;
use once_cell::sync::Lazy;

use crate::error::WechatPayError;
use crate::models::PlatformCert;
use crate::models::{EncryptedCert, RawPlatformCertEntry};
use crate::signing::decrypt_aes_gcm;

/// Upper bound on trusting a cached certificate set without re-checking expiry.
const CACHE_TTL_SECONDS: u64 = 6 * 3600;
/// Default per-realm throttle on unknown-serial `/v3/certificates` refetches.
const DEFAULT_REFETCH_THROTTLE: std::time::Duration = std::time::Duration::from_secs(5 * 60);

/// In-memory platform certificate cache, keyed by realm id. The process-wide
/// default is shared across all per-request clients.
#[derive(Clone)]
pub struct PlatformCertCache {
    inner: Cache<String, Arc<Vec<PlatformCert>>>,
    /// Per-realm unknown-serial refetch gates: WeChat requires re-fetching
    /// `/v3/certificates` on an unknown serial (cert rotation), but a webhook
    /// flood with made-up serials must not cause one signed download per request.
    refetch_gates: Cache<String, ()>,
}

impl PlatformCertCache {
    pub fn new() -> Self {
        Self::with_refetch_throttle(DEFAULT_REFETCH_THROTTLE)
    }

    /// Shortened refetch throttle so rotation convergence is testable.
    pub(crate) fn with_refetch_throttle(refetch_throttle: std::time::Duration) -> Self {
        Self {
            inner: Cache::builder()
                .time_to_live(std::time::Duration::from_secs(CACHE_TTL_SECONDS))
                .max_capacity(10_000)
                .build(),
            refetch_gates: Cache::builder()
                .time_to_live(refetch_throttle)
                .max_capacity(10_000)
                .build(),
        }
    }

    pub async fn get(&self, realm_id: &str) -> Option<Arc<Vec<PlatformCert>>> {
        self.inner.get(realm_id).await
    }

    pub async fn insert(&self, realm_id: &str, certs: Vec<PlatformCert>) {
        self.inner
            .insert(realm_id.to_string(), Arc::new(certs))
            .await;
    }

    /// Claims the realm's refetch slot; best-effort mutual exclusion — concurrent
    /// callers may both win, meaning a bounded handful of downloads, never one per request.
    pub async fn try_begin_refetch(&self, realm_id: &str) -> bool {
        if self.refetch_gates.get(realm_id).await.is_some() {
            return false;
        }
        self.refetch_gates.insert(realm_id.to_string(), ()).await;
        true
    }

    /// A certificate close to expiry REMAINS USABLE: during WeChat's rotation
    /// overlap the old serial's callbacks must still verify against the cached
    /// key — only set-refresh decisions care about freshness (review 20260919 finding 6).
    pub fn find_valid<'a>(
        certs: &'a [PlatformCert],
        serial: &str,
        now: DateTime<Utc>,
    ) -> Option<&'a PlatformCert> {
        certs
            .iter()
            .find(|c| c.serial_no == serial && c.expire_time > now)
    }
}

impl Default for PlatformCertCache {
    fn default() -> Self {
        Self::new()
    }
}

static SHARED_CACHE: Lazy<PlatformCertCache> = Lazy::new(PlatformCertCache::new);

impl PlatformCertCache {
    /// Process-wide shared cache used by `WechatPayClient::new`.
    pub fn shared() -> PlatformCertCache {
        SHARED_CACHE.clone()
    }
}

/// Decrypts the `GET /v3/certificates` response entries into `PlatformCert`s.
pub fn parse_platform_certs(
    body: &str,
    api_v3_key: &str,
) -> Result<Vec<PlatformCert>, WechatPayError> {
    let entries: Vec<RawPlatformCertEntry> =
        serde_json::from_str(body).map_err(|e| WechatPayError::Parse(e.to_string()))?;

    entries
        .into_iter()
        .map(|entry| decrypt_platform_cert(&entry, api_v3_key))
        .collect()
}

fn decrypt_platform_cert(
    entry: &RawPlatformCertEntry,
    api_v3_key: &str,
) -> Result<PlatformCert, WechatPayError> {
    let EncryptedCert {
        nonce,
        associated_data,
        ciphertext,
        ..
    } = &entry.encrypt_certificate;
    let cert_pem = decrypt_aes_gcm(ciphertext, associated_data, nonce, api_v3_key)?;
    // Store the bare SPKI public key, not the certificate: verification parses
    // SPKI/PKCS#1 PEMs only, so an unextracted X.509 cert would reject every
    // legitimate callback. Fail-closed on unparseable certs (no cache poisoning).
    let public_key_pem = crate::signing::extract_spki_public_key_pem(&cert_pem)?;
    let expire_time = parse_rfc3339(&entry.expire_time)?;
    Ok(PlatformCert {
        serial_no: entry.serial_no.clone(),
        public_key_pem,
        expire_time,
    })
}

fn parse_rfc3339(s: &str) -> Result<DateTime<Utc>, WechatPayError> {
    DateTime::parse_from_rfc3339(s)
        .map(|dt| dt.with_timezone(&Utc))
        .map_err(|e| WechatPayError::Parse(format!("invalid timestamp {s:?}: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use aes_gcm::aead::{Aead, KeyInit, Payload};
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;

    fn encrypt_for_cert(plain: &str, key: &[u8], nonce: &[u8], aad: &str) -> String {
        let cipher = aes_gcm::Aes256Gcm::new_from_slice(key).unwrap();
        let ct = cipher
            .encrypt(
                &(nonce.try_into().expect("test nonce is 12 bytes")),
                Payload {
                    msg: plain.as_bytes(),
                    aad: aad.as_bytes(),
                },
            )
            .unwrap();
        STANDARD.encode(ct)
    }

    #[test]
    fn parse_platform_certs_decrypts_entries() {
        let key = b"0123456789abcdef0123456789abcdef";
        // A real X.509 cert PEM: WeChat delivers certificates, and the stored
        // value must be the extracted bare SPKI public key (P1-1), not the cert.
        let cert_pem = include_str!("../tests/test_platform_cert.pem");
        let ct = encrypt_for_cert(cert_pem, key, b"nonce1234567", "cert");
        let body = format!(
            "[{{\"serial_no\":\"S1\",\"effective_time\":\"2026-01-01T00:00:00+08:00\",\"expire_time\":\"2027-01-01T00:00:00+08:00\",\"encrypt_certificate\":{{\"algorithm\":\"AEAD_AES_256_GCM\",\"nonce\":\"nonce1234567\",\"associated_data\":\"cert\",\"ciphertext\":\"{ct}\"}}}}]"
        );
        let certs = parse_platform_certs(&body, std::str::from_utf8(key).unwrap()).unwrap();
        assert_eq!(certs.len(), 1);
        assert_eq!(certs[0].serial_no, "S1");
        assert!(
            certs[0]
                .public_key_pem
                .starts_with("-----BEGIN PUBLIC KEY-----"),
            "downloaded certs must be stored as bare SPKI public keys, got: {}",
            &certs[0].public_key_pem[..40]
        );
    }

    // Fail-closed: a corrupt certificate must error at download-parse time
    // instead of poisoning the cache with a key that rejects every callback.
    #[test]
    fn parse_platform_certs_rejects_unparseable_certificate() {
        let key = b"0123456789abcdef0123456789abcdef";
        let ct = encrypt_for_cert(
            "-----BEGIN CERTIFICATE-----not-a-cert-----END CERTIFICATE-----",
            key,
            b"nonce1234567",
            "cert",
        );
        let body = format!(
            "[{{\"serial_no\":\"S1\",\"effective_time\":\"2026-01-01T00:00:00+08:00\",\"expire_time\":\"2027-01-01T00:00:00+08:00\",\"encrypt_certificate\":{{\"algorithm\":\"AEAD_AES_256_GCM\",\"nonce\":\"nonce1234567\",\"associated_data\":\"cert\",\"ciphertext\":\"{ct}\"}}}}]"
        );
        let result = parse_platform_certs(&body, std::str::from_utf8(key).unwrap());
        assert!(
            result.is_err(),
            "an unparseable X.509 cert must fail the parse, not store an unusable key"
        );
    }

    // Regression (review 20260919 finding 6): a cert stays usable until it actually
    // expires — the old find_fresh refused certs within 30min of expiry, rejecting
    // callbacks whose correct key was already cached.
    #[test]
    fn find_valid_uses_certificates_until_expiry() {
        let now = Utc::now();
        let close_to_expiry = PlatformCert {
            serial_no: "overlapping".into(),
            public_key_pem: "k".into(),
            expire_time: now + chrono::Duration::minutes(5),
        };
        let expired = PlatformCert {
            serial_no: "expired".into(),
            public_key_pem: "k".into(),
            expire_time: now - chrono::Duration::minutes(1),
        };
        let certs = vec![close_to_expiry, expired];
        assert!(PlatformCertCache::find_valid(&certs, "overlapping", now).is_some());
        assert!(PlatformCertCache::find_valid(&certs, "expired", now).is_none());
        assert!(PlatformCertCache::find_valid(&certs, "absent", now).is_none());
    }

    // An unknown serial triggers at most one refetch per realm per throttle window.
    #[tokio::test]
    async fn refetch_throttle_gates_repeat_refetches() {
        let cache = PlatformCertCache::with_refetch_throttle(std::time::Duration::from_millis(50));
        assert!(cache.try_begin_refetch("realm").await);
        assert!(
            !cache.try_begin_refetch("realm").await,
            "within the window a second refetch is rejected from the gate"
        );
        assert!(
            cache.try_begin_refetch("other-realm").await,
            "the gate is per realm"
        );
        tokio::time::sleep(std::time::Duration::from_millis(60)).await;
        assert!(
            cache.try_begin_refetch("realm").await,
            "after the window the gate clears so a rotation can converge"
        );
    }
}
