// US-WO-001/002 - WeChat login-button visibility per provider config state; no real WeChat OAuth flow (US-WO-003/004 out of scope).

import { test, expect, cleanupTestData } from '../fixtures/demo-page.fixtures'
import { SettingsPage } from '../pages/settings-page'
import { LoginPage } from '../pages/login-page'
import { verifyTestEnvironment } from '../helpers/environment-setup'
import { logout } from '../helpers/auth'

const ADMIN_REALM = 'admin'
const ADMIN_EMAIL = 'admin@cas.com'

test.describe('[Regular User] WeChat OAuth Login Demo Tests', () => {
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

      const providers = ['wechat', 'wechat_miniprogram', 'google']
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

  // 微信网站应用登录 [US-RU-010]

  test.describe('用户故事 US-RU-010：微信网站应用登录', () => {
    test('微信网站应用登录按钮可见性测试 [US-RU-010]', async ({ page, loginPage, demoLogger, testStartTime }) => {
      await loginPage.loginAsAdmin(ADMIN_EMAIL, 'password', ADMIN_REALM)

      const settingsPage = new SettingsPage(page, demoLogger, ADMIN_REALM)

      await test.step('Phase 1: 验证有已启用 WeChat Provider 时显示微信登录按钮', async () => {
        await settingsPage.goto()
        await settingsPage.waitForReady()
        await settingsPage.switchToProvidersTab()

        const wechatConfig = {
          providerType: 'wechat' as const,
          clientId: `wx1234567890abcdef-${testStartTime}`,
          clientSecret: `abcdef1234567890-${testStartTime}`,
          scopes: ['snsapi_login'],
          enabled: true,
        }

        await settingsPage.addProvider(wechatConfig)
        demoLogger.testCode.log('[Test] WeChat Provider configured and enabled')

        await logout(page)

        const loginPageObj = new LoginPage(page, demoLogger)
        await loginPageObj.goto(ADMIN_REALM)

        await expect(page.getByText(/or continue with/i)).toBeVisible({ timeout: 2000 })
        demoLogger.testCode.log('[Test] "Or continue with" separator is visible')

        await expect(page.getByTestId('oauth-login-button-wechat')).toBeVisible({ timeout: 2000 })
        demoLogger.testCode.log('[Test] WeChat OAuth login button is visible')

        const wechatButton = page.getByTestId('oauth-login-button-wechat')
        await expect(wechatButton).toHaveClass(/outline/)
        demoLogger.testCode.log('[Test] WeChat OAuth button uses outline style')
      })

      await test.step('Phase 2: 验证未启用 WeChat Provider 时不显示按钮', async () => {
        await loginPage.loginAsAdmin(ADMIN_EMAIL, 'password', ADMIN_REALM)

        await settingsPage.goto()
        await settingsPage.waitForReady()
        await settingsPage.switchToProvidersTab()

        await settingsPage.toggleProvider('wechat')
        demoLogger.testCode.log('[Test] WeChat Provider disabled')

        await logout(page)

        const loginPageObj = new LoginPage(page, demoLogger)
        await loginPageObj.goto(ADMIN_REALM)

        // Verify "Or continue with" separator is NOT visible (if no other providers are enabled)
        // Note: This assumes no other OAuth providers are enabled
        await expect(page.getByText(/or continue with/i)).not.toBeVisible({ timeout: 2000 })
        demoLogger.testCode.log('[Test] "Or continue with" separator is NOT visible')

        // Verify WeChat OAuth Provider button is NOT visible
        await expect(page.getByTestId('oauth-login-button-wechat')).not.toBeVisible({ timeout: 2000 })
        demoLogger.testCode.log('[Test] WeChat OAuth login button is NOT visible')
      })

      await test.step('Phase 3: 验证未配置 WeChat Provider 时不显示按钮', async () => {
        await loginPage.loginAsAdmin(ADMIN_EMAIL, 'password', ADMIN_REALM)

        await settingsPage.goto()
        await settingsPage.waitForReady()
        await settingsPage.switchToProvidersTab()

        if (await settingsPage.providerExists('wechat')) {
          await settingsPage.deleteProvider('wechat')
          demoLogger.testCode.log('[Test] WeChat Provider deleted')
        }

        await logout(page)

        const loginPageObj = new LoginPage(page, demoLogger)
        await loginPageObj.goto(ADMIN_REALM)

        // Verify WeChat OAuth Provider button is NOT visible
        await expect(page.getByTestId('oauth-login-button-wechat')).not.toBeVisible({ timeout: 2000 })
        demoLogger.testCode.log('[Test] WeChat OAuth login button is NOT visible (provider not configured)')
      })
    })
  })

  // 微信小程序登录 [US-RU-011]

  test.describe('用户故事 US-RU-011：微信小程序登录', () => {
    test('微信小程序登录按钮可见性测试 [US-RU-011]', async ({ page, loginPage, demoLogger, testStartTime }) => {
      await loginPage.loginAsAdmin(ADMIN_EMAIL, 'password', ADMIN_REALM)

      const settingsPage = new SettingsPage(page, demoLogger, ADMIN_REALM)

      await test.step('Phase 1: 验证有已启用 WeChat Mini Program Provider 时显示微信登录按钮', async () => {
        await settingsPage.goto()
        await settingsPage.waitForReady()
        await settingsPage.switchToProvidersTab()

        const wechatMiniprogramConfig = {
          providerType: 'wechat_miniprogram' as const,
          clientId: `wx1234567890abcdef-miniprogram-${testStartTime}`,
          clientSecret: `abcdef1234567890-miniprogram-${testStartTime}`,
          enabled: true,
        }

        await settingsPage.addProvider(wechatMiniprogramConfig)
        demoLogger.testCode.log('[Test] WeChat Mini Program Provider configured and enabled')

        await logout(page)

        const loginPageObj = new LoginPage(page, demoLogger)
        await loginPageObj.goto(ADMIN_REALM)

        await expect(page.getByText(/or continue with/i)).toBeVisible({ timeout: 2000 })
        demoLogger.testCode.log('[Test] "Or continue with" separator is visible')

        await expect(page.getByTestId('oauth-login-button-wechat_miniprogram')).toBeVisible({ timeout: 2000 })
        demoLogger.testCode.log('[Test] WeChat Mini Program OAuth login button is visible')

        const wechatMiniprogramButton = page.getByTestId('oauth-login-button-wechat_miniprogram')
        await expect(wechatMiniprogramButton).toHaveClass(/outline/)
        demoLogger.testCode.log('[Test] WeChat Mini Program OAuth button uses outline style')
      })

      await test.step('Phase 2: 验证未启用 WeChat Mini Program Provider 时不显示按钮', async () => {
        await loginPage.loginAsAdmin(ADMIN_EMAIL, 'password', ADMIN_REALM)

        await settingsPage.goto()
        await settingsPage.waitForReady()
        await settingsPage.switchToProvidersTab()

        await settingsPage.toggleProvider('wechat_miniprogram')
        demoLogger.testCode.log('[Test] WeChat Mini Program Provider disabled')

        await logout(page)

        const loginPageObj = new LoginPage(page, demoLogger)
        await loginPageObj.goto(ADMIN_REALM)

        // Verify "Or continue with" separator is NOT visible (if no other providers are enabled)
        // Note: This assumes no other OAuth providers are enabled
        await expect(page.getByText(/or continue with/i)).not.toBeVisible({ timeout: 2000 })
        demoLogger.testCode.log('[Test] "Or continue with" separator is NOT visible')

        // Verify WeChat Mini Program OAuth Provider button is NOT visible
        await expect(page.getByTestId('oauth-login-button-wechat_miniprogram')).not.toBeVisible({ timeout: 2000 })
        demoLogger.testCode.log('[Test] WeChat Mini Program OAuth login button is NOT visible')
      })

      await test.step('Phase 3: 验证未配置 WeChat Mini Program Provider 时不显示按钮', async () => {
        await loginPage.loginAsAdmin(ADMIN_EMAIL, 'password', ADMIN_REALM)

        await settingsPage.goto()
        await settingsPage.waitForReady()
        await settingsPage.switchToProvidersTab()

        if (await settingsPage.providerExists('wechat_miniprogram')) {
          await settingsPage.deleteProvider('wechat_miniprogram')
          demoLogger.testCode.log('[Test] WeChat Mini Program Provider deleted')
        }

        await logout(page)

        const loginPageObj = new LoginPage(page, demoLogger)
        await loginPageObj.goto(ADMIN_REALM)

        // Verify WeChat Mini Program OAuth Provider button is NOT visible
        await expect(page.getByTestId('oauth-login-button-wechat_miniprogram')).not.toBeVisible({ timeout: 2000 })
        demoLogger.testCode.log('[Test] WeChat Mini Program OAuth login button is NOT visible (provider not configured)')
      })
    })
  })

  // 多 Provider 场景测试

  test.describe('多 Provider 场景测试', () => {
    test('同时显示多个已启用的 OAuth Provider 按钮', async ({ page, loginPage, demoLogger, testStartTime }) => {
      await loginPage.loginAsAdmin(ADMIN_EMAIL, 'password', ADMIN_REALM)

      const settingsPage = new SettingsPage(page, demoLogger, ADMIN_REALM)

      await test.step('配置 WeChat 和 WeChat Mini Program Provider', async () => {
        await settingsPage.goto()
        await settingsPage.waitForReady()
        await settingsPage.switchToProvidersTab()

        const wechatConfig = {
          providerType: 'wechat' as const,
          clientId: `wx1234567890abcdef-${testStartTime}`,
          clientSecret: `abcdef1234567890-${testStartTime}`,
          scopes: ['snsapi_login'],
          enabled: true,
        }
        await settingsPage.addProvider(wechatConfig)
        demoLogger.testCode.log('[Test] WeChat Provider configured')

        const wechatMiniprogramConfig = {
          providerType: 'wechat_miniprogram' as const,
          clientId: `wx1234567890abcdef-miniprogram-${testStartTime}`,
          clientSecret: `abcdef1234567890-miniprogram-${testStartTime}`,
          enabled: true,
        }
        await settingsPage.addProvider(wechatMiniprogramConfig)
        demoLogger.testCode.log('[Test] WeChat Mini Program Provider configured')

        const googleConfig = {
          providerType: 'google' as const,
          clientId: `google-client-${testStartTime}`,
          clientSecret: `google-secret-${testStartTime}`,
          scopes: ['https://www.googleapis.com/auth/userinfo.email'],
          enabled: true,
        }
        await settingsPage.addProvider(googleConfig)
        demoLogger.testCode.log('[Test] Google Provider configured')
      })

      await test.step('验证所有已启用的 Provider 都显示登录按钮', async () => {
        await logout(page)

        const loginPageObj = new LoginPage(page, demoLogger)
        await loginPageObj.goto(ADMIN_REALM)

        await expect(page.getByText(/or continue with/i)).toBeVisible({ timeout: 2000 })
        demoLogger.testCode.log('[Test] "Or continue with" separator is visible')

        await expect(page.getByTestId('oauth-login-button-wechat')).toBeVisible({ timeout: 2000 })
        demoLogger.testCode.log('[Test] WeChat OAuth login button is visible')

        await expect(page.getByTestId('oauth-login-button-wechat_miniprogram')).toBeVisible({ timeout: 2000 })
        demoLogger.testCode.log('[Test] WeChat Mini Program OAuth login button is visible')

        await expect(page.getByTestId('oauth-login-button-google')).toBeVisible({ timeout: 2000 })
        demoLogger.testCode.log('[Test] Google OAuth login button is visible')
      })

      await test.step('验证禁用一个 Provider 后其按钮消失', async () => {
        await loginPage.loginAsAdmin(ADMIN_EMAIL, 'password', ADMIN_REALM)

        await settingsPage.goto()
        await settingsPage.waitForReady()
        await settingsPage.switchToProvidersTab()

        await settingsPage.toggleProvider('wechat')
        demoLogger.testCode.log('[Test] WeChat Provider disabled')

        await logout(page)

        const loginPageObj = new LoginPage(page, demoLogger)
        await loginPageObj.goto(ADMIN_REALM)

        // Verify WeChat button is NOT visible
        await expect(page.getByTestId('oauth-login-button-wechat')).not.toBeVisible({ timeout: 2000 })
        demoLogger.testCode.log('[Test] WeChat OAuth login button is NOT visible')

        await expect(page.getByTestId('oauth-login-button-wechat_miniprogram')).toBeVisible({ timeout: 2000 })
        demoLogger.testCode.log('[Test] WeChat Mini Program OAuth login button is still visible')

        await expect(page.getByTestId('oauth-login-button-google')).toBeVisible({ timeout: 2000 })
        demoLogger.testCode.log('[Test] Google OAuth login button is still visible')
      })
    })
  })

  // Provider 配置验证（UI 级别）

  test.describe('Provider 配置验证（UI 级别）', () => {
    test('验证 WeChat Provider 配置的 UI 表现', async ({ page, loginPage, demoLogger, testStartTime }) => {
      await loginPage.loginAsAdmin(ADMIN_EMAIL, 'password', ADMIN_REALM)

      const settingsPage = new SettingsPage(page, demoLogger, ADMIN_REALM)

      await test.step('验证 WeChat Provider 在列表中正确显示', async () => {
        await settingsPage.goto()
        await settingsPage.waitForReady()
        await settingsPage.switchToProvidersTab()

        const wechatConfig = {
          providerType: 'wechat' as const,
          clientId: `wx1234567890abcdef-${testStartTime}`,
          clientSecret: `abcdef1234567890-${testStartTime}`,
          scopes: ['snsapi_login'],
          enabled: true,
        }
        await settingsPage.addProvider(wechatConfig)

        const exists = await settingsPage.providerExists('wechat')
        expect(exists).toBeTruthy()

        const clientId = await settingsPage.getClientId('wechat')
        expect(clientId).toBe(`wx1234567890abcdef-${testStartTime}`)

        const isEnabled = await settingsPage.getProviderStatus('wechat')
        expect(isEnabled).toBe(true)

        demoLogger.testCode.log('[Test] WeChat Provider configuration verified in UI')
      })

      await test.step('验证 WeChat Mini Program Provider 在列表中正确显示', async () => {
        await settingsPage.goto()
        await settingsPage.waitForReady()
        await settingsPage.switchToProvidersTab()

        const wechatMiniprogramConfig = {
          providerType: 'wechat_miniprogram' as const,
          clientId: `wx1234567890abcdef-miniprogram-${testStartTime}`,
          clientSecret: `abcdef1234567890-miniprogram-${testStartTime}`,
          enabled: true,
        }
        await settingsPage.addProvider(wechatMiniprogramConfig)

        const exists = await settingsPage.providerExists('wechat_miniprogram')
        expect(exists).toBeTruthy()

        const clientId = await settingsPage.getClientId('wechat_miniprogram')
        expect(clientId).toBe(`wx1234567890abcdef-miniprogram-${testStartTime}`)

        const isEnabled = await settingsPage.getProviderStatus('wechat_miniprogram')
        expect(isEnabled).toBe(true)

        demoLogger.testCode.log('[Test] WeChat Mini Program Provider configuration verified in UI')
      })
    })
  })
})
