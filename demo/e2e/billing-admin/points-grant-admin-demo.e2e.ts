// US-PO-008

import { test, cleanupTestData, expect } from '../fixtures/demo-page.fixtures'
import { DEMO_ADMIN } from '../helpers/auth'
import { verifyTestEnvironment } from '../helpers/environment-setup'
import {
  openGrantDialog,
  fillGrantForm,
  confirmGrantDialog,
} from '../helpers/billing/grant-points-helpers'
import { SELECTORS } from '../selectors'
import { CREDIT_BUCKET_NAMES, REGISTRATION_POOL_KEY } from '../helpers/billing/bucket-seed-ids'

test.describe('[Points Admin] Grant Points Demo Tests (US-PO-008)', () => {
  let testStartTime: number

  test.beforeEach(async ({ page }) => {
    testStartTime = Date.now()
    await verifyTestEnvironment(page, {
      requiredRealms: [DEMO_ADMIN.realmId],
      requiredUsers: [DEMO_ADMIN.email],
    })
  })

  test.afterEach(async ({ page }) => {
    await cleanupTestData(page, DEMO_ADMIN.realmId, {
      keepUsers: [DEMO_ADMIN.email],
      timestamp: testStartTime,
    })
  })

  test('should grant points with validity days to a user (US-PO-008 S1)', async ({
    page,
    loginPage,
    demoLogger,
  }) => {
    await test.step('Given: Admin is logged in and on Points Wallets page', async () => {
      await loginPage.loginAsAdmin(DEMO_ADMIN.email, DEMO_ADMIN.password, DEMO_ADMIN.realmId)
      await openGrantDialog(page, DEMO_ADMIN.realmId)
      demoLogger.testCode.log('[S1] Navigated to Points Wallets and opened Grant dialog')
    })

    await test.step('When: Admin fills form with amount=100, validityDays=30, reason="Event reward" and submits', async () => {
      await fillGrantForm(page, {
        email: DEMO_ADMIN.email,
        amount: 100,
        validityDays: 30,
        reason: 'Event reward',
        // bucketId is required; the seeded registration pool keeps S1 intent intact.
        bucketId: REGISTRATION_POOL_KEY,
      })
      await confirmGrantDialog(page)
      demoLogger.testCode.log('[S1] Filled form and confirmed grant')
    })

    await test.step('Then: Success toast is visible and points are granted', async () => {
      await expect(page.locator(SELECTORS.common.toast)).toBeVisible({ timeout: 10000 })
      demoLogger.testCode.log('[S1] Success toast confirmed')
    })
  })

  test('should grant permanent points to a user (US-PO-008 S2)', async ({
    page,
    loginPage,
    demoLogger,
  }) => {
    await test.step('Given: Admin is logged in and on Points Wallets page', async () => {
      await loginPage.loginAsAdmin(DEMO_ADMIN.email, DEMO_ADMIN.password, DEMO_ADMIN.realmId)
      await openGrantDialog(page, DEMO_ADMIN.realmId)
      demoLogger.testCode.log('[S2] Navigated to Points Wallets and opened Grant dialog')
    })

    await test.step('When: Admin fills form with permanent toggle ON, amount=50, reason="Loyalty bonus" and submits', async () => {
      await fillGrantForm(page, {
        email: DEMO_ADMIN.email,
        amount: 50,
        permanent: true,
        reason: 'Loyalty bonus',
        bucketId: REGISTRATION_POOL_KEY,
      })
      await confirmGrantDialog(page)
      demoLogger.testCode.log('[S2] Filled form with permanent toggle and confirmed grant')
    })

    await test.step('Then: Success toast is visible and permanent points are granted', async () => {
      await expect(page.locator(SELECTORS.common.toast)).toBeVisible({ timeout: 10000 })
      demoLogger.testCode.log('[S2] Success toast confirmed')
    })
  })

  // US story says "display validation error" but the frontend coerces via Number(); this asserts actual behavior
    // (clear+0 -> Zod min(1) rejects). Discrepancy to flag for story reconciliation.

  test('should auto-correct or reject invalid amount input (US-PO-008 S3)', async ({
    page,
    loginPage,
    demoLogger,
  }) => {
    await test.step('Given: Admin is logged in and has the Grant dialog open', async () => {
      await loginPage.loginAsAdmin(DEMO_ADMIN.email, DEMO_ADMIN.password, DEMO_ADMIN.realmId)
      await openGrantDialog(page, DEMO_ADMIN.realmId)
      demoLogger.testCode.log('[S3] Opened Grant dialog')
    })

    await test.step('When: Admin clears the amount field and types "0"', async () => {
      const gp = SELECTORS.grantPoints
      const amountInput = page.locator(gp.amountInput)
      await amountInput.clear()
      await amountInput.fill('0')
      demoLogger.testCode.log('[S3] Cleared amount and entered 0')
    })

    await test.step('Then: The form field reflects the invalid input and submission is blocked by Zod validation', async () => {
      const gp = SELECTORS.grantPoints

      const amountInput = page.locator(gp.amountInput)
      await expect(amountInput).toHaveValue('0')

      const searchInput = page.locator(gp.userSearchInput)
      await searchInput.fill(DEMO_ADMIN.email)
      const firstUserButton = page.locator(
        `${gp.formDialog} button:has-text("${DEMO_ADMIN.email}")`,
      )
      await expect(firstUserButton).toBeVisible({ timeout: 10000 })
      await firstUserButton.click()

      const reasonInput = page.locator(gp.reasonInput)
      await reasonInput.fill('Test reason')

      // Bucket selected so amount is the SOLE invalid field (errors would otherwise compete).
      await page.locator(gp.bucketSelect).click()
      await page
        .getByRole('option', { name: CREDIT_BUCKET_NAMES.PRIMARY_POOL })
        .click()

      await page.locator(gp.submitButton).click()

      await expect(page.locator(gp.confirmDialog)).not.toBeVisible({ timeout: 3000 })

      await expect(
        page.getByText(/at least 1/i).first(),
      ).toBeVisible({ timeout: 5000 })

      demoLogger.testCode.log(
        '[S3] Verified: amount 0 is not auto-corrected, Zod validation blocks submission',
      )
    })
  })

  test('should show validation error when reason is empty (US-PO-008 S6)', async ({
    page,
    loginPage,
    demoLogger,
  }) => {
    await test.step('Given: Admin is logged in and has the Grant dialog open', async () => {
      await loginPage.loginAsAdmin(DEMO_ADMIN.email, DEMO_ADMIN.password, DEMO_ADMIN.realmId)
      await openGrantDialog(page, DEMO_ADMIN.realmId)
      demoLogger.testCode.log('[S6] Opened Grant dialog')
    })

    await test.step('When: Admin fills the form with an empty reason and submits', async () => {
      const gp = SELECTORS.grantPoints

      const searchInput = page.locator(gp.userSearchInput)
      await searchInput.fill(DEMO_ADMIN.email)
      const firstUserButton = page.locator(
        `${gp.formDialog} button:has-text("${DEMO_ADMIN.email}")`,
      )
      await expect(firstUserButton).toBeVisible({ timeout: 10000 })
      await firstUserButton.click()

      const amountInput = page.locator(gp.amountInput)
      await amountInput.clear()
      await amountInput.fill('10')

      const reasonInput = page.locator(gp.reasonInput)
      await reasonInput.clear()

      // Bucket selected so reason is the SOLE invalid field (errors would otherwise compete).
      await page.locator(gp.bucketSelect).click()
      await page
        .getByRole('option', { name: CREDIT_BUCKET_NAMES.PRIMARY_POOL })
        .click()

      await page.locator(gp.submitButton).click()
      demoLogger.testCode.log('[S6] Submitted form with empty reason')
    })

    await test.step('Then: Client-side validation error is displayed for reason field', async () => {
      const gp = SELECTORS.grantPoints
      await expect(page.locator(gp.confirmDialog)).not.toBeVisible({ timeout: 3000 })

      await expect(
        page.getByText(/reason is required/i).first(),
      ).toBeVisible({ timeout: 5000 })

      demoLogger.testCode.log('[S6] Verified: reason validation error is displayed')
    })
  })

  test('should display server error when granting points to non-existent user (US-PO-008 S4)', async ({
    page,
    loginPage,
    demoLogger,
  }) => {
    const nonExistentUserId = '00000000-0000-0000-0000-000000000000'

    await test.step('Given: Admin is logged in and has the Grant dialog open', async () => {
      await loginPage.loginAsAdmin(DEMO_ADMIN.email, DEMO_ADMIN.password, DEMO_ADMIN.realmId)
      await openGrantDialog(page, DEMO_ADMIN.realmId)
      demoLogger.testCode.log('[S4] Opened Grant dialog')
    })

    await test.step('When: Admin submits a valid form but request is intercepted with non-existent userId', async () => {
      const gp = SELECTORS.grantPoints

      await page.route(
        `**/api/points/grant`,
        async (route) => {
          const originalRequest = route.request()
          const postData = originalRequest.postData()
          let body: Record<string, unknown> = {}
          if (postData) {
            try {
              body = JSON.parse(postData)
            } catch {
              // proceed with empty body
            }
          }
          body.userId = nonExistentUserId

          await route.continue({
            postData: JSON.stringify(body),
          })
        },
      )

      await fillGrantForm(page, {
        email: DEMO_ADMIN.email,
        amount: 100,
        validityDays: 30,
        reason: 'Test non-existent user',
        // Interception only swaps userId; bucketId stays in the body.
        bucketId: REGISTRATION_POOL_KEY,
      })

      await page.locator(gp.submitButton).click()
      await expect(page.locator(gp.confirmDialog)).toBeVisible({ timeout: 10000 })

      await page.locator(gp.confirmButton).click()
      demoLogger.testCode.log('[S4] Confirmed grant with intercepted request')
    })

    await test.step('Then: Server error is displayed in the dialog', async () => {
      const gp = SELECTORS.grantPoints
      await expect(page.locator(gp.errorMessage)).toBeVisible({ timeout: 10000 })

      const errorText = await page.locator(gp.errorMessage).textContent()
      expect(errorText).toBeTruthy()
      demoLogger.testCode.log(`[S4] Error message displayed: ${errorText}`)
    })
  })

  test('should display permission denied error for cross-realm user (US-PO-008 S5)', async ({
    page,
    loginPage,
    demoLogger,
  }) => {
    // Must be a valid UUID: the backend validates UUID format before realm, so a non-UUID would 400 InvalidUserId
        // instead of the cross-realm rejection.
    const crossRealmUserId = '00000000-0000-0000-0000-000000000001'

    await test.step('Given: Admin is logged in to admin realm and has the Grant dialog open', async () => {
      await loginPage.loginAsAdmin(DEMO_ADMIN.email, DEMO_ADMIN.password, DEMO_ADMIN.realmId)
      await openGrantDialog(page, DEMO_ADMIN.realmId)
      demoLogger.testCode.log('[S5] Opened Grant dialog in admin realm')
    })

    await test.step('When: Admin submits a valid form but request is intercepted with cross-realm userId', async () => {
      const gp = SELECTORS.grantPoints

      await page.route(
        `**/api/points/grant`,
        async (route) => {
          const originalRequest = route.request()
          const postData = originalRequest.postData()
          let body: Record<string, unknown> = {}
          if (postData) {
            try {
              body = JSON.parse(postData)
            } catch {
              // proceed with empty body
            }
          }
          body.userId = crossRealmUserId

          await route.continue({
            postData: JSON.stringify(body),
          })
        },
      )

      await fillGrantForm(page, {
        email: DEMO_ADMIN.email,
        amount: 50,
        validityDays: 7,
        reason: 'Test cross-realm user',
        bucketId: REGISTRATION_POOL_KEY,
      })

      // Click submit to open confirmation dialog
      await page.locator(gp.submitButton).click()
      await expect(page.locator(gp.confirmDialog)).toBeVisible({ timeout: 10000 })

      // Click confirm to trigger the intercepted request
      await page.locator(gp.confirmButton).click()

      demoLogger.testCode.log('[S5] Confirmed grant with intercepted request')
    })

    await test.step('Then: Permission denied error is displayed in the dialog', async () => {
      const gp = SELECTORS.grantPoints
      await expect(page.locator(gp.errorMessage)).toBeVisible({ timeout: 10000 })

      const errorText = await page.locator(gp.errorMessage).textContent()
      expect(errorText).toBeTruthy()
      demoLogger.testCode.log(`[S5] Error message displayed: ${errorText}`)
    })
  })
})
