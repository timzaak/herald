// US-PM-001 / US-PM-002 / US-PM-003
// STEP 0: Creem's first renewal (with herald_user_id) bootstraps the subscription via sync_creem_subscription;
// Stripe renewals require a pre-existing subscription, established by a signed checkout.session.completed first.

import { randomUUID } from 'crypto'
import { test, cleanupTestData, expect } from '../fixtures/demo-page.fixtures'
import { verifyTestEnvironment } from '../helpers/environment-setup'
import { createBearerApiContext, DEMO_ADMIN, REALM_ADMINS } from '../helpers/auth'
import { seedCreemConfig, seedStripeConfig } from '../secrets/realm-seed'
import { secrets, hasStripePayment, hasCreemPayment } from '../secrets/env'
import { ensureMultiPriceCatalog } from '../helpers/billing/resolve-mappings'
import {
  deliverCreemRenewalWebhook,
  deliverStripeRenewalWebhook,
  signStripeWebhook,
  WEBHOOK_ROUTES,
  type CreemSubscriptionPaidRenewalPayload,
  type StripeInvoicePaymentSucceededPayload,
} from '../helpers/billing/webhook-renewal-simulation'
import {
  makeCreemRenewalScenario,
  makeStripeRenewalScenario,
} from '../fixtures/webhook-renewal-events'
import { navigateToInvoiceAdminPage } from './helpers/invoice-helpers'

const BASE_URL = process.env.BASE_URL || 'http://localhost:3000'

// realm-001 is the only seeded realm with both Creem and Stripe mappings (webhook resolution needs the match).
const REALM_ID = 'realm-001'

// Real Stripe product/price ids resolved lazily on first Stripe setup.
let STRIPE_RENEWAL_PRODUCT_ID = ''
let STRIPE_RENEWAL_PRICE_ID = ''

/** Polling cap (ms) for backend write propagation after a webhook delivery. */
const WRITE_PROPAGATION_TIMEOUT = 12_000


interface InvoiceApiResponse {
  total: number
  page: number
  pageSize: number
  data: InvoiceRow[]
}

interface InvoiceRow {
  id: string
  invoiceNumber: string
  source: string
  subscriptionId: string | null
  paymentAttemptId: string | null
  status: string
  provider: string
  paymentProvider: string | null
  externalInvoiceId: string | null
  total: number
  currency: string
}

interface AttributionAnomaliesResponse {
  unattributedInvoices: InvoiceRow[]
  paymentsWithoutInvoice: Array<{
    paymentAttemptId: string
    provider: string
    targetType: string
    amount: number
    currency: string
  }>
}

// Unique per-run event ids: the backend dedups by payment_event.external_event_id and must not collapse distinct deliveries.

const RUN_TAG = `${Date.now().toString(36)}-${process.pid.toString(36)}`
function nextCheckoutEventId(): string {
  return `evt_checkout_demo_${randomUUID()}`
}

