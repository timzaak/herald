import { Page, Locator, expect } from '@playwright/test'
import { SELECTORS } from '../selectors'
import { BasePage } from './base-page'
import type { UnifiedLogger } from 'playwright-unified-logger'

export interface UserData {
  email: string
  password?: string
  nickname?: string
  name?: string
}

export class UsersPage extends BasePage {
  readonly container: Locator
  readonly heading: Locator
  readonly table: Locator
  readonly addButton: Locator
  readonly searchInput: Locator
  readonly dialog: Locator
  readonly dialogTitle: Locator
  readonly emailInput: Locator
  readonly passwordInput: Locator
  readonly nicknameInput: Locator
  readonly nameInput: Locator
  readonly dialogCancelButton: Locator
  readonly dialogSubmitButton: Locator
  readonly toast: Locator
  readonly toastMessage: Locator

  readonly resetPasswordConfirmDialog: Locator
  readonly resetPasswordConfirmButton: Locator
  readonly resetPasswordResultDialog: Locator
  readonly resetPasswordNewPasswordText: Locator
  readonly resetPasswordCopyButton: Locator

  // US-RA-021
  readonly editDialog: Locator

  // US-RA-020
  readonly sessionsDialog: Locator
  readonly sessionsRevokeAllButton: Locator
  readonly sessionsRetryButton: Locator
  readonly revokeConfirmDialog: Locator
  readonly revokeConfirmButton: Locator
  readonly revokeCancelButton: Locator
  readonly revokeAllConfirmDialog: Locator
  readonly revokeAllConfirmButton: Locator
  readonly revokeAllCancelButton: Locator

  constructor(page: Page, logger?: UnifiedLogger) {
    super(page, logger)
    this.container = page.locator(SELECTORS.users.container)
    this.heading = page.locator(SELECTORS.users.heading)
    this.table = page.locator(SELECTORS.users.table)
    this.addButton = page.locator(SELECTORS.users.addButton)
    this.searchInput = page.locator(SELECTORS.users.searchInput)

    this.dialog = page.locator(SELECTORS.common.dialog)
    this.dialogTitle = page.locator(SELECTORS.common.dialogTitle)
    this.emailInput = page.locator(SELECTORS.common.formEmailInput)
    this.passwordInput = page.locator(SELECTORS.common.formPasswordInput)
    this.nicknameInput = page.locator(SELECTORS.common.formNicknameInput)
    this.nameInput = page.locator(SELECTORS.common.formNameInput)
    this.dialogCancelButton = page.locator(SELECTORS.common.dialogCancelButton)
    this.dialogSubmitButton = page.locator(SELECTORS.common.dialogSubmitButton)

    this.toast = page.locator(SELECTORS.common.toast)
    this.toastMessage = page.locator(SELECTORS.common.toastMessage)

    this.resetPasswordConfirmDialog = page.locator(SELECTORS.resetPassword.confirmDialog)
    this.resetPasswordConfirmButton = page.locator(SELECTORS.resetPassword.confirmButton)
    this.resetPasswordResultDialog = page.locator(SELECTORS.resetPassword.resultDialog)
    this.resetPasswordNewPasswordText = page.locator(SELECTORS.resetPassword.newPasswordText)
    this.resetPasswordCopyButton = page.locator(SELECTORS.resetPassword.copyButton)

    // The edit dialog passes its own testid to DialogContent, overriding the shared
    // `dialog` default — edit-dialog assertions must use this locator, not the generic one
    this.editDialog = page.locator('[data-testid="user-edit-dialog"]')

    this.sessionsDialog = page.locator(SELECTORS.userSessions.dialog)
    this.sessionsRevokeAllButton = page.locator(SELECTORS.userSessions.revokeAllButton)
    this.sessionsRetryButton = page.locator(SELECTORS.userSessions.retryButton)
    this.revokeConfirmDialog = page.locator(SELECTORS.userSessions.revokeConfirmDialog)
    this.revokeConfirmButton = page.locator(SELECTORS.userSessions.revokeConfirmButton)
    this.revokeCancelButton = page.locator(SELECTORS.userSessions.revokeCancelButton)
    this.revokeAllConfirmDialog = page.locator(SELECTORS.userSessions.revokeAllConfirmDialog)
    this.revokeAllConfirmButton = page.locator(SELECTORS.userSessions.revokeAllConfirmButton)
    this.revokeAllCancelButton = page.locator(SELECTORS.userSessions.revokeAllCancelButton)
  }

