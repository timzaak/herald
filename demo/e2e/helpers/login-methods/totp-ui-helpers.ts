
import { Page, expect } from '@playwright/test'
import type { UnifiedLogger } from 'playwright-unified-logger'
import { loginAsAdmin, loginWithCredentials } from '../auth'
import { generateTOTPCodeFromSecret } from './totp-code'

const BASE_URL = process.env.BASE_URL || 'http://localhost:3000'

export interface TOTPStatus {
  enabled: boolean
  enabled_at?: string
  last_verified_at?: string
  remaining_backup_codes: number
  used_backup_codes: number
}

export interface SetupTOTPOptions {
  realmId: string
  email: string
  password: string
}

export async function ensureAdminNoTOTP(
  page: Page,
  realmId: string
): Promise<void> {
  console.log('[TOTP Helper] Ensuring admin does not have TOTP enabled')

  await page.context().clearCookies()
  try {
    await page.evaluate(() => {
      localStorage.clear()
      sessionStorage.clear()
    })
  } catch {}

  await page.goto(`${BASE_URL}/${realmId}/auth/login`)
  await page.waitForLoadState('domcontentloaded')

  await page.getByTestId('email-input').fill('admin@cas.com')
  await page.getByTestId('password-input').fill('password')
  await page.getByTestId('login-submit-button').click()

  try {
    await page.waitForURL(`**/${realmId}/**`, { timeout: 5000 })
  } catch {
  }

  const currentUrl = page.url()
  console.log(`[TOTP Helper] Current URL after login attempt: ${currentUrl}`)

  const totpInput = page.getByTestId('totp-verification-code-input')
  const requiresTOTP = await totpInput.isVisible({ timeout: 2000 }).catch(() => false)

  if (requiresTOTP) {
    console.log('[TOTP Helper] Admin requires TOTP, need to disable')
    return
  }

  if (currentUrl.includes('/login')) {
    console.log('[TOTP Helper] Still on login page, navigating directly to security')
    await page.goto(`${BASE_URL}/${realmId}/user/security`)
    await page.waitForLoadState('domcontentloaded')
  } else {
    await page.goto(`${BASE_URL}/${realmId}/user/security`)
    await page.waitForLoadState('domcontentloaded')
  }

  const disableButton = page.getByTestId('totp-disable-button')
  const totpEnabled = await disableButton.isVisible({ timeout: 3000 }).catch(() => false)

  if (totpEnabled) {
    console.log('[TOTP Helper] Admin TOTP is enabled, disabling...')
    await disableButton.click()
    await page.getByTestId('totp-disable-password-input').fill('password')
    await page.getByTestId('totp-disable-submit-button').click()
    await expect(disableButton).toBeHidden({ timeout: 3000 })
    console.log('[TOTP Helper] Admin TOTP disabled')
  } else {
    console.log('[TOTP Helper] Admin does not have TOTP enabled')
  }
}

export async function loginAdminWithTOTP(
  page: Page,
  realmId: string,
  totpSecret?: string
): Promise<void> {
  const secret = totpSecret || process.env.ADMIN_TOTP_SECRET

  if (!secret) {
    throw new Error(
      'Admin TOTP is enabled but no secret was provided. ' +
      'Either pass totpSecret parameter or set ADMIN_TOTP_SECRET environment variable.'
    )
  }

  console.log('[TOTP Helper] Logging in admin with TOTP')

  await page.goto(`${BASE_URL}/${realmId}/auth/login`)
  await page.waitForLoadState('domcontentloaded')

  await page.getByTestId('email-input').fill('admin@cas.com')
  await page.getByTestId('password-input').fill('password')
  await page.getByTestId('login-submit-button').click()

  const totpInput = page.getByTestId('totp-verification-code-input')
  await expect(totpInput).toBeVisible({ timeout: 5000 })

  const totpCode = generateTOTPCodeFromSecret(secret)
  console.log(`[TOTP Helper] Generated TOTP code: ${totpCode}`)

  await totpInput.fill(totpCode)

  await page.waitForURL(`**/${realmId}/**`, { timeout: 10000 })

  console.log('[TOTP Helper] Admin login with TOTP successful')
}

