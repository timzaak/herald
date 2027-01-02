import { Page, Locator, expect, type Response } from '@playwright/test'
import { SELECTORS } from '../selectors'
import { BasePage } from './base-page'
import type { UnifiedLogger } from 'playwright-unified-logger'

export interface TOTPConfigData {
  enabled: boolean
  force_enabled: boolean
}

export interface RegistrationConfigData {
  enabled: boolean
  require_email_verification: boolean
}

export interface OAuthProviderConfigData {
  providerType: 'google' | 'github' | 'facebook' | 'apple' | 'wechat' | 'wechat_miniprogram'
  clientId: string
  clientSecret: string
  scopes?: string[]
  enabled?: boolean
}

export interface EmailConfigFormData {
  provider: 'resend' | 'smtp'
  fromAddress: string
  resendApiKey?: string
  smtpHost?: string
  smtpPort?: string
  smtpEncryption?: 'starttls' | 'ssl'
  smtpUsername?: string
  smtpPassword?: string
}

export interface WhiteLabelBackgroundForm {
  type: 'image' | 'gradient'
  value: string
}

// Mirrors the frontend WhiteLabelConfigForm schema. All fields nullable — an empty/null
// value makes the public auth-page wrapper fall back to Herald defaults; background=null
// when the background-type select sits at 'none'.
export interface WhiteLabelFormValues {
  logoUrl: string | null
  accentColor: string | null
  background: WhiteLabelBackgroundForm | null
  footerText: string | null
  loginTitle: string | null
  loginSubtitle: string | null
  registerTitle: string | null
  registerSubtitle: string | null
}

// Mirrors frontend CustomDomainConfigForm; hostname is the custom login domain CNAME'd to cnameTarget
export interface CustomDomainFormValues {
  hostname: string
}

// Mirrors frontend EmailOtpConfigForm schema; snake_case matches the TOTPConfigData convention
export interface EmailOtpConfigData {
  enabled: boolean
  auto_register: boolean
}

// US-UA-001 dialog form fragment; enumOptions renders as newline-separated textarea lines.
// name is create-only — the edit form keeps it read-only (names are immutable).
export interface AttributeDefinitionFormData {
  name?: string
  displayName?: string
  valueType?: 'string' | 'integer' | 'decimal'
  maxLength?: string | null
  enumOptions?: string[] | null
  regex?: string | null
  required?: boolean
  multiValue?: boolean
  selfEditable?: boolean
  thirdPartyVisible?: boolean
}

export class SettingsPage extends BasePage {
  private readonly realmId: string

  readonly container: Locator
  readonly heading: Locator

  readonly totpTab: Locator
  readonly registrationTab: Locator
  readonly providersTab: Locator

  readonly totpEnabledSwitch: Locator
  readonly totpForceEnabledSwitch: Locator
  readonly totpSaveButton: Locator

  readonly allowRegistrationSwitch: Locator
  readonly requireEmailVerificationSwitch: Locator
  readonly registrationSaveButton: Locator

  readonly platformSignupTab: Locator
  readonly platformSignupEnabledSwitch: Locator
  readonly platformSignupSaveButton: Locator

  readonly welcomeEmailEnabledSwitch: Locator
  readonly welcomeEmailSaveButton: Locator
  readonly welcomeEmailReplyToInput: Locator

  readonly addProviderButton: Locator
  readonly providerTypeSelect: Locator
  readonly clientIdInput: Locator
  readonly clientSecretInput: Locator
  readonly scopesInput: Locator
  readonly enabledCheckbox: Locator
  readonly saveProviderButton: Locator
  readonly cancelProviderButton: Locator

  readonly emailTab: Locator
  readonly emailStatusBadge: Locator
  readonly emailStatusError: Locator
  readonly emailProviderResend: Locator
  readonly emailProviderSmtp: Locator
  readonly emailFromAddressInput: Locator
  readonly emailResendApiKeyInput: Locator
  readonly emailSmtpHostInput: Locator
  readonly emailSmtpPortInput: Locator
  readonly emailSmtpEncryptionSelect: Locator
  readonly emailSmtpUsernameInput: Locator
  readonly emailSmtpPasswordInput: Locator
  readonly emailTestRecipientInput: Locator
  readonly emailTestButton: Locator
  readonly emailTestError: Locator
  readonly emailTestSuccess: Locator
  readonly emailSaveButton: Locator
  readonly emailSaveError: Locator

  readonly whiteLabelTab: Locator
  readonly whiteLabelLogoUrlInput: Locator
  readonly whiteLabelAccentColorPicker: Locator
  readonly whiteLabelAccentColorInput: Locator
  readonly whiteLabelAccentWarning: Locator
  readonly whiteLabelBackgroundTypeSelect: Locator
  readonly whiteLabelBackgroundValueTextarea: Locator
  readonly whiteLabelFooterTextInput: Locator
  readonly whiteLabelLoginTitleInput: Locator
  readonly whiteLabelLoginSubtitleInput: Locator
  readonly whiteLabelRegisterTitleInput: Locator
  readonly whiteLabelRegisterSubtitleInput: Locator
  readonly whiteLabelDraftNotice: Locator
  readonly whiteLabelSaveDraftButton: Locator
  readonly whiteLabelPublishButton: Locator
  readonly whiteLabelDiscardDraftButton: Locator
  readonly whiteLabelRestoreButton: Locator
  readonly whiteLabelRestoreDialog: Locator
  readonly whiteLabelRestoreConfirmButton: Locator
  readonly whiteLabelPreviewLoginPanel: Locator
  readonly whiteLabelPreviewRegisterPanel: Locator

  readonly customDomainTab: Locator
  readonly customDomainHostnameInput: Locator
  readonly customDomainCnameGuidance: Locator
  readonly customDomainStatusCname: Locator
  readonly customDomainStatusTls: Locator
  readonly customDomainRefreshStatusButton: Locator
  readonly customDomainSaveButton: Locator

  // Per-row testids embed the item id, so row elements are scoped through externalMcpRow().
  readonly externalMcpTab: Locator
  readonly externalMcpPanel: Locator
  readonly externalMcpCreateButton: Locator
  readonly externalMcpList: Locator
  readonly externalMcpDialog: Locator
  readonly externalMcpUriInput: Locator
  readonly externalMcpDisplayNameInput: Locator
  readonly externalMcpScopeInput: Locator
  readonly externalMcpScopeAddButton: Locator
  readonly externalMcpSubmitButton: Locator

  // Email-OTP is not a standalone tab: the switches + save live in the `email` tab as an
  // `email-otp-section` sub-block of EmailConfigForm; navigation goes through email-tab.
  readonly emailOtpSection: Locator
  readonly emailOtpEnabledSwitch: Locator
  readonly emailOtpAutoRegisterSwitch: Locator
  readonly emailOtpSaveButton: Locator

  readonly smsTab: Locator
  readonly smsStatusBadge: Locator
  readonly smsMissingFields: Locator
  readonly smsProviderAliyun: Locator
  readonly smsAliyunAccessKeyIdInput: Locator
  readonly smsAliyunAccessKeySecretInput: Locator
  readonly smsAliyunSignNameInput: Locator
  readonly smsAliyunTemplateCodeInput: Locator
  readonly smsTestPhoneInput: Locator
  readonly smsTestSendButton: Locator
  readonly smsTestSuccess: Locator
  readonly smsSaveButton: Locator
  readonly phoneLoginSwitch: Locator
  readonly phoneLoginSaveButton: Locator

  // Standalone `ldap` tab; the form card root has no testid — the url input doubles as anchor
  readonly ldapTab: Locator
  readonly ldapEnabledSwitch: Locator
  readonly ldapUrlInput: Locator
  readonly ldapStarttlsSwitch: Locator
  readonly ldapBaseDnInput: Locator
  readonly ldapBindDnInput: Locator
  readonly ldapBindPasswordInput: Locator
  readonly ldapUserFilterInput: Locator
  readonly ldapMailAttributeInput: Locator
  readonly ldapSaveButton: Locator

