import { test, cleanupTestData, expect } from '../fixtures/demo-page.fixtures'
import { SELECTORS } from '../selectors'
import { DEMO_ADMIN, logout } from '../helpers/auth'
import { verifyTestEnvironment } from '../helpers/environment-setup'
import { waitForRealmSessionCleared } from '../helpers/realm-session'

test.describe('Admin Realm Authentication', () => {
  test.beforeEach(async ({ page }) => {
    await verifyTestEnvironment(page, {
      requiredRealms: ['admin'],
      requiredUsers: [DEMO_ADMIN.email],
    })
  })

  test('Admin Realm Authentication Scenarios', async ({ loginPage, demoLogger, testStartTime }) => {
    // Scenario 1: Admin Realm user can login to system
    await test.step('Scenario 1: Admin Realm user can login to system', async () => {
      const accessToken = await test.step('Login as admin using Page Object', async () => {
        return await loginPage.loginAsAdmin(DEMO_ADMIN.email, DEMO_ADMIN.password, DEMO_ADMIN.realmId)
      })

      await test.step('Verify successful login', async () => {
        const page = loginPage.page

        // The admin home is on the top-level admin dashboard (/manage after the
        // route refactor that moved the admin console off the realm prefix).
        await expect(page).toHaveURL(/\/manage(\/|$)/)

        // Auth-rewrite: the X-Auth cookie was replaced by a bearer access token
        // persisted in localStorage (auth-storage). Verify the token was issued.
        expect(accessToken).toBeTruthy()
      })
    })

    // Scenario 4: Admin with full permissions sees all menu items
    await test.step('Scenario 4: Admin with full permissions sees all menu items', async () => {
      const page = loginPage.page
      const sidebar = page.locator(SELECTORS.sidebar.container)

      await expect(sidebar).toBeVisible()

      await expect(sidebar.locator(SELECTORS.sidebar.menuDashboard)).toBeVisible()

      await expect(sidebar.locator(SELECTORS.sidebar.menuUsers)).toBeVisible()

      await expect(sidebar.locator(SELECTORS.sidebar.menuSettings)).toBeVisible()

      // Note: Roles and Realms menus require specific permissions
      // Roles: roles.view (now implemented), Realms: realm.manage
      // These may not be visible depending on user permissions
    })

    // Scenario 5: User can logout successfully
    await test.step('Scenario 5: User can logout successfully', async () => {
      const page = loginPage.page

      await test.step('Click logout button', async () => {
        await logout(page)
      })

      await test.step('Verify redirect to login', async () => {
        // Playwright auto-waits for URL change and element visibility
        await expect(page).toHaveURL(/\/admin\/auth\/login/)
        await expect(page.locator(SELECTORS.login.title)).toBeVisible()
      })

      await test.step('Verify session is cleared', async () => {
        // Auth-rewrite: the access token is in-memory only and the
        // `auth-storage` snapshot is no longer written. After logout the
        // per-realm refresh-token slot must be empty (helpers/realm-session.ts).
        await waitForRealmSessionCleared(page, DEMO_ADMIN.realmId)
      })
    })

    // Scenario 6: After logout, accessing protected routes redirects to login
    await test.step('Scenario 6: After logout, accessing protected routes redirects to login', async () => {
      const page = loginPage.page

      await test.step('Attempt to access admin dashboard after logout', async () => {
        await page.goto('/admin/manage', { waitUntil: 'domcontentloaded' })
      })

      await test.step('Verify redirect to login again', async () => {
        // Playwright auto-waits for URL change and element visibility
        await expect(page).toHaveURL(/\/admin\/auth\/login(\?|$)/)
        await expect(page.locator(SELECTORS.login.title)).toBeVisible()
      })
    })
  })

  test.afterEach(async ({ page, testStartTime }) => {
    await cleanupTestData(page, 'admin', {
      timestamp: testStartTime,
    })
  })

  test('Scenario 2: Unauthenticated user redirected to login', async ({ loginPage, testStartTime }) => {
    await test.step('Clear all cookies to ensure unauthenticated state', async () => {
      await loginPage.page.context().clearCookies()
    })

    await test.step('Attempt to access admin dashboard directly', async () => {
      await loginPage.page.goto('/admin/manage')
    })

    await test.step('Verify redirect to login page', async () => {
      const page = loginPage.page

      // Playwright auto-waits for URL change and element visibility
      await expect(page).toHaveURL(/\/admin\/auth\/login(\?|$)/)
      await expect(page.locator(SELECTORS.login.title)).toBeVisible()
    })
  })

  test.afterEach(async ({ loginPage, testStartTime }) => {
    await cleanupTestData(loginPage.page, 'admin', {
      timestamp: testStartTime,
    })
  })

})

test.describe('Permission-Based Menu Display - Covered in Main Test', () => {
  test('Scenarios covered in Admin Realm Authentication test above', async () => {
    // This test is a placeholder to show that scenarios are covered
    // See "Admin Realm Authentication" > Scenario 4 for the actual implementation
  })
})