test.describe('[Billing][Payment-Invoice-Mapping] Simulated renewal — US-PM-001/002/003', () => {
  let testStartTime: number

  test.beforeEach(async ({ page, demoLogger }) => {
    // Live dependency: at least one provider's credentials must be configured.
    test.skip(
      !hasStripePayment() && !hasCreemPayment(),
      'Stripe or Creem credentials required (live test)',
    )
    testStartTime = Date.now()
    await verifyTestEnvironment(page, {
      requiredRealms: [DEMO_ADMIN.realmId, REALM_ID],
      requiredUsers: [DEMO_ADMIN.email, REALM_ADMINS[REALM_ID].email],
    })
    await demoLogger.testCode.log(
      `Environment verified (target realm=${REALM_ID} hosts Creem+Stripe mappings)`,
    )
  })

  test.afterEach(async ({ page, demoLogger }) => {
    await cleanupTestData(page, REALM_ID, {
      keepUsers: [DEMO_ADMIN.email, REALM_ADMINS[REALM_ID].email],
      timestamp: testStartTime,
    })
    await demoLogger.testCode.log('Test data cleanup requested (webhook secret not deleted)')
  })

  test('Creem multi-period renewal', async ({ loginPage, demoLogger }) => {
    const { adminUserId, creemProductId, apiContext } =
      await setupRealmAndEstablishCreemSubscription(loginPage, demoLogger)
    try {
      const cycles = [
        makeCreemRenewalScenario(creemProductId, { amount: 1000 }),
        makeCreemRenewalScenario(creemProductId, { amount: 1500 }),
        makeCreemRenewalScenario(creemProductId, { amount: 2000 }),
      ]

      await test.step('When: deliver 3 distinct Creem renewal events (different tran_)', async () => {
        for (const c of cycles) {
          const res = await deliverCreemRenewal(apiContext, REALM_ID, c.payload, adminUserId)
          expect(res.ok, `Creem renewal delivery failed: ${res.status} ${res.body}`).toBe(true)
        }
      })

      await test.step('Then: each tran_ has exactly one Paid Creem invoice with non-null attribution', async () => {
        for (const c of cycles) {
          const invoice = await waitForInvoiceByExternalId(
            apiContext,
            REALM_ID,
            c.expectedExternalInvoiceId,
            'creem',
          )
          expect(
            invoice,
            `invoice for tran_=${c.expectedExternalInvoiceId} must exist`,
          ).not.toBeNull()
          expect(invoice!.status).toBe('paid')
          expect(invoice!.provider).toBe('creem')
          expect(invoice!.externalInvoiceId).toBe(c.expectedExternalInvoiceId)
          expect(invoice!.subscriptionId, 'subscriptionId must be non-null').not.toBeNull()
          expect(invoice!.paymentAttemptId, 'paymentAttemptId must be non-null').not.toBeNull()
        }
      })

      await test.step('And: each renewal produces a distinct succeeded attempt id (no collapse)', async () => {
        const attemptIds = new Set<string>()
        for (const c of cycles) {
          const inv = await waitForInvoiceByExternalId(
            apiContext,
            REALM_ID,
            c.expectedExternalInvoiceId,
            'creem',
          )
          attemptIds.add(inv!.paymentAttemptId!)
        }
        expect(attemptIds.size, '3 distinct tran_ must yield 3 distinct payment_attempt ids').toBe(
          cycles.length,
        )
      })

      await demoLogger.testCode.log(
        `Creem multi-period renewal verified: ${cycles.length} cycles → ${cycles.length} attempts + invoices`,
      )
    } finally {
      await apiContext.dispose()
    }
  })

  test('Creem same tran_ idempotent', async ({ loginPage, demoLogger }) => {
    const { adminUserId, creemProductId, apiContext } =
      await setupRealmAndEstablishCreemSubscription(loginPage, demoLogger)
    try {
      const scenario = makeCreemRenewalScenario(creemProductId, {
        amount: 1200,
      })

      await test.step('When: deliver the same Creem renewal event twice', async () => {
        const r1 = await deliverCreemRenewal(apiContext, REALM_ID, scenario.payload, adminUserId)
        expect(r1.ok, `first delivery failed: ${r1.status}`).toBe(true)
        const r2 = await deliverCreemRenewal(apiContext, REALM_ID, scenario.payload, adminUserId)
        // Same event id re-delivery is deduped at the payment_event layer -> 200, no duplicate write.
        expect(r2.status, 'repeat delivery must be accepted (idempotent)').toBe(200)
      })

      let attemptIdAfterFirst: string | null = null
      await test.step('Then: exactly one invoice row exists for the tran_', async () => {
        const invoice = await waitForInvoiceByExternalId(
          apiContext,
          REALM_ID,
          scenario.expectedExternalInvoiceId,
          'creem',
        )
        expect(invoice, 'invoice must exist after renewal').not.toBeNull()
        attemptIdAfterFirst = invoice!.paymentAttemptId
        expect(attemptIdAfterFirst, 'attempt id must be present').not.toBeNull()

        const count = await countInvoicesByExternalId(
          apiContext,
          REALM_ID,
          scenario.expectedExternalInvoiceId,
        )
        expect(count, 'idempotent re-delivery must not duplicate the invoice row').toBe(1)
      })

      await test.step('And: the attributed payment_attempt id is unchanged after re-delivery', async () => {
        const invoice = await getInvoiceByExternalId(
          apiContext,
          REALM_ID,
          scenario.expectedExternalInvoiceId,
          'creem',
        )
        expect(invoice!.paymentAttemptId).toBe(attemptIdAfterFirst)
      })

      await demoLogger.testCode.log(
        'Creem same-tran_ idempotency verified (1 invoice, stable attempt)',
      )
    } finally {
      await apiContext.dispose()
    }
  })

  test('Stripe renewal aligned with Creem', async ({ loginPage, demoLogger }) => {
    const { adminUserId, clientAppId, apiContext } = await setupRealmAndEstablishStripeSubscription(
      loginPage,
      demoLogger,
    )
    try {
      const stripeSubId = `sub_stripe_demo_${RUN_TAG}_${randomUUID().slice(0, 8)}`
      await test.step('Given: a renewable Stripe subscription exists (checkout.session.completed)', async () => {
        const result = await establishStripeSubscription(
          apiContext,
          REALM_ID,
          adminUserId,
          stripeSubId,
          clientAppId,
        )
        expect(
          result.ok,
          `Stripe subscription establishment failed: ${result.status} ${result.body}`,
        ).toBe(true)
      })

      const scenario = makeStripeRenewalScenario({ amount: 2500 })
      // Pin to the established subscription — Stripe renewal requires a pre-existing row.
      ;(scenario.payload.data.object as Record<string, unknown>).subscription = stripeSubId
      // Keep expected ids consistent with the pinned sub_, or they'd reference the factory's discarded random sub_.
      scenario.expectedSubscriptionId = stripeSubId
      scenario.expectedProviderReference = `stripe_renewal:${stripeSubId}:${scenario.expectedExternalInvoiceId}`

      await test.step('When: deliver a Stripe invoice.payment_succeeded renewal', async () => {
        const res = await deliverStripeRenewal(apiContext, REALM_ID, scenario.payload, adminUserId)
        expect(res.ok, `Stripe renewal delivery failed: ${res.status} ${res.body}`).toBe(true)
      })

      await test.step('Then: one Paid Stripe invoice exists for the in_ with non-null attribution', async () => {
        const invoice = await waitForInvoiceByExternalId(
          apiContext,
          REALM_ID,
          scenario.expectedExternalInvoiceId,
          'stripe',
        )
        expect(
          invoice,
          `invoice for in_=${scenario.expectedExternalInvoiceId} must exist`,
        ).not.toBeNull()
        expect(invoice!.status).toBe('paid')
        expect(invoice!.provider).toBe('stripe')
        expect(invoice!.externalInvoiceId).toBe(scenario.expectedExternalInvoiceId)
        expect(invoice!.subscriptionId, 'subscriptionId must be non-null').not.toBeNull()
        expect(invoice!.paymentAttemptId, 'paymentAttemptId must be non-null').not.toBeNull()
      })

      await demoLogger.testCode.log('Stripe renewal coverage aligned with Creem verified')
    } finally {
      await apiContext.dispose()
    }
  })

  test('Stripe same in_ idempotent', async ({ loginPage, demoLogger }) => {
    const { adminUserId, clientAppId, apiContext } = await setupRealmAndEstablishStripeSubscription(
      loginPage,
      demoLogger,
    )
    try {
      const stripeSubId = `sub_stripe_demo_${RUN_TAG}_${randomUUID().slice(0, 8)}`
      const establishment = await establishStripeSubscription(
        apiContext,
        REALM_ID,
        adminUserId,
        stripeSubId,
        clientAppId,
      )
      expect(
        establishment.ok,
        `Stripe subscription establishment failed: ${establishment.status} ${establishment.body}`,
      ).toBe(true)

      const scenario = makeStripeRenewalScenario({ amount: 1800 })
      ;(scenario.payload.data.object as Record<string, unknown>).subscription = stripeSubId

      let attemptIdAfterFirst: string | null = null
      await test.step('When: deliver the same Stripe renewal event twice', async () => {
        const r1 = await deliverStripeRenewal(apiContext, REALM_ID, scenario.payload, adminUserId)
        expect(r1.ok, `first delivery failed: ${r1.status}`).toBe(true)
        const r2 = await deliverStripeRenewal(apiContext, REALM_ID, scenario.payload, adminUserId)
        expect(r2.status, 'repeat delivery must be accepted (idempotent)').toBe(200)
      })

      await test.step('Then: exactly one invoice row exists for the in_', async () => {
        const invoice = await waitForInvoiceByExternalId(
          apiContext,
          REALM_ID,
          scenario.expectedExternalInvoiceId,
          'stripe',
        )
        expect(invoice, 'invoice must exist after renewal').not.toBeNull()
        attemptIdAfterFirst = invoice!.paymentAttemptId
        expect(attemptIdAfterFirst, 'attempt id must be present').not.toBeNull()
        const count = await countInvoicesByExternalId(
          apiContext,
          REALM_ID,
          scenario.expectedExternalInvoiceId,
        )
        expect(count, 'idempotent re-delivery must not duplicate the invoice row').toBe(1)
      })

      await test.step('And: attribution is NOT nullified by the re-upsert (COALESCE verified)', async () => {
        const invoice = await getInvoiceByExternalId(
          apiContext,
          REALM_ID,
          scenario.expectedExternalInvoiceId,
          'stripe',
        )
        expect(invoice!.paymentAttemptId, 'COALESCE must preserve paymentAttemptId').toBe(
          attemptIdAfterFirst,
        )
        expect(invoice!.subscriptionId, 'COALESCE must preserve subscriptionId').not.toBeNull()
      })

      await demoLogger.testCode.log('Stripe same-in_ idempotency + COALESCE preservation verified')
    } finally {
      await apiContext.dispose()
    }
  })

  test('Zero-amount period skipped', async ({ loginPage, demoLogger }) => {
    const { adminUserId, creemProductId, apiContext } =
      await setupRealmAndEstablishCreemSubscription(loginPage, demoLogger)
    try {
      // The factory builder throws on amount<=0 by design; mutate the built payload to reach the backend skip branch.
      const zeroScenario = makeCreemRenewalScenario(creemProductId, {
        amount: 100,
      })
      ;(zeroScenario.payload.object as Record<string, unknown>).amount = 0
      const zeroTran = zeroScenario.expectedExternalInvoiceId

      await test.step('When: deliver a Creem renewal with amount=0', async () => {
        const res = await deliverCreemRenewal(
          apiContext,
          REALM_ID,
          zeroScenario.payload,
          adminUserId,
        )
        expect(res.ok, `zero-amount delivery unexpectedly failed: ${res.status} ${res.body}`).toBe(
          true,
        )
      })

      await test.step('Then: NO invoice row exists for the zero-amount tran_', async () => {
        const invoice = await getInvoiceByExternalId(apiContext, REALM_ID, zeroTran, 'creem')
        expect(invoice, 'zero-amount cycle must NOT produce an invoice').toBeNull()
      })

      await demoLogger.testCode.log('Zero-amount period skip verified (no invoice written)')
    } finally {
      await apiContext.dispose()
    }
  })

  // P0 first/renewal de-dup guard: attempt_id in metadata routes to the first-period branch, never the renewal write.
  test('First-period attempt_id not duplicated', async ({ loginPage, demoLogger }) => {
    const { adminUserId, creemProductId, apiContext } =
      await setupRealmAndEstablishCreemSubscription(loginPage, demoLogger)
    try {
      // Backend reads only the camelCase attemptId metadata key (snake_case ignored) — that is what routes this to
      // the first-period branch.
      const scenario = makeCreemRenewalScenario(creemProductId, {
        amount: 3000,
      })
      const fakeAttemptId = randomUUID()
      ;(scenario.payload.object as Record<string, unknown>).metadata = {
        attemptId: fakeAttemptId,
        herald_attempt_id: fakeAttemptId,
        attempt_id: fakeAttemptId,
      }

      await test.step('When: deliver a Creem subscription.paid WITH attempt_id (first-period)', async () => {
        const res = await deliverCreemRenewal(apiContext, REALM_ID, scenario.payload, adminUserId)
        // Synthetic attemptId has no payment_attempt row, so the first-period branch 404s — accepted as proof that
        // branch was taken; the load-bearing assertion is the absence of a renewal invoice below.
        expect(
          res.status === 200 || res.status === 404,
          `first-period delivery should hit the attempt branch (200 ok, or 404 for ` +
            `a synthetic attemptId); got ${res.status} ${res.body}`,
        ).toBe(true)
      })

      await test.step('Then: NO tran_-keyed renewal invoice was written', async () => {
        const invoice = await getInvoiceByExternalId(
          apiContext,
          REALM_ID,
          scenario.expectedExternalInvoiceId,
          'creem',
        )
        expect(
          invoice,
          'first-period (attempt_id) event must NOT produce a tran_-keyed renewal invoice',
        ).toBeNull()
      })

      await demoLogger.testCode.log('First-period attempt_id de-dup verified (no renewal invoice)')
    } finally {
      await apiContext.dispose()
    }
  })

  test('Unattributed invoice discoverable', async ({ page, loginPage, demoLogger }) => {
    // Omitting `subscription` routes the event to the one-time branch -> upsert with NULL attribution (the fixture).
    await loginPage.loginAsAdmin(
      REALM_ADMINS[REALM_ID].email,
      REALM_ADMINS[REALM_ID].password,
      REALM_ID,
    )
    const apiContext = await createBearerApiContext(loginPage.getAccessToken())
    try {
      await seedStripeWebhookConfig(apiContext)

      const oneTime = makeStripeRenewalScenario({ amount: 900 })
      delete (oneTime.payload.data.object as Record<string, unknown>).subscription

      let unattributedInvoiceId: string | null = null
      await test.step('Given: an externally-synced invoice with NULL attribution exists', async () => {
        const res = await deliverStripeRenewalWebhook(apiContext, REALM_ID, oneTime.payload)
        expect(res.ok, `one-time invoice delivery failed: ${res.status} ${res.body}`).toBe(true)
        const inv = await waitForInvoiceByExternalId(
          apiContext,
          REALM_ID,
          oneTime.expectedExternalInvoiceId,
          'stripe',
        )
        expect(inv, 'one-time invoice must be written').not.toBeNull()
        expect(inv!.subscriptionId).toBeNull()
        expect(inv!.paymentAttemptId).toBeNull()
        unattributedInvoiceId = inv!.id
      })

      await test.step('Then: GET /invoices?attribution=missing returns the invoice', async () => {
        const missing = await listInvoices(apiContext, REALM_ID, {
          attribution: 'missing',
        })
        const ids = missing.data.map((i) => i.id)
        expect(ids, 'attribution=missing filter must include the unattributed invoice').toContain(
          unattributedInvoiceId,
        )
      })

      await test.step('And: GET /invoice-attribution/anomalies lists it under unattributed_invoices', async () => {
        const anomalies = await getAttributionAnomalies(apiContext, REALM_ID)
        const ids = anomalies.unattributedInvoices.map((i) => i.id)
        expect(ids, 'anomalies.unattributed_invoices must include the target invoice').toContain(
          unattributedInvoiceId,
        )
      })

      await test.step('And: admin UI renders the unattributed badge + missing filter narrows to it', async () => {
        await loginPage.loginAsAdmin(
          REALM_ADMINS[REALM_ID].email,
          REALM_ADMINS[REALM_ID].password,
          REALM_ID,
        )
        await navigateToInvoiceAdminPage(page, REALM_ID)

        await page.getByTestId('invoice-attribution-filter').click()
        await page.getByRole('option', { name: /unattributed/i }).click()
        await page.waitForLoadState('networkidle')

        const badge = page.getByTestId(`invoice-unattributed-badge-${unattributedInvoiceId}`)
        await expect(
          badge,
          'unattributed badge must render for the missing-filtered row',
        ).toBeVisible({
          timeout: 10_000,
        })
      })

      await demoLogger.testCode.log(
        `Unattributed invoice ${unattributedInvoiceId} discoverable via API + admin UI`,
      )
    } finally {
      await apiContext.dispose()
    }
  })

  test('Invoice detail attribution block', async ({ page, loginPage, demoLogger }) => {
    const { adminUserId, creemProductId, apiContext } =
      await setupRealmAndEstablishCreemSubscription(loginPage, demoLogger)
    try {
      const scenario = makeCreemRenewalScenario(creemProductId, {
        amount: 2200,
      })
      let attributedInvoiceId: string | null = null

      await test.step('Given: a Creem renewal invoice with non-null attribution exists', async () => {
        const res = await deliverCreemRenewal(apiContext, REALM_ID, scenario.payload, adminUserId)
        expect(res.ok, `renewal delivery failed: ${res.status}`).toBe(true)
        const inv = await waitForInvoiceByExternalId(
          apiContext,
          REALM_ID,
          scenario.expectedExternalInvoiceId,
          'creem',
        )
        expect(inv, 'renewal invoice must be written').not.toBeNull()
        expect(
          inv!.subscriptionId,
          'renewal invoice must carry subscription attribution',
        ).not.toBeNull()
        expect(
          inv!.paymentAttemptId,
          'renewal invoice must carry attempt attribution',
        ).not.toBeNull()
        attributedInvoiceId = inv!.id
      })

      await test.step('When: admin opens the invoice detail dialog', async () => {
        await loginPage.loginAsAdmin(
          REALM_ADMINS[REALM_ID].email,
          REALM_ADMINS[REALM_ID].password,
          REALM_ID,
        )
        await navigateToInvoiceAdminPage(page, REALM_ID)

        // Rows render invoiceNumber, not the UUID, so hasText(id) never matches; the actions-menu testid is the
        // stable per-row anchor.
        const actionsMenu = page.getByTestId(`invoice-actions-menu-${attributedInvoiceId}`)
        await expect(actionsMenu, 'attributed invoice row must be visible in the list').toBeVisible(
          {
            timeout: 15_000,
          },
        )
        await actionsMenu.click()
        await page
          .getByRole('menuitem', { name: /^View$/ })
          .first()
          .click()
        await expect(page.getByTestId('invoice-detail-dialog')).toBeVisible({
          timeout: 10_000,
        })
      })

      await test.step('Then: the attribution section + subscription link + attempt span render', async () => {
        await expect(
          page.getByTestId('invoice-attribution-section'),
          'attribution section must render for an attributed invoice',
        ).toBeVisible({ timeout: 10_000 })

        const subLink = page.getByTestId('invoice-attribution-subscription-link')
        await expect(subLink, 'subscription link must render').toBeVisible()
        await expect(subLink).toHaveAttribute('href', new RegExp(`/manage/billing/subscriptions`))

        const attemptSpan = page.getByTestId('invoice-attribution-payment-attempt')
        await expect(attemptSpan, 'payment-attempt span must render').toBeVisible()
        const attemptText = (await attemptSpan.textContent())?.trim() ?? ''
        expect(
          attemptText.length,
          'payment-attempt span must show a non-empty UUID',
        ).toBeGreaterThan(8)
      })

      await test.step('Cleanup: close the detail dialog', async () => {
        await page.keyboard.press('Escape')
        await expect(page.getByTestId('invoice-detail-dialog')).toBeHidden({
          timeout: 5_000,
        })
      })

      await demoLogger.testCode.log(
        `Invoice detail attribution block verified for invoice ${attributedInvoiceId}`,
      )
    } finally {
      await apiContext.dispose()
    }
  })
})

