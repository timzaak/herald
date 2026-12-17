/**
 * Live Stripe Paywall Grant Test — real payment → role grant → RBAC gate
 *
 * Related User Stories: US-PW-002, US-PW-003 (场景1), US-PW-006 (场景1)
 * Coverage: partial; one-time Stripe checkout completes, the mapping's granted
 *   role is auto-attached to the buyer (source=payment, permanent), and a
 *   third-party app gating on that role's bound permission resolves allowed=true
 *   via the existing RBAC /permission/check endpoint.
 * Not Covered: alreadyOwned repeat gate (US-PW-004), subscription grant+revoke
 *   (US-PW-005), concurrency anti-repeat (US-PW-004 场景3), webhook
 *   loss/reorder compensation, points fulfillment.
 * Live Dependency: real Stripe test credentials + a one-time product, and a
 *   publicly reachable webhook URL (ngrok) so Stripe can deliver
 *   `checkout.session.completed` to drive role fulfillment.
 * Manual Step: no
 * Run Command:
 *   cd demo
 *   npx playwright test e2e/live/billing/one-time-mapping-purchase/us-pw-003-stripe-paywall-grant-live.e2e.ts --project=demo-fast --headed
 * Skip/Fail Policy:
 *   Fails loud when required Stripe one-time credentials are absent.
 *
 * Prerequisites:
 *   - STRIPE_PUBLISHABLE_KEY, STRIPE_SECRET_KEY, STRIPE_WEBHOOK_SECRET,
 *     STRIPE_ONETIME_PRODUCT_ID set in demo/.env.demo
 *   - Demo seed data loaded (admin realm, admin@cas.com user)
 *   - backend/config.demo.toml [frontend].url must point to a publicly
 *     reachable address (e.g. an ngrok tunnel) so Stripe can deliver webhook
 *     callbacks during checkout. Without the webhook, role fulfillment never
 *     fires and the post-purchase RBAC assertion will time out.
 *   - INTERNAL_API_KEY set in demo/.env.demo (fallback fulfillment path).
 *
 * Why this test exists (load-bearing claim):
 *   The non-live paywall demo (support-paywall-purchase-grant-demo) proves the
 *   grant chain via SIMULATED fulfillment (`fulfillPayment` calls the internal
 *   fulfill endpoint directly, bypassing the Stripe webhook). That cannot prove
 *   the real Stripe → webhook → grant pipeline. This live test fills that gap:
 *   it drives a REAL Stripe checkout with 4242, lets the REAL webhook fulfill
 *   the attempt, and asserts the buyer ends up holding the granted role via
 *   the source-agnostic /permission/check gate.
 *
 * Purchase entry point (resolved from backend source, NOT the deprecated
 * /client/{id}/checkout path used by the older US-PU-006 live tests):
 *   POST /api/bill/purchase/payment-attempts
 *     body: { targetType:'entitlement_mapping', targetId, paymentProvider:'stripe' }
 *     resp: { id, paymentContext: { stripeCheckoutUrl } }
 *   (backend/api-billing/src/purchase_handlers.rs:33-69; frontend consumes the
 *   same field at frontend/src/routes/$realmId/user/purchase-points.tsx:354-402.)
 *
 * Role-grant config dimension (design §5.2):
 *   The single-mapping PATCH (UpdateEntitlementMappingRequest) does NOT accept
 *   `grantedRoleIds`; only the BATCH PUT (PriceMappingUpdate) does. So we
 *   configure the grant via PUT /api/bill/entitlement-mappings/batch.
 *   (backend/api-billing/src/types.rs:314 PriceMappingUpdate.granted_role_ids.)
 */

