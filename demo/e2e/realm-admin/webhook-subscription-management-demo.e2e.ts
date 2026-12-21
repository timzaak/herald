/**
 * Webhook Subscription Management Demo Tests
 *
 * Covers the admin-side management line of outbound webhooks, mapped onto
 * US-WEP-001 (配置 Webhook 事件订阅):
 *
 *   - US-WEP-001 scenario 1 (new subscription succeeds; secret shown once):
 *     Test 1.
 *   - US-WEP-001 scenario 2 (private callback URL rejected): Test 4.
 *   - US-WEP-001 scenario 3 (disable and re-enable): Test 3 — the status
 *     transitions only; "no events while disabled, no backfill after
 *     re-enabling" is delivery behavior asserted by the backend scenario tests.
 *   - US-WEP-001 scenario 4 (no permission, no management): Test 7.
 *   - The remaining abilities the story's intent names — edit, rotate the
 *     signing secret, delete — plus the PRD's confirmation and one-time-reveal
 *     interactions: Tests 2, 5 and 6.
 *
 * User story: US-WEP-001 (docs/user-stories/integration/webhook-event-push.md).
 *
 * Callback URLs use the RFC 5737 documentation address 192.0.2.1: registration
 * requires a public address and rejects private/loopback ones, and an IP
 * literal needs no DNS. The address is unroutable, so nothing can receive an
 * event even if one were emitted — and none is: managing subscriptions is
 * outside the event catalogue.
 *
 * Acceptance assertions land on the list (the persisted subscription state)
 * and on API responses, never on auto-dismissing toasts.
 *
 * NOT-COVERED (explicitly declared):
 *   - US-WEP-002/003/004 (signed delivery, retries, auto-pause, consumer-side
 *     verification). Delivery needs a receiver reachable on a public address,
 *     which the demo environment cannot expose; these are asserted by the
 *     backend webhook scenario tests and the SDK signature-verification tests.
 *   - The paused state and its "View reason" popover: `paused` is system-set
 *     only, so no management action reaches it without a failing delivery.
 *   - Server-side rejection of a hostname that resolves into a private
 *     address (needs external DNS); Test 4 covers the inline check.
 *
 * @see frontend/src/routes/$realmId/manage/webhooks.index.tsx (list wiring)
 * @see frontend/src/components/webhooks/ (demo-pinned testids)
 */

import { expect, test, cleanupTestData } from '../fixtures/demo-page.fixtures'
import type { APIRequestContext, Page, Request } from '@playwright/test'
import type { UnifiedLogger } from 'playwright-unified-logger'
import { createBearerApiContext, DEMO_ADMIN, DEMO_USERS } from '../helpers/auth'
import { verifyTestEnvironment } from '../helpers/environment-setup'
import type { LoginPage } from '../pages/login-page'
import {
  deleteWebhookSubscriptionsViaApi,
  listWebhookSubscriptionsViaApi,
  webhookSubscriptionsApiUrl,
  WebhooksPage,
  type WebhookEventCategory,
} from '../pages/webhooks-page'

// Demo callback URLs: public (so registration accepts them), unique per run
// (a realm enforces uniqueness per URL), and recognizable so cleanup can tell
// them from any subscription an operator created by hand.
const DEMO_CALLBACK_BASE = 'https://192.0.2.1/herald-demo/webhooks'
const demoCallbackUrl = (testStartTime: number, label: string): string =>
  `${DEMO_CALLBACK_BASE}/${testStartTime}-${label}`

// `whsec_` + 32 random bytes, base64url without padding.
const SECRET_PATTERN = /^whsec_[A-Za-z0-9_-]{43}$/

const PRIVATE_CALLBACK_URLS: ReadonlyArray<readonly [string, string]> = [
  ['localhost', 'http://localhost:9/callback'],
  ['loopback', 'http://127.0.0.1:9/callback'],
  ['private range', 'http://192.168.1.10/callback'],
]

