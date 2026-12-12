/**
 * US-UA-001 — Realm Admin declares custom user attributes (definitions demo).
 *
 * Covers the four acceptance scenarios plus the DEC-user-attributes-005
 * lifecycle closure:
 * - scenario 1: declare via the Settings tab and persist (UI + admin-API
 *   double assertion)
 * - scenario 2: illegal name characters are rejected (client schema, name
 *   rule message at the field)
 * - scenario 3: a built-in field name (email) is rejected by the server and
 *   the server message surfaces in the dialog
 * - scenario 4: narrowing the enum against a stored value is rejected with
 *   409 attribute_conflict — count + samples render inside the dialog
 * - lifecycle: deleting the definition keeps stored values (hidden), and
 *   re-declaring the same name makes the old value visible again
 *
 * NOT covered here (backend scenario tests): the exact server error bodies
 * and the concurrent definition-save lock protocol.
 */
import { test, expect } from '../fixtures/demo-page.fixtures'
import { verifyTestEnvironment } from '../helpers/environment-setup'
import { createAdminApiContext, DEMO_USERS } from '../helpers/auth'
import { SELECTORS } from '../selectors'
import { SettingsPage } from '../pages/settings-page'
import type { APIRequestContext } from '@playwright/test'
import {
  clearUserAttributes,
  deleteUserAttributeDefinition,
  getUserAttributes,
  listUserAttributeDefinitions,
  lookupUserIdByEmail,
  setUserAttributes,
} from '../helpers/user-attributes-helper'

const REALM_ID = 'admin'
const PLAN = 'ua-demo-plan'
const WIDE_ENUM = ['free', 'pro', 'enterprise']
const NARROW_ENUM = ['free', 'pro']
const TARGET_USER = DEMO_USERS.user1

test.describe('[Realm Admin] User attribute definitions (US-UA-001)', () => {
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
    // Clear the seeded value FIRST — a null write is only legal while the
    // definition is still declared (declarative model). Definition deletes
    // are 404-tolerant.
    await clearUserAttributes(adminApi, targetUserId, [PLAN])
    await deleteUserAttributeDefinition(adminApi, PLAN)
    await adminApi.dispose()
    adminApi = null
  })

  test('US-UA-001: declare, reject loudly, conflict on narrowing, delete keeps values and re-declare restores', async ({
    page,
    demoLogger,
  }) => {
    const settings = new SettingsPage(page, demoLogger, REALM_ID)

    await test.step('Given: a logged-in Realm Admin on the User Attributes tab, no leftover demo definition', async () => {
      adminApi = await createAdminApiContext(page, demoLogger, REALM_ID)
      targetUserId = await lookupUserIdByEmail(adminApi, TARGET_USER.email)

      // A crashed previous run may have left the definition behind (cleanup
      // is best-effort); remove it so the UI "create" step starts clean.
      await deleteUserAttributeDefinition(adminApi, PLAN)

      await settings.gotoDirect()
      await settings.switchToUserAttributesTab()
    })

    await test.step('Scenario 1: declaring ua-demo-plan via the UI persists it (list + admin-API double assert)', async () => {
      await settings.createAttributeDefinition({
        name: PLAN,
        displayName: 'Plan',
        valueType: 'string',
        enumOptions: WIDE_ENUM,
      })
      await expect(page.locator(SELECTORS.userAttributes.row(PLAN))).toBeVisible()

      const names = (await listUserAttributeDefinitions(adminApi!)).map(def => def.name)
      expect(names, 'declared definition must persist server-side').toContain(PLAN)
    })

    await test.step('Seed a stored value the narrowing will conflict with', async () => {
      await setUserAttributes(adminApi!, targetUserId, { [PLAN]: 'enterprise' })
    })

    await test.step('Scenario 2: illegal name characters are rejected by the client schema', async () => {
      await settings.openCreateAttributeDialog()
      await settings.fillDefinitionDialog({ name: `${PLAN}:x`, displayName: 'Bad Plan' })
      await settings.submitAttributeDefinition()

      // Client-side schema rejection: no request, field-level alert with the
      // name-rule message; the server error region stays hidden.
      const nameAlert = settings.definitionDialog.locator('[role="alert"]')
      await expect(nameAlert).toBeVisible()
      await expect(nameAlert).not.toBeEmpty()
      await expect(
        settings.definitionDialog.locator(SELECTORS.userAttributes.definitionError)
      ).toHaveCount(0)

      await settings.cancelAttributeDefinitionDialog()
    })

    await test.step('Scenario 3: a built-in field name is rejected by the server, message surfaces', async () => {
      await settings.openCreateAttributeDialog()
      await settings.fillDefinitionDialog({ name: 'email', displayName: 'Email Impostor' })
      await settings.submitAttributeDefinition()

      // The frontend deliberately does not mirror the reserved-name list —
      // the server 400 message lands in the dialog error region.
      await expect(
        settings.definitionDialog.locator(SELECTORS.userAttributes.definitionError)
      ).toBeVisible()
      await settings.cancelAttributeDefinitionDialog()
    })

    await test.step('Scenario 4: narrowing the enum against the stored value is rejected with conflict details', async () => {
      await settings.openEditAttributeDialog(PLAN)
      await settings.fillDefinitionDialog({ enumOptions: NARROW_ENUM })
      await settings.submitAttributeDefinition()

      // The dialog stays open and renders the 409 attribute_conflict payload:
      // the conflicting-user count and the server's samples (userId + values).
      const conflictCount = settings.definitionDialog.locator(
        SELECTORS.userAttributes.conflictCount
      )
      await expect(conflictCount).toBeVisible()
      await expect(conflictCount).toContainText(/\d+/)
      const conflictSamples = settings.definitionDialog.locator(
        SELECTORS.userAttributes.conflictSamples
      )
      await expect(conflictSamples).toContainText(targetUserId)
      await expect(conflictSamples).toContainText('enterprise')
      await expect(settings.definitionDialog).toBeVisible()

      // Back out instead of saving the narrowed rules.
      await settings.cancelAttributeDefinitionDialog()
    })

    await test.step('Restore the wide enum so the stored value stays legal, then delete the definition', async () => {
      await settings.editAttributeDefinition(PLAN, { enumOptions: WIDE_ENUM })
      await expect(page.locator(SELECTORS.userAttributes.row(PLAN))).toBeVisible()

      // The confirm dialog must explain the keep-and-restore semantics
      // (loud, pre-delete disclosure) before confirming.
      await settings.openDeleteAttributeDialog(PLAN)
      const description = await settings.deleteAttributeConfirmDialog.textContent()
      expect(description, 'delete confirmation must disclose value-keep semantics').toMatch(
        /kept/i
      )
      expect(description ?? '').toMatch(/re-declar/i)
      await settings.confirmDeleteAttributeDialog()
      await expect(page.locator(SELECTORS.userAttributes.row(PLAN))).toHaveCount(0)

      const names = (await listUserAttributeDefinitions(adminApi!)).map(def => def.name)
      expect(names, 'deleted definition must leave the server list').not.toContain(PLAN)
    })

    await test.step('DEC-user-attributes-005: re-declaring the same name restores the stored value', async () => {
      await settings.createAttributeDefinition({
        name: PLAN,
        displayName: 'Plan',
        valueType: 'string',
        enumOptions: WIDE_ENUM,
      })

      const entries = await getUserAttributes(adminApi!, targetUserId)
      const restored = entries.find(entry => entry.name === PLAN)
      expect(restored, 're-declared definition must expose the stored value again').toBeDefined()
      expect(restored?.values).toEqual(['enterprise'])
    })
  })
})
