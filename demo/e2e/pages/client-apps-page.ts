// US-TP-005 US-TP-008 US-TP-009 US-TP-010 US-TP-011

import { Page, Locator, expect } from '@playwright/test'
import { SELECTORS } from '../selectors'
import { BasePage } from './base-page'
import { MCP_CLIENT_ID } from '../helpers/oauth-helpers'
import type { UnifiedLogger } from 'playwright-unified-logger'

// Frontend caps pageSize at 100 and sorts newest-first (default 20); rows accumulate
// across demo batches, so the migration-seeded herald-mcp client can fall beyond page 1.
const CLIENT_APPS_FULL_PAGE_SIZE = 100

export type ClientPhonePolicy = 'inherit' | 'disabled' | 'bind_only' | 'sms_otp_only' | 'password_only'

export interface ClientAppData {
  id?: string
  clientId?: string
  name: string
  description?: string
  redirectUris?: string[]
  enabled?: boolean
  sessionTtl?: number
  renewalTtl?: number | null
  iconUrl?: string
  deviceCodeGrantEnabled?: boolean
  // US-SP-007 phone policy block (Security tab); phonePolicy is the backend enum value
  phonePolicy?: ClientPhonePolicy
  allowPhoneRead?: boolean
  defaultLocale?: string
}

export type DialogTabName = 'basic' | 'redirect-uris' | 'security' | 'appearance'

export class ClientAppsPage extends BasePage {
  readonly container: Locator
  readonly heading: Locator
  readonly table: Locator
  readonly addButton: Locator

  readonly formPage: Locator
  readonly pageTitle: Locator

  readonly tabBasic: Locator
  readonly tabRedirectUris: Locator
  readonly tabSecurity: Locator
  readonly tabAppearance: Locator

  readonly clientIdInput: Locator
  readonly clientIdDisplay: Locator
  readonly nameInput: Locator
  readonly descriptionInput: Locator

  readonly redirectUrisInput: Locator

  readonly enabledSwitch: Locator
  readonly sessionTtlInput: Locator
  readonly sessionRenewalTtlInput: Locator
  readonly deviceCodeGrantSwitch: Locator
  readonly regenerateSecretSwitch: Locator

  readonly phonePolicySection: Locator
  readonly phonePolicySelect: Locator
  readonly allowPhoneReadSwitch: Locator
  readonly defaultLocaleInput: Locator

  readonly iconUrlInput: Locator

  readonly cancelButton: Locator
  readonly submitButton: Locator

  readonly deleteConfirmDialog: Locator
  readonly deleteConfirmButton: Locator

  readonly secretResultDialog: Locator
  readonly secretDialogCloseButton: Locator

  readonly successMessage: Locator

  // Built-in MCP client (herald-mcp): located by data-client-id, never row index or display text
  readonly mcpRow: Locator
  readonly mcpBackButton: Locator
  readonly mcpProtectedPage: Locator

  private currentRealmId: string = 'admin'