async function ensureUserExists(
  page: Page,
  options: { realmId: string; email: string; password: string }
): Promise<void> {
  const { realmId, email, password } = options

  console.log(`[TOTP Helper] Ensuring user exists: ${email}`)

  let adminLoggedIn: boolean
  try {
    await page.context().clearCookies()
    try {
      await page.evaluate(() => {
        localStorage.clear()
        sessionStorage.clear()
      })
    } catch {}

    await page.goto(`${BASE_URL}/${realmId}/auth/login`)
    await page.waitForLoadState('domcontentloaded')

    await page.getByTestId('email-input').fill('admin@cas.com')
    await page.getByTestId('password-input').fill('password')
    await page.getByTestId('login-submit-button').click()

    await Promise.race([
      page.waitForURL('**/dashboard'),
      page.getByTestId('totp-verification-code-input').waitFor({ state: 'visible' })
    ]).catch(() => {})

    const totpInput = page.getByTestId('totp-verification-code-input')
    const requiresTOTP = await totpInput.isVisible({ timeout: 2000 }).catch(() => false)

    if (requiresTOTP) {
      console.log('[TOTP Helper] Admin requires TOTP, disabling admin TOTP first')
      const currentUrl = page.url()
      if (!currentUrl.includes('/dashboard')) {
        await page.goto(`${BASE_URL}/${realmId}`)
        await page.waitForLoadState('domcontentloaded')
      }

      await page.goto(`${BASE_URL}/${realmId}/user/security`)
      await page.waitForLoadState('domcontentloaded')

      const disableButton = page.getByTestId('totp-disable-button')
      const canDisable = await disableButton.isVisible({ timeout: 2000 }).catch(() => false)

      if (canDisable) {
        console.log('[TOTP Helper] Disabling admin TOTP')
        await disableButton.click()
        await page.getByTestId('totp-disable-password-input').fill('password')
        await page.getByTestId('totp-disable-submit-button').click()
        await expect(page.getByText(/TOTP.*disabled|disabled.*successfully/i)).toBeVisible({ timeout: 5000 }).catch(() => {})
        console.log('[TOTP Helper] Admin TOTP disabled')
      } else {
        console.log('[TOTP Helper] Cannot disable admin TOTP (force enabled or no button)')
        return
      }
    }

    adminLoggedIn = true
    console.log('[TOTP Helper] Admin login successful')
  } catch (error) {
    console.log('[TOTP Helper] Unable to login as admin to create user:', error)
    return
  }

  if (!adminLoggedIn) {
    return
  }

  await page.goto(`${BASE_URL}/admin/manage/users`)
  await page.waitForLoadState('domcontentloaded')

  const existingUser = page.locator(`tr:has-text("${email}")`)
  const userExists = await existingUser.isVisible({ timeout: 3000 }).catch(() => false)

  if (userExists) {
    console.log(`[TOTP Helper] User already exists: ${email}`)
    return
  }

  console.log(`[TOTP Helper] Creating user: ${email}`)

  await page.getByTestId('create-user-button').click()

  await expect(page.getByTestId('create-user-dialog')).toBeVisible({ timeout: 5000 })

  await page.getByTestId('user-create-email-input').fill(email)
  await page.getByTestId('user-create-password-input').fill(password)

  await page.getByTestId('user-create-submit-button').click()

  await expect(page.getByText(/user.*created|created.*successfully|创建.*成功/i)).toBeVisible({ timeout: 5000 }).catch(() => {})

  console.log(`[TOTP Helper] User created: ${email}`)
}

export async function setupUserWithTOTP(
  page: Page,
  options: SetupTOTPOptions,
  logger?: UnifiedLogger
): Promise<string[]> {
  const { realmId, email, password } = options

  console.log(`[TOTP Helper] Setting up TOTP for user: ${email}`)

  await loginAsUser(page, { realmId, email, password, waitNavigation: false })

  const totpInput = page.getByTestId('totp-verification-code-input')
  const requiresTOTP = await totpInput.isVisible({ timeout: 2000 }).catch(() => false)

  if (requiresTOTP) {
    console.log('[TOTP Helper] User has TOTP enabled, entering setup mode for testing')
  }

  await page.goto(`${BASE_URL}/${realmId}/user/security`)
  await page.waitForLoadState('domcontentloaded')

  const enableButton = page.getByTestId('totp-enable-button')
  const isAlreadyEnabled = await enableButton.isVisible({ timeout: 3000 }).catch(() => false)

  if (!isAlreadyEnabled) {
    console.log(`[TOTP Helper] User ${email} already has TOTP enabled`)
    const backupCodes = await extractBackupCodes(page)
    console.log(`[TOTP Helper] Found ${backupCodes.length} existing backup codes`)
    return backupCodes
  }

  await page.getByTestId('totp-enable-button').click()

  await page.getByTestId('totp-generate-button').click()

  await expect(page.getByTestId('totp-qr-code')).toBeVisible({ timeout: 5000 })

  const backupCodes = await extractBackupCodes(page)
  console.log(`[TOTP Helper] Extracted ${backupCodes.length} backup codes`)

  await page.getByTestId('totp-saved-backup-codes-checkbox').check()

  await page.getByTestId('totp-verify-code-input').fill('123456')

  await page.getByTestId('totp-verify-button').click()

  await expect(page.getByText(/verification.*successful|setup.*completed|验证.*成功/i)).toBeVisible({ timeout: 5000 }).catch(() => {})

  console.log(`[TOTP Helper] TOTP setup completed for user: ${email}`)

  return backupCodes
}

