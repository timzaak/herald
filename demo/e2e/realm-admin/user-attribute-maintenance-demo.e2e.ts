/**
 * US-UA-002 — Realm Admin maintains a user's attribute values (maintenance demo).
 *
 * Covers the acceptance scenarios the edit dialog can actually present:
 * - scenario 1: the section renders per the declarations (enum → select,
 *   multi-value → row editor) and a legal save persists (admin-API assert)
 * - scenario 2: field-level rejection — enums are structurally un-enterable
 *   (select lists only declared options), so the invalid value is presented
 *   through a regex attribute (server-authoritative, client does not mirror
 *   RE2); the rejection keeps the dialog open, keeps the field error beside
 *   the input, and changes NOTHING server-side (save-order invariant: the
 *   base-info update never fires when attributes are rejected)
 * - reopen shows the persisted values (read-back, not toast)
 *
 * NOT covered here (backend scenario tests): attribute_undeclared writes,
 * 404/409 target-user guards, the exact 400 details.errors matrix.
 */
import { test, expect } from '../fixtures/demo-page.fixtures'
import { verifyTestEnvironment } from '../helpers/environment-setup'
import { createAdminApiContext, DEMO_USERS } from '../helpers/auth'
import { UsersPage } from '../pages/users-page'
import type { APIRequestContext } from '@playwright/test'
import {
  clearUserAttributes,
  declareUserAttribute,
  deleteUserAttributeDefinition,
  getUserAttributes,
  lookupUserIdByEmail,
} from '../helpers/user-attributes-helper'

const REALM_ID = 'admin'
const PLAN = 'ua-demo-plan'
const TAGS = 'ua-demo-tags'
const CODE = 'ua-demo-code'
const TARGET_USER = DEMO_USERS.user1
/** All seeded definitions — cleanup and persistence assertions iterate this. */
const SEEDED = [PLAN, TAGS, CODE]

test.describe('[Realm Admin] User attribute maintenance (US-UA-002)', () => {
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
    // second (404 tolerant). Best-effort — never mask the original failure.
    await clearUserAttributes(adminApi, targetUserId, SEEDED)
    for (const name of SEEDED) {
      await deleteUserAttributeDefinition(adminApi, name)
    }
    await adminApi.dispose()
    adminApi = null
  })

  test('US-UA-002: form renders per declarations, invalid value rejected at its field, legal values persist', async ({
    page,
    demoLogger,
  }) => {
    const users = new UsersPage(page, demoLogger)

    await test.step('Given: seeded plan/tags/code declarations and a logged-in Realm Admin on the edit dialog', async () => {
      adminApi = await createAdminApiContext(page, demoLogger, REALM_ID)
      targetUserId = await lookupUserIdByEmail(adminApi, TARGET_USER.email)

      await declareUserAttribute(adminApi, {
        name: PLAN,
        displayName: 'Plan',
        enumOptions: ['free', 'pro'],
      })
      await declareUserAttribute(adminApi, {
        name: TAGS,
        displayName: 'Tags',
        multiValue: true,
      })
      await declareUserAttribute(adminApi, {
        name: CODE,
        displayName: 'Code',
        regex: '^[a-z]{3,5}$',
      })

      await users.goto(REALM_ID)
      await users.openEditUserAttributes(TARGET_USER.email)
    })

    await test.step('Scenario 1 (rendering): the enum select offers only the declared options', async () => {
      // Structural rejection: "vip" cannot even be typed into a select — the
      // listbox holding exactly free/pro IS the scenario-2 control-level proof.
      expect(await users.countUserAttributeOptions(PLAN)).toBe(2)
    })

    await test.step('Scenario 2: a regex-violating value is rejected at its field with zero server-side change', async () => {
      await users.fillUserAttributeText(CODE, 'ABC')
      await users.clickEditUserSubmit()

      // The client does not mirror RE2 — the value goes out, the server's
      // attribute_validation_failed lands beside the field.
      const putResponse = await page.waitForResponse(
        response =>
          /\/api\/users\/[^/]+\/attributes$/.test(response.url()) &&
          response.request().method() === 'PUT',
        { timeout: 10000 }
      )
      expect(putResponse.status(), 'server must reject the regex violation').toBe(400)

      await expect(users.editDialog).toBeVisible()
      await expect(users.userAttributeError(CODE)).toBeVisible()
      await expect(users.editDialog.locator('[data-testid="user-edit-nickname-input"]')).toBeVisible()

      // Zero-write invariant: the rejected save left no stored values behind.
      const entries = await getUserAttributes(adminApi!, targetUserId)
      for (const name of SEEDED) {
        const entry = entries.find(candidate => candidate.name === name)
        expect(
          entry?.values ?? [],
          `${name} must have no stored value after the rejected save`
        ).toEqual([])
      }
    })

    await test.step('Scenario 1 (save): a legal value and two tag rows persist through the dialog', async () => {
      await users.fillUserAttributeText(CODE, 'abc')
      await users.addUserAttributeValueRow(TAGS, 'vip')
      await users.addUserAttributeValueRow(TAGS, 'beta')

      // submitEditUserForm waits for the base-info PUT — which only fires
      // after the attributes PUT succeeded (the save-order invariant).
      await users.submitEditUserForm()

      const entries = await getUserAttributes(adminApi!, targetUserId)
      const code = entries.find(entry => entry.name === CODE)
      const tags = entries.find(entry => entry.name === TAGS)
      expect(code?.values, 'code value must persist').toEqual(['abc'])
      expect(tags?.values, 'both tag rows must persist in order').toEqual(['vip', 'beta'])
      const plan = entries.find(entry => entry.name === PLAN)
      expect(plan?.values ?? [], 'untouched plan must stay unset').toEqual([])
    })

    await test.step('Reopen: the dialog renders the persisted values (read-back)', async () => {
      await users.openEditUserAttributes(TARGET_USER.email)
      expect(await users.getUserAttributeInputValue(CODE)).toBe('abc')
      await expect(users.userAttributeValueRow(TAGS, 0)).toHaveValue('vip')
      await expect(users.userAttributeValueRow(TAGS, 1)).toHaveValue('beta')
    })
  })
})
