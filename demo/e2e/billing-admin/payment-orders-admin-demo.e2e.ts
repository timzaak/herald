
import { expect } from '@playwright/test'

import { test, cleanupTestData } from '../fixtures/demo-page.fixtures'
import { loginWithCredentials } from '../helpers/auth'
import { verifyTestEnvironment } from '../helpers/environment-setup'
import {
  gotoAppPageWithInterruptRetry,
  initiatePurchaseFlow,
} from '../helpers/billing/unified-purchase-helpers'
import { fulfillPayment } from '../helpers/billing/payment-simulation'
import { SELECTORS } from '../selectors'

const REALM_ID = 'realm-001'
const ADMIN_EMAIL = 'admin@realm-001.com'
const USER_EMAIL = 'user@realm-001.com'
const PASSWORD = 'password'
const ORDERS_URL = `/${REALM_ID}/manage/billing/orders`

test.describe('[Billing Admin] 支付订单只读对账页', () => {
  test.beforeEach(async ({ page }) => {
    await verifyTestEnvironment(page, {
      requiredRealms: [REALM_ID],
      requiredUsers: [ADMIN_EMAIL, USER_EMAIL],
    })
    await loginWithCredentials(page, {
      realmId: REALM_ID,
      email: ADMIN_EMAIL,
      password: PASSWORD,
    })
  })

  test.afterEach(async ({ page, testStartTime }) => {
    await cleanupTestData(page, REALM_ID, { timestamp: testStartTime })
  })

  test('场景1: 从 Transactions 组进入订单页，对账筛选表单完整渲染', async ({
    page,
    demoLogger,
  }) => {
    await test.step('Given: 从侧边栏 Transactions 组进入 Payment Orders', async () => {
      // The Transactions group starts collapsed (only Authorization is open by default), so expand it first.
      await page.locator(SELECTORS.paymentOrders.sidebarGroupTrigger).click()
      await page.locator(SELECTORS.paymentOrders.sidebarMenu).click()
      await expect(page).toHaveURL(new RegExp(ORDERS_URL))
      await expect(page.locator(SELECTORS.paymentOrders.page)).toBeVisible()
    })

    await test.step('Then: 精确搜索 + provider/status/退款筛选控件全部渲染', async () => {
      await expect(
        page.locator(SELECTORS.paymentOrders.searchInput),
      ).toBeVisible()
      await expect(
        page.locator(SELECTORS.paymentOrders.providerSelect),
      ).toBeVisible()
      await expect(
        page.locator(SELECTORS.paymentOrders.statusSelect),
      ).toBeVisible()
      await expect(
        page.locator(SELECTORS.paymentOrders.refundedCheckbox),
      ).toBeVisible()
      await expect(
        page.locator(SELECTORS.paymentOrders.searchButton),
      ).toBeVisible()
      await expect(page.locator(SELECTORS.paymentOrders.resetButton)).toBeVisible()
    })

    await test.step('And: 列表区域渲染（seed 订单表格；空态视为异常并记录）', async () => {
      // The seeded realm should render the TABLE branch with real rows; the empty state is legal only after prior
            // cleanup removed seed orders, so it is recorded loudly instead of letting the or() branch pass silently.
      const table = page.locator(SELECTORS.paymentOrders.table)
      const empty = page.locator(SELECTORS.paymentOrders.empty)
      await expect(table.or(empty)).toBeVisible()
      if (await empty.isVisible()) {
        demoLogger.testCode.log(
          '[Billing Admin] WARNING: orders list rendered the empty state — seed purchases missing (verify demo seed health)',
        )
      } else {
        await expect(page.locator(SELECTORS.paymentOrders.anyRow).first()).toBeVisible()
      }
      await demoLogger.testCode.log('Orders page rendered with filter form')
    })
  })

  test('场景2+3: 按支付单号对账本测试创建的订单；状态/退款筛选确定性收窄', async ({
    page,
    request,
    demoLogger,
  }) => {
    let attemptId = ''

    await test.step('Given: 普通用户发起并完成一笔 Stripe 购买（内部履约 API）', async () => {
      await loginWithCredentials(page, {
        realmId: REALM_ID,
        email: USER_EMAIL,
        password: PASSWORD,
      })
      attemptId = await initiatePurchaseFlow(page, 'stripe', REALM_ID)
      expect(attemptId, 'stripe payment attempt must be created').toBeTruthy()

      const fulfillResult = await fulfillPayment(request, REALM_ID, attemptId)
      expect(
        fulfillResult.success,
        `payment fulfillment failed: ${fulfillResult.error ?? ''}`,
      ).toBe(true)
      await demoLogger.testCode.log(`Order created and fulfilled: ${attemptId}`)
    })

    await test.step('When: 管理员按支付单号精确搜索该订单', async () => {
      // The aborted Stripe checkout redirect can leave the tab mid-navigation; a goto in that window fails with
            // "interrupted by another navigation", hence the retry helper.
      await gotoAppPageWithInterruptRetry(page, `/${REALM_ID}/auth/login`)
      await loginWithCredentials(page, {
        realmId: REALM_ID,
        email: ADMIN_EMAIL,
        password: PASSWORD,
      })
      await page.goto(ORDERS_URL)
      await expect(page.locator(SELECTORS.paymentOrders.page)).toBeVisible()

      await page.locator(SELECTORS.paymentOrders.searchInput).fill(attemptId)
      await page.locator(SELECTORS.paymentOrders.searchButton).click()
      await expect(page).toHaveURL(new RegExp(`search=${attemptId}`))

      await expect(
        page.locator(SELECTORS.paymentOrders.orderRow(attemptId)),
      ).toBeVisible({ timeout: 15000 })
      await demoLogger.testCode.log(`Order found by payment reference: ${attemptId}`)
    })

    await test.step('Then: 详情对话框按 ?orderId= 深链展示该订单的全部对账区块', async () => {
      await page.locator(SELECTORS.paymentOrders.detailsButton(attemptId)).click()
      await expect(page).toHaveURL(new RegExp(`orderId=${attemptId}`))

      const dialog = page.locator(SELECTORS.paymentOrders.detailDialog)
      await expect(dialog).toBeVisible()
      await expect(dialog).toContainText(attemptId)

      // Every section renders even when empty (no-linked-records notice).
      for (const key of ['refunds', 'grants', 'roles', 'subscriptions', 'invoices'] as const) {
        await expect(
          dialog.locator(SELECTORS.paymentOrders.section(key)),
        ).toBeVisible()
      }

      // Closing the dialog clears the deep-link param, keeping the filters.
      await page.keyboard.press('Escape')
      await expect(page.locator(SELECTORS.paymentOrders.detailDialog)).toHaveCount(0)
      await expect(page).not.toHaveURL(/orderId=/)
      await demoLogger.testCode.log('Order detail dialog verified (all sections rendered)')
    })

    await test.step('And: status=Pending + 该单号必须为空（该订单已 Succeeded）', async () => {
      // This run's order is Succeeded — Pending must not surface it (filters match the attempt's own records).
      await page.locator(SELECTORS.paymentOrders.statusSelect).selectOption('Pending')
      await page.locator(SELECTORS.paymentOrders.searchButton).click()
      await expect(page).toHaveURL(/status=Pending/)
      await expect(page.locator(SELECTORS.paymentOrders.empty)).toBeVisible()
      await expect(
        page.locator(SELECTORS.paymentOrders.orderRow(attemptId)),
      ).toHaveCount(0)
    })

    await test.step('And: With refunds + 该单号必须为空（该订单无退款）', async () => {
      // Reset the status lane first (the form remounts per query change).
      await page.locator(SELECTORS.paymentOrders.statusSelect).selectOption('')
      await page.locator(SELECTORS.paymentOrders.refundedCheckbox).check()
      await page.locator(SELECTORS.paymentOrders.searchButton).click()
      await expect(page).toHaveURL(/refunded=true/)
      await expect(page).not.toHaveURL(/status=/)
      await expect(page.locator(SELECTORS.paymentOrders.empty)).toBeVisible()
      await expect(
        page.locator(SELECTORS.paymentOrders.orderRow(attemptId)),
      ).toHaveCount(0)
      await demoLogger.testCode.log('Status/refunded filters verified against this order')
    })
  })
})
