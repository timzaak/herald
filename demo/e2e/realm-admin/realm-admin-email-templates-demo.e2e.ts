// US-ET-001..004 - tenant email-template console journeys. Seed-reset env assumed;
// leftover tenant rows re-cleared via best-effort API deletes. Email delivery is not
// asserted (backend tests own the send path); assertions hit persisted UI, not toasts.

import { test, expect, cleanupTestData } from '../fixtures/demo-page.fixtures'
import { verifyTestEnvironment, BASE_URL } from '../helpers/environment-setup'
import { loginAsAdmin, createAdminApiContext } from '../helpers/auth'
import { SettingsPage } from '../pages/settings-page'
import type { APIRequestContext, Page } from '@playwright/test'
import type { UnifiedLogger } from 'playwright-unified-logger'

const REALM_ID = 'admin'

// Wire slot identifiers (`templateType` = kind or kind:locale)
const VERIFY_EMAIL = 'verify_email'
const RESET_PASSWORD = 'reset_password'
const RESET_PASSWORD_ZH_CN = 'reset_password:zh-CN'
const LOGIN_OTP = 'login_otp'

// The 5 tenant-scoped manageable kinds (wire list contract)
const ALL_MANAGEABLE_KINDS = [
  'verify_email',
  'reset_password',
  'change_email',
  'email_changed',
  'login_otp',
] as const

// Platform-scoped kinds (US-ET-001 scenario 3)
const PLATFORM_KINDS = ['signup_verify', 'welcome'] as const

// Best-effort teardown (never hard-fails): deletes this realm's tenant email-template rows
// over the admin API. The generic demo cleanup only removes users/plans, so template rows
// must be deleted explicitly to keep the seed state clean for other demos.
async function deleteAllTenantEmailTemplates(api: APIRequestContext): Promise<void> {
  const listResponse = await api.get(`${BASE_URL}/api/configs/email/templates`)
  if (!listResponse.ok()) {
    console.warn(`[email-templates cleanup] list failed: ${listResponse.status()}`)
    return
  }
  const slots = (await listResponse.json()) as Array<{ templateType: string; source: string }>
  // Distinct rows → parallel deletes; warnings emit in row order for deterministic logs.
  const deleteResponses = await Promise.all(
    slots
      .filter((slot) => slot.source === 'tenant')
      .map(async (slot) => ({
        templateType: slot.templateType,
        response: await api.delete(
          `${BASE_URL}/api/configs/email/templates/${encodeURIComponent(slot.templateType)}`
        ),
      }))
  )
  for (const { templateType, response: deleteResponse } of deleteResponses) {
    // 404 = already gone (idempotent)
    if (!deleteResponse.ok() && deleteResponse.status() !== 404) {
      console.warn(
        `[email-templates cleanup] delete "${templateType}" failed: ${deleteResponse.status()}`
      )
    }
  }
}

// createAdminApiContext performs the UI login inside; Test 1 reuses that session.
async function clearTenantEmailTemplates(page: Page, demoLogger: UnifiedLogger): Promise<void> {
  const api = await createAdminApiContext(page, demoLogger, REALM_ID)
  try {
    await deleteAllTenantEmailTemplates(api)
  } finally {
    await api.dispose()
  }
}

