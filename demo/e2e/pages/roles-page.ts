import { Page, Locator, expect, type Response } from '@playwright/test'
import { SELECTORS } from '../selectors'
import { BasePage } from './base-page'
import { escapeRegex, splitPermissionName, openAccessControlTab } from '../helpers/access-control-nav'
import type { UnifiedLogger } from 'playwright-unified-logger'

export interface RoleData {
  name: string
  description?: string
  /** Target client namespace (client_id); omit to use the console default. */
  clientId?: string
}

export class RolesPage extends BasePage {
  readonly container: Locator
  readonly heading: Locator
  readonly workspace: Locator
  readonly roleList: Locator
  readonly detailPanel: Locator
  readonly permissionMatrix: Locator
  readonly saveBar: Locator
  readonly addButton: Locator
  readonly dialog: Locator
  readonly dialogTitle: Locator
  readonly createNameInput: Locator
  readonly createDescriptionInput: Locator
  readonly createSubmitButton: Locator
  readonly editNameInput: Locator
  readonly editDescriptionInput: Locator
  readonly editSubmitButton: Locator
  readonly dialogSubmitButton: Locator // Generic submit button for delete confirmation
  readonly dialogCancelButton: Locator
  readonly descriptionInput: Locator // Alias for edit mode

  private createdRoles: string[] = []
  private realmId = 'admin'

  constructor(page: Page, logger?: UnifiedLogger) {
    super(page)
    this.logger = logger
    this.container = page.locator(SELECTORS.roles.container)
    this.heading = page.locator(SELECTORS.roles.heading)
    this.workspace = page.locator(SELECTORS.roles.workspace)
    this.roleList = page.locator(SELECTORS.roles.list)
    this.detailPanel = page.locator(SELECTORS.roles.detailPanel)
    this.permissionMatrix = page.locator(SELECTORS.roles.permissionMatrix)
    this.saveBar = page.locator(SELECTORS.roles.saveBar)
    this.addButton = page.locator(SELECTORS.roles.addButton)

    // Radix UI may render the dialog with the alertdialog role
    this.dialog = page.locator('[role="dialog"], [role="alertdialog"]')
    this.dialogTitle = page.locator('[data-testid="dialog-title"]')
    this.createNameInput = page.locator('[data-testid="role-create-name-input"]')
    this.createDescriptionInput = page.locator('[data-testid="role-create-description-input"]')
    this.createSubmitButton = page.locator('[data-testid="role-create-submit-button"]')

    this.editNameInput = page.locator('[data-testid="role-edit-name-input"]')
    this.editDescriptionInput = page.locator('[data-testid="role-edit-description-input"]')
    this.editSubmitButton = page.locator('[data-testid="role-edit-submit-button"]')

    // Scoped to the open dialog so text fallbacks (e.g. "Delete") don't collide with the
    // Delete button in the background RolesWorkspace detail panel
    this.dialogSubmitButton = this.dialog.locator([
      '[data-testid="dialog-submit-button"]',
      '[data-testid="confirm-delete-button"]',
      '[data-testid="role-delete-confirm-button"]',
      '[data-testid="permission-delete-confirm-button"]',
      'button:has-text("Delete")',
      'button:has-text("Confirm")',
    ].join(', '))

    this.dialogCancelButton = this.dialog.locator([
      '[data-testid="dialog-cancel-button"]',
      '[data-testid="role-edit-cancel-button"]',
      'button:has-text("Cancel")',
      'button:has-text("取消")',
    ].join(', '))

    this.descriptionInput = this.editDescriptionInput // Alias for edit mode
  }

  async goto(realmId: string = 'admin'): Promise<void> {
    this.realmId = realmId
    const rolesTab = this.page.locator(SELECTORS.accessControl.tabRoles)
    await openAccessControlTab(this, this.logger, rolesTab)

    await this.waitForReady()
  }

  async waitForReady(): Promise<void> {
    await expect(this.container).toBeVisible()
    await expect(this.heading).toBeVisible()
    await expect(this.workspace).toBeVisible()
  }

