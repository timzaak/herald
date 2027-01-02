import { Page, Locator, expect } from '@playwright/test'
import { SELECTORS } from '../selectors'
import { BasePage } from './base-page'
import type { UnifiedLogger } from 'playwright-unified-logger'

// US-IAP-001. Rows render edit-${provider}-button only when configured, else an
// add-${provider}-button. Edit-sensitive retention: Apple .p8 / Google service-account
// JSON are leave-empty-to-keep on edit — pass editSensitiveLeaveEmpty and don't fill the
// field to assert retention (successful save back to the list is the proof, not a toast).
export class PaymentProvidersPage extends BasePage {
  readonly container: Locator
  readonly providerList: Locator

  readonly appleProviderRow: Locator
  readonly googleProviderRow: Locator
  readonly wechatProviderRow: Locator
  readonly editAppleButton: Locator
  readonly editGoogleButton: Locator
  readonly editWechatButton: Locator
  readonly deleteAppleButton: Locator
  readonly deleteGoogleButton: Locator

  readonly deleteConfirmDialog: Locator
  readonly deleteConfirmButton: Locator
  readonly deleteCancelButton: Locator

  constructor(page: Page, logger?: UnifiedLogger) {
    super(page, logger)
    this.container = page.locator(SELECTORS.iap.paymentProvidersPage)
    this.providerList = page.locator(SELECTORS.iap.providerList)

    this.appleProviderRow = page.locator(SELECTORS.iap.appleProviderRow)
    this.googleProviderRow = page.locator(SELECTORS.iap.googleProviderRow)
    this.wechatProviderRow = page.locator(SELECTORS.iap.wechatProviderRow)
    this.editAppleButton = page.locator(SELECTORS.iap.editAppleButton)
    this.editGoogleButton = page.locator(SELECTORS.iap.editGoogleButton)
    this.editWechatButton = page.locator(SELECTORS.iap.editWechatButton)
    this.deleteAppleButton = page.locator(SELECTORS.iap.deleteAppleButton)
    this.deleteGoogleButton = page.locator(SELECTORS.iap.deleteGoogleButton)

    this.deleteConfirmDialog = page.locator(SELECTORS.iap.deleteConfirmDialog)
    this.deleteConfirmButton = page.locator(SELECTORS.iap.deleteConfirmButton)
    this.deleteCancelButton = page.locator(SELECTORS.iap.deleteCancelButton)
  }

  async goto(realmId: string = 'admin'): Promise<void> {
    await super.goto(`/${realmId}/manage/billing/payment-providers`)
    await expect(this.container).toBeVisible()
  }

  async isConfigured(provider: 'apple' | 'google' | 'wechat'): Promise<boolean> {
    return this.isVisible(this.getEditButton(provider))
  }

  getAddButton(provider: 'apple' | 'google' | 'wechat'): Locator {
    return this.page.getByTestId(`add-${provider}-button`)
  }

  getEditButton(provider: 'apple' | 'google' | 'wechat'): Locator {
    const selector =
      provider === 'apple'
        ? SELECTORS.iap.editAppleButton
        : provider === 'google'
          ? SELECTORS.iap.editGoogleButton
          : SELECTORS.iap.editWechatButton
    return this.page.locator(selector)
  }

  // Branches: edit button when configured, else add. editSensitiveLeaveEmpty (edit only)
  // leaves the sensitive field unfilled — the backend keeps the prior secret, and the
  // successful save back to the list is the retention proof.
  async configureIapProvider(
    provider: 'apple' | 'google',
    fields: AppleFields | GoogleFields,
    opts?: { editSensitiveLeaveEmpty?: boolean },
  ): Promise<void> {
    const configured = await this.isConfigured(provider)
    const editSensitiveLeaveEmpty = opts?.editSensitiveLeaveEmpty ?? false

    if (configured) {
      await this.smartClick(this.getEditButton(provider))
    } else {
      await this.smartClick(this.getAddButton(provider))
    }

    await this.page.waitForURL(`**/payment-providers/${provider}`, { timeout: 10000 })

    if (provider === 'apple') {
      await this.fillAppleForm(fields as AppleFields, {
        isEdit: configured,
        skipSensitive: editSensitiveLeaveEmpty,
      })
    } else {
      await this.fillGoogleForm(fields as GoogleFields, {
        isEdit: configured,
        skipSensitive: editSensitiveLeaveEmpty,
      })
    }
  }

  // Same branching/retention contract as configureIapProvider; sensitive fields are
  // the merchant private key PEM and the APIv3 key
  async configureWechatProvider(
    fields: WechatFields,
    opts?: { editSensitiveLeaveEmpty?: boolean },
  ): Promise<void> {
    const configured = await this.isConfigured('wechat')
    const skipSensitive = opts?.editSensitiveLeaveEmpty ?? false

    if (configured) {
      await this.smartClick(this.getEditButton('wechat'))
    } else {
      await this.smartClick(this.getAddButton('wechat'))
    }

    await this.page.waitForURL('**/payment-providers/wechat', { timeout: 10000 })
    await this.fillWechatForm(fields, { isEdit: configured, skipSensitive })
  }

