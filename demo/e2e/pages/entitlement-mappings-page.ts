import { Page, Locator, expect, type Response } from '@playwright/test'
import { SELECTORS } from '../selectors'
import { BasePage } from './base-page'
import type { UnifiedLogger } from 'playwright-unified-logger'

// US-EM-001 US-EM-002 US-EM-007. priceKey suffix = externalPriceId (Stripe) ?? mappingId (Creem,
// price-less provider) — callers must pass the provider-correct key. ProtectedPriceConfirmDialog
// is Cancel-only: the 409 active-subscription lock is backend-enforced; assert the count, dismiss.
export class EntitlementMappingsPage extends BasePage {
  readonly container: Locator
  readonly heading: Locator

  readonly readonlyPermBanner: Locator
  readonly webhookPriceUnresolvedBanner: Locator
  readonly emptyState: Locator

  readonly mappingProductList: Locator

  readonly mappingDetailPanel: Locator
  readonly detailHead: Locator
  readonly saveMappingButton: Locator

  readonly providerSyncButton: Locator
  readonly syncButton: Locator
  readonly syncResultProducts: Locator
  readonly syncResultPrices: Locator

  readonly protectedPriceConfirmDialog: Locator
  readonly protectedPriceActiveSubs: Locator
  readonly protectedPriceConfirmCancel: Locator

  readonly createMappingButton: Locator
  readonly createMappingForm: Locator

  constructor(page: Page, logger?: UnifiedLogger) {
    super(page, logger)
    this.container = page.locator(SELECTORS.multiPriceMapping.page)
    this.heading = page.locator('[data-testid="entitlement-mappings-heading"]')

    this.readonlyPermBanner = page.locator(SELECTORS.multiPriceMapping.readonlyPermBanner)
    this.webhookPriceUnresolvedBanner = page.locator(
      SELECTORS.multiPriceMapping.webhookPriceUnresolvedBanner,
    )
    this.emptyState = page.locator(SELECTORS.multiPriceMapping.emptyState)

    this.mappingProductList = page.locator(SELECTORS.multiPriceMapping.mappingProductList)

    this.mappingDetailPanel = page.locator(SELECTORS.multiPriceMapping.mappingDetailPanel)
    this.detailHead = page.locator(SELECTORS.multiPriceMapping.detailHead)
    this.saveMappingButton = page.locator(SELECTORS.multiPriceMapping.saveMappingButton)

    // provider-sync-button is a wrapper <div>; one sync Button per configured provider
    // (data-testid="sync-button" + data-provider="<platform>")
    this.providerSyncButton = page.locator(SELECTORS.multiPriceMapping.providerSyncButton)
    this.syncButton = this.providerSyncButton.locator(SELECTORS.multiPriceMapping.syncButton)
    this.syncResultProducts = this.providerSyncButton.locator(
      SELECTORS.multiPriceMapping.syncResultProducts,
    )
    this.syncResultPrices = this.providerSyncButton.locator(
      SELECTORS.multiPriceMapping.syncResultPrices,
    )

    this.protectedPriceConfirmDialog = page.locator(
      SELECTORS.multiPriceMapping.protectedPriceConfirmDialog,
    )
    this.protectedPriceActiveSubs = page.locator(
      SELECTORS.multiPriceMapping.protectedPriceActiveSubs,
    )
    this.protectedPriceConfirmCancel = page.locator(
      SELECTORS.multiPriceMapping.protectedPriceConfirmCancel,
    )

    this.createMappingButton = page.locator(SELECTORS.iap.createMappingButton)
    this.createMappingForm = page.locator(SELECTORS.iap.createMappingPage)
  }

  // Sidebar entry testid is i18n-derived; always navigate by route
  async goto(realmId: string = 'admin'): Promise<void> {
    await super.goto(`/${realmId}/manage/billing/entitlement-mappings`)
    await this.waitForReady()
  }

  async waitForReady(): Promise<void> {
    await expect(this.container).toBeVisible()
    await expect(this.heading).toBeVisible()
  }

  // Loading skeleton renders neither the list nor the empty-state testid
  async waitForDataLoaded(timeout: number = 10000): Promise<void> {
    await this.page
      .locator(
        `${SELECTORS.multiPriceMapping.mappingProductList}, ${SELECTORS.multiPriceMapping.emptyState}`,
      )
      .first()
      .waitFor({ state: 'visible', timeout })
  }

