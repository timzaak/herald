// Spins up the docker OpenLDAP fixture and wires the realm's LDAP login config for demo tests.

import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

import { Page, expect, type APIRequestContext } from '@playwright/test'
import type { UnifiedLogger } from 'playwright-unified-logger'
import { clearSessionData, createBearerApiContext, REALM_ADMINS } from '../auth'
import { LoginPage } from '../../pages/login-page'

const BASE_URL = process.env.BASE_URL || 'http://localhost:3000'

export const DEMO_LDAP = {
  ldapsUrl: 'ldaps://127.0.0.1:6360',
  baseDn: 'dc=herald,dc=test',
  bindDn: 'cn=admin,dc=herald,dc=test',
  bindPassword: 'svc-password',
  userFilter: '(uid={login})',
  mailAttribute: 'mail',
  users: {
    alice: { username: 'alice', password: 'alicepass', email: 'alice@example.com' },
  },
} as const

const CA_CERT_PATH = path.join(
  path.dirname(fileURLToPath(import.meta.url)),
  '..',
  '..',
  '..',
  '..',
  'backend',
  'infra',
  'tests',
  'ldap-directory-assets',
  'certs',
  'ca.crt'
)

function readCaCertPem(): string {
  const pem = fs.readFileSync(CA_CERT_PATH, 'utf8')
  if (!pem.includes('BEGIN CERTIFICATE')) {
    throw new Error(`[Ldap Setup] Fixture CA at ${CA_CERT_PATH} does not look like PEM`)
  }
  return pem
}

interface LdapSettingsJson {
  enabled: boolean
  url: string
  starttls: boolean
  baseDn: string
  bindDn: string | null
  userFilter: string
  mailAttribute: string
  caCertPem: string
}

function buildSettings(enabled: boolean, url: string): LdapSettingsJson {
  return {
    enabled,
    url,
    // ldaps:// carries TLS in the scheme; StartTLS (plaintext-ldap:// upgrade) must stay off here.
    starttls: false,
    baseDn: DEMO_LDAP.baseDn,
    bindDn: DEMO_LDAP.bindDn,
    userFilter: DEMO_LDAP.userFilter,
    mailAttribute: DEMO_LDAP.mailAttribute,
    caCertPem: readCaCertPem(),
  }
}

async function createAdminApiContext(
  page: Page,
  demoLogger: UnifiedLogger,
  realmId: string
): Promise<APIRequestContext> {
  const credentials = REALM_ADMINS[realmId]
  if (!credentials) {
    throw new Error(`[Ldap Setup] No admin credentials registered for realm "${realmId}"`)
  }

  demoLogger.testCode.log(`[Ldap Setup] Logging in as admin of realm "${realmId}"...`)
  const loginPage = new LoginPage(page, demoLogger)
  await loginPage.loginAsAdmin(credentials.email, credentials.password, realmId)

  return createBearerApiContext(loginPage.getAccessToken())
}

async function putLdapConfig(
  api: APIRequestContext,
  realmId: string,
  settings: LdapSettingsJson,
  options: { bindPassword?: string } = {}
): Promise<void> {
  const configs: Array<Record<string, unknown>> = [
    {
      configType: 'ldap',
      configKey: 'settings',
      configValue: JSON.stringify(settings),
      isSecret: false,
      enabled: settings.enabled,
    },
  ]
  // Empty secret on disable preserves the stored password; enable always sends one (bindDn requires it).
  if (settings.enabled || options.bindPassword) {
    configs.push({
      configType: 'ldap',
      configKey: 'bind_password',
      configValue: options.bindPassword ?? DEMO_LDAP.bindPassword,
      isSecret: true,
      enabled: settings.enabled,
    })
  }

  const response = await api.post(`${BASE_URL}/api/configs/batch`, {
    data: { configs },
  })
  if (!response.ok()) {
    const body = await response.text().catch(() => '')
    throw new Error(
      `[Ldap Setup] Failed to save LDAP config for realm "${realmId}": ` +
        `${response.status()} ${body}`
    )
  }
}

export async function enableLdapForRealm(
  page: Page,
  demoLogger: UnifiedLogger,
  realmId: string,
  options: { url?: string } = {}
): Promise<void> {
  const url = options.url ?? DEMO_LDAP.ldapsUrl

  demoLogger.testCode.log(
    `[Ldap Setup] Enabling LDAP for realm "${realmId}" (url=${url})`
  )

  const api = await createAdminApiContext(page, demoLogger, realmId)
  try {
    await putLdapConfig(api, realmId, buildSettings(true, url))
    await expect
      .poll(
        async () => {
          const response = await api.get(`${BASE_URL}/api/auth/${realmId}/ldap/status`)
          return response.ok() ? (await response.json()).enabled : false
        },
        { timeout: 15000 }
      )
      .toBe(true)
  } finally {
    await api.dispose()
  }

  // Clear the admin session or the next goto /realm/auth/login is redirected to /manage by the root loader.
  await clearSessionData(page)

  demoLogger.testCode.log(`[Ldap Setup] LDAP enabled for realm "${realmId}"`)
}

export async function disableLdapForRealm(
  page: Page,
  demoLogger: UnifiedLogger,
  realmId: string
): Promise<void> {
  try {
    demoLogger.testCode.log(`[Ldap Setup] Disabling LDAP for realm "${realmId}"`)

    const api = await createAdminApiContext(page, demoLogger, realmId)
    try {
      await putLdapConfig(api, realmId, buildSettings(false, DEMO_LDAP.ldapsUrl))
      await expect
        .poll(
          async () => {
            const response = await api.get(`${BASE_URL}/api/auth/${realmId}/ldap/status`)
            return response.ok() ? (await response.json()).enabled : true
          },
          { timeout: 15000 }
        )
        .toBe(false)
    } finally {
      await api.dispose()
    }

    await clearSessionData(page)

    demoLogger.testCode.log(`[Ldap Setup] LDAP disabled for realm "${realmId}"`)
  } catch (error) {
    // Teardown / degradation setup must never hard-fail the test run.
    console.warn(`[Ldap Setup] Failed to disable LDAP for realm "${realmId}":`, error)
  }
}

export async function resetLdapRowsForRealm(
  page: Page,
  demoLogger: UnifiedLogger,
  realmId: string
): Promise<void> {
  try {
    demoLogger.testCode.log(`[Ldap Setup] Resetting LDAP config rows for realm "${realmId}"`)

    const api = await createAdminApiContext(page, demoLogger, realmId)
    try {
      for (const key of ['settings', 'bind_password']) {
        const response = await api.delete(`${BASE_URL}/api/configs/ldap/${key}`)
        if (!response.ok() && response.status() !== 404) {
          const body = await response.text().catch(() => '')
          throw new Error(
            `[Ldap Setup] Failed to delete ldap config "${key}" for realm "${realmId}": ` +
              `${response.status()} ${body}`
          )
        }
      }
    } finally {
      await api.dispose()
    }

    await clearSessionData(page)

    demoLogger.testCode.log(`[Ldap Setup] LDAP config rows reset for realm "${realmId}"`)
  } catch (error) {
    // Teardown must never hard-fail; the admin login inside may legitimately fail mid-teardown — log and continue.
    console.warn(`[Ldap Setup] Failed to reset LDAP rows for realm "${realmId}":`, error)
  }
}
