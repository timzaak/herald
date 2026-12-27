//! Test-only helpers shared by infra-iap unit tests.

/// Fresh 2048-bit RSA keypair as PKCS#1 PEM (~tens of ms — avoids a static fixture).
pub(crate) fn fresh_rsa_pem() -> Vec<u8> {
    use getrandom::SysRng;
    use rsa::PrivateKey;
    use rsa::pkcs1::{EncodeRsaPrivateKey, LineEnding};
    let mut rng = SysRng;
    let key = PrivateKey::new(&mut rng, 2048).expect("generate RSA keypair");
    key.to_pkcs1_pem(LineEnding::LF)
        .expect("encode PKCS#1 PEM")
        .as_bytes()
        .to_vec()
}
