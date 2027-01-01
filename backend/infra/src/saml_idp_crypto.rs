use crate::secret_sealing::{SecretScope, seal_scoped_secret, unseal_scoped_secret};
use anyhow::{Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::{DateTime, Utc};
use samael::{
    AuthnResponseParams, Certificate, CertificateParams, IdentityProvider, KeySpec, PrivateKey,
    ResponseAttribute, ResponseSigning, SigningCredentials, ToXmlDocument,
};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

pub const PERSISTENT: &str = "urn:oasis:names:tc:SAML:2.0:nameid-format:persistent";
pub const POST: &str = "urn:oasis:names:tc:SAML:2.0:bindings:HTTP-POST";
pub fn fingerprint(cert: &Certificate) -> String {
    cert.fingerprint_sha256()
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}
pub fn parse_cert(pem: &str) -> Result<(String, String)> {
    let cert = Certificate::from_pem(pem.as_bytes())?;
    let now = samael::Timestamp::now();
    ensure!(
        cert.not_before() <= now && now <= cert.not_after(),
        "Invalid certificate validity"
    );
    Ok((fingerprint(&cert), cert.not_after().to_string()))
}
pub fn parse_sp(xml: &str) -> Result<(String, Vec<String>, Vec<String>)> {
    ensure!(
        xml.len() <= 262144 && !xml.contains("<!DOCTYPE") && !xml.contains("<!ENTITY"),
        "Invalid SP metadata"
    );
    let sp = samael::SpMetadata::from_xml_with_max_bytes(xml, 262144)?;
    let mut endpoints: Vec<_> = sp
        .entity_descriptor()
        .sp_sso_descriptors
        .iter()
        .flat_map(|s| &s.assertion_consumer_services)
        .filter(|e| e.binding == POST && valid_acs(&e.location))
        .collect();
    endpoints.sort_by_key(|e| e.is_default != Some(true));
    Ok((
        sp.entity_id().to_owned(),
        endpoints.iter().map(|e| e.location.clone()).collect(),
        sp.signing_certs()?
            .iter()
            .map(Certificate::to_pem)
            .collect::<Result<Vec<_>, _>>()?,
    ))
}
pub fn valid_acs(value: &str) -> bool {
    url::Url::parse(value).is_ok_and(|u| {
        u.scheme() == "https"
            && u.host().is_some()
            && u.fragment().is_none()
            && u.username().is_empty()
            && u.password().is_none()
    })
}
pub async fn generate(
    conn: &mut PgConnection,
    realm: &str,
    secret: &str,
    standby: bool,
    actor: Option<Uuid>,
) -> Result<Uuid> {
    let common: String = format!("Herald SAML IdP ({realm})")
        .chars()
        .take(64)
        .collect();
    let subject = format!("CN={common}");
    let idp = tokio::task::spawn_blocking(move || -> Result<_> {
        Ok(IdentityProvider::with_self_signed(
            PrivateKey::generate(KeySpec::Rsa2048)?,
            &CertificateParams::new(&common, 3650),
        )?)
    })
    .await??;
    let cert = idp.certificate();
    let key = idp.credentials().private_key().to_pkcs8_pem()?;
    let sealed = seal_scoped_secret(secret, SecretScope::Idp(realm), key.as_str())?;
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO eic_saml_idp_certificates(id,realm_id,key_id,status,certificate_pem,
        fingerprint_sha256,private_key_ciphertext,subject_dn,not_before,not_after,created_by,
        activated_at)
        VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,CASE WHEN $4='active' THEN now() END)
        ON CONFLICT DO NOTHING",
    )
    .bind(id)
    .bind(realm)
    .bind(id.to_string())
    .bind(if standby { "standby" } else { "active" })
    .bind(cert.to_pem()?)
    .bind(fingerprint(cert))
    .bind(sealed)
    .bind(subject)
    .bind(DateTime::<Utc>::from_timestamp(
        cert.not_before().as_second(),
        0,
    ))
    .bind(DateTime::<Utc>::from_timestamp(
        cert.not_after().as_second(),
        0,
    ))
    .bind(actor)
    .execute(conn)
    .await?;
    Ok(id)
}
pub async fn ensure_active(pool: &PgPool, realm: &str, secret: &str) -> Result<()> {
    if sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM eic_saml_idp_certificates WHERE realm_id=$1 AND status='active')")
        .bind(realm)
        .fetch_one(pool)
        .await?
    {
        return Ok(());
    }
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT id FROM realm WHERE id=$1 FOR UPDATE")
        .bind(realm)
        .fetch_one(&mut *tx)
        .await?;
    if !sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM eic_saml_idp_certificates WHERE realm_id=$1 AND status='active')")
        .bind(realm)
        .fetch_one(&mut *tx)
        .await?
    {
        generate(&mut tx, realm, secret, false, None).await?;
    }
    tx.commit().await?;
    Ok(())
}
pub fn metadata(entity: &str, sso: &str, certs: &[String]) -> Result<String> {
    let escape = |v: &str| {
        v.replace('&', "&amp;")
            .replace('"', "&quot;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let mut xml = format!(
        r#"<md:EntityDescriptor xmlns:md="urn:oasis:names:tc:SAML:2.0:metadata" xmlns:ds="http://www.w3.org/2000/09/xmldsig#" entityID="{}"><md:IDPSSODescriptor WantAuthnRequestsSigned="true" protocolSupportEnumeration="urn:oasis:names:tc:SAML:2.0:protocol">"#,
        escape(entity)
    );
    for pem in certs {
        let cert = Certificate::from_pem(pem.as_bytes())?;
        xml.push_str(&format!(r#"<md:KeyDescriptor use="signing"><ds:KeyInfo><ds:X509Data><ds:X509Certificate>{}</ds:X509Certificate></ds:X509Data></ds:KeyInfo></md:KeyDescriptor>"#,
        STANDARD.encode(cert.as_der())));
    }
    xml.push_str(&format!(r#"<md:NameIDFormat>{PERSISTENT}</md:NameIDFormat><md:SingleSignOnService Binding="urn:oasis:names:tc:SAML:2.0:bindings:HTTP-Redirect" Location="{}"/></md:IDPSSODescriptor></md:EntityDescriptor>"#,
        escape(sso)));
    Ok(xml)
}
pub struct ResponseInput<'a> {
    pub realm: &'a str,
    pub issuer: &'a str,
    pub audience: &'a str,
    pub acs: &'a str,
    pub request: &'a str,
    pub name_id: Option<&'a str>,
    pub attrs: Vec<ResponseAttribute<'a>>,
}
pub async fn sign(
    conn: &mut PgConnection,
    secret: &str,
    input: ResponseInput<'_>,
) -> Result<String> {
    let (pem, sealed): (String, String) = sqlx::query_as(
        "SELECT certificate_pem,private_key_ciphertext
        FROM eic_saml_idp_certificates
        WHERE realm_id=$1 AND status='active' AND not_before<=now() AND not_after>now() FOR SHARE",
    )
    .bind(input.realm)
    .fetch_one(conn)
    .await?;
    let key = unseal_scoped_secret(secret, SecretScope::Idp(input.realm), &sealed)?;
    let idp = IdentityProvider::new(SigningCredentials::new(
        PrivateKey::from_pem(key.as_bytes())?,
        Certificate::from_pem(pem.as_bytes())?,
    )?);
    let mut params = AuthnResponseParams::new(
        input.issuer,
        input.audience,
        input.acs,
        input.name_id.unwrap_or("passive"),
    );
    params.name_id_format = PERSISTENT;
    params.in_response_to = Some(input.request);
    params.attributes = &input.attrs;
    params.validity = samael::SignedDuration::from_secs(300);
    let xml = if input.name_id.is_some() {
        params.signing = ResponseSigning::ResponseAndAssertion;
        idp.sign_authn_response(&params)?
    } else {
        let mut res = idp.build_response_template(&params)?;
        res.assertion = None;
        res.status.status_code.value = "urn:oasis:names:tc:SAML:2.0:status:Responder".into();
        res.status.status_code.nested = Some(Box::new(samael::schema::StatusCode {
            value: "urn:oasis:names:tc:SAML:2.0:status:NoPassive".into(),
            nested: None,
        }));
        samael::sign_xml(
            &res.to_xml_document()?,
            idp.credentials().private_key(),
            idp.signature_policy(),
        )?
    };
    Ok(STANDARD.encode(xml))
}