  constructor(page: Page, logger?: UnifiedLogger, realmId: string = 'admin') {
    super(page, logger)
    this.realmId = realmId

    this.container = page.getByTestId('settings-page')
    this.heading = page.getByRole('heading', { name: 'Settings' })

    this.totpTab = page.getByTestId('totp-tab')
    this.registrationTab = page.getByTestId('registration-tab')
    this.providersTab = page.getByTestId('providers-tab')

    // The Switch component lacks aria-labelledby, so data-testid is the reliable selector
    this.totpEnabledSwitch = page.getByTestId('totp-enabled-switch')
    this.totpForceEnabledSwitch = page.getByTestId('totp-force-enabled-switch')

    this.totpSaveButton = page.getByTestId('totp-save-button')

    this.allowRegistrationSwitch = page.getByTestId('reg-enabled-switch')
    this.requireEmailVerificationSwitch = page.getByTestId('reg-require-email-switch')

    this.registrationSaveButton = page.getByTestId('reg-save-button')

    // Admin realm only (DEC-001/009): the tab trigger renders only when realmId === 'admin'
    this.platformSignupTab = page.getByTestId('platform-signup-tab')
    this.platformSignupEnabledSwitch = page.getByTestId('platform-signup-switch')
    this.platformSignupSaveButton = page.getByTestId('platform-signup-save-button')

    // US-WE-002 (admin realm only); testids derive from ConfigSwitchField id → `${id}-switch`
    this.welcomeEmailEnabledSwitch = page.getByTestId('welcome-email-switch')
    this.welcomeEmailSaveButton = page.getByTestId('welcome-email-save-button')
    this.welcomeEmailReplyToInput = page.getByTestId('welcome-email-reply-to-input')

    this.addProviderButton = page.getByTestId('add-provider-button')
    this.providerTypeSelect = page.getByTestId('oauth-provider-type-select')
    this.clientIdInput = page.getByTestId('oauth-client-id-input')
    this.clientSecretInput = page.getByTestId('oauth-client-secret-input')
    this.scopesInput = page.getByLabel('Scopes')
    this.enabledCheckbox = page.getByTestId('oauth-enabled-checkbox')
    this.saveProviderButton = page.getByTestId('oauth-save-provider-button')
    this.cancelProviderButton = page.getByTestId('oauth-cancel-provider-button')

    this.emailTab = page.getByTestId('email-tab')
    this.emailStatusBadge = page.getByTestId('email-config-status-badge')
    this.emailStatusError = page.getByTestId('email-status-error')
    this.emailProviderResend = page.getByTestId('email-provider-resend')
    this.emailProviderSmtp = page.getByTestId('email-provider-smtp')
    this.emailFromAddressInput = page.getByTestId('email-from-address-input')
    this.emailResendApiKeyInput = page.getByTestId('email-resend-api-key-input')
    this.emailSmtpHostInput = page.getByTestId('email-smtp-host-input')
    this.emailSmtpPortInput = page.getByTestId('email-smtp-port-input')
    this.emailSmtpEncryptionSelect = page.getByTestId('email-smtp-encryption-select')
    this.emailSmtpUsernameInput = page.getByTestId('email-smtp-username-input')
    this.emailSmtpPasswordInput = page.getByTestId('email-smtp-password-input')
    this.emailTestRecipientInput = page.getByTestId('email-test-recipient-input')
    this.emailTestButton = page.getByTestId('email-test-button')
    this.emailTestError = page.getByTestId('email-test-error')
    this.emailTestSuccess = page.getByTestId('email-test-success')
    this.emailSaveButton = page.getByTestId('email-save-button')
    this.emailSaveError = page.getByTestId('email-save-error')

    this.whiteLabelTab = page.getByTestId('white-label-tab')
    this.whiteLabelLogoUrlInput = page.getByTestId('white-label-logo-url')
    this.whiteLabelAccentColorPicker = page.getByTestId('white-label-accent-color-picker')
    this.whiteLabelAccentColorInput = page.getByTestId('white-label-accent-color')
    this.whiteLabelAccentWarning = page.getByTestId('white-label-accent-warning')
    this.whiteLabelBackgroundTypeSelect = page.getByTestId('white-label-background-type')
    this.whiteLabelBackgroundValueTextarea = page.getByTestId('white-label-background-value')
    this.whiteLabelFooterTextInput = page.getByTestId('white-label-footer-text')
    this.whiteLabelLoginTitleInput = page.getByTestId('white-label-login-title')
    this.whiteLabelLoginSubtitleInput = page.getByTestId('white-label-login-subtitle')
    this.whiteLabelRegisterTitleInput = page.getByTestId('white-label-register-title')
    this.whiteLabelRegisterSubtitleInput = page.getByTestId('white-label-register-subtitle')
    this.whiteLabelDraftNotice = page.getByTestId('white-label-draft-notice')
    this.whiteLabelSaveDraftButton = page.getByTestId('white-label-save-draft')
    this.whiteLabelPublishButton = page.getByTestId('white-label-publish')
    this.whiteLabelDiscardDraftButton = page.getByTestId('white-label-discard-draft')
    this.whiteLabelRestoreButton = page.getByTestId('white-label-restore')
    this.whiteLabelRestoreDialog = page.getByTestId('white-label-restore-dialog')
    this.whiteLabelRestoreConfirmButton = page.getByTestId('white-label-restore-confirm')
    this.whiteLabelPreviewLoginPanel = page.getByTestId('white-label-preview-login-panel')
    this.whiteLabelPreviewRegisterPanel = page.getByTestId('white-label-preview-register-panel')

    this.customDomainTab = page.getByTestId('custom-domain-tab')
    this.customDomainHostnameInput = page.getByTestId('custom-domain-hostname')
    this.customDomainCnameGuidance = page.getByTestId('custom-domain-cname-guidance')
    this.customDomainStatusCname = page.getByTestId('custom-domain-status-cname')
    this.customDomainStatusTls = page.getByTestId('custom-domain-status-tls')
    this.customDomainRefreshStatusButton = page.getByTestId('custom-domain-refresh-status')
    this.customDomainSaveButton = page.getByTestId('custom-domain-save')

    this.externalMcpTab = page.getByTestId('external-mcp-tab')
    this.externalMcpPanel = page.getByTestId('external-mcp-resources-panel')
    this.externalMcpCreateButton = page.getByTestId('create-external-mcp-resource-button')
    this.externalMcpList = page.getByTestId('external-mcp-resources-list')
    this.externalMcpDialog = page.getByTestId('external-mcp-resource-dialog')
    this.externalMcpUriInput = page.getByTestId('external-mcp-uri-input')
    this.externalMcpDisplayNameInput = page.getByTestId('external-mcp-display-name-input')
    this.externalMcpScopeInput = page.getByTestId('external-mcp-scope-input-field')
    this.externalMcpScopeAddButton = page.getByTestId('external-mcp-scope-add-button')
    this.externalMcpSubmitButton = page.getByTestId('external-mcp-submit-button')

    this.emailOtpSection = page.getByTestId('email-otp-section')
    this.emailOtpEnabledSwitch = page.getByTestId('email-otp-enabled-switch')
    this.emailOtpAutoRegisterSwitch = page.getByTestId('email-otp-auto-register-switch')
    this.emailOtpSaveButton = page.getByTestId('email-otp-save-button')

    this.smsTab = page.locator(SELECTORS.phoneOtp.smsTab)
    this.smsStatusBadge = page.locator(SELECTORS.phoneOtp.smsStatusBadge)
    this.smsMissingFields = page.locator(SELECTORS.phoneOtp.smsMissingFields)
    this.smsProviderAliyun = page.locator(SELECTORS.phoneOtp.smsProviderAliyun)
    this.smsAliyunAccessKeyIdInput = page.locator(SELECTORS.phoneOtp.smsAliyunAccessKeyIdInput)
    this.smsAliyunAccessKeySecretInput = page.locator(
      SELECTORS.phoneOtp.smsAliyunAccessKeySecretInput
    )
    this.smsAliyunSignNameInput = page.locator(SELECTORS.phoneOtp.smsAliyunSignNameInput)
    this.smsAliyunTemplateCodeInput = page.locator(SELECTORS.phoneOtp.smsAliyunTemplateCodeInput)
    this.smsTestPhoneInput = page.locator(SELECTORS.phoneOtp.smsTestPhoneInput)
    this.smsTestSendButton = page.locator(SELECTORS.phoneOtp.smsTestSendButton)
    this.smsTestSuccess = page.locator(SELECTORS.phoneOtp.smsTestSuccess)
    this.smsSaveButton = page.locator(SELECTORS.phoneOtp.smsSaveButton)
    this.phoneLoginSwitch = page.locator(SELECTORS.phoneOtp.phoneLoginSwitch)
    this.phoneLoginSaveButton = page.locator(SELECTORS.phoneOtp.phoneLoginSaveButton)

    this.ldapTab = page.locator(SELECTORS.ldap.settingsTab)
    this.ldapEnabledSwitch = page.locator(SELECTORS.ldap.enabledSwitch)
    this.ldapUrlInput = page.locator(SELECTORS.ldap.urlInput)
    this.ldapStarttlsSwitch = page.locator(SELECTORS.ldap.starttlsSwitch)
    this.ldapBaseDnInput = page.locator(SELECTORS.ldap.baseDnInput)
    this.ldapBindDnInput = page.locator(SELECTORS.ldap.bindDnInput)
    this.ldapBindPasswordInput = page.locator(SELECTORS.ldap.bindPasswordInput)
    this.ldapUserFilterInput = page.locator(SELECTORS.ldap.userFilterInput)
    this.ldapMailAttributeInput = page.locator(SELECTORS.ldap.mailAttributeInput)
    this.ldapSaveButton = page.locator(SELECTORS.ldap.saveButton)
  }

  async goto(): Promise<void> {
    // 通过点击侧边栏菜单导航，避免权限加载的时序问题
    const settingsMenuLink = this.page.locator(SELECTORS.sidebar.menuSettings)
    await this.smartClick(settingsMenuLink)

    await this.waitForReady()
  }

  async waitForReady(): Promise<void> {
    await expect(this.container).toBeVisible()
    await expect(this.heading).toBeVisible()
  }

  // Direct URL navigation: a stale cached admin-web-console credential-switch error in the
  // React Query cache can block settings-page from rendering after in-console scenarios;
  // a fresh remount clears it. Do NOT clear the cache via __REACT_QUERY_CLIENT__.clear() —
  // that drops the session (refresh token removed from storage) and lands on the login page.
  async gotoDirect(): Promise<void> {
    const BASE_URL = process.env.BASE_URL || 'http://localhost:3000'
    // domcontentloaded (not networkidle): persistent SPA connections make networkidle flake-timeout;
    // waitForReady() is the actual readiness gate
    await this.page.goto(`${BASE_URL}/${this.realmId}/manage/settings`, { waitUntil: 'domcontentloaded' })
    await this.waitForReady()
  }

  async switchToTOTPTab(): Promise<void> {
    await this.smartClick(this.totpTab)

    await expect(this.totpEnabledSwitch).toBeVisible({ timeout: 10000 })

    await this.page.waitForLoadState('networkidle')
  }

  async switchToRegistrationTab(): Promise<void> {
    await this.smartClick(this.registrationTab)

    await expect(this.allowRegistrationSwitch).toBeVisible({ timeout: 10000 })

    await this.page.waitForLoadState('networkidle')
  }

  async switchToEmailTab(): Promise<void> {
    await this.smartClick(this.emailTab)

    await expect(this.emailSaveButton).toBeVisible({ timeout: 10000 })

    await this.page.waitForLoadState('networkidle')
  }

  async configureResend(config: EmailConfigFormData): Promise<void> {
    await this.smartClick(this.emailProviderResend)

    await expect(this.emailResendApiKeyInput).toBeVisible({ timeout: 5000 })

    await this.fillField(this.emailFromAddressInput, config.fromAddress)

    if (config.resendApiKey) {
      await this.fillField(this.emailResendApiKeyInput, config.resendApiKey)
    }
  }

  async configureSmtp(config: EmailConfigFormData): Promise<void> {
    await this.smartClick(this.emailProviderSmtp)

    await expect(this.emailSmtpHostInput).toBeVisible({ timeout: 5000 })

    await this.fillField(this.emailFromAddressInput, config.fromAddress)

    if (config.smtpHost) {
      await this.fillField(this.emailSmtpHostInput, config.smtpHost)
    }

    if (config.smtpPort) {
      await this.fillField(this.emailSmtpPortInput, config.smtpPort)
    }

    if (config.smtpEncryption) {
      await this.smartClick(this.emailSmtpEncryptionSelect)
      const option = this.page.getByRole('option', { name: config.smtpEncryption === 'starttls' ? 'STARTTLS' : 'SSL', exact: true })
      await this.smartClick(option)
    }

    if (config.smtpUsername) {
      await this.fillField(this.emailSmtpUsernameInput, config.smtpUsername)
    }

    if (config.smtpPassword) {
      await this.fillField(this.emailSmtpPasswordInput, config.smtpPassword)
    }
  }

