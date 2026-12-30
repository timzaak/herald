import { AsnParser } from '@peculiar/asn1-schema'
import { Certificate } from '@peculiar/asn1-x509'

export function parseMetadata(xml: string) {
  const doc = new DOMParser().parseFromString(xml, 'application/xml')
  const idp = doc.getElementsByTagNameNS('*', 'IDPSSODescriptor')
  if (doc.doctype || doc.querySelector('parsererror') || idp.length !== 1) throw new Error()
  const idpEntityId = idp[0].parentElement?.getAttribute('entityID')
  const services = Array.from(idp[0].getElementsByTagNameNS('*', 'SingleSignOnService'))
  const ssoUrl = services
    .find((s) => s.getAttribute('Binding') === 'urn:oasis:names:tc:SAML:2.0:bindings:HTTP-Redirect')
    ?.getAttribute('Location')
  const certificates = Array.from(idp[0].getElementsByTagNameNS('*', 'KeyDescriptor'))
    .filter((key) => !key.hasAttribute('use') || key.getAttribute('use') === 'signing')
    .flatMap((key) =>
      Array.from(key.getElementsByTagNameNS('*', 'X509Certificate'), (node) =>
        node.textContent?.replace(/\s/g, '')
      )
    )
  if (!idpEntityId || !ssoUrl || !certificates.length) throw new Error()
  return {
    idpEntityId,
    ssoUrl,
    pem: [...new Set(certificates)]
      .map((c) => '-----BEGIN CERTIFICATE-----\n' + c + '\n-----END CERTIFICATE-----')
      .join('\n'),
  }
}

export async function parseCertificates(text: string) {
  const blocks = text.match(/-----BEGIN CERTIFICATE-----[\s\S]+?-----END CERTIFICATE-----/g)
  if (
    !blocks ||
    blocks.length > 2 ||
    blocks.join('').replace(/\s/g, '') !== text.replace(/\s/g, '')
  )
    throw new Error()
  const certificates = await Promise.all(
    blocks.map(async (block) => {
      const base64 = block.slice(27, -25).replace(/\s/g, '')
      const der = Uint8Array.from(atob(base64), (c) => c.charCodeAt(0))
      const validity = AsnParser.parse(der, Certificate).tbsCertificate.validity
      const notAfter = validity.notAfter.getTime()
      if (notAfter.getTime() <= Date.now() || validity.notBefore.getTime().getTime() > Date.now())
        throw new Error()
      const hash = await crypto.subtle.digest('SHA-256', der)
      const fingerprintSha256 = Array.from(new Uint8Array(hash), (n) =>
        n.toString(16).padStart(2, '0')
      ).join('')
      const pem = [
        '-----BEGIN CERTIFICATE-----',
        ...(base64.match(/.{1,64}/g) ?? []),
        '-----END CERTIFICATE-----',
      ].join('\n')
      return { pem, fingerprintSha256, notAfter: notAfter.toISOString() }
    })
  )
  if (new Set(certificates.map((c) => c.fingerprintSha256)).size !== certificates.length)
    throw new Error()
  return certificates
}
