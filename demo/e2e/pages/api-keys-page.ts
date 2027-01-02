import { Page, Locator, expect } from "@playwright/test";
import { SELECTORS } from "../selectors";
import { BasePage } from "./base-page";
import type { UnifiedLogger } from "playwright-unified-logger";

export class ApiKeysPage extends BasePage {
  readonly container: Locator;
  readonly heading: Locator;
  readonly table: Locator;
  readonly addButton: Locator;

  readonly formPage: Locator;
  readonly pageTitle: Locator;
  readonly formBackButton: Locator;
  readonly nameInput: Locator;
  readonly clientAppSelectorTrigger: Locator;
  readonly clientAppSelectorSearch: Locator;
  readonly enabledSwitch: Locator;
  readonly expiresAtInput: Locator;
  readonly expiresAtClearButton: Locator;
  readonly cancelButton: Locator;
  readonly submitButton: Locator;

  readonly revealPage: Locator;
  readonly revealPageTitle: Locator;
  readonly revealBackButton: Locator;
  readonly keyValue: Locator;
  readonly copyButton: Locator;
  readonly doneButton: Locator;

  readonly deleteDialog: Locator;
  readonly deleteCancelButton: Locator;
  readonly deleteConfirmButton: Locator;

  readonly rolesDialog: Locator;
  readonly rolesDialogTitle: Locator;
  readonly rolesDialogClose: Locator;
  readonly roleSelectorTrigger: Locator;
  readonly roleSelectorSearch: Locator;

  readonly successMessage: Locator;

  private currentRealmId: string = "admin";

  constructor(page: Page, logger?: UnifiedLogger) {
    super(page, logger);

    this.container = this.page.locator(SELECTORS.apiKeys.page);
    this.heading = this.page.locator(SELECTORS.apiKeys.heading);
    this.table = this.page.locator(SELECTORS.apiKeys.table);
    this.addButton = this.page.locator(SELECTORS.apiKeys.addButton);

    this.formPage = this.page.locator(SELECTORS.apiKeyForm.page);
    this.pageTitle = this.page.locator(SELECTORS.apiKeyForm.pageTitle);
    this.formBackButton = this.page.locator(SELECTORS.apiKeyForm.backButton);
    this.nameInput = this.page.locator(SELECTORS.apiKeyForm.nameInput);
    this.clientAppSelectorTrigger = this.page.locator(
      SELECTORS.apiKeyForm.clientAppSelectorTrigger,
    );
    this.clientAppSelectorSearch = this.page.locator(
      SELECTORS.apiKeyForm.clientAppSelectorSearch,
    );
    this.enabledSwitch = this.page.locator(SELECTORS.apiKeyForm.enabledSwitch);
    this.expiresAtInput = this.page.locator(
      SELECTORS.apiKeyForm.expiresAtInput,
    );
    this.expiresAtClearButton = this.page.locator(
      SELECTORS.apiKeyForm.expiresAtClearButton,
    );
    this.cancelButton = this.page.locator(SELECTORS.apiKeyForm.cancelButton);
    this.submitButton = this.page.locator(SELECTORS.apiKeyForm.submitButton);

    this.revealPage = this.page.locator(SELECTORS.apiKeyReveal.page);
    this.revealPageTitle = this.page.locator(SELECTORS.apiKeyReveal.pageTitle);
    this.revealBackButton = this.page.locator(
      SELECTORS.apiKeyReveal.backButton,
    );
    this.keyValue = this.page.locator(SELECTORS.apiKeyReveal.keyValue);
    this.copyButton = this.page.locator(SELECTORS.apiKeyReveal.copyButton);
    this.doneButton = this.page.locator(SELECTORS.apiKeyReveal.doneButton);

    this.deleteDialog = this.page.locator(SELECTORS.apiKeyDelete.dialog);
    this.deleteCancelButton = this.page.locator(
      SELECTORS.apiKeyDelete.cancelButton,
    );
    this.deleteConfirmButton = this.page.locator(
      SELECTORS.apiKeyDelete.confirmButton,
    );

    this.rolesDialog = this.page.locator(SELECTORS.apiKeyRoles.dialogContent);
    this.rolesDialogTitle = this.page.locator(
      SELECTORS.apiKeyRoles.dialogTitle,
    );
    this.rolesDialogClose = this.page.locator(
      SELECTORS.apiKeyRoles.dialogClose,
    );
    this.roleSelectorTrigger = this.page.locator(
      SELECTORS.apiKeyRoles.roleSelectorTrigger,
    );
    this.roleSelectorSearch = this.page.locator(
      SELECTORS.apiKeyRoles.roleSelectorSearch,
    );

    this.successMessage = this.page.locator(
      '[data-sonner-toast][data-type="success"]',
    );
  }

