// US-PM-002 live: a Creem renewal invoice carries a non-empty last_transaction_id (tran_) as
// external_invoice_id, and a renewal attempt exists with provider_reference
// creem_renewal:{ext_sub_id}:{tran_} (design §7 P1 production-readiness check). Creem test mode
// exposes no scriptable renewal trigger — the test waits for a real renewal tran_ to appear
// (billing cycle or operator Dashboard action; raise CREEM_RENEWAL_POLL_MS for long cycles).
// Requires real credentials + a public ngrok webhook URL; fails loud when credentials absent,
// times out when no renewal invoice lands (that IS the production-readiness signal).

import { type Page } from '@playwright/test'
import { test, expect } from '../../../fixtures/demo-auth.fixtures'
import { secrets, requireCreemPayment } from '../../../secrets/env'
import { seedCreemConfig } from '../../../secrets/realm-seed'
import { loginAsAdmin } from '../../../helpers/auth'
import { verifyTestEnvironment } from '../../../helpers/environment-setup'

const BASE_URL = process.env.BASE_URL || 'http://localhost:3000'
const REALM_ID = 'admin'
const ENTITLEMENT_KEY = 'herald-live-creem-renewal-entitlement'

// Operator may raise via env override for long-cycle products
const RENEWAL_POLL_TIMEOUT_MS = Number(process.env.CREEM_RENEWAL_POLL_MS ?? 180_000)


interface CreemInvoice {
  id: string
  provider: string
  paymentProvider?: string
  externalInvoiceId?: string
  status: string
  total: number
  source?: string
  paymentAttemptId?: string
  subscriptionId?: string
  [key: string]: unknown
}

interface PaymentAttempt {
  id: string
  paymentProvider?: string
  provider?: string
  providerReference?: string
  status?: string
  amount?: number
  currency?: string
  [key: string]: unknown
}


/** Find or create a client app and return its UUID. */
async function ensureClientApp(
  request: import('@playwright/test').APIRequestContext,
): Promise<string> {
  const listResp = await request.get(`${BASE_URL}/api/client/${REALM_ID}`)
  if (listResp.ok()) {
    const body = await listResp.json()
    const apps = body.items ?? body
    if (Array.isArray(apps) && apps.length > 0) {
      return apps[0].id
    }
  }

  const createResp = await request.post(`${BASE_URL}/api/client/${REALM_ID}`, {
    data: {
      clientId: `live-creem-renewal-${Date.now()}`,
      name: 'Live Creem Renewal Test App',
      redirectUris: ['http://localhost:3000/callback'],
      enabled: true,
    },
  })
  expect(createResp.ok()).toBeTruthy()
  const created = await createResp.json()
  return created.id
}

// Snapshot so the renewal assertion only accepts a NEW invoice from this run's renewal window
async function snapshotCreemInvoiceExternalIds(page: Page): Promise<Set<string>> {
  const ids = new Set<string>()
  const resp = await page.request.get(
    `${BASE_URL}/api/bill/${REALM_ID}/invoices?provider=creem`,
  )
  if (!resp.ok()) return ids
  const body = await resp.json()
  const items = body.data ?? body.items ?? body
  if (!Array.isArray(items)) return ids
  for (const inv of items as Array<{ externalInvoiceId?: string }>) {
    const id = inv.externalInvoiceId
    if (typeof id === 'string' && id.length > 0) {
      ids.add(id)
    }
  }
  return ids
}

/**
 * Poll the Creem invoice list until a NEW invoice appears that was NOT in the
 * baseline snapshot. Returns the first such invoice. Throws on timeout.
 *
 * The renewal invoice's external_invoice_id is the Creem `last_transaction_id`
 * (tran_) per backend/api-billing/src/webhook_handlers.rs:1283. We accept any
 * non-empty external_invoice_id; we do NOT hardcode a tran_ prefix because
 * Creem's tran_ format is not part of the contract — only its presence and
 * stability across the idempotency key matter.
 */
async function waitForNewCreemInvoice(
  page: Page,
  baselineExternalIds: Set<string>,
  timeout = RENEWAL_POLL_TIMEOUT_MS,
): Promise<CreemInvoice> {
  const startTime = Date.now()
  let delay = 2000
  const maxDelay = 5000

  while (Date.now() - startTime < timeout) {
    const resp = await page.request.get(
      `${BASE_URL}/api/bill/${REALM_ID}/invoices?provider=creem`,
    )
    if (resp.ok()) {
      const body = await resp.json()
      const items = body.data ?? body.items ?? body
      if (Array.isArray(items)) {
        const fresh = items.find((inv: any) => {
          const provider = inv.provider ?? inv.paymentProvider
          const externalId = inv.externalInvoiceId
          return (
            provider === 'creem' &&
            typeof externalId === 'string' &&
            externalId.length > 0 &&
            !baselineExternalIds.has(externalId)
          )
        })
        if (fresh) {
          return fresh as CreemInvoice
        }
      }
    }
    await new Promise((resolve) => setTimeout(resolve, delay))
    delay = Math.min(delay * 1.3, maxDelay)
  }

  throw new Error(
    `Timed out waiting for a NEW Creem renewal invoice after ${timeout}ms. ` +
      'Ensure Creem test mode actually fired a renewal subscription.paid event ' +
      'with a non-empty last_transaction_id (tran_) AND that the public webhook ' +
      'callback delivered it to the backend (see Manual Step in the file header).',
  )
}