  async goto(realmId: string = 'admin'): Promise<void> {
    // 通过点击侧边栏菜单导航，避免权限加载的时序问题
    const usersMenuLink = this.page.locator(SELECTORS.sidebar.menuUsers)
    await this.smartClick(usersMenuLink)

    await this.waitForReady()
  }

  async waitForReady(): Promise<void> {
    await expect(this.container).toBeVisible()
    await expect(this.heading).toBeVisible()
    await expect(this.table).toBeVisible()
  }

  async clickAddUser(): Promise<void> {
    await this.smartClick(this.addButton)
    await expect(this.dialog).toBeVisible()
    await expect(this.dialogTitle).toHaveText(/Add User|Create User|New User/i)
  }

  async fillUserForm(userData: Partial<UserData>): Promise<void> {
    if (userData.email) {
      await this.fillField(this.emailInput, userData.email)
    }

    if (userData.password) {
      await this.fillField(this.passwordInput, userData.password)
    }

    if (userData.nickname) {
      await this.fillField(this.nicknameInput, userData.nickname)
    }

    if (userData.name) {
      await this.fillField(this.nameInput, userData.name)
    }

    // Default "User" role checkbox is required by createUserSchema
    const roleCheckbox = this.page.locator(SELECTORS.users.roleCheckbox)
    await expect(roleCheckbox).toBeVisible({ timeout: 10000 })
    const isChecked = await roleCheckbox.isChecked()
    if (!isChecked) {
      await roleCheckbox.check()
    }
  }

  // Captures POST /api/users and fails loudly on 4xx (e.g. "Email already exists"):
  // dialog-hidden/table-visible signals alone can pass with stale data. Returns the
  // created user's id (create flow) or '' (edit flows never fire the POST).
  async submitUserForm(): Promise<string> {
    console.log('[UsersPage] Starting form submission...')

    const dialogVisible = await this.isVisible(this.dialog)
    if (!dialogVisible) {
      throw new Error('Cannot submit form: Dialog is not visible')
    }
    console.log('[UsersPage] Dialog is visible, ready to submit')

    const isDisabled = await this.dialogSubmitButton.isDisabled()
    if (isDisabled) {
      const buttonText = await this.dialogSubmitButton.textContent()
      throw new Error(`Cannot submit form: Submit button is disabled. Button text: "${buttonText}"`)
    }
    console.log('[UsersPage] Submit button is enabled')

    await expect(this.dialogSubmitButton).toBeVisible()
    console.log('[UsersPage] Submit button is visible')

    const createResponsePromise = this.page
      .waitForResponse(
        (response) =>
          /\/api\/users(?:\?|$)/.test(response.url()) &&
          response.request().method() === 'POST',
        { timeout: 8000 }
      )
      .catch(() => null)

    console.log('[UsersPage] Clicking submit button...')
    await this.smartClick(this.dialogSubmitButton)
    console.log('[UsersPage] Submit button clicked')

    const createResponse = await createResponsePromise

    let createdUserId = ''
    if (createResponse) {
      const status = createResponse.status()
      const bodyText = await createResponse.text().catch(() => '<unreadable body>')
      if (status >= 400) {
        throw new Error(
          `Create user API failed: HTTP ${status}. Response body: ${bodyText}`
        )
      }
      try {
        const body = JSON.parse(bodyText)
        createdUserId = body?.id ?? ''
      } catch {
        // Non-JSON body (e.g. edit PUT returns a different shape) — ignore
      }
    }

    try {
      console.log('[UsersPage] Waiting for dialog to close...')
      await expect(this.dialog).toBeHidden({ timeout: 5000 })
      console.log('[UsersPage] Dialog closed successfully')
    } catch (error) {
      const isDialogStillVisible = await this.isVisible(this.dialog)
      const isButtonDisabled = await this.dialogSubmitButton.isDisabled()
      const buttonText = await this.dialogSubmitButton.textContent()

      throw new Error(
        `Failed to submit form: Dialog did not close. ` +
        `Dialog visible: ${isDialogStillVisible}, ` +
        `Submit button disabled: ${isButtonDisabled}, ` +
        `Button text: "${buttonText}". ` +
        `Original error: ${error}`,
        { cause: error },
      )
    }

    console.log('[UsersPage] Waiting for table to refresh...')
    await expect(this.table).toBeVisible()
    console.log('[UsersPage] Table refreshed successfully')

    console.log('[UsersPage] Form submission completed')
    return createdUserId
  }

