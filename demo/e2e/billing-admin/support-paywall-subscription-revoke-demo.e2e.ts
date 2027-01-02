// US-PW-005
// Webhook revoke deletes ONLY source='payment' rows (source isolation): a manual grant of the same role survives,
// and revoke is idempotent (NotFound = success). External sub id = demo-fulfill-${attemptId}; the refund webhook
// needs the INTERNAL subscription UUID, captured from the internal fulfill response (fulfillPayment discards it).
// realm-001 seed has no one_time mapping and billing_type is read-only, so 场景3 belongs to backend tests and
// 场景4 runs only when the configured mapping happens to be one_time, else skipped.

import {
  expect,
  type Page,
  type APIRequestContext,
  type Browser,
  type BrowserContext,
} from '@playwright/test'

import { SELECTORS } from '../selectors'
import { createBearerApiContext } from '../helpers/auth'
import { verifyTestEnvironment } from '../helpers/environment-setup'
import { LoginPage } from '../pages/login-page'
import { EntitlementMappingsPage } from '../pages/entitlement-mappings-page'
import { RolesPage } from '../pages/roles-page'
import { UnifiedLogger } from 'playwright-unified-logger'
import { makeExtApiRequest } from '../helpers/ext-api-helper'
import {
  createTestApiKeyWithPermission,
  type ApiKeyWithPermission,
} from '../helpers/billing/grant-points-helpers'
import { fulfillPayment } from '../helpers/billing/payment-simulation'
import {
  initiateMultiPriceCheckout,
  selectPriceCard,
} from '../helpers/billing/multi-price-purchase-helpers'
import {
  buildStripeSubscriptionDeletedPayload,
  buildStripeChargeRefundedPayload,
  buildCreemSubscriptionCanceledPayload,
  deliverStripeSubscriptionDeletedWebhook,
  deliverStripeChargeRefundedWebhook,
  deliverCreemSubscriptionCanceledWebhook,
} from '../helpers/billing/webhook-renewal-simulation'

import { test, cleanupTestData } from '../fixtures/demo-page.fixtures'

const TEST_REALM = 'realm-001'
const REALM_ADMIN_EMAIL = 'admin@realm-001.com'
const REALM_ADMIN_PASSWORD = 'password'
const REGULAR_USER_EMAIL = 'user@realm-001.com'
const REGULAR_USER_PASSWORD = 'password'

// billing.view is seed-provisioned in realm-001; bound to the role so /permission/check flips on revoke.
const TEST_ROLE_NAME = 'paywall-revoke-role-demo'
const BOUND_PERMISSION_NAME = 'billing.view'
const CHECK_RULE = { resource: 'billing', action: 'view' }

// admin-api-client is auto-provisioned per realm and treated as an admin/unscoped api-key identity.
// admin/unscoped api-key identity (ADMIN_API_CLIENT_ID).
const ADMIN_API_CLIENT_ID = 'admin-api-client'

interface SetupContext {
  apiKey: ApiKeyWithPermission
  priceKey: string
  mappingId: string
  billingType: string
  roleId: string
  userId: string
}
let setupCtx: SetupContext | null = null

