//! v3 request signing (RSA-SHA256, merchant private key), callback signature
//! verification (platform public key), and AES-256-GCM decryption (APIv3 Key).
//! Self-built — no third-party SDK (DEC-wechat-support-004).

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use rsa::pkcs1::{DecodeRsaPrivateKey, DecodeRsaPublicKey};
use rsa::pkcs1v15::Pkcs1v15Sign;
use rsa::pkcs8::{DecodePrivateKey, DecodePublicKey};
use rsa::sha2::{Digest, Sha256};
use rsa::{PrivateKey, PublicKey};

use crate::error::WechatPayError;

pub const AUTH_SCHEME: &str = "WECHATPAY2-SHA256-RSA2048";

/// Message to sign per the v3 spec: `{method}\n{url_with_query}\n{timestamp}\n{nonce}\n{body}\n`
/// (path + query, no host; empty body for GET), RSA-SHA256 with the merchant key.
#[allow(clippy::too_many_arguments)]
pub fn build_authorization_header(
    private_key: &PrivateKey,
    mch_id: &str,
    serial_no: &str,
    method: &str,
    url_with_query: &str,
    body: &str,
    timestamp: &str,
    nonce: &str,
) -> Result<String, WechatPayError> {
    let signature = sign_message(private_key, method, url_with_query, timestamp, nonce, body)?;
    Ok(format!(
        "{AUTH_SCHEME} mchid=\"{mch_id}\",nonce_str=\"{nonce}\",timestamp=\"{timestamp}\",serial_no=\"{serial_no}\",signature=\"{signature}\""
    ))
}

fn sign_message(
    key: &PrivateKey,
    method: &str,
    url_with_query: &str,
    timestamp: &str,
    nonce: &str,
    body: &str,
) -> Result<String, WechatPayError> {
    let message = format!("{method}\n{url_with_query}\n{timestamp}\n{nonce}\n{body}\n");
    let digest = Sha256::digest(message.as_bytes());
    let sig = key.sign(Pkcs1v15Sign::new::<Sha256>(), &digest)?;
    Ok(STANDARD.encode(sig))
}

/// JSAPI `paySign`; message is `{appId}\n{timeStamp}\n{nonceStr}\n{package}\n`.
pub fn sign_jsapi_params(
    key: &PrivateKey,
    app_id: &str,
    time_stamp: &str,
    nonce_str: &str,
    package: &str,
) -> Result<String, WechatPayError> {
    let message = format!("{app_id}\n{time_stamp}\n{nonce_str}\n{package}\n");
    let digest = Sha256::digest(message.as_bytes());
    let sig = key.sign(Pkcs1v15Sign::new::<Sha256>(), &digest)?;
    Ok(STANDARD.encode(sig))
}

/// Extracts the SPKI public-key PEM from an X.509 `BEGIN CERTIFICATE` PEM.
///
/// `/v3/certificates` delivers certs but `verify_callback_signature` parses
/// bare public keys — without this extraction every auto-downloaded platform
/// cert rejects all legitimate callbacks. The manual `platform_public_key`
/// override already arrives as a bare key and is unaffected.
pub fn extract_spki_public_key_pem(cert_pem: &str) -> Result<String, WechatPayError> {
    use rsa::pkcs8::EncodePublicKey;
    use x509_cert::certificate::Certificate;
    use x509_cert::der::{DecodePem, Encode};

    let cert = Certificate::from_pem(cert_pem.as_bytes()).map_err(|e| {
        WechatPayError::ConfigInvalid(format!("invalid platform certificate PEM: {e}"))
    })?;
    let spki_der = cert
        .tbs_certificate()
        .subject_public_key_info()
        .to_der()
        .map_err(|e| {
            WechatPayError::ConfigInvalid(format!("invalid platform certificate SPKI: {e}"))
        })?;
    let public_key = PublicKey::from_public_key_der(&spki_der).map_err(|e| {
        WechatPayError::ConfigInvalid(format!(
            "platform certificate does not carry an RSA public key: {e}"
        ))
    })?;
    public_key
        .to_public_key_pem(rsa::pkcs8::LineEnding::LF)
        .map_err(|e| {
            WechatPayError::ConfigInvalid(format!("failed to encode platform public key: {e}"))
        })
}