  // Assumes no active subscriptions (confirm button only renders in that case)
  async deleteIapProvider(provider: 'apple' | 'google'): Promise<void> {
    const deleteButton = this.page.locator(
      provider === 'apple' ? SELECTORS.iap.deleteAppleButton : SELECTORS.iap.deleteGoogleButton,
    )
    await this.smartClick(deleteButton)

    await expect(this.deleteConfirmDialog).toBeVisible({ timeout: 5000 })
    await expect(this.deleteConfirmButton).toBeVisible({ timeout: 5000 })
    await this.smartClick(this.deleteConfirmButton)

    const providerRow = this.page.locator(
      provider === 'apple' ? SELECTORS.iap.appleProviderRow : SELECTORS.iap.googleProviderRow,
    )
    await expect(providerRow).toHaveCount(0, { timeout: 15000 })
  }

  private async fillAppleForm(
    fields: AppleFields,
    opts: { isEdit: boolean; skipSensitive: boolean },
  ): Promise<void> {
    await expect(this.page.getByTestId('apple-config-form-page')).toBeVisible()

    await this.fillField(this.page.getByTestId('apple-bundle-id-input'), fields.bundleId)
    await this.fillField(this.page.getByTestId('apple-issuer-id-input'), fields.issuerId)
    await this.fillField(this.page.getByTestId('apple-key-id-input'), fields.keyId)

    if (!opts.isEdit || !opts.skipSensitive) {
      await this.fillField(this.page.getByTestId('apple-private-key-p8-input'), fields.privateKeyP8)
    }

    // The backend rejects an empty non-secret row on save — only fill when provided.
    if (fields.appAppleId) {
      await this.fillField(this.page.getByTestId('apple-app-id-input'), fields.appAppleId)
    }

    await this.selectAppleEnvironment(fields.environment)

    await this.page.getByTestId('apple-config-page-submit-button').click()
    await this.page.waitForURL('**/payment-providers', { timeout: 15000 })
  }

  private async fillGoogleForm(
    fields: GoogleFields,
    opts: { isEdit: boolean; skipSensitive: boolean },
  ): Promise<void> {
    await expect(this.page.getByTestId('google-config-form-page')).toBeVisible()

    await this.fillField(this.page.getByTestId('google-package-name-input'), fields.packageName)

    if (!opts.isEdit || !opts.skipSensitive) {
      await this.fillField(
        this.page.getByTestId('google-service-account-json-input'),
        fields.serviceAccountJson,
      )
    }

    await this.page.getByTestId('google-config-page-submit-button').click()
    await this.page.waitForURL('**/payment-providers', { timeout: 15000 })
  }

  private async fillWechatForm(
    fields: WechatFields,
    opts: { isEdit: boolean; skipSensitive: boolean },
  ): Promise<void> {
    await expect(this.page.getByTestId('wechat-config-form-page')).toBeVisible()

    await this.fillField(this.page.getByTestId('wechat-app-id-input'), fields.appId)
    await this.fillField(this.page.getByTestId('wechat-mch-id-input'), fields.mchId)
    await this.fillField(this.page.getByTestId('wechat-serial-no-input'), fields.serialNo)
    await this.fillField(this.page.getByTestId('wechat-notify-url-input'), fields.notifyUrl)

    if (!opts.isEdit || !opts.skipSensitive) {
      await this.fillField(this.page.getByTestId('wechat-private-key-input'), fields.privateKeyPem)
      await this.fillField(this.page.getByTestId('wechat-v3-key-input'), fields.apiV3Key)
    }

    if (fields.platformPublicKeyPem) {
      await this.fillField(
        this.page.getByTestId('wechat-platform-public-key-input'),
        fields.platformPublicKeyPem,
      )
    }

    await this.page.getByTestId('wechat-config-page-submit-button').click()
    await this.page.waitForURL('**/payment-providers', { timeout: 15000 })
  }

  // Option accessible name is the localized label (locale-coupled and brittle); match the
  // stable data-value attribute exposed by the codebase SelectItem wrapper instead
  private async selectAppleEnvironment(environment: 'production' | 'sandbox'): Promise<void> {
    await this.smartClick(this.page.getByTestId('apple-environment-select-trigger'))
    await this.page
      .locator(`[role="option"][data-value="${environment}"]`)
      .click()
  }
}

export interface AppleFields {
  bundleId: string
  issuerId: string
  keyId: string
  /** .p8 private key (PEM): required on create, leave empty to keep on edit */
  privateKeyP8: string
  environment: 'production' | 'sandbox'
  /** App Apple ID: schema requires it for production, allows empty for sandbox; omit on edit to keep the loaded value */
  appAppleId?: string
}

export interface GoogleFields {
  packageName: string
  /** Service-account JSON: required on create, leave empty on edit */
  serviceAccountJson: string
}

export interface WechatFields {
  appId: string
  mchId: string
  serialNo: string
  /** Merchant private key PEM: required on create, leave empty on edit */
  privateKeyPem: string
  /** APIv3 key, exactly 32 chars: required on create, leave empty on edit */
  apiV3Key: string
  notifyUrl: string
  platformPublicKeyPem?: string
}
