// US-SP-005 / US-SP-006: multi-channel SMS region routing admin journeys.
// Seed-reset assumed (shared realm-001 demo env). Synthetic boundary (design D2-4):
// only the test-send success echo; every save/clear/overlap rejection/test-send-400 is real.

import { type Page } from '@playwright/test'
import { test, expect } from '../fixtures/demo-page.fixtures'
import { verifyTestEnvironment } from '../helpers/environment-setup'
import { REALM_ADMINS, createBearerApiContext } from '../helpers/auth'
import { BASE_URL } from '../helpers/oauth-helpers'
import { disablePhoneLoginAndClearChannel } from '../helpers/login-methods/phone-login-setup'
import { SELECTORS } from '../selectors'
import { randomUUID } from 'node:crypto'
import type { UnifiedLogger } from 'playwright-unified-logger'
import { LoginPage } from '../pages/login-page'
import { SettingsPage } from '../pages/settings-page'

const REALM_ID = 'realm-001'

const CN_CHANNEL = {
  channelId: 'cn-aliyun',
  name: 'CN Aliyun',
  provider: 'aliyun' as const,
  accessKeyId: 'LTAI_routing_cn',
  signName: 'HeraldCN',
  secret: 'secret-cn-demo',
  defaultLocale: 'zh-CN',
  defaultTemplateId: 'SMS_CN_DEFAULT',
}
const INTL_CHANNEL = {
  channelId: 'intl-twilio',
  name: 'Intl Twilio',
  provider: 'twilio' as const,
  accountSid: 'AC_routing_intl',
  from: '+15005550006',
  secret: 'secret-intl-demo',
  defaultLocale: 'en',
  defaultTemplateId: 'HX_INTL_DEFAULT',
}

// Derive the admin API channel shape (aliyun*/twilio* credential fields) from
// the UI fixture constants, so the direct-API payload references the same data.
function toApiChannel(channel: typeof CN_CHANNEL | typeof INTL_CHANNEL) {
  const base = {
    id: channel.channelId,
    name: channel.name,
    provider: channel.provider,
    secret: channel.secret,
    defaultLocale: channel.defaultLocale,
    defaultTemplateId: channel.defaultTemplateId,
    templates: {},
  }
  return channel.provider === 'aliyun'
    ? { ...base, aliyunAccessKeyId: channel.accessKeyId, aliyunSignName: channel.signName }
    : { ...base, twilioAccountSid: channel.accountSid, twilioFrom: channel.from }
}