  async saveEmailConfig(): Promise<void> {
    await this.smartClick(this.emailSaveButton)

    await expect(async () => {
      const buttonText = await this.emailSaveButton.textContent()
      expect(buttonText).toBe('Save')
    }).toPass({ timeout: 15000 })
  }

  async sendTestEmail(recipient: string): Promise<void> {
    await this.fillField(this.emailTestRecipientInput, recipient)
    await this.smartClick(this.emailTestButton)
  }

  async getEmailStatusBadgeText(): Promise<string> {
    return await this.getText(this.emailStatusBadge)
  }

  async isEmailConfigured(): Promise<boolean> {
    const text = await this.getEmailStatusBadgeText()
    return text.toLowerCase().includes('configured') && !text.toLowerCase().includes('not configured')
  }

  async enableTOTP(): Promise<void> {
    await this.setCheckbox(this.totpEnabledSwitch, true)
  }

  async disableTOTP(): Promise<void> {
    await this.setCheckbox(this.totpEnabledSwitch, false)
  }

  async enableForceTOTP(): Promise<void> {
    await this.setCheckbox(this.totpForceEnabledSwitch, true)
  }

  async disableForceTOTP(): Promise<void> {
    await this.setCheckbox(this.totpForceEnabledSwitch, false)
  }

  // Button text returning to 'Save' is the completion signal (POST response capture proved unreliable)
  async saveTOTPConfig(): Promise<void> {
    await this.smartClick(this.totpSaveButton)

    await expect(async () => {
      const buttonText = await this.totpSaveButton.textContent()
      expect(buttonText).toBe('Save')
    }).toPass({ timeout: 15000 })
  }

  async getTOTPConfig(): Promise<TOTPConfigData> {
    const enabled = await this.totpEnabledSwitch.isChecked()
    const force_enabled = await this.totpForceEnabledSwitch.isChecked()

    return { enabled, force_enabled }
  }

  async verifyTOTPConfig(expected: TOTPConfigData): Promise<void> {
    const actual = await this.getTOTPConfig()

    expect(actual.enabled).toBe(expected.enabled)
    expect(actual.force_enabled).toBe(expected.force_enabled)
  }

  async allowRegistration(): Promise<void> {
    await this.setSwitch(this.allowRegistrationSwitch, true)
  }

  async disallowRegistration(): Promise<void> {
    await this.setSwitch(this.allowRegistrationSwitch, false)
  }

  async requireEmailVerification(): Promise<void> {
    await this.setSwitch(this.requireEmailVerificationSwitch, true)
  }

  async disableEmailVerification(): Promise<void> {
    await this.setSwitch(this.requireEmailVerificationSwitch, false)
  }

  // Page reloads after save (tab resets to default TOTP); wait for navigation, re-select the tab
  async saveRegistrationConfig(): Promise<void> {
    await this.smartClick(this.registrationSaveButton)

    await this.page.waitForLoadState('networkidle')

    await this.switchToRegistrationTab()

    await expect(async () => {
      const buttonText = await this.registrationSaveButton.textContent()
      expect(buttonText).toBe('Save')
    }).toPass({ timeout: 15000 })
  }

  async getRegistrationConfig(): Promise<RegistrationConfigData> {
    // Read Radix data-state (not isChecked()) to avoid a mid-toggle read
    const enabledState = await this.allowRegistrationSwitch.getAttribute('data-state')
    const requireEmailState = await this.requireEmailVerificationSwitch.getAttribute('data-state')
    const enabled = enabledState === 'checked'
    const require_email_verification = requireEmailState === 'checked'

    return { enabled, require_email_verification }
  }

  async verifyRegistrationConfig(expected: RegistrationConfigData): Promise<void> {
    const actual = await this.getRegistrationConfig()

    expect(actual.enabled).toBe(expected.enabled)
    expect(actual.require_email_verification).toBe(expected.require_email_verification)
  }

  // Retry wrapper handles Vite dev mode reloads during tab switching
  async switchToProvidersTab(): Promise<void> {
    await expect(async () => {
      const isSelected = await this.providersTab.getAttribute('aria-selected')

      if (isSelected !== 'true') {
        await this.smartClick(this.providersTab)
      }

      await expect(async () => {
        const selected = await this.providersTab.getAttribute('aria-selected')
        expect(selected).toBe('true')
      }).toPass({ timeout: 5000 })

      const tabPanel = this.page.getByRole('tabpanel', { name: 'Providers' })
      await expect(tabPanel).toBeVisible({ timeout: 5000 })

      await expect(this.addProviderButton).toBeVisible({ timeout: 5000 })
    }).toPass({ timeout: 15000 })

    // tabpanel + add-button are a stronger readiness signal than networkidle, which
    // flake-times-out under persistent network activity even when the switch succeeded
  }

  // Success condition = provider visible in the list (not the POST response, which
  // page reloads can swallow)
  async addProvider(config: OAuthProviderConfigData): Promise<void> {
    await this.switchToProvidersTab()

    const tabPanel = this.page.getByRole('tabpanel', { name: 'Providers' })
    await expect(tabPanel).toBeVisible({ timeout: 5000 })

    await expect(async () => {
      const isVisible = await this.addProviderButton.isVisible()
      const isEnabled = await this.addProviderButton.isEnabled()
      expect(isVisible).toBeTruthy()
      expect(isEnabled).toBeTruthy()
    }).toPass({ timeout: 5000 })

    await this.smartClick(this.addProviderButton)

    await expect(this.providerTypeSelect).toBeVisible({ timeout: 5000 })

    await this.page.waitForLoadState('networkidle')

    await this.smartClick(this.providerTypeSelect)
    // Exact match avoids 'wechat' matching both 'WeChat' and 'WeChat Mini Program'
    const displayName = this.getProviderDisplayName(config.providerType)
    await this.page.getByRole('option', { name: displayName, exact: true }).click()
    await this.fillField(this.clientIdInput, config.clientId)
    await this.fillField(this.clientSecretInput, config.clientSecret)

    if (config.enabled !== undefined) {
      const isEnabled = await this.enabledCheckbox.isChecked()
      if (isEnabled !== config.enabled) {
        await this.smartClick(this.enabledCheckbox)
      }
    }

    // TanStack Form canSubmit must be true before the click submits
    await expect(async () => {
      const isDisabled = await this.saveProviderButton.isDisabled()
      expect(isDisabled).toBeFalsy()
    }).toPass({ timeout: 5000 })

    await this.smartClick(this.saveProviderButton)

    await expect(this.providerTypeSelect).not.toBeVisible({ timeout: 5000 })

    await this.page.waitForLoadState('networkidle')

    await this.switchToProvidersTab()

    await this.waitForProviderInList(config.providerType, { timeout: 15000 })
  }

  async toggleProvider(providerType: string): Promise<void> {
    const providerRow = this.getProviderRow(providerType)
    const toggleButton = providerRow.getByTestId(`provider-toggle-button-${providerType}`)

    await expect(toggleButton).toBeVisible({ timeout: 10000 })

    await this.smartClick(toggleButton)

    // Disabling an enabled provider asks for confirmation before revoking its
    // access; enabling toggles directly. Confirm the dialog when it appears
    // (its action button is the dialog's last footer button, no own testid).
    const disableConfirm = this.page
      .locator('[data-testid="disable-provider-dialog"] button')
      .last()
    const dialogShown = await disableConfirm
      .waitFor({ state: 'visible', timeout: 3000 })
      .then(() => true)
      .catch(() => false)
    if (dialogShown) {
      await this.smartClick(disableConfirm)
    }

    await this.page.waitForTimeout(2000)
  }

  async editProvider(providerType: string, config: Partial<OAuthProviderConfigData>): Promise<void> {
    const providerRow = this.getProviderRow(providerType)

    const editButton = providerRow.getByTestId(`provider-edit-button-${providerType}`)
    await this.smartClick(editButton)

    await expect(this.providerTypeSelect).toBeVisible({ timeout: 5000 })

    await this.page.waitForLoadState('networkidle')

    if (config.clientId !== undefined) {
      await this.clientIdInput.clear()
      // type() (not fill()) to ensure React onChange fires per keystroke
      await this.clientIdInput.type(config.clientId)
      await this.page.waitForTimeout(500)
    }

    if (config.clientSecret !== undefined && config.clientSecret !== '') {
      await this.fillField(this.clientSecretInput, config.clientSecret)
    }

    if (config.scopes !== undefined && config.scopes.length > 0) {
      await this.fillField(this.scopesInput, config.scopes.join(', '))
    }

    if (config.enabled !== undefined) {
      const isEnabled = await this.enabledCheckbox.isChecked()
      if (isEnabled !== config.enabled) {
        await this.smartClick(this.enabledCheckbox)
      }
    }

    await expect(async () => {
      const isDisabled = await this.saveProviderButton.isDisabled()
      expect(isDisabled).toBeFalsy()
    }).toPass({ timeout: 5000 })

    await this.smartClick(this.saveProviderButton)

    await expect(this.providerTypeSelect).not.toBeVisible({ timeout: 3000 })

    await this.page.waitForLoadState('networkidle')

    const isActive = await this.providersTab.getAttribute('aria-selected')
    if (isActive !== 'true') {
      await this.switchToProvidersTab()
    }

    await this.waitForProviderInList(providerType, { timeout: 15000 })
  }

  async deleteProvider(providerType: string): Promise<void> {
    const providerRow = this.getProviderRow(providerType)

    const deleteButton = providerRow.getByTestId(`provider-delete-button-${providerType}`)
    await this.smartClick(deleteButton)

    const confirmDeleteButton = this.page.getByTestId('provider-delete-confirm-button')
    await this.smartClick(confirmDeleteButton)

    await this.waitForProviderNotInList(providerType, { timeout: 15000 })
  }

