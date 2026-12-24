// Provisions email-OTP login for a demo run against Redis-only codes (no real mail). Fake Resend config enables
// the write-path guard; the channel is restored to unconfigured afterwards so send silently skips.

import { Page, expect, type APIRequestContext } from '@playwright/test'
import type { UnifiedLogger } from 'playwright-unified-logger'
import { clearSessionData, createAdminApiContext } from '../auth'

const BASE_URL = process.env.BASE_URL || 'http://localhost:3000'

const EMAIL_CONFIG_KEYS = [
  'provider',
  'from_address',
  'resend_api_key',
  'smtp_host',
  'smtp_port',
  'smtp_username',
  'smtp_password',
  'smtp_encryption',
] as const

const EMAIL_STATUS_POLL_TIMEOUT = 15000

interface EmailChannelStatus {
  configured: boolean
  provider?: string
}

async function fetchEmailStatus(
  api: APIRequestContext,
  realmId: string
): Promise<EmailChannelStatus> {
  const response = await api.get(`${BASE_URL}/api/configs/email/status`)
  if (!response.ok()) {
    const body = await response.text().catch(() => '')
    throw new Error(
      `[EmailOtp Setup] Email status check failed for realm "${realmId}": ` +
        `${response.status()} ${body}`
    )
  }
  return await response.json()
}

async function pollEmailConfigured(
  api: APIRequestContext,
  expected: boolean
): Promise<void> {
  await expect
    .poll(
      async () => {
        const response = await api.get(`${BASE_URL}/api/configs/email/status`)
        if (response.ok()) {
          return (await response.json()).configured
        }
        if (response.status() === 401 || response.status() === 403) {
          const body = await response.text().catch(() => '')
          throw new Error(
            `[EmailOtp Setup] Email status poll got ${response.status()} (admin token rejected?) ${body}`
          )
        }
        return false
      },
      { timeout: EMAIL_STATUS_POLL_TIMEOUT }
    )
    .toBe(expected)
}

export async function ensureEmailChannelNotConfigured(
  api: APIRequestContext,
  demoLogger: UnifiedLogger,
  realmId: string
): Promise<void> {
  const status = await fetchEmailStatus(api, realmId)

  if (!status.configured) {
    demoLogger.testCode.log(
      `[EmailOtp Setup] Email channel already unconfigured for realm "${realmId}"; nothing to clean up`
    )
    return
  }

  demoLogger.testCode.log(
    `[EmailOtp Setup] Email channel is configured (provider=${status.provider}); ` +
      `deleting config rows so OTP send silently skips instead of 500ing`
  )
  // Deletes hit distinct keys, each tolerating 404 — run in parallel, check errors in key order (fail loud).
  // parallel; errors are then checked in key order for a deterministic
  // fail-loud message.
  const deleteResponses = await Promise.all(
    EMAIL_CONFIG_KEYS.map(async (key) => ({
      key,
      response: await api.delete(`${BASE_URL}/api/configs/email/${key}`),
    }))
  )
  for (const { key, response: deleteResponse } of deleteResponses) {
    // 404 = key never stored; everything else must fail loud.
    if (!deleteResponse.ok() && deleteResponse.status() !== 404) {
      const body = await deleteResponse.text().catch(() => '')
      throw new Error(
        `[EmailOtp Setup] Failed to delete email config "${key}" for realm "${realmId}": ` +
          `${deleteResponse.status()} ${body}`
      )
    }
  }

  await pollEmailConfigured(api, false)
}

