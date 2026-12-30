import { withMailbox } from './helpers/enterprise-mail-helper'
import { DEMO_LDAP } from '../helpers/login-methods/ldap-setup'
import { expect } from '@playwright/test'
import { makeExtApiRequest } from '../helpers/ext-api-helper'
import { EnterpriseSettingsPage } from '../pages/enterprise-settings-page'
import { EnterpriseLoginPage } from '../pages/enterprise-login-page'
import {
  callback,
  createEmployee,
  type Organization,
  withEmployeeTotp,
  scim,
  test,
} from './helpers/enterprise-helper'

function organizationApi(org: Organization) {
  return async function app(orgId: string, path: string, body?: object) {
    const result = await makeExtApiRequest({
      apiKey: org.apiKey,
      path: '/realms/admin/orgs/' + orgId + '/' + path,
      method: body ? 'POST' : 'GET',
      body,
    })
    expect(result.status).toBe(200)
    return result.body
  }
}

// US-ESI-001, US-ESI-004, US-ESI-007
test('Manage organization connections and SCIM credentials', async ({ page, org }) => {
  const settings = new EnterpriseSettingsPage(page)
  await settings.emptyOrganization()
  await settings.open(org)
  await settings.interruptSave()
  const first = await settings.enableDirectory()
  await expect(page.getByText('http://localhost:3000/scim/v2/admin/' + org.id, { exact: true })).toBeVisible()
  await scim(org.id, first, 'Users')
  const second = await settings.issue(true)
  await scim(org.id, first, 'Users', 'GET', undefined, 401)
  await settings.open(org)
  await settings.directory()
  await expect(page.getByLabel('SCIM Bearer')).toHaveCount(0)
  expect(await page.evaluate((value) => document.body.innerText.includes(value), second)).toBe(false)
  await settings.change('Revoke token', /interrupts directory sync/, true)
  await scim(org.id, second, 'Users')
  await settings.change('Pause sync', /roster is frozen/)
  await expect(page.getByRole('alert')).toContainText('new departures')
  await scim(org.id, second, 'Users', 'GET', undefined, 403)
  await settings.change('Resume sync', /available/)
  await expect(page.getByRole('button', { name: 'Pause sync' })).toBeEnabled()
  await scim(org.id, second, 'Users')
  await settings.change('Revoke token', /interrupts directory sync/)
  await expect(page.getByText('No active token', { exact: true })).toBeVisible()
  await scim(org.id, second, 'Users', 'GET', undefined, 401)
  await settings.change('Delete', /Manual memberships and offboarding denials remain/)
  await expect(page.getByRole('button', { name: /^SCIM 2.0 Not configured/ })).toBeVisible()
})

// US-ESI-005, US-ESI-006
test('Provision and suspend organization members', async ({ page, org }) => {
  await page.setViewportSize({ width: 375, height: 812 })
  const settings = new EnterpriseSettingsPage(page)
  await settings.open(org)
  const token = await settings.enableDirectory()
  const directory = scim.bind(null, org.id, token)
  const employee = { externalId: 'staff-1', userName: 'robin' }
  const { id } = await directory('Users', 'POST', employee, 201)
  expect((await directory('Users', 'POST', employee)).id).toBe(id)
  expect((await directory('Users')).totalResults).toBe(1)
  const rejected = await scim(org.other, token, 'Users', 'POST', employee, 401)
  expect(rejected).not.toHaveProperty('id')
  expect(rejected).not.toHaveProperty('Resources')
  await page.getByRole('combobox', { name: 'Organization' }).selectOption(org.other)
  await expect(page.getByRole('heading', { name: /South · South/ })).toBeVisible()
  const otherToken = await settings.enableDirectory('South')
  expect((await scim(org.other, otherToken, 'Users')).totalResults).toBe(0)
  const group = (displayName: string) =>
    directory('Groups', 'POST', { displayName, members: [{ value: id }] }, 201)
  const first = await group('Sales')
  const last = await group('Support')
  await directory(
    'Groups',
    'POST',
    { displayName: 'Nested', members: [{ type: 'Group', value: first.id }] },
    400,
  )
  expect((await directory('Groups')).totalResults).toBe(2)
  const app = organizationApi(org)
  const members = (await app(org.id, 'members')) as { items: { userId: string; isOwner: boolean }[] }
  const userId = members.items.find((item) => !item.isOwner)?.userId
  expect(userId).toBeTruthy()
  const check = (orgId: string) =>
    app(orgId, 'permission-check', { userId, rules: [{ resource: 'article', action: 'view' }] })
  await directory('Groups/' + first.id, 'DELETE', undefined, 204)
  expect(await check(org.id)).toMatchObject({ member: true, role: { name: 'org-member' } })
  await directory('Groups/' + last.id, 'DELETE', undefined, 204)
  expect(await check(org.id)).toMatchObject({ member: false })
  for (const orgId of [org.id, org.other]) await app(orgId, 'members', { userId, role: 'org-member' })
  const manual = await group('Field')
  await app(org.id, 'members', { userId, role: 'org-admin' })
  await directory('Groups/' + manual.id, 'DELETE', undefined, 204)
  expect(await check(org.id)).toHaveProperty('role.name', 'org-admin')
  await app(org.id, 'members', { userId, role: 'org-member' })
  const active = (value: boolean) =>
    directory('Users/' + id, 'PATCH', { Operations: [{ op: 'replace', path: 'active', value }] })
  expect(await check(org.id)).toHaveProperty('role.name', 'org-member')
  await active(false)
  expect(await check(org.id)).toMatchObject({ allowed: false })
  expect(await check(org.id)).not.toHaveProperty('role')
  expect(await check(org.other)).toHaveProperty('role.name', 'org-member')
  await active(true)
  expect(await check(org.id)).toHaveProperty('role.name', 'org-member')
  const owner = members.items.find((item) => item.isOwner)!
  await app(org.id, 'members', { userId, role: 'org-owner' })
  const protectedUser = await directory('Users/' + id, 'DELETE', undefined, 409)
  expect(protectedUser.detail).toContain('org_admin_protection_violated')
  expect((await directory('Users/' + id)).active).toBe(true)
  await app(org.id, 'members', { userId: owner.userId, role: 'org-owner' })
  await directory('Users/' + id, 'DELETE', undefined, 204)
  await directory('Users/' + id, 'GET', undefined, 404)
})

