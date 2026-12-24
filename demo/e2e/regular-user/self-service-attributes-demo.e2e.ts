// US-UA-005 - self-editable attributes on the profile; the length cap is mirrored client-side (no request fires);
// non-self-editable attributes are server-filtered and never render.

import { test, expect } from '../fixtures/demo-page.fixtures'
import { verifyTestEnvironment } from '../helpers/environment-setup'
import { createAdminApiContext, DEMO_USERS, loginWithCredentials } from '../helpers/auth'
import { ProfilePage } from '../pages/profile-page'
import type { APIRequestContext } from '@playwright/test'
import {
  clearUserAttributes,
  declareUserAttribute,
  deleteUserAttributeDefinition,
  getUserAttributes,
  lookupUserIdByEmail,
} from '../helpers/user-attributes-helper'

const REALM_ID = 'admin'
const BIRTHDAY = 'ua-demo-birthday'
const INTERNAL = 'ua-demo-internal'
const TARGET_USER = DEMO_USERS.user1
const VALID_BIRTHDAY = '1990-01-01'
const OVER_LIMIT_VALUE = '1990-01-01-and-then-some'
const INTERNAL_DISPLAY_NAME = 'Internal Notes'

test.describe('[Regular User] Self-service attributes (US-UA-005)', () => {
  let adminApi: APIRequestContext | null = null
  let targetUserId = ''

  test.beforeEach(async ({ page }) => {
    await verifyTestEnvironment(page, {
      requiredRealms: [REALM_ID],
      requiredUsers: ['admin@cas.com'],
    })
  })

  test.afterEach(async () => {
    if (!adminApi) return
    // Values first (null writes need the definitions declared), definitions
    // second (404 tolerant).
    await clearUserAttributes(adminApi, targetUserId, [BIRTHDAY])
    await deleteUserAttributeDefinition(adminApi, BIRTHDAY)
    await deleteUserAttributeDefinition(adminApi, INTERNAL)
    await adminApi.dispose()
    adminApi = null
  })

  test('US-UA-005: self-editable attribute persists, over-limit value rejected at field, non-self attribute invisible', async ({
    page,
    demoLogger,
  }) => {
    const profile = new ProfilePage(page)

    await test.step('Given: seeded self-editable + non-self-editable declarations, logged-in demo user on the profile page', async () => {
      // The admin API context is independent of the page session: the page
      // logs into the admin realm first, then the same page switches to the
      // demo user via loginWithCredentials.
      adminApi = await createAdminApiContext(page, demoLogger, REALM_ID)
      targetUserId = await lookupUserIdByEmail(adminApi, TARGET_USER.email)

      await declareUserAttribute(adminApi, {
        name: BIRTHDAY,
        displayName: 'Birthday',
        selfEditable: true,
        maxLength: 10,
      })
      await declareUserAttribute(adminApi, {
        name: INTERNAL,
        displayName: INTERNAL_DISPLAY_NAME,
        selfEditable: false,
      })

      await loginWithCredentials(page, {
        realmId: REALM_ID,
        email: TARGET_USER.email,
        password: TARGET_USER.password,
      })
      await profile.open(REALM_ID)
    })

    await test.step('Scenario 1+3: the self-editable field renders, the non-self field never appears', async () => {
      await expect(profile.selfServiceSection).toBeVisible()
      await expect(profile.attributeInput(BIRTHDAY)).toBeVisible()

      // Scenario 3 has two layers: the server never returns the attribute,
      // so neither its field nor its display name exists anywhere on the page.
      await expect(profile.attributeFieldAny(INTERNAL)).toHaveCount(0)
      await expect(page.getByText(INTERNAL_DISPLAY_NAME)).toHaveCount(0)
    })

    await test.step('Scenario 1: a legal value persists (reload + admin-API double assert)', async () => {
      await profile.attributeInput(BIRTHDAY).selectText()
      await profile.attributeInput(BIRTHDAY).fill(VALID_BIRTHDAY)
      await profile.saveAttributes()

      // The form re-renders persisted values from the PUT response; a reload
      // proves it came from the server, not from local state.
      await page.reload()
      await expect(profile.emailDisplay).toBeVisible({ timeout: 10000 })
      await expect(profile.selfServiceSection).toBeVisible()
      await expect(profile.attributeInput(BIRTHDAY)).toHaveValue(VALID_BIRTHDAY)

      const entries = await getUserAttributes(adminApi!, targetUserId)
      const birthday = entries.find(entry => entry.name === BIRTHDAY)
      expect(birthday?.values, 'admin API must see the persisted value').toEqual([
        VALID_BIRTHDAY,
      ])
    })

    await test.step('Scenario 2: an over-limit value is rejected at the field without any request', async () => {
      await profile.attributeInput(BIRTHDAY).selectText()
      await profile.attributeInput(BIRTHDAY).fill(OVER_LIMIT_VALUE)
      await profile.expectClientRejectedSave(BIRTHDAY)

      // The stored value survives the rejected save.
      await page.reload()
      await expect(profile.emailDisplay).toBeVisible({ timeout: 10000 })
      await expect(profile.attributeInput(BIRTHDAY)).toHaveValue(VALID_BIRTHDAY)
    })
  })
})
