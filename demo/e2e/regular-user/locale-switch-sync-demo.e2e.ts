// US-I18N-004 — the two frontend sync triggers: a signed-in switch (S1) and a
// login-page choice riding the login-success sync (S2). Email rendering is
// backend-scenario coverage (no readable mailbox; convergence closes divergence).

import { test, expect } from '../fixtures/demo-page.fixtures'
import { verifyTestEnvironment } from '../helpers/environment-setup'
import {
  clearSessionData,
  createAdminApiContext,
  loginWithCredentials,
} from '../helpers/auth'
import { switchToLocale } from '../helpers/i18n-helpers'
import { SELECTORS } from '../selectors'
import type { APIRequestContext, Page, Response } from '@playwright/test'

const BASE_URL = process.env.BASE_URL || 'http://localhost:3000'
const REALM_ID = 'realm-001'
const USER_PASSWORD = 'Password123!'

/**
 * Matches the sync PUT by REQUEST body, not just URL: page boots also fire it
 * (login-success and session-restore both sync the current UI language), so a
 * URL-only matcher can grab a boot PUT instead of the switch under test.
 */
function syncPutMatcher(expectedLocale: string): (resp: Response) => boolean {
  return (resp: Response): boolean => {
    if (resp.request().method() !== 'PUT') return false
    if (!resp.url().includes('/api/user/profile/locale')) return false
    const raw = resp.request().postData()
    if (!raw) return false
    try {
      return (JSON.parse(raw) as { locale?: string }).locale === expectedLocale
    } catch {
      return false
    }
  }
}

/**
 * 200 + response locale = server-side truth (the handler re-fetches after the
 * write — not an echo of the request). Asserting `email` pins the sync to the
 * signed-in throwaway user; the model is last-device-wins.
 */
async function assertSyncedToLocale(
  response: Response,
  email: string,
  locale: string
): Promise<void> {
  expect(response.status(), `sync PUT for "${locale}" must succeed`).toBe(200)
  const profile = (await response.json()) as { email?: string; locale?: string }
  expect(profile.locale, `account.locale must be stored as "${locale}"`).toBe(locale)
  expect(profile.email, 'the synced account must be the signed-in throwaway user').toBe(email)
}

async function submitPasswordLogin(page: Page, email: string, password: string): Promise<void> {
  await page.waitForSelector('[data-testid="email-input"]', { timeout: 10000 })
  await page.waitForSelector('[data-testid="password-input"]', { timeout: 10000 })
  await page.fill('[data-testid="email-input"]', email)
  await page.fill('[data-testid="password-input"]', password)

  // Anchor on the exact password-login POST: a loose `includes('/login')`
  // would also catch `.../login/email-otp/send` from other flows.
  const loginResponsePromise = page.waitForResponse(
    (resp) =>
      resp.request().method() === 'POST' &&
      new RegExp(`/api/auth/${REALM_ID}/login/?$`).test(resp.url()),
    { timeout: 15000 }
  )
  await page.click('[data-testid="login-submit-button"]')

  const loginResponse = await loginResponsePromise
  if (!loginResponse.ok()) {
    const body = await loginResponse.text().catch(() => '')
    throw new Error(`[Locale Switch Demo] Login failed: ${loginResponse.status()} ${body}`)
  }

  // Mirror loginWithCredentials: agree to any login-time re-consent view so
  // the landing wait below cannot stall on it (the seeded realm has none;
  // this is insurance against state left behind by the legal-consent demos).
  const reconsentView = page.locator(SELECTORS.legalConsent.loginReconsentView)
  if (await reconsentView.isVisible({ timeout: 3000 }).catch(() => false)) {
    await Promise.all([
      page.waitForURL(
        (url) => !url.pathname.endsWith(`/${REALM_ID}/auth/login`),
        { timeout: 15000 }
      ),
      page.locator(SELECTORS.legalConsent.loginAgreeAndContinueButton).click(),
    ])
  }

  // Landing sanity: an authenticated area must render (the user console is
  // where the switcher under test lives).
  await page.waitForURL(/\/(user|manage)(\/|$)/, { timeout: 15000 })
}

/** Throwaway account provisioning — deleted by id in afterEach (change-email-demo pattern). */
async function createThrowawayUser(api: APIRequestContext, email: string): Promise<string> {
  const response = await api.post(`${BASE_URL}/api/users`, {
    data: {
      email,
      password: USER_PASSWORD,
      nickname: email.split('@')[0],
      status: 'normal', // Active
      roleIds: [],
    },
  })
  if (!response.ok()) {
    const body = await response.text().catch(() => '')
    throw new Error(
      `[Locale Switch Demo] Failed to create throwaway user "${email}": ` +
        `${response.status()} ${body}`
    )
  }
  const user: { id: string } = await response.json()
  return user.id
}