  async goto(realmId: string = "admin"): Promise<void> {
    this.currentRealmId = realmId;
    const url = `/${realmId}/manage/api-keys`;
    await this.page.goto(url);
    await this.waitForReady();
  }

  async waitForReady(): Promise<void> {
    await expect(this.container).toBeVisible();
    await expect(this.heading).toBeVisible();
  }

  async gotoCreatePage(): Promise<void> {
    const url = `/${this.currentRealmId}/manage/api-keys/new`;
    await this.page.goto(url);
    await this.waitForFormPage();
    this.logger?.testCode.log("Create API Key form page opened");
  }

  async gotoEditPage(apiKeyName: string): Promise<void> {
    if (!(await this.container.isVisible().catch(() => false))) {
      await this.goto(this.currentRealmId);
    }

    const row = await this.findRowByName(apiKeyName);
    if (!row) {
      throw new Error(`API Key "${apiKeyName}" not found in table`);
    }

    const editBtn = row.locator(SELECTORS.apiKeys.editButton);
    await this.smartClick(editBtn);
    await this.waitForFormPage();
    this.logger?.testCode.log(`Edit form page opened for "${apiKeyName}"`);
  }

  async waitForFormPage(): Promise<void> {
    await expect(this.formPage).toBeVisible();
    await expect(this.pageTitle).toBeVisible();
  }

  // expect().toBeVisible auto-waits; isVisible() is deprecated and returns
  // immediately, which raced right after goto() (React Query still resolving)
  async findRowByName(name: string): Promise<Locator | null> {
    const nameCell = this.page.getByText(name, { exact: true }).first();
    const isVisible = await expect(nameCell, `API Key "${name}" to be visible`)
      .toBeVisible({ timeout: 5000 })
      .then(() => true)
      .catch(() => false);

    if (!isVisible) {
      return null;
    }

    return nameCell.locator("xpath=ancestor::tr[1]");
  }

  async apiKeyExists(name: string): Promise<boolean> {
    const nameCell = this.page.getByText(name, { exact: true }).first();
    return await expect(nameCell, `API Key "${name}" to be visible`)
      .toBeVisible({ timeout: 5000 })
      .then(() => true)
      .catch(() => false);
  }

  async waitForApiKeyByName(
    name: string,
    timeout: number = 10000,
  ): Promise<void> {
    await expect(this.page.getByText(name, { exact: true })).toBeVisible({
      timeout,
    });
  }

  // Client App is required on create, so a selection is always made:
  // explicit clientAppId wins, else the realm's admin-api-client by client_id.
  async fillCreateForm(data: {
    name: string;
    expiresAt?: string;
    clientAppId?: string;
    clientAppClientId?: string;
  }): Promise<void> {
    await expect(this.nameInput).toBeVisible();
    await this.fillField(this.nameInput, data.name);
    this.logger?.testCode.log(`Filled API Key name: "${data.name}"`);

    if (data.clientAppId) {
      await this.selectClientApp(data.clientAppId);
    } else {
      await this.selectClientAppByClientId(
        data.clientAppClientId ?? "admin-api-client",
      );
    }

    if (data.expiresAt) {
      await expect(this.expiresAtInput).toBeVisible();
      await this.expiresAtInput.fill(data.expiresAt);
      this.logger?.testCode.log(`Filled expiresAt: "${data.expiresAt}"`);
    }
  }