/// Verification message is `{timestamp}\n{nonce}\n{body}\n` (raw request body);
/// `signature_b64` is from the `Wechatpay-Signature` header.
pub fn verify_callback_signature(
    platform_public_key_pem: &str,
    message: &str,
    signature_b64: &str,
) -> Result<(), WechatPayError> {
    let decoded_signature = STANDARD.decode(signature_b64)?;
    // Accepts SPKI and PKCS#1 PEMs — platform certs are X.509 SPKI, the manual
    // override may be either form.
    let public_key = PublicKey::from_public_key_pem(platform_public_key_pem)
        .or_else(|_| PublicKey::from_pkcs1_pem(platform_public_key_pem))
        .map_err(|_| WechatPayError::ConfigInvalid("invalid platform public key".into()))?;
    let digest = Sha256::digest(message.as_bytes());
    public_key
        .verify(Pkcs1v15Sign::new::<Sha256>(), &digest, &decoded_signature)
        .map_err(|_| WechatPayError::SignatureInvalid)
}

/// AES-256-GCM with the APIv3 Key, 12-byte nonce, `associated_data` as AAD.
pub fn decrypt_aes_gcm(
    ciphertext_b64: &str,
    associated_data: &str,
    nonce: &str,
    api_v3_key: &str,
) -> Result<String, WechatPayError> {
    use aes_gcm::aead::{Aead, KeyInit, Payload};

    let ciphertext_bytes = STANDARD.decode(ciphertext_b64)?;
    let nonce_bytes = nonce.as_bytes();
    if nonce_bytes.len() != 12 {
        return Err(WechatPayError::InvalidNonceLength(nonce_bytes.len()));
    }

    let cipher = aes_gcm::Aes256Gcm::new_from_slice(api_v3_key.as_bytes())
        .map_err(|_| WechatPayError::DecryptFailed)?;
    // aes-gcm 0.11's own `Nonce<NonceSize>` takes the length; `aead::Nonce<A>`
    // takes the algorithm — the latter matches the Aead method signatures.
    let nonce: &aes_gcm::aead::Nonce<aes_gcm::Aes256Gcm> = nonce_bytes
        .try_into()
        .map_err(|_| WechatPayError::DecryptFailed)?;

    let plaintext = cipher
        .decrypt(
            nonce,
            Payload {
                msg: ciphertext_bytes.as_slice(),
                aad: associated_data.as_bytes(),
            },
        )
        .map_err(|_| WechatPayError::DecryptFailed)?;

    Ok(String::from_utf8(plaintext)?)
}

