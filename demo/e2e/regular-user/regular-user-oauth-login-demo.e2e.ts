// US-RU-003 - OAuth button visibility only; the real authorization flow needs real provider credentials.

import { test, expect, cleanupTestData } from '../fixtures/demo-page.fixtures'
import { SettingsPage } from '../pages/settings-page'
import { LoginPage } from '../pages/login-page'
import { verifyTestEnvironment } from '../helpers/environment-setup'
import { logout } from '../helpers/auth'

const ADMIN_REALM = 'admin'
const ADMIN_EMAIL = 'admin@cas.com'

test.describe('[Regular User] OAuth Login Demo Tests', () => {
  test.beforeEach(async ({ page, demoLogger, loginPage }) => {
    await verifyTestEnvironment(page, {
      requiredRealms: ['admin'],
      requiredUsers: ['admin@cas.com'],
    })

    await loginPage.loginAsAdmin(ADMIN_EMAIL, 'password', ADMIN_REALM)

    const settingsPage = new SettingsPage(page, demoLogger, ADMIN_REALM)
    try {
      await settingsPage.goto()
      await settingsPage.waitForReady()
      await settingsPage.switchToProvidersTab()

      const providers = ['google', 'github', 'facebook', 'apple']
      for (const provider of providers) {
        if (await settingsPage.providerExists(provider)) {
          console.log(`[BeforeEach] Deleting ${provider} provider`)
          await settingsPage.deleteProvider(provider)
        }
      }
    } catch (error) {
      console.log('[BeforeEach] Cleanup error:', error)
    }

    await logout(page)
  })

  test.afterEach(async ({ page, testStartTime }) => {
    await cleanupTestData(page, ADMIN_REALM, {
      keepUsers: [ADMIN_EMAIL],
      timestamp: testStartTime,
    })
  })

  test.describe('用户故事 US-RU-003：OAuth 第三方登录', () => {
    test('OAuth 登录按钮可见性测试', async ({ page, loginPage, demoLogger, testStartTime }) => {
      await loginPage.loginAsAdmin(ADMIN_EMAIL, 'password', ADMIN_REALM)

      const settingsPage = new SettingsPage(page, demoLogger, ADMIN_REALM)

      await test.step('Phase 1: 验证有已启用 Provider 时显示 OAuth 按钮', async () => {
        await settingsPage.goto()
        await settingsPage.waitForReady()
        await settingsPage.switchToProvidersTab()

        const googleConfig = {
          providerType: 'google' as const,
          clientId: `google-client-${testStartTime}`,
          clientSecret: `google-secret-${testStartTime}`,
          scopes: ['https://www.googleapis.com/auth/userinfo.email'],
          enabled: true,
        }

        await settingsPage.addProvider(googleConfig)
        demoLogger.testCode.log('[Test] Google Provider configured and enabled')

        await logout(page)

        const loginPageObj = new LoginPage(page, demoLogger)
        await loginPageObj.goto(ADMIN_REALM)

        await expect(page.getByText(/or continue with/i)).toBeVisible({ timeout: 2000 })
        demoLogger.testCode.log('[Test] "Or continue with" separator is visible')

        await expect(page.getByTestId('oauth-login-button-google')).toBeVisible({ timeout: 2000 })
        demoLogger.testCode.log('[Test] Google OAuth login button is visible')

        const googleButton = page.getByTestId('oauth-login-button-google')
        await expect(googleButton).toHaveClass(/outline/)
        demoLogger.testCode.log('[Test] Google OAuth button uses outline style')
      })

      await test.step('Phase 2: 验证未启用 Provider 时不显示按钮', async () => {
        await loginPage.loginAsAdmin(ADMIN_EMAIL, 'password', ADMIN_REALM)

        await settingsPage.goto()
        await settingsPage.waitForReady()
        await settingsPage.switchToProvidersTab()

        await settingsPage.toggleProvider('google')
        demoLogger.testCode.log('[Test] Google Provider disabled')

        await logout(page)

        const loginPageObj = new LoginPage(page, demoLogger)
        await loginPageObj.goto(ADMIN_REALM)

        // Verify "Or continue with" separator is NOT visible
        await expect(page.getByText(/or continue with/i)).not.toBeVisible({ timeout: 2000 })
        demoLogger.testCode.log('[Test] "Or continue with" separator is NOT visible')

        // Verify OAuth Provider buttons are NOT visible
        await expect(page.getByTestId('oauth-login-button-google')).not.toBeVisible({ timeout: 2000 })
        demoLogger.testCode.log('[Test] Google OAuth login button is NOT visible')
      })
    })
  })
})