// Admin API context of the running test, for the afterEach sweep. Null when
// the test never got as far as logging in as admin (or logs in as a user).
let adminApi: APIRequestContext | null = null

test.describe('[Realm Admin] Webhook Subscription Management Demo Tests', () => {
  test.beforeEach(async ({ page }) => {
    adminApi = null
    await verifyTestEnvironment(page, {
      requiredRealms: [DEMO_ADMIN.realmId],
      requiredUsers: [DEMO_ADMIN.email],
    })
  })

  test.afterEach(async ({ page, testStartTime }) => {
    // Subscriptions are unknown to the runner's generic cleanup, so sweep the
    // ones this demo created; best-effort, to keep a failed test's own error.
    if (adminApi) {
      await deleteWebhookSubscriptionsViaApi(adminApi, DEMO_CALLBACK_BASE)
        .catch((error) => {
          console.warn(`[Webhooks Demo] Subscription sweep failed: ${error}`)
        })
        .finally(() => adminApi?.dispose())
    }
    await cleanupTestData(page, DEMO_ADMIN.realmId, {
      keepUsers: [DEMO_ADMIN.email],
      timestamp: testStartTime,
    })
  })

  // Test 1: Create Subscription (US-WEP-001 scenario 1)
  test('Create Subscription: the signing secret is shown once (US-WEP-001 scenario 1)', async ({
    page,
    loginPage,
    demoLogger,
    testStartTime,
  }) => {
    const endpointUrl = demoCallbackUrl(testStartTime, 'create')
    const { webhooksPage } = await loginAdminAndOpenWebhooks(loginPage, page, demoLogger)
    let secret = ''

    await test.step('When: the admin starts a new subscription from the list', async () => {
      await webhooksPage.clickAddButton()
      await expect(webhooksPage.pageTitle).toHaveText('New Webhook Subscription')
    })

    await test.step('When: register a public callback URL for user lifecycle + role events', async () => {
      await webhooksPage.fillSubscriptionForm({
        endpointUrl,
        eventCategories: ['user_lifecycle', 'role_events'],
      })
      await webhooksPage.saveForm()
    })

    await test.step('Then: the signing secret is revealed in full, this once', async () => {
      await webhooksPage.waitForRevealPage()
      await expect(webhooksPage.pageTitle).toHaveText('Signing Secret')

      secret = await webhooksPage.getRevealedSecret()
      expect(secret).toMatch(SECRET_PATTERN)

      await webhooksPage.copySecret()
      await webhooksPage.returnToListFromReveal()
    })

    await test.step('Then: the list shows it active, with the chosen categories and only a secret hint', async () => {
      const row = await webhooksPage.waitForSubscription(endpointUrl)
      await webhooksPage.expectStatus(row, 'active')
      expect(await webhooksPage.getCategoryLabels(row)).toEqual(['User Lifecycle', 'Role Events'])
      expect(await webhooksPage.getSecretHint(row)).toBe(`…${secret.slice(-4)}`)
    })
  })

  test('Edit Subscription: callback URL and event categories', async ({
    page,
    loginPage,
    demoLogger,
    testStartTime,
  }) => {
    const endpointUrl = demoCallbackUrl(testStartTime, 'edit')
    const updatedUrl = demoCallbackUrl(testStartTime, 'edit-updated')
    const { webhooksPage } = await loginAdminAndOpenWebhooks(loginPage, page, demoLogger)

    let secret = ''
    await test.step('Given: an active subscription on user lifecycle + role events', async () => {
      secret = await createSubscriptionViaUi(webhooksPage, endpointUrl, [
        'user_lifecycle',
        'role_events',
      ])
    })

    await test.step('When: the admin opens it for editing', async () => {
      const row = await webhooksPage.waitForSubscription(endpointUrl)
      await webhooksPage.gotoEditPage(row)
      await expect(webhooksPage.pageTitle).toHaveText('Edit Webhook Subscription')
    })

    await test.step('Then: the form is pre-filled and shows the status and secret hint', async () => {
      expect(await webhooksPage.getFormValues()).toEqual({
        endpointUrl,
        eventCategories: ['user_lifecycle', 'role_events'],
      })
      await expect(webhooksPage.formStatusBadge).toHaveText('active')
      expect(await webhooksPage.getFormSecretHint()).toBe(`…${secret.slice(-4)}`)
    })

    await test.step('When: switch the callback URL and swap role events for subscription lifecycle', async () => {
      await webhooksPage.fillSubscriptionForm({
        endpointUrl: updatedUrl,
        eventCategories: ['user_lifecycle', 'subscription_lifecycle'],
      })
      await webhooksPage.saveForm()
    })

    await test.step('Then: the list reflects the new URL and categories; the secret is untouched', async () => {
      await webhooksPage.waitForReady()
      await webhooksPage.waitForSubscriptionToBeGone(endpointUrl)
      const row = await webhooksPage.waitForSubscription(updatedUrl)
      expect(await webhooksPage.getCategoryLabels(row)).toEqual([
        'User Lifecycle',
        'Subscription Lifecycle',
      ])
      expect(await webhooksPage.getSecretHint(row)).toBe(`…${secret.slice(-4)}`)
    })
  })

  // Test 3: Disable and Re-Enable (US-WEP-001 scenario 3)
  test('Disable and Re-Enable a Subscription (US-WEP-001 scenario 3)', async ({
    page,
    loginPage,
    demoLogger,
    testStartTime,
  }) => {
    const endpointUrl = demoCallbackUrl(testStartTime, 'status')
    const { webhooksPage } = await loginAdminAndOpenWebhooks(loginPage, page, demoLogger)

    await test.step('Given: an active subscription', async () => {
      await createSubscriptionViaUi(webhooksPage, endpointUrl, ['role_events'])
    })

    await test.step('When: the admin disables it from the list', async () => {
      const row = await webhooksPage.waitForSubscription(endpointUrl)
      await webhooksPage.setSubscriptionStatus(row, 'disabled')
      await webhooksPage.expectStatus(row, 'disabled')
    })

    await test.step('Then: it reads disabled on a freshly loaded list', async () => {
      // A fresh page load re-reads the stored state instead of trusting the
      // list the write just updated.
      await webhooksPage.goto()
      const row = await webhooksPage.waitForSubscription(endpointUrl)
      expect(await webhooksPage.getStatusText(row)).toBe('disabled')
    })

    await test.step('When: the admin re-enables it from the list', async () => {
      const row = await webhooksPage.waitForSubscription(endpointUrl)
      await webhooksPage.setSubscriptionStatus(row, 'active')
      await webhooksPage.expectStatus(row, 'active')
    })

    await test.step('Then: it is active again on a freshly loaded list', async () => {
      await webhooksPage.goto()
      const row = await webhooksPage.waitForSubscription(endpointUrl)
      expect(await webhooksPage.getStatusText(row)).toBe('active')
    })
  })

  // Test 4: Private Callback URL Rejected (US-WEP-001 scenario 2)
  test('Private Callback URL Is Rejected Before Submission (US-WEP-001 scenario 2)', async ({
    page,
    loginPage,
    demoLogger,
  }) => {
    const { webhooksPage } = await loginAdminAndOpenWebhooks(loginPage, page, demoLogger)

    // Every create the page sends, for the whole test.
    const createRequests: Request[] = []
    const onCreateRequest = (request: Request): void => {
      if (request.method() === 'POST' && new URL(request.url()).pathname === '/api/webhooks') {
        createRequests.push(request)
      }
    }
    page.on('request', onCreateRequest)
    try {
      await test.step('Given: the admin is on the new-subscription form', async () => {
        await webhooksPage.clickAddButton()
        await expect(webhooksPage.pageTitle).toHaveText('New Webhook Subscription')
      })

      for (const [label, privateUrl] of PRIVATE_CALLBACK_URLS) {
        await test.step(`When: a ${label} address is submitted`, async () => {
          await webhooksPage.fillSubscriptionForm({
            endpointUrl: privateUrl,
            eventCategories: ['role_events'],
          })
          await webhooksPage.clickSave()
        })

        await test.step(`Then: the ${label} address is rejected inline and nothing is sent`, async () => {
          await expect(webhooksPage.endpointUrlError).toHaveText(
            'Callback URL must be a publicly reachable address'
          )
          await expect(webhooksPage.formPage).toBeVisible()
          expect(createRequests).toHaveLength(0)
        })
      }

      await test.step('When: a public address is submitted without any event category', async () => {
        await webhooksPage.fillSubscriptionForm({
          endpointUrl: `${DEMO_CALLBACK_BASE}/no-category`,
          eventCategories: [],
        })
        await webhooksPage.clickSave()
      })

      await test.step('Then: at least one category is required and nothing is sent', async () => {
        await expect(webhooksPage.categoriesError).toHaveText(
          'Select at least one event category'
        )
        await expect(webhooksPage.formPage).toBeVisible()
        expect(createRequests).toHaveLength(0)
      })
    } finally {
      page.off('request', onCreateRequest)
    }
  })

  test('Rotate Signing Secret: confirmed, and the new secret is shown once', async ({
    page,
    loginPage,
    demoLogger,
    testStartTime,
  }) => {
    const endpointUrl = demoCallbackUrl(testStartTime, 'rotate')
    const { webhooksPage } = await loginAdminAndOpenWebhooks(loginPage, page, demoLogger)

    let originalSecret = ''
    await test.step('Given: an active subscription with its first secret', async () => {
      originalSecret = await createSubscriptionViaUi(webhooksPage, endpointUrl, ['role_events'])
    })

    await test.step('When: the admin opens the rotate confirmation and backs out', async () => {
      const row = await webhooksPage.waitForSubscription(endpointUrl)
      await webhooksPage.openRotateDialog(row)
      await expect(webhooksPage.rotateDialog).toContainText(
        'After rotation the old secret stops working immediately'
      )
      await expect(webhooksPage.rotateDialog).toContainText(endpointUrl)
      await webhooksPage.cancelRotate()
    })

    await test.step('Then: nothing rotated — the secret hint is unchanged', async () => {
      const row = await webhooksPage.waitForSubscription(endpointUrl)
      expect(await webhooksPage.getSecretHint(row)).toBe(`…${originalSecret.slice(-4)}`)
    })

    await test.step('When: the admin confirms the rotation', async () => {
      await webhooksPage.rotateSecret(await webhooksPage.waitForSubscription(endpointUrl))
    })

    await test.step('Then: a different secret is revealed, and a fresh visit never shows it again', async () => {
      const rotatedSecret = await webhooksPage.getRevealedSecret()
      expect(rotatedSecret).toMatch(SECRET_PATTERN)
      expect(rotatedSecret).not.toBe(originalSecret)

      // The secret travels in TanStack Router state (history.state) only. A
      // reload — and a goto to the SAME url, which Chromium also implements as
      // a state-preserving reload — rehydrates the current entry's state, so
      // the reveal page keeps showing the secret. Leave the entry first: goto
      // the list, then the reveal url as a genuinely fresh entry with no
      // state, which deterministically bounces back (US-WEP-001: the secret
      // is shown once).
      await page.goto(`/${DEMO_ADMIN.realmId}/manage/webhooks`)
      await page.goto(`/${DEMO_ADMIN.realmId}/manage/webhooks/reveal`)
      await webhooksPage.waitForReady()
      const row = await webhooksPage.waitForSubscription(endpointUrl)
      expect(await webhooksPage.getSecretHint(row)).toBe(`…${rotatedSecret.slice(-4)}`)
    })
  })

  test('Delete Subscription: confirmation required', async ({
    page,
    loginPage,
    demoLogger,
    testStartTime,
  }) => {
    const endpointUrl = demoCallbackUrl(testStartTime, 'delete')
    const { webhooksPage, adminApi } = await loginAdminAndOpenWebhooks(
      loginPage,
      page,
      demoLogger
    )

    await test.step('Given: an active subscription', async () => {
      await createSubscriptionViaUi(webhooksPage, endpointUrl, ['role_events'])
    })

    await test.step('When: the admin opens the delete confirmation and backs out', async () => {
      const row = await webhooksPage.waitForSubscription(endpointUrl)
      await webhooksPage.openDeleteDialog(row)
      await expect(webhooksPage.deleteDialog).toContainText(endpointUrl)
      await webhooksPage.cancelDelete()
    })

    await test.step('Then: the subscription is still listed', async () => {
      await webhooksPage.waitForSubscription(endpointUrl)
    })

    await test.step('When: the admin confirms the deletion', async () => {
      await webhooksPage.deleteSubscription(
        await webhooksPage.waitForSubscription(endpointUrl),
        endpointUrl
      )
    })

    await test.step('Then: it is gone from the list and from the realm', async () => {
      await webhooksPage.goto()
      await webhooksPage.waitForSubscriptionToBeGone(endpointUrl)

      const remaining = await listWebhookSubscriptionsViaApi(adminApi)
      expect(remaining.map((item) => item.endpointUrl)).not.toContain(endpointUrl)
    })
  })

  // Test 7: Regular User Locked Out (US-WEP-001 scenario 4)
  test('Regular User Cannot Manage Subscriptions (US-WEP-001 scenario 4)', async ({
    page,
    loginPage,
  }) => {
    const regularUser = DEMO_USERS.user1
    await verifyTestEnvironment(page, {
      requiredRealms: [DEMO_ADMIN.realmId],
      requiredUsers: [regularUser.email],
    })
    await loginPage.loginAsUser(regularUser.email, regularUser.password, DEMO_ADMIN.realmId)

    await test.step('Then: a direct management call is rejected', async () => {
      const userApi = await createBearerApiContext(loginPage.getAccessToken())
      try {
        const response = await userApi.get(webhookSubscriptionsApiUrl())
        expect([401, 403]).toContain(response.status())
      } finally {
        await userApi.dispose()
      }
    })

    await test.step('Then: the management page is out of reach', async () => {
      await page.goto(`/${DEMO_ADMIN.realmId}/manage/webhooks`)
      await expect(page).not.toHaveURL(/\/manage\/webhooks/)
      await expect(new WebhooksPage(page).container).toBeHidden()
    })
  })
})

