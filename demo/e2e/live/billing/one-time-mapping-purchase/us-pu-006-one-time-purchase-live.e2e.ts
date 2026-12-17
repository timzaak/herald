/**
 * Live One-Time Mapping Purchase Flow Test
 *
 * Related User Stories: US-PU-006, US-PU-006 S2, US-PA-001, US-PA-002
 * Coverage: partial live smoke; Stripe/Creem redirect initiation,
 *   payment state recovery after page refresh.
 * Not Covered: payment completion via webhook callback, points fulfillment, expired/failed
 *   payment, cancel flow, idempotency, or audit outcomes.
 * Live Dependency: real Stripe / Creem credentials and webhook endpoints
 * Manual Step: none for flow initiation; payment completion requires external webhook callback
 * Run Command:
 *   cd demo
 *   npx playwright test e2e/live/billing/one-time-mapping-purchase/us-pu-006-one-time-purchase-live.e2e.ts --project=demo-fast
 * Skip/Fail Policy:
 *   Fails loud when payment attempt creation returns an error from the backend.
 *   Tests only verify payment INITIATION and UI states, not fulfillment.
 *
 * Uses Demo Seed data (realm-001 with pre-configured one-time entitlement mappings).
 *
 * NOTE: Payment completion requires webhook simulation by external services or manual
 * internal API calls. Tests verify payment INITIATION and UI states only.
 *
 * Prerequisites:
 *   - Stripe / Creem credentials configured in realm_config for realm-001
 *     (seeded by demo_seed.py)
 *   - Demo seed data loaded (realm-001, user@realm-001.com, one-time entitlement mappings)
 *   - Backend and frontend running
 */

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

// This file drives checkout.stripe.com — honor DEMO_BROWSER_PROXY like the
// Creem live files do (no-op when the env var is unset).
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
    // Frontend contract (purchase-points.tsx createPaymentAttempt onSuccess):
    // with a checkout URL the page redirects the SAME TAB to the provider
    // host — no in-app payment/processing step renders for hosted checkout.
    // The load-bearing assertions are therefore (a) the browser actually
    // lands on Stripe's hosted checkout and (b) the URL carries a real
    // session id (cs_test_...), proving a REAL checkout session was issued
    // for the selected mapping.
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
      // /c/pay/ (classic) and /g/pay/ (guacamole) are both valid hosted
      // checkout URL shapes. The URL is POLLED, never waitForURL'd: the
      // same-tab redirect races the page lifecycle — when the navigation's
      // domcontentloaded fires between a url() check and waitForURL's
      // subscription, waitForURL waits for a second lifecycle event that
      // never comes (observed: page already at /g/pay/, waitForURL timing
      // out). The form actually rendering is gated by
      // waitForStripePaymentIframe below, which is the real "page is usable"
      // signal.
      await expect
        .poll(async () => /checkout\.stripe\.com\/[cg]\/pay\//.test(page.url()), {
          timeout: 30000,
        })
        .toBe(true)
      const sessionId = /(cs_(?:live|test)_[A-Za-z0-9]+)/.exec(page.url())?.[1] ?? ''
      expect(sessionId, 'hosted checkout URL must carry a real session id').toMatch(
        /^cs_(test|live)_/,
      )
      // The hosted payment form must actually render (Stripe moved the form
      // into the elements-inner-habanero iframe).
      await waitForStripePaymentIframe(page)
      demoLogger.testCode.log(`[Live] ✓ redirected to Stripe hosted checkout: ${sessionId}`)
    })
  })

  // US-PU-006 S2 (Creem UI entry) is NOT drivable under the current frontend:
  // the provider is derived from the selected price card (the provider-select
  // step was removed), and realm-001 carries no Creem-backed price card (only
  // stripe + wechat mappings are seeded), so no UI path selects Creem here.
  // A permanently-skipped test shell would be an untestable no-op, so no test
  // body is kept — the scenario's real Creem checkout + webhook chain lives in
  // the API-driven live tests: payment-attempt/us-pa-001-creem-checkout-live
  // .e2e.ts and us-pu-006-creem-one-time-invoice-live.e2e.ts.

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
      // The provider redirects back to this route with ?attemptId= after a
      // hosted checkout. Driving that entry directly exercises the bounce
      // effect: seed the processing state, then strip the params. The strip
      // navigate must defer until the router is idle — navigating during the
      // initial full-page-load commit used to abort the match (AbortError:
      // Navigation changed in MatchInnerImpl) and the error boundary remount
      // discarded the step state.
      await gotoAppPageWithInterruptRetry(
        page,
        `/${REALM_ID}/user/purchase-points?attemptId=${attemptIdBeforeRefresh}`,
      )
    })

    await test.step('Verify bounce consumed and confirming step visible', async () => {
      // Bounce re-entry renders the "confirming your payment" panel (empty
      // paymentContext) — not the generic processing step.
      await expect(page.locator(SELECTORS.purchasePoints.stepConfirming)).toBeVisible()
      await expect(page).not.toHaveURL(/attemptId=/)
    })

    await test.step('Reload page', async () => {
      await page.reload()
      await page.waitForLoadState('domcontentloaded')
    })

    await test.step('Verify confirming step is still visible after refresh', async () => {
      // Store-persisted recovery (canRecover) re-enters the same
      // confirming panel after the full reload.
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