  constructor(page: Page, logger?: UnifiedLogger) {
    super(page, logger)

    this.container = this.page.locator(SELECTORS.clientApps.page)
    this.heading = this.page.locator(SELECTORS.clientApps.heading)
    this.table = this.page.locator(SELECTORS.clientApps.table)
    this.addButton = this.page.locator(SELECTORS.clientApps.addButton)

    this.formPage = this.page.locator(SELECTORS.clientAppForm.page)
    this.pageTitle = this.page.locator(SELECTORS.clientAppForm.pageTitle)

    this.tabBasic = this.page.locator(SELECTORS.clientAppForm.tabBasic)
    this.tabRedirectUris = this.page.locator(SELECTORS.clientAppForm.tabRedirectUris)
    this.tabSecurity = this.page.locator(SELECTORS.clientAppForm.tabSecurity)
    this.tabAppearance = this.page.locator(SELECTORS.clientAppForm.tabAppearance)

    this.clientIdInput = this.page.locator(SELECTORS.clientAppForm.clientIdInput)
    this.clientIdDisplay = this.page.locator(SELECTORS.clientAppForm.clientIdDisplay)
    this.nameInput = this.page.locator(SELECTORS.clientAppForm.nameInput)
    this.descriptionInput = this.page.locator(SELECTORS.clientAppForm.descriptionInput)

    this.redirectUrisInput = this.page.locator(SELECTORS.clientAppForm.redirectUrisInput)

    this.enabledSwitch = this.page.locator(SELECTORS.clientAppForm.enabledSwitch)
    this.sessionTtlInput = this.page.locator(SELECTORS.clientAppForm.sessionTtlInput)
    this.sessionRenewalTtlInput = this.page.locator(SELECTORS.clientAppForm.sessionRenewalTtlInput)
    this.deviceCodeGrantSwitch = this.page.locator(SELECTORS.clientAppForm.deviceCodeGrantSwitch)
    this.regenerateSecretSwitch = this.page.locator(SELECTORS.clientAppForm.regenerateSecretSwitch)

    // US-SP-007 phone policy block (Security tab)
    this.phonePolicySection = this.page.locator(SELECTORS.clientAppForm.phonePolicySection)
    this.phonePolicySelect = this.page.locator(SELECTORS.clientAppForm.phonePolicySelect)
    this.allowPhoneReadSwitch = this.page.locator(SELECTORS.clientAppForm.allowPhoneReadSwitch)
    this.defaultLocaleInput = this.page.locator(SELECTORS.clientAppForm.defaultLocaleInput)

    this.iconUrlInput = this.page.locator(SELECTORS.clientAppForm.iconUrlInput)

    this.cancelButton = this.page.locator(SELECTORS.clientAppForm.cancelButton)
    this.submitButton = this.page.locator(SELECTORS.clientAppForm.submitButton)

    this.deleteConfirmDialog = this.page.locator('[data-testid="delete-confirmation-dialog"]')
    this.deleteConfirmButton = this.page.locator('[data-testid="confirm-delete-button"]')

    // The dialog has a footer "Close" button and shadcn's own X button (rendered
    // after the children); .last() targets the X without locale-dependent copy.
    this.secretResultDialog = this.page.locator(SELECTORS.clientAppForm.secretResultDialog)
    this.secretDialogCloseButton = this.secretResultDialog.locator('button').last()

    this.successMessage = this.page.locator('[data-sonner-toast][data-type="success"]')

    this.mcpRow = this.page.locator(SELECTORS.clientApps.rowByClientId(MCP_CLIENT_ID))
    this.mcpProtectedPage = this.page.locator(SELECTORS.clientAppMcpProtected.page)
    this.mcpBackButton = this.page.locator(SELECTORS.clientAppMcpProtected.backButton)
  }

  async goto(realmId: string = 'admin'): Promise<void> {
    this.currentRealmId = realmId
    const url = `/${realmId}/manage/client-apps`
    await this.page.goto(url)
    await this.waitForReady()
  }

  // See CLIENT_APPS_FULL_PAGE_SIZE: row-scoped MCP assertions need the full list
  async gotoFullList(realmId: string = 'admin'): Promise<void> {
    this.currentRealmId = realmId
    const url = `/${realmId}/manage/client-apps?pageSize=${CLIENT_APPS_FULL_PAGE_SIZE}`
    await this.page.goto(url)
    await this.waitForReady()
  }

  async waitForReady(): Promise<void> {
    await expect(this.container).toBeVisible()
    await expect(this.heading).toBeVisible()
    await expect(this.table).toBeVisible()
  }

  async gotoCreatePage(): Promise<void> {
    const url = `/${this.currentRealmId}/manage/client-apps/new`
    await this.page.goto(url)
    await this.waitForFormPage()
    this.logger?.testCode.log('Create form page opened')
  }

  async gotoEditPage(appName: string): Promise<void> {
    if (!await this.container.isVisible().catch(() => false)) {
      await this.goto(this.currentRealmId)
    }

    const appId = await this.getClientIdByName(appName)
    if (!appId) {
      throw new Error(`Client App "${appName}" not found in table`)
    }

    await this.gotoEditPageById(appId)
    this.logger?.testCode.log(`Edit form page opened for "${appName}"`)
  }

  async gotoEditPageById(appId: string): Promise<void> {
    const url = `/${this.currentRealmId}/manage/client-apps/${appId}/edit`
    await this.page.goto(url)
    await this.waitForFormPage()
    this.logger?.testCode.log(`Edit form page opened for app ID "${appId}"`)
  }

  async waitForFormPage(): Promise<void> {
    await expect(this.formPage).toBeVisible()
    await expect(this.pageTitle).toBeVisible()
  }

