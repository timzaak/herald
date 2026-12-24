import { Page, Locator, expect } from '@playwright/test'
import { SELECTORS } from '../selectors'
import { BasePage } from './base-page'
import type { UnifiedLogger } from 'playwright-unified-logger'

const BASE_URL = process.env.BASE_URL || 'http://localhost:3000'

export class DeviceVerificationPage extends BasePage {
  readonly card: Locator
  readonly title: Locator
  readonly error: Locator
  readonly result: Locator
  readonly codeInput: Locator
  readonly codeSubmit: Locator
  readonly authorizeButton: Locator
  readonly denyButton: Locator

  constructor(page: Page, logger?: UnifiedLogger) {
    super(page, logger)
    this.card = page.locator(SELECTORS.deviceVerification.card)
    this.title = page.locator(SELECTORS.deviceVerification.title)
    this.error = page.locator(SELECTORS.deviceVerification.error)
    this.result = page.locator(SELECTORS.deviceVerification.result)
    this.codeInput = page.locator(SELECTORS.deviceVerification.codeInput)
    this.codeSubmit = page.locator(SELECTORS.deviceVerification.codeSubmit)
    this.authorizeButton = page.locator(SELECTORS.deviceVerification.authorizeButton)
    this.denyButton = page.locator(SELECTORS.deviceVerification.denyButton)
  }

  async goto(realmId: string): Promise<void> {
    await this.page.goto(`${BASE_URL}/${realmId}/device`, { waitUntil: 'domcontentloaded' })
    await expect(this.card).toBeVisible()
  }

  // Page auto-submits verification on mount when a userCode is in the URL
  async gotoWithCode(realmId: string, userCode: string): Promise<void> {
    await this.page.goto(`${BASE_URL}/${realmId}/device/${userCode}`, { waitUntil: 'domcontentloaded' })
    await expect(this.card).toBeVisible()
  }

  // CodeInput auto-formats (uppercase + hyphen) but submits the raw code without hyphen
  async enterCode(code: string): Promise<void> {
    await expect(this.codeInput).toBeVisible()
    await this.codeInput.fill(code)
    await this.smartClick(this.codeSubmit)
  }

  async authorize(): Promise<void> {
    await this.smartClick(this.authorizeButton)
    await expect(this.result).toBeVisible()
  }

  async deny(): Promise<void> {
    await this.smartClick(this.denyButton)
    await expect(this.result).toBeVisible()
  }

  async getErrorText(): Promise<string> {
    const visible = await this.isVisible(this.error)
    if (!visible) return ''
    return await this.getText(this.error)
  }

  async getResultText(): Promise<string> {
    return await this.getText(this.result)
  }

  async waitForVerified(): Promise<void> {
    await expect(this.authorizeButton).toBeVisible({ timeout: 10000 })
  }

  async waitForResult(): Promise<void> {
    await expect(this.result).toBeVisible({ timeout: 10000 })
  }

  async isAuthorizeButtonVisible(): Promise<boolean> {
    return await this.isVisible(this.authorizeButton)
  }

  async isInputVisible(): Promise<boolean> {
    return await this.isVisible(this.codeInput)
  }
}