  async isListEmpty(): Promise<boolean> {
    return await this.isVisible(this.emptyState)
  }

  async selectProduct(productId: string): Promise<void> {
    const row = this.page.locator(SELECTORS.multiPriceMapping.mappingProductRow(productId))
    await this.smartClick(row)
    await expect(this.mappingDetailPanel).toBeVisible({ timeout: 5000 })
  }

  async selectFirstProduct(): Promise<void> {
    const row = this.page.locator(SELECTORS.multiPriceMapping.firstMappingProductRow()).first()
    await this.smartClick(row)
    await expect(this.mappingDetailPanel).toBeVisible({ timeout: 5000 })
  }

  async isProductSelected(productId: string): Promise<boolean> {
    const row = this.page.locator(SELECTORS.multiPriceMapping.mappingProductRow(productId))
    const current = await row.getAttribute('aria-current')
    return current === 'true'
  }

  // priceKey = externalPriceId (Stripe) or mappingId (Creem price-less rows) — see class note
  getPriceEditRow(priceKey: string): Locator {
    return this.mappingDetailPanel.locator(SELECTORS.multiPriceMapping.priceEditRow(priceKey))
  }

  getMetadataBlock(priceKey: string): Locator {
    return this.mappingDetailPanel.locator(
      SELECTORS.multiPriceMapping.priceMetadataBlock(priceKey),
    )
  }

  getMetadataEntry(scope: 'product' | 'price', key: string): Locator {
    return this.mappingDetailPanel.locator(
      SELECTORS.multiPriceMapping.metadataEntry(scope, key),
    )
  }

  async getMetadataEntryValue(scope: 'product' | 'price', key: string): Promise<string> {
    return (await this.getMetadataEntry(scope, key).textContent())?.trim() ?? ''
  }

  async getProductRowLabel(productId: string): Promise<string> {
    return (
      await this.page
        .locator(SELECTORS.multiPriceMapping.mappingProductRow(productId))
        .textContent()
    )?.trim() ?? ''
  }

  async getDetailHeadLabel(): Promise<string> {
    return (await this.detailHead.textContent())?.trim() ?? ''
  }

  getBillingTypeInput(priceKey: string): Locator {
    return this.getPriceEditRow(priceKey).locator(
      SELECTORS.multiPriceMapping.priceBillingType(priceKey),
    )
  }

  getBillingPeriodInput(priceKey: string): Locator {
    return this.getReadonlyFieldInput(priceKey, 'Period')
  }

  async getPriceDisplayValue(priceKey: string): Promise<string> {
    // No labeled 'Price' readonly input anymore — the formatted amount leads the catalog status line
    const status = this.getPriceEditRow(priceKey).locator(
      SELECTORS.multiPriceMapping.catalogStatus(),
    )
    await expect(status).toBeVisible()
    return ((await status.locator('span').first().textContent()) ?? '').trim()
  }

  async getBillingPeriodValue(priceKey: string): Promise<string> {
    return this.getReadonlyFieldValue(priceKey, 'Period')
  }

  async getEntitlementKeyValue(priceKey: string): Promise<string> {
    return this.getReadonlyFieldValue(priceKey, 'Entitlement key')
  }