  async isFormPageOpen(): Promise<boolean> {
    return await this.formPage.isVisible().catch(() => false)
  }

  private getTabLocator(tabName: DialogTabName): Locator {
    const tabMap: Record<DialogTabName, Locator> = {
      'basic': this.tabBasic,
      'redirect-uris': this.tabRedirectUris,
      'security': this.tabSecurity,
      'appearance': this.tabAppearance,
    }
    return tabMap[tabName]
  }

  async switchTab(tabName: DialogTabName): Promise<void> {
    const tab = this.getTabLocator(tabName)
    await expect(tab).toBeVisible()
    await tab.click()
    this.logger?.testCode.log(`Switched to tab: ${tabName}`)
  }

  async fillBasicTab(data: {
    clientId?: string
    name: string
    description?: string
  }): Promise<void> {
    if (data.clientId) {
      await expect(this.clientIdInput).toBeVisible()
      await this.clientIdInput.fill(data.clientId)
      this.logger?.testCode.log(`Filled Client ID: "${data.clientId}"`)
    }

    await expect(this.nameInput).toBeVisible()
    await this.nameInput.fill(data.name)
    this.logger?.testCode.log(`Filled Name: "${data.name}"`)

    if (data.description) {
      await this.descriptionInput.fill(data.description)
      this.logger?.testCode.log(`Filled Description: "${data.description}"`)
    }
  }

  async fillRedirectUrisTab(uris: string[]): Promise<void> {
    await this.switchTab('redirect-uris')

    const input = this.redirectUrisInput

    for (const uri of uris) {
      await input.click()
      await input.fill(uri)
      await this.page.keyboard.press('Enter')

      await expect(
        this.page.locator('[data-testid^="uri-item-"]').filter({ hasText: uri })
      ).toBeVisible({ timeout: 5000 })

      this.logger?.testCode.log(`Added Redirect URI: "${uri}"`)
    }
  }

  private async toggleSwitch(locator: Locator, desiredState: boolean, label: string): Promise<void> {
    const isChecked = await locator.getAttribute('aria-checked')
    const currentlyEnabled = isChecked === 'true'
    if (currentlyEnabled !== desiredState) {
      await locator.click()
      this.logger?.testCode.log(`Toggled ${label}: ${desiredState}`)
    }
  }

  async fillSecurityTab(data: {
    enabled?: boolean
    sessionTtlSeconds?: number
    sessionRenewalTtlSeconds?: number | null
    deviceCodeGrantEnabled?: boolean
    phonePolicy?: ClientPhonePolicy
    allowPhoneRead?: boolean
    defaultLocale?: string
  }): Promise<void> {
    await this.switchTab('security')

    if (data.enabled !== undefined) {
      await this.toggleSwitch(this.enabledSwitch, data.enabled, 'Enabled')
    }

    // sessionTtlSeconds is the frontend's browserRefreshAbsoluteTtlSeconds (browser-refresh-ttl-input);
    // presets mirror BROWSER_REFRESH_TTL_PRESETS, values must satisfy min 86400 / max 7776000.
    if (data.sessionTtlSeconds !== undefined) {
      const presetMap: Record<number, string> = {
        86400: '1d',
        604800: '7d',
        1209600: '14d',
        2592000: '30d',
        5184000: '60d',
        7776000: '90d',
      }
      const presetLabel = presetMap[data.sessionTtlSeconds]
      if (presetLabel) {
        const presetButton = this.page.locator(
          SELECTORS.clientAppForm.sessionTtlPreset(presetLabel)
        )
        await presetButton.click()
        this.logger?.testCode.log(`Selected Session TTL preset: ${presetLabel}`)
      } else {
        await this.sessionTtlInput.fill(data.sessionTtlSeconds.toString())
        this.logger?.testCode.log(`Filled custom Session TTL: ${data.sessionTtlSeconds}s`)
      }
    }

    // sessionRenewalTtlSeconds field was removed from the UI (browser bearer-token model);
    // parameter kept for call-site compatibility but no-op (backend rejects it anyway).
    if (data.sessionRenewalTtlSeconds !== undefined) {
      this.logger?.testCode.log(
        `Session Renewal TTL ignored (field removed from UI): ${data.sessionRenewalTtlSeconds}`,
      )
    }

    if (data.deviceCodeGrantEnabled !== undefined) {
      await this.toggleSwitch(this.deviceCodeGrantSwitch, data.deviceCodeGrantEnabled, 'Device Code Grant')
    }

    // US-SP-007: phone policy narrowing (never widens the realm switch)
    if (data.phonePolicy !== undefined) {
      await expect(this.phonePolicySection).toBeVisible()
      await this.smartClick(this.phonePolicySelect)
      const option = this.page.locator(SELECTORS.clientAppForm.phonePolicyOption(data.phonePolicy))
      await expect(option).toBeVisible()
      await option.click()
      await expect(option).toBeHidden()
      this.logger?.testCode.log(`Selected phone policy: ${data.phonePolicy}`)
    }

    if (data.allowPhoneRead !== undefined) {
      await this.toggleSwitch(this.allowPhoneReadSwitch, data.allowPhoneRead, 'Allow Phone Read')
    }

    if (data.defaultLocale !== undefined) {
      await this.fillField(this.defaultLocaleInput, data.defaultLocale)
    }
  }

