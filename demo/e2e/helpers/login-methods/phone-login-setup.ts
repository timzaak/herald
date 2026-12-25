// Provisions phone-password + SMS-OTP login for demo runs against Redis-only codes (no real SMS).

import { Page, expect, type APIRequestContext } from '@playwright/test'
import type { UnifiedLogger } from 'playwright-unified-logger'
import { clearSessionData, createAdminApiContext } from '../auth'

const BASE_URL = process.env.BASE_URL || 'http://localhost:3000'

const SMS_CONFIG_KEYS = [
  'provider',
  'aliyun_access_key_id',
  'aliyun_access_key_secret',
  'aliyun_sign_name',
  'aliyun_template_code',
  'twilio_account_sid',
  'twilio_auth_token',
  'twilio_from',
  'twilio_content_sid',
] as const

const SMS_STATUS_POLL_TIMEOUT = 15000

interface SmsChannelStatus {
  configured: boolean
  provider?: string
  missingFields?: string[]
}

async function fetchSmsStatus(api: APIRequestContext): Promise<SmsChannelStatus> {
  const response = await api.get(`${BASE_URL}/api/configs/sms/status`)
  if (!response.ok()) {
    const body = await response.text().catch(() => '')
    throw new Error(`[PhoneLogin Setup] SMS status check failed: ${response.status()} ${body}`)
  }
  return await response.json()
}

async function pollSmsConfigured(api: APIRequestContext, expected: boolean): Promise<void> {
  await expect
    .poll(
      async () => (await fetchSmsStatus(api)).configured,
      { timeout: SMS_STATUS_POLL_TIMEOUT }
    )
    .toBe(expected)
}

async function putPhoneLoginConfig(
  api: APIRequestContext,
  realmId: string,
  enabled: boolean
): Promise<void> {
  const response = await api.put(`${BASE_URL}/api/realms/${realmId}/config/phone-login`, {
    data: { enabled, defaultCountryCode: 'CN' },
  })
  if (!response.ok()) {
    const body = await response.text().catch(() => '')
    throw new Error(
      `[PhoneLogin Setup] Failed to ${enabled ? 'enable' : 'disable'} phone login for realm "${realmId}": ` +
        `${response.status()} ${body}`
    )
  }
  const data = await response.json()
  expect(data.enabled).toBe(enabled)
}

export async function getPhoneLoginConfig(
  api: APIRequestContext,
  realmId: string
): Promise<{ enabled: boolean; defaultCountryCode?: string }> {
  const response = await api.get(`${BASE_URL}/api/realms/${realmId}/config/phone-login`)
  if (!response.ok()) {
    throw new Error(`[PhoneLogin Setup] getPhoneLoginConfig failed: ${response.status()}`)
  }
  return await response.json()
}

export async function ensureSmsChannelConfigured(
  api: APIRequestContext,
  demoLogger: UnifiedLogger,
  realmId: string
): Promise<void> {
  if ((await fetchSmsStatus(api)).configured) {
    demoLogger.testCode.log(
      `[PhoneLogin Setup] SMS channel already configured for realm "${realmId}"; nothing to provision`
    )
    return
  }

  demoLogger.testCode.log(
    `[PhoneLogin Setup] Provisioning temporary Aliyun config for realm "${realmId}" ` +
      `(the phone-login switch's fail-closed write guard requires a configured channel)`
  )
  const response = await api.post(`${BASE_URL}/api/configs/batch`, {
    data: {
      configs: [
        { configType: 'sms', configKey: 'provider', configValue: 'aliyun', isSecret: false, enabled: true },
        {
          configType: 'sms',
          configKey: 'aliyun_access_key_id',
          configValue: 'LTAI_demo_setup_key',
          isSecret: false,
          enabled: true,
        },
        {
          configType: 'sms',
          configKey: 'aliyun_access_key_secret',
          configValue: 'aliyun-demo-setup-secret',
          isSecret: true,
          enabled: true,
        },
        {
          configType: 'sms',
          configKey: 'aliyun_sign_name',
          configValue: 'HeraldDemo',
          isSecret: false,
          enabled: true,
        },
        {
          configType: 'sms',
          configKey: 'aliyun_template_code',
          configValue: 'SMS_demo_setup_template',
          isSecret: false,
          enabled: true,
        },
      ],
    },
  })
  if (!response.ok()) {
    const body = await response.text().catch(() => '')
    throw new Error(
      `[PhoneLogin Setup] Failed to provision SMS config for realm "${realmId}": ${response.status()} ${body}`
    )
  }

  await pollSmsConfigured(api, true)
}

async function deleteAllSmsKeys(api: APIRequestContext, realmId: string): Promise<boolean> {
  let deleteGuarded = false
  for (const key of SMS_CONFIG_KEYS) {
    const response = await api.delete(`${BASE_URL}/api/configs/sms/${key}`)
    if (response.ok() || response.status() === 404) continue
    if (response.status() === 400) {
      deleteGuarded = true
      continue
    }
    const body = await response.text().catch(() => '')
    throw new Error(
      `[PhoneLogin Setup] Failed to delete SMS config "${key}" for realm "${realmId}": ` +
        `${response.status()} ${body}`
    )
  }
  return deleteGuarded
}