// US-ESI-001, US-ESI-002, US-ESI-003
test.describe(() => {
  test.use({ employeeOptions: { ignoreHTTPSErrors: true } })
  test('Sign in through SAML and verify identity', async ({ page, org, idp, employee }) => {
    const settings = new EnterpriseSettingsPage(page)
    await settings.open(org)
    await settings.enableSaml(idp.metadata, org.id)
    const login = new EnterpriseLoginPage(employee)
    await withEmployeeTotp(org, async ({ email, password, code, backup }) => {
      const finish = await login.start(org, callback)
      const posted = employee.waitForRequest((req) => req.url().endsWith('/acs') && req.method() === 'POST')
      await login.authenticate()
      const assertion = await posted
      await login.link(email, password)
      await login.secondFactor(code)
      const first = await finish()
      const replay = await employee.request.post(assertion.url(), {
        form: Object.fromEntries(new URLSearchParams(assertion.postData()!)),
        maxRedirects: 0,
      })
      expect(replay.headers().location).toContain('enterprise_error=saml_response_replayed')
      await employee.setViewportSize({ width: 375, height: 812 })
      const again = await login.startOnCustomDomain(org, callback)
      await login.authenticate()
      await login.backupCode(backup)
      expect((await again()).userId).toBe(first.userId)
    })
  })
})

// US-ESI-008, US-ESI-009
test.describe(() => {
  test.use({ employeeOptions: { viewport: { width: 375, height: 812 } } })
  test('Switch to organization LDAP and sign in', async ({ page, org, idp, employee }) => {
    const realm = async () => {
      const result = await page.request.get('/api/auth/admin/ldap/status')
      expect(result.ok()).toBe(true)
      return result.json()
    }
    const before = await realm()
    await org.seedLdap()
    const settings = new EnterpriseSettingsPage(page)
    await settings.open(org)
    await settings.enableSaml(idp.metadata, org.id)
    await settings.switchToLdap()
    expect(await realm()).toEqual(before)
    const token = await settings.enableDirectory()
    const alice = DEMO_LDAP.users.alice
    const provision = () =>
      scim(
        org.id,
        token,
        'Users',
        'POST',
        {
          externalId: 'uid=alice,ou=people,' + DEMO_LDAP.baseDn,
          userName: alice.username,
        },
        201,
      )
    const aliceEntry = await provision()
    await settings.change('Pause sync', /roster is frozen/)
    await expect(page.getByRole('alert')).toContainText('new departures')
    const login = new EnterpriseLoginPage(employee)
    const finish = await login.start(org, callback)
    const attempts: string[] = []
    employee.on('request', (req) => {
      if (req.method() === 'POST' && req.url().includes('/api/auth/'))
        attempts.push(new URL(req.url()).pathname)
    })
    await login.directoryLogin(alice.username, 'invalid')
    await expect(employee.getByRole('alert')).toContainText('Sign-in incomplete')
    await expect(employee.getByLabel('Corporate password', { exact: true })).toHaveValue('')
    expect(attempts).toEqual(['/api/auth/org-ldap/admin/' + org.id + '/login'])
    await login.directoryLogin(alice.username, alice.password)
    const { userId, subject } = await finish()
    const app = organizationApi(org)
    for (const id of [org.id, org.other]) await app(id, 'members', { userId, role: 'org-member' })
    const check = (id: string) =>
      app(id, 'permission-check', { userId, rules: [{ resource: 'article', action: 'view' }] })
    await settings.change('Resume sync', /available/)
    await expect(page.getByRole('button', { name: 'Pause sync' })).toBeEnabled()
    const active = (value: boolean) =>
      scim(org.id, token, 'Users/' + aliceEntry.id, 'PATCH', {
        Operations: [{ op: 'replace', path: 'active', value }],
      })
    expect(await check(org.id)).toHaveProperty('role.name', 'org-member')
    await active(false)
    expect(await subject()).toBe(userId)
    expect(await check(org.id)).not.toHaveProperty('role')
    expect(await check(org.other)).toHaveProperty('role.name', 'org-member')
    await active(true)
    expect(await subject()).toBe(userId)
    expect(await check(org.id)).toHaveProperty('role.name', 'org-member')
    await scim(org.id, token, 'Users/' + aliceEntry.id, 'DELETE', undefined, 204)
    await scim(org.id, token, 'Users/' + aliceEntry.id, 'GET', undefined, 404)
    await settings.change('Pause sync', /roster is frozen/)
    await expect(page.getByRole('alert')).toContainText('new departures')
    const restored = await login.start(org, callback)
    await login.directoryLogin(alice.username, alice.password)
    await expect(employee.getByRole('alert')).toContainText('Organization access denied')
    await settings.change('Resume sync', /available/)
    await expect(page.getByRole('button', { name: 'Pause sync' })).toBeEnabled()
    await provision()
    await login.directoryLogin(alice.username, alice.password)
    expect((await restored()).userId).toBe(userId)
    await settings.disconnectLdap()
    await login.start(org, callback)
    attempts.length = 0
    await login.directoryLogin(alice.username, alice.password)
    await expect(employee.getByRole('alert')).toContainText('Organization LDAP is unavailable')
    await expect(employee.getByLabel('Corporate password', { exact: true })).toHaveValue('')
    expect(attempts).toEqual(['/api/auth/org-ldap/admin/' + org.id + '/login'])
  })
})