  // Edit-page read-back for US-SP-007 persistence assertions. The Radix select
  // renders the i18n label (en console, same coupling as the email-template
  // source badges), so the label maps back to the enum value deterministically.
  async getPhonePolicyFormValues(): Promise<{
    phonePolicy: ClientPhonePolicy
    allowPhoneRead: boolean
    defaultLocale: string
  }> {
    await this.switchTab('security')
    await expect(this.phonePolicySection).toBeVisible()

    const label = ((await this.phonePolicySelect.textContent()) ?? '').trim()
    const labelToPolicy: Array<[string, ClientPhonePolicy]> = [
      ['Inherit realm setting', 'inherit'],
      ['Disabled', 'disabled'],
      ['Binding only', 'bind_only'],
      ['SMS code login only', 'sms_otp_only'],
      ['Password identifier only', 'password_only'],
    ]
    const matched = labelToPolicy.find(([text]) => label.includes(text))
    if (!matched) {
      throw new Error(`Unrecognized phone policy select label: "${label}"`)
    }

    const state = (await this.allowPhoneReadSwitch.getAttribute('data-state')) ?? 'unchecked'
    return {
      phonePolicy: matched[1],
      allowPhoneRead: state === 'checked',
      defaultLocale: await this.defaultLocaleInput.inputValue(),
    }
  }

  // Opens the edit form of an app located by its OAuth client_id (required for
  // the migration-seeded first-party apps, which never appear by display name).
  async gotoEditPageByClientId(clientId: string, realmId: string): Promise<void> {
    await this.gotoFullList(realmId)
    const row = this.page.locator(SELECTORS.clientApps.rowByClientId(clientId))
    await expect(row).toBeVisible({ timeout: 10000 })
    const appId = await row.getAttribute('data-app-id')
    if (!appId) {
      throw new Error(`Client App row for client_id "${clientId}" has no data-app-id`)
    }
    await this.gotoEditPageById(appId)
  }

  async fillAppearanceTab(iconUrl?: string): Promise<void> {
    await this.switchTab('appearance')

    if (iconUrl) {
      await this.iconUrlInput.fill(iconUrl)
      this.logger?.testCode.log(`Filled Icon URL: "${iconUrl}"`)
    }
  }

  async submitForm(): Promise<void> {
    await expect(this.submitButton).toBeEnabled()
    await this.smartClick(this.submitButton)
    this.logger?.testCode.log('Clicked submit button')

    // Create / edit+regenerate parks on the form behind a one-time secret dialog;
    // a plain edit returns with a toast. Race them — the toast self-dismisses in
    // ~4s, which a sequential dialog wait would outrun.
    const secretDialogShown = await Promise.race([
      this.secretResultDialog
        .waitFor({ state: 'visible', timeout: 10000 })
        .then(() => true)
        .catch(() => false),
      this.successMessage.first()
        .waitFor({ state: 'visible', timeout: 10000 })
        .then(() => false)
        .catch(() => false),
    ])

    if (secretDialogShown) {
      this.logger?.testCode.log('Secret result dialog appeared')
      await this.smartClick(this.secretDialogCloseButton)
      this.logger?.testCode.log('Closed secret result dialog')
    } else {
      await expect(this.successMessage.first()).toBeVisible({ timeout: 10000 })
      this.logger?.testCode.log('Success message appeared')
    }

    await expect(this.container).toBeVisible({ timeout: 10000 })
    this.logger?.testCode.log('Navigated back to list page')
  }

