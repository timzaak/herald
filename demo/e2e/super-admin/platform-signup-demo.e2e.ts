// US-SR-001/002 + US-SR-004 S1 - self-service realm signup; assertions land on persistent results, not toasts.
// US-SR-001 S4 (2-per-24h same-IP quota) is NOT demonstrable: rate_limit_hit is not enforced in dev by default.

import { test, expect, cleanupTestData } from '../fixtures/demo-page.fixtures'
import { verifyTestEnvironment } from '../helpers/environment-setup'
import { loginAsAdmin, logout, DEMO_ADMIN } from '../helpers/auth'
import { SettingsPage } from '../pages/settings-page'
import { SELECTORS } from '../selectors'

// Self-service signup is hosted exclusively by the admin realm (DEC-001). All
// navigation targets the admin-realm public entry.
const ADMIN_REALM = 'admin'
const BASE_URL = process.env.BASE_URL || 'http://localhost:3000'
const SIGNUP_URL = `${BASE_URL}/${ADMIN_REALM}/auth/signup`

async function navigateToSettings(settingsPage: SettingsPage): Promise<void> {
  const page = settingsPage.page
  await page.goto(`${BASE_URL}/${ADMIN_REALM}/manage/settings`, {
    waitUntil: 'domcontentloaded',
  })
  await settingsPage.waitForReady()
}

