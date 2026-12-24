// US-PU-006 / US-IF-004: one-time Stripe checkout creates an external invoice with correct
// fields. Requires real Stripe one-time credentials in .env.demo and a publicly reachable
// [frontend].url (ngrok) for webhook callbacks. Fails loud when credentials are absent.

import { type APIRequestContext } from '@playwright/test'
import { test, expect } from '../../../fixtures/demo-auth.fixtures'
import { secrets, requireStripeOneTimePayment } from '../../../secrets/env'
import { seedStripeConfig } from '../../../secrets/realm-seed'
import { createAdminBearerContext } from '../../../helpers/billing/bucket-helpers'
import { fillStripeCardAndSubmit, waitForStripePaymentIframe } from '../../../helpers/billing/stripe-checkout-helpers'
import { applyHostedCheckoutBrowserProxy } from '../../../helpers/billing/hosted-checkout-proxy'
import { verifyTestEnvironment } from '../../../helpers/environment-setup'
import { fulfillPayment, waitForPaymentStatus } from '../../../helpers/billing/payment-simulation'

const BASE_URL = process.env.BASE_URL || 'http://localhost:3000'
const REALM_ID = 'admin'
const ENTITLEMENT_KEY = 'herald-live-stripe-onetime-entitlement'

applyHostedCheckoutBrowserProxy(test)

/**
 * Poll the invoice API until a Stripe external invoice appears.
 * Returns the first invoice with provider='stripe' and an externalInvoiceId starting with 'in_'.
 * Throws on timeout.
 */
async function waitForStripeInvoice(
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
      `${BASE_URL}/api/bill/invoices?provider=stripe`,
    )
    if (resp.ok()) {
      const body = await resp.json()
      const items = body.data ?? body.items ?? body
      if (Array.isArray(items)) {
        const stripeInvoice = items.find(
          (inv: any) =>
            inv.provider === 'stripe' &&
            inv.externalInvoiceId?.startsWith('in_'),
        )
        if (stripeInvoice) {
          return stripeInvoice
        }
      }
    }
    await new Promise((resolve) => setTimeout(resolve, delay))
    delay = Math.min(delay * 1.5, maxDelay)
  }

  throw new Error(`Timed out waiting for Stripe external invoice after ${timeout}ms`)
}