import { type APIRequestContext, type BrowserContext, type Page } from '@playwright/test'
import { test, expect } from '../../../fixtures/demo-auth.fixtures'
import { secrets, requireStripeOneTimePayment } from '../../../secrets/env'
import { seedStripeConfig } from '../../../secrets/realm-seed'
import { createBearerApiContext, loginAsAdmin, loginWithCredentials } from '../../../helpers/auth'
import { createAdminBearerContext } from '../../../helpers/billing/bucket-helpers'
import { fillStripeCardAndSubmit, waitForStripePaymentIframe } from '../../../helpers/billing/stripe-checkout-helpers'
import { gotoAppPageWithInterruptRetry } from '../../../helpers/billing/unified-purchase-helpers'
import { hostedCheckoutProxyContextOptions } from '../../../helpers/billing/hosted-checkout-proxy'
import { verifyTestEnvironment } from '../../../helpers/environment-setup'
import { makeExtApiRequest } from '../../../helpers/ext-api-helper'
import {
  createTestApiKeyWithPermission,
  type ApiKeyWithPermission,
} from '../../../helpers/billing/grant-points-helpers'

const BASE_URL = process.env.BASE_URL || 'http://localhost:3000'
const API_BASE_URL =
  process.env.API_BASE_URL ||
  process.env.BASE_URL?.replace(/:\d+/, ':8080') ||
  'http://localhost:8080'
const REALM_ID = 'admin'

// The granted role + the builtin permission bound to it. `billing.view` is
// provisioned by Demo Seed in the admin realm (resource=`billing`,
// action=`view`). We bind it to the granted role so the post-purchase RBAC
// check `{resource:'billing',action:'view'}` resolves allowed=true once the
// buyer holds the role (US-PW-006 场景1: source-agnostic RBAC gate).
const GRANTED_ROLE_NAME = 'paywall-live-stripe-grant-role'
const BOUND_PERMISSION_NAME = 'billing.view'
const CHECK_RULE = { resource: 'billing', action: 'view' }
// `admin-api-client` is auto-provisioned per realm and is treated as an
// admin/unscoped api-key identity (ADMIN_API_CLIENT_ID) — minting the RBAC
// key bound to it avoids the cross-client-app scope guard in /permission/check.
const ADMIN_API_CLIENT_ID = 'admin-api-client'

/**
 * Create (idempotent) a non-builtin role in the realm and return its id.
 * Built-in roles are excluded from the grant selector / cannot carry arbitrary
 * permission bindings reliably, so the live test provisions its own.
 */
async function ensureRoleAndGetId(request: import('@playwright/test').APIRequestContext): Promise<string> {
  const listResp = await request.get(`${API_BASE_URL}/api/roles/define`)
  expect(listResp.ok(), `list roles failed: ${listResp.status()}`).toBeTruthy()
  const listBody = await listResp.json()
  const roles: { id: string; name: string }[] = Array.isArray(listBody)
    ? listBody
    : listBody.items ?? []
  const existing = roles.find((r) => r.name === GRANTED_ROLE_NAME)
  if (existing) return existing.id

  const createResp = await request.post(`${API_BASE_URL}/api/roles/define`, {
    data: {
      name: GRANTED_ROLE_NAME,
      description: 'Granted-on-purchase role for US-PW-003 live test',
      clientId: 'admin-web-console',
    },
  })
  expect(createResp.ok(), `create role failed: ${createResp.status()}`).toBeTruthy()
  const created = await createResp.json()
  return created.id
}

/**
 * Bind the builtin permission (`billing.view`) to the granted role so a
 * third-party RBAC check on `{resource:'billing',action:'view'}` resolves
 * allowed once the buyer holds the role.
 */
