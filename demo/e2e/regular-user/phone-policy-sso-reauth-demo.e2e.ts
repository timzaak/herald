// US-SP-007 / US-SP-008: client phone-policy gating and cross-app SSO re-auth.
// Seed-reset assumed (shared realm-001 demo env); OIDC JWT verification and the
// `phone`-scope userinfo matrix stay with the backend scenarios. Synthetic
// boundary (design D2-4): only the SMS delivery step (design D2-4).

import { type APIRequestContext, type Page } from '@playwright/test'
import { test, expect } from '../fixtures/demo-page.fixtures'
import { verifyTestEnvironment } from '../helpers/environment-setup'
import { REALM_ADMINS, createAdminApiContext, createBearerApiContext } from '../helpers/auth'
import {
  BASE_URL,
  blockExternalCallback,
  generatePKCEPair,
  oauthAuthorize,
  seedOAuthClientApp,
} from '../helpers/oauth-helpers'
import { enablePhoneLoginForRealm, disablePhoneLoginAndClearChannel } from '../helpers/login-methods/phone-login-setup'
import {
  bindUserPhoneByEmail,
  clearUserPhoneByEmail,
  getPhoneVersionByEmail,
  getUserPhoneByEmail,
  closePhoneDbPool,
} from '../helpers/login-methods/phone-db-helper'
import {
  injectSmsLoginCode,
  clearSmsLoginCode,
  closeSmsOtpRedis,
  DEMO_FIRST_PARTY_CLIENT_ID,
} from '../helpers/login-methods/sms-otp-redis-helper'
import { randomUUID } from 'node:crypto'
import type { UnifiedLogger } from 'playwright-unified-logger'
import { ClientAppsPage } from '../pages/client-apps-page'
import { PhoneSecurityPage } from '../pages/phone-security-page'
import { SsoReauthPage } from '../pages/sso-reauth-page'
import { SmsLoginPage } from '../pages/sms-login-page'
import { SELECTORS } from '../selectors'

const REALM_ID = 'realm-001'
const ADMIN = REALM_ADMINS[REALM_ID]
const USER_EMAIL = 'user@realm-001.com'
const USER_PASSWORD = 'password'
const USER_PHONE = '13800138000'
const ADMIN_PHONE = '13900139000'
const FIRST_PARTY_CLIENT_IDS = [DEMO_FIRST_PARTY_CLIENT_ID, 'admin-web-console']

let createdAppIds: string[] = []

async function listClientApps(api: APIRequestContext): Promise<Array<{ id: string; clientId: string }>> {
  const list = await api.get(`${BASE_URL}/api/client?pageSize=100`)
  return list.ok() ? ((await list.json()) as { items: Array<{ id: string; clientId: string }> }).items : []
}

// Best-effort restore of the migration-seeded first-party policies. Runs on an
// independent admin API context (password login is never blocked by
// `password_only`), never overrides the primary test failure.
async function resetFirstPartyClientPhonePolicies(api: APIRequestContext): Promise<void> {
  try {
    for (const item of await listClientApps(api)) {
      if (!FIRST_PARTY_CLIENT_IDS.includes(item.clientId)) continue
      await api.put(`${BASE_URL}/api/client/${item.id}`, {
        data: { phonePolicy: 'inherit', allowPhoneRead: false, defaultLocale: '' },
      })
    }
  } catch (error) {
    console.warn('[PhonePolicyDemo] Best-effort first-party policy reset failed:', error)
  }
}