  // waitFor() (not isVisible()): visibility checks can false-negative when the element is offscreen
  async providerExists(providerType: string): Promise<boolean> {
    try {
      await this.page.getByTestId(`provider-row-${providerType}`).waitFor({ timeout: 5000 })
      return true
    } catch {
      return false
    }
  }

  async getProviderStatus(providerType: string): Promise<boolean> {
    const providerRow = this.getProviderRow(providerType)
    const statusBadge = providerRow.getByTestId(`provider-status-${providerType}`)
    const text = await statusBadge.textContent()
    return text === 'Enabled'
  }

  async getClientId(providerType: string): Promise<string | null> {
    const providerRow = this.getProviderRow(providerType)
    const clientIdElement = providerRow.getByTestId(`provider-client-id-${providerType}`)
    await expect(clientIdElement).toBeVisible({ timeout: 10000 })
    const text = await clientIdElement.textContent()
    // Label casing drifted over time ("clientId:" vs "Client ID:") — match
    // case-insensitively and allow the space inside "Client ID".
    const match = text?.match(/client\s*id:\s*(.+)/i)
    return match ? match[1] : null
  }

  async getClientIds(): Promise<string[]> {
    const elements = await this.page.locator('[data-testid^="provider-client-id-"]').all()
    const ids = await Promise.all(elements.map(async el => {
      const text = await el.textContent()
      const match = text?.match(/clientId:\s*(.+)/)
      return match ? match[1] : null
    }))
    return ids.filter((id): id is string => id !== null && id !== undefined)
  }

  // Drives white-label-config-form: background is a {type,value} object edited via a type
  // select + conditional value textarea (renders only when type !== 'none')

  async switchToWhiteLabelTab(): Promise<void> {
    await this.smartClick(this.whiteLabelTab)

    await expect(this.whiteLabelSaveDraftButton).toBeVisible({ timeout: 10000 })

    await this.page.waitForLoadState('networkidle')
  }

  // Only provided fields touched; background: null clears it (selects 'none')
  async fillWhiteLabelForm(values: Partial<WhiteLabelFormValues>): Promise<void> {
    // null clears a field (schema: null === unset); coerced to '' for fill(); undefined leaves untouched
    if (values.logoUrl !== undefined) {
      await this.fillField(this.whiteLabelLogoUrlInput, values.logoUrl ?? '')
    }

    if (values.accentColor !== undefined) {
      // Drive the hex text input, not the native picker (resilient to picker popovers)
      await this.fillField(this.whiteLabelAccentColorInput, values.accentColor ?? '')
    }

    if (values.background !== undefined) {
      await this.selectBackgroundValue(values.background)
    }

    if (values.footerText !== undefined) {
      await this.fillField(this.whiteLabelFooterTextInput, values.footerText ?? '')
    }

    if (values.loginTitle !== undefined) {
      await this.fillField(this.whiteLabelLoginTitleInput, values.loginTitle ?? '')
    }

    if (values.loginSubtitle !== undefined) {
      await this.fillField(this.whiteLabelLoginSubtitleInput, values.loginSubtitle ?? '')
    }

    if (values.registerTitle !== undefined) {
      await this.fillField(this.whiteLabelRegisterTitleInput, values.registerTitle ?? '')
    }

    if (values.registerSubtitle !== undefined) {
      await this.fillField(this.whiteLabelRegisterSubtitleInput, values.registerSubtitle ?? '')
    }
  }

  // Idle = button re-enabled (idle label is localized, so not asserted verbatim)
  async saveDraft(): Promise<void> {
    await this.smartClick(this.whiteLabelSaveDraftButton)

    await expect(async () => {
      const disabled = await this.whiteLabelSaveDraftButton.isDisabled()
      expect(disabled).toBeFalsy()
    }).toPass({ timeout: 15000 })
    await this.page.waitForLoadState('networkidle')
  }

  async publish(): Promise<void> {
    await this.smartClick(this.whiteLabelPublishButton)

    await expect(async () => {
      const disabled = await this.whiteLabelPublishButton.isDisabled()
      expect(disabled).toBeFalsy()
    }).toPass({ timeout: 15000 })
    await this.page.waitForLoadState('networkidle')
  }

  // Button is disabled when no draft exists — callers must ensure a draft is present
  async discardDraft(): Promise<void> {
    await this.smartClick(this.whiteLabelDiscardDraftButton)

    await expect(async () => {
      const disabled = await this.whiteLabelDiscardDraftButton.isDisabled()
      expect(disabled).toBeFalsy()
    }).toPass({ timeout: 15000 })
    await this.page.waitForLoadState('networkidle')
  }

  async restore(): Promise<void> {
    await this.smartClick(this.whiteLabelRestoreButton)
    await expect(this.whiteLabelRestoreDialog).toBeVisible({ timeout: 5000 })

    await this.smartClick(this.whiteLabelRestoreConfirmButton)

    await expect(this.whiteLabelRestoreDialog).toBeHidden({ timeout: 15000 })
    await expect(async () => {
      const disabled = await this.whiteLabelRestoreButton.isDisabled()
      expect(disabled).toBeFalsy()
    }).toPass({ timeout: 15000 })
    await this.page.waitForLoadState('networkidle')
  }

  async hasDraftNotice(): Promise<boolean> {
    return await this.whiteLabelDraftNotice.isVisible().catch(() => false)
  }

  async hasAccentWarning(): Promise<boolean> {
    return await this.whiteLabelAccentWarning.isVisible().catch(() => false)
  }

  // Background reconstructed from the type select + value textarea: `none` yields null
  async getFormValues(): Promise<WhiteLabelFormValues> {
    const logoUrl = (await this.whiteLabelLogoUrlInput.inputValue().catch(() => '')) || null
    const accentColor = (await this.whiteLabelAccentColorInput.inputValue().catch(() => '')) || null
    const footerText = (await this.whiteLabelFooterTextInput.inputValue().catch(() => '')) || null
    const loginTitle = (await this.whiteLabelLoginTitleInput.inputValue().catch(() => '')) || null
    const loginSubtitle = (await this.whiteLabelLoginSubtitleInput.inputValue().catch(() => '')) || null
    const registerTitle = (await this.whiteLabelRegisterTitleInput.inputValue().catch(() => '')) || null
    const registerSubtitle = (await this.whiteLabelRegisterSubtitleInput.inputValue().catch(() => '')) || null

    const background = await this.readBackgroundValue()

    return {
      logoUrl,
      accentColor,
      background,
      footerText,
      loginTitle,
      loginSubtitle,
      registerTitle,
      registerSubtitle,
    }
  }

  // Teardown helper: white-label has no DB-side demo helper, so clear every field in-page and
  // publish (publish, not save-draft, avoids a dangling draft notice for the next run).
  // Callers must already be logged in as the realm's admin on the Settings page.
  async resetWhiteLabelConfig(): Promise<void> {
    try {
      await this.switchToWhiteLabelTab()

      await this.fillWhiteLabelForm({
        logoUrl: '',
        accentColor: '',
        background: null,
        footerText: '',
        loginTitle: '',
        loginSubtitle: '',
        registerTitle: '',
        registerSubtitle: '',
      })

      await this.publish()
    } catch (error) {
      // Teardown must never hard-fail the test run; log and continue.
      console.warn(`[SettingsPage] resetWhiteLabelConfig failed for realm "${this.realmId}":`, error)
    }
  }

  // Single hostname field + Save (PUT writes hostname + host→realm mapping in one step); no
  // draft lifecycle. The CNAME guidance panel renders the configured cname_target (demo.toml).
  async switchToCustomDomainTab(): Promise<void> {
    await this.smartClick(this.customDomainTab)

    await expect(this.customDomainSaveButton).toBeVisible({ timeout: 10000 })

    await this.page.waitForLoadState('networkidle')
  }

  async fillCustomDomainForm(values: Partial<CustomDomainFormValues>): Promise<void> {
    if (values.hostname !== undefined) {
      await this.fillField(this.customDomainHostnameInput, values.hostname ?? '')
    }
  }

  // Waits for the actual PUT response, not button-idle: callers read published.hostname via a
  // direct GET right after, and button-idle can race the backend commit sequence.
  async saveCustomDomain(): Promise<void> {
    const saveResponse = this.page
      .waitForResponse(
        (r) =>
          /\/api\/realms\/[^/]+\/config\/custom-domain$/.test(r.url()) &&
          r.request().method() === 'PUT',
        { timeout: 15000 },
      )
      .then((r) => r)
    await this.smartClick(this.customDomainSaveButton)
    await expect((await saveResponse).ok(), 'save PUT must succeed').toBeTruthy()

    await expect(async () => {
      const disabled = await this.customDomainSaveButton.isDisabled()
      expect(disabled).toBeFalsy()
    }).toPass({ timeout: 15000 })
    await this.page.waitForLoadState('networkidle')
  }

  // Panel renders the configured cnameTarget; tests assert it is non-empty
  async getCnameGuidanceText(): Promise<string> {
    await expect(this.customDomainCnameGuidance).toBeVisible({ timeout: 10000 })
    return (await this.customDomainCnameGuidance.textContent()) || ''
  }

  async getCustomDomainFormValues(): Promise<CustomDomainFormValues> {
    const hostname = (await this.customDomainHostnameInput.inputValue().catch(() => '')) || ''
    return { hostname }
  }

  // Best-effort teardown: saving empty hostname ({hostname: null}) removes all mapping rows
  async resetCustomDomainConfig(): Promise<void> {
    try {
      await this.switchToCustomDomainTab()
      await this.fillCustomDomainForm({ hostname: null })
      await this.saveCustomDomain()
    } catch (error) {
      // Teardown must never hard-fail the test run; log and continue.
      console.warn(`[SettingsPage] resetCustomDomainConfig failed for realm "${this.realmId}":`, error)
    }
  }

  // Email-OTP controls live in the `email` tab's email-otp-section (only when onSaveEmailOtp
  // is wired); method name retained for call-site compatibility
  async switchToEmailOtpTab(): Promise<void> {
    await this.switchToEmailTab()

    await expect(this.emailOtpSection).toBeVisible({ timeout: 10000 })
  }

  // setSwitch (not setCheckbox): Radix switch force-clicks can stall data-state flips
  async enableEmailOtp(): Promise<void> {
    await this.setSwitch(this.emailOtpEnabledSwitch, true)
  }