test.beforeAll(async ({ browser }) => {
  const adminContext = await browser.newContext()
  const adminPage = await adminContext.newPage()
  const adminLogger = new UnifiedLogger(adminPage, 'DE-D02 support-paywall-revoke beforeAll')
  let apiContext: APIRequestContext | undefined

  try {
    await verifyTestEnvironment(adminPage, {
      requiredRealms: [TEST_REALM],
      requiredUsers: [REALM_ADMIN_EMAIL, REGULAR_USER_EMAIL],
    })

    const loginPage = new LoginPage(adminPage, adminLogger)
    await loginPage.loginAsAdmin(REALM_ADMIN_EMAIL, REALM_ADMIN_PASSWORD, TEST_REALM)
    apiContext = await createBearerApiContext(loginPage.getAccessToken())

    const rolesPage = new RolesPage(adminPage, adminLogger)
    await rolesPage.goto(TEST_REALM)
    if (!(await rolesPage.roleExists(TEST_ROLE_NAME))) {
      await rolesPage.createRole({
        name: TEST_ROLE_NAME,
        description: 'Payment-granted role for support-paywall US-PW-005 revoke demo',
      })
    }
    await rolesPage.clickPermissionsButton(TEST_ROLE_NAME)
    if (await rolesPage.isPermissionChecked(BOUND_PERMISSION_NAME)) {
      await rolesPage.cancelPermissions()
    } else {
      await rolesPage.setPermission(BOUND_PERMISSION_NAME, true)
      await rolesPage.savePermissions()
    }

    const roleId = await findRoleIdByName(apiContext, TEST_REALM, TEST_ROLE_NAME)
    if (!roleId) {
      throw new Error(
        `[DE-D02 beforeAll] could not resolve roleId for ${TEST_ROLE_NAME} after create`,
      )
    }

    const mappingsPage = new EntitlementMappingsPage(adminPage, adminLogger)
    await mappingsPage.goto(TEST_REALM)
    await mappingsPage.waitForDataLoaded()
    await mappingsPage.selectFirstProduct()

    const firstRow = mappingsPage.mappingDetailPanel
      .locator('[data-testid^="price-edit-row-"]')
      .first()
    await expect(firstRow).toBeVisible()
    const rowTestid = (await firstRow.getAttribute('data-testid')) ?? ''
    const priceKey = rowTestid.replace(/^price-edit-row-/, '')

    const billingTypeInput = mappingsPage.getPriceEditRow(priceKey).locator(
      `[data-testid="price-billing-type-${priceKey}"]`,
    )
    const billingTypeRaw = await billingTypeInput.inputValue().catch(() => '')
    const billingType = billingTypeRaw.toLowerCase().includes('one')
      ? 'one_time'
      : 'recurring'

    const { mappingId, grantedRoleIds } = await resolveMappingGrantState(
      apiContext,
      TEST_REALM,
      priceKey,
    )

    // Idempotent setup on API-persisted grantedRoleIds — NOT UI chips: loading
    // badges can't tell "not granted" from "not yet loaded", and re-selecting a
    // granted role no-ops, hanging saveChanges() on the disabled save button.
    if (!grantedRoleIds.includes(roleId)) {
      await mappingsPage.selectGrantedRoles(priceKey, [roleId])
      await mappingsPage.saveChanges()
    }

    const userId = await resolveUserIdByEmail(apiContext, TEST_REALM, REGULAR_USER_EMAIL)
    if (!userId) {
      throw new Error(
        `[DE-D02 beforeAll] could not resolve userId for ${REGULAR_USER_EMAIL}`,
      )
    }

    // RBAC api key bound to admin-api-client so /permission/check is unscoped.
    const adminApiAppId = await resolveClientAppId(apiContext, TEST_REALM, ADMIN_API_CLIENT_ID)
    const apiKey = await createTestApiKeyWithPermission(
      adminPage,
      BOUND_PERMISSION_NAME,
      Date.now(),
      TEST_REALM,
      adminApiAppId,
      apiContext,
    )

    setupCtx = {
      apiKey,
      priceKey,
      mappingId,
      billingType,
      roleId,
      userId,
    }
  } finally {
    // playwright-unified-logger holds a process-global console lock released only by finalize(); Playwright reuses
    // the worker across files, so leaving this un-finalized would break every later logger here.
    await adminLogger.finalize()
    await apiContext?.dispose()
    await adminContext.close()
  }
})