async function bindPermissionToRole(
  request: import('@playwright/test').APIRequestContext,
  roleId: string,
): Promise<void> {
  // Resolve the permission id.
  const permResp = await request.get(`${API_BASE_URL}/api/permission/define`)
  expect(permResp.ok(), `list permissions failed: ${permResp.status()}`).toBeTruthy()
  const permBody = await permResp.json()
  const perms: { id: string; name: string }[] = Array.isArray(permBody)
    ? permBody
    : permBody.items ?? []
  const target = perms.find((p) => p.name === BOUND_PERMISSION_NAME)
  if (!target) {
    throw new Error(
      `${BOUND_PERMISSION_NAME} not seeded in ${REALM_ID}; ` +
        `available: ${perms.map((p) => p.name).join(', ')}`,
    )
  }

  // Assign (idempotent) — a duplicate bind returns 409, which we tolerate.
  const assignResp = await request.post(
    `${API_BASE_URL}/api/roles/define/${roleId}/permissions`,
    { data: { permissionId: target.id } },
  )
  if (!assignResp.ok() && assignResp.status() !== 409) {
    throw new Error(
      `bind ${BOUND_PERMISSION_NAME} → role ${roleId} failed: ${assignResp.status()} ${await assignResp.text()}`,
    )
  }
}

/**
 * Resolve the client-app UUID for a given client_id in a realm.
 */
async function resolveClientAppId(
  request: import('@playwright/test').APIRequestContext,
  clientId: string,
): Promise<string> {
  // Session-scoped admin route: the bearer token pins the realm, no path segment.
  const resp = await request.get(`${BASE_URL}/api/client?page=0&pageSize=100`)
  expect(resp.ok(), `list client apps failed: ${resp.status()}`).toBeTruthy()
  const body = await resp.json()
  const raw: unknown = Array.isArray(body)
    ? body
    : (body as { data?: unknown }).data ??
      (body as { items?: unknown }).items ??
      []
  const apps: { id: string; clientId?: string; client_id?: string }[] = Array.isArray(raw)
    ? raw
    : []
  const hit = apps.find((a) => (a.clientId ?? a.client_id) === clientId)
  if (!hit) {
    throw new Error(
      `client app ${clientId} not found in ${REALM_ID}; available: ${apps
        .map((a) => a.clientId ?? a.client_id)
        .join(', ')}`,
    )
  }
  return hit.id
}

/**
 * Find (after sync) the one-time Stripe product mapping matching the configured
 * STRIPE_ONETIME_PRODUCT_ID. Returns its id + current billing type.
 */
async function findOneTimeMapping(
  request: import('@playwright/test').APIRequestContext,
): Promise<{ id: string; billingType: string }> {
  const resp = await request.get(
    `${BASE_URL}/api/bill/entitlement-mappings?paymentProvider=stripe`,
  )
  expect(resp.ok(), `list mappings failed: ${resp.status()}`).toBeTruthy()
  const body = await resp.json()
  const items = body.items ?? body
  const hit = (items as Array<Record<string, unknown>>).find(
    (m) => m.externalProductId === secrets.stripe.onetimeProductId,
  )
  if (!hit) {
    throw new Error(
      `one-time Stripe product mapping not found after sync. products seen: ${JSON.stringify(
        (items as Array<Record<string, unknown>>).map((m) => m.externalProductId),
      )}`,
    )
  }
  return {
    id: hit.id as string,
    billingType: (hit.billingType as string) ?? (hit.billing_type as string) ?? '',
  }
}

/**
 * Configure `grantedRoleIds` on a one-time mapping via the BATCH PUT (the only
 * endpoint that accepts the role-grant dimension). Also pins billing_type to
 * one_time + enabled. Idempotent.
 */
async function configureGrantOnMapping(
  request: import('@playwright/test').APIRequestContext,
  mappingId: string,
  roleId: string,
): Promise<void> {
  const resp = await request.put(`${BASE_URL}/api/bill/entitlement-mappings/batch`, {
    data: {
      paymentProvider: 'stripe',
      externalProductId: secrets.stripe.onetimeProductId,
      updates: [
        {
          mappingId,
          billingType: 'one_time',
          enabled: true,
          grantedRoleIds: [roleId],
        },
      ],
    },
  })
  expect(
    resp.ok(),
    `batch configure grant failed: ${resp.status()} ${await resp.text().catch(() => '')}`,
  ).toBeTruthy()
}