  async cancelForm(): Promise<void> {
    await this.smartClick(this.cancelButton)
    this.logger?.testCode.log('Clicked cancel button')

    // A dirty form raises the router's unsaved-changes guard; leaving must be
    // confirmed before the list page can render again. Race it with the list
    // container — a clean form navigates straight back without the dialog.
    const leaveGuardButton = this.page.locator(
      '[data-testid="unsaved-changes-leave-button"]',
    )
    await expect(leaveGuardButton.or(this.container)).toBeVisible({ timeout: 5000 })
    if (await leaveGuardButton.isVisible()) {
      await this.smartClick(leaveGuardButton)
      this.logger?.testCode.log('Confirmed leave on unsaved-changes dialog')
    }

    await expect(this.container).toBeVisible({ timeout: 5000 })
  }

  async createClientApp(data: ClientAppData, realmId: string = 'admin'): Promise<void> {
    await this.goto(realmId)

    await this.gotoCreatePage()

    await this.fillBasicTab({
      clientId: data.clientId,
      name: data.name,
      description: data.description,
    })

    if (data.redirectUris && data.redirectUris.length > 0) {
      await this.fillRedirectUrisTab(data.redirectUris)
    }

    await this.fillSecurityTab({
      enabled: data.enabled,
      sessionTtlSeconds: data.sessionTtl,
      sessionRenewalTtlSeconds: data.renewalTtl,
      deviceCodeGrantEnabled: data.deviceCodeGrantEnabled,
    })

    if (data.iconUrl) {
      await this.fillAppearanceTab(data.iconUrl)
    }

    await this.submitForm()

    await this.waitForClientAppByName(data.name)
    this.logger?.testCode.log(`Client App "${data.name}" created and verified`)
  }

  async editClientApp(
    appName: string,
    data: Partial<ClientAppData>,
    realmId: string = 'admin'
  ): Promise<void> {
    await this.goto(realmId)

    await this.gotoEditPage(appName)

    if (data.name || data.description) {
      if (data.name) {
        await this.nameInput.clear()
        await this.nameInput.fill(data.name)
        this.logger?.testCode.log(`Updated Name: "${data.name}"`)
      }
      if (data.description) {
        await this.descriptionInput.clear()
        await this.descriptionInput.fill(data.description)
        this.logger?.testCode.log(`Updated Description: "${data.description}"`)
      }
    }

    if (data.redirectUris) {
      await this.fillRedirectUrisTab(data.redirectUris)
    }

    if (
      data.enabled !== undefined || data.sessionTtl !== undefined || data.deviceCodeGrantEnabled !== undefined ||
      data.phonePolicy !== undefined || data.allowPhoneRead !== undefined || data.defaultLocale !== undefined
    ) {
      await this.fillSecurityTab({
        enabled: data.enabled,
        sessionTtlSeconds: data.sessionTtl,
        sessionRenewalTtlSeconds: data.renewalTtl,
        deviceCodeGrantEnabled: data.deviceCodeGrantEnabled,
        phonePolicy: data.phonePolicy,
        allowPhoneRead: data.allowPhoneRead,
        defaultLocale: data.defaultLocale,
      })
    }

    if (data.iconUrl) {
      await this.fillAppearanceTab(data.iconUrl)
    }

    await this.submitForm()

    const verifyName = data.name || appName
    await this.waitForClientAppByName(verifyName)
    this.logger?.testCode.log(`Client App "${verifyName}" updated and verified`)
  }

  async deleteClientApp(appId: string): Promise<void> {
    const deleteButton = this.page.locator(SELECTORS.clientApps.deleteButton(appId))

    await this.smartClick(deleteButton)

    await expect(this.deleteConfirmDialog).toBeVisible({ timeout: 10000 })

    await this.smartClick(this.deleteConfirmButton)

    await expect(this.deleteConfirmDialog).toBeHidden({ timeout: 10000 })

    await expect(this.successMessage.first()).toBeVisible({ timeout: 10000 })
  }

  async deleteClientAppByName(appName: string): Promise<void> {
    const appId = await this.getClientIdByName(appName)
    if (!appId) {
      throw new Error(`Client App "${appName}" not found`)
    }
    await this.deleteClientApp(appId)
  }