test.describe('[Billing Admin] Support Paywall — subscription role revoke (US-PW-005)', () => {
  test.beforeEach(async ({ page, loginPage }) => {
    await verifyTestEnvironment(page, {
      requiredRealms: [TEST_REALM],
      requiredUsers: [REGULAR_USER_EMAIL],
    })
    await loginPage.loginAsUser(REGULAR_USER_EMAIL, REGULAR_USER_PASSWORD, TEST_REALM)
  })

  test.afterEach(async ({ page, testStartTime }) => {
    await cleanupTestData(page, TEST_REALM, { timestamp: testStartTime })
  })

  test('US-PW-005 场景1: 订阅取消 webhook 撤销支付来源 role（幂等，手工授予保留）', async ({
    page,
    loginPage,
    request,
    browser,
  }) => {
    expect(setupCtx, 'beforeAll must have configured the grant mapping').not.toBeNull()
    const { apiKey, roleId, userId, mappingId, priceKey, billingType } = setupCtx!

    // Sub-flow A — payment-only arrangement: no manual grant, so allowed flips false.

    const sessionToken = loginPage.getAccessToken()

    let attemptId = ''
    let externalSubId = ''

    await test.step('Given: 清理用户残留的手工 test role 授予（确定性基线）', async () => {
      // The shared demo user may carry a manual test-role grant from a prior run, which would survive the webhook
      // (source isolation) and keep allowed=true. Remove only that role, preserving all others.
      const admin = await createAdminRequest(browser)
      try {
        const currentRoles = await readUserRoles(admin.request, TEST_REALM, userId)
        const filtered = currentRoles.filter((id) => id !== roleId)
        if (filtered.length !== currentRoles.length) {
          const resp = await admin.request.put(
            `${backendBaseUrl()}/api/users/${userId}/roles`,
            {
              headers: { 'Content-Type': 'application/json' },
              data: { roleIds: filtered },
            },
          )
          expect(
            resp.ok(),
            `baseline test-role clear must succeed: ${resp.status()}`,
          ).toBe(true)
        }
      } finally {
        await admin.request.dispose()
        await admin.ctx.close()
      }
    })

    await test.step('When: 购买 recurring+role 订阅，用户被授予支付来源 role', async () => {
      attemptId = await purchaseFirstMappingInline(page, TEST_REALM, {
        mappingId,
        priceKey,
        billingType,
      })
      expect(attemptId, 'payment attempt must be created').toBeTruthy()

      const result = await fulfillPayment(request, TEST_REALM, attemptId)
      expect(
        result.success,
        `payment fulfillment must succeed: ${result.error ?? ''}`,
      ).toBe(true)

      externalSubId = `demo-fulfill-${attemptId}`
      expect(externalSubId, 'external subscription id must be derivable').toBeTruthy()

      await expect(page.locator(SELECTORS.purchasePoints.stepComplete)).toBeVisible({
        timeout: 20000,
      })

      // US-PW-006 precondition anchor: allowed=true while the payment-granted role is held.
      const { status, body } = await makeExtApiRequest({
        apiKey: apiKey.apiKey,
        method: 'POST',
        path: '/permission/check',
        body: { accessToken: sessionToken, rules: [CHECK_RULE] },
      })
      expect(status, 'permission/check must respond 200 post-purchase').toBe(200)
      const resp = body as { allowed?: boolean }
      expect(
        resp.allowed,
        'user must be permitted via the payment-granted role before revoke',
      ).toBe(true)
    })

    let firstDeliveryStatus = 0

    await test.step('When: 投递 Stripe customer.subscription.deleted webhook（ImmediateCancel）', async () => {
      // cancel_at_period_end=false -> ImmediateCancel -> payment-source revoke.
      const payload = buildStripeSubscriptionDeletedPayload({
        eventId: `evt_cancel_${Date.now()}`,
        subscriptionId: externalSubId,
        userId,
        cancelAtPeriodEnd: false,
      })
      const result = await deliverStripeSubscriptionDeletedWebhook(request, TEST_REALM, payload)
      firstDeliveryStatus = result.status
      // 200 expected: NotFound on the revoke is idempotent-success; a 400 means signature/field/subscription problems.
      expect(
        result.ok,
        `cancel webhook must be accepted (200), got ${result.status}: ${result.body}`,
      ).toBe(true)
    })

    await test.step('Then: 支付来源 role 被撤销（permission/check allowed=false）', async () => {
      // Role-cache invalidation is async; poll briefly for propagation.
      const allowed = await pollPermissionAllowed(apiKey.apiKey, sessionToken, CHECK_RULE, false)
      expect(
        allowed,
        'payment-granted role must be revoked → permission/check allowed=false (US-PW-005 场景1)',
      ).toBe(false)
    })

    await test.step('And: 重复投递相同 eventId webhook 幂等（不产生二次错误，仍 false）', async () => {
      // Redeliver the same event shape; payment_event idempotency + NotFound revoke = idempotent-success.
      const payload = buildStripeSubscriptionDeletedPayload({
        eventId: `evt_cancel_${Date.now()}`,
        subscriptionId: externalSubId,
        userId,
        cancelAtPeriodEnd: false,
      })
      // Declared limitation: the eventId is NOT reused; the load-bearing assertion is role-revoke idempotency —
      // a second cancel delivery must not error or re-grant.
      const result = await deliverStripeSubscriptionDeletedWebhook(request, TEST_REALM, payload)
      expect(
        result.ok,
        `idempotent redelivery must not error (200), got ${result.status}: ${result.body}`,
      ).toBe(true)

      const allowed = await pollPermissionAllowed(apiKey.apiKey, sessionToken, CHECK_RULE, false)
      expect(
        allowed,
        'idempotent redelivery must keep the role revoked (allowed still false)',
      ).toBe(false)
      expect(firstDeliveryStatus, 'first delivery was 200').toBe(200)
    })

    // Sub-flow B — manual grant must survive the webhook (source isolation).

    await test.step('And: 手工授予同一 role 后投递 cancel webhook，手工授予保留（source 隔离）', async () => {
      // replace_user_roles writes source=NULL with client_id='admin-web-console'; its DELETE is scoped to that
      // client_id, so the webhook revoke (source='payment' only) cannot delete it.
      const admin = await createAdminRequest(browser)
      try {
        // replace_user_roles is a full REPLACE — pass the union so other manual roles (e.g. base `user`) survive.
        const currentRoles = await readUserRoles(admin.request, TEST_REALM, userId)
        const roleIds = currentRoles.includes(roleId)
          ? currentRoles
          : [...currentRoles, roleId]
        const granted = await manuallyGrantRoles(admin.request, TEST_REALM, userId, roleIds)
        expect(granted, 'manual role grant via admin PUT must succeed').toBe(true)

        const allowedAfterManual = await pollPermissionAllowed(
          apiKey.apiKey,
          sessionToken,
          CHECK_RULE,
          true,
        )
        expect(
          allowedAfterManual,
          'manual grant of the role must re-enable the permission (allowed=true)',
        ).toBe(true)

        const payload = buildStripeSubscriptionDeletedPayload({
          eventId: `evt_cancel_manual_${Date.now()}`,
          subscriptionId: externalSubId,
          userId,
          cancelAtPeriodEnd: false,
        })
        const result = await deliverStripeSubscriptionDeletedWebhook(request, TEST_REALM, payload)
        expect(
          result.ok,
          `cancel webhook after manual grant must be accepted (200), got ${result.status}: ${result.body}`,
        ).toBe(true)

        const roles = await readUserRoles(admin.request, TEST_REALM, userId)
        expect(
          roles,
          'manual grant must survive the cancel webhook (source isolation — US-PW-005)',
        ).toContain(roleId)

        const allowedAfterWebhook = await pollPermissionAllowed(
          apiKey.apiKey,
          sessionToken,
          CHECK_RULE,
          true,
        )
        expect(
          allowedAfterWebhook,
          'manual-granted permission must survive the cancel webhook (source isolation)',
        ).toBe(true)
      } finally {
        await admin.request.dispose()
        await admin.ctx.close()
      }
    })
  })

  test('US-PW-005 场景2: 退款 charge.refunded webhook 撤销支付来源 role', async ({
    page,
    loginPage,
    request,
    browser,
  }) => {
    expect(setupCtx, 'beforeAll must have configured the grant mapping').not.toBeNull()
    const { apiKey, roleId, userId, mappingId, priceKey, billingType } = setupCtx!

    const sessionToken = loginPage.getAccessToken()

    let attemptId = ''
    let internalSubId = ''

    await test.step('Given: 清理用户残留的手工 test role 授予（确定性基线）', async () => {
      const admin = await createAdminRequest(browser)
      try {
        const currentRoles = await readUserRoles(admin.request, TEST_REALM, userId)
        const filtered = currentRoles.filter((id) => id !== roleId)
        if (filtered.length !== currentRoles.length) {
          const resp = await admin.request.put(
            `${backendBaseUrl()}/api/users/${userId}/roles`,
            {
              headers: { 'Content-Type': 'application/json' },
              data: { roleIds: filtered },
            },
          )
          expect(
            resp.ok(),
            `baseline test-role clear must succeed: ${resp.status()}`,
          ).toBe(true)
        }
      } finally {
        await admin.request.dispose()
        await admin.ctx.close()
      }
    })

    await test.step('When: 购买 recurring+role 订阅并解析内部 subscription UUID', async () => {
      attemptId = await purchaseFirstMappingInline(page, TEST_REALM, {
        mappingId,
        priceKey,
        billingType,
      })
      expect(attemptId, 'payment attempt must be created').toBeTruthy()

      const fulfillResult = await fulfillAndCaptureSubscription(request, TEST_REALM, attemptId)
      expect(
        fulfillResult.success,
        `payment fulfillment must succeed: ${fulfillResult.error ?? ''}`,
      ).toBe(true)
      internalSubId = fulfillResult.subscriptionId ?? ''
      expect(
        internalSubId,
        'internal subscription UUID must be resolved from the fulfill response',
      ).toBeTruthy()

      await expect(page.locator(SELECTORS.purchasePoints.stepComplete)).toBeVisible({
        timeout: 20000,
      })

      const { status, body } = await makeExtApiRequest({
        apiKey: apiKey.apiKey,
        method: 'POST',
        path: '/permission/check',
        body: { accessToken: sessionToken, rules: [CHECK_RULE] },
      })
      expect(status, 'permission/check must respond 200 post-purchase').toBe(200)
      const resp = body as { allowed?: boolean }
      // Prior-run state possible; the load-bearing assertion is the post-refund flip to false.
      expect(typeof resp.allowed, 'allowed flag must be boolean').toBe('boolean')
    })

    await test.step('When: 投递 Stripe charge.refunded webhook（refundType=subscription）', async () => {
      // refundType defaults to 'subscription' -> ImmediateCancel -> revoke.
      const payload = buildStripeChargeRefundedPayload({
        eventId: `evt_refund_${Date.now()}`,
        chargeId: `ch_demo_${attemptId}`,
        amount: 1000,
        amountRefunded: 1000,
        userId,
        subscriptionId: internalSubId,
      })
      const result = await deliverStripeChargeRefundedWebhook(request, TEST_REALM, payload)
      expect(
        result.ok,
        `refund webhook must be accepted (200), got ${result.status}: ${result.body}`,
      ).toBe(true)
    })

    await test.step('Then: 支付来源 role 被撤销（permission/check allowed=false）', async () => {
      const allowed = await pollPermissionAllowed(apiKey.apiKey, sessionToken, CHECK_RULE, false)
      expect(
        allowed,
        'refund must revoke the payment-granted role → allowed=false (US-PW-005 场景2)',
      ).toBe(false)
    })
  })

  test('US-PW-005 场景4 对照: 一次性永久权益不被 cancel/refund webhook 撤销', async ({
    page,
    loginPage,
    request,
  }) => {
    expect(setupCtx, 'beforeAll must have configured the grant mapping').not.toBeNull()
    const { apiKey, userId, billingType, mappingId, priceKey } = setupCtx!

    if (billingType !== 'one_time') {
      test.skip(
        true,
        'no one_time+role mapping in realm-001 demo seed (DE-D01 gap); 场景4 deferred to backend tests',
      )
      return
    }

    const sessionToken = loginPage.getAccessToken()
    const attemptId = await purchaseFirstMappingInline(page, TEST_REALM, {
      mappingId,
      priceKey,
      billingType,
    })
    const result = await fulfillPayment(request, TEST_REALM, attemptId)
    expect(result.success, 'one_time purchase must fulfill').toBe(true)
    await expect(page.locator(SELECTORS.purchasePoints.stepComplete)).toBeVisible({
      timeout: 20000,
    })

    await test.step('When: 对一次性权益投递 cancel webhook（不应撤销永久 role）', async () => {
      // A one_time fulfill creates no subscription, so the cancel webhook cannot resolve a subscription row; the
      // subscription-scoped revoke cannot match the one_time grant (source_id=attempt_id). Role state, not HTTP, is asserted.
      const payload = buildStripeSubscriptionDeletedPayload({
        eventId: `evt_cancel_onetime_${Date.now()}`,
        subscriptionId: `demo-fulfill-${attemptId}`,
        userId,
        cancelAtPeriodEnd: false,
      })
      await deliverStripeSubscriptionDeletedWebhook(request, TEST_REALM, payload)
    })

    await test.step('Then: 一次性永久 role 仍被持有（permission/check allowed=true）', async () => {
      const allowed = await pollPermissionAllowed(apiKey.apiKey, sessionToken, CHECK_RULE, true)
      expect(
        allowed,
        'one_time permanent role must NOT be revoked by cancel webhook (US-PW-005 场景4)',
      ).toBe(true)
    })
  })
})

