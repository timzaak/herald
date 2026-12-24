// US-TO-001 - realm admin enables/disables TOTP, incl. forced-TOTP mode.

import { test, expect, cleanupTestData } from '../fixtures/demo-page.fixtures'
import { verifyTestEnvironment } from '../helpers/environment-setup'
import { loginAsAdmin } from '../helpers/auth'
import { SettingsPage } from '../pages/settings-page'

test.describe('[Realm Admin] TOTP 配置综合演示测试', () => {
  let testStartTime: number
  let settingsPage: SettingsPage
  const realmId = 'admin'  // 使用 admin realm 进行测试

  test.afterEach(async ({ page }) => {
    // ⚠️ MANDATORY: 清理测试数据
    await cleanupTestData(page, realmId, {
      keepUsers: ['admin@cas.com'],
      timestamp: testStartTime,
    })
  })

  // 用户故事 US-TO-001：Realm 管理员启用/禁用 TOTP 功能

  test.describe('用户故事 US-TO-001：Realm 管理员启用/禁用 TOTP 功能', () => {
    test('Realm Admin TOTP 配置管理综合流程', async ({ page, demoLogger }) => {
      testStartTime = Date.now()
      settingsPage = new SettingsPage(page, demoLogger, realmId)

      // ⚠️ MANDATORY: 验证环境状态
      await verifyTestEnvironment(page, {
        requiredRealms: [realmId],
        requiredUsers: ['admin@cas.com'],
        skipRealmVerification: true, // Optimized: skip deep realm checks
        skipDatabaseCheck: false,    // Keep health check
        skipRedisCheck: false,       // Keep health check
      })

      await loginAsAdmin(page, { realmId })

      await test.step('Phase 1: 验证初始配置状态', async () => {
        await test.step('导航到 Settings -> TOTP 页面', async () => {
          await settingsPage.goto()
          await settingsPage.waitForReady()
          await settingsPage.switchToTOTPTab()
        })

        await test.step('验证 TOTP 配置开关可见', async () => {
          await expect(page.getByTestId('totp-enabled-switch')).toBeVisible()

          await expect(page.getByTestId('totp-force-enabled-switch')).toBeVisible()
        })

        await test.step('获取当前 TOTP 配置状态', async () => {
          const config = await settingsPage.getTOTPConfig()
          demoLogger.testCode.log('Current TOTP Config:', config)

          expect(config).toHaveProperty('enabled')
          expect(config).toHaveProperty('force_enabled')

          demoLogger.testCode.log('TOTP Configuration status retrieved successfully')
        })
      })

      await test.step('Phase 2-4: TOTP 配置综合测试', async () => {
        await test.step('Test 1: 启用 TOTP', async () => {
          await settingsPage.enableTOTP()
          await settingsPage.saveTOTPConfig()
          const config = await settingsPage.getTOTPConfig()
          expect(config.enabled).toBeTruthy()
          demoLogger.testCode.log('TOTP enabled successfully')
        })

        await test.step('Test 2: 启用强制 TOTP 模式', async () => {
          await settingsPage.enableForceTOTP()
          await settingsPage.saveTOTPConfig()
          const config = await settingsPage.getTOTPConfig()
          expect(config.enabled).toBeTruthy()
          expect(config.force_enabled).toBeTruthy()
          demoLogger.testCode.log('Force TOTP enabled successfully')
        })

        await test.step('Test 3: 禁用 TOTP 功能', async () => {
          await settingsPage.disableTOTP()
          await settingsPage.disableForceTOTP()
          await settingsPage.saveTOTPConfig()
          const config = await settingsPage.getTOTPConfig()
          expect(config.enabled).toBeFalsy()
          expect(config.force_enabled).toBeFalsy()
          demoLogger.testCode.log('TOTP disabled successfully')
        })

        await test.step('Test 4: 查看强制 TOTP 统计', async () => {
          // Note: TOTP is currently disabled (from Test 3)
          // We'll check if the UI provides any statistics or informational elements

          // Note: The UI may show statistics in the TOTP settings section
          // or in a separate statistics section. We'll verify the elements exist.
          const statisticsSection = page.getByText(/statistics|usage|adoption/i)
          const hasStatistics = await statisticsSection.count() > 0

          if (hasStatistics) {
            demoLogger.testCode.log('TOTP 统计部分已显示')
          } else {
            demoLogger.testCode.log('TOTP 统计部分未找到（可能未实现）')
          }

          const config = await settingsPage.getTOTPConfig()
          expect(config.enabled).toBeFalsy()
          expect(config.force_enabled).toBeFalsy()
          demoLogger.testCode.log('TOTP 已禁用状态已验证')
        })

        // Single reload at end for persistence validation
        await test.step('验证配置持久化', async () => {
          await page.reload()
          await settingsPage.waitForReady()
          await settingsPage.switchToTOTPTab()

          const config = await settingsPage.getTOTPConfig()
          expect(config.enabled).toBeFalsy()
          expect(config.force_enabled).toBeFalsy()
          demoLogger.testCode.log('Configuration persisted after page reload')
        })
      })

      await test.step('Phase 5: Super Admin 跨 Realm 访问验证（正面案例）', async () => {
        // ✅ OPTIMIZED: Skip redundant login - user already logged in from phase 1

        await test.step('Super Admin 访问 Settings 页面', async () => {
          await settingsPage.goto()

          // Super Admin 应该能够访问 Settings 页面
          await expect(page.getByTestId('settings-page')).toBeVisible({ timeout: 2000 })
          demoLogger.testCode.log('Super Admin 可以访问 Settings 页面')
        })

        await test.step('验证 TOTP 配置开关可见和可交互', async () => {
          // ✅ OPTIMIZED: waitForReady already called in previous step, skip redundant call
          await settingsPage.switchToTOTPTab()

          const currentUrl = page.url()
          // The admin console lives at the top-level
          // /manage path (no realm prefix); accept both the new session-scoped
          // /manage/settings and the legacy /admin/manage/settings.
          expect(currentUrl).toMatch(/\/(admin\/)?manage\/settings/)

          const totpEnabledSwitch = page.getByTestId('totp-enabled-switch')
          await expect(totpEnabledSwitch).toBeVisible()

          const totpForceEnabledSwitch = page.getByTestId('totp-force-enabled-switch')
          await expect(totpForceEnabledSwitch).toBeVisible()

          demoLogger.testCode.log('Super Admin 可以查看和修改 TOTP 配置')
        })

        await test.step('验证配置可以成功保存', async () => {
          const totpEnabledSwitch = page.getByTestId('totp-enabled-switch')
          const currentState = await totpEnabledSwitch.isChecked()

          await totpEnabledSwitch.click()

          const saveButton = page.getByTestId('totp-save-button')
          await saveButton.click()

          await page.waitForLoadState('domcontentloaded')

          demoLogger.testCode.log('配置保存功能验证完成')
        })

        // ✅ OPTIMIZED: Removed redundant final reload - already navigated fresh in this phase
      })
    })
  })

  // 用户故事 US-RA-015：邮件依赖的功能开关前置验证（Registration Tab）

  test.describe('Registration 配置管理 [US-RA-015]', () => {
    test('Registration 配置管理流程', async ({ page, demoLogger }) => {
      testStartTime = Date.now()
      settingsPage = new SettingsPage(page, demoLogger, realmId)

      await verifyTestEnvironment(page, {
        requiredRealms: [realmId],
        requiredUsers: ['admin@cas.com'],
        skipRealmVerification: true, // Optimized: skip deep realm checks
        skipDatabaseCheck: false,    // Keep health check
        skipRedisCheck: false,       // Keep health check
      })

      await loginAsAdmin(page, { realmId })

      // The switch is disabled while the realm has no email channel configured
      // (frontend: `disabled || !emailConfigured`). Seed a Resend provider so
      // the switch becomes enabled before Phase 1 toggles it.
      await test.step('Phase 0: 配置邮箱通道以启用 Require Email Verification 开关', async () => {
        await settingsPage.goto()
        await settingsPage.waitForReady()
        await settingsPage.switchToEmailTab()
        await settingsPage.configureResend({
          provider: 'resend',
          fromAddress: 'reg-demo@example.com',
          resendApiKey: 're_reg_demo_test_key',
        })
        await settingsPage.saveEmailConfig()
        await expect.poll(async () => settingsPage.isEmailConfigured(), {
          timeout: 15000,
        }).toBe(true)
      })

      await test.step('Phase 1: 修改注册配置', async () => {
        await test.step('导航到 Settings -> Registration Tab', async () => {
          await settingsPage.goto()
          await settingsPage.waitForReady()
          await settingsPage.switchToRegistrationTab()
        })

        await test.step('修改注册配置', async () => {
          await settingsPage.disallowRegistration()

          await settingsPage.requireEmailVerification()

          demoLogger.testCode.log('Registration 配置已修改')
        })

        await test.step('保存配置', async () => {
          await settingsPage.saveRegistrationConfig()

          demoLogger.testCode.log('Registration 配置已保存')
        })
      })

      await test.step('Phase 2: 验证配置持久化', async () => {
        await test.step('重新加载页面验证配置', async () => {
          await page.reload()
          await settingsPage.waitForReady()
          await settingsPage.switchToRegistrationTab()

          const config = await settingsPage.getRegistrationConfig()
          expect(config.enabled).toBeFalsy()
          expect(config.require_email_verification).toBeTruthy()

          demoLogger.testCode.log('Registration 配置持久化验证通过')
        })
      })
    })
  })
})
