/**
 * Live Creem One-Time Payment Invoice Verification Test
 *
 * Related User Stories: US-PU-006
 * Coverage: partial; one-time Creem checkout creates external invoice with correct fields.
 * Not Covered: points fulfillment, webhook compensation, refund, idempotency, failure/expiry, or audit outcomes.
 * Live Dependency: real Creem test credentials + one-time product
 * Manual Step: maybe, depending on Creem checkout challenge behavior
 * Run Command:
 *   cd demo
 *   npx playwright test e2e/live/billing/one-time-mapping-purchase/us-pu-006-creem-one-time-invoice-live.e2e.ts --project=demo-fast --headed
 * Skip/Fail Policy:
 *   Fails loud when required Creem one-time credentials are absent.
 *
 * Prerequisites:
 *   - CREEM_API_KEY, CREEM_WEBHOOK_SECRET, CREEM_ONETIME_PRODUCT_ID set in demo/.env.demo
 *   - Demo seed data loaded (admin realm, admin@cas.com user)
 *   - backend/config.demo.toml [frontend].url must point to a publicly
 *     reachable address (e.g. an ngrok tunnel) so Creem can deliver
 *     webhook callbacks during checkout
 *
 * Fixed test identifiers:
 *   - Entitlement Key: herald-live-creem-onetime-entitlement
 */

import { type APIRequestContext, type Locator, type Page } from '@playwright/test'
import { test, expect } from '../../../fixtures/demo-auth.fixtures'
import { secrets, requireCreemOneTimePayment } from '../../../secrets/env'
import { seedCreemConfig } from '../../../secrets/realm-seed'
import { createAdminBearerContext } from '../../../helpers/billing/bucket-helpers'
import { verifyTestEnvironment } from '../../../helpers/environment-setup'
import { fulfillPayment, waitForPaymentStatus } from '../../../helpers/billing/payment-simulation'
import { applyHostedCheckoutBrowserProxy } from '../../../helpers/billing/hosted-checkout-proxy'

const BASE_URL = process.env.BASE_URL || 'http://localhost:3000'
const REALM_ID = 'admin'
const ENTITLEMENT_KEY = 'herald-live-creem-onetime-entitlement'

// creem.io can be unreachable directly from some networks; see helper docs.
applyHostedCheckoutBrowserProxy(test)

/** Navigate to a URL with retry on timeout. */
async function navigateWithRetry(page: Page, url: string, maxRetries = 4): Promise<void> {
  for (let attempt = 0; attempt <= maxRetries; attempt++) {
    try {
      await page.goto(url, { waitUntil: 'domcontentloaded', timeout: 60000 })
      return
    } catch (e) {
      if (attempt === maxRetries) throw e
      console.log(`[retry] Navigation attempt ${attempt + 1} failed, retrying...`)
    }
  }
}

/**
 * Fill a short, non-auto-advancing field (expiry, CVC) and verify the digits
 * actually landed. For these fields the masked formatter renders the value as
 * visible text inside the element, so we verify via `inputValue()` digits-length
 * AND require the formatter to have produced at least `minLength` visible digits.
 *

 */
async function fillWithVerification(locator: Locator, value: string, minLength = 1): Promise<void> {
  const expectedDigits = value.replace(/\D/g, '')

  await locator.scrollIntoViewIfNeeded()
  await locator.click({ delay: 50 }).catch(() => {})
  await locator.fill(value)

  const digitsLanded = async (): Promise<number> => {
    const filled = await locator.inputValue().catch(() => '')
    return filled.replace(/\D/g, '').length
  }

  if ((await digitsLanded()) >= Math.min(expectedDigits.length, minLength)) return

  // Retry with character-by-character typing in case fill() didn't trigger formatter.
  await locator.clear().catch(() => {})
  await locator.click({ delay: 50 }).catch(() => {})
  await locator.pressSequentially(value, { delay: 60 })

  const finalDigits = await digitsLanded()
  if (finalDigits < Math.min(expectedDigits.length, minLength)) {
    const raw = await locator.inputValue().catch(() => '<unavailable>')
    throw new Error(
      `Checkout input not filled reliably. Expected ${expectedDigits.length} digits, ` +
        `got ${finalDigits} (raw value: "${raw}"). Payment cannot succeed without ` +
        `a complete value (AGENTS.md Rule 9 / Rule 12).`,
    )
  }
}
/**
 * Poll the invoice API until a Creem external invoice appears.
 * Returns the first invoice with provider='creem' and a truthy externalInvoiceId.
 * Throws on timeout.
 */