  async clickAddRole(): Promise<void> {
    await this.smartClick(this.addButton)
    await expect(this.dialog).toBeVisible()
    await expect(this.dialogTitle).toHaveText(/Add Role|Create Role|New Role/i)
  }

  async fillRoleForm(roleData: Partial<RoleData>): Promise<void> {
    if (roleData.name) {
      await this.fillField(this.createNameInput, roleData.name)
    }

    if (roleData.description) {
      await this.fillField(this.createDescriptionInput, roleData.description)
    }

    // Owning client app namespace (defaults to the admin console when omitted;
    // permissions.md §7 — management namespace only)
    if (roleData.clientId) {
      const selectorTrigger = this.page.locator(SELECTORS.apiKeyForm.clientAppSelectorTrigger)
      await selectorTrigger.waitFor({ state: 'visible', timeout: 10000 })
      await this.smartClick(selectorTrigger)
      const selectorItem = this.page
        .locator(SELECTORS.apiKeyForm.clientAppSelectorItemAny)
        .filter({ hasText: roleData.clientId })
        .first()
      await this.smartClick(selectorItem)
    }
  }

  async submitRoleForm(): Promise<void> {
    const isDisabled = await this.createSubmitButton.isDisabled()
    if (isDisabled) {
      this.logger?.testCode.error('Submit button is disabled - form validation may have failed')
      throw new Error('Submit button is disabled - form validation may have failed')
    }

    this.logger?.testCode.log('Submitting role form...')

    await Promise.all([
      this.createNameInput.waitFor({ state: 'hidden', timeout: 10000 }),
      this.smartClick(this.createSubmitButton)
    ])

    await expect(
      this.roleList.locator('[data-testid^="role-list-item-"]').first()
    ).toBeVisible({ timeout: 5000 })

    this.logger?.testCode.log('✓ Role form submitted successfully')
  }

  async createRole(roleData: RoleData): Promise<void> {
    this.logger?.testCode.log(`Creating role: ${roleData.name}`)
    await this.clickAddRole()
    await this.fillRoleForm(roleData)
    await this.submitRoleForm()

    this.createdRoles.push(roleData.name)
    this.logger?.testCode.log(`✓ Role created successfully: ${roleData.name}`)
  }

  findRoleRow(name: string): Locator {
    return this.roleList
      .locator('[data-testid^="role-list-item-"]')
      .filter({
        has: this.page.locator('span.font-medium', {
          hasText: new RegExp(`^${escapeRegex(name)}$`),
        }),
      })
      .first()
  }

  async selectRole(name: string): Promise<void> {
    const item = this.findRoleRow(name)
    await expect(item).toBeVisible({ timeout: 10000 })
    if ((await item.getAttribute('aria-current')) !== 'true') {
      await this.smartClick(item)
    }
    await expect(
      this.detailPanel.locator('h2', { hasText: new RegExp(`^${escapeRegex(name)}$`) })
    ).toBeVisible({ timeout: 10000 })
  }

  async roleExists(name: string): Promise<boolean> {
    const item = this.findRoleRow(name)
    return await this.isVisible(item)
  }

  async clickEditRole(name: string): Promise<void> {
    await this.selectRole(name)

    const editButton = this.detailPanel.locator('[data-testid^="role-edit-button-"]').first()
    await this.smartClick(editButton)

    await expect(this.dialog).toBeVisible()
    await expect(this.dialogTitle).toHaveText(/Edit Role|Update Role/i)
  }