test.describe('[Live][Billing One-Time Mapping] US-PU-006: Stripe one-time invoice verification', () => {
  // Real hosted checkout + webhook polls exceed the default 120s budget
  test.describe.configure({ timeout: 300_000 })

  // One admin bearer context per test (full UI login per call is expensive); reused by the
  // test body and afterEach cleanup, disposed in afterEach
  let adminRequest: APIRequestContext | null = null

  test.beforeEach(async ({ page, demoLogger }) => {
    requireStripeOneTimePayment()

    await verifyTestEnvironment(page, {
      requiredRealms: [REALM_ID],
      requiredUsers: ['admin@cas.com'],
    })

    adminRequest = await createAdminBearerContext(page, REALM_ID)
    const seedRequest = adminRequest

    await seedStripeConfig(seedRequest, REALM_ID, {
      publishableKey: secrets.stripe.publishableKey!,
      secretKey: secrets.stripe.secretKey!,
      webhookSecret: secrets.stripe.webhookSecret!,
    })
    demoLogger.testCode.log('[Live] ✓ Stripe config seeded + admin login')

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
      for (const key of ['publishable_key', 'api_key', 'webhook_secret']) {
        const resp = await apiRequest.delete(
          `${BASE_URL}/api/configs/stripe/${key}`,
        )
        demoLogger.testCode.log(`[Live] ✓ Stripe ${key} cleanup delete: ${resp.status()}`)
      }
    } catch (error) {
      demoLogger.testCode.log(`[Live] ✗ Stripe config cleanup error: ${error}`)
      console.error('[cleanup] Error during Stripe config cleanup:', error)
    } finally {
      await adminRequest?.dispose()
      adminRequest = null
    }
  })

  test('US-PU-006 Scenario 7: Stripe one-time checkout creates external invoice with correct fields', async ({ page, demoLogger }) => {
    let attemptId: string
    let mappingId: string

    const apiRequest = adminRequest!

    await test.step('Given a one-time entitlement mapping is configured', async () => {
      const syncResp = await apiRequest.post(
        `${BASE_URL}/api/bill/entitlement-mappings/sync`,
        { data: { paymentProvider: 'stripe' } },
      )
      expect(syncResp.ok()).toBeTruthy()

      const mappingsResp = await apiRequest.get(
        `${BASE_URL}/api/bill/entitlement-mappings?paymentProvider=stripe`,
      )
      expect(mappingsResp.ok()).toBeTruthy()
      const body = await mappingsResp.json()
      const items = body.items ?? body
      const targetMapping = items.find(
        (m: any) => m.externalProductId === secrets.stripe.onetimeProductId,
      )
      expect(targetMapping, `One-time Stripe product mapping not found after sync. Available products: ${JSON.stringify(items.map((m: any) => m.externalProductId))}`).toBeTruthy()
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
      const resp = await apiRequest.post(
        `${BASE_URL}/api/bill/purchase/payment-attempts`,
        {
          headers: { 'Content-Type': 'application/json' },
          data: {
            targetType: 'entitlement_mapping',
            targetId: mappingId,
            paymentProvider: 'stripe',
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
      const checkoutUrl: string | undefined = body?.paymentContext?.stripeCheckoutUrl
      expect(checkoutUrl, 'paymentContext.stripeCheckoutUrl must be present').toBeTruthy()
      console.log(`[live-s7] Stripe one-time checkout URL: ${checkoutUrl}`)

      await page.goto(checkoutUrl!, { waitUntil: 'domcontentloaded', timeout: 60000 })
      await waitForStripePaymentIframe(page)
      await page.waitForLoadState('networkidle', { timeout: 15000 }).catch(() => {})

      await fillStripeCardAndSubmit(page)

      await page.screenshot({ path: 'test-results/stripe-onetime-checkout-filled.png' })
      await page.waitForTimeout(5000)

      demoLogger.testCode.log('[Live] ✓ one-time payment submitted')
    })

    await test.step('And fulfill payment and verify success', async () => {
      await page.waitForURL(/\/billing\/success/, { timeout: 30000 }).catch(() => {
        console.log(`[live-s7] Browser landed at ${page.url()} instead of success page`)
      })

      await page.screenshot({ path: 'test-results/stripe-onetime-redirect.png' })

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

    await test.step('Then a Stripe external invoice exists with correct fields', async () => {
      const invoice = await waitForStripeInvoice(apiRequest, 30000)
      console.log(`[live-s7] Stripe one-time external invoice: ${JSON.stringify(invoice)}`)

      expect(invoice.provider).toBe('stripe')
      expect(invoice.externalInvoiceId, 'Expected externalInvoiceId to start with in_').toMatch(/^in_/)
      expect(invoice.status, `Expected status 'paid', got '${invoice.status}'`).toBe('paid')
      expect(invoice.total, 'Expected total > 0').toBeGreaterThan(0)
      expect(invoice.externalHostedUrl, 'Expected externalHostedUrl to be present').toBeTruthy()
      expect(invoice.externalPdfUrl, 'Expected externalPdfUrl to be present').toBeTruthy()
      // Expanded invoice field coverage (US-IF-004): provider linkage, source, currency, refund totals.
      expect(invoice.paymentProvider, 'Expected paymentProvider to be stripe').toBe('stripe')
      expect(invoice.source, 'Expected source to be external_sync').toBe('external_sync')
      expect(invoice.currency, 'Expected currency to be a 3-letter code').toMatch(/^[a-z]{3}$/)
      expect(invoice.invoiceNumber, 'Expected invoiceNumber to be present').toBeTruthy()
      expect(invoice.amountRefunded, 'Expected amountRefunded to be 0 on a fresh paid invoice').toBe(0)
      demoLogger.testCode.log('[Live] ✓ Stripe one-time invoice fields verified')
    })

    await test.step('And invoice detail endpoint returns full response', async () => {
      const invoice = await waitForStripeInvoice(apiRequest, 10000)
      const detailResp = await apiRequest.get(
        `${BASE_URL}/api/bill/invoices/${invoice.id}`,
      )
      expect(detailResp.ok(), `Detail fetch failed: ${await detailResp.text().catch(() => '')}`).toBeTruthy()

      const detail = await detailResp.json()
      console.log(`[live-s7] Invoice detail: ${JSON.stringify(detail)}`)

      expect(detail.id).toBe(invoice.id)
      expect(detail.provider).toBe('stripe')
      expect(detail.externalInvoiceId).toMatch(/^in_/)
      expect(detail.externalHostedUrl).toBeTruthy()
      expect(detail.externalPdfUrl).toBeTruthy()
      // Expanded detail coverage (US-IF-004/008): provider linkage, currency, refund totals.
      expect(detail.paymentProvider).toBe('stripe')
      expect(detail.source).toBe('external_sync')
      expect(detail.currency).toMatch(/^[a-z]{3}$/)
      expect(detail.invoiceNumber).toBeTruthy()
      expect(detail.amountRefunded, 'Expected amountRefunded to be 0 initially').toBe(0)
      expect(detail.amountRemaining, 'Expected amountRemaining to equal total initially').toBe(detail.total)
      expect(detail.externalOrderId, 'Expected externalOrderId (payment_intent) to be present').toBeTruthy()
    })

    await test.step('And provider filter returns only stripe invoices (US-IF-004)', async () => {
      const invoice = await waitForStripeInvoice(apiRequest, 10000)

      const stripeOnly = await apiRequest.get(
        `${BASE_URL}/api/bill/invoices?provider=stripe`,
      )
      expect(stripeOnly.ok(), `provider=stripe filter failed: ${await stripeOnly.text().catch(() => '')}`).toBeTruthy()
      const stripeBody = await stripeOnly.json()
      const stripeItems = stripeBody.data ?? stripeBody.items ?? stripeBody
      expect(Array.isArray(stripeItems), 'Expected an array of stripe invoices').toBeTruthy()
      for (const inv of stripeItems as any[]) {
        expect(inv.provider, `provider=stripe filter must not leak '${inv.provider}' invoices`).toBe('stripe')
      }
      expect(
        (stripeItems as any[]).some((inv) => inv.id === invoice.id),
        'The one-time stripe invoice should appear in provider=stripe filter',
      ).toBeTruthy()

      // Negative isolation: provider=manual must NOT include the stripe invoice.
      const manualOnly = await apiRequest.get(
        `${BASE_URL}/api/bill/invoices?provider=manual`,
      )
      if (manualOnly.ok()) {
        const manualBody = await manualOnly.json()
        const manualItems = manualBody.data ?? manualBody.items ?? manualBody
        if (Array.isArray(manualItems)) {
          expect(
            (manualItems as any[]).find((inv) => inv.id === invoice.id),
            'stripe invoice must not leak into provider=manual filter',
          ).toBeUndefined()
        }
      }
    })
  })
})