  // US-MCP-011 (V2/V3/V6)

  async getMcpAppId(): Promise<string> {
    await expect(this.mcpRow).toBeVisible()
    return (await this.mcpRow.getAttribute('data-app-id')) || ''
  }

  // Builtin marks are the MCP row's alone among user-managed apps; normalAppId is the contrast
  async expectMcpRowProtected(normalAppId?: string): Promise<void> {
    await expect(this.mcpRow).toHaveCount(1)

    const appId = await this.getMcpAppId()
    expect(appId).toBeTruthy()
    await expect(this.page.locator(SELECTORS.clientApps.builtinBadge(appId))).toBeVisible()
    await expect(this.page.locator(SELECTORS.clientApps.mcpHint(appId))).toBeVisible()
    // Hint is keyed to clientId===herald-mcp, marking the MCP row alone even though
    // console/api-key system rows share the builtin badge
    await expect(this.table.locator('[data-testid="client-app-mcp-hint"]')).toHaveCount(1)

    const deleteButton = this.page.locator(SELECTORS.clientApps.deleteButton(appId))
    await expect(deleteButton).toBeDisabled()
    // Asserted non-empty rather than exact copy so wording changes don't break the demo
    expect(await deleteButton.getAttribute('title')).toBeTruthy()

    if (normalAppId) {
      await expect(
        this.page.locator(SELECTORS.clientApps.builtinBadge(normalAppId))
      ).toBeHidden()
      await expect(this.page.locator(SELECTORS.clientApps.mcpHint(normalAppId))).toBeHidden()
      await expect(
        this.page.locator(SELECTORS.clientApps.deleteButton(normalAppId))
      ).toBeEnabled()
    }
  }

  async getSwitchState(appId: string): Promise<'checked' | 'unchecked'> {
    const state = await this.page
      .locator(SELECTORS.clientApps.enabledSwitch(appId))
      .getAttribute('data-state')
    if (state !== 'checked' && state !== 'unchecked') {
      throw new Error(`Unexpected switch data-state for app ${appId}: ${state}`)
    }
    return state
  }

  async toggleRowEnabled(appId: string, expectedEnabled: boolean): Promise<void> {
    await this.clickRowSwitch(appId)

    // UX-07: disabling the built-in MCP client permanently revokes existing
    // authorizations, so a confirm dialog gates the toggle before any toast.
    // Other rows and re-enabling run the toggle directly.
    const confirmDisableButton = this.page.locator(
      '[data-testid="confirm-disable-mcp-client-button"]',
    )
    await expect(confirmDisableButton.or(this.successMessage.first())).toBeVisible({
      timeout: 10000,
    })
    if (!expectedEnabled && (await confirmDisableButton.isVisible())) {
      await this.smartClick(confirmDisableButton)
      this.logger?.testCode.log('Confirmed MCP client disable dialog')
    }

    await expect(this.successMessage.first()).toBeVisible({ timeout: 10000 })
    await this.expectRowStatus(appId, expectedEnabled ? 'Enabled' : 'Disabled')
    await expect(
      this.page.locator(SELECTORS.clientApps.enabledSwitch(appId))
    ).toHaveAttribute('data-state', expectedEnabled ? 'checked' : 'unchecked')
  }

  // No mutation-outcome wait — for scenarios where the outcome is intercepted (V6)
  async clickRowSwitch(appId: string): Promise<void> {
    await this.page.locator(SELECTORS.clientApps.enabledSwitch(appId)).click()
  }

  async expectRowStatus(appId: string, expected: 'Enabled' | 'Disabled'): Promise<void> {
    await expect(this.page.locator(SELECTORS.clientApps.statusBadge(appId))).toHaveText(
      expected
    )
  }

  // Must land on the protected state, never the edit form
  async openMcpEditFromRow(): Promise<void> {
    const appId = await this.getMcpAppId()
    await this.smartClick(this.page.locator(SELECTORS.clientApps.editButton(appId)))
    await expect(this.mcpProtectedPage).toBeVisible()
    await expect(this.formPage).toBeHidden()
  }

  async gotoMcpEditDirect(): Promise<void> {
    const appId = await this.getMcpAppId()
    await this.page.goto(`/${this.currentRealmId}/manage/client-apps/${appId}/edit`)
    await expect(this.mcpProtectedPage).toBeVisible()
    await expect(this.formPage).toBeHidden()
  }