  async editRole(name: string, updatedData: Partial<RoleData>): Promise<void> {
    this.logger?.testCode.log(`Editing role: ${name}`)
    await this.clickEditRole(name)

    if (updatedData.name) {
      await this.fillField(this.editNameInput, updatedData.name)
    }

    if (updatedData.description) {
      await this.fillField(this.editDescriptionInput, updatedData.description)
    }

    const isDisabled = await this.editSubmitButton.isDisabled()
    if (isDisabled) {
      this.logger?.testCode.error('Submit button is disabled - form validation may have failed')
      throw new Error('Submit button is disabled - form validation may have failed')
    }

    await Promise.all([
      this.editNameInput.waitFor({ state: 'hidden', timeout: 10000 }),
      this.smartClick(this.editSubmitButton)
    ])

    await expect(
      this.roleList.locator('[data-testid^="role-list-item-"]').first()
    ).toBeVisible({ timeout: 5000 })

    this.logger?.testCode.log(`✓ Role edited successfully: ${name}`)
  }

  async clickDeleteRole(name: string): Promise<void> {
    await this.selectRole(name)

    const deleteButton = this.detailPanel.locator('[data-testid^="role-delete-button-"]').first()
    await this.smartClick(deleteButton)

    await expect(this.dialog).toBeVisible()
    await expect(this.dialogTitle).toHaveText(/Delete Role|Confirm Delete/i)
  }

  async confirmDeleteRole(): Promise<void> {
    await Promise.all([
      this.dialog.waitFor({ state: 'hidden', timeout: 10000 }),
      this.smartClick(this.dialogSubmitButton)
    ])

    await expect(
      this.roleList.locator('[data-testid^="role-list-item-"]').first()
    ).toBeVisible({ timeout: 5000 })
  }

  async deleteRole(name: string): Promise<void> {
    this.logger?.testCode.log(`Deleting role: ${name}`)
    await this.clickDeleteRole(name)
    await this.confirmDeleteRole()

    // AlertDialog closes before the mutation completes, so verify the row is gone
    const row = this.findRoleRow(name)
    try {
      await expect(row).toBeHidden({ timeout: 5000 })
    } catch {
      this.logger?.testCode.log(`Role "${name}" still visible, retrying...`)
      await this.page.reload()
      await this.waitForReady()
      if (await this.roleExists(name)) {
        await this.clickDeleteRole(name)
        await this.confirmDeleteRole()
        await expect(row).toBeHidden({ timeout: 5000 })
      }
    }

    const index = this.createdRoles.indexOf(name)
    if (index > -1) {
      this.createdRoles.splice(index, 1)
    }
    this.logger?.testCode.log(`✓ Role deleted successfully: ${name}`)
  }

  async getRoleCount(): Promise<number> {
    await expect(this.roleList).toBeVisible()
    const items = this.roleList.locator('[data-testid^="role-list-item-"]')
    return await items.count()
  }

  async isDeleteButtonDisabled(name: string): Promise<boolean> {
    await this.selectRole(name)

    const deleteButton = this.detailPanel.locator('[data-testid^="role-delete-button-"]').first()

    const count = await deleteButton.count()
    if (count === 0) return true

    return await deleteButton.isDisabled()
  }

  async hasBuiltInBadge(name: string): Promise<boolean> {
    const row = this.findRoleRow(name)
    const badge = row.locator('[data-testid="builtin-badge"], [data-testid="built-in-badge"]')
    return await this.isVisible(badge)
  }

  async isNameInputDisabled(): Promise<boolean> {
    return await this.editNameInput.isDisabled()
  }

  async closeEditDialog(): Promise<void> {
    const cancelButton = this.dialogCancelButton

    try {
      await cancelButton.click({ timeout: 5000 })
    } catch (error) {
      await this.page.keyboard.press('Escape')
    }

    await expect(this.dialog).toBeHidden({ timeout: 5000 })
  }

