// US-SP-008: cross-app SSO re-authentication. One POM serves both surfaces that
// render SsoReauthPanel — the OAuth /auth/consent inline panel and the first-party
// switch-client SsoReauthDialog on the root route.

import { expect, type Page } from '@playwright/test'
import { BasePage } from './base-page'
import { SELECTORS } from '../selectors'
import type { UnifiedLogger } from 'playwright-unified-logger'

export class SsoReauthPage extends BasePage {
  readonly panel = this.page.locator(SELECTORS.ssoReauth.panel)
  readonly dialog = this.page.locator(SELECTORS.ssoReauth.dialog)
  readonly passwordInput = this.page.locator(SELECTORS.ssoReauth.passwordInput)
  readonly verifyButton = this.page.locator(SELECTORS.ssoReauth.verifyButton)
  readonly cancelButton = this.page.locator(SELECTORS.ssoReauth.cancelButton)
  readonly errorMessage = this.page.locator(SELECTORS.ssoReauth.errorMessage)

  constructor(page: Page, logger?: UnifiedLogger) {
    super(page, logger)
  }

  async expectPanelVisible(): Promise<void> {
    await expect(this.panel).toBeVisible()
    // The factor machine begins on mount; the password form is the only
    // non-phone factor the demo users have.
    await expect(this.passwordInput).toBeVisible()
  }

  async expectDialogVisible(): Promise<void> {
    await expect(this.dialog).toBeVisible()
    await expect(this.passwordInput).toBeVisible()
  }

  async expectHidden(): Promise<void> {
    await expect(this.panel).toHaveCount(0)
    await expect(this.dialog).toHaveCount(0)
  }

  // The radio group only renders with >1 factor; with a single factor the hook
  // preselects it, so clicking an existing unchecked radio is defensive only.
  private async selectPasswordFactorIfPresent(): Promise<void> {
    const radio = this.page.locator(SELECTORS.ssoReauth.factorRadio('password'))
    if ((await radio.count()) > 0 && (await radio.getAttribute('data-state')) !== 'checked') {
      await this.smartClick(radio)
    }
    await expect(this.passwordInput).toBeVisible()
  }

  // Real /api/user/reauth/verify with targetOperation='sso_reauth' — no mock.
  async verifyWithPassword(password: string): Promise<void> {
    await this.selectPasswordFactorIfPresent()
    await this.fillField(this.passwordInput, password)
    const verified = this.page.waitForResponse(
      response =>
        new URL(response.url()).pathname === '/api/user/reauth/verify'
        && response.request().method() === 'POST'
    )
    await this.smartClick(this.verifyButton)
    expect((await verified).ok(), 'SSO reauth must issue a ticket from the real backend').toBe(true)
  }

  async cancel(): Promise<void> {
    await this.smartClick(this.cancelButton)
    await this.expectHidden()
  }
}
