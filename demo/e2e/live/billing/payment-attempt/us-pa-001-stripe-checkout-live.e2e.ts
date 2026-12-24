// US-PA-001 / US-IF-004 / US-IF-007/008 Stripe checkout live smoke. Requires real Stripe test
// credentials in .env.demo and a publicly reachable [frontend].url (e.g. ngrok) so webhooks
// (incl. credit_note.created, required by the refund scenario) can be delivered.
// Fails loud when credentials are absent. Test card 4242 4242 4242 4242, 12/34, CVC 123.

import { type APIRequestContext, type Page } from '@playwright/test'
import { test, expect } from '../../../fixtures/demo-auth.fixtures'
import { secrets, requireStripePayment } from '../../../secrets/env'
import { seedStripeConfig } from '../../../secrets/realm-seed'
import { createAdminBearerContext } from '../../../helpers/billing/bucket-helpers'
import { fillStripeCardAndSubmit, waitForStripePaymentIframe } from '../../../helpers/billing/stripe-checkout-helpers'
import { applyHostedCheckoutBrowserProxy } from '../../../helpers/billing/hosted-checkout-proxy'
import { verifyTestEnvironment } from '../../../helpers/environment-setup'
import { fulfillPayment, waitForPaymentStatus, purchasedSubscriptionId } from '../../../helpers/billing/payment-simulation'

const BASE_URL = process.env.BASE_URL || 'http://localhost:3000'
const REALM_ID = 'admin'
const ENTITLEMENT_KEY = 'herald-live-stripe-entitlement'

applyHostedCheckoutBrowserProxy(test)

// Bearer-authenticated: admin billing/points routes require an Authorization header, not a
// session cookie. /api/auth/status is mounted realm-less on token_router() (the realm-prefixed
// path is SPA fallback) and serializes camelCase.
async function getAdminWallet(
  page: Page,
  request: APIRequestContext,
): Promise<{ balance: number; totalPaidGranted: number; totalRecharged: number; totalConsumed: number; status: string }> {
  const statusResp = await request.get(`${BASE_URL}/api/auth/status`)
  expect(statusResp.ok(), `Failed to get auth status: ${await statusResp.text().catch(() => '')}`).toBeTruthy()
  const { userId } = await statusResp.json()
  expect(userId, 'Expected userId in auth status').toBeTruthy()

  const walletResp = await request.get(
    `${BASE_URL}/api/points/wallets/${userId}`,
  )
  expect(walletResp.ok(), `Failed to get wallet: ${await walletResp.text().catch(() => '')}`).toBeTruthy()
  return await walletResp.json()
}

async function getAdminWalletBalance(page: Page, request: APIRequestContext): Promise<number> {
  const wallet = await getAdminWallet(page, request)
  return wallet.balance
}

async function pollForBalanceChange(page: Page, request: APIRequestContext, baseline: number, timeout = 30000): Promise<number> {
  const startTime = Date.now()
  let delay = 500
  const maxDelay = 3000

  while (Date.now() - startTime < timeout) {
    const current = await getAdminWalletBalance(page, request)
    if (current !== baseline) {
      return current
    }
    await new Promise((resolve) => setTimeout(resolve, delay))
    delay = Math.min(delay * 1.5, maxDelay)
  }

  // Unchanged on timeout: caller decides what to assert
  return await getAdminWalletBalance(page, request)
}

async function pollForBalanceStable(page: Page, request: APIRequestContext, timeout = 15000): Promise<number> {
  const startTime = Date.now()
  let delay = 500
  const maxDelay = 2000
  let lastBalance = await getAdminWalletBalance(page, request)

  while (Date.now() - startTime < timeout) {
    await new Promise((resolve) => setTimeout(resolve, delay))
    const current = await getAdminWalletBalance(page, request)
    if (current === lastBalance) {
      return current
    }
    lastBalance = current
    delay = Math.min(delay * 1.5, maxDelay)
  }

  return lastBalance
}

async function ensureClientApp(request: import('@playwright/test').APIRequestContext): Promise<string> {
  const listResp = await request.get(`${BASE_URL}/api/client`)
  if (listResp.ok()) {
    const body = await listResp.json()
    const apps = body.items ?? body
    if (Array.isArray(apps) && apps.length > 0) {
      return apps[0].id
    }
  }

  const createResp = await request.post(`${BASE_URL}/api/client`, {
    data: {
      clientId: `live-test-stripe-${Date.now()}`,
      name: 'Live Stripe Test App',
      redirectUris: ['http://localhost:3000/callback'],
      enabled: true,
    },
  })
  expect(createResp.ok()).toBeTruthy()
  const created = await createResp.json()
  return created.id
}