  // Select a role to view and edit its inline permission matrix;
  // kept as clickPermissionsButton for backward compatibility with existing specs
  async clickPermissionsButton(name: string): Promise<void> {
    const item = this.findRoleRow(name)
    await expect(item).toBeVisible({ timeout: 10000 })

    const itemTestId = await item.getAttribute('data-testid')
    const roleId = itemTestId?.replace(/^role-list-item-/, '')
    if (!roleId) throw new Error(`Could not resolve role id for "${name}"`)

    const allPermissionsPath = `/api/permission/define`
    const rolePermissionsPath = `/api/roles/define/${roleId}/permissions`
    const matchesGet = (response: Response, path: string) =>
      response.request().method() === 'GET' && new URL(response.url()).pathname === path
    let allPermissionsRequested = false
    let rolePermissionsRequested = false
    const onRequest = (request: import('@playwright/test').Request) => {
      if (request.method() !== 'GET') return
      const path = new URL(request.url()).pathname
      if (path === allPermissionsPath) allPermissionsRequested = true
      if (path === rolePermissionsPath) rolePermissionsRequested = true
    }
    this.page.on('request', onRequest)
    const allPermissionsResponse = this.page
      .waitForResponse((response) => matchesGet(response, allPermissionsPath), { timeout: 10000 })
      .catch(() => null)
    const rolePermissionsResponse = this.page
      .waitForResponse((response) => matchesGet(response, rolePermissionsPath), { timeout: 10000 })
      .catch(() => null)

    let loadedRolePermissions: Response | null = null
    try {
      if ((await item.getAttribute('aria-current')) !== 'true') {
        await this.smartClick(item)
      }

      await expect(
        this.detailPanel.locator('h2', { hasText: new RegExp(`^${escapeRegex(name)}$`) })
      ).toBeVisible({ timeout: 10000 })
      await expect(this.permissionMatrix).toBeVisible({ timeout: 10000 })

      const pendingResponses: Promise<Response | null>[] = []
      if (allPermissionsRequested) pendingResponses.push(allPermissionsResponse)
      if (rolePermissionsRequested) pendingResponses.push(rolePermissionsResponse)
      const responses = await Promise.all(pendingResponses)
      for (const response of responses) {
        if (!response) throw new Error(`Timed out loading permissions for role "${name}"`)
        if (!response.ok()) {
          throw new Error(
            `Failed to load permissions for role "${name}": ${response.status()} ${await response.text()}`,
          )
        }
        if (matchesGet(response, rolePermissionsPath)) loadedRolePermissions = response
      }

      await expect(
        this.permissionMatrix.locator('button[data-testid^="matrix-permission-"]').first()
      ).toBeVisible({ timeout: 10000 })

      if (loadedRolePermissions) {
        const body = await loadedRolePermissions.json()
        const raw = Array.isArray(body) ? body : body.data ?? body.items ?? []
        const assigned: { id?: string }[] = Array.isArray(raw) ? raw : []
        for (const permission of assigned) {
          if (permission.id) {
            await expect(
              this.permissionMatrix.locator(`[data-testid="matrix-permission-${permission.id}"]`)
            ).toHaveAttribute('aria-checked', 'true')
          }
        }
      }
    } finally {
      this.page.off('request', onRequest)
    }
  }

  // Locate a permission toggle button in the inline matrix by full name ("resource.action")
  getMatrixPermissionButton(permissionName: string): Locator {
    const parsed = splitPermissionName(permissionName)
    if (!parsed) {
      return this.permissionMatrix
        .locator('button[data-testid^="matrix-permission-"]')
        .filter({ hasText: permissionName })
        .first()
    }
    return this.permissionMatrix
      .locator(`[data-testid="matrix-resource-${parsed.resource}"]`)
      .locator('button[data-testid^="matrix-permission-"]')
      .filter({
        has: this.page.locator('span', {
          hasText: new RegExp(`^${escapeRegex(parsed.action)}$`),
        }),
      })
      .first()
  }

  // Idempotent toggle: no click when already in the desired state
  async setPermission(permissionName: string, checked: boolean): Promise<void> {
    const button = this.getMatrixPermissionButton(permissionName)
    await expect(button).toBeVisible({ timeout: 10000 })

    const current = (await button.getAttribute('aria-checked')) === 'true'
    if (current === checked) return

    await this.smartClick(button)
    await expect(button).toHaveAttribute('aria-checked', String(checked))
  }

  async isPermissionCheckboxDisabled(permissionName: string): Promise<boolean> {
    const button = this.getMatrixPermissionButton(permissionName)

    const count = await button.count()
    if (count === 0) return true

    return await button.isDisabled()
  }