// No pre-delivery here: each scenario's first deliverCreemRenewal bootstraps + renews in one shot (see STEP 0),
// keeping the subscription anchor unique per scenario.
async function setupRealmAndEstablishCreemSubscription(
  loginPage: import('../pages/login-page').LoginPage,
  demoLogger: import('playwright-unified-logger').UnifiedLogger,
): Promise<{
  adminUserId: string
  creemProductId: string
  apiContext: import('@playwright/test').APIRequestContext
}> {
  const adminUserId = await loginPage.loginAsAdmin(
    REALM_ADMINS[REALM_ID].email,
    REALM_ADMINS[REALM_ID].password,
    REALM_ID,
  )
  const apiContext = await createBearerApiContext(loginPage.getAccessToken())
  try {
    await seedCreemWebhookConfig(apiContext)
    await syncCreemCatalog(apiContext)
    const creemProductId = await discoverCreemProductId(apiContext)
    await demoLogger.testCode.log(
      `Creem realm ready (admin=${adminUserId}, product=${creemProductId})`,
    )
    return { adminUserId, creemProductId, apiContext }
  } catch (error) {
    await apiContext.dispose()
    throw error
  }
}

async function syncCreemCatalog(
  request: import('@playwright/test').APIRequestContext,
): Promise<void> {
  const resp = await request.post(`${BASE_URL}/api/bill/entitlement-mappings/sync`, {
    data: { paymentProvider: 'creem' },
  })
  if (!resp.ok()) {
    throw new Error(
      `Creem provider sync failed: ${resp.status()} ${await resp.text().catch(() => '')}`,
    )
  }
}

