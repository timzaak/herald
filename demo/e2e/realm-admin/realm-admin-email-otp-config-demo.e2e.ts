// US-EO-003 - enable/disable Email-OTP + independent autoRegister control.
// The OTP toggle is disabled until an email channel exists (Phase 0 seeds Resend first);
// scenes 4/5 (cross-realm 403, unconfigured rejection) are backend-test coverage only.

import { test, expect, cleanupTestData } from '../fixtures/demo-page.fixtures'
import { verifyTestEnvironment } from '../helpers/environment-setup'
import { loginAsAdmin } from '../helpers/auth'
import { SettingsPage } from '../pages/settings-page'

test.describe('[Realm Admin] Email-OTP 配置综合演示测试', () => {
  let testStartTime: number
  let settingsPage: SettingsPage | undefined
  const realmId = 'realm-001'

  test.afterEach(async ({ page }) => {
    // Best-effort: 关闭 Email-OTP，保证该 Realm 在本测试结束后处于
    // OTP-off 状态，避免影响其它 Demo（例如 email-otp 登录流程）。
    // resetEmailOtpConfig 内部已 try/catch，不会硬失败本测试。
    if (settingsPage) {
      await settingsPage.resetEmailOtpConfig()
    }

    // ⚠️ MANDATORY: 清理测试数据
    await cleanupTestData(page, realmId, {
      keepUsers: ['admin@realm-001.com'],
      timestamp: testStartTime,
    })
  })

  // 用户故事 US-EO-003：Realm 管理员配置邮箱验证码登录与自动注册

  test('US-EO-003: admin enables/disables Email-OTP and toggles autoRegister', async ({ page, demoLogger }) => {
    testStartTime = Date.now()
    settingsPage = new SettingsPage(page, demoLogger, realmId)

    // ⚠️ MANDATORY: 验证环境状态
    await verifyTestEnvironment(page, {
      requiredRealms: [realmId],
      requiredUsers: ['admin@realm-001.com'],
      skipRealmVerification: true, // Optimized: skip deep realm checks
      skipDatabaseCheck: false,    // Keep health check
      skipRedisCheck: false,       // Keep health check
    })

    await loginAsAdmin(page, { realmId })

    await settingsPage.goto()
    await settingsPage.waitForReady()

    //
    // Email-OTP 的两个开关在 `emailStatus.configured === false` 时处于
    // disabled 状态（前端 email-config-form.tsx 的 emailOtpDisabled）。
    // realm-001 种子数据未配置邮箱，因此必须先配置邮箱通道（这里用 Resend
    // 最小字段集：provider + from_address + resend_api_key），使 configured
    // 变为 true，OTP 开关才会被启用。范式参考 realm-admin-email-config-demo。

    await test.step('Phase 0: 配置邮箱通道以启用 OTP 开关', async () => {
      await test.step('切到 Email tab', async () => {
        await settingsPage.switchToEmailTab()
      })

      await test.step('配置 Resend 邮箱提供商并保存', async () => {
        await settingsPage.configureResend({
          provider: 'resend',
          fromAddress: 'otp-demo@example.com',
          resendApiKey: 're_otp_demo_test_key',
        })
        await settingsPage.saveEmailConfig()
      })

      await test.step('断言邮箱已 configured（OTP 开关前置满足）', async () => {
        await expect.poll(async () => settingsPage.isEmailConfigured(), {
          timeout: 15000,
        }).toBe(true)
      })
    })

    await test.step('Phase 1: 验证初始配置状态', async () => {
      await test.step('导航到 Settings -> Email-OTP 页面', async () => {
        await settingsPage.switchToEmailOtpTab()
      })

      await test.step('验证 Email-OTP 配置开关可见', async () => {
        await expect(settingsPage.emailOtpEnabledSwitch).toBeVisible()
        await expect(settingsPage.emailOtpAutoRegisterSwitch).toBeVisible()
      })

      await test.step('获取当前 Email-OTP 配置状态', async () => {
        const config = await settingsPage.getEmailOtpConfig()
        demoLogger.testCode.log('Current Email-OTP Config:', config)

        expect(config).toHaveProperty('enabled')
        expect(config).toHaveProperty('auto_register')

        demoLogger.testCode.log('Email-OTP Configuration status retrieved successfully')
      })
    })

    await test.step('Phase 2: 启用 Email-OTP 并开启 autoRegister', async () => {
      await test.step('启用 Email-OTP 与 autoRegister 并保存', async () => {
        await settingsPage.enableEmailOtp()
        await settingsPage.enableAutoRegister()
        await settingsPage.saveEmailOtpConfig()
      })

      await test.step('断言两者均为 true', async () => {
        const config = await settingsPage.getEmailOtpConfig()
        expect(config.enabled).toBe(true)
        expect(config.auto_register).toBe(true)
        demoLogger.testCode.log('Email-OTP enabled + autoRegister on')
      })
    })

    // Phase 3: 保持 OTP 开启，单独关闭 autoRegister（证明两开关独立 — US-EO-003 场景 2）

    await test.step('Phase 3: 保持 OTP 开启，单独关闭 autoRegister（两开关独立性）', async () => {
      await test.step('关闭 autoRegister 并保存（Email-OTP 保持开启）', async () => {
        await settingsPage.disableAutoRegister()
        await settingsPage.saveEmailOtpConfig()
      })

      await test.step('断言 enabled=true 且 auto_register=false', async () => {
        const config = await settingsPage.getEmailOtpConfig()
        expect(config.enabled).toBe(true)
        expect(config.auto_register).toBe(false)
        demoLogger.testCode.log('Email-OTP still enabled, autoRegister independently disabled')
      })
    })

    // Phase 4: 关闭 Email-OTP（平滑降级配置侧 — US-EO-003 场景 3 配置侧）

    await test.step('Phase 4: 关闭 Email-OTP（平滑降级配置侧）', async () => {
      await test.step('禁用 Email-OTP 并保存', async () => {
        await settingsPage.disableEmailOtp()
        await settingsPage.saveEmailOtpConfig()
      })

      await test.step('断言两者均为 false', async () => {
        const config = await settingsPage.getEmailOtpConfig()
        expect(config.enabled).toBe(false)
        expect(config.auto_register).toBe(false)
        demoLogger.testCode.log('Email-OTP disabled (graceful degradation)')
      })
    })

    await test.step('Phase 5: 验证配置持久化', async () => {
      await test.step('刷新页面并重新进入 Email-OTP Tab', async () => {
        await page.reload()
        await settingsPage.waitForReady()
        await settingsPage.switchToEmailOtpTab()
      })

      await test.step('断言刷新后配置仍为 false/false', async () => {
        const config = await settingsPage.getEmailOtpConfig()
        expect(config.enabled).toBe(false)
        expect(config.auto_register).toBe(false)
        demoLogger.testCode.log('Configuration persisted after page reload')
      })
    })

    // NOT-COVERED: US-EO-003 场景 4（跨 Realm 403 守卫）— 见文件头声明，由后端测试覆盖。
  })
})
