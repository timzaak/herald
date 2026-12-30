import { queryKeys } from '@/data/query-options'
import { afterEach, beforeEach, onTestFinished, expect, it, vi } from 'vitest'
import { X509Certificate, webcrypto } from 'node:crypto'
import { rootCertificates } from 'node:tls'
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { http, HttpResponse } from 'msw'
import { server } from '@/test/mocks/server'
import { SettingsPage } from '@/routes/$realmId/manage/settings'
import { EnterpriseIdentityTab } from '../enterprise-identity-tab'
import { enterprisePermissions } from '@/lib/enterprise-identity'
import { parseCertificates, parseMetadata } from '@/lib/enterprise-saml'

const grants = ['settings:view', 'orgs.view', 'settings.manage', 'orgs:manage']
let permissions = grants
vi.mock('@/hooks/use-auth', () => ({ useAuth: () => ({ permissions }) }))
vi.mock('@/hooks/use-unsaved-changes-guard', () => ({
  useUnsavedChangesGuard: () => ({ status: 'idle' }),
}))
vi.mock('@tanstack/react-router', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@tanstack/react-router')>()),
  createFileRoute: () => () => ({ useParams: () => ({ realmId: 'test-realm' }) }),
}))
const api = 'http://localhost:3000/api'
const apps = api + '/admin/enterprise-identity/apps'
const path = apps + '/app/orgs/org/connections'
const list = { apps: [{ clientAppId: 'app', name: 'Reports', clientId: 'reports' }] }
const base = { configured: true, enabled: true, version: 4, paused: false }
let active = false
let paused = false
let detailReads = 0
beforeEach(() => {
  permissions = grants
  active = false
  paused = false
  detailReads = 0
  server.use(
    http.get(api + '/public-config/test-realm', () =>
      HttpResponse.json({ enterpriseIdentityEnabled: true })
    ),
    http.get(apps, () => HttpResponse.json(list)),
    http.get(apps + '/app/orgs', () =>
      HttpResponse.json({ orgs: [{ orgId: 'org', name: 'Atlas', externalId: 'west' }] })
    ),
    http.get(path, () =>
      HttpResponse.json({
        saml: base,
        scim: { ...base, paused },
        ldap: { ...base, enabled: false },
      })
    ),
    http.get(path + '/:protocol', ({ params }) => {
      detailReads++
      const protocol = params.protocol
      return HttpResponse.json({
        ...base,
        protocol,
        enabled: protocol !== 'ldap',
        paused: protocol === 'scim' && paused,
        scimBaseUrl: 'https://example.org/scim/v2/r/org',
        scimToken: { hasActiveToken: active, tokenPrefix: 'abc' },
        spMetadataXml: '<EntityDescriptor/>',
        idpCertificates: [{ fingerprintSha256: 'ABC123' }, { fingerprintSha256: 'DEF456' }],
        config:
          protocol === 'ldap'
            ? { url: 'ldaps://ldap.example', baseDn: 'dc=test', userFilter: '(uid={login})' }
            : {},
      })
    })
  )
})
afterEach(() => {
  vi.unstubAllGlobals()
  history.replaceState(null, '', '/')
})
function mount(manage = true, page = false) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  render(
    <QueryClientProvider client={client}>
      {page ? (
        <SettingsPage />
      ) : (
        <EnterpriseIdentityTab realmId="test-realm" manage={manage} leave={null} />
      )}
    </QueryClientProvider>
  )
  return client
}
async function select(manage = true) {
  const client = mount(manage)
  await screen.findByText(/Reports ·/)
  fireEvent.change(screen.getByLabelText(/Application/), { target: { value: 'app' } })
  await screen.findByText(/Atlas · west/)
  fireEvent.change(screen.getByLabelText(/Organization/), { target: { value: 'org' } })
  await screen.findByDisplayValue('<EntityDescriptor/>')
  return client
}
const click = async (name: RegExp | string) =>
  fireEvent.click(await screen.findByRole('button', { name }))