// US-ESI-003
test.describe(() => {
  test.use({ employeeOptions: { ignoreHTTPSErrors: true, viewport: { width: 375, height: 812 } } })
  test('Verify a new email after a delivery failure', async ({ page, org, idp, employee }) => {
    const settings = new EnterpriseSettingsPage(page)
    await settings.open(org)
    await settings.enableSaml(idp.metadata, org.id)
    const login = new EnterpriseLoginPage(employee)
    const finish = await login.start(org, callback)
    await login.authenticate()
    const email = org.clientId + '@example.test'
    let original = ''
    await withMailbox(org.api, email, async (readCode) => {
      const field = employee.getByLabel('Email address', { exact: true })
      await expect(field).toBeVisible()
      await field.fill(email)
      await field.press('Enter')
      await expect(employee.getByRole('alert')).toContainText('No account was created')
      await expect(field).toHaveValue(email)
      await field.press('Enter')
      const input = employee.getByLabel('Email verification code')
      await expect(input).toBeVisible()
      expect(readCode()).toMatch(/^\d{6}$/)
      await input.fill(readCode())
      await input.press('Enter')
      original = (await finish()).userId
    })
    const again = await login.start(org, callback)
    await login.authenticate()
    expect((await again()).userId).toBe(original)
  })
})

// US-ESI-002, US-ESI-003, US-ESI-005
test.describe(() => {
  test.use({ employeeOptions: { ignoreHTTPSErrors: true } })
  test('Reject invalid SAML and verify the existing SCIM account before granting membership', async ({
    page,
    org,
    idp,
    employee,
  }) => {
    const settings = new EnterpriseSettingsPage(page)
    await settings.open(org)
    await settings.enableSaml(idp.metadata, org.id)
    const login = new EnterpriseLoginPage(employee)
    for (const sample of ['wrongAudience', 'expired'] as const) {
      idp.nextInvalid(sample)
      await login.start(org, callback)
      await login.authenticate()
      await expect(employee.getByRole('alert')).toContainText('Could not verify your enterprise sign-in')
      await expect(employee.getByRole('button', { name: 'Restart sign-in' })).toBeEnabled()
    }
    const account = await createEmployee(org)
    const token = await settings.enableDirectory()
    const directory = scim.bind(null, org.id, token)
    const entry = await directory(
      'Users',
      'POST',
      { externalId: 'employee-1', userName: 'existing', emails: [{ value: account.email, primary: true }] },
      201,
    )
    await directory('Groups', 'POST', { displayName: 'Support', members: [{ value: entry.id }] }, 201)
    const app = organizationApi(org)
    const check = () =>
      app(org.id, 'permission-check', {
        userId: account.id,
        rules: [{ resource: 'article', action: 'view' }],
      })
    expect(await check()).toMatchObject({ member: false })
    const finish = await login.start(org, callback)
    await login.authenticate()
    await login.proveAccount(account.password)
    expect((await finish()).userId).toBe(account.id)
    expect(await check()).toHaveProperty('role.name', 'org-member')
    expect((await directory('Users')).totalResults).toBe(1)
  })
})