function backendBaseUrl(): string {
  return (
    process.env.API_BASE_URL ||
    process.env.BASE_URL?.replace(/:\d+/, ':8080') ||
    'http://localhost:8080'
  )
}

async function pollPermissionAllowed(
  apiKey: string,
  accessToken: string,
  rule: { resource: string; action: string },
  expected: boolean,
  timeoutMs = 8000,
): Promise<boolean> {
  const deadline = Date.now() + timeoutMs
  let lastAllowed: boolean | undefined
  while (Date.now() < deadline) {
    const { status, body } = await makeExtApiRequest({
      apiKey,
      method: 'POST',
      path: '/permission/check',
      body: { accessToken, rules: [rule] },
    })
    if (status === 200) {
      lastAllowed = (body as { allowed?: boolean }).allowed
      if (lastAllowed === expected) return lastAllowed
    }
    await new Promise((r) => setTimeout(r, 250))
  }
  return lastAllowed ?? false
}

async function purchaseFirstMappingInline(
  page: Page,
  realmId: string,
  mapping: Pick<SetupContext, 'mappingId' | 'priceKey' | 'billingType'>,
): Promise<string> {
  await page.evaluate(() => localStorage.removeItem('cas-purchase-flow'))
  await page.goto(`/${realmId}/user/purchase-points`)
  await expect(page.locator(SELECTORS.purchasePoints.page)).toBeVisible()

  const gridSelector = mapping.billingType === 'one_time'
    ? SELECTORS.purchasePriceCard.creditPacksGrid
    : SELECTORS.purchasePriceCard.subscriptionsGrid
  const card = page
    .locator(gridSelector)
    .locator(SELECTORS.purchasePriceCard.priceCard(mapping.priceKey))
  await expect(
    card,
    `configured ${mapping.billingType} mapping card ${mapping.priceKey} must be visible`,
  ).toBeVisible({ timeout: 10000 })

  const disabledReason = card.locator(
    SELECTORS.purchasePriceCard.priceCardReason(mapping.priceKey),
  )
  if (await disabledReason.isVisible().catch(() => false)) {
    const reason = (await disabledReason.textContent())?.trim() || 'unknown reason'
    throw new Error(
      `[DE-D02] configured ${mapping.billingType} mapping ${mapping.mappingId} is not purchasable: ${reason}`,
    )
  }

  await selectPriceCard(page, mapping.priceKey)
  await expect(page.locator(SELECTORS.purchasePoints.nextButton)).toBeEnabled()
  const checkoutResponse = await initiateMultiPriceCheckout(page, {
    mappingId: mapping.mappingId,
    paymentProvider: 'stripe',
  })
  if (!checkoutResponse.ok()) {
    const body = await checkoutResponse.text().catch(() => 'Unable to read response body')
    let bodyRequestId: string | undefined
    try {
      const parsed = JSON.parse(body) as { requestId?: string; request_id?: string }
      bodyRequestId = parsed.requestId ?? parsed.request_id
    } catch {
      // A non-JSON error body is still included verbatim below.
    }
    const requestId = checkoutResponse.headers()['x-request-id'] ?? bodyRequestId
    throw new Error(
      `[DE-D02] checkout failed: status=${checkoutResponse.status()} requestId=${requestId ?? 'unavailable'} body=${body}`,
    )
  }

  await page.goto(`/${realmId}/user/purchase-points`)
  await expect(page.locator(SELECTORS.purchasePoints.page)).toBeVisible()
  return extractAttemptId(page)
}

