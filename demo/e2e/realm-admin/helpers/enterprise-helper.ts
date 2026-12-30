import { createIdp } from './saml-helper'
import { request, type APIRequestContext, type BrowserContextOptions, type Page } from '@playwright/test'
import { readFileSync } from 'node:fs'
import { DEMO_LDAP } from '../../helpers/login-methods/ldap-setup'
import { randomUUID } from 'node:crypto'
import { generateTOTPCodeFromSecret } from '../../helpers/login-methods/totp-code'
import { getPool } from '../../helpers/login-methods/totp-db-helper'
import { expect, test as base } from '../../fixtures/demo-auth.fixtures'
import { createBearerApiContext, DEMO_ADMIN } from '../../helpers/auth'
import { createTestApiKeyWithPermission } from '../../helpers/billing/grant-points-helpers'
import { makeExtApiRequest } from '../../helpers/ext-api-helper'
import { verifyTestEnvironment } from '../../helpers/environment-setup'
import { seedOAuthClientApp } from '../../helpers/oauth-helpers'
import { LoginPage } from '../../pages/login-page'

export const callback = 'http://localhost:3000/esi/callback'

// Remove only this test's disposable app and dependents.
async function deleteOrgTestData(clientId: string, testStartTime: number) {
  const db = await getPool().connect()
  try {
    await db.query('BEGIN')
    const { rows } = await db.query("SELECT id FROM client_app WHERE realm_id='admin' AND client_id=$1", [
      clientId,
    ])
    if (rows.length) {
      const app = [rows[0].id]
      await db.query(
        `DELETE FROM account WHERE id IN (
        SELECT linked_user_id FROM org_scim_users JOIN organizations ON organizations.id=org_id
        WHERE client_app_id=$1 AND is_placeholder_account)`,
        app,
      )
      await db.query('DELETE FROM organizations WHERE client_app_id=$1', app)
      await db.query('DELETE FROM client_api_keys WHERE client_app_id=$1', app)
      await db.query("DELETE FROM roles WHERE realm_id='admin' AND name=$1 AND NOT is_builtin", [
        'test-orgs-manage-' + testStartTime,
      ])
      await db.query("DELETE FROM roles WHERE realm_id='admin' AND client_id=$1", [clientId])
      await db.query("DELETE FROM account WHERE realm_id='admin' AND email=$1", [
        clientId + '@example.test',
      ])
      await db.query('DELETE FROM client_app WHERE id=$1', app)
    }
    await db.query('COMMIT')
  } catch (error) {
    await db.query('ROLLBACK')
    throw error
  } finally {
    db.release()
  }
}

export interface Organization {
  appId: string
  clientId: string
  id: string
  other: string
  seedLdap: () => Promise<void>
  apiKey: string
  api: APIRequestContext
}

export const test = base.extend<{
  org: Organization
  idp: Awaited<ReturnType<typeof createIdp>>
  employeeOptions: BrowserContextOptions
  employee: Page
}>({
  // The logger stores raw request and response bodies, including one-time credentials.
  networkOptions: {
    captureCookies: false,
    replayHeaders: ['content-type', 'x-request-id'],
    urlFilter: (url) =>
      url.includes('/api/') &&
      !url.includes('/api/auth/') &&
      !url.includes('/api/oauth/') &&
      !url.includes('/connections/scim/token/') &&
      !url.includes('/connections/ldap'),
  },
  idp: async ({ org }, use) => {
    const idp = await createIdp(org.id)
    try {
      await use(idp)
    } finally {
      idp.close()
    }
  },
  employeeOptions: [{}, { option: true }],
  employee: async ({ browser, employeeOptions }, use) => {
    const context = await browser.newContext(employeeOptions)
    const employee = await context.newPage()
    employee.setDefaultTimeout(12000)
    try {
      await use(employee)
    } finally {
      await context.close()
    }
  },
  org: async ({ page, demoLogger, testStartTime }, use) => {
    await verifyTestEnvironment(page, { requiredRealms: ['admin'], requiredUsers: [DEMO_ADMIN.email] })
    const login = new LoginPage(page, demoLogger)
    const ownerId = await login.loginAsAdmin(DEMO_ADMIN.email, DEMO_ADMIN.password, 'admin')
    const api = await createBearerApiContext(login.getAccessToken())
    const clientId = 'esi-' + randomUUID().replaceAll('-', '')
    try {
      const { appId } = await seedOAuthClientApp(api, 'admin', {
        clientId,
        appName: 'Enterprise demo',
        redirectUris: [callback],
      })
      const { apiKey } = await createTestApiKeyWithPermission(
        page,
        'orgs.manage',
        testStartTime,
        'admin',
        appId,
        api,
      )
      async function create(name: string) {
        const { status, body } = await makeExtApiRequest({
          apiKey,
          method: 'POST',
          path: '/realms/admin/orgs',
          body: { name, externalId: name, ownerId },
        })
        expect(status, JSON.stringify(body)).toBe(201)
        return (body as { id: string }).id
      }
      const id = await create('North')
      // The settings UI preserves an existing private CA but cannot upload it.
      async function seedLdap() {
        const response = await api.put(
          `http://localhost:3000/api/admin/enterprise-identity/apps/${appId}/orgs/${id}/connections/ldap`,
          {
            data: {
              expectedVersion: 0,
              config: {
                url: DEMO_LDAP.ldapsUrl,
                baseDn: DEMO_LDAP.baseDn,
                userFilter: DEMO_LDAP.userFilter,
                mailAttribute: 'mail',
                starttls: false,
                caCertPem: readFileSync('../backend/infra/tests/ldap-directory-assets/certs/ca.crt', 'utf8'),
              },
            },
          },
        )
        expect(response.status()).toBe(200)
      }
      await use({ api, appId, clientId, apiKey, id, seedLdap, other: await create('South') })
    } finally {
      await api.dispose()
      await deleteOrgTestData(clientId, testStartTime)
    }
  },
})

