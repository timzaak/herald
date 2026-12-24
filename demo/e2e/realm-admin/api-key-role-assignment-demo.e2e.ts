// US-RA-016 scenarios 1-3; US-RA-017 (bind roles at creation) is NOT covered by any demo.

import { test, cleanupTestData, expect } from "../fixtures/demo-page.fixtures";
import { RolesPage } from "../pages/roles-page";
import { callExtApiWithApiKey } from "../helpers/ext-api-helper";

const REALM_ID = "admin";

async function getRoleIdFromTable(
  rolesPage: RolesPage,
  roleName: string,
): Promise<string> {
  const row = rolesPage.findRoleRow(roleName);
  await expect(row).toBeVisible({ timeout: 5000 });

  const testId = await row.getAttribute("data-testid");
  if (!testId) {
    throw new Error(
      `Could not get data-testid from role list item for role "${roleName}"`,
    );
  }

  // testId format: "role-list-item-{roleId}"
  const roleId = testId.replace("role-list-item-", "");
  if (!roleId || roleId === testId) {
    throw new Error(`Could not parse roleId from data-testid "${testId}"`);
  }

  return roleId;
}

test.describe("[Realm Admin] API Key Role Assignment Demo", () => {
  test.afterEach(async ({ page, apiKeyPage, demoLogger, testStartTime }) => {
    try {
      const exists = await apiKeyPage.apiKeyExists(
        `Test-API-Key-${testStartTime}`,
      );
      if (exists) {
        await apiKeyPage.goto(REALM_ID);
        await apiKeyPage.deleteApiKeyByName(`Test-API-Key-${testStartTime}`);
      }
    } catch (e) {
      console.log(
        "[Cleanup] API key deletion skipped or failed:",
        (e as Error).message,
      );
    }

    try {
      const cleanupRolesPage = new RolesPage(page, demoLogger);
      await cleanupRolesPage.goto(REALM_ID);
      const roleExists = await cleanupRolesPage.roleExists(
        `Test-API-Role-${testStartTime}`,
      );
      if (roleExists) {
        await cleanupRolesPage.deleteRole(`Test-API-Role-${testStartTime}`);
      }
    } catch (e) {
      console.log(
        "[Cleanup] Role deletion skipped or failed:",
        (e as Error).message,
      );
    }

    // General cleanup
    await cleanupTestData(page, REALM_ID, { timestamp: testStartTime });
  });

  test("API Key Role Assignment Lifecycle", async ({
    page,
    apiKeyPage,
    demoLogger,
    testStartTime,
  }) => {
    const TEST_ROLE_NAME = `Test-API-Role-${testStartTime}`;
    const TEST_API_KEY_NAME = `Test-API-Key-${testStartTime}`;
    let revealedApiKey = "";
    let testRoleId = "";

    // The apiKeyPage fixture already logs in as admin and navigates to API Keys page.
    await test.step("Given: Admin is logged in and on API Keys page", async () => {
      await expect(apiKeyPage.heading).toBeVisible();
    });

    await test.step("When: Create API Key without roles", async () => {
      await apiKeyPage.gotoCreatePage();
      await expect(apiKeyPage.pageTitle).toHaveText("Create API Key");

      await apiKeyPage.fillCreateForm({ name: TEST_API_KEY_NAME });
      await apiKeyPage.submitForm();

      await apiKeyPage.waitForRevealPage();
      revealedApiKey = await apiKeyPage.getRevealedKeyValue();
      expect(revealedApiKey.length).toBeGreaterThan(0);

      await apiKeyPage.smartClick(apiKeyPage.doneButton);
      await expect(apiKeyPage.container).toBeVisible({ timeout: 5000 });
      await apiKeyPage.waitForApiKeyByName(TEST_API_KEY_NAME);
    });

    await test.step("Then: Verify em-dash badge for API Key without roles", async () => {
      const badges = await apiKeyPage.getRoleBadgeTexts(TEST_API_KEY_NAME);
      expect(badges).toEqual([]);

      const clientAppText =
        await apiKeyPage.getClientAppText(TEST_API_KEY_NAME);
      expect(clientAppText).toContain("API Key Client");
    });

    await test.step("When: Open Roles dialog for the API Key", async () => {
      await apiKeyPage.openRolesDialog(TEST_API_KEY_NAME);

      await expect(apiKeyPage.rolesDialogTitle).toContainText(
        "Manage API Key Roles",
      );
    });

    await test.step("When: Create test role with realm.view and assign to API Key", async () => {
      await apiKeyPage.closeRolesDialog();

      const rolesPage = new RolesPage(page, demoLogger);
      await rolesPage.goto(REALM_ID);

      await rolesPage.createRole({
        name: TEST_ROLE_NAME,
        description: "Test role for API Key assignment",
      });

      await rolesPage.clickPermissionsButton(TEST_ROLE_NAME);
      await rolesPage.setPermission("realm.view", true);
      await rolesPage.savePermissions();

      testRoleId = await getRoleIdFromTable(rolesPage, TEST_ROLE_NAME);

      await apiKeyPage.goto(REALM_ID);
      await apiKeyPage.waitForApiKeyByName(TEST_API_KEY_NAME);

      await apiKeyPage.openRolesDialog(TEST_API_KEY_NAME);

      await apiKeyPage.selectRoleInDialog(TEST_ROLE_NAME, testRoleId);

      await expect(apiKeyPage.roleSelectorTrigger).toContainText(
        TEST_ROLE_NAME,
      );
    });

    await test.step("Then: Verify role badge updates in table", async () => {
      await apiKeyPage.closeRolesDialog();

      const badges = await apiKeyPage.getRoleBadgeTexts(TEST_API_KEY_NAME);
      expect(badges).toContain(TEST_ROLE_NAME);

      const hasEmDash = await apiKeyPage.hasEmDashRoleBadge(TEST_API_KEY_NAME);
      expect(hasEmDash).toBe(false);
    });

    await test.step("Then: Verify API Key can access ext API with role permission", async () => {
      const status = await callExtApiWithApiKey(revealedApiKey, "/realms");
      expect(status).toBe(200);
    });

    await test.step("When: Remove role from API Key", async () => {
      await apiKeyPage.openRolesDialog(TEST_API_KEY_NAME);
      await apiKeyPage.deselectRoleInDialog(TEST_ROLE_NAME, testRoleId);
      await apiKeyPage.closeRolesDialog();

      const hasEmDash = await apiKeyPage.hasEmDashRoleBadge(TEST_API_KEY_NAME);
      expect(hasEmDash).toBe(true);

      const badges = await apiKeyPage.getRoleBadgeTexts(TEST_API_KEY_NAME);
      expect(badges).toEqual([]);
    });

    await test.step("Then: Verify ext API returns 403 after role removal", async () => {
      let status = 200;
      for (let i = 0; i < 5; i++) {
        await page.waitForTimeout(500);
        status = await callExtApiWithApiKey(revealedApiKey, "/realms");
        if (status === 403) break;
      }
      expect(status).toBe(403);
    });
  });
});