async function extractAttemptId(page: Page): Promise<string> {
  await page.waitForTimeout(2000)
  const attemptId = await page.evaluate(() => {
    const state = localStorage.getItem('cas-purchase-flow')
    if (state) {
      const parsed = JSON.parse(state)
      return parsed?.state?.attemptId ?? ''
    }
    return ''
  })
  if (!attemptId) throw new Error('[DE-D02] payment attempt id not found in localStorage')
  return attemptId
}

async function findRoleIdByName(
  request: APIRequestContext,
  realmId: string,
  roleName: string,
): Promise<string | null> {
  const resp = await request.get(`${backendBaseUrl()}/api/roles/define`)
  if (!resp.ok()) {
    throw new Error(
      `could not list roles in ${realmId}: ${resp.status()} ${await resp.text()}`,
    )
  }
  const body = await resp.json()
  const roles: { id: string; name: string }[] = Array.isArray(body) ? body : body.items ?? []
  const hit = roles.find((r) => r.name === roleName)
  return hit ? hit.id : null
}

async function resolveClientAppId(
  request: APIRequestContext,
  realmId: string,
  clientId: string,
): Promise<string> {
  const resp = await request.get(`${backendBaseUrl()}/api/client?page=0&pageSize=100`)
  if (!resp.ok()) {
    throw new Error(
      `could not list client apps in ${realmId}: ${resp.status()} ${await resp.text()}`,
    )
  }
  const body = await resp.json()
  const raw: unknown = Array.isArray(body)
    ? body
    : (body as { data?: unknown }).data ??
      (body as { items?: unknown }).items ??
      []
  const apps: { id: string; clientId?: string; client_id?: string }[] =
    Array.isArray(raw) ? raw : []
  const hit = apps.find((a) => (a.clientId ?? a.client_id) === clientId)
  if (!hit) {
    throw new Error(
      `client app ${clientId} not found in ${realmId}; available: ${apps.map((a) => a.clientId ?? a.client_id).join(', ')}`,
    )
  }
  return hit.id
}