/// PKCS#8 or PKCS#1; callers cache the result instead of re-parsing per signature.
pub fn parse_private_key(private_key_pem: &str) -> Result<PrivateKey, WechatPayError> {
    PrivateKey::from_pkcs8_pem(private_key_pem)
        .or_else(|_| PrivateKey::from_pkcs1_pem(private_key_pem))
        .map_err(|e| WechatPayError::ConfigInvalid(format!("invalid merchant private key: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    // 2048-bit RSA keypair generated for tests only (not used anywhere else).
    const TEST_PRIVATE_KEY_PEM: &str = include_str!("../tests/test_private_key.pem");

    fn public_key_pem() -> String {
        use rsa::pkcs8::EncodePublicKey;
        let key = PrivateKey::from_pkcs8_pem(TEST_PRIVATE_KEY_PEM).unwrap();
        rsa::PublicKey::from(&key)
            .to_public_key_pem(rsa::pkcs8::LineEnding::LF)
            .unwrap()
    }

    fn test_key() -> PrivateKey {
        parse_private_key(TEST_PRIVATE_KEY_PEM).unwrap()
    }

    #[test]
    fn request_signature_round_trips() {
        let pub_pem = public_key_pem();
        let auth = build_authorization_header(
            &test_key(),
            "1900000109",
            "abc_serial",
            "POST",
            "/v3/pay/transactions/native",
            "{\"foo\":1}",
            "1700000000",
            "nonce-xyz",
        )
        .unwrap();
        assert!(auth.starts_with("WECHATPAY2-SHA256-RSA2048 mchid=\"1900000109\""));
        let sig = auth
            .split("signature=\"")
            .nth(1)
            .and_then(|s| s.strip_suffix('"'))
            .expect("signature field present");
        let message = "POST\n/v3/pay/transactions/native\n1700000000\nnonce-xyz\n{\"foo\":1}\n";
        verify_callback_signature(&pub_pem, message, sig).expect("round-trip verifies");
    }

    #[test]
    fn callback_signature_rejects_tampered_body() {
        let pub_pem = public_key_pem();
        let auth = build_authorization_header(
            &test_key(),
            "m",
            "s",
            "POST",
            "/v3/pay/transactions/native",
            "body-a",
            "ts",
            "nn",
        )
        .unwrap();
        let sig = auth
            .split("signature=\"")
            .nth(1)
            .unwrap()
            .strip_suffix('"')
            .unwrap();
        let good = "POST\n/v3/pay/transactions/native\nts\nnn\nbody-a\n";
        verify_callback_signature(&pub_pem, good, sig).expect("original verifies");
        let tampered = "POST\n/v3/pay/transactions/native\nts\nnn\nbody-b\n";
        let err = verify_callback_signature(&pub_pem, tampered, sig).unwrap_err();
        assert!(matches!(err, WechatPayError::SignatureInvalid));
    }

    // P1-1 regression: /v3/certificates delivers X.509 certificates; the SPKI
    // public key extracted from one must verify a real callback signature —
    // before the fix, a downloaded cert PEM could never parse and every
    // callback without a manual override was rejected (fail-closed on legit traffic).
    #[test]
    fn spki_extracted_from_x509_cert_verifies_callback_signature() {
        let cert_pem = include_str!("../tests/test_platform_cert.pem");
        let spki_pem = extract_spki_public_key_pem(cert_pem).expect("SPKI extraction succeeds");

        let message = "POST\n/v3/pay/notifications\n1700000000\nnonce-abc\n{\"resource\":{}}\n";
        let signature = sign_message(
            &test_key(),
            "POST",
            "/v3/pay/notifications",
            "1700000000",
            "nonce-abc",
            "{\"resource\":{}}",
        )
        .unwrap();
        verify_callback_signature(&spki_pem, message, &signature)
            .expect("a signature made by the cert's key must verify against the extracted SPKI");
    }

    // The extracted SPKI is not a free pass: a signature from a different key
    // (forged callback) must still be rejected.
    #[test]
    fn spki_extracted_from_x509_cert_rejects_forged_signature() {
        let cert_pem = include_str!("../tests/test_platform_cert.pem");
        let spki_pem = extract_spki_public_key_pem(cert_pem).expect("SPKI extraction succeeds");

        let message = "POST\n/v3/pay/notifications\nts\nnn\nforged-body\n";
        let err = verify_callback_signature(&spki_pem, message, "AAAA").unwrap_err();
        assert!(
            matches!(
                err,
                WechatPayError::SignatureInvalid | WechatPayError::ConfigInvalid(_)
            ),
            "forged signature must not verify, got: {err:?}"
        );
    }

    #[test]
    fn spki_extraction_rejects_non_certificate_pem() {
        let result = extract_spki_public_key_pem(public_key_pem().as_str());
        assert!(
            result.is_err(),
            "a bare SPKI PEM is not a certificate — extraction must fail closed"
        );
    }

    #[test]
    fn aes_gcm_decrypt_round_trips() {
        use aes_gcm::aead::{Aead, KeyInit, Payload};
        let key = b"0123456789abcdef0123456789abcdef"; // 32 bytes
        let nonce_bytes = b"123456789012"; // 12 bytes
        let cipher = aes_gcm::Aes256Gcm::new_from_slice(key).unwrap();
        let ct = cipher
            .encrypt(
                &(nonce_bytes
                    .as_slice()
                    .try_into()
                    .expect("test nonce is 12 bytes")),
                Payload {
                    msg: b"{\"out_trade_no\":\"CAS_ab_x\"}",
                    aad: b"transaction",
                },
            )
            .unwrap();
        let ct_b64 = STANDARD.encode(&ct);
        let plain = decrypt_aes_gcm(
            &ct_b64,
            "transaction",
            "123456789012",
            std::str::from_utf8(key).unwrap(),
        )
        .unwrap();
        assert_eq!(plain, "{\"out_trade_no\":\"CAS_ab_x\"}");
    }

    #[test]
    fn aes_gcm_rejects_bad_nonce_length() {
        let err =
            decrypt_aes_gcm("AAAA", "ad", "short", "0123456789abcdef0123456789abcdef").unwrap_err();
        assert!(matches!(err, WechatPayError::InvalidNonceLength(5)));
    }

    #[test]
    fn jsapi_pay_sign_round_trips() {
        let pub_pem = public_key_pem();
        let pay_sign = sign_jsapi_params(
            &test_key(),
            "wx123",
            "1700000000",
            "nonce-str",
            "prepay_id=wx2026abc",
        )
        .unwrap();
        let message = "wx123\n1700000000\nnonce-str\nprepay_id=wx2026abc\n";
        verify_callback_signature(&pub_pem, message, &pay_sign).expect("jsapi paySign verifies");
    }
}
