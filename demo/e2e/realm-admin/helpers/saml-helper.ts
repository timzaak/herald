import { execFileSync } from 'node:child_process'
import { randomUUID } from 'node:crypto'
import { mkdtempSync, writeFileSync, readFileSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { inflateRawSync } from 'node:zlib'
import { createServer, type Server } from 'node:https'
import { once } from 'node:events'
import { expect } from '@playwright/test'

const issuer = 'https://idp.example.test'

// Only the IdP is a fixture. Herald issues the request and validates the signed POST at its real ACS.
export async function createIdp(orgId: string) {
  const dir = mkdtempSync(join(tmpdir(), 'herald-idp-'))
  let server: Server
  const close = () => {
    server?.close()
    server?.closeAllConnections()
    rmSync(dir, { recursive: true, force: true })
  }
  try {
    const keys = [0, 1].map((index) => {
      const key = join(dir, index + '.key')
      const cert = join(dir, index + '.crt')
      execFileSync(
        'openssl',
        [
          'req',
          '-x509',
          '-newkey',
          'rsa:2048',
          '-nodes',
          '-days',
          '60',
          '-subj',
          '/CN=idp.example.test',
          '-keyout',
          key,
          '-out',
          cert,
        ],
        { stdio: 'pipe' },
      )
      const der = readFileSync(cert, 'utf8').replace(/-----.*-----|\s/g, '')
      return { key, cert, der }
    })
    server = createServer({ key: readFileSync(keys[0].key), cert: readFileSync(keys[0].cert) })
    server.listen(0, '127.0.0.1')
    await once(server, 'listening')
    const address = server.address()
    if (!address || typeof address === 'string') throw new Error('Missing IdP port')
    const sso = 'https://127.0.0.1:' + address.port + '/sso'
    const metadata = `<EntityDescriptor xmlns="urn:oasis:names:tc:SAML:2.0:metadata" entityID="${issuer}">
      <IDPSSODescriptor protocolSupportEnumeration="urn:oasis:names:tc:SAML:2.0:protocol">
        ${keys.map(({ der }) => `<KeyDescriptor use="signing"><KeyInfo xmlns="http://www.w3.org/2000/09/xmldsig#"><X509Data><X509Certificate>${der}</X509Certificate></X509Data></KeyInfo></KeyDescriptor>`).join('')}
        <SingleSignOnService Binding="urn:oasis:names:tc:SAML:2.0:bindings:HTTP-Redirect" Location="${sso}"/>
      </IDPSSODescriptor></EntityDescriptor>`

    const audience = 'http://localhost:3000/api/auth/saml/admin/' + orgId
    const acs = audience + '/acs'
    let issued = 0
    let sample: 'expired' | 'wrongAudience' | undefined
    server.on('request', (req, res) => {
      if (!req.url?.startsWith('/sso?')) return res.writeHead(404).end()
      try {
        const params = new URL(req.url, sso).searchParams
        const request = inflateRawSync(Buffer.from(params.get('SAMLRequest')!, 'base64')).toString()
        const requestId = request.match(/\bID="([\w.-]+)"/)?.[1]
        const relay = params.get('RelayState')
        expect(requestId).toBeTruthy()
        expect(request).toContain(acs)
        expect(relay).toMatch(/^[a-f0-9]+$/)
        const offset = sample === 'expired' ? -3600000 : 0
        const target = sample === 'wrongAudience' ? audience + '/wrong' : audience
        sample = undefined
        const now = new Date(Date.now() + offset).toISOString()
        const expiry = new Date(Date.now() + offset + 120000).toISOString()
        const id = '_' + randomUUID()
        const xml = `<p:Response xmlns:p="urn:oasis:names:tc:SAML:2.0:protocol" xmlns:s="urn:oasis:names:tc:SAML:2.0:assertion" ID="_${randomUUID()}" Version="2.0" IssueInstant="${now}" Destination="${acs}" InResponseTo="${requestId}">
          <s:Issuer>${issuer}</s:Issuer>
          <p:Status><p:StatusCode Value="urn:oasis:names:tc:SAML:2.0:status:Success"/></p:Status>
          <s:Assertion ID="${id}" Version="2.0" IssueInstant="${now}">
            <s:Issuer>${issuer}</s:Issuer>
            <Signature xmlns="http://www.w3.org/2000/09/xmldsig#">
              <SignedInfo>
                <CanonicalizationMethod Algorithm="http://www.w3.org/2001/10/xml-exc-c14n#"/>
                <SignatureMethod Algorithm="http://www.w3.org/2001/04/xmldsig-more#rsa-sha256"/>
                <Reference URI="#${id}">
                  <Transforms>
                    <Transform Algorithm="http://www.w3.org/2000/09/xmldsig#enveloped-signature"/>
                    <Transform Algorithm="http://www.w3.org/2001/10/xml-exc-c14n#"/>
                  </Transforms>
                  <DigestMethod Algorithm="http://www.w3.org/2001/04/xmlenc#sha256"/><DigestValue/>
                </Reference>
              </SignedInfo><SignatureValue/><KeyInfo><KeyName>demo-idp</KeyName></KeyInfo>
            </Signature>
            <s:Subject><s:NameID>employee-1</s:NameID>
              <s:SubjectConfirmation Method="urn:oasis:names:tc:SAML:2.0:cm:bearer">
                <s:SubjectConfirmationData InResponseTo="${requestId}" NotOnOrAfter="${expiry}" Recipient="${acs}"/>
              </s:SubjectConfirmation>
            </s:Subject>
            <s:Conditions NotBefore="${now}" NotOnOrAfter="${expiry}"><s:AudienceRestriction><s:Audience>${target}</s:Audience></s:AudienceRestriction></s:Conditions>
            <s:AuthnStatement AuthnInstant="${now}"><s:AuthnContext><s:AuthnContextClassRef>urn:oasis:names:tc:SAML:2.0:ac:classes:PasswordProtectedTransport</s:AuthnContextClassRef></s:AuthnContext></s:AuthnStatement>
          </s:Assertion></p:Response>`
        const { key } = keys[issued++ % keys.length]
        const template = join(dir, 'response.xml')
        writeFileSync(template, xml)
        const signed = execFileSync('xmlsec1', [
          '--sign',
          '--privkey-pem:demo-idp',
          key,
          '--id-attr:ID',
          'Assertion',
          template,
        ])
        res.writeHead(200, { 'content-type': 'text/html' }).end(`<form method="POST" action="${acs}">
          <input type="hidden" name="RelayState" value="${relay}">
          <input type="hidden" name="SAMLResponse" value="${signed.toString('base64')}">
          <button>Authenticate employee</button></form>`)
      } catch (error) {
        res.writeHead(500, { 'content-type': 'text/plain' }).end(String(error))
      }
    })
    return {
      metadata,
      close,
      nextInvalid: (kind: 'expired' | 'wrongAudience') => {
        sample = kind
      },
    }
  } catch (error) {
    close()
    throw error
  }
}
