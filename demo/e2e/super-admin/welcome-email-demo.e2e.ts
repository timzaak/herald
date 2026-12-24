// US-WE-002 - welcome-email toggle + Reply-To persistence (remount + fresh server fetch, never toast assertions).
// Switch steps drive ABSOLUTE target states so the run is initial-state independent (fresh seed or old DB).

import { test, expect, cleanupTestData } from '../fixtures/demo-page.fixtures'
import { verifyTestEnvironment } from '../helpers/environment-setup'
import { loginAsAdmin, DEMO_ADMIN } from '../helpers/auth'
import { SettingsPage } from '../pages/settings-page'

// The welcome-email switch is an admin-realm platform config: the card only
// renders under the admin realm's "Platform" tab.
const ADMIN_REALM = 'admin'

// Operator Reply-To used by the persistence steps. Cleared again in afterEach.
const REPLY_TO = 'ops@example.test'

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
    // 1. Best-effort: restore the welcome-email config to its seeded default
    //    (switch ON and no Reply-To row, the switch set by the backend startup
    //    seed) so the demo env is left in its seeded state.
    //    resetWelcomeEmailConfig is internally try/catch'd and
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

  test('US-WE-002: setting the Reply-To address persists', async ({ page, demoLogger }) => {
    await test.step('Admin opens the Platform tab with both config cards', async () => {
      await loginAsAdmin(page, { realmId: ADMIN_REALM })
      settingsPage = new SettingsPage(page, demoLogger, ADMIN_REALM)
      await settingsPage.gotoDirect()
      await settingsPage.switchToPlatformSignupTab()

      await expect(settingsPage.welcomeEmailReplyToInput).toBeVisible({ timeout: 10000 })
    })

    await test.step('Type the operator Reply-To and save', async () => {
      await settingsPage.fillWelcomeEmailReplyTo(REPLY_TO)
      await settingsPage.saveWelcomeEmailConfig()
    })

    await test.step('Fresh mount: stored Reply-To reads back', async () => {
      await settingsPage.gotoDirect()
      await settingsPage.switchToPlatformSignupTab()

      // What later welcome mails read as their Reply-To header is the stored
      // row, not the typed input — so assert on a fresh server fetch.
      await expect(settingsPage.welcomeEmailReplyToInput).toHaveValue(REPLY_TO, {
        timeout: 15000,
      })
      demoLogger.testCode.log('welcome-email Reply-To persisted across remount')
    })
  })

  test('US-WE-002: clearing the Reply-To address persists as empty', async ({
    page,
    demoLogger,
  }) => {
    await test.step('Precondition: a Reply-To is stored', async () => {
      await loginAsAdmin(page, { realmId: ADMIN_REALM })
      settingsPage = new SettingsPage(page, demoLogger, ADMIN_REALM)
      await settingsPage.gotoDirect()
      await settingsPage.switchToPlatformSignupTab()

      // Establish the target precondition explicitly (no assumption about the
      // initial stored value), then confirm it on a fresh mount.
      await settingsPage.fillWelcomeEmailReplyTo(REPLY_TO)
      await settingsPage.saveWelcomeEmailConfig()
      await settingsPage.gotoDirect()
      await settingsPage.switchToPlatformSignupTab()
      await expect(settingsPage.welcomeEmailReplyToInput).toHaveValue(REPLY_TO, {
        timeout: 15000,
      })
    })

    await test.step('Clear the Reply-To and save', async () => {
      await settingsPage.fillWelcomeEmailReplyTo('')
      await settingsPage.saveWelcomeEmailConfig()
    })

    await test.step('Fresh mount: stored Reply-To reads back empty', async () => {
      await settingsPage.gotoDirect()
      await settingsPage.switchToPlatformSignupTab()

      // An emptied address means "send without Reply-To" (not "keep the old
      // one"): the clear must survive the remount.
      await expect(settingsPage.welcomeEmailReplyToInput).toHaveValue('', {
        timeout: 15000,
      })
      demoLogger.testCode.log('welcome-email Reply-To cleared across remount')
    })
  })
})
