import { expect, type Page } from '@playwright/test'
import { BasePage } from '../../pages/base-page'
import { SELECTORS } from '../../selectors'
import type { UnifiedLogger } from 'playwright-unified-logger'

const BASE_URL = process.env.BASE_URL || 'http://localhost:3000'

export class LegalConsentHelper extends BasePage {
  constructor(page: Page, logger?: UnifiedLogger) {
    super(page, logger)
  }

  async gotoAgreementPage(realmId: string, agreementType: string): Promise<void> {
    await this.page.goto(`${BASE_URL}/${realmId}/legal/${agreementType}`, {
      waitUntil: 'domcontentloaded',
    })
  }

  async expectAgreementPage(agreementType: string): Promise<void> {
    void agreementType
    await expect(this.page.locator(SELECTORS.legalConsent.agreementCard)).toBeVisible()
    await expect(this.page.locator('[data-testid="agreement-not-found"]')).toHaveCount(0)
    await expect(this.page.locator('[data-testid="agreement-external-link"]')).toHaveCount(0)
    await expect(this.page.locator('[data-testid="agreement-error"]')).toHaveCount(0)
  }

  async expectReconsentDialogVisible(): Promise<void> {
    await expect(this.page.locator(SELECTORS.legalConsent.reconsentDialogTitle)).toBeVisible({
      timeout: 5000,
    })
    await expect(this.page.locator(SELECTORS.legalConsent.reconsentDialogDescription)).toBeVisible()
  }

  async agreeAndContinue(): Promise<void> {
    const button = this.page.locator(SELECTORS.legalConsent.reconsentAgreeButton)
    await this.smartClick(button)
  }

  async logoutFromDialog(): Promise<void> {
    const button = this.page.locator(SELECTORS.legalConsent.reconsentLogoutButton)
    await this.smartClick(button)
  }
}