// Plain first-party SMS-OTP login with only the delivery step synthetic: the
// send is fulfilled at the browser layer, the code is injected into the exact
// Redis key production writes, and verify issues the real session.
async function loginViaSmsOtp(
  page: Page,
  demoLogger: UnifiedLogger,
  email: string,
  userId: string,
  phone: string,
  code: string
): Promise<void> {
  const phoneVersion = await getPhoneVersionByEmail(email, REALM_ID)

  await page.route('**/api/auth/*/login/sms-otp/send', async route => {
    await route.fulfill({
      status: 200, contentType: 'application/json',
      body: JSON.stringify({
        message: 'ok', expiresInSeconds: 300,
        maskedPhone: `${phone.slice(0, 3)}****${phone.slice(-4)}`,
      }),
    })
  })
  const login = new SmsLoginPage(page, demoLogger)
  await login.open(REALM_ID)
  await login.selectSms()
  expect((await login.send(phone)).ok()).toBe(true)
  await injectSmsLoginCode(REALM_ID, DEMO_FIRST_PARTY_CLIENT_ID, userId, phoneVersion!, phone, code)
  await login.enterCode(code)
  await login.verify()
  await expect(page).toHaveURL(new RegExp(`/${REALM_ID}/user/profile(?:\\?|$)`))
}

function collectStatuses(page: Page, pathname: string, pagePathPrefix?: string): number[] {
  const statuses: number[] = []
  page.on('response', response => {
    if (new URL(response.url()).pathname !== pathname) return
    if (pagePathPrefix !== undefined && !page.url().includes(pagePathPrefix)) return
    statuses.push(response.status())
  })
  return statuses
}

// First-party built-in apps are seeded WITHOUT redirect URIs, so the edit
// form's min(1) redirectUris validation silently blocks a UI save (no PUT,
// no toast): policy flips go through the admin API; every policy EFFECT is
// still asserted through the UI.
async function setFirstPartyPhonePolicy(
  api: APIRequestContext,
  clientId: string,
  phonePolicy: 'inherit' | 'disabled' | 'bind_only' | 'password_only'
): Promise<void> {
  const target = (await listClientApps(api)).find(item => item.clientId === clientId)
  expect(target, `First-party app "${clientId}" must exist`).toBeTruthy()
  const updated = await api.put(`${BASE_URL}/api/client/${target!.id}`, { data: { phonePolicy } })
  expect(
    updated.ok(),
    `Setting phonePolicy=${phonePolicy} on "${clientId}" must persist`
  ).toBe(true)
}

