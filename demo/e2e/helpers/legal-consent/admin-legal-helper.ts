import { expect, type Locator, type Page } from '@playwright/test'
import { BasePage } from '../../pages/base-page'
import { SELECTORS } from '../../selectors'
import { loginAsAdminWithConsent } from './consent-aware-login'
import type { UnifiedLogger } from 'playwright-unified-logger'

export type AgreementType = 'terms_of_service' | 'privacy_policy'
export type SourceType = 'default' | 'custom'

const BASE_URL = process.env.BASE_URL || 'http://localhost:3000'

export class AdminLegalHelper extends BasePage {
  constructor(page: Page, logger?: UnifiedLogger) {
    super(page, logger)
  }

  async gotoLegalTab(realmId: string): Promise<void> {
    await loginAsAdminWithConsent(this.page, realmId)
    await this.page.goto(`${BASE_URL}/${realmId}/manage/settings`, {
      waitUntil: 'domcontentloaded',
    })

    const legalTab = this.page.locator(SELECTORS.legalConsent.legalTab)
    await this.smartClick(legalTab)

    await expect(this.page.locator(SELECTORS.legalConsent.legalAgreementsTab)).toBeVisible({
      timeout: 10000,
    })
  }

  async getCurrentVersion(agreementType: AgreementType): Promise<number> {
    const meta = this.page.locator(SELECTORS.legalConsent.legalAgreementMeta(agreementType))
    await expect(meta).toBeVisible()
    const text = await meta.textContent()
    const match = text?.match(/Version:\s*(\d+)/)
    if (!match) {
      throw new Error(`Could not parse version number from agreement meta: ${text}`)
    }
    return parseInt(match[1], 10)
  }

  // The admin UI publishes only from a saved draft (no direct-publish entry); saving the draft is non-binding preview.
  async publishCustomAgreement(
    agreementType: AgreementType,
    contentEn: string,
    versionLabel?: string
  ): Promise<void> {
    const card = this.agreementCard(agreementType)
    await expect(card).toBeVisible()

    if (versionLabel !== undefined) {
      await this.fillField(card.locator(SELECTORS.legalConsent.legalVersionLabelInput(agreementType)), versionLabel)
    }
    await this.fillField(card.locator(SELECTORS.legalConsent.legalContentEnInput(agreementType)), contentEn)

    const saveDraftResponsePromise = this.page.waitForResponse(
      response =>
        response.url().includes(`/api/legal/admin/`) &&
        response.url().includes(`/agreements/${agreementType}/draft`) &&
        response.request().method() === 'PUT',
      { timeout: 10000 }
    )
    await this.smartClick(card.locator(SELECTORS.legalConsent.legalSaveDraftButton(agreementType)))
    const saveDraftResponse = await saveDraftResponsePromise
    expect(saveDraftResponse.ok()).toBe(true)

    const publishResponsePromise = this.page.waitForResponse(
      response =>
        response.url().includes(`/api/legal/admin/`) &&
        response.url().includes(`/agreements/${agreementType}/publish`) &&
        response.request().method() === 'POST',
      { timeout: 10000 }
    )
    const publishButton = card.locator(SELECTORS.legalConsent.legalPublishButton(agreementType))
    await this.smartClick(publishButton)
    // Publishing mints an immutable version and forces tenant re-consent, so
    // the UI gates the POST behind a confirm dialog (portaled to the page
    // root, outside the card) — approve it to proceed.
    await this.smartClick(
      this.page.locator(`[data-testid="legal-publish-confirm-${agreementType}"]`)
    )
    const publishResponse = await publishResponsePromise
    expect(publishResponse.ok()).toBe(true)

    await expect(
      card.locator(SELECTORS.legalConsent.sourceBadge('custom')).first()
    ).toBeVisible({ timeout: 15000 })
  }