  async disableEmailOtp(): Promise<void> {
    await this.setSwitch(this.emailOtpEnabledSwitch, false)
  }

  async enableAutoRegister(): Promise<void> {
    await this.setSwitch(this.emailOtpAutoRegisterSwitch, true)
  }

  async disableAutoRegister(): Promise<void> {
    await this.setSwitch(this.emailOtpAutoRegisterSwitch, false)
  }

  async saveEmailOtpConfig(): Promise<void> {
    await this.smartClick(this.emailOtpSaveButton)

    await expect(async () => {
      const buttonText = await this.emailOtpSaveButton.textContent()
      expect(buttonText).toBe('Save')
    }).toPass({ timeout: 15000 })
  }

  async getEmailOtpConfig(): Promise<EmailOtpConfigData> {
    const enabledState = await this.emailOtpEnabledSwitch.getAttribute('data-state')
    const autoRegisterState = await this.emailOtpAutoRegisterSwitch.getAttribute('data-state')
    const enabled = enabledState === 'checked'
    const auto_register = autoRegisterState === 'checked'

    return { enabled, auto_register }
  }

  // Best-effort teardown: disable both switches + save (mirrors resetWhiteLabelConfig try/catch)
  async resetEmailOtpConfig(): Promise<void> {
    try {
      await this.switchToEmailOtpTab()
      await this.disableEmailOtp()
      await this.disableAutoRegister()
      await this.saveEmailOtpConfig()
    } catch (error) {
      // Teardown must never hard-fail the test run; log and continue.
      console.warn(`[SettingsPage] resetEmailOtpConfig failed for realm "${this.realmId}":`, error)
    }
  }

  async switchToSmsTab(): Promise<void> {
    await this.smartClick(this.smsTab)
    await expect(this.smsSaveButton).toBeVisible({ timeout: 10000 })
    await this.page.waitForLoadState('networkidle')
  }

  // Real KV write on save; credential values only need to be non-empty for
  // sms_status.configured to flip true
  async configureAliyunSms(config: {
    accessKeyId: string
    accessKeySecret: string
    signName: string
    templateCode: string
  }): Promise<void> {
    await this.smartClick(this.smsProviderAliyun)
    await expect(this.smsAliyunAccessKeyIdInput).toBeVisible({ timeout: 5000 })

    await this.fillField(this.smsAliyunAccessKeyIdInput, config.accessKeyId)
    await this.fillField(this.smsAliyunAccessKeySecretInput, config.accessKeySecret)
    await this.fillField(this.smsAliyunSignNameInput, config.signName)
    await this.fillField(this.smsAliyunTemplateCodeInput, config.templateCode)
  }

  async saveSmsConfig(): Promise<void> {
    const saved = this.page.waitForResponse(response =>
      new URL(response.url()).pathname === '/api/configs/batch'
      && response.request().method() === 'POST'
    )
    await this.smartClick(this.smsSaveButton)
    expect((await saved).ok(), 'SMS channel configuration must persist').toBe(true)
  }

  async getSmsStatusBadgeText(): Promise<string> {
    return await this.getText(this.smsStatusBadge)
  }

  async isSmsConfigured(): Promise<boolean> {
    const text = await this.getSmsStatusBadgeText()
    return text.toLowerCase().includes('configured') && !text.toLowerCase().includes('not configured')
  }

  // Demo intercepts /api/configs/sms/test at the browser layer; the real send would fail on fake credentials
  async sendTestSms(recipient: string): Promise<void> {
    await this.fillField(this.smsTestPhoneInput, recipient)
    await this.smartClick(this.smsTestSendButton)
  }

  // Fail-closed: requires the SMS channel to read configured (UI keeps the switch disabled otherwise)
  async enablePhoneLogin(): Promise<void> {
    await this.setSwitch(this.phoneLoginSwitch, true)
  }

  async disablePhoneLogin(): Promise<void> {
    await this.setSwitch(this.phoneLoginSwitch, false)
  }

  async savePhoneLoginConfig(): Promise<void> {
    const saved = this.page.waitForResponse(response =>
      new URL(response.url()).pathname === `/api/realms/${this.realmId}/config/phone-login`
      && response.request().method() === 'PUT'
    )
    await this.smartClick(this.phoneLoginSaveButton)
    expect((await saved).ok(), 'Phone-login configuration must persist').toBe(true)
  }

  async switchToLdapTab(): Promise<void> {
    await this.smartClick(this.ldapTab)
    await expect(this.ldapUrlInput).toBeVisible({ timeout: 10000 })
  }

  // Enable switch driven separately via setLdapEnabled (its gate semantics —
  // enable with a bindDn requires a stored password — deserve an explicit step)
  async fillLdapConfig(values: {
    url?: string
    baseDn?: string
    bindDn?: string
    bindPassword?: string
    userFilter?: string
    mailAttribute?: string
  }): Promise<void> {
    if (values.url !== undefined) {
      await this.fillField(this.ldapUrlInput, values.url)
    }
    if (values.baseDn !== undefined) {
      await this.fillField(this.ldapBaseDnInput, values.baseDn)
    }
    if (values.bindDn !== undefined) {
      await this.fillField(this.ldapBindDnInput, values.bindDn)
    }
    if (values.bindPassword !== undefined) {
      await this.fillField(this.ldapBindPasswordInput, values.bindPassword)
    }
    if (values.userFilter !== undefined) {
      await this.fillField(this.ldapUserFilterInput, values.userFilter)
    }
    if (values.mailAttribute !== undefined) {
      await this.fillField(this.ldapMailAttributeInput, values.mailAttribute)
    }
  }

  // Password reads as '' — the stored value is masked server-side and never echoed back
  async getLdapFormValues(): Promise<{
    url: string
    baseDn: string
    bindDn: string
    bindPassword: string
    userFilter: string
    mailAttribute: string
    enabled: boolean
  }> {
    return {
      url: await this.ldapUrlInput.inputValue(),
      baseDn: await this.ldapBaseDnInput.inputValue(),
      bindDn: await this.ldapBindDnInput.inputValue(),
      bindPassword: await this.ldapBindPasswordInput.inputValue(),
      userFilter: await this.ldapUserFilterInput.inputValue(),
      mailAttribute: await this.ldapMailAttributeInput.inputValue(),
      enabled: await this.isLdapEnabled(),
    }
  }

  async isLdapEnabled(): Promise<boolean> {
    const state = await this.ldapEnabledSwitch.getAttribute('data-state')
    return state === 'checked'
  }

  // Locked off while the URL is ldaps:// (TLS comes from the scheme; StartTLS is
  // redundant and backend-rejected)
  async isLdapStarttlsLocked(): Promise<boolean> {
    return this.ldapStarttlsSwitch.isDisabled()
  }

  async setLdapEnabled(enabled: boolean): Promise<void> {
    await this.setSwitch(this.ldapEnabledSwitch, enabled)
  }

  async saveLdapConfig(): Promise<void> {
    await this.smartClick(this.ldapSaveButton)

    await expect(async () => {
      const buttonText = await this.ldapSaveButton.textContent()
      expect(buttonText).toBe('Save')
    }).toPass({ timeout: 15000 })
  }

  // platform-signup tab renders only when realmId === 'admin' (caller must be in the admin realm)
  async switchToPlatformSignupTab(): Promise<void> {
    await this.smartClick(this.platformSignupTab)
    await expect(this.platformSignupEnabledSwitch).toBeVisible({ timeout: 10000 })
  }

  async enablePlatformSignup(): Promise<void> {
    await this.setSwitch(this.platformSignupEnabledSwitch, true)
  }

  // Fail-closed: the public page shows a disabled notice while the toggle is off
  async disablePlatformSignup(): Promise<void> {
    await this.setSwitch(this.platformSignupEnabledSwitch, false)
  }

  async savePlatformSignupConfig(): Promise<void> {
    await this.smartClick(this.platformSignupSaveButton)

    await expect(async () => {
      const buttonText = await this.platformSignupSaveButton.textContent()
      expect(buttonText).toBe('Save')
    }).toPass({ timeout: 15000 })
  }

  async isPlatformSignupEnabled(): Promise<boolean> {
    const state = await this.platformSignupEnabledSwitch.getAttribute('data-state')
    return state === 'checked'
  }

  // Startup seed leaves the toggle ON (demo default) — resetting to enabled keeps the
  // env seeded. Best-effort try/catch so teardown never hard-fails the run.
  async resetPlatformSignupConfig(): Promise<void> {
    try {
      await this.switchToPlatformSignupTab()
      await this.enablePlatformSignup()
      await this.savePlatformSignupConfig()
    } catch (error) {
      console.warn(
        `[SettingsPage] resetPlatformSignupConfig failed for realm "${this.realmId}":`,
        error
      )
    }
  }

  // Second config card in the same admin-only platform-signup tab (US-WE-002)
  async enableWelcomeEmail(): Promise<void> {
    await this.setSwitch(this.welcomeEmailEnabledSwitch, true)
  }

  async disableWelcomeEmail(): Promise<void> {
    await this.setSwitch(this.welcomeEmailEnabledSwitch, false)
  }

  async saveWelcomeEmailConfig(): Promise<void> {
    await this.smartClick(this.welcomeEmailSaveButton)

    await expect(async () => {
      const buttonText = await this.welcomeEmailSaveButton.textContent()
      expect(buttonText).toBe('Save')
    }).toPass({ timeout: 15000 })
  }

  async isWelcomeEmailEnabled(): Promise<boolean> {
    const state = await this.welcomeEmailEnabledSwitch.getAttribute('data-state')
    return state === 'checked'
  }

  async fillWelcomeEmailReplyTo(email: string): Promise<void> {
    await this.welcomeEmailReplyToInput.fill(email)
  }

  async getWelcomeEmailReplyTo(): Promise<string> {
    return this.welcomeEmailReplyToInput.inputValue()
  }

  // Seed leaves the switch ON and no Reply-To; reset to enabled + empty keeps the env seeded
  async resetWelcomeEmailConfig(): Promise<void> {
    try {
      await this.switchToPlatformSignupTab()
      await this.enableWelcomeEmail()
      await this.fillWelcomeEmailReplyTo('')
      await this.saveWelcomeEmailConfig()
    } catch (error) {
      console.warn(
        `[SettingsPage] resetWelcomeEmailConfig failed for realm "${this.realmId}":`,
        error
      )
    }
  }