  async createUser(userData: UserData): Promise<string> {
    await this.clickAddUser()
    await this.fillUserForm(userData)
    return this.submitUserForm()
  }

  // Row-level filter resolves to the <tr> itself; downstream row-relative selectors rely on that
  findUserRow(email: string): Locator {
    return this.table.locator('tr').filter({ hasText: email }).first()
  }

  async userExists(email: string): Promise<boolean> {
    const row = this.findUserRow(email)
    return await this.isVisible(row)
  }

  // Aggregated row actions live in this menu; the content is portaled to body, so items
  // cannot be located relative to the row — open the menu, then suffix-match page-scoped
  // (only one menu open at a time)
  private async openRowActionsMenu(row: Locator): Promise<void> {
    const menuTrigger = row.locator('[data-testid$="-actions-menu"]').first()
    await this.smartClick(menuTrigger)
    await expect(this.page.getByRole('menu').first()).toBeVisible()
  }

  async clickEditUser(email: string): Promise<void> {
    // Fixture loads the table before session-setup helpers create the user via API;
    // reload so the freshly-created row is present (same pattern as clickManageSessions)
    await this.page.reload()
    await this.waitForReady()

    const row = this.findUserRow(email)
    await expect(row).toBeVisible()

    await this.openRowActionsMenu(row)

    // Suffix-match: row.index is unknown to the caller and menu content is portaled
    const editButton = this.page.locator('[data-testid$="-edit-button"]').first()
    await this.smartClick(editButton)

    await expect(this.editDialog).toBeVisible()
    await expect(
      this.editDialog.locator('[data-testid="user-edit-dialog-title"]')
    ).toHaveText(/Edit User|Update User/i)
  }

  // Separate from fillUserForm: edit inputs carry edit-specific testids and the
  // dialog has NO role checkbox
  async fillEditUserForm(data: { nickname?: string }): Promise<void> {
    await expect(this.editDialog).toBeVisible()
    if (data.nickname !== undefined) {
      await this.fillField(
        this.editDialog.locator('[data-testid="user-edit-nickname-input"]'),
        data.nickname
      )
    }
  }

  // Separate from submitUserForm: edit button testid differs and the backend call is
  // PUT /api/users/{userId}. Throws on 4xx/5xx, or when no PUT is observed within 10s
  // (client-side validation kept the form from submitting).
  async submitEditUserForm(): Promise<void> {
    const submitButton = this.editDialog.locator(
      '[data-testid="user-edit-submit-button"]'
    )
    const isDisabled = await submitButton.isDisabled()
    if (isDisabled) {
      const buttonText = await submitButton.textContent()
      throw new Error(
        `Cannot submit edit form: Submit button is disabled. Button text: "${buttonText}"`
      )
    }

    const putResponsePromise = this.page
      .waitForResponse(
        (response) =>
          /\/api\/users\/[^/]+$/.test(response.url()) &&
          response.request().method() === 'PUT',
        { timeout: 10_000 }
      )
      .catch(() => null)

    await this.smartClick(submitButton)

    const putResponse = await putResponsePromise
    if (!putResponse) {
      const dialogStillOpen = await this.isVisible(this.editDialog)
      throw new Error(
        `Edit user form: no PUT /api/users/{userId} response was ` +
          `observed within 10s of clicking submit (dialog still open: ` +
          `${dialogStillOpen} — client-side validation likely rejected the form).`
      )
    }
    const status = putResponse.status()
    if (status >= 400) {
      const bodyText = await putResponse.text().catch(() => '<unreadable body>')
      throw new Error(
        `Edit user API failed: HTTP ${status}. Response body: ${bodyText}`
      )
    }

    await expect(this.editDialog).toBeHidden({ timeout: 5000 })
  }

  async editUser(email: string, updatedData: Partial<UserData>): Promise<void> {
    await this.clickEditUser(email)
    await this.fillUserForm(updatedData)
    await this.submitUserForm()
  }

  async clickDeleteUser(email: string): Promise<void> {
    const row = this.findUserRow(email)
    await expect(row).toBeVisible()

    await this.openRowActionsMenu(row)

    const deleteButton = this.page.locator('[data-testid$="-delete-button"]').first()

    await deleteButton.click()

    const confirmDialog = this.page.locator(SELECTORS.users.deleteDialog)
    await expect(confirmDialog).toBeVisible({ timeout: 5000 })
  }