async function setupRealmAndEstablishStripeSubscription(
  loginPage: import('../pages/login-page').LoginPage,
  demoLogger: import('playwright-unified-logger').UnifiedLogger,
): Promise<{
  adminUserId: string
  clientAppId: string
  apiContext: import('@playwright/test').APIRequestContext
}> {
  const adminUserId = await loginPage.loginAsAdmin(
    REALM_ADMINS[REALM_ID].email,
    REALM_ADMINS[REALM_ID].password,
    REALM_ID,
  )
  const apiContext = await createBearerApiContext(loginPage.getAccessToken())
  try {
    await seedStripeWebhookConfig(apiContext)
    // Sync pulls the product into Herald so the renewal resolver can match (realm, provider, product, price).
    if (!STRIPE_RENEWAL_PRODUCT_ID) {
      const catalog = await ensureMultiPriceCatalog(apiContext, {
        baseUrl: BASE_URL,
        realmId: REALM_ID,
        stripeSecretKey: secrets.stripe.secretKey!,
        stripePublishableKey: secrets.stripe.publishableKey!,
        stripeWebhookSecret: secrets.stripe.webhookSecret!,
      })
      STRIPE_RENEWAL_PRODUCT_ID = catalog.product.productId
      STRIPE_RENEWAL_PRICE_ID = catalog.product.monthlyPriceId
    }
    const clientAppId = await discoverClientAppId(apiContext)
    await demoLogger.testCode.log(
      `Stripe realm ready (admin=${adminUserId}, clientApp=${clientAppId}, ` +
        `product=${STRIPE_RENEWAL_PRODUCT_ID}, price=${STRIPE_RENEWAL_PRICE_ID})`,
    )
    return { adminUserId, clientAppId, apiContext }
  } catch (error) {
    await apiContext.dispose()
    throw error
  }
}