// Mapping id + granted-role state from one lookup. grantedRoleIds is always
// serialized top-level (empty array when ungranted) on both the direct GET and
// the list fallback (EntitlementMappingResponse, backend/api-billing types.rs).
async function resolveMappingGrantState(
  request: APIRequestContext,
  realmId: string,
  priceKey: string,
): Promise<{ mappingId: string; grantedRoleIds: string[] }> {
  const direct = await request.get(
    `${backendBaseUrl()}/api/bill/entitlement-mappings/${priceKey}`,
  )
  if (direct.ok()) {
    const body = (await direct.json()) as { grantedRoleIds?: string[] }
    return { mappingId: priceKey, grantedRoleIds: body.grantedRoleIds ?? [] }
  }
  if (![400, 404].includes(direct.status())) {
    throw new Error(
      `could not resolve mapping ${priceKey} in ${realmId}: ${direct.status()} ${await direct.text()}`,
    )
  }
  const list = await request.get(`${backendBaseUrl()}/api/bill/entitlement-mappings`)
  if (!list.ok()) {
    throw new Error(
      `could not list mappings in ${realmId}: ${list.status()} ${await list.text()}`,
    )
  }
  const body = await list.json()
  const items: {
    id: string
    externalPriceId?: string | null
    external_price_id?: string | null
    externalProductId?: string
    external_product_id?: string
    grantedRoleIds?: string[]
  }[] = Array.isArray(body) ? body : body.items ?? []
  const hit = items.find(
    (m) =>
      m.id === priceKey ||
      m.externalPriceId === priceKey ||
      m.external_price_id === priceKey ||
      m.externalProductId === priceKey ||
      m.external_product_id === priceKey,
  )
  if (!hit) {
    throw new Error(`mapping ${priceKey} not found in ${realmId}`)
  }
  return { mappingId: hit.id, grantedRoleIds: hit.grantedRoleIds ?? [] }
}

