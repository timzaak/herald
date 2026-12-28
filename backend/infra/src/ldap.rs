// Search-then-bind wrapper over ldap3 (design support-ldap §9.3). Error
// contract (design §9.1): `InvalidCredentials` (zero/multiple hits, rejected
// user bind) → 401; `Unavailable` covers connection/timeout/protocol errors and
// directory misconfiguration (PRD §4.2 "directory configuration error").

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use herald_domain::ldap::{
    LdapAuthError, LdapAuthenticatedUser, LdapAuthenticator, LdapLoginConfig,
};
use herald_domain::security_constants::{LDAP_CONNECT_TIMEOUT_SECONDS, LDAP_TIMEOUT_SECONDS};
use ldap3::{LdapConnAsync, LdapConnSettings, Scope, SearchEntry, ldap_escape};
use rustls_pki_types::CertificateDer;
use rustls_pki_types::pem::PemObject;

pub struct Ldap3Authenticator {
    /// Built `ClientConfig`s keyed by the exact `caCertPem` value: building one
    /// reads the whole OS trust store and must not repeat per login.
    client_configs: std::sync::RwLock<HashMap<String, Arc<rustls::ClientConfig>>>,
}

impl Ldap3Authenticator {
    pub fn new() -> Self {
        Self {
            client_configs: std::sync::RwLock::new(HashMap::new()),
        }
    }

    fn cached_extra_ca_config(
        &self,
        settings: &herald_domain::ldap::LdapDirectorySettings,
    ) -> Result<Option<Arc<rustls::ClientConfig>>, LdapAuthError> {
        let Some(pem) = settings
            .ca_cert_pem
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty())
        else {
            return Ok(None);
        };

        if let Some(hit) = self
            .client_configs
            .read()
            .expect("LDAP client-config cache poisoned")
            .get(pem)
        {
            return Ok(Some(hit.clone()));
        }

        let Some(built) = extra_ca_client_config(settings)? else {
            return Ok(None);
        };
        self.client_configs
            .write()
            .expect("LDAP client-config cache poisoned")
            .insert(pem.to_string(), built.clone());
        Ok(Some(built))
    }
}

impl Default for Ldap3Authenticator {
    fn default() -> Self {
        Self::new()
    }
}

/// Trust is ADDITIVE (system store + optional `caCertPem`); certificate
/// verification stays ON. A broken stored value must fail loud.
fn extra_ca_client_config(
    settings: &herald_domain::ldap::LdapDirectorySettings,
) -> Result<Option<Arc<rustls::ClientConfig>>, LdapAuthError> {
    let Some(pem) = settings
        .ca_cert_pem
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
    else {
        return Ok(None);
    };

    // System certs (lenient) + configured CA(s) layered on top.
    let mut roots = rustls::RootCertStore::empty();
    let native = rustls_native_certs::load_native_certs();
    for cert in native.certs {
        let _ = roots.add(cert);
    }

    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(pem.as_bytes())
        .collect::<Result<_, _>>()
        .map_err(|e| LdapAuthError::Unavailable(format!("caCertPem: invalid PEM: {e}")))?;
    if certs.is_empty() {
        return Err(LdapAuthError::Unavailable(
            "caCertPem: no certificates found".to_string(),
        ));
    }
    for cert in certs {
        roots.add(cert).map_err(|e| {
            LdapAuthError::Unavailable(format!("caCertPem: unusable certificate: {e}"))
        })?;
    }

    // rustls 0.23.49 deprecated the process-default `builder()`; pin the ring
    // provider explicitly (matches the workspace rustls feature set and
    // DEC-support-ldap-004). ring's provider is deprecated upstream in favor
    // of aws-lc-rs, but switching backends is out of scope here.
    #[allow(deprecated, reason = "ring stays the pinned backend for now")]
    let provider = rustls::crypto::ring::default_provider();
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .map_err(|e| LdapAuthError::Unavailable(format!("tls config unusable: {e}")))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(Some(Arc::new(config)))
}

fn render_filter(
    settings: &herald_domain::ldap::LdapDirectorySettings,
    username: &str,
) -> Result<String, LdapAuthError> {
    // RFC 4515 escaping of the attacker-controlled username = LDAP-injection defense (design §6.3).
    let escaped = ldap_escape(username);
    herald_domain::ldap::render_user_filter(&settings.user_filter, &escaped).map_err(|e| {
        tracing::warn!(error = %e, "LDAP user filter template rejected at render time");
        LdapAuthError::Unavailable("invalid user filter configuration".to_string())
    })
}

impl LdapAuthenticator for Ldap3Authenticator {
    fn authenticate<'a>(
        &'a self,
        config: &'a LdapLoginConfig,
        username: &'a str,
        password: &'a str,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<Output = Result<LdapAuthenticatedUser, LdapAuthError>>
                + Send
                + 'a,
        >,
    > {
        Box::pin(async move {
            // Whole-sequence wall-clock budget: ldap3 0.12 only offers a connect
            // timeout (design §8, D2-7); a slow directory fails as 503, not a
            // pinned worker.
            match tokio::time::timeout(
                Duration::from_secs(LDAP_TIMEOUT_SECONDS),
                self.authenticate_inner(config, username, password),
            )
            .await
            {
                Ok(result) => result,
                Err(_) => Err(LdapAuthError::Unavailable(format!(
                    "LDAP operation exceeded {LDAP_TIMEOUT_SECONDS}s budget"
                ))),
            }
        })
    }
}

