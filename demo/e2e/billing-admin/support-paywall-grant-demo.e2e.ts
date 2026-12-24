// US-PW-001
// realm-001 is seeded with exactly ONE recurring mapping and no one_time mapping, so tests target the first
// mapping and read its real billing type at runtime; the load-bearing claim (role + points orthogonal) holds for any type.

import { expect, type Page } from '@playwright/test'

import { verifyTestEnvironment } from '../helpers/environment-setup'
import { createBearerApiContext } from '../helpers/auth'
import { EntitlementMappingsPage } from '../pages/entitlement-mappings-page'
import { RolesPage } from '../pages/roles-page'

// Shared demo fixtures: provides `demoLogger` (auto-finalized) + `loginPage`.
import { test, cleanupTestData } from '../fixtures/demo-page.fixtures'

const TEST_REALM = 'realm-001'
const REALM_ADMIN_EMAIL = 'admin@realm-001.com'
const REALM_ADMIN_PASSWORD = 'password'

// Created by the test itself (non-builtin -> assignable in RoleSelector), independent of seed roles.
const TEST_ROLE_NAME = 'paywall-grant-role-demo'

// RoleSelector is fed by a realm-scoped query of non-builtin roles, so the role must exist before the mappings
// page renders the selector.
async function findRoleIdByName(
  accessToken: string,
  realmId: string,
  roleName: string,
): Promise<string | null> {
  const backendUrl =
    process.env.API_BASE_URL ||
    process.env.BASE_URL?.replace(/:\d+/, ':8080') ||
    'http://localhost:8080'
  const apiContext = await createBearerApiContext(accessToken)
  try {
    const resp = await apiContext.get(`${backendUrl}/api/roles/define`)
    if (!resp.ok()) {
      throw new Error(
        `Failed to list roles in realm "${realmId}": ${resp.status()} ${await resp.text()}`,
      )
    }
    const body = await resp.json()
    const roles: { id: string; name: string }[] = Array.isArray(body)
      ? body
      : body.items ?? []
    const hit = roles.find((r) => r.name === roleName)
    return hit ? hit.id : null
  } finally {
    await apiContext.dispose()
  }
}

async function readEnabledFixedPointRuleAmount(
  mappingsPage: EntitlementMappingsPage,
  priceKey: string,
): Promise<string> {
  if ((await mappingsPage.getEnabledPointRuleCount(priceKey)) === 0) return ''
  return await mappingsPage.getFixedPointRuleAmount(priceKey)
}

// The demo seed phase can rewrite realm-001 role assignments mid-run; a batch save landing in that window is
// rejected (403). The form keeps its edits, so re-clicking Save persists them.
async function saveChangesWithRetry(
  mappingsPage: EntitlementMappingsPage,
  page: Page,
): Promise<void> {
  for (let attempt = 1; ; attempt++) {
    // Tolerate a missed batch PUT (wait timeout → null) but let a failed
    // click from saveChanges() propagate.
    const putPromise = mappingsPage.waitForBatchPutResponse(10000).catch(() => null)
    await mappingsPage.saveChanges()
    const response = await putPromise
    if (!response || response.ok() || attempt >= 3) return
    console.log(
      `[support-paywall] batch save rejected (HTTP ${response.status()}), retrying past the seed window...`,
    )
    await page.waitForTimeout(15000)
  }
}