export async function ensureEmailChannelConfigured(
  api: APIRequestContext,
  demoLogger: UnifiedLogger,
  realmId: string
): Promise<void> {
  if ((await fetchEmailStatus(api, realmId)).configured) {
    demoLogger.testCode.log(
      `[EmailOtp Setup] Email channel already configured for realm "${realmId}"; nothing to provision`
    )
    return
  }

  demoLogger.testCode.log(
    `[EmailOtp Setup] Provisioning temporary Resend config for realm "${realmId}" ` +
      `(write-path guard requires a configured channel to enable OTP)`
  )
  const response = await api.post(`${BASE_URL}/api/configs/batch`, {
    data: {
      configs: [
        { configType: 'email', configKey: 'provider', configValue: 'resend', isSecret: false, enabled: true },
        {
          configType: 'email',
          configKey: 'from_address',
          configValue: 'noreply@example.com',
          isSecret: false,
          enabled: true,
        },
        {
          configType: 'email',
          configKey: 'resend_api_key',
          configValue: 're_demo_setup_key',
          isSecret: true,
          enabled: true,
        },
      ],
    },
  })
  if (!response.ok()) {
    const body = await response.text().catch(() => '')
    throw new Error(
      `[EmailOtp Setup] Failed to provision email config for realm "${realmId}": ` +
        `${response.status()} ${body}`
    )
  }

  await pollEmailConfigured(api, true)
}

async function putEmailOtpConfig(
  api: APIRequestContext,
  realmId: string,
  enabled: boolean,
  autoRegister: boolean
): Promise<void> {
  const response = await api.put(`${BASE_URL}/api/realms/${realmId}/config/email-otp`, {
    data: { enabled, autoRegister },
  })
  if (!response.ok()) {
    const body = await response.text().catch(() => '')
    throw new Error(
      `[EmailOtp Setup] Failed to ${enabled ? 'enable' : 'disable'} Email-OTP for realm "${realmId}": ` +
        `${response.status()} ${body}`
    )
  }
  const data = await response.json()
  expect(data.enabled).toBe(enabled)
  expect(data.autoRegister).toBe(autoRegister)
}

export async function enableEmailOtpForRealm(
  page: Page,
  demoLogger: UnifiedLogger,
  realmId: string,
  options: { autoRegister?: boolean } = {}
): Promise<void> {
  const { autoRegister = false } = options

  demoLogger.testCode.log(
    `[EmailOtp Setup] Enabling Email-OTP for realm "${realmId}" (autoRegister=${autoRegister})`
  )

  const api = await createAdminApiContext(page, demoLogger, realmId)
  try {
    // Order matters: PUT rejects enabling without a configured channel, so provision -> enable -> restore the
    // unconfigured channel the demo depends on (silent-skip delivery + Redis-only codes).
    // configured email channel, so provision one first, enable, then restore
    // the unconfigured channel the demo's send step depends on (silent-skip
    // delivery + Redis-only codes).
    await ensureEmailChannelConfigured(api, demoLogger, realmId)
    await putEmailOtpConfig(api, realmId, true, autoRegister)
  } finally {
    // Restore must run even when the PUT fails: a leftover fake Resend config breaks the silent-skip premise.
    // config breaks the "unconfigured ⇒ send silently skips" premise every
    // later OTP step (and the email-config demo's clean-state assertions)
    // relies on.
    await ensureEmailChannelNotConfigured(api, demoLogger, realmId)
    await api.dispose()
  }

  // Clear the admin session or the next goto /realm/auth/login is redirected to /manage by the root loader.
  // `goto /realm/auth/login`, which the root loader redirects to /manage while
  // the admin session is still alive (login card never renders).
  await clearSessionData(page)

  demoLogger.testCode.log(`[EmailOtp Setup] Email-OTP enabled for realm "${realmId}"`)
}

export async function disableEmailOtpForRealm(
  page: Page,
  demoLogger: UnifiedLogger,
  realmId: string
): Promise<void> {
  try {
    demoLogger.testCode.log(`[EmailOtp Setup] Disabling Email-OTP for realm "${realmId}"`)

    const api = await createAdminApiContext(page, demoLogger, realmId)
    try {
      await putEmailOtpConfig(api, realmId, false, false)
    } finally {
      await api.dispose()
    }

    // Mirror enableEmailOtpForRealm: clear the admin session so teardown leaves a clean state.
    // a clean state for the next test.
    await clearSessionData(page)

    demoLogger.testCode.log(`[EmailOtp Setup] Email-OTP disabled for realm "${realmId}"`)
  } catch (error) {
    // Teardown / degradation setup must never hard-fail the test run.
    console.warn(`[EmailOtp Setup] Failed to disable Email-OTP for realm "${realmId}":`, error)
  }
}