/**
 * Deletes the multi-channel region-routing config. Returns true when the delete
 * was guarded (400 — enabled-switch delete protection, retry after disabling).
 * The generic single-channel DELETE never touches `routing_v2` (backend.md §4.7.2),
 * so a leftover routing config from an interrupted routing demo would otherwise
 * keep every later `ensureSmsChannelNotConfigured` failing forever.
 */
export async function clearSmsRoutingConfig(api: APIRequestContext): Promise<boolean> {
  const response = await api.delete(`${BASE_URL}/api/configs/sms/routing`)
  if (response.ok() || response.status() === 404) return false
  if (response.status() === 400) return true
  const body = await response.text().catch(() => '')
  throw new Error(
    `[PhoneLogin Setup] Failed to delete SMS routing config: ${response.status()} ${body}`
  )
}

export async function ensureSmsChannelNotConfigured(
  api: APIRequestContext,
  demoLogger: UnifiedLogger,
  realmId: string
): Promise<void> {
  // Routing config must go first: it is invisible to the single-channel list
  // read below, so a leftover routing_v2 would survive the fast path.
  const routingGuarded = await clearSmsRoutingConfig(api)
  if (routingGuarded) {
    demoLogger.testCode.log(
      `[PhoneLogin Setup] Routing delete guarded by an enabled switch; disabling switch and retrying`
    )
    await putPhoneLoginConfig(api, realmId, false)
    if (await clearSmsRoutingConfig(api)) {
      throw new Error(
        `[PhoneLogin Setup] SMS routing config for realm "${realmId}" still delete-guarded after disabling the switch`
      )
    }
  }

  // No-op fast path: the authoritative list is the cleanup's own final assertion.
  const existing = await api.get(`${BASE_URL}/api/configs/sms`)
  if (!existing.ok()) {
    const body = await existing.text().catch(() => '')
    throw new Error(
      `[PhoneLogin Setup] SMS config read failed for realm "${realmId}": ${existing.status()} ${body}`
    )
  }
  if ((await existing.json()).length === 0) {
    demoLogger.testCode.log(
      `[PhoneLogin Setup] SMS channel already pristine for realm "${realmId}"; nothing to clean`
    )
    return
  }

  const status = await fetchSmsStatus(api)
  demoLogger.testCode.log(
    `[PhoneLogin Setup] SMS channel is configured (provider=${status.provider}); ` +
      `deleting config rows to restore the pristine unconfigured state`
  )

  const deleteGuarded = await deleteAllSmsKeys(api, realmId)
  if (deleteGuarded) {
    demoLogger.testCode.log(
      `[PhoneLogin Setup] Channel delete guarded by an enabled switch; disabling switch and retrying`
    )
    await putPhoneLoginConfig(api, realmId, false)
    const stillGuarded = await deleteAllSmsKeys(api, realmId)
    if (stillGuarded) {
      throw new Error(
        `[PhoneLogin Setup] SMS config rows for realm "${realmId}" still delete-guarded after disabling the switch`
      )
    }
  }

  await pollSmsConfigured(api, false)
  const remaining = await api.get(`${BASE_URL}/api/configs/sms`)
  expect(remaining.ok(), 'SMS cleanup requires a successful authoritative read').toBe(true)
  expect(await remaining.json(), 'All channel rows created by the demo must be removed').toEqual([])
}

export async function enablePhoneLoginForRealm(
  page: Page,
  demoLogger: UnifiedLogger,
  realmId: string
): Promise<void> {
  demoLogger.testCode.log(`[PhoneLogin Setup] Enabling phone login for realm "${realmId}"`)

  const api = await createAdminApiContext(page, demoLogger, realmId)
  try {
    await ensureSmsChannelConfigured(api, demoLogger, realmId)
    await putPhoneLoginConfig(api, realmId, true)
  } finally {
    await api.dispose()
  }

  // Clear the admin session or the next goto /realm/auth/login is redirected away by the root loader.
  await clearSessionData(page)

  demoLogger.testCode.log(`[PhoneLogin Setup] Phone login enabled for realm "${realmId}"`)
}

export async function disablePhoneLoginAndClearChannel(
  page: Page,
  demoLogger: UnifiedLogger,
  realmId: string
): Promise<void> {
  const api = await createAdminApiContext(page, demoLogger, realmId)
  try {
    await putPhoneLoginConfig(api, realmId, false)
    await ensureSmsChannelNotConfigured(api, demoLogger, realmId)
    demoLogger.testCode.log(`[PhoneLogin Setup] Cleanup verified: phone login off; SMS unconfigured (${realmId})`)
  } finally {
    await api.dispose()
    await clearSessionData(page)
  }
}
