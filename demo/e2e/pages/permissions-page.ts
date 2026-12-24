import { Page, Locator, expect } from '@playwright/test'
import { SELECTORS } from '../selectors'
import { BasePage } from './base-page'
import { escapeRegex, splitPermissionName, openAccessControlTab } from '../helpers/access-control-nav'
import type { UnifiedLogger } from 'playwright-unified-logger'

// Permission name follows the "resource.action" format (e.g. "users.view")
export interface PermissionData {
  name: string
  description?: string
}

export class PermissionsPage extends BasePage {
  readonly container: Locator
  readonly heading: Locator
  readonly table: Locator
  readonly createButton: Locator
  readonly dialog: Locator
  readonly dialogTitle: Locator
  readonly createResourceInput: Locator
  readonly createActionInput: Locator
  readonly createDescriptionInput: Locator
  readonly createSubmitButton: Locator
  readonly editResourceInput: Locator
  readonly editActionInput: Locator
  readonly editDescriptionInput: Locator
  readonly editSubmitButton: Locator
  readonly dialogCancelButton: Locator
  readonly descriptionInput: Locator // Alias for edit mode

  private createdPermissions: string[] = []

  constructor(page: Page, logger?: UnifiedLogger) {
    super(page)
    this.logger = logger
    this.container = page.locator('[data-testid="permissions-page"]')
    this.heading = page.locator('[data-testid="permissions-heading"]')
    this.table = page.locator('[data-testid="permissions-table"]')
    this.createButton = page.locator('[data-testid="permission-create-button"]')

    // Radix UI may render the dialog with the alertdialog role
    this.dialog = page.locator('[role="dialog"], [role="alertdialog"]')
    this.dialogTitle = page.locator('[data-testid="dialog-title"]')
    this.createResourceInput = page.locator('[data-testid="permission-create-resource-input"]')
    this.createActionInput = page.locator('[data-testid="permission-create-action-input"]')
    this.createDescriptionInput = page.locator('[data-testid="permission-create-description-input"]')
    this.createSubmitButton = page.locator('[data-testid="permission-create-submit-button"]')

    this.editResourceInput = page.locator('[data-testid="permission-edit-resource-input"]')
    this.editActionInput = page.locator('[data-testid="permission-edit-action-input"]')
    this.editDescriptionInput = page.locator('[data-testid="permission-edit-description-input"]')
    this.editSubmitButton = page.locator('[data-testid="permission-edit-submit-button"]')

    // Multiple fallbacks for different dialog implementations
    this.dialogCancelButton = page.locator([
      '[data-testid="dialog-cancel-button"]',
      '[data-testid="permission-edit-cancel-button"]',
      'button:has-text("Cancel")',
      'button:has-text("取消")',
    ].join(', '))

    this.descriptionInput = this.editDescriptionInput // Alias for edit mode
  }

  async goto(realmId: string = 'admin'): Promise<void> {
    // 侧边栏入口默认落在 Roles Tab，导航并切换到 Permissions Tab
    const permissionsTab = this.page.locator(SELECTORS.accessControl.tabPermissions)
    await openAccessControlTab(this, this.logger, permissionsTab)

    await this.waitForReady()
  }

  async waitForReady(): Promise<void> {
    await expect(this.container).toBeVisible()
    await expect(this.heading).toBeVisible()
    await expect(this.table).toBeVisible()
  }

  async clickCreatePermission(): Promise<void> {
    await this.smartClick(this.createButton)
    await expect(this.dialog).toBeVisible()
    await expect(this.dialogTitle).toHaveText(/Create Permission|Add Permission|New Permission/i)
  }

  // Dialog splits the name into resource/action inputs; public API still takes the full name
  async fillPermissionForm(permissionData: PermissionData): Promise<void> {
    const [resource, action] = permissionData.name.split('.')
    if (!resource || !action) {
      throw new Error(
        `Invalid permission name "${permissionData.name}" — expected "resource.action" format`
      )
    }
    await this.fillField(this.createResourceInput, resource)
    await this.fillField(this.createActionInput, action)

    if (permissionData.description) {
      await this.fillField(this.createDescriptionInput, permissionData.description)
    }
  }