// Injects only metadata (herald_user_id/userId); the factory's event id is left untouched so re-delivery of the
// same payload exercises payment_event-level idempotency.
async function deliverCreemRenewal(
  request: import('@playwright/test').APIRequestContext,
  realmId: string,
  payload: CreemSubscriptionPaidRenewalPayload,
  adminUserId: string,
): Promise<{ ok: boolean; status: number; body: string }> {
  const augmented = {
    ...payload,
    object: {
      ...payload.object,
      metadata: {
        ...(payload.object.metadata as Record<string, unknown> | undefined),
        herald_user_id: adminUserId,
        userId: adminUserId,
      },
    },
  } as unknown as CreemSubscriptionPaidRenewalPayload
  const result = await deliverCreemRenewalWebhook(request, realmId, augmented)
  return { ok: result.ok, status: result.status, body: result.body }
}

// Backend requires herald_user_id/userId in data.object.metadata (400s otherwise); the one-time branch (no
// subscription) bypasses this wrapper since it needs no user.
async function deliverStripeRenewal(
  request: import('@playwright/test').APIRequestContext,
  realmId: string,
  payload: StripeInvoicePaymentSucceededPayload,
  adminUserId: string,
): Promise<{ ok: boolean; status: number; body: string }> {
  const augmented = {
    ...payload,
    data: {
      ...payload.data,
      object: {
        ...payload.data.object,
        metadata: {
          ...(payload.data.object.metadata as Record<string, unknown> | undefined),
          herald_user_id: adminUserId,
          userId: adminUserId,
        },
      },
    },
  } as unknown as StripeInvoicePaymentSucceededPayload
  const result = await deliverStripeRenewalWebhook(request, realmId, augmented)
  return { ok: result.ok, status: result.status, body: result.body }
}