  // Reuses existing fixed rules so repeated demo runs don't accumulate; disables other
  // enabled rules before saving the chosen one
  async configureFixedPointRule(priceKey: string, pointsAmount: number): Promise<void> {
    const editor = this.getPriceEditRow(priceKey).locator(SELECTORS.pointRule.list)
    await expect(editor).toBeVisible()

    const enabledSwitches = editor.locator('[data-testid^="point-rule-enabled-"]')
    const amountInputs = editor.locator('[data-testid^="point-rule-amount-"]')
    let targetAmount = amountInputs.first()

    if ((await amountInputs.count()) === 0) {
      for (let i = 0; i < (await enabledSwitches.count()); i++) {
        const enabledSwitch = enabledSwitches.nth(i)
        if (await enabledSwitch.isChecked()) await this.smartClick(enabledSwitch)
      }
      await this.smartClick(editor.locator(SELECTORS.pointRule.addButton))
      targetAmount = editor.locator('[data-testid^="point-rule-amount-"]').last()
    }

    const targetRule = targetAmount.locator(
      'xpath=ancestor::div[starts-with(@data-testid,"point-rule-")][1]',
    )
    const targetEnabled = targetRule.locator('[data-testid^="point-rule-enabled-"]')
    const targetRuleId = await targetRule.getAttribute('data-testid')
    for (let i = 0; i < (await enabledSwitches.count()); i++) {
      const enabledSwitch = enabledSwitches.nth(i)
      const ownerRuleId = await enabledSwitch.evaluate(
        (node) =>
          node.parentElement
            ?.closest('div[data-testid^="point-rule-"]')
            ?.getAttribute('data-testid') ?? null,
      )
      if ((await enabledSwitch.isChecked()) && ownerRuleId !== targetRuleId) {
        await this.smartClick(enabledSwitch)
      }
    }
    if (!(await targetEnabled.isChecked())) await this.smartClick(targetEnabled)

    const bucketSelect = targetRule.locator(SELECTORS.pointRule.bucketSelect)
    await this.smartClick(bucketSelect)
    await this.smartClick(this.page.locator('[role="option"]:not([data-disabled])').first())
    await this.fillField(targetAmount, String(pointsAmount))
  }

  async getFixedPointRuleAmount(priceKey: string): Promise<string> {
    const editor = this.getPriceEditRow(priceKey).locator(SELECTORS.pointRule.list)
    const amountInputs = editor.locator('[data-testid^="point-rule-amount-"]')
    for (let i = 0; i < (await amountInputs.count()); i++) {
      const amount = amountInputs.nth(i)
      const rule = amount.locator(
        'xpath=ancestor::div[starts-with(@data-testid,"point-rule-")][1]',
      )
      if (await rule.locator('[data-testid^="point-rule-enabled-"]').isChecked()) {
        return await amount.inputValue()
      }
    }
    throw new Error(`No enabled fixed point rule found for price ${priceKey}`)
  }

  async clearPointRules(priceKey: string): Promise<void> {
    const editor = this.getPriceEditRow(priceKey).locator(SELECTORS.pointRule.list)
    const enabledSwitches = editor.locator('[data-testid^="point-rule-enabled-"]')
    for (let i = (await enabledSwitches.count()) - 1; i >= 0; i--) {
      const enabledSwitch = enabledSwitches.nth(i)
      if (!(await enabledSwitch.isChecked())) continue
      const rule = enabledSwitch.locator(
        'xpath=ancestor::div[starts-with(@data-testid,"point-rule-")][1]',
      )
      await this.smartClick(rule.locator('[data-testid^="point-rule-remove-"]'))
    }
  }

  async getEnabledPointRuleCount(priceKey: string): Promise<number> {
    const editor = this.getPriceEditRow(priceKey).locator(SELECTORS.pointRule.list)
    const enabledSwitches = editor.locator('[data-testid^="point-rule-enabled-"]')
    let enabledCount = 0
    for (let i = 0; i < (await enabledSwitches.count()); i++) {
      if (await enabledSwitches.nth(i).isChecked()) enabledCount += 1
    }
    return enabledCount
  }

  getPriceEnabledToggle(priceKey: string): Locator {
    return this.mappingDetailPanel.locator(
      SELECTORS.multiPriceMapping.priceEnabledToggle(priceKey),
    )
  }

  getSharedKeyChip(entitlementKey: string): Locator {
    return this.mappingDetailPanel.locator(
      SELECTORS.multiPriceMapping.sharedKeyChip(entitlementKey),
    )
  }

  // RoleSelector (Radix Popover + cmdk): the closed trigger shows role-name badges only (no
  // data-role-id); items are page-scoped (portaled content) and the popover STAYS OPEN after
  // selection — press Escape before clicking save or Radix focus intercepts it. Selected ⇔ Check
  // svg has opacity-100.
  // Same priceKey suffix rule as the price-edit-row (externalPriceId ?? mappingId).
  getGrantedRolesField(priceKey: string): Locator {
    return this.mappingDetailPanel.locator(`[data-testid="price-granted-roles-${priceKey}"]`)
  }