test.describe('[Realm Admin] SMS multi-channel region routing', () => {
  test.beforeEach(async ({ page }) => {
    await verifyTestEnvironment(page, {
      requiredRealms: [REALM_ID], requiredUsers: [REALM_ADMINS[REALM_ID].email],
    })
  })

  test.afterEach(async ({ page, demoLogger }) => {
    await disableAndClear(page, demoLogger)
  })

  async function disableAndClear(page: Page, demoLogger: UnifiedLogger): Promise<void> {
    await disablePhoneLoginAndClearChannel(page, demoLogger, REALM_ID)
  }

  async function configureRouting(settings: SettingsPage): Promise<void> {
    await settings.addSmsChannel(CN_CHANNEL)
    await settings.addSmsChannelTemplate(0, 'en', 'SMS_CN_EN')
    await settings.addSmsChannel(INTL_CHANNEL)
    await settings.addSmsChannelTemplate(1, 'zh-CN', 'HX_INTL_ZH')
    await settings.addSmsRoute({ name: 'China', regions: 'CN', channelName: 'CN Aliyun' })
    await settings.addSmsRoute({ name: 'North America', regions: 'US, CA', channelName: 'Intl Twilio' })
    expect((await settings.saveSmsRouting()).ok(), 'Routing configuration must persist').toBe(true)
  }

  test('US-SP-005: region routing blocks overlaps, rejects unlisted regions and clears back to single-channel', async ({ page, demoLogger }) => {
    const settings = new SettingsPage(page, demoLogger, REALM_ID)
    const adminLogin = new LoginPage(page, demoLogger)
    const admin = REALM_ADMINS[REALM_ID]

    await test.step('Given: pristine SMS config and an authenticated Realm administrator', async () => {
      await disableAndClear(page, demoLogger)
      await adminLogin.loginAsAdmin(admin.email, admin.password, REALM_ID)
      await settings.goto()
      await settings.openSmsRouting()
      await expect(settings.smsRoutingPanel).toBeVisible()
      // US-SP-005 scenario 1: the whitelist contract is stated up front.
      await expect(settings.smsRoutingWhitelistNotice).toBeVisible()
    })

    await test.step('Overlapping routes are blocked instantly and rejected by the real backend', async () => {
      await settings.addSmsChannel(CN_CHANNEL)
      await settings.addSmsChannel(INTL_CHANNEL)
      await settings.addSmsRoute({ name: 'China', regions: 'CN', channelName: 'CN Aliyun' })
      // Route 2 overlaps route 1 on CN (US-SP-005 scenario 2): the UI must
      // block the save before anything reaches the server…
      await settings.addSmsRoute({ name: 'Overlap', regions: 'CN, US', channelName: 'Intl Twilio' })
      await expect(settings.smsRoutingOverlapError).toBeVisible()
      await expect(settings.smsRoutingOverlapError).toContainText('CN')
      await expect(settings.smsRoutingSaveButton).toBeDisabled()

      // …and the server stays the authority: the same overlap via direct API
      // is a real 400 and pollutes nothing.
      const api = await createBearerApiContext(adminLogin.getAccessToken())
      try {
        const rejected = await api.put(`${BASE_URL}/api/configs/sms/routing`, {
          data: {
            channels: [toApiChannel(CN_CHANNEL), toApiChannel(INTL_CHANNEL)],
            routes: [
              { id: randomUUID(), name: 'China', channelId: CN_CHANNEL.channelId, regions: ['CN'] },
              { id: randomUUID(), name: 'Overlap', channelId: INTL_CHANNEL.channelId, regions: ['CN', 'US'] },
            ],
          },
        })
        expect(rejected.status(), 'Overlapping region routes must be rejected by the server').toBe(400)
        // Empty routing state reads back as 200 with empty lists (backend
        // get_sms_routing_config) — pollution would show up as entries here.
        const persisted = await api.get(`${BASE_URL}/api/configs/sms/routing`)
        expect(persisted.status()).toBe(200)
        const persistedBody = await persisted.json()
        expect(
          persistedBody,
          'A rejected routing payload must not be persisted'
        ).toMatchObject({ channels: [], routes: [] })
      } finally {
        await api.dispose()
      }
    })

    await test.step('Fixed routes save for real, survive a reload and keep stored secrets masked', async () => {
      await settings.updateSmsRouteRegions(1, 'US, CA')
      await expect(settings.smsRoutingOverlapError).toHaveCount(0)
      await expect(settings.smsRoutingSaveButton).toBeEnabled()
      expect((await settings.saveSmsRouting()).ok()).toBe(true)

      await settings.goto()
      await settings.openSmsRouting()
      await expect(settings.smsRoutingModeBadge).toBeVisible()
      await expect(settings.smsRoutingAllowedRegions).toContainText('CN')
      await expect(settings.smsRoutingAllowedRegions).toContainText('US')
      await expect(settings.smsRoutingAllowedRegions).toContainText('CA')
      for (const index of [0, 1]) {
        await expect(settings.smsRoutingChannelHasSecretBadge(index)).toBeVisible()
        // Secrets are never echoed back — blank input + saved badge (US-SP-005 scenario 1).
        await expect(settings.smsRoutingChannelSecretInput(index)).toHaveValue('')
      }

      // The stored secret survives a save that carries a blank secret input.
      await settings.renameSmsChannel(0, 'CN Aliyun Renamed')
      expect((await settings.saveSmsRouting()).ok(), 'Blank-secret save must keep stored secrets').toBe(true)
    })

    await test.step('Test SMS to an unlisted region is rejected by the real backend', async () => {
      // No interception: +44 is outside the CN/US/CA whitelist, so the real
      // backend must 400 without falling back to any channel (US-SP-005 scenario 3).
      const sent = await settings.sendTestSmsWithOptions({ phone: '+447911123456' })
      expect(sent.status(), 'Unlisted regions must be rejected without channel fallback').toBe(400)
      await expect(settings.page.locator(SELECTORS.phoneOtp.smsTestError)).toBeVisible()
    })

    await test.step('Clearing routing falls back to single-channel mode', async () => {
      const deleted = await settings.clearSmsRouting()
      expect(deleted.ok(), 'Routing clear must succeed on the real backend').toBe(true)

      await settings.goto()
      await settings.openSmsRouting()
      await expect(settings.smsRoutingClearButton).toHaveCount(0)
    })
  })

  test('US-SP-006: template mappings persist and the test send carries locale with dispatch metadata', async ({ page, demoLogger }) => {
    const settings = new SettingsPage(page, demoLogger, REALM_ID)
    const adminLogin = new LoginPage(page, demoLogger)
    const admin = REALM_ADMINS[REALM_ID]

    await test.step('Given: two channels with locale→template mappings and non-overlapping routes saved', async () => {
      await disableAndClear(page, demoLogger)
      await adminLogin.loginAsAdmin(admin.email, admin.password, REALM_ID)
      await settings.goto()
      await settings.openSmsRouting()
      await configureRouting(settings)
    })

    await test.step('Reloaded panel echoes both channels\' locale→template mappings', async () => {
      await settings.goto()
      await settings.openSmsRouting()
      await expect(settings.smsRoutingChannelTemplateLocaleInput(0, 0)).toHaveValue('en')
      await expect(settings.smsRoutingChannelTemplateIdInput(0, 0)).toHaveValue('SMS_CN_EN')
      await expect(settings.smsRoutingChannelTemplateLocaleInput(1, 0)).toHaveValue('zh-CN')
      await expect(settings.smsRoutingChannelTemplateIdInput(1, 0)).toHaveValue('HX_INTL_ZH')
    })

    await test.step('Test send carries the optional locale and renders dispatch metadata', async () => {
      // Synthetic delivery only (D2-4): assert the request the frontend really
      // sends, then echo the routing contract so the metadata surface renders.
      await page.route('**/api/configs/sms/test', async route => {
        expect(route.request().postDataJSON()).toMatchObject({ phone: '+12125551234', locale: 'zh-CN' })
        await route.fulfill({
          status: 200, contentType: 'application/json',
          body: JSON.stringify({
            message: 'ok', maskedPhone: '+121****1234',
            channelId: 'intl-twilio', provider: 'twilio',
            resolvedLocale: 'zh-CN', templateId: 'HX_INTL_ZH',
          }),
        })
      })
      const sent = await settings.sendTestSmsWithOptions({ phone: '+12125551234', locale: 'zh-CN' })
      expect(sent.ok()).toBe(true)
      await expect(settings.smsTestSuccess).toBeVisible()
      const meta = settings.page.locator(SELECTORS.phoneOtp.smsTestDispatchMeta)
      await expect(meta).toBeVisible()
      await expect(meta).toContainText('intl-twilio')
      await expect(meta).toContainText('twilio')
      await expect(meta).toContainText('zh-CN')
      await expect(meta).toContainText('HX_INTL_ZH')
    })
  })
})