  async submitPermissionForm(): Promise<void> {
    const isDisabled = await this.createSubmitButton.isDisabled()
    if (isDisabled) {
      const resourceValue = await this.createResourceInput.inputValue()
      const actionValue = await this.createActionInput.inputValue()
      this.logger?.testCode.error(
        `Submit button disabled. Resource input: "${resourceValue}", action input: "${actionValue}"`
      )
      throw new Error('Submit button is disabled - form validation may have failed')
    }

    this.logger?.testCode.log('Submitting permission form...')

    await Promise.all([
      this.createResourceInput.waitFor({ state: 'hidden', timeout: 10000 }),
      this.smartClick(this.createSubmitButton)
    ])

    // getByRole('row') matches header rows too, so filter for content
    const dataRows = this.table.getByRole('row').filter({ hasText: /.+/ })
    await expect(dataRows.first()).toBeVisible({ timeout: 5000 })

    this.logger?.testCode.log('✓ Permission form submitted successfully')
  }

  async createPermission(permissionData: PermissionData): Promise<void> {
    this.logger?.testCode.log(`Creating permission: ${permissionData.name}`)
    await this.clickCreatePermission()
    await this.fillPermissionForm(permissionData)
    await this.submitPermissionForm()

    this.createdPermissions.push(permissionData.name)
    this.logger?.testCode.log(`✓ Permission created successfully: ${permissionData.name}`)
  }

  findPermissionRow(name: string): Locator {
    const parsed = splitPermissionName(name)
    if (!parsed) {
      return this.table.locator(`tr:has-text("${name}")`).first()
    }
    const resourceRow = this.table.locator(
      `[data-testid="permission-resource-row-${parsed.resource}"]`
    )
    return resourceRow
      .locator('[data-testid^="permission-chip-"]')
      .filter({
        has: this.page.locator('span.font-mono', {
          hasText: new RegExp(`^${escapeRegex(parsed.action)}$`),
        }),
      })
      .first()
  }

  async permissionExists(name: string): Promise<boolean> {
    const row = this.findPermissionRow(name)
    return await this.isVisible(row)
  }

  async clickEditPermission(name: string): Promise<void> {
    const row = this.findPermissionRow(name)
    await expect(row).toBeVisible()

    const editButton = row.locator('[data-testid^="permission-edit-button-"]').first()
    await this.smartClick(editButton)

    await expect(this.dialog).toBeVisible()
    await expect(this.dialogTitle).toHaveText(/Edit Permission|Update Permission/i)
  }

  async editPermission(name: string, updatedData: Partial<PermissionData>): Promise<void> {
    this.logger?.testCode.log(`Editing permission: ${name}`)
    await this.clickEditPermission(name)

    // Only description can be edited for existing permissions (name is disabled for built-in)
    if (updatedData.description) {
      await this.fillField(this.editDescriptionInput, updatedData.description)
    }

    await Promise.all([
      this.editResourceInput.waitFor({ state: 'hidden', timeout: 10000 }),
      this.smartClick(this.editSubmitButton)
    ])

    const dataRows = this.table.getByRole('row').filter({ hasText: /.+/ })
    await expect(dataRows.first()).toBeVisible({ timeout: 5000 })

    this.logger?.testCode.log(`✓ Permission edited successfully: ${name}`)
  }

  async clickDeletePermission(name: string): Promise<void> {
    const row = this.findPermissionRow(name)
    await expect(row).toBeVisible()

    const deleteButton = row.locator('[data-testid^="permission-delete-button-"]').first()
    await this.smartClick(deleteButton)

    await expect(this.dialog).toBeVisible()
    await expect(this.dialogTitle).toHaveText(/Delete Permission|Confirm Delete/i)
  }

  async confirmDeletePermission(): Promise<void> {
    const confirmButton = this.page.locator([
      '[data-testid="dialog-submit-button"]',
      '[data-testid="confirm-delete-button"]',
      '[data-testid="permission-delete-confirm-button"]',
      'button:has-text("Delete")',
    ].join(', '))

    await Promise.all([
      this.dialog.waitFor({ state: 'hidden', timeout: 10000 }),
      this.smartClick(confirmButton)
    ])

    const dataRows = this.table.getByRole('row').filter({ hasText: /.+/ })
    await expect(dataRows.first()).toBeVisible({ timeout: 5000 })
  }