  async publishLinkAgreement(
    agreementType: AgreementType,
    externalUrl: string,
    versionLabel?: string
  ): Promise<void> {
    const card = this.agreementCard(agreementType)
    const modeSelect = card.locator(SELECTORS.legalConsent.legalModeSelect(agreementType))
    await modeSelect.selectOption('link')

    // selectOption returns before React commits the TanStack Form update; legal-external-url-input mounts only
      // when mode === 'link'. Assert both anchors before touching the field — no fixed sleeps.
    // state update, and legal-external-url-input only mounts when mode === 'link'
    // (form.Subscribe conditional render). Wait for both anchors via assertion
    // before touching the field — no fixed sleeps.
    await expect(modeSelect).toHaveValue('link', { timeout: 5000 })
    await expect(card.locator(SELECTORS.legalConsent.legalExternalUrlInput(agreementType))).toBeVisible({
      timeout: 5000,
    })

    if (versionLabel !== undefined) {
      await this.fillField(card.locator(SELECTORS.legalConsent.legalVersionLabelInput(agreementType)), versionLabel)
    }
    await this.fillField(card.locator(SELECTORS.legalConsent.legalExternalUrlInput(agreementType)), externalUrl)
    const save = this.page.waitForResponse(response => response.url().includes(`/agreements/${agreementType}/draft`) && response.request().method() === 'PUT')
    await this.smartClick(card.locator(SELECTORS.legalConsent.legalSaveDraftButton(agreementType)))
    expect((await save).ok()).toBe(true)
    const publish = this.page.waitForResponse(response => response.url().includes(`/agreements/${agreementType}/publish`) && response.request().method() === 'POST')
    await this.smartClick(card.locator(SELECTORS.legalConsent.legalPublishButton(agreementType)))
    await this.smartClick(
      this.page.locator(`[data-testid="legal-publish-confirm-${agreementType}"]`)
    )
    expect((await publish).ok()).toBe(true)
    await expect(card.locator(SELECTORS.legalConsent.legalModeBadge('link'))).toBeVisible()
  }

  async saveDraftWithoutPublishing(
    agreementType: AgreementType,
    contentEn: string,
    versionLabel?: string
  ): Promise<void> {
    const card = this.agreementCard(agreementType)
    await expect(card).toBeVisible()
    const beforeVersion = await this.getCurrentVersion(agreementType)

    if (versionLabel !== undefined) {
      await this.fillField(card.locator(SELECTORS.legalConsent.legalVersionLabelInput(agreementType)), versionLabel)
    }
    await this.fillField(card.locator(SELECTORS.legalConsent.legalContentEnInput(agreementType)), contentEn)

    const saveDraftResponsePromise = this.page.waitForResponse(
      response =>
        response.url().includes(`/api/legal/admin/`) &&
        response.url().includes(`/agreements/${agreementType}/draft`) &&
        response.request().method() === 'PUT',
      { timeout: 10000 }
    )
    await this.smartClick(card.locator(SELECTORS.legalConsent.legalSaveDraftButton(agreementType)))
    const saveDraftResponse = await saveDraftResponsePromise
    expect(saveDraftResponse.ok()).toBe(true)

    // Published version must not move when only a draft is saved.
    const afterVersion = await this.getCurrentVersion(agreementType)
    expect(afterVersion).toBe(beforeVersion)
  }

  async openPreview(agreementType: AgreementType): Promise<void> {
    const card = this.agreementCard(agreementType)
    await this.smartClick(card.locator(SELECTORS.legalConsent.legalPreviewButton(agreementType)))
    await expect(this.page.locator(SELECTORS.legalConsent.legalPreviewDialog(agreementType))).toBeVisible({
      timeout: 5000,
    })
  }

  async revertToDefault(agreementType: AgreementType): Promise<void> {
    const card = this.agreementCard(agreementType)
    const revertButton = card.locator(SELECTORS.legalConsent.legalRevertButton(agreementType))
    await this.smartClick(revertButton)

    const confirmButton = this.page.locator(
      SELECTORS.legalConsent.legalRevertConfirmButton(agreementType)
    )
    await this.smartClick(confirmButton)

    // version_no is scoped per source (default vs custom each number from 1), so a revert can land on a LOWER number;
        // the durable signal is the effective source flipping back to default after the refetch.
    // realm's custom rows each number from 1), so a revert from custom v3 to
    // the default snapshot lands on a LOWER number — the version number is not
    // a progress signal across the default/custom boundary. The durable
    // business signal is the effective source flipping back to default, which
    // only renders once the post-mutation refetch lands.
    await this.expectSourceBadge(agreementType, 'default')
  }

  private effectiveSourceBadge(agreementType: AgreementType, source: SourceType): Locator {
    return this.agreementCard(agreementType)
      .locator('[data-slot="card-header"]')
      .locator(SELECTORS.legalConsent.sourceBadge(source))
  }

  async getSource(agreementType: AgreementType): Promise<SourceType> {
    for (const source of ['custom', 'default'] as const) {
      const visible = await this.effectiveSourceBadge(agreementType, source)
        .isVisible({ timeout: 2000 })
        .catch(() => false)
      if (visible) return source
    }
    throw new Error(`Could not determine source badge for ${agreementType}`)
  }

  async expectSourceBadge(agreementType: AgreementType, source: SourceType): Promise<void> {
    await expect(this.effectiveSourceBadge(agreementType, source)).toBeVisible()
  }

  private agreementCard(agreementType: AgreementType): Locator {
    return this.page.locator(SELECTORS.legalConsent.legalAgreementCard(agreementType))
  }
}