// Shared config so the two scenarios form one logical main-story path: the
// toggle is enabled for the success scenario and restored to its seeded
// default (true) in afterEach.
test.describe('[Super Admin] Platform Self-Service Realm Signup Demo', () => {
  let testStartTime: number
  let settingsPage: SettingsPage | undefined

  test.beforeEach(async ({ page, testStartTime: startTime }) => {
    testStartTime = startTime

    await verifyTestEnvironment(page, {
      requiredRealms: [ADMIN_REALM],
      requiredUsers: [DEMO_ADMIN.email],
      skipRealmVerification: true,
    })
  })

  test.afterEach(async ({ page, demoLogger }) => {
    // 1. Best-effort: restore the platform-signup toggle to its seeded
    //    default (true) so the demo env is left in its seeded state and the
    //    storefront signup CTA stays visible. resetPlatformSignup-
    //    Config is internally try/catch'd and never hard-fails the run.
    if (settingsPage) {
      try {
        // The success scenario leaves the session on
        // the session-scoped /manage in the just-created realm). forceRelogin
        // is REQUIRED: loginAsAdmin short-circuits when already on a /manage
        // URL, and the success flow lands on session-scoped /manage — without
        // forceRelogin it would skip login and stay in the wrong realm.
        await loginAsAdmin(page, { realmId: ADMIN_REALM, forceRelogin: true })
        settingsPage = new SettingsPage(page, demoLogger, ADMIN_REALM)
        await navigateToSettings(settingsPage)
        await settingsPage.resetPlatformSignupConfig()
      } catch (error) {
        console.warn('[platform-signup-demo] resetPlatformSignupConfig failed:', error)
      }
    }

    // 2. Realm lifecycle note: the signup success scenario provisions a NEW
    //    realm. Realm deletion is deliberately unsupported by the system — the
    //    domain RealmService::delete_realm trait method exists but is NOT
    //    exposed via any HTTP route (backend test `test_delete_realm_not_
    //    supported` asserts this), and the frontend realms table exposes only
    //    an Edit action (no delete). So created realms PERSIST in the demo env.
    //    The success scenario uses a per-run timestamp slug (signup-demo-<stamp>)
    //    so successive runs never collide. If the demo realm list grows too
    //    large over time, reset it by re-seeding the demo database
    //    (`scripts/demo-start.py` rebuilds herald_demo).

    // 3. MANDATORY: clear demo test data within the admin realm.
    await cleanupTestData(page, ADMIN_REALM, {
      keepUsers: [DEMO_ADMIN.email],
      timestamp: testStartTime,
    })
  })

  // US-SR-001 + US-SR-002: visitor self-signs up and is immediately landed in
  // the new realm's management console as its realm-admin.
  test('US-SR-001/002: visitor self-signs up and lands in the new realm console', async ({
    page,
    demoLogger,
  }) => {
    // Enable the platform self-service toggle (the demo seed ships it
    // enabled, so this is an idempotent, self-contained setup step).
    await test.step('Enable the platform self-service signup toggle', async () => {
      await loginAsAdmin(page, { realmId: ADMIN_REALM })
      settingsPage = new SettingsPage(page, demoLogger, ADMIN_REALM)
      await navigateToSettings(settingsPage)
      await settingsPage.switchToPlatformSignupTab()
      await settingsPage.enablePlatformSignup()
      await settingsPage.savePlatformSignupConfig()

      // Persisted assertion: the switch reflects the enabled state, not a toast.
      await expect.poll(async () => settingsPage!.isPlatformSignupEnabled(), {
        timeout: 15000,
      }).toBe(true)
    })

    // Act: a fresh, unauthenticated visitor opens the public signup page and
    // submits the form. An explicit per-run realm slug makes the provisioned
    // realm deterministic and identifiable in the realms list. (The success
    // redirect URL is /{realmId}/manage with the realm id equal to the slug, so
    // the explicit slug is the only handle needed.)
    const stamp = testStartTime
    const realmSlug = `signup-demo-${stamp}`
    const realmName = `Signup Demo Realm ${stamp}`
    const email = `signup-demo-${stamp}@signup.test`
    const password = 'SignupDemo123!'

    await test.step('Visitor opens the public signup page', async () => {
      await logout(page)
      await page.goto(SIGNUP_URL, { waitUntil: 'domcontentloaded' })

      // The signup card (enabled state) must be visible, NOT the disabled
      // notice. This distinguishes US-SR-001 scenario 1 from US-SR-004.
      await expect(page.locator(SELECTORS.platformSignup.card)).toBeVisible({
        timeout: 15000,
      })
      await expect(page.locator(SELECTORS.platformSignup.disabledNotice)).toBeHidden()
    })

    await test.step('Visitor fills and submits the signup form', async () => {
      await page.locator(SELECTORS.platformSignup.realmNameInput).fill(realmName)
      // Explicit realm slug → deterministic realm id for cleanup.
      await page.locator(SELECTORS.platformSignup.realmSlugInput).fill(realmSlug)
      await page.locator(SELECTORS.platformSignup.emailInput).fill(email)
      await page.locator(SELECTORS.platformSignup.passwordInput).fill(password)

      await page.locator(SELECTORS.platformSignup.submitButton).click()
    })

    // Assert (US-SR-001 + US-SR-002): a NEW realm was provisioned and the
    // visitor is landed in that realm's management console as realm-admin. The
    // success token is issued for the NEW realm (DEC-012) and the frontend's
    // completeSignup → redirectPathForPermissions yields DEFAULT_ADMIN_REDIRECT
    // = '/manage', which the signup page navigates to through realmPath(): on
    // the main domain the URL is /{realmId}/manage (see realm-routing.ts).
    await test.step('Provisioned realm: landed in the management console', async () => {
      // The success URL carries the NEW realm id, which is the submitted slug.
      await page.waitForURL((url) => url.pathname === `/${realmSlug}/manage`, {
        timeout: 30000,
      })
      demoLogger.testCode.log(`Landed in the new realm console: ${page.url()}`)
    })

    await test.step('New realm-admin: sidebar management entries are visible', async () => {
      // US-SR-002 scenario 1: the new realm-admin sees management entries
      // (users, settings). Assert on persistent sidebar entries, not toast.
      await expect(page.locator(SELECTORS.sidebar.menuUsers)).toBeVisible({ timeout: 20000 })
      await expect(page.locator(SELECTORS.sidebar.menuSettings)).toBeVisible()
      demoLogger.testCode.log('realm-admin management entries visible in new realm')
    })
  })

  // US-SR-004 scenario 1: with the toggle disabled, the signup page shows the
  // fail-closed notice and submission is unavailable.
  test('US-SR-004: disabled toggle shows the signup-disabled notice', async ({
    page,
    demoLogger,
  }) => {
    await test.step('Disable the platform self-service signup toggle', async () => {
      await loginAsAdmin(page, { realmId: ADMIN_REALM })
      settingsPage = new SettingsPage(page, demoLogger, ADMIN_REALM)
      await navigateToSettings(settingsPage)
      await settingsPage.switchToPlatformSignupTab()
      await settingsPage.disablePlatformSignup()
      await settingsPage.savePlatformSignupConfig()

      await expect.poll(async () => settingsPage!.isPlatformSignupEnabled(), {
        timeout: 15000,
      }).toBe(false)
    })

    await test.step('Visitor opens the public signup page (toggle off)', async () => {
      await logout(page)
      await page.goto(SIGNUP_URL, { waitUntil: 'domcontentloaded' })

      // Fail-closed: the disabled notice is shown and the signup card / form
      // are NOT rendered (DEC-013). Submission is unavailable by construction.
      await expect(page.locator(SELECTORS.platformSignup.disabledNotice)).toBeVisible({
        timeout: 15000,
      })
      await expect(page.locator(SELECTORS.platformSignup.card)).toBeHidden()
      await expect(page.locator(SELECTORS.platformSignup.submitButton)).toBeHidden()
      demoLogger.testCode.log('Disabled notice visible; signup form not rendered')
    })
  })
})
