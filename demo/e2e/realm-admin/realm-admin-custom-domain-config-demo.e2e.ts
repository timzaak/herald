// US-CD-001 scenarios 1-3 - custom-domain config single-save; host-mapping was reverted 2026-07-09,
// so no host-based public entry is asserted. Assertions land on persisted GET-config state / direct-PUT 409.

import { test, expect, cleanupTestData } from '../fixtures/demo-page.fixtures'
import { verifyTestEnvironment } from '../helpers/environment-setup'
import { loginAsAdmin, createBearerApiContext, clearSessionData, DEMO_ADMIN, REALM_ADMINS } from '../helpers/auth'
import { SettingsPage } from '../pages/settings-page'
import { LoginPage } from '../pages/login-page'
import type { CustomDomainFormValues } from '../pages/settings-page'
import type { APIRequestContext } from '@playwright/test'

const BASE_URL = process.env.BASE_URL || 'http://localhost:3000'

const CONFIGURED_CNAME_TARGET = 'custom.demo.herald.local'

const TOUCHED_REALMS = ['admin', 'realm-001'] as const

async function getCustomDomainState(
  apiContext: APIRequestContext,
  realmId: string,
): Promise<{
  published: { hostname: string | null }
  cnameTarget: string
}> {
  const resp = await apiContext.get(
    `${BASE_URL}/api/realms/${realmId}/config/custom-domain`,
  )
  expect(resp.ok(), `GET custom-domain config for "${realmId}" must succeed`).toBeTruthy()
  return resp.json()
}

async function loginAsAdminBearer(
  page: import('@playwright/test').Page,
  realmId: string,
): Promise<APIRequestContext> {
  // Drop any prior session (cookies + storage) so LoginPage.loginAsAdmin lands
  // on a clean /auth/login and logs in as the requested realm's admin. The
  // access token lives only in SPA memory, so without clearing cookies a stale
  // authenticated session survives the page load and the auth gate redirects
  // off the login page before the card renders.
  await clearSessionData(page)
  const loginPage = new LoginPage(page)
  const creds = REALM_ADMINS[realmId] || DEMO_ADMIN
  await loginPage.loginAsAdmin(creds.email, creds.password, realmId)
  return createBearerApiContext(loginPage.getAccessToken())
}

