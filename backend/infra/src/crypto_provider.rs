/// Installs the ring-backed rustls provider as the process default (idempotent).
///
/// The TLS graph mixes ring (reqwest 0.12 `rustls-tls`, ldap3 `tls-rustls-ring` —
/// DEC-support-ldap-004) with aws-lc-rs (opentelemetry-http 0.33 → reqwest 0.13
/// `rustls`), so rustls cannot auto-select; install before the first TLS use.
pub fn install_ring_crypto_provider() {
    #[allow(deprecated, reason = "ring stays the pinned backend for now")]
    let _ = rustls::crypto::ring::default_provider().install_default();
}