async function resolveUserIdByEmail(
  request: APIRequestContext,
  realmId: string,
  email: string,
): Promise<string | null> {
  const resp = await request.get(
    `${backendBaseUrl()}/api/users?email=${encodeURIComponent(email)}`,
  )
  if (!resp.ok()) {
    throw new Error(
      `could not list users in ${realmId}: ${resp.status()} ${await resp.text()}`,
    )
  }
  const body = await resp.json()
  const raw: unknown = Array.isArray(body)
    ? body
    : (body as { data?: unknown }).data ??
      (body as { items?: unknown }).items ??
      (body as { users?: unknown }).users ??
      []
  const users: { id: string; email?: string }[] = Array.isArray(raw) ? raw : []
  const hit = users.find((u) => u.email === email)
  return hit ? hit.id : null
}

// fulfillPayment discards subscriptionId; this surfaces it for the refund webhook's herald_subscription_id.
async function fulfillAndCaptureSubscription(
  request: APIRequestContext,
  realmId: string,
  attemptId: string,
): Promise<{ success: boolean; subscriptionId?: string; error?: string }> {
  const apiKey = process.env.INTERNAL_API_KEY?.trim()
  if (!apiKey) {
    throw new Error(
      'INTERNAL_API_KEY is required for payment simulation (set in demo/.env.demo)',
    )
  }
  const base = process.env.BASE_URL || 'http://localhost:3000'
  try {
    const resp = await request.post(
      `${base}/api/internal/bill/purchase/payment-attempts/${attemptId}/fulfill`,
      {
        headers: {
          'Content-Type': 'application/json',
          'X-Internal-API-Key': apiKey,
        },
        data: {
          realmId,
          providerStatus: 'succeeded',
          providerTransactionId: `demo-fulfill-${attemptId}`,
          completedAt: new Date().toISOString(),
        },
        timeout: 10_000,
      }
    )
    if (resp.ok()) {
      const data = await resp.json()
      const subId = data?.subscriptionId ?? data?.subscription_id
      return { success: true, subscriptionId: subId }
    }
    const text = await resp.text().catch(() => '')
    return { success: false, error: `fulfill failed: ${resp.status()} - ${text}` }
  } catch (e) {
    return { success: false, error: e instanceof Error ? e.message : String(e) }
  }
}