async function confirm(name: string, cancel = false) {
  await click(name)
  const dialog = await screen.findByRole('alertdialog')
  expect(dialog).toHaveTextContent('Atlas')
  fireEvent.click(within(dialog).getByRole('button', { name: cancel ? 'Cancel' : name }))
}
it('requires both read grants and both write grants even when delimiters differ', () => {
  expect(enterprisePermissions(true, grants)).toEqual({ view: true, manage: true })
  for (const key of grants)
    expect(
      enterprisePermissions(
        true,
        grants.filter((g) => g !== key)
      )
    ).toEqual({ view: key.includes('manage'), manage: false })
  expect(enterprisePermissions(false, grants)).toEqual({ view: false, manage: false })
})
it.each([false, true])(
  'protects direct settings links before any app query, enabled=%s',
  async (enabled) => {
    const read = vi.fn(() => HttpResponse.json(list))
    permissions = enabled ? ['settings.view'] : grants
    history.replaceState(null, '', '/test-realm/manage/settings?tab=enterprise-identity')
    server.use(
      http.get(api + '/configs', () => HttpResponse.json([])),
      http.get(apps, read),
      http.get(api + '/public-config/test-realm', () =>
        HttpResponse.json({ enterpriseIdentityEnabled: enabled })
      )
    )
    mount(false, true)
    if (enabled) await screen.findByText(/settings.view and orgs.view/)
    else await screen.findByTestId('general-tab')
    expect(screen.queryByTestId('enterprise-identity-tab')).toBeNull()
    expect(read).not.toHaveBeenCalled()
  }
)
it('distinguishes loading, an outage, and a successful empty response', async () => {
  let failed = true
  server.use(
    http.get(apps, () => (failed ? HttpResponse.error() : HttpResponse.json({ apps: [] })))
  )
  mount()
  expect(screen.getByRole('status')).toHaveTextContent('Loading')
  await screen.findByRole('alert')
  expect(screen.queryByText(/register the application/)).toBeNull()
  failed = false
  await click('Retry')
  expect(await screen.findByText(/register the application/)).toBeVisible()
})
it('shows only redacted settings to readers', async () => {
  await select(false)
  expect(screen.queryByRole('button', { name: 'Save' })).toBeNull()
  expect(screen.queryByText('Remove certificate')).toBeNull()
  await click(/Organization LDAP/)
  await screen.findByDisplayValue('ldaps://ldap.example')
  expect(screen.queryByLabelText('Service account password')).toBeNull()
  await click(/SCIM 2.0/)
  expect(await screen.findByText(/example.org\/scim/)).toBeVisible()
  expect(screen.queryByText('Issue token')).toBeNull()
})
it('preserves edits and the leave guard when reconnecting fails to refresh apps and orgs', async () => {
  const client = await select()
  fireEvent.change(screen.getByLabelText('IdP Entity ID'), { target: { value: 'unsaved' } })
  server.use(
    http.get(apps, () => HttpResponse.json({}, { status: 503 })),
    http.get(apps + '/app/orgs', () => HttpResponse.json({}, { status: 503 }))
  )
  for (const queryKey of [
    queryKeys.enterpriseApps('test-realm'),
    queryKeys.enterpriseOrgs('test-realm', 'app'),
  ]) {
    await client.refetchQueries({ queryKey })
    expect(client.getQueryState(queryKey)?.status).toBe('error')
  }
  await click(/SCIM 2.0/)
  await click('Keep editing')
  expect(screen.getByLabelText('IdP Entity ID')).toHaveValue('unsaved')
})
it('rejects IdP endpoints that cannot receive the backend redirect', () => {
  expect(() =>
    parseMetadata(
      '<EntityDescriptor entityID="issuer"><IDPSSODescriptor><SingleSignOnService Binding="urn:oasis:names:tc:SAML:2.0:bindings:HTTP-POST" Location="https://idp.example/post"/><KeyDescriptor><X509Certificate>sign</X509Certificate></KeyDescriptor></IDPSSODescriptor></EntityDescriptor>'
    )
  ).toThrow()
})
it('imports signing keys only, confirms certificate removal and guards unsaved protocol changes', async () => {
  await select()
  fireEvent.change(screen.getByLabelText('Import IdP metadata'), {
    target: {
      value:
        '<EntityDescriptor entityID="issuer"><IDPSSODescriptor><SingleSignOnService Binding="urn:oasis:names:tc:SAML:2.0:bindings:HTTP-Redirect" Location="https://idp.example/login"/><KeyDescriptor use="encryption"><X509Certificate>ignore</X509Certificate></KeyDescriptor><KeyDescriptor><X509Certificate>sign</X509Certificate></KeyDescriptor></IDPSSODescriptor></EntityDescriptor>',
    },
  })
  expect(screen.queryByLabelText('NameID Format')).toBeNull()
  expect(screen.getByLabelText('IdP Entity ID')).toHaveValue('issuer')
  expect(screen.getByLabelText('SSO URL')).toHaveValue('https://idp.example/login')
  expect(screen.getByLabelText(/Signing certificates/)).toHaveValue(
    '-----BEGIN CERTIFICATE-----\nsign\n-----END CERTIFICATE-----'
  )
  fireEvent.click(screen.getAllByText('Remove certificate')[0])
  expect(await screen.findByRole('alertdialog')).toHaveTextContent('ABC123')
  await click('Cancel')
  expect(screen.getByText(/ABC123/)).toBeVisible()
  await click(/SCIM 2.0/)
  await click('Keep editing')
  expect(screen.getByLabelText('IdP Entity ID')).toHaveValue('issuer')
  await click(/SCIM 2.0/)
  await click('Leave without saving')
  expect(await screen.findByText(/example.org\/scim/)).toBeVisible()
})
it('computes expiry and SHA-256 from real DER and rejects duplicate or malformed certificates', async () => {
  vi.stubGlobal('crypto', webcrypto)
  const valid = rootCertificates
    .map((pem) => new X509Certificate(pem))
    .filter((c) => Date.parse(c.validTo) > Date.now() && Date.parse(c.validFrom) < Date.now())
    .slice(0, 2)
  const parsed = await parseCertificates(valid.join('\n'))
  expect(parsed).toHaveLength(2)
  expect(parsed[0].fingerprintSha256).toBe(
    valid[0].fingerprint256.replaceAll(':', '').toLowerCase()
  )
  expect(parsed[0].notAfter).toBe(new Date(valid[0].validTo).toISOString())
  await expect(parseCertificates([valid[0], valid[0]].join('\n'))).rejects.toThrow()
  await expect(parseCertificates('not a certificate')).rejects.toThrow()
})
it('issues and rotates only after confirmation, keeping plaintext out of caches and storage', async () => {
  const client = await select()
  const secret = 'abc-only-once'
  const copy = vi.fn().mockResolvedValue(undefined)
  const original = Object.getOwnPropertyDescriptor(navigator, 'clipboard')
  onTestFinished(() => {
    if (original) Object.defineProperty(navigator, 'clipboard', original)
    else Reflect.deleteProperty(navigator, 'clipboard')
  })
  Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText: copy } })
  const issue = vi.fn(() => {
    active = true
    return HttpResponse.json({ token: secret })
  })
  const revoke = vi.fn(() => {
    active = false
    return HttpResponse.json({ revoked: true })
  })
  server.use(
    http.post(path + '/scim/token/rotate', issue),
    http.post(path + '/scim/token/revoke', revoke)
  )
  await click(/SCIM 2.0/)
  await confirm('Issue token', true)
  expect(issue).not.toHaveBeenCalled()
  for (const name of ['Issue token', 'Rotate token']) {
    await confirm(name)
    const dialog = await screen.findByRole('dialog')
    expect(within(dialog).getByLabelText('SCIM Bearer')).toHaveValue(secret)
    fireEvent.click(within(dialog).getByText('Copy'))
    expect(copy).toHaveBeenCalledWith(secret)
    await click('Close')
    expect(screen.queryByDisplayValue(secret)).toBeNull()
    expect(
      JSON.stringify([
        localStorage,
        sessionStorage,
        client.getQueriesData({}),
        client.getMutationCache().getAll(),
        location.href,
      ])
    ).not.toContain(secret)
  }
  await confirm('Revoke token', true)
  expect(revoke).not.toHaveBeenCalled()
  await confirm('Revoke token')
  expect(await screen.findByText('No active token')).toBeVisible()
})
it('blocks retries after a lost response until checking server state, then keeps the freeze warning on deletion refusal', async () => {
  server.use(
    http.post(path + '/scim/pause', () => {
      paused = true
      return HttpResponse.error()
    }),
    http.delete(path + '/scim', () =>
      HttpResponse.json(
        { code: 'conflict', message: 'org_admin_protection_violated: protected', status: 409 },
        { status: 409 }
      )
    )
  )
  await select()
  await click(/SCIM 2.0/)
  await click('Pause sync')
  const dialog = await screen.findByRole('alertdialog')
  expect(dialog).toHaveTextContent(/new departures/)
  fireEvent.click(within(dialog).getByRole('button', { name: 'Pause sync' }))
  await screen.findByText(/Result unknown/)
  expect(screen.getByText('Pause sync')).toBeDisabled()
  const before = detailReads
  await click('Check current state')
  await screen.findByText('Resume sync')
  expect(detailReads).toBeGreaterThan(before)
  await confirm('Delete')
  expect(await screen.findByText(/Transfer ownership/)).toBeVisible()
  expect(screen.getByText(/new departures/)).toBeVisible()
})
it('prevents conflicting LDAP activation and clears only the password after a rejected write', async () => {
  let submitted: unknown
  server.use(
    http.put(path + '/ldap', async ({ request }) => {
      submitted = await request.json()
      return HttpResponse.json({ status: 400 }, { status: 400 })
    })
  )
  await select()
  await click(/Organization LDAP/)
  expect(await screen.findByText('Enable')).toBeDisabled()
  const password = screen.getByLabelText('Service account password')
  fireEvent.change(password, { target: { value: 'temporary' } })
  fireEvent.change(screen.getByLabelText('Base DN'), { target: { value: 'dc=new' } })
  await confirm('Save', true)
  expect(password).toHaveValue('temporary')
  await confirm('Save')
  await waitFor(() =>
    expect(submitted).toMatchObject({
      expectedVersion: 4,
      bindPassword: 'temporary',
      config: { baseDn: 'dc=new', starttls: false },
    })
  )
  await screen.findByText(/Not saved/)
  expect(password).toHaveValue('')
  expect(screen.getByLabelText('Base DN')).toHaveValue('dc=new')
})