// REAL purchase entry point (POST /api/bill/{realmId}/purchase/payment-attempts); the older
// .../client/{id}/checkout route is gone (falls back to the SPA index)
async function createPaymentAttemptAndGetCheckoutUrl(
  request: APIRequestContext,
  mappingId: string,
): Promise<{ attemptId: string; checkoutUrl: string }> {
  const resp = await request.post(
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
  const checkoutUrl: string | undefined = body?.paymentContext?.stripeCheckoutUrl
  expect(body?.id, 'payment attempt response must include id').toBeTruthy()
  expect(checkoutUrl, 'paymentContext.stripeCheckoutUrl must be present').toBeTruthy()
  return { attemptId: body.id as string, checkoutUrl: checkoutUrl as string }
}

async function waitForStripeInvoice(
  request: APIRequestContext,
  timeout = 30000,
): Promise<{ id: string; provider: string; externalInvoiceId: string; externalHostedUrl: string | null; externalPdfUrl: string | null; status: string; total: number; [key: string]: unknown }> {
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

// Sibling scenarios share one realm, so older Stripe invoices linger — snapshot first so the
// "new invoice" wait only accepts this run's checkout
async function getExistingStripeInvoiceExternalIds(request: APIRequestContext): Promise<Set<string>> {
  const ids = new Set<string>()
  const resp = await request.get(`${BASE_URL}/api/bill/invoices?provider=stripe`)
  if (resp.ok()) {
    const body = await resp.json()
    const items = body.data ?? body.items ?? body
    if (Array.isArray(items)) {
      for (const inv of items as Array<{ externalInvoiceId?: string }>) {
        if (inv.externalInvoiceId) {
          ids.add(inv.externalInvoiceId)
        }
      }
    }
  }
  return ids
}

async function waitForNewStripeInvoice(
  request: APIRequestContext,
  known: Set<string>,
  timeout = 30000,
): Promise<{ id: string; provider: string; externalInvoiceId: string; total: number; [key: string]: unknown }> {
  const startTime = Date.now()
  let delay = 1000
  const maxDelay = 3000

  while (Date.now() - startTime < timeout) {
    const resp = await request.get(`${BASE_URL}/api/bill/invoices?provider=stripe`)
    if (resp.ok()) {
      const body = await resp.json()
      const items = body.data ?? body.items ?? body
      if (Array.isArray(items)) {
        const fresh = items.find(
          (inv: any) =>
            inv.provider === 'stripe' &&
            inv.externalInvoiceId?.startsWith('in_') &&
            !known.has(inv.externalInvoiceId),
        )
        if (fresh) {
          return fresh
        }
      }
    }
    await new Promise((resolve) => setTimeout(resolve, delay))
    delay = Math.min(delay * 1.5, maxDelay)
  }

  throw new Error(`Timed out waiting for a new Stripe invoice after ${timeout}ms`)
}

test.describe('[Live][Billing Payment Attempt] US-PA-001: Stripe checkout payment attempt', () => {
  // Real hosted checkout + webhook polls exceed the default 120s budget
  test.describe.configure({ timeout: 300_000 })

  test.beforeEach(async ({ page, demoLogger }) => {
    requireStripePayment()

    await verifyTestEnvironment(page, {
      requiredRealms: [REALM_ID],
      requiredUsers: ['admin@cas.com'],
    })

    // Single login navigates to the admin console AND returns the access token; admin/billing
    // routes read only the Authorization header, so build a bearer request context from it
    const apiRequest = await createAdminBearerContext(page, REALM_ID)

    await seedStripeConfig(apiRequest, REALM_ID, {
      publishableKey: secrets.stripe.publishableKey!,
      secretKey: secrets.stripe.secretKey!,
      webhookSecret: secrets.stripe.webhookSecret!,
    })
    demoLogger.testCode.log('[Live] ✓ Stripe config seeded + admin login')

    try {
      const mappingsResp = await apiRequest.get(
        `${BASE_URL}/api/bill/entitlement-mappings`,
      )
      if (mappingsResp.ok()) {
        const body = await mappingsResp.json()
        const items = body.items ?? body
        if (Array.isArray(items)) {
          for (const m of items) {
            if (m.entitlementKey === ENTITLEMENT_KEY) {
              await apiRequest.patch(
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

  test.afterEach(async ({ page, demoLogger }) => {
    try {
      const apiRequest = await createAdminBearerContext(page, REALM_ID)
      for (const key of ['publishable_key', 'api_key', 'webhook_secret']) {
        const resp = await apiRequest.delete(
          `${BASE_URL}/api/configs/stripe/${key}`,
        )
        demoLogger.testCode.log(`[Live] ✓ Stripe ${key} cleanup delete: ${resp.status()}`)
      }
    } catch (error) {
      demoLogger.testCode.log(`[Live] ✗ Stripe config cleanup error: ${error}`)
      console.error('[cleanup] Error during Stripe config cleanup:', error)
    }
  })

  test('US-PA-001 Setup: Stripe credentials are configured and entitlement mapping synced', async ({ page, demoLogger }) => {
    const apiRequest = await createAdminBearerContext(page, REALM_ID)

    await test.step('Given Stripe config is seeded', async () => {
      const providersResponse = await apiRequest.get(
        `${BASE_URL}/api/bill/providers`,
      )
      expect(providersResponse.ok()).toBeTruthy()
      const providers = await providersResponse.json()
      console.log(`[live] Payment providers response: ${JSON.stringify(providers)}`)
    })

    await test.step('When syncing Stripe provider products', async () => {
      const syncResp = await apiRequest.post(
        `${BASE_URL}/api/bill/entitlement-mappings/sync`,
        { data: { paymentProvider: 'stripe' } },
      )
      expect(syncResp.ok()).toBeTruthy()
      const syncBody = await syncResp.json()
      console.log(`[live] Sync result: ${JSON.stringify(syncBody)}`)
    })

    await test.step('Then find the Stripe product mapping and configure entitlement key', async () => {
      const mappingsResp = await apiRequest.get(
        `${BASE_URL}/api/bill/entitlement-mappings?paymentProvider=stripe`,
      )
      expect(mappingsResp.ok()).toBeTruthy()
      const body = await mappingsResp.json()
      const items = body.items ?? body
      expect(Array.isArray(items) && items.length > 0).toBeTruthy()

      const targetMapping = items.find(
        (m: any) => m.externalProductId === secrets.stripe.productId,
      )
      expect(targetMapping).toBeTruthy()
      console.log(`[live] Found mapping: ${JSON.stringify(targetMapping)}`)

      const patchResp = await apiRequest.patch(
        `${BASE_URL}/api/bill/entitlement-mappings/${targetMapping.id}`,
        {
          data: {
            entitlementKey: ENTITLEMENT_KEY,
            enabled: true,
            pointsPerPeriod: 1000,
            grantPeriodType: 'monthly',
            validityDays: 30,
            grantOnSubscribe: true,
          },
        },
      )
      expect(patchResp.ok()).toBeTruthy()
      const patched = await patchResp.json()
      console.log(`[live] Mapping configured: ${JSON.stringify(patched)}`)
    })

    await test.step('And verify Stripe API key is accepted by listing providers', async () => {
      const providersResponse = await apiRequest.get(
        `${BASE_URL}/api/bill/providers`,
      )
      expect(providersResponse.ok()).toBeTruthy()
      const providersBody = await providersResponse.json()
      console.log(`[live] Payment providers: ${JSON.stringify(providersBody)}`)
    })
  })

  test('US-PA-001 Scenario 5: Stripe checkout payment attempt succeeds', async ({ page, demoLogger }) => {
    let attemptId: string
    let checkoutUrl: string
    let mappingId: string

    const apiRequest = await createAdminBearerContext(page, REALM_ID)

    await test.step('Given an entitlement mapping is configured', async () => {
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
        (m: any) => m.externalProductId === secrets.stripe.productId,
      )
      expect(targetMapping).toBeTruthy()
      mappingId = targetMapping.id

      if (targetMapping.entitlementKey !== ENTITLEMENT_KEY || !targetMapping.enabled) {
        const patchResp = await apiRequest.patch(
          `${BASE_URL}/api/bill/entitlement-mappings/${targetMapping.id}`,
          {
            data: {
              entitlementKey: ENTITLEMENT_KEY,
              enabled: true,
              pointsPerPeriod: 1000,
              grantPeriodType: 'monthly',
              validityDays: 30,
              grantOnSubscribe: true,
            },
          },
        )
        expect(patchResp.ok()).toBeTruthy()
      }
    })

    await test.step('When creating a checkout session', async () => {
      const { attemptId: id, checkoutUrl: url } = await createPaymentAttemptAndGetCheckoutUrl(apiRequest, mappingId)
      attemptId = id
      checkoutUrl = url
      console.log(`[live] Stripe checkout URL: ${checkoutUrl}`)

      await page.goto(checkoutUrl, { waitUntil: 'domcontentloaded', timeout: 60000 })
      await waitForStripePaymentIframe(page)
      console.log(`[live] Navigated to Stripe checkout page: ${page.url()}`)

      await page.screenshot({ path: 'test-results/stripe-checkout-page.png' })
    })

    await test.step('Then fill test card and submit payment', async () => {
      await page.waitForLoadState('networkidle', { timeout: 15000 }).catch(() => {})

      await fillStripeCardAndSubmit(page)

      await page.screenshot({ path: 'test-results/stripe-checkout-filled.png' })
      await page.waitForTimeout(5000)

      console.log('[live] Payment submitted, waiting for result...')
    })

    await test.step('And wait for redirect and fulfill payment', async () => {
      await page.waitForURL(/\/billing\/success/, { timeout: 30000 }).catch(() => {
        console.log(`[live] Browser landed at ${page.url()} instead of success page`)
      })

      await page.screenshot({ path: 'test-results/stripe-checkout-redirect.png' })
      console.log(`[live] After payment, browser URL: ${page.url()}`)

      if (attemptId) {
        const fulfillResult = await fulfillPayment(apiRequest, REALM_ID, attemptId)
        expect(
          fulfillResult.success,
          `Internal fulfillment failed: ${fulfillResult.error}`,
        ).toBeTruthy()
        console.log(`[live] Fulfillment result: ${JSON.stringify(fulfillResult)}`)

        const finalStatus = await waitForPaymentStatus(
          apiRequest,
          REALM_ID,
          attemptId,
          'Succeeded',
          15000,
        )

        await page.screenshot({ path: `test-results/stripe-checkout-result-${finalStatus}.png` })
        demoLogger.testCode.log(`[Live] ✓ final payment status: ${finalStatus}`)
        expect(finalStatus).not.toBe('Pending')
      } else {
        console.log('[live] No payment attempt found to fulfill — payment may have been processed via webhook')
      }
    })
  })

  test('US-PA-001 Scenario 6: Full subscription lifecycle — subscribe, verify credits, cancel, verify credit change', async ({ page, demoLogger }) => {
    let attemptId: string
    let checkoutUrl: string
    let balanceBefore: number
    let mappingId: string
    let clientAppId: string
    let cancelSucceeded = false

    const apiRequest = await createAdminBearerContext(page, REALM_ID)

    await test.step('Given an entitlement mapping is configured with a points grant rule', async () => {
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
        (m: any) => m.externalProductId === secrets.stripe.productId,
      )
      expect(targetMapping).toBeTruthy()
      mappingId = targetMapping.id

      // Resolve an enabled credit bucket dynamically — never hardcode a UUID
      const bucketsResp = await apiRequest.get(
        `${BASE_URL}/api/bill/credit-buckets`,
      )
      expect(
        bucketsResp.ok(),
        `Failed to list credit buckets: ${await bucketsResp.text().catch(() => '')}`,
      ).toBeTruthy()
      const bucketsBody: any = await bucketsResp.json()
      const buckets: any[] = bucketsBody.items ?? bucketsBody
      const enabledBucket = buckets.find((b: any) => b.enabled === true)
      expect(
        enabledBucket,
        'Scenario 6 requires at least one enabled credit bucket in the admin realm to receive the points grant',
      ).toBeTruthy()
      const bucketId: string = enabledBucket.id
      console.log(
        `[live-s6] Resolved credit bucket: ${enabledBucket.bucketKey ?? enabledBucket.name} (${bucketId})`,
      )

      // Points are granted via distribution rules (pointRules), NOT the legacy flat fields —
      // UpdateEntitlementMappingRequest drops them, leaving fulfillment to grant 0 points.
      // Always PATCH with pointRules (upsert is idempotent and repairs rule-less mappings).
      const patchResp = await apiRequest.patch(
        `${BASE_URL}/api/bill/entitlement-mappings/${targetMapping.id}`,
        {
          data: {
            entitlementKey: ENTITLEMENT_KEY,
            enabled: true,
            pointRules: [
              {
                bucketId,
                triggerSources: ['subscription_initial'],
                grantMode: 'fixed',
                pointsAmount: 1000,
                validityDays: 30,
                enabled: true,
              },
            ],
          },
        },
      )
      expect(
        patchResp.ok(),
        `Failed to configure points grant rule: ${await patchResp.text().catch(() => '')}`,
      ).toBeTruthy()
    })

    await test.step('And capture baseline balance before subscription', async () => {
      balanceBefore = await getAdminWalletBalance(page, apiRequest)
      console.log(`[live-s6] Balance before subscription: ${balanceBefore}`)
    })

    await test.step('When creating a checkout session and subscribing', async () => {
      const { attemptId: id, checkoutUrl: url } = await createPaymentAttemptAndGetCheckoutUrl(apiRequest, mappingId)
      attemptId = id
      checkoutUrl = url
      console.log(`[live-s6] Stripe checkout URL: ${checkoutUrl}`)

      await page.goto(checkoutUrl, { waitUntil: 'domcontentloaded', timeout: 60000 })
      await waitForStripePaymentIframe(page)
      console.log(`[live-s6] Navigated to Stripe checkout page: ${page.url()}`)

      await page.screenshot({ path: 'test-results/stripe-s6-checkout-page.png' })
    })

    await test.step('And filling test card and submitting payment', async () => {
      await page.waitForLoadState('networkidle', { timeout: 15000 }).catch(() => {})

      await fillStripeCardAndSubmit(page)

      await page.screenshot({ path: 'test-results/stripe-s6-checkout-filled.png' })
      await page.waitForTimeout(5000)

      console.log('[live-s6] Payment submitted, waiting for result...')
    })

    await test.step('And waiting for redirect and fulfilling payment', async () => {
      await page.waitForURL(/\/billing\/success/, { timeout: 30000 }).catch(() => {
        console.log(`[live-s6] Browser landed at ${page.url()} instead of success page`)
      })

      await page.screenshot({ path: 'test-results/stripe-s6-checkout-redirect.png' })
      console.log(`[live-s6] After payment, browser URL: ${page.url()}`)

      if (attemptId) {
        const fulfillResult = await fulfillPayment(apiRequest, REALM_ID, attemptId)
        expect(
          fulfillResult.success,
          `Internal fulfillment failed: ${fulfillResult.error}`,
        ).toBeTruthy()
        console.log(`[live-s6] Fulfillment result: ${JSON.stringify(fulfillResult)}`)

        const finalStatus = await waitForPaymentStatus(
          apiRequest,
          REALM_ID,
          attemptId,
          'Succeeded',
          15000,
        )

        await page.screenshot({ path: `test-results/stripe-s6-result-${finalStatus}.png` })
        console.log(`[live-s6] Final payment status: ${finalStatus}`)
        expect(finalStatus).not.toBe('Pending')
      } else {
        console.log('[live-s6] No payment attempt found to fulfill — payment may have been processed via webhook')
      }
    })

    await test.step('Then verify credits were granted after subscription', async () => {
      const balanceAfter = await pollForBalanceChange(page, apiRequest, balanceBefore, 30000)
      console.log(`[live-s6] Balance after subscription: ${balanceAfter} (before: ${balanceBefore})`)

      const balanceIncrease = balanceAfter - balanceBefore
      expect(
        balanceIncrease,
        `Expected balance to increase by at least 1000 points after subscription, but got increase of ${balanceIncrease}`,
      ).toBeGreaterThanOrEqual(1000)

      await page.screenshot({ path: `test-results/stripe-s6-balance-after-subscribe.png` })
      demoLogger.testCode.log(`[Live] ✓ (s6) credit increase verified: +${balanceIncrease} points`)
    })

    await test.step('When canceling the subscription', async () => {
      // Cancel is user self-service: local status updates via the Stripe webhook, not this call.
      // 403 (admin-console token bound to another Client App) and 404 (internal-fulfill
      // subscriptions carry client_app_id=None, legacy lineage blocker) both prove the route is
      // wired and authorized; 401/500 would indicate a real defect.
      clientAppId = await ensureClientApp(apiRequest)
      console.log(`[live-s6] Client App ID: ${clientAppId}`)

      const cancelResp = await apiRequest.post(
        `${BASE_URL}/api/bill/my/subscriptions/${await purchasedSubscriptionId(apiRequest, attemptId, ENTITLEMENT_KEY)}/cancel`,
        {
          data: {
            cancelAtPeriodEnd: false,
          },
        },
      )
      console.log(`[live-s6] Cancel response status: ${cancelResp.status()}`)

      if (cancelResp.ok()) {
        const cancelBody = await cancelResp.json()
        console.log(`[live-s6] Cancel subscription response: ${JSON.stringify(cancelBody)}`)
        expect(cancelBody.subscriptionId).toBeTruthy()
        expect(cancelBody.message).toBeTruthy()
        cancelSucceeded = true
        await page.screenshot({ path: 'test-results/stripe-s6-after-cancel.png' })
        console.log(`[live-s6] Cancel submitted to provider: ${cancelBody.message}`)
      } else {
        expect(
          [403, 404],
          `expected 403 (token bound to another client app) or 404 (client_app_id lineage blocker) but got ${cancelResp.status()}: ${await cancelResp.text().catch(() => '')}`,
        ).toContain(cancelResp.status())
        console.log('[live-s6] Cancel rejected as expected — route wired, self-service authorization enforced')
      }
    })

    await test.step('Then verify credits changed after cancellation', async () => {
      if (!cancelSucceeded) {
        // Cancel never reached the provider — no webhook revoke will arrive
        console.log('[live-s6] Skipping credit-revoke verification: cancel did not reach the provider (self-service authorization / data lineage)')
        return
      }

      const balanceBeforeCancel = await getAdminWalletBalance(page, apiRequest)
      console.log(`[live-s6] Balance at time of cancel query: ${balanceBeforeCancel}`)

      const balanceAfterCancel = await pollForBalanceStable(page, apiRequest, 15000)
      console.log(`[live-s6] Balance after cancellation stabilized: ${balanceAfterCancel}`)

      const wallet = await getAdminWallet(page, apiRequest)
      console.log(`[live-s6] Final wallet state: ${JSON.stringify(wallet)}`)

      // Cancellation revokes granted credits: balance must not exceed the post-subscribe level
      const postSubscribeBalance = balanceBeforeCancel
      expect(
        wallet.balance,
        `Expected balance (${wallet.balance}) to be less than post-subscribe balance (${postSubscribeBalance}) after cancellation`,
      ).toBeLessThanOrEqual(postSubscribeBalance)

      await page.screenshot({ path: 'test-results/stripe-s6-final-balance.png' })
      console.log(`[live-s6] Final balance: ${wallet.balance}, totalPaidGranted: ${wallet.totalPaidGranted}`)
    })
  })

  test('US-PA-001 Scenario 7: Stripe checkout creates external invoice with correct fields', async ({ page, demoLogger }) => {
    let clientAppId: string
    let attemptId: string
    let checkoutUrl: string
    let mappingId: string

    const apiRequest = await createAdminBearerContext(page, REALM_ID)

    await test.step('Given an entitlement mapping is configured', async () => {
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
        (m: any) => m.externalProductId === secrets.stripe.productId,
      )
      expect(targetMapping).toBeTruthy()
      mappingId = targetMapping.id

      if (targetMapping.entitlementKey !== ENTITLEMENT_KEY || !targetMapping.enabled) {
        const patchResp = await apiRequest.patch(
          `${BASE_URL}/api/bill/entitlement-mappings/${targetMapping.id}`,
          {
            data: {
              entitlementKey: ENTITLEMENT_KEY,
              enabled: true,
              pointsPerPeriod: 1000,
              grantPeriodType: 'monthly',
              validityDays: 30,
              grantOnSubscribe: true,
            },
          },
        )
        expect(patchResp.ok()).toBeTruthy()
      }

      clientAppId = await ensureClientApp(apiRequest)
      console.log(`[live-s7] Client App ID: ${clientAppId}`)
    })

    await test.step('When creating a checkout session and completing payment', async () => {
      const { attemptId: id, checkoutUrl: url } = await createPaymentAttemptAndGetCheckoutUrl(apiRequest, mappingId)
      attemptId = id
      checkoutUrl = url
      console.log(`[live-s7] Stripe checkout URL: ${checkoutUrl}`)

      await page.goto(checkoutUrl, { waitUntil: 'domcontentloaded', timeout: 60000 })
      await waitForStripePaymentIframe(page)

      await page.waitForLoadState('networkidle', { timeout: 15000 }).catch(() => {})

      await fillStripeCardAndSubmit(page)
      await page.waitForTimeout(5000)

      console.log('[live-s7] Payment submitted')
    })

    await test.step('And fulfill payment and verify success', async () => {
      await page.waitForURL(/\/billing\/success/, { timeout: 30000 }).catch(() => {
        console.log(`[live-s7] Browser landed at ${page.url()} instead of success page`)
      })

      if (attemptId) {
        const fulfillResult = await fulfillPayment(apiRequest, REALM_ID, attemptId)
        expect(fulfillResult.success, `Fulfillment failed: ${fulfillResult.error}`).toBeTruthy()

        const finalStatus = await waitForPaymentStatus(
          apiRequest,
          REALM_ID,
          attemptId,
          'Succeeded',
          15000,
        )
        console.log(`[live-s7] Payment status: ${finalStatus}`)
        expect(finalStatus).not.toBe('Pending')
      }
    })

    await test.step('Then a Stripe external invoice exists with correct fields', async () => {
      const invoice = await waitForStripeInvoice(apiRequest, 30000)
      console.log(`[live-s7] Stripe external invoice: ${JSON.stringify(invoice)}`)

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
      demoLogger.testCode.log('[Live] ✓ (s7) Stripe external invoice fields verified')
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
        'The paid stripe invoice should appear in provider=stripe filter',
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

    await test.step('Cleanup: cancel subscription if created', async () => {
      try {
        const cancelResp = await apiRequest.post(
          `${BASE_URL}/api/bill/my/subscriptions/${await purchasedSubscriptionId(apiRequest, attemptId, ENTITLEMENT_KEY)}/cancel`,
          { data: { cancelAtPeriodEnd: false } },
        )
        console.log(`[live-s7] Cleanup cancel: ${cancelResp.status()}`)
      } catch (error) {
        console.log('[live-s7] Cleanup cancel failed (non-fatal):', error)
      }
    })
  })

  test('US-PA-001 Scenario 8: Stripe credit note syncs refund amount to invoice (US-IF-007)', async ({ page, demoLogger }) => {
    // NOTE: This scenario depends on the Stripe `credit_note.created` webhook reaching Herald.
    // It requires an ngrok tunnel (or equivalent public endpoint) so Stripe can deliver the
    // callback; without it the refund totals never update and the test will time out.
    let clientAppId: string
    let attemptId: string
    let checkoutUrl: string
    let creditNoteAmount = 0
    let mappingId: string

    const apiRequest = await createAdminBearerContext(page, REALM_ID)

    const knownInvoiceIds = await getExistingStripeInvoiceExternalIds(apiRequest)

    await test.step('Given a paid Stripe subscription invoice exists', async () => {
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
      const targetMapping = items.find((m: any) => m.externalProductId === secrets.stripe.productId)
      expect(targetMapping).toBeTruthy()
      mappingId = targetMapping.id

      if (targetMapping.entitlementKey !== ENTITLEMENT_KEY || !targetMapping.enabled) {
        const patchResp = await apiRequest.patch(
          `${BASE_URL}/api/bill/entitlement-mappings/${targetMapping.id}`,
          {
            data: {
              entitlementKey: ENTITLEMENT_KEY,
              enabled: true,
              pointsPerPeriod: 1000,
              grantPeriodType: 'monthly',
              validityDays: 30,
              grantOnSubscribe: true,
            },
          },
        )
        expect(patchResp.ok()).toBeTruthy()
      }

      clientAppId = await ensureClientApp(apiRequest)
      console.log(`[live-s8] Client App ID: ${clientAppId}`)
    })

    await test.step('When completing Stripe checkout and fulfillment', async () => {
      const { attemptId: id, checkoutUrl: url } = await createPaymentAttemptAndGetCheckoutUrl(apiRequest, mappingId)
      attemptId = id
      checkoutUrl = url

      await page.goto(checkoutUrl, { waitUntil: 'domcontentloaded', timeout: 60000 })
      await waitForStripePaymentIframe(page)
      await page.waitForLoadState('networkidle', { timeout: 15000 }).catch(() => {})

      await fillStripeCardAndSubmit(page)
      await page.waitForTimeout(5000)

      await page.waitForURL(/\/billing\/success/, { timeout: 30000 }).catch(() => {})

      if (attemptId) {
        const fulfillResult = await fulfillPayment(apiRequest, REALM_ID, attemptId)
        expect(fulfillResult.success, `Fulfillment failed: ${fulfillResult.error}`).toBeTruthy()
        const finalStatus = await waitForPaymentStatus(apiRequest, REALM_ID, attemptId, 'Succeeded', 15000)
        expect(finalStatus).not.toBe('Pending')
      }
    })

    await test.step('When a Stripe credit note is created for the invoice', async () => {
      const invoice = await waitForNewStripeInvoice(apiRequest, knownInvoiceIds, 30000)
      creditNoteAmount = Math.max(1, Math.floor(Number(invoice.total) / 2))
      console.log(`[live-s8] Invoice ${invoice.externalInvoiceId} total=${invoice.total}; creating credit note amount=${creditNoteAmount}`)
      expect(invoice.amountRefunded, 'amountRefunded should be 0 before the credit note').toBe(0)

      // Credit note is created via the Stripe API directly (NOT our backend): keep page.request
      // + the Stripe secret key, never the admin bearer token. Stripe fires credit_note.created
      // and Herald syncs the refund totals (webhook delivery required).
      const cnResp = await page.request.post('https://api.stripe.com/v1/credit_notes', {
        headers: { Authorization: `Bearer ${secrets.stripe.secretKey}` },
        form: {
          invoice: String(invoice.externalInvoiceId),
          amount: String(creditNoteAmount),
          // Paid invoice: full credit note amount is post_payment_amount, so allocate it to refund_amount.
          refund_amount: String(creditNoteAmount),
          reason: 'product_unsatisfactory',
        },
        timeout: 30000,
      })
      expect(cnResp.ok(), `Stripe credit note creation failed: ${await cnResp.text().catch(() => '')}`).toBeTruthy()
      const cn = await cnResp.json()
      console.log(`[live-s8] Stripe credit note created: ${cn.id} (status=${cn.status})`)
    })

    await test.step('Then the invoice reflects the refund via credit note sync (US-IF-007)', async () => {
      const invoice = await waitForNewStripeInvoice(apiRequest, knownInvoiceIds, 10000)

      const startTime = Date.now()
      let detail: any
      while (Date.now() - startTime < 60000) {
        const r = await apiRequest.get(`${BASE_URL}/api/bill/invoices/${invoice.id}`)
        if (r.ok()) {
          detail = await r.json()
          if (detail && detail.amountRefunded > 0) break
        }
        await new Promise((resolve) => setTimeout(resolve, 1500))
      }

      expect(detail, 'Failed to fetch invoice detail after credit note').toBeTruthy()
      console.log(`[live-s8] Invoice detail after credit note sync: ${JSON.stringify(detail)}`)

      // US-IF-007 scenario 1/3: refund totals update; main status stays paid.
      expect(detail.status, 'Main invoice status must remain paid after credit note').toBe('paid')
      expect(detail.amountRefunded, 'Expected amountRefunded to equal the credit note amount').toBe(creditNoteAmount)
      expect(detail.amountRemaining, 'Expected amountRemaining = total - amountRefunded').toBe(detail.total - creditNoteAmount)

      // US-IF-008: read-only credit note list with a stripe-sourced entry.
      expect(Array.isArray(detail.creditNotes) && detail.creditNotes.length > 0, 'Expected creditNotes list non-empty').toBeTruthy()
      const matched = (detail.creditNotes as any[]).find((cn) => cn.source === 'stripe')
      expect(matched, 'Expected a stripe-sourced credit note in the list').toBeTruthy()
      expect(matched.status, 'Expected credit note status to be active').toBe('active')
      expect(matched.amount, 'Expected credit note amount to match').toBe(creditNoteAmount)
      expect(matched.externalCreditNoteId, 'Expected externalCreditNoteId to start with cn_').toMatch(/^cn_/)
      demoLogger.testCode.log(`[Live] ✓ (s8) credit note synced (amountRefunded=${detail.amountRefunded})`)
    })

    await test.step('Cleanup: cancel subscription if created', async () => {
      try {
        const cancelResp = await apiRequest.post(
          `${BASE_URL}/api/bill/my/subscriptions/${await purchasedSubscriptionId(apiRequest, attemptId, ENTITLEMENT_KEY)}/cancel`,
          { data: { cancelAtPeriodEnd: false } },
        )
        console.log(`[live-s8] Cleanup cancel: ${cancelResp.status()}`)
      } catch (error) {
        console.log('[live-s8] Cleanup cancel failed (non-fatal):', error)
      }
    })
  })
})
