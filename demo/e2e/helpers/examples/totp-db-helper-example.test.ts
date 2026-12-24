// Example: using the TOTP database helper (reset / verify / list / disable) in Playwright tests.

import { test, expect } from '@playwright/test'
import {
  disableUserTOTP,
  disableRealmTOTP,
  resetRealmTOTP,
  getUserTOTPConfig,
  getRealmTOTPSettings,
  listUsersWithTOTPEnabled,
  ensureAdminNoTOTP,
  closePool,
} from '../login-methods/totp-db-helper'

test.describe('TOTP Database Helper Examples', () => {
  test.afterAll(async () => {
    await closePool()
  })

  test('Example 1: Ensure admin does not have TOTP', async () => {
    const wasDisabled = await ensureAdminNoTOTP('admin@cas.com', 'admin')
    console.log(`Admin TOTP was disabled: ${wasDisabled}`)

    const config = await getUserTOTPConfig('admin-id-placeholder', 'admin')
    if (config) {
      expect(config.enabled).toBe(false)
    }
  })

  test('Example 2: Reset realm TOTP for clean test state', async () => {
    await resetRealmTOTP('admin')

    const settings = await getRealmTOTPSettings('admin')
    expect(settings?.enabled).toBe(false)
    expect(settings?.force_enabled).toBe(false)

    const userIds = await listUsersWithTOTPEnabled('admin')
    expect(userIds.length).toBe(0)
  })

  test('Example 3: Disable specific user TOTP after test', async () => {
    const testUserId = 'test-user-id-placeholder'

    await disableUserTOTP(testUserId, 'admin')

    const config = await getUserTOTPConfig(testUserId, 'admin')
    if (config) {
      expect(config.enabled).toBe(false)
    }
  })

  test('Example 4: Debug TOTP state', async ({ page }) => {
    const realmId = 'admin'

    const settings = await getRealmTOTPSettings(realmId)
    console.log(`Realm TOTP Settings:`, settings)

    const userIds = await listUsersWithTOTPEnabled(realmId)
    console.log(`Users with TOTP enabled (${userIds.length}):`, userIds)

    for (const userId of userIds) {
      const config = await getUserTOTPConfig(userId, realmId)
      console.log(`User ${userId}:`, {
        enabled: config?.enabled,
        verified_at: config?.verified_at,
        last_used_at: config?.last_used_at,
      })
    }
  })

  test('Example 5: Comprehensive test with TOTP setup and cleanup', async ({
    page,
  }) => {
    const realmId = 'admin'

    await resetRealmTOTP(realmId)


    await resetRealmTOTP(realmId)
  })

  test('Example 6: Conditional TOTP disabling', async () => {
    const userId = 'test-user-id-placeholder'

    const config = await getUserTOTPConfig(userId, 'admin')
    if (config && config.enabled) {
      console.log(`Disabling TOTP for user ${userId}`)
      await disableUserTOTP(userId, 'admin')
    } else {
      console.log(`User ${userId} does not have TOTP enabled`)
    }
  })

  test('Example 7: Batch disable TOTP for multiple users', async () => {
    const realmId = 'admin'

    const userIds = await listUsersWithTOTPEnabled(realmId)
    console.log(`Found ${userIds.length} users with TOTP enabled`)

    for (const userId of userIds) {
      await disableUserTOTP(userId, realmId)
      console.log(`Disabled TOTP for user ${userId}`)
    }

    const remaining = await listUsersWithTOTPEnabled(realmId)
    expect(remaining.length).toBe(0)
  })

  test('Example 8: Realm-level TOTP management', async () => {
    const realmId = 'admin'

    await disableRealmTOTP(realmId)

    const settings = await getRealmTOTPSettings(realmId)
    expect(settings?.enabled).toBe(false)
    expect(settings?.force_enabled).toBe(false)
  })
})

test.describe('TOTP Tests with Automatic Cleanup', () => {
  const realmId = 'admin'

  test.beforeEach(async () => {
    await resetRealmTOTP(realmId)
  })

  test.afterAll(async () => {
    await closePool()
  })

  test('Test 1: TOTP functionality', async ({ page }) => {
  })

  test('Test 2: Another TOTP test', async ({ page }) => {
  })
})