it('creates a disabled SAML connection with the selected signing key and an initial version precondition', async () => {
  vi.stubGlobal('crypto', webcrypto)
  const cert = rootCertificates
    .map((pem) => new X509Certificate(pem))
    .find((c) => Date.parse(c.validTo) > Date.now() && Date.parse(c.validFrom) < Date.now())!
  const encoded = cert.raw.toString('base64')
  const writes: unknown[] = []
  server.use(
    http.get(path + '/saml', () =>
      HttpResponse.json({
        protocol: 'saml',
        spMetadataXml: '<EntityDescriptor/>',
        configured: !!writes.length,
        version: writes.length,
        enabled: false,
        config: {},
      })
    ),
    http.put(path + '/saml', async ({ request }) => {
      writes.push(await request.json())
      return HttpResponse.json({})
    })
  )
  await select()
  fireEvent.change(screen.getByLabelText('Import IdP metadata'), {
    target: {
      value:
        '<EntityDescriptor entityID="issuer"><IDPSSODescriptor><SingleSignOnService Binding="urn:oasis:names:tc:SAML:2.0:bindings:HTTP-Redirect" Location="https://idp.example/login"/><KeyDescriptor><X509Certificate>' +
        encoded +
        '</X509Certificate></KeyDescriptor></IDPSSODescriptor></EntityDescriptor>',
    },
  })
  fireEvent.change(screen.getByLabelText('Stable ID attribute'), {
    target: { value: 'employeeNumber' },
  })
  await click('Save')
  await screen.findByText(/Saved. Enable the connection/)
  expect(writes).toEqual([
    expect.objectContaining({
      expectedVersion: 0,
      config: expect.objectContaining({
        stableIdAttribute: 'employeeNumber',
        idpEntityId: 'issuer',
        idpCertificates: [
          expect.objectContaining({
            fingerprintSha256: cert.fingerprint256.replaceAll(':', '').toLowerCase(),
          }),
        ],
      }),
    }),
  ])
  expect(writes[0]).not.toHaveProperty('enabled')
  expect(screen.getByText('Enable')).toBeEnabled()
})