  // Opens the popover, scans role-selector-item-* Check icons for opacity-100, then
  // Escape-closes. Does NOT save — callers persist via saveChanges().
  async getGrantedRoles(priceKey: string): Promise<string[]> {
    const field = this.getGrantedRolesField(priceKey)
    await expect(field).toBeVisible()

    const trigger = field.locator(SELECTORS.apiKeyRoles.roleSelectorTrigger)
    await this.smartClick(trigger)

    await expect(this.page.getByTestId('role-selector-search')).toBeVisible({
      timeout: 5000,
    })

    const items = this.page.locator(`[data-testid^="role-selector-item-"]`)
    const count = await items.count()
    const selectedIds: string[] = []
    for (let i = 0; i < count; i++) {
      const item = items.nth(i)
      const testid = (await item.getAttribute('data-testid')) ?? ''
      const roleId = testid.replace(/^role-selector-item-/, '')
      const check = item.locator('svg').first()
      const cls = (await check.getAttribute('class')) ?? ''
      if (cls.includes('opacity-100')) {
        selectedIds.push(roleId)
      }
    }

    await this.page.keyboard.press('Escape')
    return selectedIds
  }

  // Toggles requested roles ON (already-selected left as-is); Escape at the end; no save
  async selectGrantedRoles(priceKey: string, roleIds: string[]): Promise<void> {
    const field = this.getGrantedRolesField(priceKey)
    await expect(field).toBeVisible()

    const trigger = field.locator(SELECTORS.apiKeyRoles.roleSelectorTrigger)
    await this.smartClick(trigger)
    await expect(this.page.getByTestId('role-selector-search')).toBeVisible({
      timeout: 5000,
    })

    for (const roleId of roleIds) {
      const item = this.page.getByTestId(`role-selector-item-${roleId}`)
      await expect(item).toBeVisible({ timeout: 5000 })
      // Toggle semantics: a second click would deselect
      const check = item.locator('svg').first()
      const cls = (await check.getAttribute('class')) ?? ''
      if (!cls.includes('opacity-100')) {
        await this.smartClick(item)
      }
    }

    await this.page.keyboard.press('Escape')
  }

  async clearGrantedRoles(priceKey: string): Promise<void> {
    const field = this.getGrantedRolesField(priceKey)
    await expect(field).toBeVisible()

    const trigger = field.locator(SELECTORS.apiKeyRoles.roleSelectorTrigger)
    await this.smartClick(trigger)
    await expect(this.page.getByTestId('role-selector-search')).toBeVisible({
      timeout: 5000,
    })

    const items = this.page.locator(`[data-testid^="role-selector-item-"]`)
    const count = await items.count()
    for (let i = 0; i < count; i++) {
      const item = items.nth(i)
      const check = item.locator('svg').first()
      const cls = (await check.getAttribute('class')) ?? ''
      if (cls.includes('opacity-100')) {
        await this.smartClick(item)
      }
    }

    await this.page.keyboard.press('Escape')
  }

  private async getReadonlyFieldValue(priceKey: string, label: string): Promise<string> {
    const input = this.getReadonlyFieldInput(priceKey, label)
    await expect(input).toBeVisible()
    return await input.inputValue()
  }

  private getReadonlyFieldInput(priceKey: string, label: string): Locator {
    // The row's first div is the catalog status line; labeled readonly fields live in a
    // later grid — search the whole row, not div[1]
    const row = this.getPriceEditRow(priceKey)
    const field = row
      .locator(`xpath=.//label[normalize-space()='${label}']`)
      .locator('xpath=ancestor::div[starts-with(@class,"space-y-1")][1]')
    return field.locator('input').first()
  }

  // NOTE: when the price protects active subscriptions the backend rejects the disable
  // with 409 AFTER save (the toggle is not pre-disabled client-side); callers follow
  // with saveChanges() + expectProtectedPriceDialog()
  async togglePriceEnabled(priceKey: string): Promise<void> {
    const toggle = this.getPriceEnabledToggle(priceKey)
    await this.smartClick(toggle)
  }

  // No response wait — callers assert via the appropriate expect* (banner/dialog/panel)
  async saveChanges(): Promise<void> {
    await expect(this.saveMappingButton).toBeVisible()
    await this.saveMappingButton.click()
  }