/**
 * Log in as the realm admin, drop subscriptions an earlier run left behind,
 * and open Webhooks through the sidebar.
 */
async function loginAdminAndOpenWebhooks(
  loginPage: LoginPage,
  page: Page,
  demoLogger: UnifiedLogger
): Promise<{ webhooksPage: WebhooksPage; adminApi: APIRequestContext }> {
  await loginPage.loginAsAdmin(DEMO_ADMIN.email, DEMO_ADMIN.password, DEMO_ADMIN.realmId)
  adminApi = await createBearerApiContext(loginPage.getAccessToken())
  await deleteWebhookSubscriptionsViaApi(adminApi, DEMO_CALLBACK_BASE)

  const webhooksPage = new WebhooksPage(page, demoLogger)
  await webhooksPage.openFromSidebar()
  return { webhooksPage, adminApi }
}

/**
 * Create a subscription through the management page and return the secret
 * the reveal page showed.
 */
async function createSubscriptionViaUi(
  webhooksPage: WebhooksPage,
  endpointUrl: string,
  eventCategories: WebhookEventCategory[]
): Promise<string> {
  await webhooksPage.clickAddButton()
  await webhooksPage.fillSubscriptionForm({ endpointUrl, eventCategories })
  await webhooksPage.saveForm()
  await webhooksPage.waitForRevealPage()
  const secret = await webhooksPage.getRevealedSecret()
  await webhooksPage.returnToListFromReveal()
  return secret
}