async function establishStripeSubscription(
  request: import('@playwright/test').APIRequestContext,
  realmId: string,
  adminUserId: string,
  stripeSubscriptionId: string,
  clientAppId: string,
): Promise<{ ok: boolean; status: number; body: string }> {
  const checkoutEvent = {
    id: nextCheckoutEventId(),
    type: 'checkout.session.completed',
    data: {
      object: {
        id: `cs_test_${RUN_TAG}_${randomUUID().slice(0, 8)}`,
        object: 'checkout.session',
        mode: 'subscription',
        payment_status: 'paid',
        status: 'complete',
        subscription: stripeSubscriptionId,
        // No attemptId metadata -> the subscription-checkout branch (not fulfill-via-attempt); herald_client_app_id is
        // required by parse_checkout_completed_payload — the handler 400s without it.
        metadata: {
          herald_user_id: adminUserId,
          userId: adminUserId,
          herald_client_app_id: clientAppId,
          clientAppId,
        },
        display_items: [
          {
            price: {
              id: STRIPE_RENEWAL_PRICE_ID,
              product: STRIPE_RENEWAL_PRODUCT_ID,
            },
          },
        ],
        created: Math.floor(Date.now() / 1000),
      },
    },
  }
  const rawBody = Buffer.from(JSON.stringify(checkoutEvent), 'utf8')
  const signature = signStripeWebhook(rawBody)
  const response = await request.post(`${BASE_URL}${WEBHOOK_ROUTES.stripe(realmId)}`, {
    headers: {
      'content-type': 'application/json',
      'stripe-signature': signature,
    },
    // Buffer keeps the body byte-exact — the signature is computed over these exact bytes.
    data: rawBody,
    timeout: 10_000,
  })
  const body = await response.text().catch(() => '')
  return { ok: response.ok(), status: response.status(), body }
}