/**
 * Capture the logged-in user's CURRENT access token from the wire: listen for
 * the page's own authenticated API calls (Bearer header) while opening a
 * data-heavy console page, then let the post-login token dance settle — the
 * LAST observed token wins.
 *
 * Why not a cookie: since f3b8d48a there is no X-Auth cookie; the token family
 * lives in the frontend SDK's memory. Why not loginPage.getAccessToken(): the
 * main-page login goes through helpers/auth.ts (no stored token), and the
 * token can rotate after login — a token observed on the wire after the dance
 * settles is valid by construction. Mirrors `captureLiveUserToken` in
 * regular-user/support-paywall-purchase-grant-demo.e2e.ts.
 */
async function captureLiveUserToken(page: Page, url: string): Promise<string> {
  let liveToken = ''
  let lastTokenAt = 0
  const onRequest = (req: import('@playwright/test').Request) => {
    const auth = req.headers()['authorization'] ?? ''
    if (auth.startsWith('Bearer ')) {
      liveToken = auth.slice('Bearer '.length)
      lastTokenAt = Date.now()
    }
  }
  page.on('request', onRequest)
  try {
    // The caller's waitForURL timeout is swallowed, so the post-payment
    // redirect chain may still be in flight — use the interrupt-retry goto.
    // A bare goto here loses the race with "interrupted by another
    // navigation" (observed on this exact page; that's why the shared helper
    // exists).
    await gotoAppPageWithInterruptRetry(page, url)
    await expect
      .poll(() => liveToken !== '', { timeout: 10_000 })
      .toBe(true)
    // Settle window: the post-login switch/refresh dance may rotate the token
    // once more shortly after landing — keep overwriting so the LAST wins.
    // Wait for ~1.5s of wire quiet instead of a fixed sleep (fixed sleeps are
    // a P0 lint hit); the settle is best-effort — the last token is valid by
    // construction regardless of whether the quiet window is reached.
    const settleDeadline = Date.now() + 10_000
    while (Date.now() - lastTokenAt < 1500 && Date.now() < settleDeadline) {
      await new Promise((r) => setTimeout(r, 250))
    }
  } finally {
    page.off('request', onRequest)
  }
  return liveToken
}

/**
 * Create a payment attempt for the mapping and return the Stripe checkout URL.
 * This is the REAL purchase entry point (the frontend uses the same call).
 */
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
  expect(checkoutUrl, 'paymentContext.stripeCheckoutUrl must be present').toBeTruthy()
  return { attemptId: body.id as string, checkoutUrl: checkoutUrl as string }
}