test.describe('[Realm Admin] Custom-domain 配置演示测试', () => {
  let testStartTime: number
  let settingsPage: SettingsPage

  test.afterEach(async ({ page }) => {
    // resetCustomDomainConfig per touched realm is best-effort (catches + warns
    // internally) so teardown never hard-fails.
    for (const realm of TOUCHED_REALMS) {
      try {
        const realmSettings = new SettingsPage(page, undefined, realm)
        await loginAsAdmin(page, { realmId: realm, forceRelogin: true })
        await realmSettings.goto()
        await realmSettings.waitForReady()
        await realmSettings.resetCustomDomainConfig()
      } catch (error) {
        console.warn(`[afterEach] clear failed for realm "${realm}":`, error)
      }
    }

    // ⚠️ MANDATORY: 清理测试数据
    await cleanupTestData(page, 'admin', {
      keepUsers: ['admin@cas.com'],
      timestamp: testStartTime,
    })
  })

  // 映射: [US-CD-001] 场景1（保存自定义域名）、场景2（CNAME 指引 + 生效状态展示）

  test('保存域名与 CNAME 指引展示', async ({ page, demoLogger }) => {
    // [US-CD-001] 场景1/场景2
    testStartTime = Date.now()
    const realmId = 'admin'
    settingsPage = new SettingsPage(page, demoLogger, realmId)

    await verifyTestEnvironment(page, {
      requiredRealms: [realmId],
      requiredUsers: ['admin@cas.com'],
      skipRealmVerification: true,
      skipDatabaseCheck: false,
      skipRedisCheck: false,
    })

    const values: CustomDomainFormValues = {
      hostname: 'login.acme.com',
    }

    // 中间件只读 Authorization Bearer 头，page.request 无 token 会 401）。
    const apiContext = await loginAsAdminBearer(page, realmId)
    try {
      await test.step('登录并进入 Custom-domain 配置 Tab', async () => {
        await settingsPage.goto()
        await settingsPage.waitForReady()
        await settingsPage.switchToCustomDomainTab()
      })

      // Step A [US-CD-001] 场景1: 填入域名并保存 → published.hostname 生效
      await test.step('Step A [US-CD-001] 场景1: 填入域名并保存', async () => {
        await settingsPage.fillCustomDomainForm(values)
        await settingsPage.saveCustomDomain()
        demoLogger.testCode.log('域名已保存（单次保存即生效）')
      })

      // Step B [US-CD-001] 场景2: CNAME 指引面板展示配置的 cname_target
      await test.step('Step B [US-CD-001] 场景2: CNAME 指引面板包含配置的 cname_target', async () => {
        const guidanceText = await settingsPage.getCnameGuidanceText()
        expect(guidanceText.length, 'CNAME guidance panel must render non-empty').toBeGreaterThan(0)
        expect(
          guidanceText,
          `CNAME guidance must contain the configured cname_target "${CONFIGURED_CNAME_TARGET}"`,
        ).toContain(CONFIGURED_CNAME_TARGET)
        demoLogger.testCode.log(`CNAME 指引面板包含 cname_target: ${CONFIGURED_CNAME_TARGET}`)
      })

      // Step C [US-CD-001] 场景2: CNAME/TLS 生效状态展示（状态徽章存在，非瞬态）
      await test.step('Step C [US-CD-001] 场景2: CNAME/TLS 状态徽章渲染', async () => {
        await expect(page.getByTestId('custom-domain-status-cname')).toBeVisible({ timeout: 10000 })
        await expect(page.getByTestId('custom-domain-status-tls')).toBeVisible({ timeout: 10000 })
        demoLogger.testCode.log('CNAME/TLS 状态徽章已渲染')
      })

      // Step D: 通过 GET 断言 published.hostname == 保存的值
      await test.step('Step D: 通过 GET 断言 published.hostname == 保存值', async () => {
        const state = await getCustomDomainState(apiContext, realmId)
        expect(
          state.published.hostname,
          'published.hostname must equal the just-saved value',
        ).toBe('login.acme.com')
        demoLogger.testCode.log(`published.hostname=${state.published.hostname} (保存生效)`)
      })
    } finally {
      await apiContext.dispose()
    }
  })

  // 映射: [US-CD-001] 场景1（重新保存覆盖当前域名）

  test('切换域名（重新保存覆盖当前域名）', async ({ page, demoLogger }) => {
    // [US-CD-001] 场景1 — 保存 hostname A，再保存 hostname B → published == B。
    testStartTime = Date.now()
    const realmId = 'admin'
    settingsPage = new SettingsPage(page, demoLogger, realmId)

    await verifyTestEnvironment(page, {
      requiredRealms: [realmId],
      requiredUsers: ['admin@cas.com'],
      skipRealmVerification: true,
      skipDatabaseCheck: false,
      skipRedisCheck: false,
    })

    const hostnameA = 'switch-a.cd.test'
    const hostnameB = 'switch-b.cd.test'

    const apiContext = await loginAsAdminBearer(page, realmId)
    try {
      await test.step('登录并进入 Custom-domain 配置 Tab', async () => {
        await settingsPage.goto()
        await settingsPage.waitForReady()
        await settingsPage.switchToCustomDomainTab()
      })

      await test.step('保存 hostname A', async () => {
        await settingsPage.fillCustomDomainForm({ hostname: hostnameA })
        await settingsPage.saveCustomDomain()
        demoLogger.testCode.log(`hostname A (${hostnameA}) 已保存`)
      })

      await test.step('通过 GET 确认 published == A', async () => {
        const state = await getCustomDomainState(apiContext, realmId)
        expect(state.published.hostname).toBe(hostnameA)
      })

      await test.step('保存 hostname B（覆盖 A）', async () => {
        await settingsPage.fillCustomDomainForm({ hostname: hostnameB })
        await settingsPage.saveCustomDomain()
        demoLogger.testCode.log(`hostname B (${hostnameB}) 已保存（覆盖 A）`)
      })

      await test.step('通过 GET 断言 published == B', async () => {
        const state = await getCustomDomainState(apiContext, realmId)
        expect(
          state.published.hostname,
          'published.hostname must equal the newly-saved value',
        ).toBe(hostnameB)
        demoLogger.testCode.log(`published.hostname=${state.published.hostname} (切换生效)`)
      })
    } finally {
      await apiContext.dispose()
    }
  })

  // 映射: [US-CD-001] 场景3（自定义域名全局唯一）

  test('域名全局唯一冲突', async ({ page, demoLogger }) => {
    // [US-CD-001] 场景3
    // 在 realm-001 保存 unique hostname，然后在 admin 尝试保存相同 hostname → 期望 409。
    // 优先通过直接 PUT 断言 409（可靠、持久），而非瞬态表单错误/toast。
    testStartTime = Date.now()

    await verifyTestEnvironment(page, {
      requiredRealms: ['admin'],
      requiredUsers: ['admin@cas.com'],
      skipRealmVerification: true,
      skipDatabaseCheck: false,
      skipRedisCheck: false,
    })

    const conflictRealm = 'realm-001'
    const otherRealm = 'admin'
    const uniqueHostname = 'unique.cd.test'

    await test.step(`在 ${conflictRealm} 保存独特 hostname ${uniqueHostname}`, async () => {
      const conflictSettings = new SettingsPage(page, demoLogger, conflictRealm)
      await loginAsAdmin(page, { realmId: conflictRealm, forceRelogin: true })
      await conflictSettings.goto()
      await conflictSettings.waitForReady()
      await conflictSettings.switchToCustomDomainTab()
      await conflictSettings.fillCustomDomainForm({ hostname: uniqueHostname })
      await conflictSettings.saveCustomDomain()
      demoLogger.testCode.log(`${conflictRealm} 已保存 ${uniqueHostname}`)
    })

    await test.step(`在 ${otherRealm} 直接 PUT 相同 hostname → 期望 409`, async () => {
      // （/config/custom-domain）被 inject_token_identity + require_admin_console_token
      // 门禁，只读 Authorization Bearer 头；page.request.* 只继承 cookie、无 token
      // 会在冲突检查前就被 401，掩盖真正的 409。以 bearer context 发起 PUT。
      const apiContext = await loginAsAdminBearer(page, otherRealm)
      try {
        const resp = await apiContext.put(
          `${BASE_URL}/api/realms/${otherRealm}/config/custom-domain`,
          { data: { hostname: uniqueHostname } },
        )

        // 域名全局唯一：otherRealm 不得占用 conflictRealm 已保存的 hostname → 409。
        expect(
          resp.status(),
          `PUT with already-occupied hostname must return 409 (got ${resp.status()})`,
        ).toBe(409)

        const body = await resp.json().catch(() => ({}))
        demoLogger.testCode.log(
          `${otherRealm} PUT ${uniqueHostname} → 409 (body: ${JSON.stringify(body)})`,
        )

        const otherState = await getCustomDomainState(apiContext, otherRealm)
        expect(
          otherState.published.hostname,
          'failed conflict save must NOT mutate otherRealm published config',
        ).not.toBe(uniqueHostname)
        demoLogger.testCode.log(`${otherRealm} published 未被冲突保存污染`)
      } finally {
        await apiContext.dispose()
      }
    })
  })
})