  async confirmDeleteUser(): Promise<void> {
    const confirmButton = this.page.locator(SELECTORS.users.confirmDeleteButton)
    await this.smartClick(confirmButton)

    const confirmDialog = this.page.locator(SELECTORS.users.deleteDialog)
    await expect(confirmDialog).toBeHidden({ timeout: 5000 })
  }

  async deleteUser(email: string, realmId: string = 'admin'): Promise<void> {
    await this.goto(realmId)

    await this.clickDeleteUser(email)
    await this.confirmDeleteUser()
    await expect(this.findUserRow(email)).toBeHidden({ timeout: 5000 })
  }

  async searchUsers(searchTerm: string): Promise<void> {
    await this.fillField(this.searchInput, searchTerm)

    // Wait for the search API response (handles the search debounce)
    try {
      await this.page.waitForResponse(
        response =>
          response.url().includes('/api/users') &&
          response.request().method() === 'GET' &&
          response.status() === 200,
        { timeout: 5000 }
      )
    } catch {
      // No API request made (e.g. search term too short); the table assertion below still guards
    }

    await expect(this.table).toBeVisible()
  }

  async getUserCount(): Promise<number> {
    await expect(this.table).toBeVisible()
    const rows = this.table.getByRole('row')
    return await rows.count()
  }

  async closeToast(): Promise<void> {
    if (await this.isVisible(this.toast)) {
      const closeButton = this.toast.locator('[data-testid="toast-close-button"], button[aria-label="Close"]')
      await this.smartClick(closeButton)
    }
  }

  // Alias for clickAddUser() — for test compatibility
  async clickAddUserButton(): Promise<void> {
    await this.clickAddUser()
  }

  async isCreateDialogVisible(): Promise<boolean> {
    return await this.isVisible(this.dialog)
  }

  async clickResetPassword(email: string): Promise<void> {
    const row = this.findUserRow(email)
    await expect(row).toBeVisible()

    await this.openRowActionsMenu(row)

    const resetButton = this.page.locator('[data-testid$="-reset-password-button"]').first()
    await this.smartClick(resetButton)

    await expect(this.resetPasswordConfirmDialog).toBeVisible()
  }

  async confirmResetPassword(): Promise<void> {
    await this.smartClick(this.resetPasswordConfirmButton)
    await expect(this.resetPasswordConfirmDialog).toBeHidden({ timeout: 5000 })
  }

  async waitForResetPasswordResult(): Promise<string> {
    await expect(this.resetPasswordResultDialog).toBeVisible({ timeout: 10000 })
    await expect(this.resetPasswordNewPasswordText).toBeVisible()
    const password = await this.resetPasswordNewPasswordText.textContent()
    if (!password) {
      throw new Error('New password text is empty in reset password result dialog')
    }
    return password.trim()
  }

  async copyPassword(): Promise<void> {
    await this.smartClick(this.resetPasswordCopyButton)
  }

  async closeResetPasswordResult(): Promise<void> {
    const closeButton = this.resetPasswordResultDialog.getByRole('button', { name: 'Close', exact: true }).first()
    await this.smartClick(closeButton)
    await expect(this.resetPasswordResultDialog).toBeHidden({ timeout: 5000 })
  }

  async resetUserPassword(email: string): Promise<string> {
    await this.clickResetPassword(email)
    await this.confirmResetPassword()
    return await this.waitForResetPasswordResult()
  }

  // US-RA-020

  async clickManageSessions(email: string): Promise<void> {
    // Fixture navigates at test start but session-setup helpers create the user via API
    // after that; reload so the freshly-created row is present before searching
    await this.page.reload()
    await this.waitForReady()

    const row = this.findUserRow(email)
    await expect(row).toBeVisible()

    await this.openRowActionsMenu(row)

    const sessionsButton = this.page
      .locator('[data-testid$="-sessions-button"]')
      .first()
    await this.smartClick(sessionsButton)

    await expect(this.sessionsDialog).toBeVisible()
  }

  async expectSessionsDialogOpen(): Promise<void> {
    await expect(this.sessionsDialog).toBeVisible()
  }

  async closeSessionsDialog(): Promise<void> {
    const closeButton = this.sessionsDialog
      .getByRole('button', { name: /close/i })
      .first()
    await this.smartClick(closeButton)
    await expect(this.sessionsDialog).toBeHidden({ timeout: 5000 })
  }