impl Ldap3Authenticator {
    async fn authenticate_inner(
        &self,
        config: &LdapLoginConfig,
        username: &str,
        password: &str,
    ) -> Result<LdapAuthenticatedUser, LdapAuthError> {
        let settings = &config.settings;

        let mut conn_settings = LdapConnSettings::new()
            .set_conn_timeout(Duration::from_secs(LDAP_CONNECT_TIMEOUT_SECONDS));
        if let Some(config) = self.cached_extra_ca_config(settings)? {
            conn_settings = conn_settings.set_config(config);
        }
        // `ldaps://` TLS via scheme; `ldap://` negotiates StartTLS (pairing enforced
        // at write time). Verification stays ON — deliberately no disable option (design §7).
        if settings.starttls {
            conn_settings = conn_settings.set_starttls(true);
        }

        let (conn, mut ldap) = LdapConnAsync::with_settings(conn_settings, &settings.url)
            .await
            .map_err(|e| unavailable("connect", &settings.url, e))?;
        ldap3::drive!(conn);

        // A rejected service account is a directory misconfiguration → Unavailable, not 401.
        let search_bind_dn = settings.bind_dn.as_deref().unwrap_or("");
        let search_bind_pw = match settings.bind_dn.as_deref() {
            Some(_) => config.bind_password.as_deref().ok_or_else(|| {
                LdapAuthError::Unavailable(
                    "bind_dn configured but bind_password config row is missing".to_string(),
                )
            })?,
            None => "",
        };
        ldap.simple_bind(search_bind_dn, search_bind_pw)
        .await
        .map_err(|e| unavailable("service bind", &settings.url, e))?
        .success()
        .map_err(|e| {
            tracing::warn!(error = %e, "LDAP service-account bind rejected (credentials invalid?)");
            LdapAuthError::Unavailable("LDAP service-account bind failed".to_string())
        })?;

        // Exactly one hit required (DEC-009: zero/multiple = generalized failure, no guess-binding).
        let filter = render_filter(settings, username)?;
        let mut requested_attrs = vec![settings.mail_attribute.as_str()];
        if let Some(display_attr) = settings.display_name_attribute.as_deref() {
            requested_attrs.push(display_attr);
        }
        let (entries, _result) = ldap
            .search(&settings.base_dn, Scope::Subtree, &filter, requested_attrs)
            .await
            .map_err(|e| unavailable("search", &settings.url, e))?
            .success()
            .map_err(|e| unavailable("search result", &settings.url, e))?;

        if entries.len() != 1 {
            tracing::debug!(
                hit_count = entries.len(),
                "LDAP user search did not return exactly one entry",
            );
            return Err(LdapAuthError::InvalidCredentials);
        }
        let entry = SearchEntry::construct(entries.into_iter().next().expect("len checked == 1"));
        let dn = entry.dn;
        let email = entry
            .attrs
            .get(&settings.mail_attribute)
            .and_then(|values| values.first())
            .filter(|mail| !mail.trim().is_empty())
            .cloned();
        let display_name = settings
            .display_name_attribute
            .as_deref()
            .and_then(|attr| entry.attrs.get(attr))
            .and_then(|values| values.first())
            .filter(|name| !name.trim().is_empty())
            .cloned();

        let user_bind = ldap.simple_bind(&dn, password).await;
        if let Err(e) = ldap.unbind().await {
            tracing::debug!(error = %e, "LDAP unbind failed (ignored)");
        }
        match user_bind {
            Ok(result) if result.rc == 0 => Ok(LdapAuthenticatedUser {
                dn,
                email,
                display_name,
            }),
            Ok(result) => {
                tracing::debug!(rc = result.rc, "LDAP user bind rejected");
                Err(LdapAuthError::InvalidCredentials)
            }
            Err(e) => Err(unavailable("user bind", &settings.url, e)),
        }
    }
}

/// Transport/protocol errors → `Unavailable` (503); detail is tracing-only.
fn unavailable(step: &str, url: &str, error: ldap3::LdapError) -> LdapAuthError {
    tracing::warn!(step = step, url = %url, error = %error, "LDAP directory operation failed");
    LdapAuthError::Unavailable(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use herald_domain::ldap::LdapDirectorySettings;

    fn settings_with_ca(pem: Option<&str>) -> LdapDirectorySettings {
        LdapDirectorySettings {
            ca_cert_pem: pem.map(str::to_string),
            ..LdapDirectorySettings::default()
        }
    }

    #[test]
    fn extra_ca_absent_means_default_trust_only() {
        assert!(matches!(
            extra_ca_client_config(&settings_with_ca(None)),
            Ok(None)
        ));
    }

    #[test]
    fn extra_ca_non_pem_value_fails_loud() {
        // Fail loud on legacy/directly-written rows instead of silently skipping configured trust.
        let err = extra_ca_client_config(&settings_with_ca(Some("not a pem")))
            .expect_err("non-PEM value must be an error");
        let LdapAuthError::Unavailable(detail) = err else {
            panic!("expected Unavailable, got {err:?}");
        };
        assert!(detail.contains("caCertPem"), "detail should name the field");
    }

    #[test]
    fn extra_ca_fixture_pem_loads() {
        crate::crypto_provider::install_ring_crypto_provider();
        let pem = include_str!("../tests/ldap-directory-assets/certs/ca.crt");
        assert!(
            extra_ca_client_config(&settings_with_ca(Some(pem)))
                .expect("fixture PEM should load")
                .is_some()
        );
    }
}
