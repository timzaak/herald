import { Page, Locator, expect } from '@playwright/test'
import { SELECTORS } from '../selectors'
import { BasePage } from './base-page'
import type { UnifiedLogger } from 'playwright-unified-logger'

// US-CB-001 US-CB-002 US-CB-003
// Sidebar testid is i18n-derived and differs per locale — navigate by route, not sidebar.
// Editor/coverage/delete flows live in helpers/billing/bucket-helpers.ts.
export class CreditBucketDirectoryPage extends BasePage {
  readonly directoryPage: Locator
  readonly newButton: Locator
  readonly searchInput: Locator
  readonly emptyState: Locator
  readonly noSelection: Locator
  readonly editor: Locator
  readonly overviewPage: Locator

  constructor(page: Page, logger?: UnifiedLogger) {
    super(page, logger)
    this.directoryPage = page.locator(SELECTORS.creditBucket.directoryPage)
    this.newButton = page.locator(SELECTORS.creditBucket.newButton)
    this.searchInput = page.locator(SELECTORS.creditBucket.searchInput)
    this.emptyState = page.locator(SELECTORS.creditBucket.emptyState)
    this.noSelection = page.locator(SELECTORS.creditBucket.noSelection)
    this.editor = page.locator(SELECTORS.creditBucket.editor)
    this.overviewPage = page.locator(SELECTORS.creditBucket.overviewPage)
  }

  async gotoDirectory(realmId: string = 'admin'): Promise<void> {
    await super.goto(`/${realmId}/manage/billing/credit-buckets`)
    await this.waitForDirectoryReady()
  }

  async gotoOverview(realmId: string = 'admin'): Promise<void> {
    await super.goto(`/${realmId}/manage/billing/credit-buckets/overview`)
    await expect(this.overviewPage).toBeVisible({ timeout: 10000 })
  }

  // Container is the stable signal: list/empty/no-selection render depending on realm state
  async waitForDirectoryReady(timeout: number = 10000): Promise<void> {
    await expect(this.directoryPage).toBeVisible({ timeout })
  }

  async selectBucket(bucketId: string): Promise<void> {
    const item = this.page.locator(SELECTORS.creditBucket.listItem(bucketId))
    await expect(item).toBeVisible({ timeout: 10000 })
    await this.smartClick(item)
  }

  async openEditor(bucketId: string): Promise<void> {
    await this.selectBucket(bucketId)
    await expect(this.editor).toBeVisible({ timeout: 10000 })
  }

  async clickNewBucket(): Promise<void> {
    await expect(this.newButton).toBeVisible()
    await this.smartClick(this.newButton)
    await expect(this.editor).toBeVisible({ timeout: 5000 })
  }

  async search(query: string): Promise<void> {
    await expect(this.searchInput).toBeVisible()
    await this.searchInput.fill(query)
    // List filters client-side on input; no explicit apply step
  }

  async isEmpty(): Promise<boolean> {
    return this.isVisible(this.emptyState)
  }

  async isNoSelection(): Promise<boolean> {
    return this.isVisible(this.noSelection)
  }

  listItem(bucketId: string): Locator {
    return this.page.locator(SELECTORS.creditBucket.listItem(bucketId))
  }

  disabledBadge(bucketId: string): Locator {
    return this.page.locator(
      SELECTORS.creditBucket.listItemDisabledBadge(bucketId),
    )
  }
}