  async deletePermission(name: string): Promise<void> {
    this.logger?.testCode.log(`Deleting permission: ${name}`)
    await this.clickDeletePermission(name)
    await this.confirmDeletePermission()

    // AlertDialog closes before the mutation completes, so verify the row is gone
    const row = this.findPermissionRow(name)
    try {
      await expect(row).toBeHidden({ timeout: 5000 })
    } catch {
      this.logger?.testCode.log(`Permission "${name}" still visible, retrying...`)
      await this.page.reload()
      await this.waitForReady()
      if (await this.permissionExists(name)) {
        await this.clickDeletePermission(name)
        await this.confirmDeletePermission()
        await expect(row).toBeHidden({ timeout: 5000 })
      }
    }

    const index = this.createdPermissions.indexOf(name)
    if (index > -1) {
      this.createdPermissions.splice(index, 1)
    }
    this.logger?.testCode.log(`✓ Permission deleted successfully: ${name}`)
  }

  async isDeleteButtonDisabled(name: string): Promise<boolean> {
    const row = this.findPermissionRow(name)
    await expect(row).toBeVisible()

    const deleteButton = row.locator([
      '[data-testid^="permission-delete-button-"]',
      '[data-testid="delete-button"]',
      'button:has-text("Delete")',
    ].join(', ')).first()

    const count = await deleteButton.count()
    if (count === 0) return true

    return await deleteButton.isDisabled()
  }

  async isEditButtonDisabled(name: string): Promise<boolean> {
    const row = this.findPermissionRow(name)
    await expect(row).toBeVisible()

    const editButton = row.locator([
      '[data-testid^="permission-edit-button-"]',
      '[data-testid="edit-button"]',
      'button:has-text("Edit")',
    ].join(', ')).first()

    const count = await editButton.count()
    if (count === 0) return true

    return await editButton.isDisabled()
  }

  // Resource-grouped layout: a Built-in badge renders in the resource cell when all
  // permissions under it are built-in, and inside each chip's tooltip for mixed resources
  async hasBuiltInBadge(name: string): Promise<boolean> {
    const chip = this.findPermissionRow(name)
    if (!(await this.isVisible(chip))) return false

    const parsed = splitPermissionName(name)
    if (parsed) {
      const resourceRow = this.table.locator(
        `[data-testid="permission-resource-row-${parsed.resource}"]`
      )
      const rowBadge = resourceRow.locator(
        '[data-testid="builtin-badge"], [data-testid="built-in-badge"]'
      )
      if (await this.isVisible(rowBadge)) return true
    }

    await chip.hover()
    const tooltipBadge = this.page
      .locator('[data-slot="tooltip-content"], [role="tooltip"]')
      .locator('[data-testid="builtin-badge"], [data-testid="built-in-badge"]')
      .first()
    try {
      await tooltipBadge.waitFor({ state: 'visible', timeout: 2000 })
      return true
    } catch {
      return false
    }
  }

  async getPermissionCount(): Promise<number> {
    await expect(this.table).toBeVisible()
    const chips = this.table.locator('[data-testid^="permission-chip-"]')
    return await chips.count()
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

  getCreatedPermissions(): string[] {
    return [...this.createdPermissions]
  }

  async cleanupCreatedPermissions(): Promise<void> {
    this.logger?.testCode.log(`Cleaning up ${this.createdPermissions.length} created permissions`)

    for (const permissionName of this.createdPermissions) {
      try {
        if (await this.permissionExists(permissionName)) {
          await this.deletePermission(permissionName)
          this.logger?.testCode.log(`✓ Cleaned up permission: ${permissionName}`)
        }
      } catch (error) {
        this.logger?.testCode.error(`✗ Failed to cleanup permission: ${permissionName}`, error as Error)
      }
    }

    this.createdPermissions = []
    this.logger?.testCode.log('✓ Permission cleanup completed')
  }

  async verifyPermissionCreated(name: string): Promise<boolean> {
    const exists = await this.permissionExists(name)
    this.logger?.testCode.log(`Permission verification ${name}: ${exists ? '✓ PASS' : '✗ FAIL'}`)
    return exists
  }

  async verifyPermissionDeleted(name: string): Promise<boolean> {
    const exists = await this.permissionExists(name)
    this.logger?.testCode.log(`Permission deletion verification ${name}: ${!exists ? '✓ PASS' : '✗ FAIL'}`)
    return !exists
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