  private async openClientAppSelector(): Promise<void> {
    await this.smartClick(this.clientAppSelectorTrigger);
    await expect(this.clientAppSelectorSearch).toBeVisible({ timeout: 5000 });
  }

  async selectClientAppByClientId(clientId: string): Promise<void> {
    await this.openClientAppSelector();
    await this.smartClick(
      this.page
        .locator(SELECTORS.apiKeyForm.clientAppSelectorItemAny)
        .filter({ hasText: `(${clientId})` })
        .first(),
    );
    this.logger?.testCode.log(
      `Selected Client App for API Key by client_id: "${clientId}"`,
    );
  }

  async selectClientApp(clientAppId: string): Promise<void> {
    await this.openClientAppSelector();
    await this.smartClick(
      this.page.locator(
        SELECTORS.apiKeyForm.clientAppSelectorItem(clientAppId),
      ),
    );
    this.logger?.testCode.log(
      `Selected Client App for API Key: "${clientAppId}"`,
    );
  }

  async getClientAppText(apiKeyName: string): Promise<string> {
    const row = await this.findRowByName(apiKeyName);
    if (!row) {
      throw new Error(`API Key "${apiKeyName}" not found`);
    }

    const cell = row.locator(SELECTORS.apiKeys.clientApp);
    await expect(cell).toBeVisible({ timeout: 5000 });
    return (await cell.textContent())?.trim() ?? "";
  }

  async fillEditForm(data: {
    name?: string;
    enabled?: boolean;
    expiresAt?: string;
  }): Promise<void> {
    if (data.name !== undefined) {
      await expect(this.nameInput).toBeVisible();
      await this.fillField(this.nameInput, data.name);
      this.logger?.testCode.log(`Updated API Key name: "${data.name}"`);
    }

    if (data.enabled !== undefined) {
      await this.toggleSwitch(this.enabledSwitch, data.enabled, "Enabled");
    }

    if (data.expiresAt !== undefined) {
      await expect(this.expiresAtInput).toBeVisible();
      await this.expiresAtInput.fill(data.expiresAt);
      this.logger?.testCode.log(`Updated expiresAt: "${data.expiresAt}"`);
    }
  }

  // Waits for the write API response; caller handles subsequent page assertions
  async submitForm(): Promise<void> {
    await expect(this.submitButton).toBeEnabled();
    // List GET shares the /api/api-keys collection path, so match only write methods
    const [response] = await Promise.all([
      this.page.waitForResponse(
        (resp) =>
          new URL(resp.url()).pathname.startsWith("/api/api-keys") &&
          (resp.request().method() === "POST" ||
            resp.request().method() === "PUT") &&
          resp.status() >= 200 &&
          resp.status() < 300,
        { timeout: 10000 },
      ),
      this.smartClick(this.submitButton),
    ]);
    this.logger?.testCode.log(
      `Submit completed with status ${response?.status() ?? "unknown"}`,
    );
  }

  async cancelForm(): Promise<void> {
    await this.smartClick(this.cancelButton);
    this.logger?.testCode.log("Clicked cancel button");

    // A dirty form raises the router's unsaved-changes guard; leaving must be
    // confirmed before the list page can render again. Race it with the list
    // container — a clean form navigates straight back without the dialog.
    const leaveGuardButton = this.page.locator(
      '[data-testid="unsaved-changes-leave-button"]',
    );
    await expect(leaveGuardButton.or(this.container)).toBeVisible({
      timeout: 5000,
    });
    if (await leaveGuardButton.isVisible()) {
      await this.smartClick(leaveGuardButton);
      this.logger?.testCode.log("Confirmed leave on unsaved-changes dialog");
    }

    await expect(this.container).toBeVisible({ timeout: 5000 });
  }