  private async selectBackgroundValue(background: WhiteLabelBackgroundForm | null): Promise<void> {
    const targetOption = background ? background.type : 'none'

    await this.selectRadixOption(this.whiteLabelBackgroundTypeSelect, targetOption)

    if (!background) {
      return
    }

    await expect(this.whiteLabelBackgroundValueTextarea).toBeVisible({ timeout: 5000 })
    await this.fillField(this.whiteLabelBackgroundValueTextarea, background.value)
  }

  private async readBackgroundValue(): Promise<WhiteLabelBackgroundForm | null> {
    const valueVisible = await this.whiteLabelBackgroundValueTextarea.isVisible().catch(() => false)
    if (!valueVisible) {
      return null
    }

    // Type inferred from trigger text: Radix exposes no reliably readable value cross-locale
    const triggerText = (await this.whiteLabelBackgroundTypeSelect.textContent())?.trim().toLowerCase() || ''
    const type: WhiteLabelBackgroundForm['type'] = triggerText.includes('image') ? 'image' : 'gradient'
    const value = (await this.whiteLabelBackgroundValueTextarea.inputValue().catch(() => '')) || ''

    return { type, value }
  }

  private getProviderDisplayName(providerType: string): string {
    const displayNames: Record<string, string> = {
      google: 'Google',
      github: 'GitHub',
      facebook: 'Facebook',
      apple: 'Apple',
      wechat: 'WeChat',
      wechat_miniprogram: 'WeChat Mini Program',
    }
    return displayNames[providerType] || providerType
  }

  private getProviderRow(providerType: string): Locator {
    return this.page.getByTestId(`provider-row-${providerType}`)
  }

  // Polling count() instead of toBeVisible(): direct DOM presence, robust with React Query
  private async waitForProviderInList(providerType: string, options?: { timeout?: number }): Promise<void> {
    const timeout = options?.timeout || 10000
    const startTime = Date.now()

    while (Date.now() - startTime < timeout) {
      const count = await this.getProviderRow(providerType).count()
      if (count > 0) {
        const isVisible = await this.getProviderRow(providerType).isVisible()
        if (isVisible) {
          return
        }
      }
      await this.page.waitForTimeout(100)
    }

    throw new Error(`Provider "${providerType}" did not appear in the list within ${timeout}ms`)
  }

  private async waitForProviderNotInList(providerType: string, options?: { timeout?: number }): Promise<void> {
    const timeout = options?.timeout || 2000
    const startTime = Date.now()

    while (Date.now() - startTime < timeout) {
      const count = await this.getProviderRow(providerType).count()
      if (count === 0) {
        return
      }
      await this.page.waitForTimeout(100)
    }

    throw new Error(`Provider "${providerType}" was not removed from the list within ${timeout}ms`)
  }

  // US-UA-001

  readonly userAttributesTab: Locator = this.page.locator(SELECTORS.userAttributes.settingsTab)
  readonly userAttributesPanel: Locator = this.page.locator(SELECTORS.userAttributes.panel)
  readonly createAttributeButton: Locator = this.page.locator(SELECTORS.userAttributes.createButton)
  readonly definitionDialog: Locator = this.page.locator(SELECTORS.userAttributes.definitionDialog)
  readonly deleteAttributeConfirmDialog: Locator = this.page.locator(
    SELECTORS.userAttributes.deleteDialog
  )

  async switchToUserAttributesTab(): Promise<void> {
    await this.smartClick(this.userAttributesTab)
    await expect(this.userAttributesPanel).toBeVisible({ timeout: 10000 })
    await expect(this.createAttributeButton).toBeVisible({ timeout: 10000 })
    await this.page.waitForLoadState('networkidle')
  }

  // Success = dialog closes; a rejected save keeps it open with the error region rendered
  async createAttributeDefinition(data: AttributeDefinitionFormData): Promise<void> {
    await this.openCreateAttributeDialog()
    await this.fillDefinitionDialog(data)
    await this.submitAttributeDefinition()
    await expect(this.definitionDialog).toBeHidden({ timeout: 15000 })
  }

  async openCreateAttributeDialog(): Promise<void> {
    await this.smartClick(this.createAttributeButton)
    await expect(this.definitionDialog).toBeVisible({ timeout: 5000 })
  }

  // Name field is disabled in edit mode and never filled (names are immutable)
  async openEditAttributeDialog(name: string): Promise<void> {
    await this.smartClick(this.page.locator(SELECTORS.userAttributes.rowEditButton(name)))
    await expect(this.definitionDialog).toBeVisible({ timeout: 5000 })
  }

  async editAttributeDefinition(name: string, data: AttributeDefinitionFormData): Promise<void> {
    await this.openEditAttributeDialog(name)
    await this.fillDefinitionDialog(data)
    await this.submitAttributeDefinition()
    await expect(this.definitionDialog).toBeHidden({ timeout: 15000 })
  }

  // Resolves on either settled outcome: dialog closed (success) or in-dialog error region
  // visible (rejection). Never waits on the network — client-side rejections send no request.
  async submitAttributeDefinition(): Promise<void> {
    const submitButton = this.definitionDialog.locator(
      SELECTORS.userAttributes.definitionSubmitButton
    )
    await expect(submitButton).toBeEnabled({ timeout: 5000 })

    const closedSignal = expect(this.definitionDialog)
      .toBeHidden({ timeout: 15000 })
      .then(
        () => 'closed' as const,
        () => 'not-closed' as const
      )
    const errorRegion = this.definitionDialog
      .locator(SELECTORS.userAttributes.definitionError)
      .or(this.definitionDialog.locator('[role="alert"]'))
    const errorSignal = expect(errorRegion)
      .toBeVisible({ timeout: 15000 })
      .then(
        () => 'error' as const,
        () => 'no-error' as const
      )

    await this.smartClick(submitButton)
    const outcome = await Promise.race([closedSignal, errorSignal])
    if (outcome === 'closed') return
    if (outcome === 'error') return
    throw new Error(
      'Definition save did not settle: the dialog neither closed nor rendered an error region within 15s'
    )
  }

  async cancelAttributeDefinitionDialog(): Promise<void> {
    await this.smartClick(
      this.definitionDialog.locator(SELECTORS.userAttributes.definitionCancelButton)
    )
    await expect(this.definitionDialog).toBeHidden({ timeout: 5000 })
  }

  // Confirm-dialog body carries the "values kept, re-declaring the same name restores them"
  // copy; specs assert that copy before confirming
  async openDeleteAttributeDialog(name: string): Promise<void> {
    await this.smartClick(this.page.locator(SELECTORS.userAttributes.rowDeleteButton(name)))
    await expect(this.deleteAttributeConfirmDialog).toBeVisible({ timeout: 5000 })
  }

  async confirmDeleteAttributeDialog(): Promise<void> {
    await this.smartClick(this.page.locator(SELECTORS.userAttributes.confirmDeleteButton))
    await expect(this.deleteAttributeConfirmDialog).toBeHidden({ timeout: 10000 })
  }

  // Only provided fields touched; ''/null clears optional fields (maxLength, regex, enumOptions)
  async fillDefinitionDialog(data: AttributeDefinitionFormData): Promise<void> {
    if (data.name !== undefined) {
      await this.fillField(this.definitionDialog.locator(SELECTORS.userAttributes.nameInput), data.name)
    }
    if (data.displayName !== undefined) {
      await this.fillField(
        this.definitionDialog.locator(SELECTORS.userAttributes.displayNameInput),
        data.displayName
      )
    }
    if (data.valueType !== undefined) {
      // Radix Select testid sits on the non-DOM root — drive the trigger by its DOM id
      const trigger = this.definitionDialog.locator(SELECTORS.userAttributes.valueTypeSelectTrigger)
      await this.selectRadixOption(trigger, data.valueType)
    }
    if (data.maxLength !== undefined) {
      await this.fillField(
        this.definitionDialog.locator(SELECTORS.userAttributes.maxLengthInput),
        data.maxLength ?? ''
      )
    }
    if (data.regex !== undefined) {
      await this.fillField(
        this.definitionDialog.locator(SELECTORS.userAttributes.regexInput),
        data.regex ?? ''
      )
    }
    if (data.enumOptions !== undefined) {
      await this.fillField(
        this.definitionDialog.locator(SELECTORS.userAttributes.enumOptionsInput),
        data.enumOptions === null ? '' : data.enumOptions.join('\n')
      )
    }
    if (data.required !== undefined) {
      await this.setSwitch(
        this.definitionDialog.locator(SELECTORS.userAttributes.requiredSwitch),
        data.required
      )
    }
    if (data.multiValue !== undefined) {
      await this.setSwitch(
        this.definitionDialog.locator(SELECTORS.userAttributes.multiValueSwitch),
        data.multiValue
      )
    }
    if (data.selfEditable !== undefined) {
      await this.setSwitch(
        this.definitionDialog.locator(SELECTORS.userAttributes.selfEditableSwitch),
        data.selfEditable
      )
    }
    if (data.thirdPartyVisible !== undefined) {
      await this.setSwitch(
        this.definitionDialog.locator(SELECTORS.userAttributes.thirdPartyVisibleSwitch),
        data.thirdPartyVisible
      )
    }
  }

  externalMcpRow(resourceUri: string): Locator {
    return this.externalMcpList.locator('tr').filter({
      has: this.page.getByTestId('external-mcp-row-uri').filter({ hasText: resourceUri }),
    })
  }

  async switchToExternalMcpTab(): Promise<void> {
    await this.smartClick(this.externalMcpTab)
    await expect(this.externalMcpPanel).toBeVisible({ timeout: 10_000 })
  }

  private async addExternalMcpScopes(scopes: string[]): Promise<void> {
    for (const scope of scopes) {
      await this.externalMcpScopeInput.fill(scope)
      await this.smartClick(this.externalMcpScopeAddButton)
      await expect(this.externalMcpDialog.getByTestId(`external-mcp-scope-remove-${scope}`)).toBeVisible()
    }
  }

  async createExternalMcpResource(data: {
    resourceUri: string
    displayName: string
    scopes?: string[]
  }): Promise<void> {
    await this.smartClick(this.externalMcpCreateButton)
    await expect(this.externalMcpDialog).toBeVisible({ timeout: 10_000 })
    await this.externalMcpUriInput.fill(data.resourceUri)
    await this.externalMcpDisplayNameInput.fill(data.displayName)
    await this.addExternalMcpScopes(data.scopes ?? [])
    await this.smartClick(this.externalMcpSubmitButton)
    await expect(this.externalMcpDialog).not.toBeVisible({ timeout: 10_000 })
  }