/** Fetch the admin realm's most recent creem payment attempts (raw list). */
async function listCreemPaymentAttempts(page: Page): Promise<PaymentAttempt[]> {
  const resp = await page.request.get(
    `${BASE_URL}/api/bill/${REALM_ID}/purchase/payment-attempts`,
  )
  if (!resp.ok()) return []
  const body = await resp.json()
  const items = body.items ?? body.attempts ?? body
  if (!Array.isArray(items)) return []
  return items.filter((a: any) => {
    const provider = a.paymentProvider ?? a.provider
    return provider === 'creem'
  })
}

// external_invoice_id IS the last_transaction_id, so provider_reference can be reconstructed
// as creem_renewal:*:{externalInvoiceId} and matched by suffix
async function findRenewalAttemptForInvoice(
  page: Page,
  invoice: CreemInvoice,
): Promise<PaymentAttempt | undefined> {
  const tran = invoice.externalInvoiceId
  if (!tran) return undefined
  const attempts = await listCreemPaymentAttempts(page)
  return attempts.find((a) => {
    const ref = a.providerReference
    if (!ref) return false
    if (!ref.startsWith('creem_renewal:')) return false
    return ref.endsWith(`:${tran}`)
  })
}


test.describe('[Live][Billing Payment Invoice Mapping] US-PM-002: Creem renewal tran_ stability', () => {

  test.beforeEach(async ({ page, demoLogger }, testInfo) => {
    requireCreemPayment()

    demoLogger.testCode.log(`[${testInfo.title}] verifying demo environment`)
    await verifyTestEnvironment(page, {
      requiredRealms: [REALM_ID],
      requiredUsers: ['admin@cas.com'],
    })

    await loginAsAdmin(page, { realmId: REALM_ID })

    await seedCreemConfig(page.request, REALM_ID, {
      apiKey: secrets.creem.apiKey!,
      webhookSecret: secrets.creem.webhookSecret!,
    })
    demoLogger.testCode.log('[Live] ✓ Creem config seeded + admin login')

    try {
      const mappingsResp = await page.request.get(
        `${BASE_URL}/api/bill/${REALM_ID}/entitlement-mappings`,
      )
      if (mappingsResp.ok()) {
        const body = await mappingsResp.json()
        const items = body.items ?? body
        if (Array.isArray(items)) {
          for (const m of items) {
            if (m.entitlementKey === ENTITLEMENT_KEY) {
              await page.request.patch(
                `${BASE_URL}/api/bill/${REALM_ID}/entitlement-mappings/${m.id}`,
                {
                  data: {
                    entitlementKey: `stale-${ENTITLEMENT_KEY}-${Date.now()}`,
                    enabled: false,
                  },
                },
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
      for (const key of ['api_key', 'webhook_secret']) {
        const resp = await page.request.delete(
          `${BASE_URL}/api/configs/${REALM_ID}/creem/${key}`,
        )
        demoLogger.testCode.log(`[Live] ✓ Creem ${key} cleanup delete: ${resp.status()}`)
      }
    } catch (error) {
      demoLogger.testCode.log(`[Live] ✗ Creem config cleanup error: ${error}`)
      console.error('[cleanup] Error during Creem config cleanup:', error)
    }
  })

  test('US-PM-002 Scenario 1: Creem renewal invoice carries a stable tran_ and a renewal attempt with creem_renewal provider_reference', async ({
    page,
    demoLogger,
  }, testInfo) => {
    test.setTimeout(Math.max(testInfo.timeout ?? 0, RENEWAL_POLL_TIMEOUT_MS + 120_000))

    let clientAppId: string
    let mappingId: string

    await test.step('Given a Creem entitlement mapping is configured for renewal', async () => {
      const syncResp = await page.request.post(
        `${BASE_URL}/api/bill/${REALM_ID}/entitlement-mappings/sync`,
        { data: { paymentProvider: 'creem' } },
      )
      expect(syncResp.ok(), `sync failed: ${await syncResp.text().catch(() => '')}`).toBeTruthy()

      const mappingsResp = await page.request.get(
        `${BASE_URL}/api/bill/${REALM_ID}/entitlement-mappings?paymentProvider=creem`,
      )
      expect(mappingsResp.ok()).toBeTruthy()
      const body = await mappingsResp.json()
      const items = body.items ?? body
      const targetMapping = items.find(
        (m: any) => m.externalProductId === secrets.creem.productId,
      )
      expect(targetMapping, 'Creem product mapping not found after sync').toBeTruthy()
      mappingId = targetMapping.id

      if (targetMapping.entitlementKey !== ENTITLEMENT_KEY || !targetMapping.enabled) {
        const patchResp = await page.request.patch(
          `${BASE_URL}/api/bill/${REALM_ID}/entitlement-mappings/${targetMapping.id}`,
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

      clientAppId = await ensureClientApp(page.request)
      console.log(`[setup] clientAppId=${clientAppId} mappingId=${mappingId}`)
    })

    const invoiceBaseline = await snapshotCreemInvoiceExternalIds(page)
    demoLogger.testCode.log(`[Live] baseline creem invoices: ${invoiceBaseline.size}`)

    await test.step('When a Creem subscription is created via real checkout OR an existing subscription is reused', async () => {
      // Assumes an active Creem subscription exists (prior run or created by this step); the
      // hosted checkout flow is already covered by us-pa-001-creem-checkout-live.
      const subResp = await page.request.get(`${BASE_URL}/api/bill/my/subscriptions?pageSize=100`)
      expect(subResp.ok()).toBeTruthy()
      const sub = (await subResp.json()).items.find(
        (item: {paymentProvider: string; status: string}) => item.paymentProvider === 'creem' && item.status === 'active'
      )
      if (sub) {
        console.log(
          `[subscription] existing sub id=${sub.id} status=${sub.status} ` +
            `key=${sub.entitlementKey ?? '<none>'}`,
        )
      } else {
        console.warn(
          '[live] No active subscription found for this user. ' +
            'Create one first (run us-pa-001-creem-checkout-live.e2e.ts), then ' +
            're-run this test once the subscription is due for renewal.',
        )
      }
    })

    let renewalInvoice: CreemInvoice

    await test.step('Then a NEW Creem renewal invoice appears with a non-empty tran_ external_invoice_id', async () => {
      renewalInvoice = await waitForNewCreemInvoice(page, invoiceBaseline)
      demoLogger.testCode.log(
        `[Live] new renewal invoice id=${renewalInvoice.id} ` +
          `externalInvoiceId=${renewalInvoice.externalInvoiceId} ` +
          `status=${renewalInvoice.status} total=${renewalInvoice.total}`,
      )

      // tran_ stability contract (design §7 P1): presence of a non-empty external_invoice_id
      // (the last_transaction_id) as the idempotency anchor is the load-bearing assertion
      expect(
        renewalInvoice.externalInvoiceId,
        'Renewal invoice must have a non-empty external_invoice_id (Creem last_transaction_id / tran_)',
      ).toBeTruthy()
      expect(renewalInvoice.provider).toBe('creem')
      expect(
        renewalInvoice.total,
        'Renewal invoice total must be > 0 (zero-amount cycles must not produce invoices)',
      ).toBeGreaterThan(0)
      demoLogger.testCode.log('[Live] ✓ renewal invoice carries non-empty tran_ + provider=creem + total>0')
    })

    await test.step('And the renewal invoice detail carries provider=creem and a paid status', async () => {
      const detailResp = await page.request.get(
        `${BASE_URL}/api/bill/${REALM_ID}/invoices/${renewalInvoice!.id}`,
      )
      expect(detailResp.ok(), `detail fetch failed: ${await detailResp.text().catch(() => '')}`).toBeTruthy()
      const detail = await detailResp.json()
      console.log(`[renewal] invoice detail: ${JSON.stringify(detail)}`)
      expect(detail.provider).toBe('creem')
      expect(detail.externalInvoiceId).toBeTruthy()
      expect(detail.status, 'Renewal invoice must be paid').toBe('paid')
    })

    await test.step('And a renewal payment attempt exists with provider_reference creem_renewal:{ext_sub_id}:{tran_}', async () => {
      const attempt = await findRenewalAttemptForInvoice(page, renewalInvoice!)
      expect(
        attempt,
        `Expected a creem renewal payment attempt whose provider_reference ends with ` +
          `:${renewalInvoice!.externalInvoiceId} (creem_renewal:{{sub}}:{tran_})`,
      ).toBeTruthy()
      console.log(
        `[renewal] matched attempt id=${attempt!.id} ` +
          `providerReference=${attempt!.providerReference} status=${attempt!.status}`,
      )

      expect(attempt!.providerReference, 'provider_reference must be the renewal idempotency key').toMatch(
        /^creem_renewal:.+:/,
      )
      expect(
        attempt!.providerReference!.endsWith(`:${renewalInvoice!.externalInvoiceId}`),
        'provider_reference must end with the tran_ (last_transaction_id) of the renewal invoice',
      ).toBeTruthy()

      const status = (attempt!.status ?? '').toLowerCase()
      expect(
        status === 'succeeded' || status === 'success',
        `Renewal attempt status should be succeeded, got "${attempt!.status}"`,
      ).toBeTruthy()
      demoLogger.testCode.log('[Live] ✓ renewal attempt provider_reference + status verified')
    })
  })
})