  waitForBatchPutResponse(timeoutMs = 15000): Promise<Response> {
    return this.page.waitForResponse(
      (resp) =>
        resp.url().includes('/api/bill/entitlement-mappings/batch') &&
        resp.request().method() === 'PUT',
      { timeout: timeoutMs },
    )
  }

  // Wait for the PUT before reloading/re-reading state, or the reload can abort the in-flight save
  async saveChangesAwaitBatchPut(timeoutMs = 15000): Promise<Response> {
    const [response] = await Promise.all([
      this.waitForBatchPutResponse(timeoutMs),
      this.saveChanges(),
    ])
    return response
  }

  async expectProtectedPriceDialog(): Promise<void> {
    await expect(this.protectedPriceConfirmDialog).toBeVisible({ timeout: 5000 })
    await expect(this.protectedPriceActiveSubs).toBeVisible()
  }

  async getProtectedPriceActiveSubs(): Promise<number> {
    await expect(this.protectedPriceActiveSubs).toBeVisible()
    const text = (await this.protectedPriceActiveSubs.textContent()) || ''
    const match = text.match(/\d+/)
    return match ? Number(match[0]) : 0
  }

  // Cancel is the only action — no proceed button (lock is backend-enforced)
  async cancelProtectedPrice(): Promise<void> {
    await expect(this.protectedPriceConfirmCancel).toBeVisible()
    await this.protectedPriceConfirmCancel.click()
    await expect(this.protectedPriceConfirmDialog).toBeHidden({ timeout: 3000 })
  }

  async expectWebhookUnresolvedBanner(): Promise<void> {
    await expect(this.webhookPriceUnresolvedBanner).toBeVisible()
  }

  // One sync button per configured provider, scoped by data-provider; returns the parsed
  // {productsSynced, pricesSynced} counts (0s when sync fails with test credentials)
  async sync(
    provider: 'stripe' | 'creem',
  ): Promise<{ productsSynced: number; pricesSynced: number }> {
    await expect(this.providerSyncButton).toBeVisible()
    const providerSyncButton = this.providerSyncButton.locator(
      `[data-testid="sync-button"][data-provider="${provider}"]`
    )

    await this.smartClick(providerSyncButton)

    const resultVisible = await this.syncResultProducts
      .waitFor({ state: 'visible', timeout: 10000 })
      .then(() => true)
      .catch(() => false)

    if (!resultVisible) {
      return { productsSynced: 0, pricesSynced: 0 }
    }

    const productsText = (await this.syncResultProducts.textContent()) || ''
    const pricesText = (await this.syncResultPrices.textContent()) || ''
    const productsMatch = productsText.match(/\d+/)
    const pricesMatch = pricesText.match(/\d+/)
    return {
      productsSynced: productsMatch ? Number(productsMatch[0]) : 0,
      pricesSynced: pricesMatch ? Number(pricesMatch[0]) : 0,
    }
  }

  // Toolbar button renders only with billing.manage; timeout covers the route's lazy chunk load
  async openCreateMappingPage(): Promise<void> {
    await expect(this.createMappingButton).toBeVisible()
    await this.smartClick(this.createMappingButton)
    await expect(this.createMappingForm).toBeVisible({ timeout: 10000 })
  }

  private async pickCreateMappingSelectOption(
    triggerTestId: string,
    optionName: string,
  ): Promise<void> {
    // triggerTestId is a full attribute selector from SELECTORS.iap — use locator(),
    // not getByTestId (which expects a bare testid and would double-wrap, matching nothing)
    await this.smartClick(this.page.locator(triggerTestId))
    const option = this.page.getByRole('option', { name: optionName, exact: true })
    await expect(option).toBeVisible({ timeout: 5000 })
    await option.click()
  }

  // Bucket ids are dynamic — select by display NAME; falls back to the first option
  // (recorded gap: seed bucket display name not stable across envs)
  private async selectCreateMappingBucket(bucketName?: string): Promise<string> {
    await this.smartClick(
      this.createMappingForm.locator(SELECTORS.pointRule.bucketSelect),
    )
    if (bucketName) {
      const named = this.page.getByRole('option', { name: bucketName, exact: true })
      await expect(named).toBeVisible({ timeout: 5000 })
      await named.click()
      return bucketName
    }
    // getByRole('option') resolves lazily, so wait for at least one to be visible first
    const firstOption = this.page.getByRole('option').first()
    await expect(firstOption).toBeVisible({ timeout: 5000 })
    const name = (await firstOption.textContent())?.trim() ?? '<first-bucket>'
    await firstOption.click()
    return name
  }

