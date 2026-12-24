import { Page, Locator, expect } from '@playwright/test'
import { SELECTORS } from '../selectors'
import { BasePage } from './base-page'
import type { UnifiedLogger } from 'playwright-unified-logger'

export interface RealmData {
  name?: string
}

export interface CreateRealmData {
  id?: string
  name: string
  description?: string
  adminEmail: string
  adminPassword: string
}

export class RealmsPage extends BasePage {
  readonly container: Locator
  readonly heading: Locator
  readonly table: Locator
  readonly addButton: Locator
  readonly searchInput: Locator
  readonly paginationContainer: Locator
  readonly dialog: Locator
  readonly dialogTitle: Locator

  readonly createIdInput: Locator
  readonly createNameInput: Locator
  readonly createAdminEmailInput: Locator
  readonly createAdminPasswordInput: Locator

  readonly detailNameInput: Locator
  readonly detailEditButton: Locator
  readonly detailSaveButton: Locator

  readonly dialogCancelButton: Locator
  readonly dialogSubmitButton: Locator
  readonly dialogCloseButton: Locator
  readonly toast: Locator

  constructor(page: Page, logger?: UnifiedLogger) {
    super(page, logger)
    this.container = page.locator(SELECTORS.realms.container)
    this.heading = page.locator(SELECTORS.realms.heading)
    this.table = page.locator(SELECTORS.realms.table)
    this.addButton = page.locator('[data-testid="create-realm-button"], button:has-text("Create Realm")')
    this.searchInput = page.locator('[data-testid="realms-search-input"]')
    this.paginationContainer = page.getByRole('navigation', { name: /pagination/i })

    this.dialog = page.locator(SELECTORS.common.dialog)
    this.dialogTitle = page.locator(SELECTORS.common.dialogTitle)

    this.createIdInput = page.locator('[data-testid="realm-create-id-input"]')
    this.createNameInput = page.locator('[data-testid="realm-create-name-input"]')
    this.createAdminEmailInput = page.locator('[data-testid="realm-create-admin-email-input"]')
    this.createAdminPasswordInput = page.locator('[data-testid="realm-create-admin-password-input"]')

    this.detailNameInput = page.locator('[data-testid="realm-detail-name-input"]')
    this.detailEditButton = page.locator('[data-testid="realm-detail-edit-button"]')
    this.detailSaveButton = page.locator('[data-testid="realm-detail-save-button"]')

    this.dialogCancelButton = page.locator(SELECTORS.common.dialogCancelButton)
    this.dialogSubmitButton = page.locator(SELECTORS.common.dialogSubmitButton)
    this.dialogCloseButton = page.locator(SELECTORS.common.dialogCloseButton)

    this.toast = page.locator(SELECTORS.common.toast)
  }

  async goto(realmId: string = 'admin'): Promise<void> {
    // Direct navigation is more reliable than clicking the sidebar
    const url = `/${realmId}/manage/realms`
    const BASE_URL = process.env.BASE_URL || 'http://localhost:3000'
    console.log(`[RealmsPage.goto] Navigating to ${BASE_URL}${url}`)
    await this.page.goto(`${BASE_URL}${url}`, { waitUntil: 'domcontentloaded' })

    await this.waitForReady()
  }

  // Add Realm button visibility is optional — not all users have create permission
  async waitForReady(): Promise<void> {
    await expect(this.container).toBeVisible({ timeout: 10000 })
    await expect(this.heading).toBeVisible({ timeout: 10000 })

    await this.page.waitForLoadState('networkidle', { timeout: 10000 }).catch(() => {
      console.log('[waitForReady] Network idle timeout, continuing...')
    })

    try {
      await this.addButton.waitFor({ state: 'visible', timeout: 3000 })
      console.log('[waitForReady] Add Realm button is visible (user has create permission)')
    } catch (error) {
      console.log('[waitForReady] Add Realm button not visible (user may not have create permission)')
    }

    const table = this.table
    const loading = this.page.locator('[data-testid="realm-table-loading"]')
    const emptyState = this.page.locator('[data-testid="realm-table-empty"]')

    await expect(table.or(loading).or(emptyState)).toBeVisible({ timeout: 10000 })

    if (await loading.isVisible()) {
      await expect(table.or(emptyState)).toBeVisible({ timeout: 10000 })
    }
  }

  // Button is conditionally rendered based on permissions; wait for permission data first
  async clickAddRealm(): Promise<void> {
    console.log('[clickAddRealm] Waiting for add button to be visible...')

    await this.page.waitForLoadState('networkidle', { timeout: 10000 }).catch(() => {
      console.log('[clickAddRealm] Network idle timeout, continuing...')
    })

    // Technical delay for React permission state propagation (not a demo delay)
    await this.page.waitForTimeout(1000).catch(() => {})

    await expect(this.addButton).toBeVisible({ timeout: 10000 })
    console.log('[clickAddRealm] Add button is visible, clicking...')
    await this.smartClick(this.addButton)
    console.log('[clickAddRealm] Waiting for dialog to be visible...')
    await expect(this.dialog).toBeVisible({ timeout: 10000 })
    console.log('[clickAddRealm] Dialog is visible, checking title...')
    await expect(this.dialogTitle).toHaveText(/Add Realm|Create Realm|New Realm/i, { timeout: 5000 })
    console.log('[clickAddRealm] Dialog opened successfully')
  }

