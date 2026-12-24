// US-RA-013 场景2 + US-RA-014 场景1 live smoke (API-driven, no UI form typing; sibling live
// demos also seed via API). Live dependency: real QQ SMTP server + 16-char authorization code
// (NOT the login password). Skips when credentials absent; fails loud on any backend error.
import { test, expect } from '../../fixtures/demo-auth.fixtures'
import { secrets, hasQqSmtp } from '../../secrets/env'
import { seedEmailSmtpConfig } from '../../secrets/realm-seed'
import { loginAsAdmin } from '../../helpers/auth'

const BASE_URL = process.env.BASE_URL || 'http://localhost:3000'
const REALM_ID = 'admin'

const DEFAULT_QQ_HOST = 'smtp.qq.com'
const DEFAULT_QQ_PORT = '465'
const DEFAULT_QQ_ENCRYPTION = 'ssl'

// Mirrors herald_core::third::email::read_email_config key expectations (cleanup DELETE targets)
const EMAIL_CONFIG_KEYS = [
  'provider',
  'from_address',
  'smtp_host',
  'smtp_port',
  'smtp_username',
  'smtp_password',
  'smtp_encryption',
] as const

function resolveQqSmtpInput() {
  const smtpUsername = secrets.qq.smtpUsername!
  return {
    smtpHost: secrets.qq.smtpHost || DEFAULT_QQ_HOST,
    smtpPort: secrets.qq.smtpPort || DEFAULT_QQ_PORT,
    smtpUsername,
    smtpPassword: secrets.qq.smtpPassword!,
    smtpEncryption: secrets.qq.smtpEncryption || DEFAULT_QQ_ENCRYPTION,
    fromAddress: secrets.qq.fromAddress || smtpUsername,
  }
}

async function cleanupEmailConfig(request: import('@playwright/test').APIRequestContext): Promise<void> {
  for (const key of EMAIL_CONFIG_KEYS) {
    try {
      const response = await request.delete(
        `${BASE_URL}/api/configs/${REALM_ID}/email/${key}`,
      )
      if (!response.ok() && response.status() !== 404) {
        console.log(`[cleanup] email/${key} delete returned ${response.status()}`)
      }
    } catch (error) {
      console.error(`[cleanup] Failed to delete email/${key}:`, error)
    }
  }
  console.log('[cleanup] email config cleanup complete')
}

test.describe('[Live][Core Email] US-RA-013/014: QQ SMTP config and test email', () => {
  test.beforeEach(async ({ page, demoLogger }) => {
    test.skip(!hasQqSmtp(), 'QQ SMTP credentials not configured in demo/.env.demo')

    await test.step('Setup: seed QQ SMTP email config', async () => {
      await loginAsAdmin(page, { realmId: REALM_ID })
      await seedEmailSmtpConfig(page.request, REALM_ID, resolveQqSmtpInput())
      demoLogger.testCode.log('[Test] ✓ QQ SMTP email config seeded')
    })
  })

  test.afterEach(async ({ page, demoLogger }) => {
    try {
      const cookies = await page.context().cookies()
      const hasAuth = cookies.some((c) => c.name === 'X-Auth' || c.name === 'auth_token')
      if (!hasAuth) {
        await loginAsAdmin(page, { realmId: REALM_ID })
      }
      await cleanupEmailConfig(page.request)
      demoLogger.testCode.log('[Test] ✓ email config cleanup complete')
    } catch (error) {
      demoLogger.testCode.log(`[Test] ✗ cleanup failed during email config cleanup: ${error}`)
      console.error('[cleanup] Failed during email config cleanup:', error)
    }
  })

  test('US-RA-013 Scenario 2: QQ SMTP config saved and status shows configured', async ({
    page,
    demoLogger,
  }) => {
    await test.step('When querying email status', async () => {
      const response = await page.request.get(
        `${BASE_URL}/api/configs/${REALM_ID}/email/status`,
      )
      expect(
        response.ok(),
        `email/status returned ${response.status()}: ${await response.text()}`,
      ).toBeTruthy()

      const status = await response.json()
      demoLogger.testCode.log(`[Test] ✓ email status: ${JSON.stringify(status)}`)

      expect(status.configured).toBe(true)
      expect(status.provider).toBe('smtp')
      expect(typeof status.from_address).toBe('string')
      expect(status.from_address.length).toBeGreaterThan(0)
      expect(Array.isArray(status.missing_fields)).toBe(true)
      expect(status.missing_fields).toEqual([])
      demoLogger.testCode.log('[Test] ✓ status reports configured / smtp / from_address present')
    })
  })

  test('US-RA-014 Scenario 1: QQ SMTP test email sends successfully', async ({
    page,
    demoLogger,
  }) => {
    const recipient =
      secrets.qq.testRecipient || secrets.qq.smtpUsername!

    await test.step('When sending a test email through the QQ SMTP server', async () => {
      const response = await page.request.post(
        `${BASE_URL}/api/configs/${REALM_ID}/email/test`,
        {
          data: { recipient },
          // Real SMTP send (TLS handshake + delivery) can take time on a cold connection
          timeout: 60_000,
        },
      )

      // Fail loud on non-2xx (429 rate-limit, 535 auth, ...) with the backend message
      if (!response.ok()) {
        const body = await response.text()
        demoLogger.testCode.log(`[Test] ✗ email/test returned ${response.status()} for recipient ${recipient}: ${body}`)
        throw new Error(
          `email/test returned ${response.status()} for recipient ${recipient}: ${body}`,
        )
      }

      const result = await response.json()
      demoLogger.testCode.log(`[Test] ✓ email/test result: ${JSON.stringify(result)}`)

      if (result.success !== true) {
        demoLogger.testCode.log(`[Test] ✗ test email failed to send via QQ SMTP. Backend message: ${result.message ?? '(none)'}`)
        throw new Error(
          `Test email failed to send via QQ SMTP. Backend message: ${result.message ?? '(none)'}`,
        )
      }
      expect(result.success).toBe(true)
      expect(typeof result.message).toBe('string')
      demoLogger.testCode.log('[Test] ✓ test email sent successfully via QQ SMTP')
    })
  })
})
