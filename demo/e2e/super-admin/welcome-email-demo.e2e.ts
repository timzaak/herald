/**
 * Welcome Email Switch Demo Tests
 *
 * Covers the P0 acceptance path for the welcome-email feature's admin-side
 * switch (US-WE-002 scenarios 1 and 2):
 *
 *   - US-WE-002 scenario 1: an Admin Realm admin turns the welcome-email
 *     toggle OFF and saves → the OFF state persists (it is the stored config
 *     later signups read; already-sent emails are neither re-sent nor
 *     recalled).
 *   - US-WE-002 scenario 2: the admin re-enables the toggle and saves → the
 *     ON state persists again.
 *
 * The welcome-email switch is the second single-switch card inside the
 * admin-only "Platform" tab (it shares the tab with the platform self-service
 * signup toggle; the two are independent and never linked).
 *
 * User story: US-WE-002.
 *
 * Single browser session with multiple steps. Acceptance assertions land on
 * the PERSISTED switch state, not on auto-dismissing sonner/toast: after each
 * save, the SPA is remounted via a direct settings-URL navigation and the
 * switch is re-read from a fresh server fetch — proving the stored config
 * (what the signup hook fail-closed reads) actually changed.
 *
 * The steps drive ABSOLUTE target states (disable, then enable) instead of
 * flipping, so the demo makes no assumption about the initial stored value:
 * it passes on a freshly seeded env (startup seed = ON) as well as on an old
 * demo database missing the config row (fail-closed reads as OFF).
 *
 * NOT-COVERED (explicitly declared):
 *   - US-WE-001 (the welcome email actually reaching the registrant's
 *     mailbox, including the Reply-To operator address). Acceptance happens
 *     on the email side; the signup page has zero UI change by design, so
 *     there is no observable in-browser interaction to demonstrate. Real
 *     delivery is verified manually by the operator after launch.
 *   - US-WE-002 scenario 3 (insufficient permission rejected). The 403
 *     rejection is backend behavior covered by the backend scenario tests;
 *     on the frontend the switch and save button render disabled (read-only)
 *     for viewers, which has no error path to demonstrate.
 *
 * @see frontend/src/routes/$realmId/manage/settings.tsx (Platform tab wiring)
 * @see frontend/src/components/realm-config/single-switch-config-form.tsx (demo-pinned testids)
 */

import { test, expect, cleanupTestData } from '../fixtures/demo-page.fixtures'
import { verifyTestEnvironment } from '../helpers/environment-setup'
import { loginAsAdmin, DEMO_ADMIN } from '../helpers/auth'
import { SettingsPage } from '../pages/settings-page'

// The welcome-email switch is an admin-realm platform config: the card only
// renders under the admin realm's "Platform" tab.
const ADMIN_REALM = 'admin'

test.describe('[Super Admin] Welcome Email Switch Demo', () => {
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
    // 1. Best-effort: restore the welcome-email switch to its seeded default
    //    (ON, set by the backend startup seed) so the demo env is left in its
    //    seeded state. resetWelcomeEmailConfig is internally try/catch'd and
    //    never hard-fails the run. forceRelogin guarantees a clean admin
    //    session regardless of where a failed attempt left the page.
    if (settingsPage) {
      try {
        await loginAsAdmin(page, { realmId: ADMIN_REALM, forceRelogin: true })
        settingsPage = new SettingsPage(page, demoLogger, ADMIN_REALM)
        // Direct URL remount: a fresh SPA mount side-steps any stale React
        // Query cache from the test steps (same rationale as gotoDirect).
        await settingsPage.gotoDirect()
        await settingsPage.resetWelcomeEmailConfig()
      } catch (error) {
        console.warn('[welcome-email-demo] resetWelcomeEmailConfig failed:', error)
      }
    }

    // 2. MANDATORY: clear demo test data within the admin realm.
    await cleanupTestData(page, ADMIN_REALM, {
      keepUsers: [DEMO_ADMIN.email],
      timestamp: testStartTime,
    })
  })

  test('US-WE-002: disabling the welcome-email switch persists OFF', async ({
    page,
    demoLogger,
  }) => {
    await test.step('Admin opens the Platform tab with both switch cards', async () => {
      await loginAsAdmin(page, { realmId: ADMIN_REALM })
      settingsPage = new SettingsPage(page, demoLogger, ADMIN_REALM)
      await settingsPage.gotoDirect()
      await settingsPage.switchToPlatformSignupTab()

      await expect(settingsPage.welcomeEmailEnabledSwitch).toBeVisible({ timeout: 10000 })
    })

    await test.step('Disable the switch and save', async () => {
      await settingsPage.disableWelcomeEmail()
      await settingsPage.saveWelcomeEmailConfig()

      await expect.poll(async () => settingsPage!.isWelcomeEmailEnabled(), {
        timeout: 15000,
      }).toBe(false)
    })

    await test.step('Fresh mount: stored config reads back OFF', async () => {
      await settingsPage.gotoDirect()
      await settingsPage.switchToPlatformSignupTab()

      await expect.poll(async () => settingsPage!.isWelcomeEmailEnabled(), {
        timeout: 15000,
      }).toBe(false)
      demoLogger.testCode.log('welcome-email switch persisted OFF across remount')
    })
  })

  test('US-WE-002: re-enabling the welcome-email switch persists ON', async ({
    page,
    demoLogger,
  }) => {
    await test.step('Admin opens the Platform tab with both switch cards', async () => {
      await loginAsAdmin(page, { realmId: ADMIN_REALM })
      settingsPage = new SettingsPage(page, demoLogger, ADMIN_REALM)
      await settingsPage.gotoDirect()
      await settingsPage.switchToPlatformSignupTab()

      await expect(settingsPage.welcomeEmailEnabledSwitch).toBeVisible({ timeout: 10000 })
    })

    await test.step('Re-enable the switch and save', async () => {
      await settingsPage.enableWelcomeEmail()
      await settingsPage.saveWelcomeEmailConfig()

      await expect.poll(async () => settingsPage!.isWelcomeEmailEnabled(), {
        timeout: 15000,
      }).toBe(true)
    })

    await test.step('Fresh mount: stored config reads back ON', async () => {
      await settingsPage.gotoDirect()
      await settingsPage.switchToPlatformSignupTab()

      await expect.poll(async () => settingsPage!.isWelcomeEmailEnabled(), {
        timeout: 15000,
      }).toBe(true)
      demoLogger.testCode.log('welcome-email switch persisted ON across remount')
    })
  })
})
