import { Page, Locator, expect } from '@playwright/test'
import { SELECTORS } from '../selectors'
import { BasePage } from './base-page'
import type { UnifiedLogger } from 'playwright-unified-logger'

// US-EM-006
export class AdminSubscriptionListPage extends BasePage {
  readonly container: Locator
  readonly heading: Locator
  readonly table: Locator
  readonly pagination: Locator

  readonly entitlementKeyFilterInput: Locator
  readonly statusFilterSelect: Locator
  readonly paymentProviderFilterSelect: Locator

  readonly emptyState: Locator

  constructor(page: Page, logger?: UnifiedLogger) {
    super(page, logger)
    this.container = page.locator(SELECTORS.adminSubscriptionList.page)
    this.heading = page.locator(SELECTORS.adminSubscriptionList.heading)
    this.table = page.locator(SELECTORS.adminSubscriptionList.table)
    this.pagination = page.locator(SELECTORS.adminSubscriptionList.pagination)

    this.entitlementKeyFilterInput = page.locator(SELECTORS.adminSubscriptionList.entitlementKeyFilterInput)
    this.statusFilterSelect = page.locator(SELECTORS.adminSubscriptionList.statusFilterSelect)
    this.paymentProviderFilterSelect = page.locator(SELECTORS.adminSubscriptionList.paymentProviderFilterSelect)

    this.emptyState = page.locator(SELECTORS.adminSubscriptionList.emptyState)
  }

  async goto(realmId: string = 'admin'): Promise<void> {
    await super.goto(`/${realmId}/manage/billing/subscriptions`)
    await this.waitForReady()
  }

  async waitForReady(): Promise<void> {
    await expect(this.container).toBeVisible()
    await expect(this.heading).toBeVisible()
  }

  // Loading skeleton renders neither table nor empty-state testid; wait for data to settle
  async waitForDataLoaded(timeout: number = 10000): Promise<void> {
    await this.page.locator(
      `${SELECTORS.adminSubscriptionList.table}, ${SELECTORS.adminSubscriptionList.emptyState}`
    ).first().waitFor({ state: 'visible', timeout })
  }

  async getSubscriptionRowCount(): Promise<number> {
    await expect(this.table).toBeVisible()
    const rows = this.table.locator('tbody tr')
    return await rows.count()
  }

  async getSubscriptionRowTexts(rowIndex: number): Promise<string[]> {
    const row = this.table.locator('tbody tr').nth(rowIndex)
    await expect(row).toBeVisible()
    const cells = row.locator('td')
    const count = await cells.count()
    const texts: string[] = []
    for (let i = 0; i < count; i++) {
      texts.push((await cells.nth(i).textContent()) || '')
    }
    return texts
  }

  async filterByEntitlementKey(key: string): Promise<void> {
    await this.fillField(this.entitlementKeyFilterInput, key)
  }

  async filterByStatus(status: string): Promise<void> {
    await this.selectRadixOption(this.statusFilterSelect, status)
    await this.page.waitForLoadState('domcontentloaded')
  }

  async filterByProvider(provider: string): Promise<void> {
    await this.selectRadixOption(this.paymentProviderFilterSelect, provider)
    await this.page.waitForLoadState('domcontentloaded')
  }

  async isTableEmpty(): Promise<boolean> {
    return await this.isVisible(this.emptyState)
  }

  async getEmptyStateText(): Promise<string> {
    await expect(this.emptyState).toBeVisible()
    return (await this.emptyState.textContent()) || ''
  }

  async isPaginationVisible(): Promise<boolean> {
    return await this.isVisible(this.pagination)
  }

  async getTableHeaders(): Promise<string[]> {
    const headers = this.table.locator('thead th')
    const count = await headers.count()
    const texts: string[] = []
    for (let i = 0; i < count; i++) {
      texts.push((await headers.nth(i).textContent()) || '')
    }
    return texts
  }
}