test.describe('[Regular User] Locale Switch Sync Demo Tests (US-I18N-004)', () => {
  let testStartTime: number
  // Deleted by id in afterEach rather than via the UI-based cleanupTestData:
  // each test runs in a fresh context whose console shows the first-login
  // onboarding dialog, which reliably blocks the cleanup's sidebar navigation.
  const createdUserIds: string[] = []
  let adminApi: APIRequestContext | null = null

  test.beforeEach(async ({ page, testStartTime: startTime }) => {
    testStartTime = startTime
    createdUserIds.length = 0
    adminApi = null

    await verifyTestEnvironment(page, {
      requiredRealms: [REALM_ID],
      requiredUsers: ['admin@realm-001.com'],
    })
  })

  test.afterEach(async () => {
    if (!adminApi) {
      return
    }

    for (const userId of createdUserIds) {
      try {
        const response = await adminApi.delete(`${BASE_URL}/api/users/${userId}`)
        // 404 = already gone (a prior teardown got interrupted mid-loop).
        if (!response.ok() && response.status() !== 404) {
          const body = await response.text().catch(() => '')
          console.warn(
            `[Locale Switch Demo] Failed to delete throwaway user ${userId}: ` +
              `${response.status()} ${body}`
          )
        }
      } catch (error) {
        console.warn(`[Locale Switch Demo] Failed to delete throwaway user ${userId}:`, error)
      }
    }

    await adminApi.dispose()
  })

  test('US-I18N-004 Scenario 1: switching the UI language while signed in syncs account.locale', async ({
    page,
    demoLogger,
  }) => {
    const email = `i18n4-switch-${testStartTime}@example.com`

    await test.step('Provision the throwaway user and sign in (a fresh context boots in en)', async () => {
      adminApi = await createAdminApiContext(page, demoLogger, REALM_ID)
      createdUserIds.push(await createThrowawayUser(adminApi, email))

      await loginWithCredentials(page, {
        realmId: REALM_ID,
        email,
        password: USER_PASSWORD,
      })
    })

    await test.step('Switch to zh-CN — the sync PUT stores it', async () => {
      const zhCnPut = page.waitForResponse(syncPutMatcher('zh-CN'), { timeout: 15000 })
      await switchToLocale(page, 'zh-CN')
      await assertSyncedToLocale(await zhCnPut, email, 'zh-CN')
    })

    await test.step('Switch back to en — the sync is an update path, not the signup write-once seed', async () => {
      const enPut = page.waitForResponse(syncPutMatcher('en'), { timeout: 15000 })
      await switchToLocale(page, 'en')
      await assertSyncedToLocale(await enPut, email, 'en')
    })
  })

  test('US-I18N-004 Scenario 2: a login-page language choice syncs on login success', async ({
    page,
    demoLogger,
  }) => {
    const email = `i18n4-login-${testStartTime}@example.com`

    await test.step('Provision the throwaway user and open the login page in en', async () => {
      adminApi = await createAdminApiContext(page, demoLogger, REALM_ID)
      createdUserIds.push(await createThrowawayUser(adminApi, email))

      // The admin-api login leaves a live admin session on this page — clear
      // it or the root loader bounces /auth/login straight back to /manage.
      await clearSessionData(page)
      await page.goto(`/${REALM_ID}/auth/login`, { waitUntil: 'domcontentloaded' })
      await expect(page.getByTestId('login-card')).toBeVisible()
      await expect(page.getByTestId('language-switcher')).toBeVisible()
    })

    await test.step('Switch the login page to zh-CN — anonymous, so no sync PUT may fire', async () => {
      // Arm BEFORE the switch so the wrongly-fired PUT (if any) would land in
      // this window. No session exists, so the expected result is no request
      // at all — not even a doomed 401 attempt.
      const strayPut = page
        .waitForResponse(
          (resp) =>
            resp.request().method() === 'PUT' &&
            resp.url().includes('/api/user/profile/locale'),
          { timeout: 1500 }
        )
        .catch(() => null)

      await switchToLocale(page, 'zh-CN')

      expect(
        await strayPut,
        'an anonymous language switch must not touch account.locale'
      ).toBeNull()
    })

    await test.step('Log in — the zh-CN choice converges into account.locale on login success', async () => {
      // The login-success session event is the earliest moment the account
      // exists as "signed in": the language picked on the login page (which
      // the anonymous switch above could not write) must ride in with it.
      const zhCnPut = page.waitForResponse(syncPutMatcher('zh-CN'), { timeout: 20000 })
      await submitPasswordLogin(page, email, USER_PASSWORD)
      await assertSyncedToLocale(await zhCnPut, email, 'zh-CN')
    })
  })
})