test.describe('[Live][Paywall] US-PW-002/003/006: Stripe one-time payment grants role + RBAC gate', () => {
  // Real hosted checkout + webhook-driven role grant + RBAC polls exceed the
  // default 120s per-test budget.
  test.describe.configure({ timeout: 300_000 })
  // Buyer browser context, owned per-test and closed in afterEach (see the
  // Given step for why the buyer is a fresh user in a separate context).
  let buyerBrowserContext: BrowserContext | null = null
  // The per-run buyer is deleted in afterEach so live runs don't accumulate
  // users in the admin realm (created fresh per test below — anti-repeat
  // gating + clean RBAC baseline; see the Given step).
  let buyerUserIdForCleanup: string | null = null
  // One admin bearer context per test: built in beforeEach, reused by the
  // test body and afterEach cleanup (token lifetime far exceeds one test),
  // disposed in afterEach. createAdminBearerContext performs a full UI login
  // per call — building it three times per test wasted seconds on every run.
  let adminRequest: APIRequestContext | null = null
  test.beforeEach(async ({ page, demoLogger }) => {
    requireStripeOneTimePayment()

    await verifyTestEnvironment(page, {
      requiredRealms: [REALM_ID],
      requiredUsers: ['admin@cas.com'],
    })

    await loginAsAdmin(page, { realmId: REALM_ID })

    adminRequest = await createAdminBearerContext(page, REALM_ID)
    const seedRequest = adminRequest
    await seedStripeConfig(seedRequest, REALM_ID, {
      publishableKey: secrets.stripe.publishableKey!,
      secretKey: secrets.stripe.secretKey!,
      webhookSecret: secrets.stripe.webhookSecret!,
    })
    demoLogger.testCode.log('[Live] ✓ Stripe config seeded + admin login')
  })

  test.afterEach(async ({ demoLogger }) => {
    // Close the buyer's browser context (its token family stays valid
    // server-side; only the browser side is released).
    await buyerBrowserContext?.close().catch(() => {})
    buyerBrowserContext = null

    // Best-effort credential cleanup; non-fatal.
    try {
      const apiRequest = adminRequest
      if (!apiRequest) {
        // beforeEach failed before building the admin context — nothing to clean.
        demoLogger.testCode.log('[Live] afterEach: no admin context (beforeEach failed early) — config cleanup skipped')
        return
      }
      for (const key of ['publishable_key', 'api_key', 'webhook_secret']) {
        await apiRequest.delete(`${BASE_URL}/api/configs/stripe/${key}`)
      }
      demoLogger.testCode.log('[Live] ✓ Stripe config cleanup complete')
      // Delete the per-run buyer so live runs don't accumulate users in the
      // admin realm (setup/teardown symmetry with the fresh-buyer creation).
      if (buyerUserIdForCleanup) {
        const delResp = await apiRequest.delete(`${BASE_URL}/api/users/${buyerUserIdForCleanup}`)
        demoLogger.testCode.log(`[Live] ✓ buyer user cleanup delete: ${delResp.status()}`)
        buyerUserIdForCleanup = null
      }
    } catch (error) {
      demoLogger.testCode.log(`[Live] ✗ Stripe config cleanup error: ${error}`)
      console.error('[cleanup] Stripe config cleanup error (non-fatal):', error)
    } finally {
      await adminRequest?.dispose()
      adminRequest = null
    }
  })

  test('US-PW-002 + US-PW-003 场景1 + US-PW-006 场景1: 真实 Stripe 支付授 role，第三方 RBAC 放行', async ({
    page,
    demoLogger,
  }) => {
    let mappingId = ''
    let attemptId = ''
    let apiKey: ApiKeyWithPermission
    let sessionToken = ''
    let allowedBefore = false
    let buyerPage: Page | null = null

    // Admin/billing APIs read only the Authorization: Bearer header (cookie
    // sessions were removed); reuse the bearer context built in beforeEach
    // (see the adminRequest note above).
    const apiRequest = adminRequest!

    await test.step('Given: 配置 one_time+role 授予映射并铸造第三方 RBAC key', async () => {
      const request = apiRequest

      // Sync real Stripe products so the one-time product mapping exists.
      const syncResp = await request.post(
        `${BASE_URL}/api/bill/entitlement-mappings/sync`,
        { data: { paymentProvider: 'stripe' } },
      )
      expect(syncResp.ok(), `sync failed: ${syncResp.status()}`).toBeTruthy()

      // Resolve the one-time mapping (must match the configured product id).
      const mapping = await findOneTimeMapping(request)
      mappingId = mapping.id

      // Provision the granted role + bind the builtin billing.view permission.
      const roleId = await ensureRoleAndGetId(request)
      await bindPermissionToRole(request, roleId)

      // Configure the mapping to grant this role on payment (batch PUT — the
      // only endpoint accepting the grantedRoleIds dimension).
      await configureGrantOnMapping(request, mappingId, roleId)

      // Mint a third-party RBAC key bound to admin-api-client (unscoped) with
      // the billing.view permission so /permission/check is permitted itself.
      const adminApiAppId = await resolveClientAppId(request, ADMIN_API_CLIENT_ID)
      apiKey = await createTestApiKeyWithPermission(
        page,
        BOUND_PERMISSION_NAME,
        Date.now(),
        REALM_ID,
        adminApiAppId,
        request,
      )

      // Fresh buyer per run. Two reasons a shared fixture user cannot work:
      // (1) one_time purchases are anti-repeat gated — a prior Succeeded
      // attempt for this mapping by the same user yields a 409 already_owned
      // (earlier live runs of us-pu-006 bought this exact product as the
      // realm admin); (2) the RBAC before/after contrast requires a user
      // with NO pre-existing roles — the realm admin already passes
      // {billing,view} via builtin admin roles, so allowedBefore would be
      // true and the gate assertion would be hollow.
      const buyerEmail = `pw003-buyer-${Date.now()}@demo.com`
      const buyerPassword = 'Passw0rd!live'
      const buyerResp = await request.post(`${BASE_URL}/api/users`, {
        data: { email: buyerEmail, password: buyerPassword, roleIds: [] },
      })
      expect(
        buyerResp.ok(),
        `create buyer failed: ${buyerResp.status()} ${await buyerResp.text().catch(() => '')}`,
      ).toBeTruthy()
      buyerUserIdForCleanup = ((await buyerResp.json()) as { id?: string }).id ?? null

      // Buyer session in a separate browser context: UI login, then capture
      // the live Bearer token from the wire on the purchase page.
      const browser = page.context().browser()
      if (!browser) {
        throw new Error('no Browser on the test context — cannot spawn buyer context')
      }
      // The buyer checkout happens on this hand-rolled context, so the
      // DEMO_BROWSER_PROXY must be threaded in explicitly — the test.use route
      // (applyHostedCheckoutBrowserProxy) only covers fixture-provided contexts.
      buyerBrowserContext = await browser.newContext(hostedCheckoutProxyContextOptions())
      buyerPage = await buyerBrowserContext.newPage()
      await loginWithCredentials(buyerPage, {
        realmId: REALM_ID,
        email: buyerEmail,
        password: buyerPassword,
      })
      sessionToken = await captureLiveUserToken(buyerPage, `/${REALM_ID}/user/purchase-points`)
    })

    await test.step('When: 购买前用户未通过该 role 的 RBAC 检查（基线）', async () => {
      const { status, body } = await makeExtApiRequest({
        apiKey: apiKey.apiKey,
        method: 'POST',
        path: '/permission/check',
        body: { accessToken: sessionToken, rules: [CHECK_RULE] },
      })
      expect(status, 'permission/check baseline must respond 200').toBe(200)
      allowedBefore = (body as { allowed?: boolean }).allowed === true
      console.log(`[US-PW-003 live] RBAC allowed BEFORE purchase: ${allowedBefore}`)
      // Load-bearing premise: the fresh buyer holds NO roles, so the gate
      // must reject BEFORE the purchase (otherwise the post-purchase flip
      // below proves nothing about the grant).
      expect(allowedBefore, 'fresh buyer must fail the RBAC gate before purchase').toBe(false)
    })

    await test.step('And: 发起真实 Stripe 一次性支付并填卡付款', async () => {
      // The BUYER creates their own payment attempt (self-service purchase
      // entry) — the attempt's user is who the webhook-driven grant targets.
      const buyerRequest = await createBearerApiContext(sessionToken)
      try {
        const { attemptId: id, checkoutUrl } = await createPaymentAttemptAndGetCheckoutUrl(
          buyerRequest,
          mappingId,
        )
        attemptId = id
        console.log(`[US-PW-003 live] Stripe checkout URL: ${checkoutUrl}`)

        await buyerPage!.goto(checkoutUrl, { waitUntil: 'domcontentloaded', timeout: 60000 })
        await waitForStripePaymentIframe(buyerPage!)
        await buyerPage!.waitForLoadState('networkidle', { timeout: 15000 }).catch(() => {})

        // Fill the Stripe test card (4242) and submit inside the hosted iframe.
        await fillStripeCardAndSubmit(buyerPage!)

        await buyerPage!.screenshot({ path: 'test-results/paywall-stripe-checkout-filled.png' })
        await buyerPage!.waitForTimeout(5000)
        demoLogger.testCode.log('[Live] ✓ one-time payment submitted')
      } finally {
        await buyerRequest.dispose()
      }
    })

    await test.step('Then: 等待支付成功（webhook 驱动履约，授 role）', async () => {
      // Wait for the BUYER's browser to land on the success URL (frontend
      // redirects on webhook completion). Tolerate a redirect to a non-success
      // URL — the authoritative check is the attempt status below.
      await buyerPage!.waitForURL(/\/billing\/success/, { timeout: 30000 }).catch(() => {
        console.log(`[US-PW-003 live] browser landed at ${buyerPage!.url()} (not /billing/success)`)
      })

      // Re-capture the buyer's token from the wire: the checkout redirect +
      // token dance may have rotated the family since the pre-purchase
      // capture, and both the attempt poll and the post-purchase RBAC check
      // below must run on a token that is valid NOW.
      sessionToken = await captureLiveUserToken(buyerPage!, `/${REALM_ID}/user/purchase-points`)

      // Poll the payment attempt until it reaches a terminal state. The role
      // grant fires as part of fulfillment, which is driven by the REAL Stripe
      // webhook (or, if the webhook is slow, this asserts the attempt
      // completed). GET /payment-attempts/{id} is SELF-SERVICE scoped ("You
      // can only view your own payment attempts" — 403 for anyone else,
      // including the realm admin), so the poll must run as the BUYER.
      const buyerPollRequest = await createBearerApiContext(sessionToken)
      const deadline = Date.now() + 60000
      let status = 'Pending'
      try {
        while (Date.now() < deadline) {
          const resp = await buyerPollRequest.get(
            `${BASE_URL}/api/bill/purchase/payment-attempts/${attemptId}`,
          )
          if (resp.ok()) {
            const data = await resp.json()
            status = data.status
            console.log(`[US-PW-003 live] attempt status: ${status}`)
            if (status === 'Succeeded') break
            if (status === 'Failed' || status === 'Expired') {
              throw new Error(`payment attempt reached terminal ${status}; role grant cannot proceed`)
            }
          } else {
            console.log(`[US-PW-003 live] attempt poll non-ok: ${resp.status()}`)
          }
          await new Promise((r) => setTimeout(r, 2000))
        }
      } finally {
        await buyerPollRequest.dispose().catch(() => {})
      }
      expect(status, `payment attempt must reach Succeeded (got ${status})`).toBe('Succeeded')
      demoLogger.testCode.log('[Live] ✓ payment attempt reached Succeeded (role fulfillment done)')
    })

    await test.step('And: 第三方 RBAC /permission/check 放行（US-PW-006 场景1，source-agnostic）', async () => {
      // The webhook-driven fulfillment attached the granted role to the buyer.
      // A third-party app gating with one RBAC call must now resolve allowed=true
      // for the role's bound permission. Poll briefly — the grant is async vs.
      // the attempt status flip.
      const deadline = Date.now() + 30000
      let allowed = allowedBefore
      while (Date.now() < deadline) {
        const { status, body } = await makeExtApiRequest({
          apiKey: apiKey.apiKey,
          method: 'POST',
          path: '/permission/check',
          body: { accessToken: sessionToken, rules: [CHECK_RULE] },
        })
        expect(status, 'permission/check post-purchase must respond 200').toBe(200)
        allowed = (body as { allowed?: boolean }).allowed === true
        if (allowed) break
        await new Promise((r) => setTimeout(r, 2000))
      }

      expect(
        allowed,
        'third-party RBAC must allow the buyer after the real Stripe payment ' +
          '(US-PW-003 grant + US-PW-006 gate)',
      ).toBe(true)
      demoLogger.testCode.log('[Live] ✓ RBAC allowed AFTER purchase (role granted by payment)')
    })
  })
})