it('refreshes the SCIM source with its version before allowing an overwrite', async () => {
  const client = await select()
  client.setQueryData(queryKeys.enterpriseDetail('test-realm', 'app', 'org', 'scim'), {
    ...base,
    version: 3,
    config: { stableIdSource: 'userName' },
  })
  await click(/SCIM 2.0/)
  const source = () => screen.getByLabelText('Stable identifier source')
  await waitFor(() => expect(source()).toBeEnabled())
  expect(source()).toHaveValue('externalId')
})

it('keeps a non-secret draft when a lost write is followed by a failed state check', async () => {
  await select()
  await click(/Organization LDAP/)
  const field = await screen.findByLabelText('Base DN')
  fireEvent.change(field, { target: { value: 'dc=draft' } })
  server.use(
    http.put(path + '/ldap', () => HttpResponse.error()),
    http.get(path + '/ldap', () => HttpResponse.error(), { once: true })
  )
  await confirm('Save')
  await click('Check current state')
  await screen.findByRole('button', { name: 'Check current state' })
  expect(screen.getByLabelText('Base DN')).toBeDisabled()
  await click('Check current state')
  await waitFor(() => expect(screen.getByLabelText('Base DN')).toBeEnabled())
  expect(screen.getByLabelText('Base DN')).toHaveValue('dc=draft')
})