test.describe('[Billing Admin] Support Paywall — role grant config (US-PW-001)', () => {
  test.beforeEach(async ({ page, loginPage, demoLogger }) => {
    await verifyTestEnvironment(page, {
      requiredRealms: [TEST_REALM],
      requiredUsers: [REALM_ADMIN_EMAIL],
    })

    // realm-001 admin, NOT the admin-realm user — US-PW-001 scopes to realm-001.
    await loginPage.loginAsAdmin(REALM_ADMIN_EMAIL, REALM_ADMIN_PASSWORD, TEST_REALM)

    const rolesPage = new RolesPage(page, demoLogger)
    await rolesPage.goto(TEST_REALM)
    const exists = await rolesPage.roleExists(TEST_ROLE_NAME)
    if (!exists) {
      await rolesPage.createRole({
        name: TEST_ROLE_NAME,
        description: 'Demo role for support-paywall US-PW-001 grant config',
      })
    }
  })

  test.afterEach(async ({ page, testStartTime }) => {
    await cleanupTestData(page, TEST_REALM, { timestamp: testStartTime })
  })

  test('US-PW-001 场景1: recurring mapping 可同时配置 role 授予与积分策略（两维度独立叠加）', async ({
    page,
    loginPage,
    demoLogger,
  }) => {

    const mappingsPage = new EntitlementMappingsPage(page, demoLogger)
    await mappingsPage.goto(TEST_REALM)
    await mappingsPage.waitForDataLoaded()

    await mappingsPage.selectFirstProduct()

    // priceKey = externalPriceId ?? mappingId (NULL external_price_id falls back to the mapping id).
    const firstRow = mappingsPage.mappingDetailPanel
      .locator('[data-testid^="price-edit-row-"]')
      .first()
    await expect(firstRow).toBeVisible()
    const rowTestid = (await firstRow.getAttribute('data-testid')) ?? ''
    const priceKey = rowTestid.replace(/^price-edit-row-/, '')
    expect(priceKey, 'a price-edit-row must render with a priceKey suffix').toBeTruthy()

    const roleId = await findRoleIdByName(
      loginPage.getAccessToken(),
      TEST_REALM,
      TEST_ROLE_NAME,
    )
    expect(roleId, `${TEST_ROLE_NAME} must exist before configuring the grant`).toBeTruthy()

    // Baseline: read the CURRENT points strategy — 场景1 requires it untouched by the role edit.
    const pointsBefore = await readEnabledFixedPointRuleAmount(mappingsPage, priceKey)

    await mappingsPage.selectGrantedRoles(priceKey, [roleId as string])

    await test.step('保存后页面持久化 role 授予配置', async () => {
      await saveChangesWithRetry(mappingsPage, page)
      // Reload and re-read — assert on PERSISTED state, not the in-memory form.
      await page.reload()
      await mappingsPage.waitForReady()
      await mappingsPage.waitForDataLoaded()
      await mappingsPage.selectFirstProduct()

      const granted = await mappingsPage.getGrantedRoles(priceKey)
      expect(
        granted,
        'reloaded mapping must persist the granted role id',
      ).toContain(roleId)
    })

    await test.step('积分策略未被 role 授予改动（正交维度）', async () => {
      const pointsAfter = await readEnabledFixedPointRuleAmount(mappingsPage, priceKey)
      expect(
        pointsAfter,
        'points strategy must be unchanged by the role edit',
      ).toBe(pointsBefore)
    })
  })

  test('US-PW-001 场景2+3: role 授予与积分策略正交，清空一方不影响另一方', async ({
    page,
    loginPage,
    demoLogger,
  }) => {

    const mappingsPage = new EntitlementMappingsPage(page, demoLogger)
    await mappingsPage.goto(TEST_REALM)
    await mappingsPage.waitForDataLoaded()
    await mappingsPage.selectFirstProduct()

    const firstRow = mappingsPage.mappingDetailPanel
      .locator('[data-testid^="price-edit-row-"]')
      .first()
    await expect(firstRow).toBeVisible()
    const rowTestid = (await firstRow.getAttribute('data-testid')) ?? ''
    const priceKey = rowTestid.replace(/^price-edit-row-/, '')

    const roleId = await findRoleIdByName(
      loginPage.getAccessToken(),
      TEST_REALM,
      TEST_ROLE_NAME,
    )
    expect(roleId, `${TEST_ROLE_NAME} must exist`).toBeTruthy()

    // Baseline: set points+role, save; then clear the role and assert points survived (场景3 invariant).
    await mappingsPage.configureFixedPointRule(priceKey, 500)
    await mappingsPage.selectGrantedRoles(priceKey, [roleId as string])
    await saveChangesWithRetry(mappingsPage, page)

    await page.reload()
    await mappingsPage.waitForReady()
    await mappingsPage.waitForDataLoaded()
    await mappingsPage.selectFirstProduct()

    await mappingsPage.clearGrantedRoles(priceKey)

    await test.step('清空 role 授予后积分策略保留', async () => {
      await saveChangesWithRetry(mappingsPage, page)
      await page.reload()
      await mappingsPage.waitForReady()
      await mappingsPage.waitForDataLoaded()
      await mappingsPage.selectFirstProduct()

      const granted = await mappingsPage.getGrantedRoles(priceKey)
      expect(
        granted,
        'cleared role grant must NOT persist the role id',
      ).not.toContain(roleId)

      const pointsValue = await mappingsPage.getFixedPointRuleAmount(priceKey)
      expect(
        pointsValue,
        'points strategy must survive the role-grant clear (orthogonal dims)',
      ).toBe('500')
    })

    await test.step('纯 role 授予（积分策略为空）可保存存在', async () => {
      await mappingsPage.clearPointRules(priceKey)
      await mappingsPage.selectGrantedRoles(priceKey, [roleId as string])
      await saveChangesWithRetry(mappingsPage, page)

      await page.reload()
      await mappingsPage.waitForReady()
      await mappingsPage.waitForDataLoaded()
      await mappingsPage.selectFirstProduct()

      expect(
        await mappingsPage.getEnabledPointRuleCount(priceKey),
        'pure-entitlement mapping must have no enabled point rules',
      ).toBe(0)
      const granted = await mappingsPage.getGrantedRoles(priceKey)
      expect(
        granted,
        'pure-entitlement mapping (role grant, empty points) must persist',
      ).toContain(roleId)
    })
  })
})