test.describe('[Realm Admin] Email Templates Demo', () => {
  let testStartTime: number

  test.afterEach(async ({ page, demoLogger }) => {
    try {
      await clearTenantEmailTemplates(page, demoLogger)
    } catch (error) {
      console.warn('[afterEach] email-template cleanup failed:', error)
    }
    await cleanupTestData(page, REALM_ID, {
      keepUsers: ['admin@cas.com'],
      timestamp: testStartTime,
    })
  })

  // 映射: [US-ET-001] 场景1/2/3 - 查看租户邮件模板与生效来源

  test('US-ET-001: 查看模板列表与生效来源', async ({ page, demoLogger }) => {
    testStartTime = Date.now()
    const settingsPage = new SettingsPage(page, demoLogger, REALM_ID)

    await verifyTestEnvironment(page, {
      requiredRealms: [REALM_ID],
      requiredUsers: ['admin@cas.com'],
      skipRealmVerification: true,
      skipDatabaseCheck: false,
      skipRedisCheck: false,
    })

    await test.step('Given [US-ET-001] 场景2: 本租户从未创建过任何自定义模板', async () => {
      // 幂等清理残留租户行，保证「从未自定义」前置对残留也稳健
      await clearTenantEmailTemplates(page, demoLogger)
    })

    await test.step('When: 打开邮件模板管理入口（Realm 设置邮件区域）', async () => {
      await settingsPage.goto()
      await settingsPage.waitForReady()
      await settingsPage.openEmailTemplates()
    })

    await test.step('Then [US-ET-001] 场景1: 5 类认证邮件槽位全部可见且带来源标识', async () => {
      for (const kind of ALL_MANAGEABLE_KINDS) {
        await settingsPage.expectSlotVisible(kind)
        const source = await settingsPage.getSlotSource(kind)
        // 从未自定义 → 生效来源只能是全局或内置（场景2 语义）
        expect(['global', 'builtin']).toContain(source)
      }
      demoLogger.testCode.log('5 类槽位齐全，来源均为全局/内置语义')
    })

    await test.step('Then [US-ET-001] 场景3: 平台作用域类型不出现在租户入口', async () => {
      // WHY: 平台类型不属于租户管理面，出现即越权暴露（PRD 验收目标 6）
      for (const kind of PLATFORM_KINDS) {
        await expect(settingsPage.emailTemplateCard(kind)).toHaveCount(0)
      }
      demoLogger.testCode.log('signup_verify / welcome 卡片计数 0')
    })

    await test.step('Then [US-ET-001] 场景2: 默认内容完整可见（可作为自定义起点）', async () => {
      await settingsPage.openSlotEditor(RESET_PASSWORD)
      const draft = await settingsPage.getTemplateDraft()
      // 完整三段默认内容可见：非空即可（不硬编码内置文案）
      expect(draft.subject.trim().length).toBeGreaterThan(0)
      expect(draft.text.trim().length).toBeGreaterThan(0)
      expect(draft.html.trim().length).toBeGreaterThan(0)
      await settingsPage.closeTemplateEditor()
      demoLogger.testCode.log('默认模板三段内容在编辑器中完整可见')
    })
  })

  // 映射: [US-ET-002] 场景1/2 - 自定义模板保存与校验拦截

  test('US-ET-002: 自定义模板保存与校验拦截', async ({ page, demoLogger }) => {
    testStartTime = Date.now()
    const settingsPage = new SettingsPage(page, demoLogger, REALM_ID)

    await verifyTestEnvironment(page, {
      requiredRealms: [REALM_ID],
      requiredUsers: ['admin@cas.com'],
      skipRealmVerification: true,
      skipDatabaseCheck: false,
      skipRedisCheck: false,
    })

    await loginAsAdmin(page, { realmId: REALM_ID })

    const customSubject = '[et-demo] Verify your {{brand_name}} account'
    const customText = 'Welcome to {{brand_name}}! Confirm your address: {{action_url}}'
    const customHtml = '<p>[et-demo] Welcome to {{brand_name}}</p><p><a href="{{action_url}}">Confirm</a></p>'

    await test.step('进入邮件模板管理入口', async () => {
      await settingsPage.goto()
      await settingsPage.waitForReady()
      await settingsPage.openEmailTemplates()
    })

    await test.step('Phase A [US-ET-002] 场景1: 编辑 verify_email 三段并保存 → 生效', async () => {
      await settingsPage.openSlotEditor(VERIFY_EMAIL)
      await settingsPage.fillTemplateDraft({
        subject: customSubject,
        text: customText,
        html: customHtml,
      })
      await settingsPage.saveTemplate()

      await expect
        .poll(() => settingsPage.getSlotSource(VERIFY_EMAIL), { timeout: 15000 })
        .toBe('tenant')
      await expect(settingsPage.emailTemplateSlot(VERIFY_EMAIL)).toContainText('[et-demo]')
      demoLogger.testCode.log('保存成功，来源变为租户自定义且生效主题为自定义文案')
    })

    await test.step('Phase B [US-ET-002] 场景2: 未知变量保存被拒、草稿保留、来源不变', async () => {
      const invalidText = 'Broken draft with {{totally_unknown_et_demo}} variable'

      await settingsPage.openSlotEditor(VERIFY_EMAIL)
      await settingsPage.fillTemplateDraft({ text: invalidText })
      await settingsPage.attemptSaveExpectingError()

      // 常驻字段级错误可见且定位到具体原因（后端消息回显非法变量名）
      const fieldError = settingsPage.emailTemplateEditorFieldError('text')
      await expect(fieldError).toBeVisible()
      await expect(fieldError).toContainText('totally_unknown_et_demo')

      const draft = await settingsPage.getTemplateDraft()
      expect(draft.text).toBe(invalidText)
      expect(draft.subject).toBe(customSubject)
      expect(draft.html).toBe(customHtml)

      // 槽位来源未变：服务端保持上次有效状态（坏模板在保存时拦截而非发信时失败）
      await settingsPage.closeTemplateEditor()
      expect(await settingsPage.getSlotSource(VERIFY_EMAIL)).toBe('tenant')
      demoLogger.testCode.log('非法草稿被 400 拒绝，字段错误可见且草稿保留')
    })
  })

  // 映射: [US-ET-003] 场景1/2 组合旅程 - 删除自定义模板回落默认（前置经 UI 造数）

  test('US-ET-003: 删除自定义模板回落默认', async ({ page, demoLogger }) => {
    testStartTime = Date.now()
    const settingsPage = new SettingsPage(page, demoLogger, REALM_ID)

    await verifyTestEnvironment(page, {
      requiredRealms: [REALM_ID],
      requiredUsers: ['admin@cas.com'],
      skipRealmVerification: true,
      skipDatabaseCheck: false,
      skipRedisCheck: false,
    })

    await loginAsAdmin(page, { realmId: REALM_ID })

    await test.step('进入邮件模板管理入口', async () => {
      await settingsPage.goto()
      await settingsPage.waitForReady()
      await settingsPage.openEmailTemplates()
    })

    await test.step('Given [US-ET-003] 场景2: 经 UI 创建 reset_password 默认模板 + zh-CN 变体', async () => {
      await settingsPage.openSlotEditor(RESET_PASSWORD)
      await settingsPage.fillTemplateDraft({
        subject: '[et-demo] Reset your {{brand_name}} password',
        text: 'Reset link: {{action_url}}',
        html: '<p>[et-demo] reset {{action_url}}</p>',
      })
      await settingsPage.saveTemplate()
      await expect
        .poll(() => settingsPage.getSlotSource(RESET_PASSWORD), { timeout: 15000 })
        .toBe('tenant')

      // zh-CN 语言变体（快捷选项）：`kind:locale` 槽位自此经真实 UI 保存/删除端到端确认
      await settingsPage.openNewVariantEditor(RESET_PASSWORD, 'zh-CN')
      await settingsPage.fillTemplateDraft({
        subject: '[et-demo] 重置你的 {{brand_name}} 密码',
        text: '重置链接: {{action_url}}',
        html: '<p>[et-demo] 重置 {{action_url}}</p>',
      })
      await settingsPage.saveTemplate()
      await settingsPage.expectSlotVisible(RESET_PASSWORD_ZH_CN)
      expect(await settingsPage.getSlotSource(RESET_PASSWORD_ZH_CN)).toBe('tenant')
      demoLogger.testCode.log('基础模板与 zh-CN 变体均已创建（来源=租户自定义）')
    })

    await test.step('When/Then [US-ET-003] 场景2: 删除变体 → 回退本租户无语言模板', async () => {
      await settingsPage.deleteSlot(RESET_PASSWORD_ZH_CN)

      // 回退结果态：删除确认明示的回退来源是本租户无语言模板（非全局/内置）
      expect(await settingsPage.getDeleteFallbackSource()).toBe('tenant')
      await expect(settingsPage.emailTemplateDeleteDialogFallbackSubject).toContainText('[et-demo]')
      await settingsPage.closeDeleteDialog()

      await settingsPage.expectSlotAbsent(RESET_PASSWORD_ZH_CN)
      expect(await settingsPage.getSlotSource(RESET_PASSWORD)).toBe('tenant')
      demoLogger.testCode.log('变体删除后回退到本租户无语言模板，基础槽位保持租户自定义')
    })

    await test.step('When/Then [US-ET-003] 场景1: 删除基础 → 回落内置，删除入口消失', async () => {
      await settingsPage.deleteSlot(RESET_PASSWORD)

      // seed-reset 环境无全局行 → 回退来源为内置默认
      expect(await settingsPage.getDeleteFallbackSource()).toBe('builtin')
      await settingsPage.closeDeleteDialog()

      await expect
        .poll(() => settingsPage.getSlotSource(RESET_PASSWORD), { timeout: 15000 })
        .toBe('builtin')
      // 无自定义行后该槽位删除入口不再渲染（无行可删的 UI 面体现）
      await expect(settingsPage.emailTemplateSlotDeleteButton(RESET_PASSWORD)).toHaveCount(0)

      await settingsPage.openSlotEditor(RESET_PASSWORD)
      const draft = await settingsPage.getTemplateDraft()
      expect(draft.subject).not.toContain('[et-demo]')
      await settingsPage.closeTemplateEditor()
      demoLogger.testCode.log('基础删除后来源回落内置默认，默认内容重新可见')
    })
  })

  // 映射: [US-ET-004] 场景1/2 - 示例变量预览（场景 2 先行：非法预览在无先前成功结果时
  // 断言最强形式——零渲染输出；成功预览会保留旧结果区，先成功后非法会掩盖该断言）

  test('US-ET-004: 示例变量预览', async ({ page, demoLogger }) => {
    testStartTime = Date.now()
    const settingsPage = new SettingsPage(page, demoLogger, REALM_ID)

    await verifyTestEnvironment(page, {
      requiredRealms: [REALM_ID],
      requiredUsers: ['admin@cas.com'],
      skipRealmVerification: true,
      skipDatabaseCheck: false,
      skipRedisCheck: false,
    })

    await loginAsAdmin(page, { realmId: REALM_ID })

    await test.step('进入邮件模板管理入口并打开 login_otp 编辑器（code 族类型）', async () => {
      await settingsPage.goto()
      await settingsPage.waitForReady()
      await settingsPage.openEmailTemplates()
      await settingsPage.openSlotEditor(LOGIN_OTP)
    })

    await test.step('场景2 [US-ET-004]: 未闭合占位符预览 → 确定性报错而非空白渲染', async () => {
      await settingsPage.fillTemplateDraft({ subject: '[et-demo] broken {{code' })
      const response = await settingsPage.openPreview()
      expect(response.status(), 'invalid draft preview must be rejected with 400').toBe(400)

      // 字段级确定性提示可见（定位到 subject 与原因），而非静默成功
      const fieldError = settingsPage.emailTemplateEditorFieldError('subject')
      await expect(fieldError).toBeVisible()
      await expect(fieldError).toContainText('unclosed')

      // 绝不渲染空白输出：无任何成功预览结果区（空白渲染会让管理员误判草稿已生效）
      await expect(settingsPage.emailTemplateEditorPreviewSubject).toHaveCount(0)
      demoLogger.testCode.log('非法草稿预览获得字段级确定性提示，无渲染输出')
    })

    await test.step('场景1 [US-ET-004]: 合法草稿预览 → 示例值真实渲染、占位符全替换', async () => {
      await settingsPage.fillTemplateDraft({
        subject: '[et-demo] {{brand_name}} login code',
        text: 'Your {{brand_name}} code is {{code}}',
        html: '<p>code: {{code}}</p>',
      })
      const response = await settingsPage.openPreview()
      expect(response.ok(), 'preview must succeed for a valid draft').toBeTruthy()

      const subject = (
        (await settingsPage.emailTemplateEditorPreviewSubject.textContent()) ?? ''
      ).trim()
      const text = ((await settingsPage.emailTemplateEditorPreviewText.textContent()) ?? '').trim()
      const html = await settingsPage.getPreviewHtmlSource()

      // 预览以当前草稿渲染（含未保存的 [et-demo] 标记，而非已存默认值）
      expect(subject).toContain('[et-demo]')
      // 后端契约固定的示例验证码 123456 必须真实渲染（login_otp 属 code 族）
      expect(text).toContain('123456')
      expect(html).toContain('123456')

      // 占位符全部被替换：预览要证明变量真实渲染而非原样展示（品牌名不断言
      // 具体值——白标可变——由「无 {{ 残留」保证被非空值替换）
      for (const output of [subject, text, html]) {
        expect(output).not.toContain('{{')
      }
      demoLogger.testCode.log('预览渲染示例验证码 123456，占位符零残留（通道无关、不发信）')
    })
  })
})