export async function createEmployee(org: Organization) {
  const email = org.clientId + '@example.test'
  const password = 'Demo!' + randomUUID()
  const created = await org.api.post('http://localhost:3000/api/users', {
    data: { email, password, roleIds: [] },
  })
  expect(created.ok(), 'create employee ' + created.status()).toBe(true)
  const { id } = await created.json()
  expect(id).toBeTruthy()
  return { email, password, id }
}

// Use a disposable employee, never change the shared administrator's credentials.
export async function withEmployeeTotp(
  org: Organization,
  run: (employee: { email: string; password: string; code: () => string; backup: string }) => Promise<void>,
) {
  const base = 'http://localhost:3000/api'
  const { email, password } = await createEmployee(org)
  const config = base + '/realms/admin/config/totp'
  const [settings, original] = await Promise.all([
    org.api.get(config),
    org.api.get(base + '/configs/totp/settings'),
  ])
  expect(settings.ok()).toBe(true)
  const { enabled, forceEnabled } = await settings.json()
  expect([200, 404]).toContain(original.status())
  const client = await request.newContext({ baseURL: base + '/' })
  try {
    if (!enabled)
      expect((await org.api.put(config, { data: { enabled: true, forceEnabled: false } })).ok()).toBe(true)
    async function post(path: string, data: object, bearer?: string) {
      const response = await client.post(path, {
        data,
        headers: bearer ? { Authorization: 'Bearer ' + bearer } : {},
      })
      expect(response.ok(), path + ' ' + response.status()).toBe(true)
      return response.json()
    }
    const login = { email, password, clientId: 'admin-web-console' }
    let session = await post('auth/admin/login', login)
    if (session.consentRequired)
      session = await post('auth/admin/login', {
        ...login,
        agreements: session.agreements.map((a: { agreement_type: string; version_id: string }) => ({
          agreementType: a.agreement_type,
          versionId: a.version_id,
        })),
      })
    const token = session.accessToken
    expect(!!token).toBe(true)
    const proof = await post(
      'user/reauth/verify',
      { targetOperation: 'bind_authenticator', factor: 'password', password },
      token,
    )
    const setup = await post('user/totp', { reauth_token: proof.reauthToken }, token)
    const code = () => generateTOTPCodeFromSecret(setup.secret)
    await post('user/totp/verify', { tempToken: setup.tempToken, code: code() }, token)
    await run({ email, password, code, backup: setup.backupCodes[0] })
  } finally {
    await client.dispose()
    if (!enabled) {
      const restored = original.ok()
        ? await org.api.put(config, { data: { enabled, forceEnabled } })
        : await org.api.delete(base + '/configs/totp/settings')
      expect(restored.ok()).toBe(true)
    }
  }
}

export async function scim(
  orgId: string,
  token: string,
  path: string,
  method = 'GET',
  body?: object,
  status = 200,
) {
  const response = await fetch('http://localhost:3000/scim/v2/admin/' + orgId + '/' + path, {
    method,
    headers: { Authorization: 'Bearer ' + token, 'Content-Type': 'application/scim+json' },
    body: JSON.stringify(body),
  })
  expect(response.status, method + ' ' + path).toBe(status)
  if (status !== 204) {
    expect(response.headers.get('content-type')).toContain('application/scim+json')
    return response.json()
  }
}