// The browser context's own request has no credentials (Bearer token model — no session cookie), so log in and
// mint a Bearer context; caller must dispose the request and close the ctx.
async function createAdminRequest(
  browser: Browser,
): Promise<{ ctx: BrowserContext; request: APIRequestContext }> {
  const ctx = await browser.newContext()
  const adminPage = await ctx.newPage()
  const adminLogger = new UnifiedLogger(adminPage, 'DE-D02 admin-request')
  const loginPage = new LoginPage(adminPage, adminLogger)
  await loginPage.loginAsAdmin(REALM_ADMIN_EMAIL, REALM_ADMIN_PASSWORD, TEST_REALM)
  const request = await createBearerApiContext(loginPage.getAccessToken())
  return { ctx, request }
}

// replace_user_roles is a full REPLACE for admin-web-console — callers MUST pass the full desired role list.
async function manuallyGrantRoles(
  request: APIRequestContext,
  realmId: string,
  userId: string,
  roleIds: string[],
): Promise<boolean> {
  const resp = await request.put(
    `${backendBaseUrl()}/api/users/${userId}/roles`,
    { headers: { 'Content-Type': 'application/json' }, data: { roleIds } },
  )
  if (!resp.ok()) {
    const body = await resp.text().catch(() => '')
    throw new Error(
      `manual role grant via admin PUT failed for ${realmId}/${userId}: ${resp.status()} ${body}`,
    )
  }
  return true
}

// Fails loud: a silent [] once masked a 401 and built the role union on a false empty baseline.
async function readUserRoles(
  request: APIRequestContext,
  realmId: string,
  userId: string,
): Promise<string[]> {
  const resp = await request.get(`${backendBaseUrl()}/api/users/${userId}/roles`)
  if (!resp.ok()) {
    const body = await resp.text().catch(() => '')
    throw new Error(
      `admin GET user-roles failed for ${realmId}/${userId}: ${resp.status()} ${body}`,
    )
  }
  const body = await resp.json()
  const raw: unknown = Array.isArray(body)
    ? body
    : (body as { data?: unknown }).data ??
      (body as { roles?: unknown }).roles ??
      (body as { items?: unknown }).items ??
      []
  const roles: unknown = Array.isArray(raw) ? raw : (raw as { roles?: unknown }).roles ?? []
  if (!Array.isArray(roles)) return []
  return roles
    .map((r) => {
      if (typeof r === 'string') return r
      const obj = r as { id?: string; roleId?: string; role_id?: string }
      return obj.id ?? obj.roleId ?? obj.role_id ?? ''
    })
    .filter((id): id is string => Boolean(id))
}