  async fillCreateRealmForm(realmData: CreateRealmData): Promise<void> {
    if (realmData.id) {
      await this.fillField(this.createIdInput, realmData.id)
    }

    await this.fillField(this.createNameInput, realmData.name)

    if (realmData.description) {
      const descriptionInput = this.page.locator('[data-testid="realm-create-description-input"]')
      await this.fillField(descriptionInput, realmData.description)
    }

    await this.fillField(this.createAdminEmailInput, realmData.adminEmail)
    await this.fillField(this.createAdminPasswordInput, realmData.adminPassword)
  }

  // Toasts auto-dismiss (sonner): verify dialog close; success is checked via the realm table
  async submitRealmForm(): Promise<void> {
    await this.smartClick(this.dialogSubmitButton)

    await expect(this.dialog).toBeHidden({ timeout: 10000 })
  }

  // Retries once on permission-loading timing; pass waitForPageReady=false when already ready
  async createRealm(realmData: CreateRealmData, waitForPageReady: boolean = true): Promise<void> {
    if (waitForPageReady) {
      await this.waitForReady()
    }

    try {
      await this.clickAddRealm()
    } catch (error) {
      console.log('[createRealm] First attempt failed, retrying after wait...')
      await this.page.waitForTimeout(2000)
      await this.clickAddRealm()
    }

    await this.fillCreateRealmForm(realmData)
    await this.submitRealmForm()
  }

  findRealmRow(id: string): Locator {
    return this.table.locator(`tr:has-text("${id}")`).first()
  }

  // Checks only the current page (typical test data fits one page); no pagination
  async realmExists(id: string): Promise<boolean> {
    const loading = this.page.locator('[data-testid="realm-table-loading"]')
    const emptyState = this.page.locator('[data-testid="realm-table-empty"]')

    await expect(this.table.or(emptyState).or(loading)).toBeVisible({ timeout: 10000 })

    if (await this.isVisible(loading)) {
      await expect(this.table.or(emptyState)).toBeVisible({ timeout: 10000 })
    }

    if (await this.isVisible(emptyState)) {
      console.log(`[realmExists] Empty state visible, realm ${id} does not exist`)
      return false
    }

    const isTableVisible = await this.isVisible(this.table)
    if (!isTableVisible) {
      console.warn('[realmExists] Table not visible and no empty state, assuming realm does not exist')
      return false
    }

    const row = this.findRealmRow(id)
    if (await this.isVisible(row)) {
      console.log(`[realmExists] Found realm ${id} on current page`)
      return true
    }

    console.log(`[realmExists] Realm ${id} not found on current page`)
    return false
  }

  async getTotalPages(): Promise<number | null> {
    const pageNumbers = this.paginationContainer.locator('li').filter({ hasText: /^\d+$/ })
    const count = await pageNumbers.count()
    return count > 0 ? count : null
  }

  async clickViewRealm(id: string): Promise<void> {
    const row = this.findRealmRow(id)
    await expect(row).toBeVisible({ timeout: 10000 })

    const viewButton = row.getByRole('button', { name: 'Edit' }).first()
    await this.smartClick(viewButton)

    await expect(this.dialog).toBeVisible({ timeout: 10000 })
    await expect(this.dialogTitle).toHaveText(/Edit Realm/i, { timeout: 5000 })
  }

  async editRealmName(newName: string): Promise<void> {
    await this.fillField(this.detailNameInput, newName)
    await this.smartClick(this.dialogSubmitButton)

    await expect(this.dialog).toBeHidden({ timeout: 10000 })
  }

  async editRealm(id: string, newName: string): Promise<void> {
    await this.clickViewRealm(id)
    await this.editRealmName(newName)
  }

  async clickDeleteRealm(id: string): Promise<void> {
    const row = this.findRealmRow(id)
    await expect(row).toBeVisible({ timeout: 10000 })

    const deleteButton = row.locator('[data-testid="delete-button"]').first()
    await this.smartClick(deleteButton)

    await expect(this.dialog).toBeVisible({ timeout: 10000 })
    await expect(this.dialogTitle).toHaveText(/Delete Realm|Confirm Delete/i, { timeout: 5000 })
  }

  async confirmDeleteRealm(): Promise<void> {
    await this.smartClick(this.dialogSubmitButton)

    await expect(this.dialog).toBeHidden({ timeout: 10000 })
  }

  async deleteRealm(id: string): Promise<void> {
    await this.clickDeleteRealm(id)
    await this.confirmDeleteRealm()
  }

