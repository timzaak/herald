// US-PU-006 live smoke: payment INITIATION and UI recovery states only (no fulfillment) against
// Demo Seed realm-001. Fails loud when payment attempt creation errors on the backend.

import { test, expect } from '../../../fixtures/demo-auth.fixtures'
import { verifyTestEnvironment, cleanupDemoTestData } from '../../../helpers/environment-setup'
import { loginWithCredentials } from '../../../helpers/auth'
import { SELECTORS } from '../../../selectors'
import {
  initiatePurchaseFlow,
  gotoAppPageWithInterruptRetry,
  selectFirstMappingAndProceed,
  extractPaymentAttemptId,
  TEST_DATA,
} from '../../../helpers/billing/unified-purchase-helpers'
import { waitForStripePaymentIframe } from '../../../helpers/billing/stripe-checkout-helpers'
import { applyHostedCheckoutBrowserProxy } from '../../../helpers/billing/hosted-checkout-proxy'

const REALM_ID = TEST_DATA.REALMS.REALM_001
const USER_EMAIL = TEST_DATA.USERS.USER_REALM_001

applyHostedCheckoutBrowserProxy(test)

test.describe('[Live][Billing One-Time Mapping] US-PU-006: One-Time Mapping Purchase Flow', () => {
  test.beforeEach(async ({ page, demoLogger }) => {
    await verifyTestEnvironment(page, {
      requiredRealms: [REALM_ID],
      requiredUsers: [USER_EMAIL],
    })

    await loginWithCredentials(page, {
      realmId: REALM_ID,
      email: USER_EMAIL,
      password: TEST_DATA.CREDENTIALS.DEFAULT_PASSWORD,
    })

    await page.waitForURL(`**/${REALM_ID}/user**`)
    demoLogger.testCode.log(`[Live] ✓ logged in as ${USER_EMAIL} @ ${REALM_ID}`)
  })

  test.afterEach(async ({ page, testStartTime, demoLogger }) => {
    await cleanupDemoTestData(page, REALM_ID, {
      keepUsers: [USER_EMAIL],
      timestamp: testStartTime,
    })
    demoLogger.testCode.log('[Live] ✓ test data cleanup complete')
  })

  test('should initiate Stripe redirect payment when selecting mapping and Stripe provider (US-PU-006 S2)', async ({
    page,
    demoLogger,
  }) => {
    // Hosted checkout redirects the SAME TAB to the provider host (no in-app processing step);
    // load-bearing: the browser lands on Stripe's hosted checkout with a real cs_test_ session.
    await test.step('Clear previous purchase state', async () => {
      await page.evaluate(() => localStorage.removeItem('cas-purchase-flow'))
    })

    await test.step('Navigate to purchase page', async () => {
      await page.goto(`/${REALM_ID}/user/purchase-points`)
      await expect(page.locator(SELECTORS.purchasePoints.page)).toBeVisible()
    })

    await test.step('Select first mapping card and submit (provider auto-derived)', async () => {
      await selectFirstMappingAndProceed(page)
    })

    await test.step('Verify same-tab redirect to real Stripe hosted checkout', async () => {
      // /c/pay/ and /g/pay/ are both valid hosted checkout shapes. POLL the URL, never
      // waitForURL: the same-tab redirect races the page lifecycle and waitForURL can hang on
      // an already-arrived navigation. Real usability gate is waitForStripePaymentIframe.
      await expect
        .poll(async () => /checkout\.stripe\.com\/[cg]\/pay\//.test(page.url()), {
          timeout: 30000,
        })
        .toBe(true)
      const sessionId = /(cs_(?:live|test)_[A-Za-z0-9]+)/.exec(page.url())?.[1] ?? ''
      expect(sessionId, 'hosted checkout URL must carry a real session id').toMatch(
        /^cs_(test|live)_/,
      )
      await waitForStripePaymentIframe(page)
      demoLogger.testCode.log(`[Live] ✓ redirected to Stripe hosted checkout: ${sessionId}`)
    })
  })

  // US-PU-006 S2 (Creem UI entry) is NOT drivable: the provider derives from the selected
  // price card and realm-001 seeds no Cre-backed price card. The real Creem chain lives in
  // us-pa-001-creem-checkout-live.e2e.ts and us-pu-006-creem-one-time-invoice-live.e2e.ts.

  test('should recover payment state after page refresh (US-PU-006)', async ({
    page,
    demoLogger,
  }) => {
    let attemptIdBeforeRefresh = ''

    await test.step('Initiate Stripe purchase flow via helper (redirect aborted node-side)', async () => {
      attemptIdBeforeRefresh = await initiatePurchaseFlow(
        page,
        TEST_DATA.PAYMENT_PROVIDERS.STRIPE,
        REALM_ID,
      )
      expect(attemptIdBeforeRefresh).toBeTruthy()
    })

    await test.step('Enter via the provider bounce-back URL (?attemptId=...)', async () => {
      // Provider redirects back with ?attemptId= after hosted checkout; driving the entry
      // directly seeds the processing state, then strips the params. The strip navigate must
      // wait for router idle — a mid-load navigate used to abort the match and the error
      // boundary remount discarded the step state.
      await gotoAppPageWithInterruptRetry(
        page,
        `/${REALM_ID}/user/purchase-points?attemptId=${attemptIdBeforeRefresh}`,
      )
    })

    await test.step('Verify bounce consumed and confirming step visible', async () => {
      await expect(page.locator(SELECTORS.purchasePoints.stepConfirming)).toBeVisible()
      await expect(page).not.toHaveURL(/attemptId=/)
    })

    await test.step('Reload page', async () => {
      await page.reload()
      await page.waitForLoadState('domcontentloaded')
    })

    await test.step('Verify confirming step is still visible after refresh', async () => {
      await expect(page.locator(SELECTORS.purchasePoints.stepConfirming)).toBeVisible({
        timeout: TEST_DATA.TIMEOUTS.ELEMENT_VISIBLE,
      })
    })

    await test.step('Verify attempt ID is preserved after refresh', async () => {
      const attemptIdAfterRefresh = await extractPaymentAttemptId(page)
      expect(attemptIdAfterRefresh).toBe(attemptIdBeforeRefresh)
      demoLogger.testCode.log(`[Live] ✓ attempt id preserved across refresh: ${attemptIdAfterRefresh}`)
    })
  })
})
