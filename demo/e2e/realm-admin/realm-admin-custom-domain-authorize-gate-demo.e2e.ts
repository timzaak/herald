// US-CD-005 scenarios 1-3 - Caddy On-Demand TLS authorize (ask) gate; pure API test, no UI.
// host->realm routing was reverted 2026-07-09, so the ask gate is the only testable surface;
// the 200 body must be exactly {"authorized": true} - no realm identity leak.

import { test, expect, cleanupTestData } from '../fixtures/demo-page.fixtures'
import { verifyTestEnvironment } from '../helpers/environment-setup'
import { loginAsAdmin, createBearerApiContext, DEMO_ADMIN } from '../helpers/auth'
import { SettingsPage } from '../pages/settings-page'
import { LoginPage } from '../pages/login-page'

const API_BASE = process.env.API_BASE_URL || 'http://127.0.0.1:8080'

const ASK_KEY = process.env.CUSTOM_DOMAIN_ASK_KEY || 'demo-custom-domain-ask-key'

const FRONTEND_BASE_URL = process.env.BASE_URL || 'http://localhost:3000'

const DEDICATED_HOSTNAME = 'ask-gate-authorize.demo.test'

const UNREGISTERED_HOST = 'evil-unregistered.test'

test.describe('[Realm Admin] Custom-domain authorize (ask) 门禁演示测试', () => {
  let testStartTime: number

  test.afterEach(async ({ page }) => {
    // resetCustomDomainConfig saves an empty hostname (PUT { hostname: null }),
    // which removes the mapping row.
    // All failures are caught + logged so teardown never hard-fails the run.
    try {
      await loginAsAdmin(page, { realmId: 'admin', forceRelogin: true })
      const realmSettings = new SettingsPage(page, undefined, 'admin')
      await realmSettings.goto()
      await realmSettings.waitForReady()
      await realmSettings.resetCustomDomainConfig()
    } catch (error) {
      console.warn('[afterEach] restore-balance failed for realm "admin":', error)
    }

    // ⚠️ MANDATORY: 清理测试数据
    await cleanupTestData(page, 'admin', {
      keepUsers: ['admin@cas.com'],
      timestamp: testStartTime,
    })
  })

  // 映射: [US-CD-005] 场景1（未注册自定义域名不提供证书授权）
  // 来源: docs/user-stories/core/realm-custom-domain.md

  test('未注册域名 → 404 (Caddy declines issuance)', async ({ page, demoLogger }) => {
    // [US-CD-005] 场景1 — 来源: docs/user-stories/core/realm-custom-domain.md
    testStartTime = Date.now()

    await verifyTestEnvironment(page, {
      requiredRealms: ['admin'],
      requiredUsers: ['admin@cas.com'],
      skipRealmVerification: true,
      skipDatabaseCheck: false,
      skipRedisCheck: false,
    })

    await test.step('用正确 ask key 查询一个未在任何 realm 注册的 host', async () => {
      const resp = await page.request.get(
        `${API_BASE}/api/internal/custom-domain/authorize`,
        {
          params: { host: UNREGISTERED_HOST },
          headers: { 'X-Herald-Ask-Key': ASK_KEY },
        },
      )

      // 未注册 host → 404（Caddy 拒绝签发，US-CD-005 场景1）。
      expect(
        resp.status(),
        `未注册 host "${UNREGISTERED_HOST}" 必须返回 404 (got ${resp.status()})`,
      ).toBe(404)

      const body = await resp.json().catch(() => ({}))
      demoLogger.testCode.log(
        `未注册 host "${UNREGISTERED_HOST}" → 404 (body: ${JSON.stringify(body)})`,
      )

      // 404 是错误形状（ErrorResponse {code,message,error,details}），authorized
      // 字段不存在 / 不为 true —— 证书不会被签发。
      expect(
        body.authorized,
        '404 响应体不得含 authorized:true',
      ).not.toBe(true)
    })
  })

  // 映射: [US-CD-005] 场景1（已发布域名的反向：合法域名获授权）
  // 来源: docs/user-stories/core/realm-custom-domain.md

  test('已发布域名 → 200 {"authorized":true}', async ({ page, demoLogger }) => {
    // [US-CD-005] 场景2 — 来源: docs/user-stories/core/realm-custom-domain.md
    testStartTime = Date.now()

    await verifyTestEnvironment(page, {
      requiredRealms: ['admin'],
      requiredUsers: ['admin@cas.com'],
      skipRealmVerification: true,
      skipDatabaseCheck: false,
      skipRedisCheck: false,
    })

    await test.step('Setup: loginAsAdmin + PUT 专用 hostname', async () => {
      // The config endpoint (PUT /api/realms/{realmId}/config/custom-domain)
      // is gated behind `inject_token_identity` + `require_admin_console_token`,
      // which ONLY read the `Authorization: Bearer` header — never cookies.
      // The access token lives in-memory in the frontend store and is injected
      // per-request by the SPA fetch interceptor (`frontend/src/lib/api-client.ts`),
      // so `page.request.*` — which only inherits browser-context cookies —
      // cannot reach it and would 401 with "missing bearer token".
      //
      // `/api/auth/browser-token/switch-client` response and captures the
      // post-switch admin-web-console token. Then issue the PUT through a
      // dedicated APIRequestContext that carries the Bearer header.
      // Mirrors `demo/e2e/billing-admin/points-grant-sdk-demo.e2e.ts:60-75`.
      const loginPage = new LoginPage(page)
      await loginPage.loginAsAdmin(
        DEMO_ADMIN.email,
        DEMO_ADMIN.password,
        DEMO_ADMIN.realmId,
      )
      const apiContext = await createBearerApiContext(loginPage.getAccessToken())
      try {
        // PUT saves the hostname + writes the enabled=true mapping row in one step.
        const saveResp = await apiContext.put(
          `${FRONTEND_BASE_URL}/api/realms/admin/config/custom-domain`,
          { data: { hostname: DEDICATED_HOSTNAME } },
        )
        expect(
          saveResp.status(),
          `PUT for "${DEDICATED_HOSTNAME}" must succeed (got ${saveResp.status()})`,
        ).toBe(200)
        demoLogger.testCode.log(`Setup: PUT "${DEDICATED_HOSTNAME}" → ${saveResp.status()}`)
      } finally {
        await apiContext.dispose()
      }
    })

    await test.step('GET authorize 已保存 host + 正确 key → 200 {"authorized":true}', async () => {
      const resp = await page.request.get(
        `${API_BASE}/api/internal/custom-domain/authorize`,
        {
          params: { host: DEDICATED_HOSTNAME },
          headers: { 'X-Herald-Ask-Key': ASK_KEY },
        },
      )

      expect(
        resp.status(),
        `已发布 host "${DEDICATED_HOSTNAME}" 必须返回 200 (got ${resp.status()})`,
      ).toBe(200)

      const json = await resp.json()

      // 200 响应体必须恰好是 {"authorized": true}（cert-abuse gate）。
      expect(
        json,
        `200 响应体必须等于 {authorized:true} (got ${JSON.stringify(json)})`,
      ).toEqual({ authorized: true })

      demoLogger.testCode.log(`已发布 host "${DEDICATED_HOSTNAME}" → 200 ${JSON.stringify(json)}`)
    })

    // Assertion: 200 响应不得泄漏 realm 信息（证书滥用门禁，design §4.2.2 ask）
    // custom_domain_config.rs:478-484 明确禁止 body 含 realm 标识。
    await test.step('断言 200 响应不含 realm 信息（cert-abuse gate 不得泄漏 realm）', async () => {
      const resp = await page.request.get(
        `${API_BASE}/api/internal/custom-domain/authorize`,
        {
          params: { host: DEDICATED_HOSTNAME },
          headers: { 'X-Herald-Ask-Key': ASK_KEY },
        },
      )
      expect(resp.status()).toBe(200)

      const json = await resp.json()

      // body 必须不含 realmId / realm_id / 任何其他 realm 形字段。
      expect(
        json.realmId,
        'ask 200 body 必须不含 realmId（cert-abuse gate）',
      ).toBeUndefined()
      expect(
        json.realm_id,
        'ask 200 body 必须不含 realm_id（cert-abuse gate）',
      ).toBeUndefined()

      // body 的 key 集合必须恰好是 ["authorized"]。
      const keys = Object.keys(json).sort()
      expect(
        keys,
        `ask 200 body 必须只含 authorized 字段 (got ${JSON.stringify(keys)})`,
      ).toEqual(['authorized'])

      demoLogger.testCode.log('已确认 200 响应不泄漏 realm 信息（仅 authorized 字段）')
    })
  })

  // 映射: [US-CD-005] §4.5 共享密钥门禁（shared-key gate）
  // 来源: docs/user-stories/core/realm-custom-domain.md

  test('缺少/错误的 ask key → 401', async ({ page, demoLogger }) => {
    // 证书授权门禁（ask-key 401）— 规则见 docs/prd/core/realm-custom-domain.md
    testStartTime = Date.now()

    await verifyTestEnvironment(page, {
      requiredRealms: ['admin'],
      requiredUsers: ['admin@cas.com'],
      skipRealmVerification: true,
      skipDatabaseCheck: false,
      skipRedisCheck: false,
    })

    // Step A: 完全不带 X-Herald-Ask-Key → 401
    await test.step('Step A: GET authorize 不带 X-Herald-Ask-Key → 401', async () => {
      const resp = await page.request.get(
        `${API_BASE}/api/internal/custom-domain/authorize`,
        {
          params: { host: DEDICATED_HOSTNAME },
          // 故意不传 X-Herald-Ask-Key
        },
      )

      expect(
        resp.status(),
        `缺少 ask key 必须返回 401 (got ${resp.status()})`,
      ).toBe(401)

      const body = await resp.json().catch(() => ({}))
      demoLogger.testCode.log(`无 ask key → 401 (body: ${JSON.stringify(body)})`)
    })

    // Step B: 带错误 ask key → 401
    await test.step('Step B: GET authorize 带错误 ask key → 401', async () => {
      const resp = await page.request.get(
        `${API_BASE}/api/internal/custom-domain/authorize`,
        {
          params: { host: DEDICATED_HOSTNAME },
          headers: { 'X-Herald-Ask-Key': 'definitely-wrong-key' },
        },
      )

      expect(
        resp.status(),
        `错误 ask key 必须返回 401 (got ${resp.status()})`,
      ).toBe(401)

      const body = await resp.json().catch(() => ({}))
      demoLogger.testCode.log(`错误 ask key → 401 (body: ${JSON.stringify(body)})`)
    })

    // 文档化：host→realm 路由场景（US-CD-005 场景1 终端用户侧）已于 2026-07-09 回退，
    // 只有 ask 门禁可 demo。
    demoLogger.testCode.log(
      '注：US-CD-005 的 host→realm 路由场景已 DEFERRED（2026-07-09 回退），只有 ask 门禁可 demo。',
    )
  })
})