  async editExternalMcpResource(
    resourceUri: string,
    changes: { displayName?: string; removeScopes?: string[]; addScopes?: string[] },
  ): Promise<void> {
    await this.externalMcpRow(resourceUri).getByTestId(/external-mcp-row-.*-edit-button/).click()
    await expect(this.externalMcpDialog).toBeVisible({ timeout: 10_000 })
    // URI is the RFC 8707 audience and immutable after creation
    await expect(this.externalMcpUriInput).toBeDisabled()
    if (changes.displayName !== undefined) {
      await this.externalMcpDisplayNameInput.fill(changes.displayName)
    }
    for (const scope of changes.removeScopes ?? []) {
      await this.externalMcpDialog.getByTestId(`external-mcp-scope-remove-${scope}`).click()
    }
    await this.addExternalMcpScopes(changes.addScopes ?? [])
    await this.smartClick(this.externalMcpSubmitButton)
    await expect(this.externalMcpDialog).not.toBeVisible({ timeout: 10_000 })
  }

  async toggleExternalMcpEnabled(resourceUri: string): Promise<void> {
    await this.externalMcpRow(resourceUri).getByTestId('external-mcp-enabled-switch').click()
  }

  async expectExternalMcpEnabled(resourceUri: string, enabled: boolean): Promise<void> {
    await expect(this.externalMcpRow(resourceUri).getByTestId('external-mcp-enabled-switch')).toBeChecked({
      checked: enabled,
    })
  }

  async expectExternalMcpRowVisible(resourceUri: string): Promise<void> {
    await expect(this.externalMcpRow(resourceUri)).toBeVisible({ timeout: 10_000 })
    await expect(this.externalMcpRow(resourceUri).getByTestId('external-mcp-disable-hint')).toBeVisible()
  }

  async expectExternalMcpRowAbsent(resourceUri: string): Promise<void> {
    await expect(this.externalMcpRow(resourceUri)).toHaveCount(0, { timeout: 10_000 })
  }

  async deleteExternalMcpResource(resourceUri: string): Promise<void> {
    await this.externalMcpRow(resourceUri).getByTestId(/external-mcp-row-.*-delete-button/).click()
    await expect(this.page.getByTestId('delete-confirmation-dialog')).toBeVisible()
    await this.page.getByTestId('confirm-delete-button').click()
    await this.expectExternalMcpRowAbsent(resourceUri)
  }

  // US-ET-001..004 — tenant email-template management

  readonly emailTemplatesPanel: Locator = this.page.getByTestId('email-templates-panel')
  readonly emailTemplateEditorDialog: Locator = this.page.getByTestId('email-template-editor-dialog')
  readonly emailTemplateEditorLocaleSelect: Locator = this.page.getByTestId(
    'email-template-editor-dialog-locale-select'
  )
  readonly emailTemplateEditorSubjectInput: Locator = this.page.getByTestId(
    'email-template-editor-dialog-subject-input'
  )
  readonly emailTemplateEditorTextInput: Locator = this.page.getByTestId(
    'email-template-editor-dialog-text-input'
  )
  readonly emailTemplateEditorHtmlInput: Locator = this.page.getByTestId(
    'email-template-editor-dialog-html-input'
  )
  readonly emailTemplateEditorSaveButton: Locator = this.page.getByTestId(
    'email-template-editor-dialog-save-button'
  )
  readonly emailTemplateEditorPreviewButton: Locator = this.page.getByTestId(
    'email-template-editor-dialog-preview-button'
  )
  readonly emailTemplateEditorPreviewSubject: Locator = this.page.getByTestId(
    'email-template-editor-dialog-preview-subject'
  )
  readonly emailTemplateEditorPreviewText: Locator = this.page.getByTestId(
    'email-template-editor-dialog-preview-text'
  )
  readonly emailTemplateEditorPreviewHtml: Locator = this.page.getByTestId(
    'email-template-editor-dialog-preview-html'
  )
  readonly emailTemplateDeleteDialog: Locator = this.page.getByTestId('email-template-delete-dialog')
  readonly emailTemplateDeleteConfirmButton: Locator = this.page.getByTestId(
    'email-template-delete-dialog-confirm-button'
  )
  readonly emailTemplateDeleteDialogFallbackSource: Locator = this.page.getByTestId(
    'email-template-delete-dialog-fallback-source'
  )
  readonly emailTemplateDeleteDialogFallbackSubject: Locator = this.page.getByTestId(
    'email-template-delete-dialog-fallback-subject'
  )

  emailTemplateCard(kind: string): Locator {
    return this.page.getByTestId(`email-template-card-${kind}`)
  }

  emailTemplateSlot(templateType: string): Locator {
    return this.page.getByTestId(`email-template-slot-${templateType}`)
  }

  emailTemplateSlotDeleteButton(templateType: string): Locator {
    return this.page.getByTestId(`email-template-slot-${templateType}-delete-button`)
  }

  emailTemplateEditorFieldError(field: string): Locator {
    return this.page.getByTestId(`email-template-editor-dialog-field-error-${field}`)
  }

  // Badge texts mirror frontend/messages/en.json settings.email_templates.source_*
  // (the demo console locale is en — the same coupling as the 'Save' assertions).
  private async readSourceBadge(badge: Locator): Promise<'tenant' | 'global' | 'builtin'> {
    const text = (await badge.textContent())?.trim() ?? ''
    if (text.includes('Custom')) return 'tenant'
    if (text.includes('Global')) return 'global'
    if (text.includes('Built-in')) return 'builtin'
    throw new Error(`Unrecognized email-template source badge text: "${text}"`)
  }

  // The first type card doubles as the data-loaded readiness signal.
  async openEmailTemplates(): Promise<void> {
    await this.switchToEmailTab()
    await expect(this.emailTemplatesPanel).toBeVisible({ timeout: 10000 })
    await expect(this.emailTemplateCard('verify_email')).toBeVisible({ timeout: 10000 })
  }

  async expectSlotVisible(templateType: string): Promise<void> {
    await expect(this.emailTemplateSlot(templateType)).toBeVisible({ timeout: 10000 })
  }

  async expectSlotAbsent(templateType: string): Promise<void> {
    await expect(this.emailTemplateSlot(templateType)).toHaveCount(0, { timeout: 10000 })
  }

  async getSlotSource(templateType: string): Promise<'tenant' | 'global' | 'builtin'> {
    await expect(this.emailTemplateSlot(templateType)).toBeVisible({ timeout: 10000 })
    return await this.readSourceBadge(
      this.emailTemplateSlot(templateType).getByTestId(`email-template-slot-${templateType}-source`)
    )
  }

  async openSlotEditor(templateType: string): Promise<void> {
    await this.smartClick(
      this.emailTemplateSlot(templateType).getByTestId(`email-template-slot-${templateType}-edit-button`)
    )
    await expect(this.emailTemplateEditorDialog).toBeVisible({ timeout: 5000 })
  }

  async openNewVariantEditor(kind: string, localeTag: 'en' | 'zh-CN'): Promise<void> {
    await this.smartClick(this.page.getByTestId(`email-template-card-${kind}-add-variant-button`))
    await expect(this.emailTemplateEditorDialog).toBeVisible({ timeout: 5000 })
    await this.selectRadixOption(this.emailTemplateEditorLocaleSelect, localeTag)
  }

  async fillTemplateDraft(draft: { subject?: string; text?: string; html?: string }): Promise<void> {
    if (draft.subject !== undefined) {
      await this.fillField(this.emailTemplateEditorSubjectInput, draft.subject)
    }
    if (draft.text !== undefined) {
      await this.fillField(this.emailTemplateEditorTextInput, draft.text)
    }
    if (draft.html !== undefined) {
      await this.fillField(this.emailTemplateEditorHtmlInput, draft.html)
    }
  }

  async getTemplateDraft(): Promise<{ subject: string; text: string; html: string }> {
    const [subject, text, html] = await Promise.all([
      this.emailTemplateEditorSubjectInput.inputValue(),
      this.emailTemplateEditorTextInput.inputValue(),
      this.emailTemplateEditorHtmlInput.inputValue(),
    ])
    return { subject, text, html }
  }

  async closeTemplateEditor(): Promise<void> {
    await this.page.keyboard.press('Escape')
    await expect(this.emailTemplateEditorDialog).toBeHidden({ timeout: 5000 })
  }

  // `:` in the slot path travels percent-encoded (`kind%3Alocale`) — one path segment.
  async saveTemplate(): Promise<void> {
    const saved = this.waitForTemplatePut()
    await this.smartClick(this.emailTemplateEditorSaveButton)
    const response = await saved
    expect(response.ok(), `email-template save must succeed (${response.status()})`).toBeTruthy()
    await expect(this.emailTemplateEditorDialog).toBeHidden({ timeout: 15000 })
  }

  async attemptSaveExpectingError(): Promise<void> {
    const answered = this.waitForTemplatePut()
    await this.smartClick(this.emailTemplateEditorSaveButton)
    const response = await answered
    expect(response.status(), 'invalid draft must be rejected with 400').toBe(400)
    await expect(this.emailTemplateEditorDialog).toBeVisible({ timeout: 5000 })
  }

  private waitForTemplatePut(): Promise<Response> {
    return this.page.waitForResponse(
      (response) =>
        response.request().method() === 'PUT' &&
        /^\/api\/configs\/email\/templates\/[^/]+$/.test(new URL(response.url()).pathname),
      { timeout: 15000 }
    )
  }

  // Two-phase delete (US-ET-003): confirm copy states the fallback consequence first.
  async deleteSlot(templateType: string): Promise<void> {
    await this.smartClick(this.emailTemplateSlotDeleteButton(templateType))
    await expect(this.emailTemplateDeleteDialog).toBeVisible({ timeout: 5000 })
    // en.json delete_dialog_*_description both state the fallback order ("fall back")
    await expect(this.emailTemplateDeleteDialog).toContainText('fall back')
    await this.smartClick(this.emailTemplateDeleteConfirmButton)
    await expect(this.emailTemplateDeleteDialogFallbackSource).toBeVisible({ timeout: 15000 })
  }