async function waitForCreemInvoice(
  request: APIRequestContext,
  timeout = 30000,
): Promise<{
  id: string
  provider: string
  externalInvoiceId: string
  externalHostedUrl: string | null
  externalPdfUrl: string | null
  status: string
  total: number
  [key: string]: unknown
}> {
  const startTime = Date.now()
  let delay = 1000
  const maxDelay = 3000

  while (Date.now() - startTime < timeout) {
    const resp = await request.get(
      `${BASE_URL}/api/bill/invoices?provider=creem`,
    )
    if (resp.ok()) {
      const body = await resp.json()
      const items = body.data ?? body.items ?? body
      if (Array.isArray(items)) {
        const creemInvoice = items.find(
          (inv: any) =>
            inv.provider === 'creem' &&
            inv.externalInvoiceId,
        )
        if (creemInvoice) {
          return creemInvoice
        }
      }
    }
    await new Promise((resolve) => setTimeout(resolve, delay))
    delay = Math.min(delay * 1.5, maxDelay)
  }

  throw new Error(`Timed out waiting for Creem external invoice after ${timeout}ms`)
}

test.describe('[Live][Billing One-Time Mapping] US-PU-006: Creem one-time invoice verification', () => {
  // Real hosted checkout: iframe hydration + fills + payment + webhook polls
  // exceed the default 120s per-test budget.
  test.describe.configure({ timeout: 300_000 })

  // One admin bearer context per test: built in beforeEach, reused by the
  // test body and afterEach cleanup (token lifetime far exceeds one test),
  // disposed in afterEach. createAdminBearerContext performs a full UI login
  // per call — building it three times per test wasted seconds on every run.
  let adminRequest: APIRequestContext | null = null

  test.beforeEach(async ({ page, demoLogger }) => {
    requireCreemOneTimePayment()

    await verifyTestEnvironment(page, {
      requiredRealms: [REALM_ID],
      requiredUsers: ['admin@cas.com'],
    })

    adminRequest = await createAdminBearerContext(page, REALM_ID)
    const seedRequest = adminRequest

    await seedCreemConfig(seedRequest, REALM_ID, {
      apiKey: secrets.creem.apiKey!,
      webhookSecret: secrets.creem.webhookSecret!,
    })
    demoLogger.testCode.log('[Live] ✓ Creem config seeded + admin login')

    // Cleanup stale entitlement mappings from previous runs
    try {
      const mappingsResp = await seedRequest.get(
        `${BASE_URL}/api/bill/entitlement-mappings`,
      )
      if (mappingsResp.ok()) {
        const body = await mappingsResp.json()
        const items = body.items ?? body
        if (Array.isArray(items)) {
          for (const m of items) {
            if (m.entitlementKey === ENTITLEMENT_KEY) {
              await seedRequest.patch(
                `${BASE_URL}/api/bill/entitlement-mappings/${m.id}`,
                { data: { entitlementKey: `stale-${ENTITLEMENT_KEY}-${Date.now()}`, enabled: false } },
              )
              console.log(`[cleanup] Reset stale mapping ${m.id}`)
            }
          }
        }
      }
    } catch (error) {
      console.error('[cleanup] Error during stale data cleanup (non-fatal):', error)
    }
  })

  test.afterEach(async ({ demoLogger }) => {
    try {
      const apiRequest = adminRequest
      if (!apiRequest) {
        // beforeEach failed before building the admin context — nothing to clean.
        demoLogger.testCode.log('[Live] afterEach: no admin context (beforeEach failed early) — config cleanup skipped')
        return
      }
      for (const key of ['api_key', 'webhook_secret']) {
        const resp = await apiRequest.delete(
          `${BASE_URL}/api/configs/creem/${key}`,
        )
        demoLogger.testCode.log(`[Live] ✓ Creem ${key} cleanup delete: ${resp.status()}`)
      }
    } catch (error) {
      demoLogger.testCode.log(`[Live] ✗ Creem config cleanup error: ${error}`)
      console.error('[cleanup] Error during Creem config cleanup:', error)
    } finally {
      await adminRequest?.dispose()
      adminRequest = null
    }
  })

  test('US-PU-006 Scenario 7: Creem one-time checkout creates external invoice with correct fields', async ({ page, demoLogger }) => {
    let attemptId: string
    let mappingId: string

    // Reuse the context built in beforeEach (see the adminRequest note above).
    const apiRequest = adminRequest!

    await test.step('Given a one-time entitlement mapping is configured', async () => {
      // Sync provider products to pull real one-time product from Creem
      const syncResp = await apiRequest.post(
        `${BASE_URL}/api/bill/entitlement-mappings/sync`,
        { data: { paymentProvider: 'creem' } },
      )
      expect(syncResp.ok()).toBeTruthy()

      // Find the one-time product mapping by matching the configured onetimeProductId
      const mappingsResp = await apiRequest.get(
        `${BASE_URL}/api/bill/entitlement-mappings?paymentProvider=creem`,
      )
      expect(mappingsResp.ok()).toBeTruthy()
      const body = await mappingsResp.json()
      const items = body.items ?? body
      const targetMapping = items.find(
        (m: any) => m.externalProductId === secrets.creem.onetimeProductId,
      )
      expect(targetMapping, `One-time Creem product mapping not found after sync. Available products: ${JSON.stringify(items.map((m: any) => m.externalProductId))}`).toBeTruthy()
      mappingId = targetMapping.id

      if (targetMapping.entitlementKey !== ENTITLEMENT_KEY || !targetMapping.enabled) {
        const patchResp = await apiRequest.patch(
          `${BASE_URL}/api/bill/entitlement-mappings/${targetMapping.id}`,
          {
            data: {
              entitlementKey: ENTITLEMENT_KEY,
              enabled: true,
              pointsPerPeriod: 500,
              grantPeriodType: 'one_time',
              validityDays: 30,
              grantOnSubscribe: true,
            },
          },
        )
        expect(patchResp.ok()).toBeTruthy()
      }
    })

    await test.step('When creating a one-time checkout session and completing payment', async () => {
      // Real purchase entry point: POST /api/bill/purchase/payment-attempts.
      // The create call returns the attempt id directly, so no list lookup is needed.
      const resp = await apiRequest.post(
        `${BASE_URL}/api/bill/purchase/payment-attempts`,
        {
          headers: { 'Content-Type': 'application/json' },
          data: {
            targetType: 'entitlement_mapping',
            targetId: mappingId,
            paymentProvider: 'creem',
          },
        },
      )
      expect(
        resp.ok(),
        `create payment attempt failed: ${resp.status()} ${await resp.text().catch(() => '')}`,
      ).toBeTruthy()
      const body = await resp.json()
      attemptId = body.id
      expect(attemptId, 'payment attempt response must include id').toBeTruthy()
      const checkoutUrl: string | undefined = body?.paymentContext?.creemCheckoutUrl
      expect(checkoutUrl, 'paymentContext.creemCheckoutUrl must be present').toBeTruthy()
      console.log(`[live-s7] Creem one-time checkout URL: ${checkoutUrl}`)

      await navigateWithRetry(page, checkoutUrl!)
      await page.waitForSelector('body', { timeout: 15000 }).catch(() => {})
      await page.waitForLoadState('networkidle', { timeout: 15000 }).catch(() => {})

      // Creem's checkout is now TWO-STEP: an identity/billing form first
      // (email, full name, billing country, "Continue to payment" button);
      // the card form only mounts after that click. Older single-step
      // layouts skip the continue step (probe fails fast, step skipped).
      const fullNameInput = page.getByRole('textbox', { name: /full name/i })
      if (await fullNameInput.waitFor({ state: 'visible', timeout: 5000 }).catch(() => false)) {
        await fullNameInput.fill('Herald Demo User')
      }
      const continueButton = page.getByRole('button', { name: /continue to payment/i })
      if (await continueButton.waitFor({ state: 'visible', timeout: 5000 }).catch(() => false)) {
        await continueButton.click()
      }

      // Creem's revamped checkout renders the card form inside a Yuno SDK
      // iframe (`sdk-web-card.prod.y.uno`); its inputs carry no id/name/aria —
      // placeholders are the only stable handles ("1234 5678 9012 3456",
      // "MM/YY", "CVV"). The test-mode page pins the SUCCESS test card
      // 4111111111111111 (see its "Test cards" panel). Mirrors
      // us-pa-001-creem-checkout-live.e2e.ts.
      const cardFrame = page.frameLocator('iframe[src*="y.uno"]')
      const cardInput   = cardFrame.locator('input[placeholder^="1234"]')
      const expiryInput = cardFrame.locator('input[placeholder^="MM/YY"]')
      const cvcInput    = cardFrame.locator('input[placeholder^="CVV"]')

      await cardInput.waitFor({ state: 'visible', timeout: 45000 })
      await expiryInput.waitFor({ state: 'visible', timeout: 45000 })

      await fillWithVerification(cardInput, '4111111111111111', 4)

      await fillWithVerification(expiryInput, '1230', 4)

      await fillWithVerification(cvcInput, '123', 3)

      // Cardholder name renders at the top level of the payment step.
      const cardholderInput = page.locator('input[placeholder="Cardholder name"]')
      if (await cardholderInput.waitFor({ state: 'visible', timeout: 5000 }).catch(() => false)) {
        await cardholderInput.fill('Herald Demo User')
      }

      // Pre-submit screenshot for visual confirmation that the card number
      // actually landed.
      await page.screenshot({ path: 'test-results/creem-onetime-checkout-filled.png', fullPage: true })

      // Submit payment ("Pay $X.YY"; fall back to the form's submit button
      // for layout variants without a price-prefixed label).
      const submitButton = page
        .getByRole('button', { name: /^pay\s+\$/i })
        .or(page.locator('button[type="submit"]'))
        .last()
      await expect(submitButton).toBeVisible({ timeout: 15000 })
      await submitButton.scrollIntoViewIfNeeded()
      await submitButton.click()
      await page.waitForTimeout(5000)

      demoLogger.testCode.log('[Live] ✓ one-time payment submitted')
    })

    await test.step('And fulfill payment and verify success', async () => {
      await page.waitForURL(/\/billing\/success/, { timeout: 30000 }).catch(() => {
        console.log(`[live-s7] Browser landed at ${page.url()} instead of success page`)
      })

      await page.screenshot({ path: 'test-results/creem-onetime-redirect.png' })

      // attemptId was returned by the payment-attempts create call above.
      const fulfillResult = await fulfillPayment(apiRequest, REALM_ID, attemptId)
      expect(fulfillResult.success, `Fulfillment failed: ${fulfillResult.error}`).toBeTruthy()
      demoLogger.testCode.log(`[Live] ✓ fulfillment result: ${JSON.stringify(fulfillResult)}`)

      const finalStatus = await waitForPaymentStatus(
        apiRequest,
        REALM_ID,
        attemptId,
        'Succeeded',
        15000,
      )
      demoLogger.testCode.log(`[Live] ✓ payment status: ${finalStatus}`)
      expect(finalStatus).not.toBe('Pending')
    })

    await test.step('Then a Creem external invoice exists with correct fields', async () => {
      const invoice = await waitForCreemInvoice(apiRequest, 30000)
      console.log(`[live-s7] Creem one-time external invoice: ${JSON.stringify(invoice)}`)

      expect(invoice.provider).toBe('creem')
      expect(invoice.externalInvoiceId, 'Expected externalInvoiceId to be a non-empty string').toBeTruthy()
      expect(invoice.status, `Expected status 'paid', got '${invoice.status}'`).toBe('paid')
      expect(invoice.total, 'Expected total > 0').toBeGreaterThan(0)
      demoLogger.testCode.log('[Live] ✓ Creem one-time invoice fields verified (provider/id/status/total)')
      // Creem may or may not provide hosted/pdf URLs
      if (invoice.externalHostedUrl) {
        expect(invoice.externalHostedUrl).toBeTruthy()
      } else {
        console.log('[live-s7] externalHostedUrl not present (Creem may not provide this)')
      }
      if (invoice.externalPdfUrl) {
        expect(invoice.externalPdfUrl).toBeTruthy()
      } else {
        console.log('[live-s7] externalPdfUrl not present (Creem may not provide this)')
      }
    })

    await test.step('And invoice detail endpoint returns full response', async () => {
      const invoice = await waitForCreemInvoice(apiRequest, 10000)
      const detailResp = await apiRequest.get(
        `${BASE_URL}/api/bill/invoices/${invoice.id}`,
      )
      expect(detailResp.ok(), `Detail fetch failed: ${await detailResp.text().catch(() => '')}`).toBeTruthy()

      const detail = await detailResp.json()
      console.log(`[live-s7] Invoice detail: ${JSON.stringify(detail)}`)

      expect(detail.id).toBe(invoice.id)
      expect(detail.provider).toBe('creem')
      expect(detail.externalInvoiceId).toBeTruthy()
      if (detail.externalHostedUrl) {
        expect(detail.externalHostedUrl).toBeTruthy()
      }
      if (detail.externalPdfUrl) {
        expect(detail.externalPdfUrl).toBeTruthy()
      }
    })
  })
})