  async waitForRevealPage(): Promise<void> {
    await expect(this.revealPage).toBeVisible({ timeout: 10000 });
    await expect(this.revealPageTitle).toHaveText("API Key Created");
    this.logger?.testCode.log("API Key reveal page visible");
  }

  async getRevealedKeyValue(): Promise<string> {
    await expect(this.keyValue).toBeVisible();
    const value = await this.keyValue.textContent();
    return value?.trim() || "";
  }

  async copyAndDone(): Promise<void> {
    await this.smartClick(this.copyButton);
    this.logger?.testCode.log("Clicked copy button");

    await this.smartClick(this.doneButton);
    this.logger?.testCode.log("Clicked done button");

    await expect(this.container).toBeVisible({ timeout: 5000 });
  }

  async deleteApiKeyByName(name: string): Promise<void> {
    if (!(await this.container.isVisible().catch(() => false))) {
      await this.goto(this.currentRealmId);
    }

    const row = await this.findRowByName(name);
    if (!row) {
      throw new Error(`API Key "${name}" not found for deletion`);
    }

    const deleteBtn = row.locator(SELECTORS.apiKeys.deleteButton);
    await this.smartClick(deleteBtn);

    await expect(this.deleteDialog).toBeVisible({ timeout: 10000 });

    await Promise.all([
      this.page.waitForResponse(
        (resp) =>
          resp.url().includes("/api/api-keys/") &&
          resp.request().method() === "DELETE",
        { timeout: 10000 },
      ),
      this.smartClick(this.deleteConfirmButton),
    ]);

    await expect(this.deleteDialog).toBeHidden({ timeout: 10000 });

    await expect(this.page.getByText(name, { exact: true }).first()).toBeHidden(
      { timeout: 10000 },
    );
    this.logger?.testCode.log(`Deleted API Key "${name}"`);
  }

  async cancelDeleteDialog(name: string): Promise<void> {
    if (!(await this.container.isVisible().catch(() => false))) {
      await this.goto(this.currentRealmId);
    }

    const row = await this.findRowByName(name);
    if (!row) {
      throw new Error(`API Key "${name}" not found`);
    }

    const deleteBtn = row.locator(SELECTORS.apiKeys.deleteButton);
    await this.smartClick(deleteBtn);

    await expect(this.deleteDialog).toBeVisible({ timeout: 10000 });

    await this.smartClick(this.deleteCancelButton);

    await expect(this.deleteDialog).toBeHidden({ timeout: 5000 });
    this.logger?.testCode.log(`Cancelled delete dialog for "${name}"`);
  }

  async openRolesDialog(apiKeyName: string): Promise<void> {
    if (!(await this.container.isVisible().catch(() => false))) {
      await this.goto(this.currentRealmId);
    }

    const row = await this.findRowByName(apiKeyName);
    if (!row) {
      throw new Error(
        `API Key "${apiKeyName}" not found for opening roles dialog`,
      );
    }

    const manageRolesBtn = row.locator(SELECTORS.apiKeys.manageRolesButton);

    // GET /roles may be served from React Query cache; dialog visibility is the real gate
    const responsePromise = this.page
      .waitForResponse(
        (resp) =>
          resp.url().includes("/api/api-keys/") &&
          resp.url().includes("/roles") &&
          resp.request().method() === "GET",
        { timeout: 10000 },
      )
      .catch(() => null);

    await this.smartClick(manageRolesBtn);

    await expect(this.rolesDialog).toBeVisible({ timeout: 10000 });

    const response = await responsePromise;
    this.logger?.testCode.log(
      `Opened roles dialog for "${apiKeyName}" (status: ${response?.status() ?? "cached"})`,
    );
  }

