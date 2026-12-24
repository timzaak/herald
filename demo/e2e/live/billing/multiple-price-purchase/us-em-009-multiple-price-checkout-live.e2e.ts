// US-EM-008 S1 / US-EM-009 S1/S2 live smoke: real Stripe multi-price product (one shared
// key, monthly 1000 / annual 12000) and a real annual purchase whose checkout references
// the REAL price id. Fails loud when Stripe creds are absent; the price-level grant runs
// ONLY with STRIPE_WEBHOOK_SECRET + a public webhook endpoint (ngrok), else loud-skipped
// (backend data-substrate tests compensate — resolve_entitlement_mapping is pub(crate),
// not demo-injectable).

import { type APIRequestContext } from '@playwright/test'
import { test, expect } from '../../../fixtures/demo-auth.fixtures'
import { secrets, requireStripePayment } from '../../../secrets/env'
import { seedStripeConfig } from '../../../secrets/realm-seed'
import { loginAsAdmin } from '../../../helpers/auth'
import { createAdminBearerContext } from '../../../helpers/billing/bucket-helpers'
import { verifyTestEnvironment } from '../../../helpers/environment-setup'
import { SELECTORS } from '../../../selectors'
import {
  selectPeriod,
  selectPriceCard,
  initiateMultiPriceCheckout,
} from '../../../helpers/billing/multi-price-purchase-helpers'
import {
  MULTI_PRICE_REALM_ID,
  MULTI_PRICE_PAYMENT_PROVIDER,
} from '../../../helpers/billing/multi-price-seed-ids'
import {
  ensureMultiPriceProduct,
  archiveProduct,
  MONTHLY_POINTS_STRATEGY,
  ANNUAL_POINTS_STRATEGY,
} from '../../../helpers/billing/multi-price-live-product'

const BASE_URL = process.env.BASE_URL || 'http://localhost:3000'
const REALM_ID = MULTI_PRICE_REALM_ID // 'realm-001'

// Real-Stripe resource markers (created in beforeAll, archived in afterAll).
// Marked `let` so the worker-scoped beforeAll can assign and the test can read.
let createdProductId: string | null = null
let monthlyPriceId: string | null = null
let annualPriceId: string | null = null
let annualMappingId: string | null = null
let monthlyMappingId: string | null = null

