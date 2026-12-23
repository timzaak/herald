/**
 * Realm Admin Legal Consent Switch (Internal Deployment) Demo Tests
 *
 * User story: US-RA-022
 *
 * WHY: the switch is the compliance kill-switch — the UI must never drift from
 * the backend's stored value, and disabling must not invent consent records
 * for users who never expressed any.
 *
 * Compliance rules:
 * - All operations go through the UI (no direct API calls).
 * - Shared selectors are used for all DOM assertions.
 * - The switch is ALWAYS restored to enabled afterwards so the remaining legal
 *   e2e suite (which assumes consent is on) keeps passing.
 * - Test users are cleaned up after each test while preserving the realm admin.
 */

import { test, expect, cleanupTestData } from '../fixtures/demo-page.fixtures'
import { clearSessionData } from '../helpers/auth'
import { verifyTestEnvironment } from '../helpers/environment-setup'
import { loginAsAdminWithConsent } from '../helpers/legal-consent/consent-aware-login'
import { LoginPage } from '../pages/login-page'
import { SELECTORS } from '../selectors'

const realmId = 'realm-001'

test.describe('[Realm Admin] Legal Consent Switch (Internal Deployment) Demo Tests', () => {
  let testStartTime: number
  const createdEmails: string[] = []

  test.beforeEach(async ({ page, testStartTime: startTime }) => {
    testStartTime = startTime
    createdEmails.length = 0

    await verifyTestEnvironment(page, {
      requiredRealms: ['realm-001'],
      requiredUsers: ['admin@realm-001.com'],
    })
  })

  test.afterEach(async ({ page }) => {
    // Suite hygiene: restore the realm's consent switch to enabled no matter
    // where the test stopped, or every later legal e2e in this realm would
    // silently test the disabled branch. UI-driven, like the toggle itself.
    await test.step('Restore the consent switch to enabled', () => setConsentSwitch(page, true))

    await cleanupTestData(page, realmId, {
      keepUsers: ['admin@realm-001.com'],
      timestamp: testStartTime,
      testUserEmails: [...createdEmails],
    })
  })

  /**
   * Open Settings > Legal as the realm admin and toggle the consent switch.
   * Returns after the switch's data-state settles on the requested value
   * (locale-independent, unlike the state label text).
   */
  async function setConsentSwitch(
    page: import('@playwright/test').Page,
    enable: boolean
  ): Promise<void> {
    await loginAsAdminWithConsent(page, realmId)
    await page.goto(`/${realmId}/manage/settings`, { waitUntil: 'domcontentloaded' })
    const settingsLoaded = page.waitForResponse(
      (response) =>
        response.url().includes('/api/legal/admin/settings') &&
        response.request().method() === 'GET',
      { timeout: 10000 }
    )
    await page.locator(SELECTORS.legalConsent.legalTab).click()
    const sw = page.locator(SELECTORS.legalConsent.legalConsentSwitch)
    await expect(sw).toBeVisible({ timeout: 10000 })
    // Decide from the GET response body (the stored truth), not from
    // data-state: the switch renders fail-open (checked) while loading, which
    // would make an "enable" call misread a disabled realm as already enabled
    // and skip the PUT entirely.
    const settings = await (await settingsLoaded).json()
    if (settings?.enabled !== enable) {
      const responsePromise = page.waitForResponse(
        (response) =>
          response.url().includes('/api/legal/admin/settings') &&
          response.request().method() === 'PUT',
        { timeout: 10000 }
      )
      await sw.click()
      const response = await responsePromise
      expect(response.ok()).toBe(true)
    }
    const wantedState = enable ? 'checked' : 'unchecked'
    await expect(sw).toHaveAttribute('data-state', wantedState, { timeout: 10000 })
  }

  test('Scenario 1: Legal tab shows the consent switch defaulting to enabled, and toggling off shows the internal-mode notice', async ({
    page,
  }) => {
    await test.step('Switch card renders with the enabled default', async () => {
      await loginAsAdminWithConsent(page, realmId)
      await page.goto(`/${realmId}/manage/settings`, { waitUntil: 'domcontentloaded' })
      await page.locator(SELECTORS.legalConsent.legalTab).click()

      await expect(page.locator(SELECTORS.legalConsent.legalConsentSwitchCard)).toBeVisible({
        timeout: 10000,
      })
      // Fail-open default: a realm that never touched the switch reads enabled.
      const sw = page.locator(SELECTORS.legalConsent.legalConsentSwitch)
      await expect(sw).toHaveAttribute('data-state', 'checked', { timeout: 10000 })
    })

    await test.step('Toggle off persists and surfaces the internal-mode notice', async () => {
      const responsePromise = page.waitForResponse(
        (response) =>
          response.url().includes('/api/legal/admin/settings') &&
          response.request().method() === 'PUT',
        { timeout: 10000 }
      )
      await page.locator(SELECTORS.legalConsent.legalConsentSwitch).click()
      const response = await responsePromise
      expect(response.ok()).toBe(true)
      expect(await response.json()).toMatchObject({ enabled: false })

      const sw = page.locator(SELECTORS.legalConsent.legalConsentSwitch)
      await expect(sw).toHaveAttribute('data-state', 'unchecked', { timeout: 10000 })
      await expect(
        page.locator(SELECTORS.legalConsent.legalConsentSwitchOffNotice)
      ).toBeVisible({ timeout: 10000 })
    })
  })

  test('Scenario 2: full lifecycle — register/login without consent while disabled, re-consent at first login after re-enabling', async ({
    page,
  }) => {
    const loginPage = new LoginPage(page)
    const suffix = `${testStartTime}-0`
    const email = `lc-toggle-${suffix}@example.com`
    const nickname = `lc-toggle-${suffix}`
    const password = 'Password123!'
    createdEmails.push(email)

    await test.step('Admin disables the consent switch', async () => {
      await setConsentSwitch(page, false)
      await clearSessionData(page)
    })

    await test.step('Register without the consent checkbox', async () => {
      await page.goto(`/${realmId}/auth/register`, { waitUntil: 'domcontentloaded' })
      await expect(page.locator(SELECTORS.registration.card)).toBeVisible()

      await expect(page.locator(SELECTORS.legalConsent.registerConsentCheckbox)).toHaveCount(0)
      await expect(page.locator(SELECTORS.legalConsent.termsOfServiceLink)).toHaveCount(0)

      await page.locator(SELECTORS.registration.emailInput).fill(email)
      await page.locator(SELECTORS.registration.nicknameInput).fill(nickname)
      await page.locator(SELECTORS.registration.passwordInput).fill(password)
      await page.locator(SELECTORS.registration.confirmPasswordInput).fill(password)

      const responsePromise = page.waitForResponse(
        (response) =>
          response.url().includes(`/api/auth/${realmId}/register`) &&
          response.request().method() === 'POST',
        { timeout: 15000 }
      )
      await page.locator(SELECTORS.registration.registerButton).click()
      const response = await responsePromise
      expect(response.ok()).toBe(true)
    })

    await test.step('Login shows no consent statement and issues a full session', async () => {
      await loginPage.loginAsUser(email, password, realmId)

      await expect(
        page.locator(SELECTORS.legalConsent.loginConsentStatement)
      ).toHaveCount(0)
      await expect(page.locator(SELECTORS.legalConsent.loginReconsentView)).toHaveCount(0)
    })

    await test.step('Admin re-enables the consent switch', async () => {
      await clearSessionData(page)
      await setConsentSwitch(page, true)
      await clearSessionData(page)
    })

    await test.step('The gap-consent user is gated at their next login and completes consent', async () => {
      // Registered while the switch was off → no consent record; the
      // re-enabled gate must collect it now (no silent grandfathering).
      //
      // Hard reset before the actor switch: the admin console session can
      // rehydrate asynchronously after storage.clear() (see
      // LoginPage.forceFreshLoginPage) and would otherwise redirect the
      // login page back to /manage under the admin identity. Verify we are
      // really on the login card, retrying the reset once, then fill the
      // form directly instead of loginAsUser's redirect shortcuts.
      await clearSessionData(page)
      await page.goto(`/${realmId}/auth/login`, { waitUntil: 'load' })
      await page.waitForURL(/\/auth\/login/, { timeout: 10000 }).catch(() => {})
      if (!/\/auth\/login/.test(page.url())) {
        await clearSessionData(page)
        await page.goto(`/${realmId}/auth/login`, { waitUntil: 'load' })
        await page.waitForURL(/\/auth\/login/, { timeout: 10000 })
      }
      await expect(page.locator(SELECTORS.login.emailInput)).toBeVisible({ timeout: 10000 })

      await page.locator(SELECTORS.login.emailInput).fill(email)
      await page.locator(SELECTORS.login.passwordInput).fill(password)
      await page.locator(SELECTORS.login.submitButton).click()

      const reconsentView = page.locator(SELECTORS.legalConsent.loginReconsentView)
      await expect(reconsentView).toBeVisible({ timeout: 15000 })

      await page.locator(SELECTORS.legalConsent.loginAgreeAndContinueButton).click()
      await expect(reconsentView).toHaveCount(0, { timeout: 15000 })
    })
  })
})