  // Combobox toggle semantics: clicking assigns/removes the role via immediate PUT
  async selectRoleInDialog(roleName: string, roleId: string): Promise<void> {
    await this.toggleRoleInDialog(roleName, roleId, "Selected");
  }

  async deselectRoleInDialog(roleName: string, roleId: string): Promise<void> {
    await this.toggleRoleInDialog(roleName, roleId, "Deselected");
  }

  async closeRolesDialog(): Promise<void> {
    await this.smartClick(this.rolesDialogClose);
    await expect(this.rolesDialog).toBeHidden({ timeout: 5000 });
    this.logger?.testCode.log("Closed roles dialog");
  }

  // Returns [] when the em-dash (no roles assigned) is shown
  async getRoleBadgeTexts(apiKeyName: string): Promise<string[]> {
    const rolesCell = await this.getRolesCellForApiKey(apiKeyName);

    const cellText = await rolesCell.textContent();
    if (cellText?.includes("—")) {
      return [];
    }

    const badges = rolesCell.locator(
      '[data-slot="badge"], span[class*="badge"]',
    );
    const count = await badges.count();

    if (count === 0) {
      const text = cellText?.trim();
      return text ? [text] : [];
    }

    const texts: string[] = [];
    for (let i = 0; i < count; i++) {
      const badgeText = await badges.nth(i).textContent();
      if (badgeText?.trim()) {
        texts.push(badgeText.trim());
      }
    }

    return texts;
  }

  async hasEmDashRoleBadge(apiKeyName: string): Promise<boolean> {
    const rolesCell = await this.getRolesCellForApiKey(apiKeyName);
    const cellText = await rolesCell.textContent();
    return cellText?.includes("—") ?? false;
  }

  async hasOverflowBadge(apiKeyName: string): Promise<boolean> {
    const row = await this.findRowByName(apiKeyName);
    if (!row) {
      throw new Error(
        `API Key "${apiKeyName}" not found for checking overflow badge`,
      );
    }

    const overflowBadge = row.locator(SELECTORS.apiKeys.rolesOverflow);
    return await overflowBadge.isVisible().catch(() => false);
  }

  private async toggleRoleInDialog(
    roleName: string,
    roleId: string,
    action: "Selected" | "Deselected",
  ): Promise<void> {
    await this.smartClick(this.roleSelectorTrigger);

    await expect(this.roleSelectorSearch).toBeVisible({ timeout: 5000 });

    const roleItem = this.page.locator(
      SELECTORS.apiKeyRoles.roleSelectorItem(roleId),
    );

    await Promise.all([
      this.page.waitForResponse(
        (resp) =>
          resp.url().includes("/api/api-keys/") &&
          resp.url().includes("/roles") &&
          resp.request().method() === "PUT" &&
          resp.status() === 200,
        { timeout: 10000 },
      ),
      this.smartClick(roleItem),
    ]);

    const popoverOpen = await this.roleSelectorSearch
      .isVisible({ timeout: 1000 })
      .catch(() => false);
    if (popoverOpen) {
      await this.page.keyboard.press("Escape");
    }

    this.logger?.testCode.log(`${action} role "${roleName}" (${roleId})`);
  }

  private async getRolesCellForApiKey(apiKeyName: string): Promise<Locator> {
    const row = await this.findRowByName(apiKeyName);
    if (!row) {
      throw new Error(`API Key "${apiKeyName}" not found`);
    }

    const rolesCell = row.locator(SELECTORS.apiKeys.rolesCell);
    await expect(rolesCell).toBeVisible({ timeout: 5000 });
    return rolesCell;
  }

  private async toggleSwitch(
    locator: Locator,
    desiredState: boolean,
    label: string,
  ): Promise<void> {
    const isChecked = await locator.getAttribute("aria-checked");
    const currentlyEnabled = isChecked === "true";
    if (currentlyEnabled !== desiredState) {
      await locator.click();
      this.logger?.testCode.log(`Toggled ${label}: ${desiredState}`);
    }
  }
}