async function seedCreemWebhookConfig(
  request: import('@playwright/test').APIRequestContext,
): Promise<void> {
  const webhookSecret = secrets.creem.webhookSecret
  const apiKey = secrets.creem.apiKey
  if (!webhookSecret || !apiKey) {
    throw new Error(
      'CREEM_API_KEY / CREEM_WEBHOOK_SECRET must be set in demo/.env.demo for the simulated renewal suite.',
    )
  }
  await seedCreemConfig(request, REALM_ID, { apiKey, webhookSecret })
}

async function seedStripeWebhookConfig(
  request: import('@playwright/test').APIRequestContext,
): Promise<void> {
  const webhookSecret = secrets.stripe.webhookSecret
  const publishableKey = secrets.stripe.publishableKey
  const secretKey = secrets.stripe.secretKey
  if (!webhookSecret || !publishableKey || !secretKey) {
    throw new Error(
      'STRIPE_PUBLISHABLE_KEY / STRIPE_SECRET_KEY / STRIPE_WEBHOOK_SECRET must be set in demo/.env.demo for the simulated renewal suite.',
    )
  }
  await seedStripeConfig(request, REALM_ID, {
    publishableKey,
    secretKey,
    webhookSecret,
  })
}

// herald_client_app_id is required by the checkout webhook and the seeded app's uuid changes per seed run,
// so resolve it live via the client-apps list.
async function discoverClientAppId(
  request: import('@playwright/test').APIRequestContext,
): Promise<string> {
  const resp = await request.get(`${BASE_URL}/api/client?page=0&pageSize=100`)
  if (!resp.ok()) {
    throw new Error(`Failed to list client apps in realm ${REALM_ID}: ${resp.status()}`)
  }
  const body = await resp.json()
  const rows: unknown[] = Array.isArray(body?.items)
    ? body.items
    : Array.isArray(body?.data)
      ? body.data
      : Array.isArray(body)
        ? body
        : []
  const seedApp = rows.find((r) => {
    const row = r as Record<string, unknown>
    return row?.clientId === 'points-demo-app' || row?.client_id === 'points-demo-app'
  }) as Record<string, unknown> | undefined
  const chosen =
    (seedApp as Record<string, unknown> | undefined) ??
    (rows.find((r) => (r as Record<string, unknown>)?.enabled !== false) as
      Record<string, unknown> | undefined) ??
    (rows[0] as Record<string, unknown> | undefined)
  const id = (chosen?.id as string | undefined) ?? (chosen?.clientAppId as string | undefined)
  if (typeof id === 'string' && id.length > 0) {
    return id
  }

  // The checkout handler only needs A valid client_app_id; create one when the seeded app is absent.
  const clientId = `renewal-demo-app-${RUN_TAG}`
  const createResp = await request.post(`${BASE_URL}/api/client`, {
    data: {
      clientId,
      name: 'Renewal Demo App',
      redirectUris: ['http://localhost:3000/callback'],
      enabled: true,
    },
    timeout: 10_000,
  })
  if (!createResp.ok()) {
    throw new Error(
      `No client app in realm ${REALM_ID} and create failed: ${createResp.status()} ${await createResp.text().catch(() => '')}`,
    )
  }
  const created = (await createResp.json()) as Record<string, unknown>
  const createdId =
    (created.id as string | undefined) ?? (created.clientAppId as string | undefined)
  if (typeof createdId !== 'string' || createdId.length === 0) {
    throw new Error(`Created client app response missing id: ${JSON.stringify(created)}`)
  }
  return createdId
}