test.describe('[Regular User] Client phone policy and cross-app SSO reauth', () => {
  test.beforeEach(async ({ page }) => {
    createdAppIds = []
    await verifyTestEnvironment(page, {
      requiredRealms: [REALM_ID],
      requiredUsers: [ADMIN.email, USER_EMAIL],
    })
  })

  test.afterEach(async ({ page, demoLogger }) => {
    try {
      const api = await createAdminApiContext(page, demoLogger, REALM_ID)
      try {
        await resetFirstPartyClientPhonePolicies(api)
        for (const appId of createdAppIds) {
          await api.delete(`${BASE_URL}/api/client/${appId}`)
        }
      } finally {
        await api.dispose()
      }
    } finally {
      await disablePhoneLoginAndClearChannel(page, demoLogger, REALM_ID)
      await Promise.all([
        clearUserPhoneByEmail(USER_EMAIL, REALM_ID),
        clearUserPhoneByEmail(ADMIN.email, REALM_ID),
        clearSmsLoginCode(REALM_ID, DEMO_FIRST_PARTY_CLIENT_ID, USER_PHONE),
        clearSmsLoginCode(REALM_ID, DEMO_FIRST_PARTY_CLIENT_ID, ADMIN_PHONE),
      ])
    }
  })

  test.afterAll(async () => {
    await closeSmsOtpRedis()
    await closePhoneDbPool()
  })

  test('US-SP-007: admin pins a client phone policy and the login page gates by clientId', async ({ page, demoLogger, loginPage }) => {
    const clientApps = new ClientAppsPage(page, demoLogger)
    const smsLogin = new SmsLoginPage(page, demoLogger)

    await test.step('Given: realm phone login enabled and an authenticated administrator', async () => {
      await enablePhoneLoginForRealm(page, demoLogger, REALM_ID)
      await loginPage.loginAsAdmin(ADMIN.email, ADMIN.password, REALM_ID)
      await clientApps.goto(REALM_ID)
    })

    let policyClientId = ''
    await test.step('Security tab exposes defaults, then persists the narrowed policy', async () => {
      await clientApps.gotoCreatePage()
      policyClientId = `sp-policy-app-${Date.now()}`
      await clientApps.fillBasicTab({ clientId: policyClientId, name: 'SP Policy App' })
      await clientApps.fillRedirectUrisTab(['https://example.com/oauth/callback'])
      await clientApps.switchTab('security')

      await expect(clientApps.phonePolicySection).toBeVisible()
      const defaults = await clientApps.getPhonePolicyFormValues()
      expect(defaults.phonePolicy).toBe('inherit')
      expect(defaults.allowPhoneRead).toBe(false)

      await clientApps.fillSecurityTab({ phonePolicy: 'disabled', allowPhoneRead: true, defaultLocale: 'en' })
      await clientApps.submitForm()
      const appId = await clientApps.getClientIdByName('SP Policy App')
      expect(appId, 'The created app id is needed for cleanup').not.toBe('')
      createdAppIds.push(appId)
    })

    await test.step('The policy round-trips on the edit page', async () => {
      await clientApps.gotoEditPageByClientId(policyClientId, REALM_ID)
      const values = await clientApps.getPhonePolicyFormValues()
      expect(values, 'Phone policy must persist exactly as configured').toEqual({
        phonePolicy: 'disabled',
        allowPhoneRead: true,
        defaultLocale: 'en',
      })
    })

    await test.step('The login page hides the SMS entry only for the disabled clientId', async () => {
      await smsLogin.open(REALM_ID, { clientId: policyClientId })
      await expect(smsLogin.entry, 'A phone-disabled app must show no SMS login entry').toHaveCount(0)

      await smsLogin.open(REALM_ID)
      await expect(smsLogin.entry, 'The inherit first-party app keeps the SMS entry').toBeVisible()
    })
  })

  test('US-SP-007: bind_only keeps binding alive while disabled hides everything but deletes nothing', async ({ page, demoLogger, loginPage }) => {
    const smsLogin = new SmsLoginPage(page, demoLogger)
    const security = new PhoneSecurityPage(page, demoLogger)

    await test.step('Given: phone login enabled and a phone bound for the realm user', async () => {
      await enablePhoneLoginForRealm(page, demoLogger, REALM_ID)
      const userId = await bindUserPhoneByEmail(USER_EMAIL, USER_PHONE, REALM_ID)
      expect(userId).not.toBeNull()
    })

    // Admin bearer context for the policy flips below (password login is never
    // blocked by bind_only/password_only policies). One UI login: the captured
    // token is a plain string and survives the interleaved user logins.
    await loginPage.loginAsAdmin(ADMIN.email, ADMIN.password, REALM_ID)
    const adminToken = loginPage.getAccessToken()
    const adminApi = async (): Promise<APIRequestContext> => createBearerApiContext(adminToken)

    await test.step('bind_only: no SMS login entry, yet first-party binding management survives', async () => {
      const api = await adminApi()
      try {
        await setFirstPartyPhonePolicy(api, 'user-account-center', 'bind_only')
      } finally {
        await api.dispose()
      }

      await smsLogin.open(REALM_ID)
      await expect(smsLogin.entry, 'bind_only must hide the SMS login entry').toHaveCount(0)

      await loginPage.loginAsUser(USER_EMAIL, USER_PASSWORD, REALM_ID)
      await security.open(REALM_ID)
      await expect(security.securityTab).toBeVisible()
      await expect(security.statusCard).toBeVisible()
      await expect(security.boundValue).toHaveText('138****8000')
      await expect(security.bindButton).toBeVisible()
    })

    await test.step('disabled: Security phone UI vanishes, /api/user/phone answers 403, DB binding survives', async () => {
      const api = await adminApi()
      try {
        await setFirstPartyPhonePolicy(api, 'user-account-center', 'disabled')
      } finally {
        await api.dispose()
      }

      // Scope to the security page's own query (a login-era landing 403 must
      // not satisfy this poll); the pre-login attach stays because a restored
      // /user/security landing fires the query during login itself.
      const phoneStatuses = collectStatuses(page, '/api/user/phone', '/user/security')
      await loginPage.loginAsUser(USER_EMAIL, USER_PASSWORD, REALM_ID)
      await security.gotoSecurity(REALM_ID)
      await expect(security.securityTab, 'disabled must expose zero phone UI').toHaveCount(0)
      await expect(security.statusCard).toHaveCount(0)
      // The route-level status query resolves 403 asynchronously after mount;
      // the count assertions above pass while it is still in flight, so poll
      // for the refusal instead of reading the collector once.
      await expect
        .poll(async () => [...phoneStatuses], { timeout: 10000 })
        .toContain(403)

      expect(
        await getUserPhoneByEmail(USER_EMAIL, REALM_ID),
        'Disabling one app must never delete the realm-shared binding'
      ).toBe('+8613800138000')
    })

    await test.step('Restoring inherit brings the masked bound phone back', async () => {
      const api = await adminApi()
      try {
        await setFirstPartyPhonePolicy(api, 'user-account-center', 'inherit')
      } finally {
        await api.dispose()
      }

      await loginPage.loginAsUser(USER_EMAIL, USER_PASSWORD, REALM_ID)
      await security.open(REALM_ID)
      await expect(security.boundValue).toHaveText('138****8000')
    })
  })

  test('US-SP-008: cross-app SSO reauth via OAuth consent panel and first-party switch-client dialog', async ({ page, demoLogger, loginPage }) => {
    const sso = new SsoReauthPage(page, demoLogger)
    let ssoTargetClientId = ''
    let ssoState = ''

    await test.step('Given: bound user, phone-disabled OAuth target app, SMS session established', async () => {
      await enablePhoneLoginForRealm(page, demoLogger, REALM_ID)
      const userId = await bindUserPhoneByEmail(USER_EMAIL, USER_PHONE, REALM_ID)
      expect(userId).not.toBeNull()

      await loginPage.loginAsAdmin(ADMIN.email, ADMIN.password, REALM_ID)
      const api = await createBearerApiContext(loginPage.getAccessToken())
      try {
        const seeded = await seedOAuthClientApp(api, REALM_ID, {
          appName: 'SP SSO Target',
          clientId: `sp-sso-target-${Date.now()}`,
        })
        ssoTargetClientId = seeded.clientId
        createdAppIds.push(seeded.appId)
        const restricted = await api.put(`${BASE_URL}/api/client/${seeded.appId}`, {
          data: { phonePolicy: 'disabled' },
        })
        expect(restricted.ok(), 'The OAuth target must be phone-disabled').toBe(true)
      } finally {
        await api.dispose()
      }

      await loginViaSmsOtp(page, demoLogger, USER_EMAIL, userId!, USER_PHONE, '246810')
    })

    await test.step('The SMS session hits the restricted target: consent page shows the reauth panel', async () => {
      const pkce = generatePKCEPair()
      ssoState = randomUUID()
      const authorize = await oauthAuthorize(BASE_URL, REALM_ID, {
        client_id: ssoTargetClientId,
        redirect_uri: 'https://example.com/oauth/callback',
        state: ssoState,
        code_challenge: pkce.code_challenge,
      })
      expect(authorize.status, 'Authorize must accept the session and redirect to consent').toBe(302)

      await blockExternalCallback(page)
      await page.goto(`${BASE_URL}${authorize.redirectLocation}`)
      // A new app renders the authorize card; a remembered grant with a policy
      // failure can auto-enter the reauth step — both must stop before reauth.
      const panelRendered = await sso.panel.waitFor({ state: 'visible', timeout: 3000 }).then(() => true).catch(() => false)
      if (!panelRendered) {
        await expect(page.locator(SELECTORS.oauthConsent.card)).toBeVisible()
        await page.locator(SELECTORS.oauthConsent.authorizeButton).click()
      }
      await sso.expectPanelVisible()
      // The consent URL itself carries the encoded redirect_uri, so assert the
      // pathname: no navigation to the callback may happen before reauth.
      expect(
        new URL(page.url()).pathname,
        'No callback redirect may happen before reauth'
      ).toBe(`/${REALM_ID}/auth/consent`)
    })

    await test.step('Password reauth releases the consent into the callback redirect', async () => {
      await sso.verifyWithPassword(USER_PASSWORD)
      await expect(page).toHaveURL(/example\.com\/oauth\/callback\?code=ac_/, { timeout: 15000 })
      const finalUrl = new URL(page.url())
      expect(finalUrl.searchParams.get('state'), 'The original state must round-trip').toBe(ssoState)
    })

    await test.step('Contrast: a password session crosses the same target with zero reauth', async () => {
      const reauthStatuses = collectStatuses(page, '/api/user/reauth/verify')
      await loginPage.loginAsUser(USER_EMAIL, USER_PASSWORD, REALM_ID)

      const pkce = generatePKCEPair()
      const authorize = await oauthAuthorize(BASE_URL, REALM_ID, {
        client_id: ssoTargetClientId,
        redirect_uri: 'https://example.com/oauth/callback',
        state: randomUUID(),
        code_challenge: pkce.code_challenge,
      })
      expect(authorize.status).toBe(302)
      await page.goto(`${BASE_URL}${authorize.redirectLocation}`)

      // The remembered grant may auto-approve; either way no factor is verified.
      try {
        await page.locator(SELECTORS.oauthConsent.authorizeButton).click({ timeout: 8000 })
      } catch {
        // Auto-approved straight to the callback — also acceptable.
      }
      await expect(page).toHaveURL(/example\.com\/oauth\/callback\?code=ac_/, { timeout: 15000 })
      expect(reauthStatuses, 'A password session must not need SSO reauth').toHaveLength(0)
    })

    await test.step('First-party switch-client into a password-only console demands the reauth dialog', async () => {
      await loginPage.loginAsAdmin(ADMIN.email, ADMIN.password, REALM_ID)
      const api = await createBearerApiContext(loginPage.getAccessToken())
      try {
        await setFirstPartyPhonePolicy(api, 'admin-web-console', 'password_only')
      } finally {
        await api.dispose()
      }

      const adminUserId = await bindUserPhoneByEmail(ADMIN.email, ADMIN_PHONE, REALM_ID)
      expect(adminUserId).not.toBeNull()

      // The admin's SMS session enters the console right after login (the
      // first-party post-login target for admins is /manage), so the gate and
      // the dialog fire during the login redirect itself.
      const switchStatuses = collectStatuses(page, '/api/auth/browser-token/switch-client')
      await loginViaSmsOtp(page, demoLogger, ADMIN.email, adminUserId!, ADMIN_PHONE, '135724')
      expect(switchStatuses, 'The switch into the password-only console must be gated').toContain(403)
      // The root route safely fell back to the source product home first.
      await sso.expectDialogVisible()
    })

    await test.step('Password reauth completes the switch into the admin console', async () => {
      const switchStatuses = collectStatuses(page, '/api/auth/browser-token/switch-client')
      await sso.verifyWithPassword(ADMIN.password)
      await expect(page.locator(SELECTORS.sidebar.container)).toBeVisible({ timeout: 15000 })
      expect(
        switchStatuses.at(-1),
        'The reauth-ticket switch retry must succeed'
      ).toBe(200)
    })
  })
})