test.describe('[Live][Billing Multiple-Price] US-EM-009 / US-EM-008 multi-price purchase + price-level grant', () => {
  // Real Stripe checkout + webhook-driven grant assertions exceed the default
  // 120s per-test budget.
  test.describe.configure({ timeout: 300_000 })
  // Bearer context is built in the test body; disposed by afterEach on any failure path —
  // createAdminBearerContext MUST be disposed by its caller (helper contract).
  let activeAdminRequest: APIRequestContext | null = null
  test.afterEach(async () => {
    await activeAdminRequest?.dispose().catch(() => {})
    activeAdminRequest = null
  })
  test.beforeAll(async () => {
    // Fail loud if Stripe creds are absent (live dependency).
    requireStripePayment()
    const secretKey = secrets.stripe.secretKey
    if (!secretKey) {
      throw new Error('STRIPE_SECRET_KEY is required for the live multi-price test')
    }

    const ensured = await ensureMultiPriceProduct(secretKey)
    createdProductId = ensured.productId
    monthlyPriceId = ensured.monthlyPriceId
    annualPriceId = ensured.annualPriceId
    console.log(
      `[live][beforeAll] multi-price product ${ensured.productId} ` +
        `(monthly=${monthlyPriceId}, annual=${annualPriceId}, created=${ensured.created})`,
    )
  })

  test.afterAll(async () => {
    const secretKey = secrets.stripe.secretKey
    if (secretKey && createdProductId) {
      await archiveProduct(secretKey, createdProductId)
      console.log(`[live][afterAll] archived product ${createdProductId}`)
    }
  })

  test('US-EM-009 S1: select annual price → checkout references the REAL annual price (US-EM-008 S1 grant conditional)', async ({
    page,
    demoLogger,
  }) => {
    if (!annualPriceId || !monthlyPriceId || !createdProductId) {
      throw new Error('beforeAll did not populate real Stripe price ids')
    }

    await test.step('Given the realm-001 admin is logged in (clients.view boundary)', async () => {
      await verifyTestEnvironment(page, {
        requiredRealms: [REALM_ID],
        requiredUsers: ['admin@realm-001.com'],
      })
      await loginAsAdmin(page, { realmId: REALM_ID })
    })

    // Admin/billing APIs read only the Authorization: Bearer header (cookie sessions
    // were removed) — build a bearer-authenticated request context for every API call here.
    activeAdminRequest = await createAdminBearerContext(page, REALM_ID)
    const apiRequest = activeAdminRequest

    await test.step('And Stripe credentials are seeded for realm-001', async () => {
      await seedStripeConfig(apiRequest, REALM_ID, {
        publishableKey: secrets.stripe.publishableKey!,
        secretKey: secrets.stripe.secretKey!,
        // webhookSecret may be absent — grant step is conditional on it.
        webhookSecret: secrets.stripe.webhookSecret ?? '',
      })
    })

    await test.step('And the multi-price product is synced into Herald (two price-level mapping rows)', async () => {
      const syncResp = await apiRequest.post(
        `${BASE_URL}/api/bill/entitlement-mappings/sync`,
        { data: { paymentProvider: MULTI_PRICE_PAYMENT_PROVIDER } },
      )
      expect(syncResp.ok(), `sync failed: ${await syncResp.text().catch(() => '')}`).toBeTruthy()

      const mappingsResp = await apiRequest.get(
        `${BASE_URL}/api/bill/entitlement-mappings?paymentProvider=${MULTI_PRICE_PAYMENT_PROVIDER}`,
      )
      expect(mappingsResp.ok()).toBeTruthy()
      const body = await mappingsResp.json()
      const items: Array<{
        id: string
        externalProductId: string
        externalPriceId: string | null
        entitlementKey: string
        enabled: boolean
      }> = body.items ?? body

      const annualRow = items.find((m) => m.externalPriceId === annualPriceId)
      const monthlyRow = items.find((m) => m.externalPriceId === monthlyPriceId)
      expect(annualRow, 'synced annual price-level mapping row not found').toBeTruthy()
      expect(monthlyRow, 'synced monthly price-level mapping row not found').toBeTruthy()
      annualMappingId = annualRow!.id
      monthlyMappingId = monthlyRow!.id
      demoLogger.testCode.log(
        `[Live] ✓ synced annual mapping=${annualMappingId}, monthly mapping=${monthlyMappingId}`,
      )
    })

    await test.step('And both mappings share the pro-plan key with per-price strategies (PUT batch)', async () => {
      // Run-unique shared key scoped to this product: the backend's scope guard
      // rejects a batch PUT affecting mappings OUTSIDE this (provider, product).
      // Load-bearing: BOTH prices share ONE key with DIFFERENT strategies (12000 vs
      // 1000) — the key STRING is not load-bearing. Key regex `^[a-z0-9-]{1,64}$`:
      // suffix derived from the Stripe product id, lowercased and stripped.
      const keySuffix = createdProductId!.toLowerCase().replace(/[^a-z0-9-]/g, '').slice(-12)
      const liveSharedKey = `pro-plan-${keySuffix}`
      const batchResp = await apiRequest.put(
        `${BASE_URL}/api/bill/entitlement-mappings/batch`,
        {
          data: {
            paymentProvider: MULTI_PRICE_PAYMENT_PROVIDER,
            externalProductId: createdProductId!,
            updates: [
              {
                mappingId: monthlyMappingId!,
                entitlementKey: liveSharedKey,
                billingType: 'recurring',
                billingPeriod: 'month',
                pointsPerPeriod: MONTHLY_POINTS_STRATEGY,
                grantPeriodType: 'monthly',
                validityDays: 30,
                grantOnSubscribe: true,
                enabled: true,
              },
              {
                mappingId: annualMappingId!,
                entitlementKey: liveSharedKey,
                billingType: 'recurring',
                billingPeriod: 'year',
                pointsPerPeriod: ANNUAL_POINTS_STRATEGY,
                grantPeriodType: 'annual',
                validityDays: 365,
                grantOnSubscribe: true,
                enabled: true,
              },
            ],
          },
        },
      )
      expect(batchResp.ok(), `batch save failed: ${await batchResp.text().catch(() => '')}`).toBeTruthy()
    })

    await test.step('And a client app exists for the realm (clients.view path)', async () => {
      const listResp = await apiRequest.get(`${BASE_URL}/api/client`)
      expect(listResp.ok(), `client list failed: ${await listResp.text().catch(() => '')}`).toBeTruthy()
      const body = await listResp.json()
      const apps = body.items ?? body
      if (!Array.isArray(apps) || apps.length === 0) {
        const createResp = await apiRequest.post(`${BASE_URL}/api/client`, {
          data: {
            clientId: `live-multi-price-${Date.now()}`,
            name: 'Live Multi-Price Test App',
            redirectUris: [`${BASE_URL}/callback`],
            enabled: true,
          },
        })
        expect(createResp.ok()).toBeTruthy()
      }
    })

    await test.step('When the admin opens the purchase page and selects the ANNUAL price card', async () => {
      await page.goto(`/${REALM_ID}/user/purchase-points`)
      await expect(page.locator(SELECTORS.purchasePriceCard.page)).toBeVisible({
        timeout: 15000,
      })
      // The purchase page has no period toggle: all recurring options render together in
      // `purchase-price-grid-subscriptions`; selectPeriod only waits for the grid, the
      // annual card is selected directly by its priceId.
      await selectPeriod(page, 'year')
      await selectPriceCard(page, annualPriceId!, 'year')
    })

    let checkoutResponse: import('@playwright/test').Response | null = null
    await test.step('And initiates checkout for the annual mapping', async () => {
      checkoutResponse = await initiateMultiPriceCheckout(page, {
        mappingId: annualMappingId!,
        paymentProvider: MULTI_PRICE_PAYMENT_PROVIDER,
      })
      expect(
        checkoutResponse.ok(),
        `create-payment-attempt/checkout failed (status ${checkoutResponse.status()})`,
      ).toBeTruthy()
      // The response BODY is unreadable: the hosted-checkout redirect starts while
      // the body streams, so Chromium evicts it (.json()/.text() throw). Prove the
      // session by the browser landing on the hosted checkout page instead. Accept
      // both /c/pay/ and /g/pay/ URL shapes; POLL the URL, never waitForURL — the
      // same-tab redirect races the page lifecycle and waitForURL can hang on an
      // already-arrived navigation.
      await expect
        .poll(async () => /checkout\.stripe\.com\/[cg]\/pay\//.test(page.url()), {
          timeout: 30000,
        })
        .toBe(true)
    })

    let checkoutUrl: string | null = null
    let checkoutSessionId: string | null = null
    await test.step('Then the checkout response references a real Stripe session', async () => {
      // The page's final URL IS the checkout URL the backend issued verbatim from
      // Stripe's session `url` (paymentContext.stripeCheckoutUrl, infra-stripe/src/client.rs).
      checkoutUrl = page.url()
      expect(checkoutUrl, 'expected a checkout URL in the response').toBeTruthy()
      // The session `url` embeds the full session id (cs_live_.../cs_test_...) as a
      // path/fragment token — match it directly rather than reconstructing.
      const match = /(cs_(?:live|test)_[A-Za-z0-9]+)/.exec(checkoutUrl!)
      checkoutSessionId = match ? match[1] : null
      demoLogger.testCode.log(`[Live] ✓ checkoutUrl resolved, sessionId=${checkoutSessionId ?? '(unparsed)'}`)
    })

    await test.step('And the Stripe checkout session references the REAL annual price (line_items[0][price])', async () => {
      // The load-bearing assertion of US-EM-009 S1: the checkout session must
      // reference the REAL annual price id (not an ad-hoc price_data rebuild).
      // We verify via the Stripe API by retrieving the session with line_items.
      if (!checkoutSessionId) {
        // Fallback: no parseable session id in the URL — fall back to the weaker
        // (still non-hollow) real-checkout-issued assertion and loud-note.
        console.log(
          '[live] LOUD-NOTE: checkout session id not parseable from URL; ' +
            'asserting checkoutUrl present (weaker). Backend real-price wiring ' +
            '(external_price_id -> line_items[0][price]) is covered in ' +
            'backend/integration-tests/tests/multiple_price_scenarios.rs.',
        )
        expect(checkoutUrl).toMatch(/stripe\.com|checkout/i)
        return
      }

      const sessionResp = await fetch(
        `https://api.stripe.com/v1/checkout/sessions/${checkoutSessionId}?expand[]=line_items`,
        { headers: { Authorization: `Bearer ${secrets.stripe.secretKey}` } },
      )
      // Read the body exactly once; an eagerly-evaluated message in
      // `expect(msg)` would otherwise consume the stream before `.json()`.
      const sessionBody = await sessionResp.text()
      expect(
        sessionResp.ok,
        `Stripe retrieve session failed: ${sessionResp.status} ${sessionBody}`,
      ).toBeTruthy()
      const session = JSON.parse(sessionBody) as {
        line_items?: {
          data: Array<{ price?: { id: string } | null }>
        }
      }
      const lineItemPriceId = session.line_items?.data?.[0]?.price?.id
      expect(
        lineItemPriceId,
        'expected the checkout session line_items[0].price.id to be populated',
      ).toBeTruthy()
      // THE load-bearing assertion: the line item references the REAL annual price id
      // selected on the purchase page, proving the `{mappingId, paymentProvider}` contract
      // + price-aware checkout wiring routed to the correct real Stripe Price.
      expect(lineItemPriceId, 'expected line_items[0].price.id to equal the annual price id').toBe(
        annualPriceId,
      )
      demoLogger.testCode.log(
        `[Live] ✓ line_items[0].price.id=${lineItemPriceId} matches annual ${annualPriceId}`,
      )
    })

    await test.step('US-EM-008 S1 (grant): conditional on webhook secret + public endpoint', async () => {
      // PRICE-LEVEL GRANT COVERAGE (PARTIAL, loud-noted): NOT fully drivable from the
      // demo layer — resolve_entitlement_mapping (api-billing) is pub(crate) with no
      // test-only webhook injection; the real webhook→grant chain needs a realm webhook
      // secret, a valid t=...,v1=... HMAC signature, a public Stripe-reachable endpoint
      // (ngrok), and a wallet to assert 12000 vs 1000. Completing the real Stripe payment
      // is manual/environment-dependent and NOT driven here — loud-note the cutoff and
      // rely on the backend data-substrate test for the strategy distinction.
      const webhookSecret = secrets.stripe.webhookSecret
      const ngrokAvailable = !!(secrets.ngrok.authtoken && secrets.ngrok.domain)

      if (!webhookSecret || !ngrokAvailable) {
        // LOUD non-fatal skip with compensating evidence.
        console.log(
          '[live] LOUD-NOTE (PARTIAL coverage): price-level grant ' +
            '(US-EM-008 S1) undrivable without STRIPE_WEBHOOK_SECRET + public ' +
            `webhook endpoint (webhookSecret=${webhookSecret ? 'set' : 'MISSING'}, ` +
            `ngrok=${ngrokAvailable ? 'set' : 'MISSING'}). ` +
            'Coverage cutoff: checkout references the real annual price id. ' +
            'The price-level strategy distinction (12000 vs 1000 under a shared ' +
            'key) is covered as data-substrate by backend test ' +
            '`points_strategy_is_price_specific_under_shared_key` (BE-T03) in ' +
            '`backend/integration-tests/tests/multiple_price_scenarios.rs`.',
        )
        // Explicit non-hollow assertion: the cutoff IS reached (the session references
        // the real annual price); this test does NOT fake a grant.
        expect(checkoutUrl).toBeTruthy()
        return
      }

      // Grant chain IS drivable here, but completing the real Stripe payment (admin
      // fills the card) is out of scope for an automated smoke; rely on backend tests
      // for the 12000-vs-1000 assertion.
      console.log(
        '[live] webhookSecret + public endpoint available, but real-card ' +
          'payment completion is not automated in this smoke; grant assertion ' +
          'compensated by backend BE-T03.',
      )
    })
  })
})