  async backFromMcpProtected(): Promise<void> {
    await this.smartClick(this.mcpBackButton)
    await this.waitForReady()
  }

  async expectStatusUnconfirmed(appId: string): Promise<void> {
    await expect(
      this.page.locator(SELECTORS.clientApps.enabledSwitch(appId))
    ).toBeDisabled()
    await expect(this.page.locator(SELECTORS.clientApps.statusError(appId))).toBeVisible()
    await expect(
      this.page.locator(SELECTORS.clientApps.statusRetryButton(appId))
    ).toBeVisible()
  }

  async expectStatusConfirmed(appId: string): Promise<void> {
    await expect(this.page.locator(SELECTORS.clientApps.statusError(appId))).toBeHidden()
    await expect(
      this.page.locator(SELECTORS.clientApps.statusRetryButton(appId))
    ).toBeHidden()
    await expect(
      this.page.locator(SELECTORS.clientApps.enabledSwitch(appId))
    ).toBeEnabled()
  }

  async retryRowStatus(appId: string): Promise<void> {
    await this.smartClick(this.page.locator(SELECTORS.clientApps.statusRetryButton(appId)))
  }

  async clientAppExists(appIdOrName: string): Promise<boolean> {
    const nameCell = this.page.getByText(appIdOrName, { exact: true }).first()
    return await nameCell.isVisible({ timeout: 5000 }).catch(() => false)
  }

  async waitForClientAppByName(name: string, timeout: number = 10000): Promise<void> {
    await expect(this.page.getByText(name, { exact: true })).toBeVisible({ timeout })
  }

  async getClientIdByName(name: string): Promise<string> {
    const nameCell = this.page.getByText(name, { exact: true }).first()
    // The list row lands with the post-navigation refetch; isVisible() is an
    // instant check that loses that race — wait for the row to actually render.
    await expect(nameCell).toBeVisible({ timeout: 10000 })

    const row = nameCell.locator('xpath=ancestor::tr[1]')
    const appId = await row.getAttribute('data-app-id')

    return appId || ''
  }

  async search(query: string): Promise<void> {
    const searchInput = this.page.getByPlaceholder(/search/i)
    await searchInput.fill(query)
  }

  async getClientAppsList(): Promise<Array<{ id: string; clientId: string; name: string }>> {
    await this.waitForReady()

    const rows = this.page.locator('[data-app-id]')
    const count = await rows.count()

    const apps: Array<{ id: string; clientId: string; name: string }> = []

    for (let i = 0; i < count; i++) {
      const row = rows.nth(i)
      const id = await row.getAttribute('data-app-id')
      const clientId = await row.getAttribute('data-client-id')
      const name = await row.locator('[data-field="name"]').textContent()

      if (id && clientId && name) {
        apps.push({ id, clientId, name })
      }
    }

    return apps
  }

  async getValidationErrors(): Promise<string[]> {
    const errors: string[] = []

    const errorElements = this.formPage.locator('[role="alert"], .text-destructive')
    const count = await errorElements.count()

    for (let i = 0; i < count; i++) {
      const errorText = await errorElements.nth(i).textContent()
      if (errorText && errorText.trim()) {
        errors.push(errorText.trim())
      }
    }

    return errors
  }

  async verifyPageTitle(expectedTitle: string): Promise<void> {
    await expect(this.pageTitle).toHaveText(expectedTitle)
    this.logger?.testCode.log(`Page title verified: "${expectedTitle}"`)
  }

  async verifyActiveTab(tabName: DialogTabName): Promise<void> {
    const tab = this.getTabLocator(tabName)
    await expect(tab).toHaveAttribute('data-state', 'active')
    this.logger?.testCode.log(`Active tab verified: ${tabName}`)
  }

  async verifySubmitButtonText(expectedText: string): Promise<void> {
    await expect(this.submitButton).toHaveText(expectedText)
    this.logger?.testCode.log(`Submit button text verified: "${expectedText}"`)
  }

  async verifyFieldValue(fieldSelector: string, expectedValue: string): Promise<void> {
    const field = this.formPage.locator(fieldSelector)
    const value = await field.inputValue()
    expect(value).toBe(expectedValue)
    this.logger?.testCode.log(`Field value verified: "${expectedValue}"`)
  }
}
