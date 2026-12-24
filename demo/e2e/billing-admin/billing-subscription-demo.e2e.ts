// US-BI-006

import { test, cleanupTestData, expect } from '../fixtures/demo-page.fixtures'
import { DEMO_ADMIN } from '../helpers/auth'
import { verifyTestEnvironment } from '../helpers/environment-setup'
import { ClientAppsPage } from '../pages/client-apps-page'
import { SELECTORS } from '../selectors'

test.describe('[Billing Admin] Subscription View Demo Tests', () => {
  test.beforeEach(async ({ page }) => {
    await verifyTestEnvironment(page, {
      requiredRealms: [DEMO_ADMIN.realmId],
      requiredUsers: [DEMO_ADMIN.email],
    })
  })

  test.afterEach(async ({ page, demoLogger, testStartTime }) => {
    await cleanupTestData(page, DEMO_ADMIN.realmId, {
      keepUsers: [DEMO_ADMIN.email],
      timestamp: testStartTime,
    })
    demoLogger.testCode.log('[Test] ✓ Test data cleaned up')
  })

  test.describe('US-BI-006: View Subscription List', () => {
    test('should view subscription page (no subscription)', async ({
      page,
      loginPage,
      demoLogger,
      testStartTime,
    }) => {
      const clientAppName = `Test Client App ${testStartTime}`

      await test.step('Given: 管理员已登录', async () => {
        await loginPage.loginAsAdmin(DEMO_ADMIN.email, 'password', DEMO_ADMIN.realmId)
      })

      await test.step('And: 已创建一个 Client App', async () => {
        // Create a client app first, as subscription page requires at least one client app
        const clientAppsPage = new ClientAppsPage(page, demoLogger)
        await clientAppsPage.goto(DEMO_ADMIN.realmId)

        await clientAppsPage.createClientApp({
          clientId: `test-app-${testStartTime}`,
          name: clientAppName,
          description: 'Test app for subscription demo',
          redirectUris: ['https://example.com/callback'],
        })
        demoLogger.testCode.log('[Test] ✓ Client app created')
      })

      await test.step('When: 访问 Subscription 页面', async () => {
        // Navigate the old path on purpose: /manage/subscription is a
        // redirect shim to /manage/billing/subscriptions.
        await page.goto(`/${DEMO_ADMIN.realmId}/manage/subscription`)
        await expect(page).toHaveURL(/\/manage\/billing\/subscriptions/)
        await expect(page.locator(SELECTORS.adminSubscriptionList.page)).toBeVisible()
        demoLogger.testCode.log('[Test] ✓ Subscription page loaded')
      })

      await test.step('Then: 验证页面显示订阅列表或无订阅空状态', async () => {
        // Seeded data may or may not include subscriptions, so either the table or the empty state passes.
        const subscriptionList = page.locator(SELECTORS.adminSubscriptionList.table)
        const emptyState = page.locator(SELECTORS.adminSubscriptionList.emptyState)
        await expect(subscriptionList.or(emptyState)).toBeVisible()
        demoLogger.testCode.log('[Test] ✓ Subscription list (or empty state) displayed')
      })
    })

    // Skipped scenes below need a subscription-creation API (or test-only endpoint) that does not exist yet.
  })

  // P2 TODO: US-BI-006 场景2 (按状态筛选) — 功能未实现，需订阅列表筛选功能。

  // P2 TODO: US-BI-006 场景3 (查看订阅详情) — 功能未实现，需订阅详情页面。

})