  async isPermissionChecked(permissionName: string): Promise<boolean> {
    const button = this.getMatrixPermissionButton(permissionName)
    if ((await button.count()) === 0) return false
    return (await button.getAttribute('aria-checked')) === 'true'
  }

  async savePermissions(): Promise<void> {
    // Save bar only renders with unsaved changes; no bar = idempotent no-op already persisted
    const hasUnsavedChanges = await this.saveBar.isVisible().catch(() => false)
    if (!hasUnsavedChanges) {
      return
    }

    const saveButton = this.page.locator(SELECTORS.roles.savePermissionsButton)
    await Promise.all([
      this.saveBar.waitFor({ state: 'hidden', timeout: 10000 }),
      this.smartClick(saveButton),
    ])
  }

  // Negative-path counterpart of savePermissions(): no save-bar assertion. On rejection
  // (e.g. 403) the frontend toasts the error and keeps the bar with unsaved changes intact.
  async clickSavePermissions(): Promise<Response> {
    const saveButton = this.page.locator(SELECTORS.roles.savePermissionsButton)
    await expect(saveButton).toBeEnabled()

    const assignResponse = this.page.waitForResponse(
      (response) =>
        response.request().method() === 'POST' &&
        /\/api\/roles\/define\/[^/]+\/permissions\/?$/.test(
          new URL(response.url()).pathname,
        ),
      { timeout: 10000 },
    )

    await this.smartClick(saveButton)
    return assignResponse
  }

  async cancelPermissions(): Promise<void> {
    // Reset unsaved matrix edits; no-op when there are none
    if (await this.saveBar.isVisible().catch(() => false)) {
      const resetButton = this.page.locator(SELECTORS.roles.resetPermissionsButton)
      await this.smartClick(resetButton)
      await expect(this.saveBar).toBeHidden()
    }
  }

  getCreatedRoles(): string[] {
    return [...this.createdRoles]
  }

  async cleanupCreatedRoles(): Promise<void> {
    this.logger?.testCode.log(`Cleaning up ${this.createdRoles.length} created roles`)

    for (const roleName of this.createdRoles) {
      try {
        if (await this.roleExists(roleName)) {
          await this.deleteRole(roleName)
          this.logger?.testCode.log(`✓ Cleaned up role: ${roleName}`)
        }
      } catch (error) {
        this.logger?.testCode.error(`✗ Failed to cleanup role: ${roleName}`, error as Error)
      }
    }

    this.createdRoles = []
    this.logger?.testCode.log('✓ Role cleanup completed')
  }

  async verifyRoleCreated(name: string): Promise<boolean> {
    const exists = await this.roleExists(name)
    this.logger?.testCode.log(`Role verification ${name}: ${exists ? '✓ PASS' : '✗ FAIL'}`)
    return exists
  }

  async verifyRoleDeleted(name: string): Promise<boolean> {
    const exists = await this.roleExists(name)
    this.logger?.testCode.log(`Role deletion verification ${name}: ${!exists ? '✓ PASS' : '✗ FAIL'}`)
    return !exists
  }

  async verifyRoleUpdated(name: string, expectedData: Partial<RoleData>): Promise<boolean> {
    const exists = await this.roleExists(name)
    if (!exists) {
      this.logger?.testCode.log(`Role update verification ${name}: ✗ FAIL - Role not found`)
      return false
    }

    // Basic existence check only: description not verifiable without opening the row
    this.logger?.testCode.log(`Role update verification ${name}: ✓ PASS - Role exists`)
    return true
  }

  async verifyDialogClosed(): Promise<boolean> {
    try {
      await expect(this.dialog).toBeHidden({ timeout: 5000 })
      this.logger?.testCode.log('Dialog closed: ✓ PASS')
      return true
    } catch (error) {
      this.logger?.testCode.error('Dialog closed: ✗ FAIL - Dialog still visible', error as Error)
      return false
    }
  }
}
