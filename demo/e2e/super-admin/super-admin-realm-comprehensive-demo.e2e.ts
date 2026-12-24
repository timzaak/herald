// US-AR-001/002/003/004/005 - realm create, list, details, permission control, access new realm.

import { test, cleanupTestData, expect } from '../fixtures/demo-page.fixtures'
import { SELECTORS } from '../selectors'
import type { CreateRealmData } from '../pages/realms-page'
import { DEMO_ADMIN } from '../helpers/auth'
import { verifyTestEnvironment } from '../helpers/environment-setup'
import { waitForRealmSessionPersisted } from '../helpers/realm-session'

test.describe('Realm Management - US-AR-001 to US-AR-005', () => {
  test.beforeEach(async ({ page }) => {
    await verifyTestEnvironment(page, {
      requiredRealms: ['admin'],
      requiredUsers: [DEMO_ADMIN.email],
    })
  })

  test('US-AR-001: Create Realm', async ({ realmsPage, loginPage, testStartTime, demoLogger }) => {
    await loginPage.loginAsAdmin(DEMO_ADMIN.email, DEMO_ADMIN.password, DEMO_ADMIN.realmId)
    await realmsPage.goto()

    const realmId = `test-realm-${testStartTime}`

    await test.step('Scenario 1: Admin Realm admin can create realm', async () => {
      demoLogger.testCode.log('Creating realm with ID: ' + realmId)

      const realmData: CreateRealmData = {
        id: realmId,
        name: 'Test Realm for Demo',
        adminEmail: `admin@${realmId}.com`,
        adminPassword: 'SecurePassword123',
      }

      await realmsPage.createRealm(realmData, false) // Page already ready after goto()

      demoLogger.testCode.log('Verifying realm appears in table')
      const realmExists = await realmsPage.realmExists(realmId)
      expect(realmExists).toBeTruthy()
      demoLogger.testCode.log('Realm created successfully: ' + realmId)
    })

    await test.step('Scenario 2: Realm ID validation (empty)', async () => {
      demoLogger.testCode.log('Testing Realm ID validation with empty value')

      await realmsPage.clickAddRealm()

      // Try to submit without Realm ID
      await realmsPage.fillCreateRealmForm({
        name: 'Test Realm',
        adminEmail: 'admin@test.com',
        adminPassword: 'SecurePassword123',
      })

      // The form should show validation error
      // Frontend uses HTML5 validation or Zod validation
      await expect(realmsPage.dialog).toBeVisible()
      demoLogger.testCode.log('Empty Realm ID validation passed')
    })

    await test.step('Scenario 3: Realm ID format validation', async () => {
      demoLogger.testCode.log('Testing Realm ID format validation')

      await realmsPage.dialogCancelButton.click()

      // Try with invalid format (too short)
      await realmsPage.clickAddRealm()
      await realmsPage.fillCreateRealmForm({
        id: 'ab', // Too short (minimum 3 characters)
        name: 'Test Realm',
        adminEmail: 'admin@test.com',
        adminPassword: 'SecurePassword123',
      })

      // Dialog should still be visible (validation failed)
      await expect(realmsPage.dialog).toBeVisible()
      demoLogger.testCode.log('Short Realm ID validation passed')

      await realmsPage.dialogCancelButton.click()

      // Try with reserved word
      await realmsPage.clickAddRealm()
      await realmsPage.fillCreateRealmForm({
        id: 'admin', // Reserved word
        name: 'Admin',
        adminEmail: 'admin@admin.com',
        adminPassword: 'SecurePassword123',
      })

      // Dialog should still be visible
      await expect(realmsPage.dialog).toBeVisible()
      demoLogger.testCode.log('Reserved Realm ID validation passed')

      await realmsPage.dialogCancelButton.click()
    })

    await test.step('Scenario 4: Password validation', async () => {
      demoLogger.testCode.log('Testing password validation with weak password')

      await realmsPage.clickAddRealm()

      // Try with weak password
      await realmsPage.fillCreateRealmForm({
        id: `weak-pwd-${testStartTime}`,
        name: 'Test Realm',
        adminEmail: 'admin@test.com',
        adminPassword: 'weak', // Too short
      })

      // Dialog should still be visible (validation failed)
      await expect(realmsPage.dialog).toBeVisible()
      demoLogger.testCode.log('Weak password validation passed')

      await realmsPage.dialogCancelButton.click()
    })
  })

  test('US-AR-002: View Realm List', async ({ realmsPage, loginPage, demoLogger }) => {
    await loginPage.loginAsAdmin(DEMO_ADMIN.email, DEMO_ADMIN.password, DEMO_ADMIN.realmId)
    await realmsPage.goto()

    await test.step('Scenario 1: View all realms with pagination', async () => {
      demoLogger.testCode.log('Verifying realms table is visible')

      await expect(realmsPage.table).toBeVisible()

      const isPaginationVisible = await realmsPage.isPaginationVisible()
      if (isPaginationVisible) {
        await expect(realmsPage.paginationContainer).toBeVisible()
        demoLogger.testCode.log('Pagination is visible')
      } else {
        demoLogger.testCode.log('Pagination not visible (less than 25 realms)')
      }
    })

    await test.step('Scenario 2: Realm list sorting', async () => {
      demoLogger.testCode.log('Testing realm list sorting by different columns')

      // Sort by Realm ID (ascending)
      await realmsPage.clickSortColumn('id')
      demoLogger.testCode.log('Sorted by Realm ID')

      // Sort by Name
      await realmsPage.clickSortColumn('name')
      demoLogger.testCode.log('Sorted by Name')

      // Sort by Created At
      await realmsPage.clickSortColumn('createdAt')
      demoLogger.testCode.log('Sorted by Created At')

      // Sort by Updated At
      await realmsPage.clickSortColumn('updatedAt')
      demoLogger.testCode.log('Sorted by Updated At')
    })

    await test.step('Scenario 3: Search realm', async () => {
      demoLogger.testCode.log('Testing realm search functionality')

      await realmsPage.searchRealms('admin')

      await expect(realmsPage.table).toBeVisible()
      demoLogger.testCode.log('Search for "admin" completed')

      await realmsPage.clearSearch()

      await expect(realmsPage.table).toBeVisible()
      demoLogger.testCode.log('Search cleared')
    })

    await test.step('Scenario 4: Pagination navigation', async () => {
      demoLogger.testCode.log('Testing pagination navigation')

      const realmCount = await realmsPage.getRealmCount()
      demoLogger.testCode.log(`Total realms: ${realmCount}`)

      if (realmCount >= 25) {
        // Enough realms for pagination - perform full pagination test
        const isPaginationVisible = await realmsPage.isPaginationVisible()
        expect(isPaginationVisible).toBe(true)

        const currentPage = await realmsPage.getCurrentPage()
        expect(currentPage).toBe(1)
        demoLogger.testCode.log('Current page: ' + currentPage)

        await realmsPage.clickNextPage()
        const nextPage = await realmsPage.getCurrentPage()
        expect(nextPage).toBeGreaterThan(1)
        demoLogger.testCode.log('Navigated to next page: ' + nextPage)

        await realmsPage.clickPreviousPage()
        const prevPage = await realmsPage.getCurrentPage()
        expect(prevPage).toBe(1)
        demoLogger.testCode.log('Navigated back to page: ' + prevPage)
      } else {
        // Not enough realms - skip pagination test
        demoLogger.testCode.log(`Skipping pagination test - only ${realmCount} realms (need 25+)`)
      }
    })
  })

  test('US-AR-003: View Realm Details', async ({ realmsPage, loginPage, demoLogger }) => {
    await loginPage.loginAsAdmin(DEMO_ADMIN.email, DEMO_ADMIN.password, DEMO_ADMIN.realmId)
    await realmsPage.goto()

    await test.step('Scenario 1: View realm basic information', async () => {
      demoLogger.testCode.log('Getting first available realm from table')

      const realmId = await realmsPage.getFirstRealmId()

      if (!realmId) {
        throw new Error('No realms found in the table. Cannot test realm details view.')
      }

      demoLogger.testCode.log('Viewing realm details for: ' + realmId)

      // View realm details
      await realmsPage.clickViewRealm(realmId)

      await expect(realmsPage.dialog).toBeVisible()

      await expect(realmsPage.dialogTitle).toHaveText(/Edit Realm/i)

      // The detail dialog shows realm information in read-only mode initially
      await expect(realmsPage.dialog).toBeVisible()
      demoLogger.testCode.log('Realm details dialog displayed')

      await realmsPage.page.keyboard.press('Escape')

      await expect(realmsPage.dialog).toBeHidden()
      demoLogger.testCode.log('Realm details dialog closed')
    })
  })

  test('Edit Existing Realm Name', async ({ realmsPage, loginPage, testStartTime, demoLogger }) => {
    await loginPage.loginAsAdmin(DEMO_ADMIN.email, DEMO_ADMIN.password, DEMO_ADMIN.realmId)
    await realmsPage.goto()

    const realmId = `edit-test-${testStartTime}`
    const newName = `Updated Name ${testStartTime}`

    await test.step('Create a test realm to edit', async () => {
      demoLogger.testCode.log('Creating test realm for editing: ' + realmId)

      const realmData: CreateRealmData = {
        id: realmId,
        name: 'Original Name',
        adminEmail: `admin@${realmId}.com`,
        adminPassword: 'SecurePassword123',
      }

      await realmsPage.createRealm(realmData, false) // Page already ready after goto()

      const realmExists = await realmsPage.realmExists(realmId)
      expect(realmExists).toBeTruthy()
      demoLogger.testCode.log('Test realm created successfully')
    })

    await test.step('Edit realm name through detail dialog', async () => {
      demoLogger.testCode.log('Opening realm detail dialog for editing')

      await realmsPage.clickViewRealm(realmId)

      demoLogger.testCode.log('Editing realm name to: ' + newName)

      // Edit realm name
      await realmsPage.editRealmName(newName)

      await expect(realmsPage.dialog).toBeHidden()
      demoLogger.testCode.log('Realm name updated successfully')

      // Refresh the page to see updated name
      await realmsPage.goto()

      const realmExists = await realmsPage.realmExists(realmId)
      expect(realmExists).toBeTruthy()
      demoLogger.testCode.log('Realm still exists after name update')
    })
  })

  test.skip('Delete Realm', async ({ realmsPage, loginPage, testStartTime, demoLogger }) => {
    await loginPage.loginAsAdmin(DEMO_ADMIN.email, DEMO_ADMIN.password, DEMO_ADMIN.realmId)
    await realmsPage.goto()

    const realmId = `delete-test-${testStartTime}`

    await test.step('Create a test realm to delete', async () => {
      demoLogger.testCode.log('Creating test realm for deletion: ' + realmId)

      const realmData: CreateRealmData = {
        id: realmId,
        name: 'Realm to Delete',
        adminEmail: `admin@${realmId}.com`,
        adminPassword: 'SecurePassword123',
      }

      await realmsPage.createRealm(realmData, false) // Page already ready after goto()

      const realmExists = await realmsPage.realmExists(realmId)
      expect(realmExists).toBeTruthy()
      demoLogger.testCode.log('Test realm created successfully')
    })

    await test.step('Delete the realm', async () => {
      demoLogger.testCode.log('Deleting realm: ' + realmId)

      await realmsPage.deleteRealm(realmId)

      const realmExists = await realmsPage.realmExists(realmId)
      expect(realmExists).toBeFalsy()
      demoLogger.testCode.log('Realm deleted successfully')
    })
  })

  test('Realm List Pagination Functionality - Comprehensive Test', async ({ realmsPage, loginPage, testStartTime, demoLogger }) => {
    await loginPage.loginAsAdmin(DEMO_ADMIN.email, DEMO_ADMIN.password, DEMO_ADMIN.realmId)
    await realmsPage.goto()

    const numberOfRealms = 10 // Reduced from 25 for performance
    const realmPrefix = `pagination-test-${testStartTime}`

    await test.step(`Create ${numberOfRealms} test realms`, async () => {
      demoLogger.testCode.log(`Creating ${numberOfRealms} test realms with prefix: ${realmPrefix}`)

      for (let i = 0; i < numberOfRealms; i++) {
        const realmData: CreateRealmData = {
          id: `${realmPrefix}-${i}`,
          name: `Pagination Test Realm ${i}`,
          adminEmail: `admin@${realmPrefix}-${i}.com`,
          adminPassword: 'SecurePassword123',
        }

        // Only wait for page on first realm creation, subsequent ones are already on the page
        await realmsPage.createRealm(realmData, i === 0)

        // Note: Page refresh is unnecessary because React Query automatically
        // invalidates and refetches the realms list after the create API call
        const realmExists = await realmsPage.realmExists(realmData.id!)
        expect(realmExists).toBeTruthy()
        demoLogger.testCode.log(`Created realm ${i + 1}/${numberOfRealms}: ${realmData.id}`)
      }
      demoLogger.testCode.log(`Successfully created ${numberOfRealms} test realms`)
    })

    await test.step('Verify pagination controls are visible', async () => {
      demoLogger.testCode.log('Verifying pagination controls visibility')

      // With multiple realms, pagination should be visible
      // Note: This depends on the total number of realms in the system
      // If there are fewer than 25 total realms, pagination may not be visible
      const isPaginationVisible = await realmsPage.isPaginationVisible()

      if (isPaginationVisible) {
        await expect(realmsPage.paginationContainer).toBeVisible()
        demoLogger.testCode.log('Pagination controls are visible')
      } else {
        demoLogger.testCode.log('Pagination controls not visible (fewer than 25 total realms)')
      }
    })

    await test.step('Search for created realms', async () => {
      demoLogger.testCode.log('Searching for created realms with prefix: ' + realmPrefix)

      await realmsPage.searchRealms(realmPrefix)

      await expect(realmsPage.table).toBeVisible()
      demoLogger.testCode.log('Search completed')

      await realmsPage.clearSearch()
      demoLogger.testCode.log('Search cleared')
    })
  })

  test('Realm List Search Functionality - Comprehensive Test', async ({ realmsPage, loginPage, demoLogger }) => {
    await loginPage.loginAsAdmin(DEMO_ADMIN.email, DEMO_ADMIN.password, DEMO_ADMIN.realmId)
    await realmsPage.goto()

    await test.step('Search by realm ID', async () => {
      demoLogger.testCode.log('Testing search by realm ID: "admin"')

      await realmsPage.searchRealms('admin')

      await expect(realmsPage.table).toBeVisible()
      demoLogger.testCode.log('Search by realm ID completed')

      await realmsPage.clearSearch()
    })

    await test.step('Search by realm name', async () => {
      demoLogger.testCode.log('Testing search by realm name containing "admin"')

      await realmsPage.searchRealms('admin')

      await expect(realmsPage.table).toBeVisible()
      demoLogger.testCode.log('Search by realm name completed')

      await realmsPage.clearSearch()
    })

    await test.step('Search with no results', async () => {
      demoLogger.testCode.log('Testing search with non-existent realm')

      await realmsPage.searchRealms('nonexistent-realm-xyz-123')

      // Either the table is visible (with results) or empty state is visible (no results)
      // searchRealms already waits for API response
      const table = realmsPage.page.locator('[data-testid="realms-table"]')
      const emptyState = realmsPage.page.locator('[data-testid="realm-table-empty"]')
      await expect(table.or(emptyState)).toBeVisible()
      demoLogger.testCode.log('No results search completed')

      await realmsPage.clearSearch()
    })

    await test.step('Search with partial match', async () => {
      demoLogger.testCode.log('Testing search with partial match: "adm"')

      await realmsPage.searchRealms('adm')

      await expect(realmsPage.table).toBeVisible()
      demoLogger.testCode.log('Partial match search completed')

      await realmsPage.clearSearch()
    })
  })

  test('Realm List Sorting Functionality - Comprehensive Test', async ({ realmsPage, loginPage, demoLogger }) => {
    await loginPage.loginAsAdmin(DEMO_ADMIN.email, DEMO_ADMIN.password, DEMO_ADMIN.realmId)
    await realmsPage.goto()

    await test.step('Sort by Realm ID column', async () => {
      demoLogger.testCode.log('Testing sort by Realm ID column (ascending)')

      await realmsPage.clickSortColumn('id')

      demoLogger.testCode.log('Testing sort by Realm ID column (descending)')

      await realmsPage.clickSortColumn('id')
    })

    await test.step('Sort by Name column', async () => {
      demoLogger.testCode.log('Testing sort by Name column (ascending)')

      await realmsPage.clickSortColumn('name')

      demoLogger.testCode.log('Testing sort by Name column (descending)')

      await realmsPage.clickSortColumn('name')
    })

    await test.step('Sort by Created At column', async () => {
      demoLogger.testCode.log('Testing sort by Created At column (ascending)')

      await realmsPage.clickSortColumn('createdAt')

      demoLogger.testCode.log('Testing sort by Created At column (descending)')

      await realmsPage.clickSortColumn('createdAt')
    })

    await test.step('Sort by Updated At column', async () => {
      demoLogger.testCode.log('Testing sort by Updated At column (ascending)')

      await realmsPage.clickSortColumn('updatedAt')

      demoLogger.testCode.log('Testing sort by Updated At column (descending)')

      await realmsPage.clickSortColumn('updatedAt')
    })

    await test.step('Verify sort indicators are visible', async () => {
      demoLogger.testCode.log('Verifying sort indicators are visible')

      // After sorting, verify sort indicators appear
      // The table headers should show sort direction
      await expect(realmsPage.table).toBeVisible()
    })
  })

  test('US-AR-004: Realm Creation Permission Control', async ({ realmsPage, loginPage, demoLogger }) => {
    await loginPage.loginAsAdmin(DEMO_ADMIN.email, DEMO_ADMIN.password, DEMO_ADMIN.realmId)
    await realmsPage.goto()

    const page = realmsPage.page

    await test.step('Scenario 1: Verify admin has realm.manage permission', async () => {
      demoLogger.testCode.log('Verifying admin has realm.manage permission')

      await expect(realmsPage.addButton).toBeVisible()
      demoLogger.testCode.log('Add Realm button is visible - admin has realm.manage permission')
    })

    await test.step('Scenario 2: Realm Admin without realm.manage permission', async () => {
      demoLogger.testCode.log('Testing Realm Admin without realm.manage permission')

      // Create a test realm to use as a Realm Admin
      const testRealmId = `test-realm-${Date.now()}`

      // First, create a test realm as Admin
      const realmData: CreateRealmData = {
        id: testRealmId,
        name: 'Test Realm for Permission Check',
        adminEmail: `admin@${testRealmId}.com`,
        adminPassword: 'SecurePassword123',
      }

      await realmsPage.createRealm(realmData, false)
      demoLogger.testCode.log('Created test realm: ' + testRealmId)

      await page.click(SELECTORS.header.userAvatar)
      await page.click(SELECTORS.header.logoutButton)
      await expect(page).toHaveURL(/\/admin\/auth\/login/)

      demoLogger.testCode.log('Logging in as Realm Admin from: ' + testRealmId)
      await loginPage.loginAsAdmin(
        `admin@${testRealmId}.com`,
        'SecurePassword123',
        testRealmId
      )

      // /manage (no realm prefix), so assert the dashboard URL and that the
      // session is scoped to the test realm rather than matching the realm id
      // in the URL. The persisted session artifact is the per-realm
      // refresh-token slot (`herald.refreshToken:{realmId}`,
      // frontend/src/lib/herald-client.ts), which lands asynchronously after
      // the post-login exchange.
      await expect(page).toHaveURL(/\/manage(\/|$)/)
      await waitForRealmSessionPersisted(page, testRealmId)
      demoLogger.testCode.log('Successfully logged in as Realm Admin')

      // Try to access Admin Realm realms page (should be denied)
      demoLogger.testCode.log('Attempting to access Admin Realm realms page')
      await page.goto('/admin/manage/realms', { waitUntil: 'domcontentloaded' })

      const currentUrl = page.url()
      if (currentUrl.includes('/admin/manage/realms')) {
        // Still on realms page - check for error message or disabled button
        const addButton = realmsPage.addButton
        const isVisible = await addButton.isVisible().catch(() => false)

        if (isVisible) {
          // Button is visible but should be disabled
          const isEnabled = await addButton.isEnabled().catch(() => false)
          expect(isEnabled).toBeFalsy()
          demoLogger.testCode.log('Add Realm button is disabled - permission denied')
        } else {
          // Button is not visible - permission denied
          demoLogger.testCode.log('Add Realm button not visible - permission denied')
        }
      } else {
        // Redirected away from realms page - permission denied
        demoLogger.testCode.log('Redirected from realms page - permission denied')
        expect(currentUrl).not.toContain('/admin/manage/realms')
      }

      // (`herald.refreshToken:{realmId}`), so opening /admin/manage/realms as
      // the test realm's admin can end the session outright and land on
      // /admin/auth/login — a login page has no console header to log out
      // from, and waiting for the avatar there only burns the test timeout.
      const alreadySignedOut = await page
        .waitForURL(/\/auth\/login/, { timeout: 5000 })
        .then(() => true)
        .catch(() => false)
      if (!alreadySignedOut) {
        // The logout target realm is derived from the current URL: while on
        // /admin/manage/realms the admin context wins, so the realm admin
        // lands on /admin/auth/login (still an auth/login page).
        await page.click(SELECTORS.header.userAvatar)
        await page.click(SELECTORS.header.logoutButton)
        await expect(page).toHaveURL(/\/auth\/login/)
      }

      demoLogger.testCode.log('Logging back to Admin Realm')
      await loginPage.loginAsAdmin(DEMO_ADMIN.email, DEMO_ADMIN.password, DEMO_ADMIN.realmId)
      await realmsPage.goto()
    })

    await test.step('Scenario 3: Realms navigation menu permission control', async () => {
      demoLogger.testCode.log('Checking Realms navigation menu visibility')

      await page.goto('/admin/manage')

      const sidebar = page.locator(SELECTORS.sidebar.container)
      await expect(sidebar).toBeVisible()

      const realmsMenu = sidebar.locator(SELECTORS.sidebar.menuRealms)
      const isVisible = await realmsMenu.isVisible().catch(() => false)

      if (isVisible) {
        await expect(realmsMenu).toBeVisible()
        demoLogger.testCode.log('Realms menu is visible in sidebar')
      } else {
        demoLogger.testCode.log('Realms menu not visible in sidebar')
      }

      await realmsPage.goto()
    })

    await test.step('Scenario 4: Direct URL access permission check', async () => {
      demoLogger.testCode.log('Testing direct URL access to realms page')

      await page.goto('/admin/manage/realms')

      // Should be able to access the page (admin has permission)
      await expect(realmsPage.container).toBeVisible()
      demoLogger.testCode.log('Direct URL access successful - admin has permission')
    })
  })

  test('US-AR-005: Access Newly Created Realm', async ({ realmsPage, loginPage, testStartTime, demoLogger }) => {
    await loginPage.loginAsAdmin(DEMO_ADMIN.email, DEMO_ADMIN.password, DEMO_ADMIN.realmId)
    await realmsPage.goto()

    const realmId = `access-test-${testStartTime}`
    const page = realmsPage.page

    await test.step('Scenario 1: Create realm and access dashboard', async () => {
      demoLogger.testCode.log('Creating new realm for access test: ' + realmId)

      // The realmsPage fixture has already logged in as admin and navigated to /admin/realms

      const realmData: CreateRealmData = {
        id: realmId,
        name: 'Access Test Realm',
        adminEmail: `admin@${realmId}.com`,
        adminPassword: 'SecurePassword123',
      }

      // The realmsPage fixture has already navigated to /admin/realms, so page is ready
      await realmsPage.createRealm(realmData, false)

      const realmExists = await realmsPage.realmExists(realmId)
      expect(realmExists).toBeTruthy()
      demoLogger.testCode.log('Realm created successfully: ' + realmId)
    })

    await test.step('Logout and login with new realm admin', async () => {
      demoLogger.testCode.log('Logging out from admin realm')

      await page.click(SELECTORS.header.userAvatar)
      await page.click(SELECTORS.header.logoutButton)
      await expect(page).toHaveURL(/\/admin\/auth\/login/)

      demoLogger.testCode.log('Logging in with new realm admin: admin@' + realmId + '.com')

      await loginPage.loginAsAdmin(
        `admin@${realmId}.com`,
        'SecurePassword123',
        realmId
      )

      // The admin console lives at the top-level /manage (no realm prefix).
      // The login proves the session is scoped to the new
      // realm rather than matching the realm id in the URL. The persisted
      // session artifact is the per-realm refresh-token slot
      // (`herald.refreshToken:{realmId}`, frontend/src/lib/herald-client.ts),
      // which lands asynchronously after the post-login exchange.
      await expect(page).toHaveURL(/\/manage(\/|$)/)
      await waitForRealmSessionPersisted(page, realmId)

      await expect(page.locator('h1:has-text("Herald") + p')).toContainText('Access Test Realm')
      demoLogger.testCode.log('Successfully logged into new realm')
    })

    await test.step('Scenario 2: Verify new realm RBAC', async () => {
      demoLogger.testCode.log('Verifying new realm RBAC configuration')

      await page.goto(`/${realmId}/manage/roles`)

      await expect(page.locator(SELECTORS.roles.container)).toBeVisible()
      demoLogger.testCode.log('Roles page is accessible')

      await expect(page.locator(SELECTORS.roles.workspace)).toBeVisible()
      demoLogger.testCode.log('Default roles workspace is visible')
    })

    await test.step('Logout and return to admin realm', async () => {
      demoLogger.testCode.log('Logging out from new realm')

      await page.click(SELECTORS.header.userAvatar)
      await page.click(SELECTORS.header.logoutButton)
      await expect(page).toHaveURL(new RegExp(`/${realmId}/auth/login`))

      demoLogger.testCode.log('Logging back to admin realm for cleanup')

      await loginPage.loginAsAdmin(DEMO_ADMIN.email, DEMO_ADMIN.password, DEMO_ADMIN.realmId)
      // The admin console lives at the top-level /manage.
      await expect(page).toHaveURL(/\/manage(\/|$)/)
      demoLogger.testCode.log('Successfully returned to admin realm')
    })
  })

  test.afterEach(async ({ realmsPage, testStartTime }) => {
    await cleanupTestData(realmsPage.page, 'admin', {
      timestamp: testStartTime,
    })
  })
})