  // One revoke button per non-empty session row — locale-independent count
  async getSessionRowCount(): Promise<number> {
    return await this.sessionsDialog
      .locator(
        '[data-testid^="user-sessions-table-"][data-testid$="-revoke-button"]'
      )
      .count()
  }

  async revokeSessionByIndex(index: number): Promise<void> {
    const revokeButton = this.page.locator(
      SELECTORS.userSessions.revokeRowButton(index)
    )
    await this.smartClick(revokeButton)
    await expect(this.revokeConfirmDialog).toBeVisible({ timeout: 5000 })

    await this.smartClick(this.revokeConfirmButton)
    await expect(this.revokeConfirmDialog).toBeHidden({ timeout: 5000 })
  }

  async revokeAllSessions(): Promise<void> {
    await this.smartClick(this.sessionsRevokeAllButton)
    await expect(this.revokeAllConfirmDialog).toBeVisible({ timeout: 5000 })

    await this.smartClick(this.revokeAllConfirmButton)
    await expect(this.revokeAllConfirmDialog).toBeHidden({ timeout: 5000 })
  }

  // Revoke-all renders only when the session list is non-empty, so count 0 is the
  // stable locale-independent empty-state proof (no dedicated empty-state testid)
  async expectRevokeAllButtonAbsent(): Promise<void> {
    await expect(this.sessionsRevokeAllButton).toHaveCount(0)
  }

  // US-UA-002: custom attributes section in the edit dialog; value-editor prefix is
  // user-attribute- (profile self-service uses my-attribute-)
  private static readonly ATTRIBUTE_PREFIX = 'user-attribute-'

  private attributeField(kind: 'input' | 'select' | 'error', name: string): Locator {
    return this.editDialog.locator(
      SELECTORS.userAttributes.attributeField(UsersPage.ATTRIBUTE_PREFIX, name, kind)
    )
  }

  // user-attributes-section renders only when the realm has >=1 declared attribute —
  // seed one first
  async openEditUserAttributes(email: string): Promise<void> {
    await this.clickEditUser(email)
    await expect(
      this.editDialog.locator(SELECTORS.userAttributes.section)
    ).toBeVisible({ timeout: 10000 })
  }

  // Enum attributes render as selects and cannot be filled as text (use countUserAttributeOptions)
  async fillUserAttributeText(name: string, value: string): Promise<void> {
    await this.fillField(this.attributeField('input', name), value)
  }

  async countUserAttributeOptions(name: string): Promise<number> {
    await this.smartClick(this.attributeField('select', name))
    const listbox = this.page.locator('[data-slot="select-content"]')
    await expect(listbox).toBeVisible({ timeout: 3000 })
    const count = await listbox.locator('[data-slot="select-item"]').count()
    await this.page.keyboard.press('Escape')
    await expect(listbox).toBeHidden({ timeout: 3000 })
    return count
  }

  // Row index equals the number of already-rendered rows (values.length before this call)
  async addUserAttributeValueRow(name: string, value: string): Promise<void> {
    const prefix = UsersPage.ATTRIBUTE_PREFIX
    await this.smartClick(this.editDialog.locator(SELECTORS.userAttributes.attributeAddRow(prefix, name)))
    const existingRows = await this.editDialog
      .locator(`[data-testid^="${prefix}${name}-value-"]`)
      .count()
    const newIndex = existingRows - 1
    if (newIndex < 0) {
      throw new Error(`[UsersPage] no value row rendered for "${name}" after add-row click`)
    }
    await this.fillField(
      this.editDialog.locator(SELECTORS.userAttributes.attributeValueRow(prefix, name, newIndex)),
      value
    )
  }

  userAttributeError(name: string): Locator {
    return this.attributeField('error', name)
  }

  userAttributeValueRow(name: string, index: number): Locator {
    return this.editDialog.locator(
      SELECTORS.userAttributes.attributeValueRow(UsersPage.ATTRIBUTE_PREFIX, name, index)
    )
  }

  async getUserAttributeInputValue(name: string): Promise<string> {
    return this.attributeField('input', name).inputValue()
  }

  // No wait for the base-info PUT: the attribute-rejection flow expects the attributes
  // PUT to answer 400 and the base-info PUT to never fire — submitEditUserForm would
  // misread that as a validation stall. Caller owns the response waits and assertions.
  async clickEditUserSubmit(): Promise<void> {
    const submitButton = this.editDialog.locator('[data-testid="user-edit-submit-button"]')
    await this.smartClick(submitButton)
  }
}