  // US-IAP-002. Drives Radix selects by visible option name (en locale: 'App Store'/'Google
  // Play', 'Recurring'/'One-time', 'Month'/'Year'), bucket by display name ('Primary Pool'
  // seeded). Does NOT submit — the caller drives the outcome assertion.
  async fillCreateMappingForm(values: {
    provider: 'apple' | 'google'
    externalProductId: string
    entitlementKey: string
    bucketName?: string
    billingType: 'recurring' | 'one_time'
    billingPeriod?: 'monthly' | 'yearly'
    pointRuleTriggers: Array<
      'topup' | 'subscription_initial' | 'subscription_renewal' | 'subscription_upgrade'
    >
    pointsAmount: number
    validityDays?: number
    externalPriceId?: string
  }): Promise<void> {
    await this.openCreateMappingPage()

    const providerOptionName =
      values.provider === 'apple' ? 'App Store' : 'Google Play'
    await this.pickCreateMappingSelectOption(
      SELECTORS.iap.createMappingProviderSelect,
      providerOptionName,
    )

    await this.fillField(
      this.page.locator(SELECTORS.iap.createMappingExternalProductIdInput),
      values.externalProductId,
    )

    if (values.externalPriceId !== undefined) {
      await this.fillField(
        this.page.locator(SELECTORS.iap.createMappingExternalPriceIdInput),
        values.externalPriceId,
      )
    }

    await this.fillField(
      this.page.locator(SELECTORS.iap.createMappingEntitlementKeyInput),
      values.entitlementKey,
    )

    const billingTypeOptionName =
      values.billingType === 'recurring' ? 'Recurring' : 'One-time'
    await this.pickCreateMappingSelectOption(
      SELECTORS.iap.createMappingBillingTypeSelect,
      billingTypeOptionName,
    )

    // Billing Period select renders for recurring only
    if (values.billingType === 'recurring' && values.billingPeriod) {
      const periodOptionName = values.billingPeriod === 'monthly' ? 'Month' : 'Year'
      await this.pickCreateMappingSelectOption(
        SELECTORS.iap.createMappingBillingPeriodSelect,
        periodOptionName,
      )
    }

    const addRule = this.createMappingForm.locator(SELECTORS.pointRule.addButton)
    await expect(addRule).toBeVisible({ timeout: 5000 })
    await this.smartClick(addRule)
    await this.selectCreateMappingBucket(values.bucketName)

    for (const trigger of values.pointRuleTriggers) {
      const checkbox = this.createMappingForm.locator(
        SELECTORS.pointRule.trigger(trigger),
      )
      await expect(checkbox).toBeVisible({ timeout: 5000 })
      if ((await checkbox.getAttribute('data-state')) !== 'checked') {
        await this.smartClick(checkbox)
      }
    }

    await this.fillField(
      this.createMappingForm.locator(SELECTORS.pointRule.amountInput('new-0')),
      String(values.pointsAmount),
    )
    if (values.validityDays !== undefined) {
      await this.fillField(
        this.createMappingForm.locator(SELECTORS.pointRule.validityInput('new-0')),
        String(values.validityDays),
      )
    }

  }

  async submitCreateMapping(): Promise<void> {
    const submit = this.page.locator(SELECTORS.iap.createMappingSubmitButton)
    await expect(submit).toBeVisible()
    await submit.click()
  }

  // 409 (provider, externalProductId) collision surfaces inline (NOT a toast — toasts
  // auto-dismiss and must not be the primary assertion)
  async expectCreateMappingDuplicateError(): Promise<void> {
    await expect(
      this.page.locator(SELECTORS.iap.createMappingSubmitError),
    ).toBeVisible({ timeout: 10000 })
  }

  async expectCreateMappingFormClosed(): Promise<void> {
    await expect(
      this.page.locator(SELECTORS.iap.createMappingPage),
    ).toBeHidden({ timeout: 10000 })
  }

  async expectCreateMappingFormOpen(): Promise<void> {
    await expect(
      this.page.locator(SELECTORS.iap.createMappingPage),
    ).toBeVisible()
  }
}
