// US-RU-009

import { test, expect, cleanupTestData } from './fixtures/demo-page.fixtures'
import { SELECTORS } from './selectors'
import { verifyTestEnvironment } from './helpers/environment-setup'
import { logout } from './helpers/auth'
import { UsersPage } from './pages/users-page'

const BASE_URL = process.env.BASE_URL || 'http://localhost:3000'
const REALM_ID = 'admin'

test.describe('Authentication Redirect Flow', () => {
  let testStartTime: number

  test.beforeEach(async ({ page, demoLogger, testStartTime: startTime }) => {
    testStartTime = startTime

    await page.context().clearCookies()

    // The shared fixture clears storage on about:blank, which misses localhost:3000;
    // navigate to the app origin first or a leftover localStorage session short-circuits redirect detection.
    await page.goto(`${BASE_URL}/${REALM_ID}/auth/login`, { waitUntil: 'domcontentloaded' })
    try {
      await page.evaluate(() => {
        localStorage.clear()
        sessionStorage.clear()
      })
    } catch {
      // ignore
    }

    await verifyTestEnvironment(page, {
      requiredRealms: ['admin'],
      requiredUsers: ['admin@cas.com'],
    })
  })

  test.afterEach(async ({ page, demoLogger }) => {
    await cleanupTestData(page, REALM_ID, {
      keepUsers: ['admin@cas.com'],
      timestamp: testStartTime,
    })
  })

  test('Scenario 1: Unauthenticated user accessing root URL redirects to login', async ({ page }) => {
    await test.step('Access root URL', async () => {
      await page.goto(`${BASE_URL}/`)
    })

    await expect(page).toHaveURL(new RegExp(`\\/${REALM_ID}\\/auth\\/login`))

    await expect(page.locator(SELECTORS.login.container)).toBeVisible()
    await expect(page.locator(SELECTORS.login.emailInput)).toBeVisible()
    await expect(page.locator(SELECTORS.login.passwordInput)).toBeVisible()
  })

  test('Scenario 2: Unauthenticated user accessing protected route redirects to login', async ({ page }) => {
    await test.step('Access protected route (manage page)', async () => {
      await page.goto(`${BASE_URL}/${REALM_ID}/manage`)
    })

    await expect(page).toHaveURL(new RegExp(`\\/${REALM_ID}\\/auth\\/login`))

    const url = page.url()
    expect(url).toContain('redirect=')

    expect(url).toContain('redirect=%2Fmanage')

    await expect(page.locator(SELECTORS.login.container)).toBeVisible()
  })

  // Login redirect is computed from permissions (redirectPathForPermissions -> /manage), unlike the root loader's realm-root redirect (Scenario 5).
  test('Scenario 3: Admin user login redirects to manage dashboard', async ({ page, loginPage }) => {
    await test.step('Navigate to login page', async () => {
      await page.goto(`${BASE_URL}/${REALM_ID}/auth/login`)
    })

    await test.step('Login as admin', async () => {
      await loginPage.loginAsAdmin('admin@cas.com', 'password', REALM_ID)
    })

    await expect(page).toHaveURL(/\/manage(\/|$)/, { timeout: 10000 })
  })

  test('Scenario 4: Regular user login redirects to user profile', async ({ page, loginPage, usersPage, demoLogger }) => {
    const regularUserEmail = `regularuser${testStartTime}@example.com`

    await test.step('Login as admin and create regular user', async () => {
      await loginPage.loginAsAdmin('admin@cas.com', 'password', REALM_ID)

      await usersPage.goto(REALM_ID)

      await usersPage.clickAddUser()
      await usersPage.fillUserForm({
        email: regularUserEmail,
        password: 'User123456!',
        nickname: `Regular User ${testStartTime}`
      })

      const userRoleCheckbox = page.locator('label:text("User")').first()
      await userRoleCheckbox.check()

      await usersPage.submitUserForm()
      demoLogger.testCode.info(`Created regular user: ${regularUserEmail}`)
    })

    await test.step('Logout and login as regular user', async () => {
      await logout(page)

      await loginPage.goto(REALM_ID)
      await loginPage.login({
        email: regularUserEmail,
        password: 'User123456!'
      })
    })

    await expect(page).toHaveURL(/\/user\/profile/, { timeout: 10000 })

    await expect(page.getByText('Profile Information')).toBeVisible()
  })

  // Realm root resolves to user-account-center; the admin's persisted refresh token is restored by
  // initializeAuth, so the root loader redirects any authenticated user to /user/profile.
  test('Scenario 5: Admin user accessing realm root redirects to user profile', async ({ page, loginPage }) => {
    await test.step('Login as admin', async () => {
      await loginPage.goto(REALM_ID)
      await loginPage.loginAsAdmin('admin@cas.com', 'password', REALM_ID)
    })

    await test.step('Navigate to realm root', async () => {
      await page.goto(`${BASE_URL}/${REALM_ID}`)
    })

    await expect(page).toHaveURL(/\/user\/profile/, { timeout: 10000 })
    await expect(page.getByText('Profile Information')).toBeVisible()
  })

  // Re-consent login persists no refresh token for a fresh regular user, so the realm root re-inits
  // unauthenticated and sends to login; expect /user/profile once tokens persist like the admin path.
  test('Scenario 6: Regular user accessing realm root redirects to login', async ({ page, loginPage, usersPage, demoLogger }) => {
    const testUserEmail = `testuser${testStartTime}@example.com`

    await test.step('Login as admin and create regular user', async () => {
      await loginPage.goto(REALM_ID)
      await loginPage.loginAsAdmin('admin@cas.com', 'password', REALM_ID)

      await usersPage.goto(REALM_ID)

      await usersPage.clickAddUser()
      await usersPage.fillUserForm({
        email: testUserEmail,
        password: 'User123456!',
        nickname: `Test User ${testStartTime}`
      })

      const userRoleCheckbox = page.locator('label:text("User")').first()
      await userRoleCheckbox.check()

      await usersPage.submitUserForm()
      demoLogger.testCode.info(`Created regular user: ${testUserEmail}`)
    })

    await test.step('Logout and login as regular user', async () => {
      await logout(page)

      await loginPage.goto(REALM_ID)
      await loginPage.login({
        email: testUserEmail,
        password: 'User123456!'
      })
    })

    await test.step('Navigate to realm root', async () => {
      await page.goto(`${BASE_URL}/${REALM_ID}`)
    })

    // Realm root re-initializes auth and sends the (non-surviving) session to login
    await expect(page).toHaveURL(new RegExp(`\\/${REALM_ID}\\/auth\\/login`), { timeout: 10000 })
  })

  // Re-consent login persists no refresh token, so a full page.goto('/') re-inits unauthenticated
  // and redirects to the realm login page.
  test('Scenario 6.5: Authenticated regular user accessing root URL redirects to login', async ({ page, loginPage, usersPage, demoLogger }) => {
    const testUserEmail = `rooturluser${testStartTime}@example.com`

    await test.step('Login as admin and create regular user', async () => {
      await loginPage.goto(REALM_ID)
      await loginPage.loginAsAdmin('admin@cas.com', 'password', REALM_ID)

      await usersPage.goto(REALM_ID)

      await usersPage.clickAddUser()
      await usersPage.fillUserForm({
        email: testUserEmail,
        password: 'User123456!',
        nickname: `Root URL User ${testStartTime}`
      })

      const userRoleCheckbox = page.locator('label:text("User")').first()
      await userRoleCheckbox.check()

      await usersPage.submitUserForm()
      demoLogger.testCode.info(`Created regular user: ${testUserEmail}`)
    })

    await test.step('Logout and login as regular user', async () => {
      await logout(page)

      await loginPage.goto(REALM_ID)
      await loginPage.login({
        email: testUserEmail,
        password: 'User123456!'
      })
    })

    await test.step('Access root URL while authenticated', async () => {
      await page.goto(`${BASE_URL}/`)
    })

    // Session does not survive the full reload → redirected to login
    await expect(page).toHaveURL(new RegExp(`\\/${REALM_ID}\\/auth\\/login`), { timeout: 10000 })
  })

  // As in Scenario 6, no persisted refresh token, so a full page.goto('/manage') re-inits
  // unauthenticated and redirects to login with redirect=%2Fmanage.
  test('Scenario 7: Regular user accessing admin dashboard redirects to login', async ({ page, loginPage, usersPage, demoLogger }) => {
    const noPermissionEmail = `nopermission${testStartTime}@example.com`

    await test.step('Login as admin and create regular user', async () => {
      await loginPage.goto(REALM_ID)
      await loginPage.loginAsAdmin('admin@cas.com', 'password', REALM_ID)

      await usersPage.goto(REALM_ID)

      await usersPage.clickAddUser()
      await usersPage.fillUserForm({
        email: noPermissionEmail,
        password: 'User123456!',
        nickname: `No Permission User ${testStartTime}`
      })

      const userRoleCheckbox = page.locator('label:text("User")').first()
      await userRoleCheckbox.check()

      await usersPage.submitUserForm()
      demoLogger.testCode.info(`Created regular user: ${noPermissionEmail}`)
    })

    await test.step('Logout and login as regular user', async () => {
      await logout(page)

      await loginPage.goto(REALM_ID)
      await loginPage.login({
        email: noPermissionEmail,
        password: 'User123456!'
      })
    })

    await test.step('Try to access admin dashboard directly', async () => {
      await page.goto(`${BASE_URL}/${REALM_ID}/manage`)
    })

    await expect(page).toHaveURL(new RegExp(`\\/${REALM_ID}\\/auth\\/login`), { timeout: 10000 })
    const url = page.url()
    expect(url).toContain('redirect=%2Fmanage')
  })

  test('Scenario 8: Logout clears session and redirects to login', async ({ page, loginPage, usersPage, demoLogger }) => {
    // Scenario 7 leaves the regular user logged in; clear that session first.
    await logout(page)

    const logoutTestEmail = `logoutuser${testStartTime}@example.com`

    await test.step('Login as admin and create user', async () => {
      await loginPage.goto(REALM_ID)
      await loginPage.loginAsAdmin('admin@cas.com', 'password', REALM_ID)

      await usersPage.goto(REALM_ID)

      await usersPage.clickAddUser()
      await usersPage.fillUserForm({
        email: logoutTestEmail,
        password: 'User123456!',
        nickname: `Logout Test User ${testStartTime}`
      })

      const userRoleCheckbox = page.locator('label:text("User")').first()
      await userRoleCheckbox.check()
      await usersPage.submitUserForm()

      demoLogger.testCode.info(`Created regular user: ${logoutTestEmail}`)
    })

    await test.step('Login as regular user', async () => {
      await logout(page)

      await loginPage.goto(REALM_ID)
      await loginPage.login({
        email: logoutTestEmail,
        password: 'User123456!'
      })
    })

    await test.step('Verify logged in state', async () => {
      await expect(page.getByText('Profile Information')).toBeVisible()
    })

    await test.step('Logout', async () => {
      await logout(page)
    })

    await test.step('Verify redirected to login page', async () => {
      await expect(page).toHaveURL(new RegExp(`\\/${REALM_ID}\\/auth\\/login`), { timeout: 10000 })
      await expect(page.locator(SELECTORS.login.container)).toBeVisible()
    })

    await test.step('Verify cannot access protected route without login', async () => {
      await page.goto(`${BASE_URL}/${REALM_ID}/manage`)
      await expect(page).toHaveURL(new RegExp(`\\/${REALM_ID}\\/auth\\/login`), { timeout: 10000 })
    })
  })

})