// CREEM_PRODUCT_ID can drift between seed-time and .env.demo, so resolve via the mappings API.
async function discoverCreemProductId(
  request: import('@playwright/test').APIRequestContext,
): Promise<string> {
  const resp = await request.get(
    `${BASE_URL}/api/bill/entitlement-mappings?paymentProvider=creem`,
  )
  if (!resp.ok()) {
    throw new Error(
      `Failed to list Creem entitlement mappings in realm ${REALM_ID}: ${resp.status()}`,
    )
  }
  const body = await resp.json()
  const rows: unknown[] = Array.isArray(body?.items)
    ? body.items
    : Array.isArray(body?.data)
      ? body.data
      : Array.isArray(body)
        ? body
        : []
  const first = rows[0] as Record<string, unknown> | undefined
  const productId =
    (first?.externalProductId as string | undefined) ??
    (first?.external_product_id as string | undefined)
  if (typeof productId !== 'string' || productId.length === 0) {
    throw new Error(
      `No Creem entitlement mapping found in realm ${REALM_ID}. ` +
        'Ensure CREEM_PRODUCT_ID is set in demo/.env.demo and a Creem provider sync has been triggered.',
    )
  }
  return productId
}

async function listInvoices(
  request: import('@playwright/test').APIRequestContext,
  realmId: string,
  filters: Record<string, string>,
): Promise<InvoiceApiResponse> {
  // Renewal invoices accumulate in the shared demo realm (cleanupTestData won't remove them), so a single
  // page would miss the target once the table passes 100 rows.
  const pageSize = 100
  const base = { pageSize: String(pageSize), ...filters }
  const merged: InvoiceRow[] = []
  let total: number
  for (let page = 1; ; page += 1) {
    const qs = new URLSearchParams({ ...base, page: String(page) }).toString()
    const resp = await request.get(`${BASE_URL}/api/bill/invoices?${qs}`)
    if (!resp.ok()) {
      throw new Error(`listInvoices failed: ${resp.status()} ${await resp.text().catch(() => '')}`)
    }
    const body = (await resp.json()) as InvoiceApiResponse
    total = body.total
    merged.push(...body.data)
    if (body.data.length < pageSize || merged.length >= total) break
  }
  return { total, page: 1, pageSize, data: merged }
}

async function getInvoiceByExternalId(
  request: import('@playwright/test').APIRequestContext,
  realmId: string,
  externalInvoiceId: string,
  provider: 'creem' | 'stripe',
): Promise<InvoiceRow | null> {
  const all = await listInvoices(request, realmId, { provider })
  return (
    all.data.find((i) => i.externalInvoiceId === externalInvoiceId && i.provider === provider) ??
    null
  )
}

async function waitForInvoiceByExternalId(
  request: import('@playwright/test').APIRequestContext,
  realmId: string,
  externalInvoiceId: string,
  provider: 'creem' | 'stripe',
): Promise<InvoiceRow | null> {
  const deadline = Date.now() + WRITE_PROPAGATION_TIMEOUT
  while (Date.now() < deadline) {
    const inv = await getInvoiceByExternalId(request, realmId, externalInvoiceId, provider)
    if (inv) return inv
    await new Promise((r) => setTimeout(r, 300))
  }
  return null
}

async function countInvoicesByExternalId(
  request: import('@playwright/test').APIRequestContext,
  realmId: string,
  externalInvoiceId: string,
): Promise<number> {
  const all = await listInvoices(request, realmId, {})
  return all.data.filter((i) => i.externalInvoiceId === externalInvoiceId).length
}

async function getAttributionAnomalies(
  request: import('@playwright/test').APIRequestContext,
  realmId: string,
): Promise<AttributionAnomaliesResponse> {
  const resp = await request.get(`${BASE_URL}/api/bill/invoice-attribution/anomalies`)
  if (!resp.ok()) {
    throw new Error(
      `getAttributionAnomalies failed: ${resp.status()} ${await resp.text().catch(() => '')}`,
    )
  }
  return (await resp.json()) as AttributionAnomaliesResponse
}