  async getRealmCount(): Promise<number> {
    const emptyState = this.page.locator('[data-testid="realm-table-empty"]')
    if (await this.isVisible(emptyState)) {
      return 0
    }

    await expect(this.table).toBeVisible({ timeout: 10000 })
    const rows = this.table.getByRole('row')
    return await rows.count()
  }

  async getFirstRealmId(): Promise<string | null> {
    const emptyState = this.page.locator('[data-testid="realm-table-empty"]')
    if (await this.isVisible(emptyState)) {
      return null
    }

    await expect(this.table).toBeVisible({ timeout: 10000 })

    const rows = this.table.getByRole('row')
    const rowCount = await rows.count()

    if (rowCount <= 1) {
      return null // Only header row exists
    }

    const firstRow = rows.nth(1)
    const idCell = firstRow.locator('td').first()
    const realmId = await idCell.textContent()

    return realmId?.trim() || null
  }

  async searchRealms(searchTerm: string): Promise<void> {
    await this.fillField(this.searchInput, searchTerm)

    // Wait for the search API response instead of a fixed timeout (handles the 500ms debounce)
    try {
      await this.page.waitForResponse(
        response =>
          response.url().includes('/api/realms') &&
          response.request().method() === 'GET' &&
          response.status() === 200,
        { timeout: 5000 }
      )
    } catch {
      // No API request made (e.g. search term too short); the table assertion below still guards
    }

    const table = this.table
    const emptyState = this.page.locator('[data-testid="realm-table-empty"]')
    await expect(table.or(emptyState)).toBeVisible({ timeout: 10000 })
  }

  async clearSearch(): Promise<void> {
    await this.searchInput.clear()

    try {
      await this.page.waitForResponse(
        response =>
          response.url().includes('/api/realms') &&
          response.request().method() === 'GET' &&
          response.status() === 200,
        { timeout: 5000 }
      )
    } catch {
      // Continue even if API response is not detected
    }

    const table = this.table
    const emptyState = this.page.locator('[data-testid="realm-table-empty"]')
    await expect(table.or(emptyState)).toBeVisible({ timeout: 10000 })
  }

  async clickPaginationPage(pageNumber: number): Promise<void> {
    const pageButton = this.paginationContainer.getByRole('button', { name: pageNumber.toString() })

    await this.smartClick(pageButton)

    try {
      await this.page.waitForResponse(
        response =>
          response.url().includes('/api/realms') &&
          response.request().method() === 'GET' &&
          response.status() === 200,
        { timeout: 5000 }
      )
    } catch {
      // Continue even if API response is not detected
    }

    await expect(this.table).toBeVisible({ timeout: 10000 })
  }

  async clickNextPage(): Promise<void> {
    const nextButton = this.paginationContainer.getByRole('button', { name: /next/i })

    const isEnabled = await nextButton.isEnabled().catch(() => false)
    if (!isEnabled) {
      throw new Error('Next page button is disabled - already on last page')
    }

    await this.smartClick(nextButton)

    await this.page.waitForLoadState('domcontentloaded', { timeout: 10000 })

    await expect(this.table).toBeVisible({ timeout: 10000 })
  }

  async clickPreviousPage(): Promise<void> {
    const prevButton = this.paginationContainer.getByRole('button', { name: /previous/i })

    const isEnabled = await prevButton.isEnabled().catch(() => false)
    if (!isEnabled) {
      throw new Error('Previous page button is disabled - already on first page')
    }

    await this.smartClick(prevButton)

    await this.page.waitForLoadState('domcontentloaded', { timeout: 10000 })

    await expect(this.table).toBeVisible({ timeout: 10000 })
  }

  async clickSortColumn(columnName: 'id' | 'name' | 'createdAt' | 'updatedAt'): Promise<void> {
    const columnTestIds: Record<string, string> = {
      id: 'realm-id-sort-button',
      name: 'realm-name-sort-button',
      createdAt: 'realm-created-at-sort-button',
      updatedAt: 'realm-updated-at-sort-button',
    }

    const testId = columnTestIds[columnName]
    if (!testId) {
      throw new Error(`Invalid column name: ${columnName}`)
    }

    const columnHeader = this.table.locator(`[data-testid="${testId}"]`)

    await this.smartClick(columnHeader)

    try {
      await this.page.waitForResponse(
        response =>
          response.url().includes('/api/realms') &&
          response.request().method() === 'GET' &&
          response.status() === 200,
        { timeout: 5000 }
      )
    } catch {
      // Continue even if API response is not detected
    }

    await expect(columnHeader).toBeVisible({ timeout: 5000 })
  }

  async getCurrentPage(): Promise<number | null> {
    const activeButton = this.paginationContainer.locator('li').filter({ hasText: /^\d+$/ }).first()
    const isVisible = await activeButton.isVisible().catch(() => false)

    if (!isVisible) {
      return null
    }

    const pageText = await activeButton.textContent()
    return pageText ? parseInt(pageText, 10) : null
  }

  async isPaginationVisible(): Promise<boolean> {
    return await this.isVisible(this.paginationContainer)
  }
}
