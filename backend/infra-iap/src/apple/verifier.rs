//! Wraps the upstream `SignedDataVerifier` with the bundled Apple Root CA - G3
//! trust anchor. `enable_online_checks = false` keeps verification offline
//! (certificate expiry checked against the JWS signed date, no key cache) —
//! the trust anchor is self-managed, no runtime knob.

use crate::apple::models::{
    Environment, JWSTransactionDecodedPayload, ResponseBodyV2DecodedPayload,
};
use crate::error::IapError;
use app_store_server_library::signed_data_verifier::{SignedDataVerifier, SignedDataVerifierError};
use std::sync::Arc;

/// Bundled Apple Root CA - G3 (from the Apple PKI Portal), the JWS verification
/// trust anchor. Update flow: re-download from apple.com/certificateauthority,
/// replace the file, open a PR.
pub const APPLE_ROOT_CA_G3: &[u8] = include_bytes!("../../certs/AppleRootCA-G3.cer");

/// The upstream verifier is not `Clone`, hence the `Arc`; verification is
/// read-only and cheap to share.
#[derive(Clone)]
pub struct AppleVerifier {
    inner: Arc<SignedDataVerifier>,
}

impl AppleVerifier {
    /// Rooted at the bundled Apple Root CA - G3; `bundle_id` / `environment`
    /// are matched against the decoded payload's claims.
    ///
    /// `app_apple_id` is Apple policy since upstream 6.0: **required when
    /// `environment` is `Production`** (the numeric Apple ID from App Store
    /// Connect → App Information), `None` for Sandbox / LocalTesting. The
    /// caller validates this at credential-load time with an actionable error;
    /// the upstream constructor is the fail-closed backstop.
    pub fn new(
        bundle_id: String,
        environment: Environment,
        app_apple_id: Option<i64>,
    ) -> Result<Self, IapError> {
        // Upstream takes a vector of roots; Herald pins the single Apple Root CA - G3.
        let root_certificates = vec![APPLE_ROOT_CA_G3.to_vec()];
        Self::with_root_certificates_inner(root_certificates, environment, bundle_id, app_apple_id)
    }

    /// Test-only: pin a caller-supplied (self-signed fixture) trust anchor;
    /// production uses [`AppleVerifier::new`].
    pub fn with_root_certificates(
        root_certificates: Vec<Vec<u8>>,
        bundle_id: String,
        environment: Environment,
        app_apple_id: Option<i64>,
    ) -> Result<Self, IapError> {
        Self::with_root_certificates_inner(root_certificates, environment, bundle_id, app_apple_id)
    }

    fn with_root_certificates_inner(
        root_certificates: Vec<Vec<u8>>,
        environment: Environment,
        bundle_id: String,
        app_apple_id: Option<i64>,
    ) -> Result<Self, IapError> {
        let inner = SignedDataVerifier::new(
            root_certificates,
            environment,
            bundle_id,
            app_apple_id,
            false,
        )
        .map_err(map_verifier_error)?;
        Ok(Self {
            inner: Arc::new(inner),
        })
    }

    /// Verifies a StoreKit 2 `jwsRepresentation`; any failure maps to [`IapError::AppleVerification`].
    pub fn verify_signed_transaction(
        &self,
        signed_transaction: &str,
    ) -> Result<JWSTransactionDecodedPayload, IapError> {
        self.inner
            .verify_and_decode_signed_transaction(signed_transaction)
            .map_err(map_verifier_error)
    }

    /// The decoded payload's `data.signedTransactionInfo` (when present) is a
    /// separate signed JWS the caller verifies via [`AppleVerifier::verify_signed_transaction`].
    pub fn verify_and_decode_notification(
        &self,
        signed_payload: &str,
    ) -> Result<ResponseBodyV2DecodedPayload, IapError> {
        self.inner
            .verify_and_decode_notification(signed_payload)
            .map_err(map_verifier_error)
    }