  async getDeleteFallbackSource(): Promise<'tenant' | 'global' | 'builtin'> {
    return await this.readSourceBadge(this.emailTemplateDeleteDialogFallbackSource)
  }

  async closeDeleteDialog(): Promise<void> {
    await this.page.keyboard.press('Escape')
    await expect(this.emailTemplateDeleteDialog).toBeHidden({ timeout: 5000 })
  }

  // Returns the actual POST /preview response so callers assert status themselves
  async openPreview(): Promise<Response> {
    const answered = this.page.waitForResponse(
      (response) =>
        response.request().method() === 'POST' &&
        new URL(response.url()).pathname === '/api/configs/email/templates/preview',
      { timeout: 15000 }
    )
    await this.smartClick(this.emailTemplateEditorPreviewButton)
    return await answered
  }

  // iframe is sandbox="" (opaque origin): the server-rendered HTML is read from the
  // srcDoc attribute instead of frame content
  async getPreviewHtmlSource(): Promise<string> {
    return (await this.emailTemplateEditorPreviewHtml.getAttribute('srcdoc')) ?? ''
  }

  // US-SP-005/US-SP-006 — multi-channel SMS region routing (sms-routing-panel).
  // Row testids embed dynamic indices; helpers below count exact-match rows to
  // derive the index of a freshly appended channel/route/template.

  readonly smsRoutingPanel: Locator = this.page.locator(SELECTORS.smsRouting.panel)
  readonly smsRoutingModeBadge: Locator = this.page.locator(SELECTORS.smsRouting.modeBadge)
  readonly smsRoutingWhitelistNotice: Locator = this.page.locator(SELECTORS.smsRouting.whitelistNotice)
  readonly smsRoutingChannelsSection: Locator = this.page.locator(SELECTORS.smsRouting.channelsSection)
  readonly smsRoutingRoutesSection: Locator = this.page.locator(SELECTORS.smsRouting.routesSection)
  readonly smsRoutingOverlapError: Locator = this.page.locator(SELECTORS.smsRouting.overlapError)
  readonly smsRoutingSaveButton: Locator = this.page.locator(SELECTORS.smsRouting.saveButton)
  readonly smsRoutingSaveError: Locator = this.page.locator(SELECTORS.smsRouting.saveError)
  readonly smsRoutingClearButton: Locator = this.page.locator(SELECTORS.smsRouting.clearButton)
  readonly smsRoutingClearDialog: Locator = this.page.locator(SELECTORS.smsRouting.clearDialog)
  readonly smsRoutingClearConfirmButton: Locator = this.page.locator(SELECTORS.smsRouting.clearConfirmButton)
  readonly smsRoutingAllowedRegions: Locator = this.page.locator(SELECTORS.phoneOtp.smsAllowedRegions)

  private smsRoutingChannel(index: number): Locator {
    return this.page.locator(SELECTORS.smsRouting.channel(index))
  }

  // Locator accessors for test-layer assertions (secret masking, template
  // mapping persistence) that the high-level methods don't own.
  smsRoutingChannelHasSecretBadge(index: number): Locator {
    return this.page.locator(SELECTORS.smsRouting.channelHasSecretBadge(index))
  }

  smsRoutingChannelSecretInput(index: number): Locator {
    return this.page.locator(SELECTORS.smsRouting.channelSecretInput(index))
  }

  smsRoutingChannelTemplateLocaleInput(channelIndex: number, templateIndex: number): Locator {
    return this.page.locator(SELECTORS.smsRouting.channelTemplateLocaleInput(channelIndex, templateIndex))
  }

  smsRoutingChannelTemplateIdInput(channelIndex: number, templateIndex: number): Locator {
    return this.page.locator(SELECTORS.smsRouting.channelTemplateIdInput(channelIndex, templateIndex))
  }

  async renameSmsChannel(index: number, name: string): Promise<void> {
    await this.fillField(this.page.locator(SELECTORS.smsRouting.channelNameInput(index)), name)
  }

  private smsRoutingRoute(index: number): Locator {
    return this.page.locator(SELECTORS.smsRouting.route(index))
  }

  private async countExactRows(makeLocator: (index: number) => Locator, limit = 20): Promise<number> {
    let count = 0
    while (count < limit && (await makeLocator(count).count()) > 0) {
      count++
    }
    return count
  }

  // Radix Select items carry no testid here; role=option with a locale-stable
  // regex (provider labels embed the brand) is the semantic locator.
  private async pickRoutingOption(trigger: Locator, nameRegex: RegExp): Promise<void> {
    await this.smartClick(trigger)
    const option = this.page.getByRole('option', { name: nameRegex }).first()
    await expect(option).toBeVisible()
    await option.click()
    await expect(option).toBeHidden()
  }

  async openSmsRouting(): Promise<void> {
    await this.switchToSmsTab()
    await expect(this.smsRoutingPanel).toBeVisible({ timeout: 10000 })
  }

  async addSmsChannel(input: {
    channelId: string
    name: string
    provider: 'aliyun' | 'twilio'
    accessKeyId?: string
    signName?: string
    accountSid?: string
    from?: string
    secret: string
    defaultLocale: string
    defaultTemplateId: string
  }): Promise<void> {
    // The appended row takes the current count as its index — count BEFORE the
    // click so a slow re-render can't shift the index.
    const index = await this.countExactRows(n => this.smsRoutingChannel(n))
    await this.smartClick(this.page.locator(SELECTORS.smsRouting.addChannelButton))
    const channel = this.smsRoutingChannel(index)
    await expect(channel).toBeVisible()

    await this.fillField(this.page.locator(SELECTORS.smsRouting.channelIdInput(index)), input.channelId)
    await this.fillField(this.page.locator(SELECTORS.smsRouting.channelNameInput(index)), input.name)
    await this.pickRoutingOption(
      this.page.locator(SELECTORS.smsRouting.channelProviderSelect(index)),
      input.provider === 'aliyun' ? /alibaba/i : /twilio/i
    )

    if (input.provider === 'aliyun') {
      await this.fillField(this.page.locator(SELECTORS.smsRouting.channelAliyunAccessKeyIdInput(index)), input.accessKeyId!)
      await this.fillField(this.page.locator(SELECTORS.smsRouting.channelAliyunSignNameInput(index)), input.signName!)
    } else {
      await this.fillField(this.page.locator(SELECTORS.smsRouting.channelTwilioAccountSidInput(index)), input.accountSid!)
      await this.fillField(this.page.locator(SELECTORS.smsRouting.channelTwilioFromInput(index)), input.from!)
    }
    await this.fillField(this.page.locator(SELECTORS.smsRouting.channelSecretInput(index)), input.secret)
    await this.fillField(this.page.locator(SELECTORS.smsRouting.channelDefaultLocaleInput(index)), input.defaultLocale)
    await this.fillField(this.page.locator(SELECTORS.smsRouting.channelDefaultTemplateInput(index)), input.defaultTemplateId)
  }

  async addSmsChannelTemplate(channelIndex: number, locale: string, templateId: string): Promise<void> {
    const templateIndex = await this.countExactRows(n =>
      this.page.locator(SELECTORS.smsRouting.channelTemplateLocaleInput(channelIndex, n))
    )
    await this.smartClick(this.page.locator(SELECTORS.smsRouting.channelAddTemplateButton(channelIndex)))
    await this.fillField(
      this.page.locator(SELECTORS.smsRouting.channelTemplateLocaleInput(channelIndex, templateIndex)),
      locale
    )
    await this.fillField(
      this.page.locator(SELECTORS.smsRouting.channelTemplateIdInput(channelIndex, templateIndex)),
      templateId
    )
  }

  async addSmsRoute(input: { name: string; regions: string; channelName?: string }): Promise<void> {
    const index = await this.countExactRows(n => this.smsRoutingRoute(n))
    await this.smartClick(this.page.locator(SELECTORS.smsRouting.addRouteButton))
    const route = this.smsRoutingRoute(index)
    await expect(route).toBeVisible()

    await this.fillField(this.page.locator(SELECTORS.smsRouting.routeNameInput(index)), input.name)
    if (input.channelName) {
      await this.pickRoutingOption(
        this.page.locator(SELECTORS.smsRouting.routeChannelSelect(index)),
        new RegExp(input.channelName.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'), 'i')
      )
    }
    await this.fillField(this.page.locator(SELECTORS.smsRouting.routeRegionsInput(index)), input.regions)
  }

  async updateSmsRouteRegions(routeIndex: number, regions: string): Promise<void> {
    await this.fillField(this.page.locator(SELECTORS.smsRouting.routeRegionsInput(routeIndex)), regions)
  }

  // Real PUT /api/configs/sms/routing — the server stays the authority for
  // overlap/region validation even when the UI's instant checks are satisfied.
  async saveSmsRouting(): Promise<Response> {
    const saved = this.page.waitForResponse(
      response =>
        response.request().method() === 'PUT'
        && new URL(response.url()).pathname === '/api/configs/sms/routing',
      { timeout: 15000 }
    )
    await this.smartClick(this.smsRoutingSaveButton)
    return await saved
  }

  async clearSmsRouting(): Promise<Response> {
    const deleted = this.page.waitForResponse(
      response =>
        response.request().method() === 'DELETE'
        && new URL(response.url()).pathname === '/api/configs/sms/routing',
      { timeout: 15000 }
    )
    await this.smartClick(this.smsRoutingClearButton)
    await expect(this.smsRoutingClearDialog).toBeVisible()
    await this.smartClick(this.smsRoutingClearConfirmButton)
    return await deleted
  }

  // Test send with optional locale; the caller decides whether the response is
  // intercepted (dispatch meta) or real (region whitelist rejection).
  async sendTestSmsWithOptions(options: { phone: string; locale?: string }): Promise<Response> {
    const sent = this.page.waitForResponse(
      response =>
        response.request().method() === 'POST'
        && new URL(response.url()).pathname === '/api/configs/sms/test',
      { timeout: 15000 }
    )
    await this.fillField(this.smsTestPhoneInput, options.phone)
    if (options.locale !== undefined) {
      await this.fillField(this.page.locator(SELECTORS.phoneOtp.smsTestLocaleInput), options.locale)
    }
    await this.smartClick(this.smsTestSendButton)
    return await sent
  }
}