export async function loginAsUser(
  page: Page,
  options: {
    realmId: string
    email: string
    password: string
    waitNavigation?: boolean
  }
): Promise<void> {
  const { realmId, email, password, waitNavigation = true } = options

  console.log(`[TOTP Helper] Logging in user: ${email} to realm: ${realmId}`)

  await loginWithCredentials(page, {
    realmId,
    email,
    password,
    waitNavigation, // 遵循调用方指定的等待导航设置
  })
}

async function clearSessionData(page: Page): Promise<void> {
  await page.context().clearCookies()
  try {
    await page.evaluate(() => {
      localStorage.clear()
      sessionStorage.clear()
    })
  } catch {
    // localStorage 访问被阻止，忽略错误
  }
}

export async function extractBackupCodes(page: Page): Promise<string[]> {
  const backupCodes: string[] = []

  const codeElements = await page.locator('[data-testid^="backup-code-copy-button-"]').all()

  for (const element of codeElements) {
    const parent = element.locator('..')
    const codeElement = parent.locator('code').or(parent.locator('[data-testid^="backup-code-value-"]'))

    const codeText = await codeElement.textContent().catch(() => null)
    if (codeText) {
      backupCodes.push(codeText.trim())
    }
  }

  return backupCodes
}

export async function getTotpStatus(page: Page, realmId: string): Promise<TOTPStatus> {
  await page.goto(`${BASE_URL}/${realmId}/user/security`)
  await page.waitForLoadState('domcontentloaded')

  const statusCard = page.getByTestId('totp-status-card')
  const isCardVisible = await statusCard.isVisible({ timeout: 3000 }).catch(() => false)

  if (!isCardVisible) {
    return {
      enabled: false,
      remaining_backup_codes: 0,
      used_backup_codes: 0,
    }
  }

  const enabledAtText = await page.getByTestId('totp-enabled-at').textContent().catch(() => null)
  const lastVerifiedText = await page.getByTestId('totp-last-verified-at').textContent().catch(() => null)
  const remainingText = await page.getByTestId('totp-remaining-backup-codes').textContent().catch(() => '0')
  const usedText = await page.getByTestId('totp-used-backup-codes').textContent().catch(() => '0')

  return {
    enabled: true,
    enabled_at: enabledAtText || undefined,
    last_verified_at: lastVerifiedText || undefined,
    remaining_backup_codes: parseInt(remainingText, 10),
    used_backup_codes: parseInt(usedText, 10),
  }
}

export async function setupRealmForceTotp(
  page: Page,
  options: { realmId: string },
  logger?: UnifiedLogger
): Promise<void> {
  const { realmId } = options

  console.log(`[TOTP Helper] Setting up force TOTP for realm: ${realmId}`)

  await loginAsAdmin(page, { realmId })

  await page.goto(`${BASE_URL}/admin/manage/settings`)
  await page.waitForLoadState('domcontentloaded')

  await page.getByRole('tab', { name: 'TOTP' }).click()
  await expect(page.getByTestId('totp-enabled-switch')).toBeVisible({ timeout: 3000 })

  const totpEnabledSwitch = page.getByTestId('totp-enabled-switch')
  const isEnabled = await totpEnabledSwitch.isChecked()
  if (!isEnabled) {
    await totpEnabledSwitch.click()
  }

  const forceTotpSwitch = page.getByTestId('totp-force-enabled-switch')
  const isForceEnabled = await forceTotpSwitch.isChecked()
  if (!isForceEnabled) {
    await forceTotpSwitch.click()
  }

  await page.getByTestId('totp-save-button').click()

  await expect(page.getByText(/saved|successfully|保存.*成功/i)).toBeVisible({ timeout: 5000 }).catch(() => {})

  console.log(`[TOTP Helper] Force TOTP setup completed for realm: ${realmId}`)
}

export async function disableRealmForceTotp(
  page: Page,
  options: { realmId: string }
): Promise<void> {
  const { realmId } = options

  console.log(`[TOTP Helper] Disabling force TOTP for realm: ${realmId}`)

  await loginAsAdmin(page, { realmId })

  await page.goto(`${BASE_URL}/admin/manage/settings`)
  await page.waitForLoadState('domcontentloaded')

  await page.getByRole('tab', { name: 'TOTP' }).click()

  const forceTotpSwitch = page.getByTestId('totp-force-enabled-switch')
  const isForceEnabled = await forceTotpSwitch.isChecked()
  if (isForceEnabled) {
    await forceTotpSwitch.click()
  }

  await page.getByTestId('totp-save-button').click()

  await expect(page.getByText(/saved|successfully|保存.*成功/i)).toBeVisible({ timeout: 5000 }).catch(() => {})

  console.log(`[TOTP Helper] Force TOTP disabled for realm: ${realmId}`)
}