    /// Renewal info carries the auto-renew flag and grace-period expiry that
    /// DID_FAIL_TO_RENEW / DID_CHANGE_RENEWAL_STATUS act on.
    pub fn verify_signed_renewal_info(
        &self,
        signed_renewal_info: &str,
    ) -> Result<crate::apple::models::JWSRenewalInfoDecodedPayload, IapError> {
        self.inner
            .verify_and_decode_renewal_info(signed_renewal_info)
            .map_err(map_verifier_error)
    }
}

/// The upstream variant name is preserved in the message so logs can
/// distinguish bundle-id mismatches from chain failures.
fn map_verifier_error(err: SignedDataVerifierError) -> IapError {
    IapError::AppleVerification(err.to_string())
}

#[cfg(test)]
mod tests {
    //! Covers the three verification states via the upstream `LocalTesting`
    //! trick (skips signature/chain verification, as minting a real chain is
    //! brittle): valid decode, malformed rejection, and bundle-id /
    //! trust-anchor rejection — while exercising the real bundle-id +
    //! environment guards.

    use super::*;
    use base64::Engine as _;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;

    /// Encodes a `LocalTesting`-acceptable JWS: minimal header, payload JSON,
    /// dummy signature.
    fn make_local_testing_jws(payload_json: &serde_json::Value) -> String {
        let header = serde_json::json!({ "alg": "ES256", "typ" : "JWS" });
        let header_b64 = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&header).unwrap());
        let payload_b64 = URL_SAFE_NO_PAD.encode(serde_json::to_vec(payload_json).unwrap());
        let signature_b64 = URL_SAFE_NO_PAD.encode(b"dummy-signature");
        format!("{header_b64}.{payload_b64}.{signature_b64}")
    }

    #[test]
    fn verify_signed_transaction_accepts_matching_bundle_and_environment() {
        let verifier = AppleVerifier::with_root_certificates(
            vec![APPLE_ROOT_CA_G3.to_vec()],
            "com.herald.test".to_string(),
            Environment::LocalTesting,
            None,
        )
        .expect("LocalTesting verifier construction needs no app_apple_id");

        let payload = serde_json::json!({
            "bundleId": "com.herald.test",
            "environment": "LocalTesting",
            "originalTransactionId": "2000000123456789",
            "transactionId": "2000000123456789",
            "productId": "com.herald.test.pro.monthly",
        });
        let jws = make_local_testing_jws(&payload);

        let decoded = verifier
            .verify_signed_transaction(&jws)
            .expect("LocalTesting JWS with matching bundle+environment should verify");
        assert_eq!(
            decoded.original_transaction_id.as_deref(),
            Some("2000000123456789")
        );
        assert_eq!(
            decoded.product_id.as_deref(),
            Some("com.herald.test.pro.monthly")
        );
    }

    #[test]
    fn verify_signed_transaction_rejects_malformed_jws() {
        let verifier = AppleVerifier::with_root_certificates(
            vec![APPLE_ROOT_CA_G3.to_vec()],
            "com.herald.test".to_string(),
            Environment::LocalTesting,
            None,
        )
        .expect("LocalTesting verifier construction needs no app_apple_id");

        let result = verifier.verify_signed_transaction("not-a-jws");
        assert!(
            matches!(result, Err(IapError::AppleVerification(_))),
            "malformed JWS must be rejected, got {result:?}"
        );
    }

    #[test]
    fn verify_signed_transaction_rejects_bundle_id_mismatch() {
        // Stands in for the "wrong app / trust anchor" rejection state.
        let verifier = AppleVerifier::with_root_certificates(
            vec![APPLE_ROOT_CA_G3.to_vec()],
            "com.herald.test".to_string(),
            Environment::LocalTesting,
            None,
        )
        .expect("LocalTesting verifier construction needs no app_apple_id");

        let payload = serde_json::json!({
            "bundleId": "com.someone.else.app",
            "environment": "LocalTesting",
            "originalTransactionId": "2000000999999999",
        });
        let jws = make_local_testing_jws(&payload);

        let result = verifier.verify_signed_transaction(&jws);
        assert!(
            matches!(result, Err(IapError::AppleVerification(ref e))
                if e.to_string().contains("InvalidAppIdentifier")),
            "bundle-id mismatch must surface as InvalidAppIdentifier, got {result:?}"
        );
    }

    #[test]
    fn production_environment_requires_app_apple_id() {
        // WHY: Apple policy (upstream 6.0+): Production verification must be
        // bound to the app's numeric Apple ID, not bundle id alone — otherwise
        // verification silently degrades to a weaker identifier check.
        let result = AppleVerifier::with_root_certificates(
            vec![APPLE_ROOT_CA_G3.to_vec()],
            "com.herald.test".to_string(),
            Environment::Production,
            None,
        );
        let err = result.err().map(|e| e.to_string());
        assert!(
            matches!(&err, Some(e) if e.contains("InvalidAppAppleId")),
            "Production without app_apple_id must fail closed at construction, got {err:?}"
        );
    }

    #[test]
    fn verify_signed_transaction_rejects_real_jws_under_production_no_chain() {
        // A Production verifier demands a real ES256 x5c chain; a well-formed
        // local JWS without one must be rejected. app_apple_id is supplied so
        // construction succeeds and the failure lands on the chain check.
        let verifier = AppleVerifier::with_root_certificates(
            vec![APPLE_ROOT_CA_G3.to_vec()],
            "com.herald.test".to_string(),
            Environment::Production,
            Some(1_234_567_890),
        )
        .expect("Production verifier construction with app_apple_id");

        let header = serde_json::json!({ "alg": "ES256", "typ": "JWS" });
        let payload = serde_json::json!({
            "bundleId": "com.herald.test",
            "environment": "Production",
        });
        let header_b64 = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&header).unwrap());
        let payload_b64 = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&payload).unwrap());
        let sig_b64 = URL_SAFE_NO_PAD.encode(b"not-a-real-signature");
        let jws = format!("{header_b64}.{payload_b64}.{sig_b64}");

        let result = verifier.verify_signed_transaction(&jws);
        assert!(
            matches!(result, Err(IapError::AppleVerification(_))),
            "JWS without a valid Apple x5c chain must be rejected under Production, got {result:?}"
        );
    }

    #[test]
    fn verify_and_decode_notification_accepts_matching_payload() {
        let verifier = AppleVerifier::with_root_certificates(
            vec![APPLE_ROOT_CA_G3.to_vec()],
            "com.herald.test".to_string(),
            Environment::LocalTesting,
            None,
        )
        .expect("LocalTesting verifier construction needs no app_apple_id");

        // bundleId / environment live on the inner `data`; notificationUUID is required.
        let payload = serde_json::json!({
            "notificationType": "DID_RENEW",
            "notificationUUID": "00000000-0000-0000-0000-000000000000",
            "data": {
                "bundleId": "com.herald.test",
                "environment": "LocalTesting",
                "signedTransactionInfo": "header.payload.sig",
            }
        });
        let jws = make_local_testing_jws(&payload);

        let decoded = verifier
            .verify_and_decode_notification(&jws)
            .expect("LocalTesting notification with matching bundle should verify");
        assert_eq!(
            decoded.notification_type,
            Some(crate::apple::models::NotificationTypeV2::DidRenew)
        );
        assert_eq!(
            decoded
                .data
                .as_ref()
                .and_then(|d| d.signed_transaction_info.as_deref()),
            Some("header.payload.sig")
        );
    }

    #[test]
    fn default_constructor_pins_bundled_apple_root_ca() {
        // Smoke: the bundled CA is non-empty and DER-shaped, i.e. actually wired into include_bytes!.
        assert!(
            APPLE_ROOT_CA_G3.len() > 100,
            "bundled Apple Root CA must be non-trivially sized"
        );
        assert_eq!(
            &APPLE_ROOT_CA_G3[..2],
            &[0x30, 0x82],
            "DER-encoded X.509 should start with an ASN.1 SEQUENCE (0x30 0x82)"
        );
    }
}
