// Secret reveal page (/manage/webhooks/reveal) is reachable only via router state right
// after create/rotate — a direct visit or refresh has no state and bounces back to the list.

import { Page, Locator, expect, type APIRequestContext } from '@playwright/test'
import { SELECTORS } from '../selectors'
import { BACKEND_BASE_URL } from '../helpers/ext-api-helper'
import { BasePage } from './base-page'
import type { UnifiedLogger } from 'playwright-unified-logger'

export type WebhookEventCategory = 'user_lifecycle' | 'role_events' | 'subscription_lifecycle'

const WEBHOOK_EVENT_CATEGORIES: readonly WebhookEventCategory[] = [
  'user_lifecycle',
  'role_events',
  'subscription_lifecycle',
]

export interface WebhookSubscriptionFormData {
  endpointUrl: string
  eventCategories: WebhookEventCategory[]
}

interface SubscriptionListItem {
  id: string
  endpointUrl: string
  status: string
}

interface SubscriptionListResponse {
  items: SubscriptionListItem[]
  total: number
}

// Management API is reached on the backend port (BACKEND_BASE_URL), not via the frontend dev server
export function webhookSubscriptionsApiUrl(): string {
  return `${BACKEND_BASE_URL}/api/webhooks`
}

// Returns every subscription of the admin's realm (a realm holds at most 20)
export async function listWebhookSubscriptionsViaApi(
  api: APIRequestContext
): Promise<SubscriptionListItem[]> {
  const response = await api.get(webhookSubscriptionsApiUrl(), {
    params: { page: 0, pageSize: 100 },
  })
  if (!response.ok()) {
    throw new Error(
      `Listing webhook subscriptions failed: status=${response.status()} body=${await response.text()}`
    )
  }
  return ((await response.json()) as SubscriptionListResponse).items
}

// Runner's generic cleanup covers users/plans only; subscriptions are unique per realm+URL,
// so a demo failing midway would leave them behind and a rerun would hit 409
export async function deleteWebhookSubscriptionsViaApi(
  api: APIRequestContext,
  endpointUrlPrefix: string
): Promise<number> {
  // Re-list after every delete instead of walking pages: deleting shifts later page offsets
  for (let removed = 0; ; removed++) {
    const target = (await listWebhookSubscriptionsViaApi(api)).find((item) =>
      item.endpointUrl.startsWith(endpointUrlPrefix)
    )
    if (!target) {
      return removed
    }
    const deleteResponse = await api.delete(`${BACKEND_BASE_URL}/api/webhooks/${target.id}`)
    // 404 means another cleanup already removed it
    if (!deleteResponse.ok() && deleteResponse.status() !== 404) {
      throw new Error(
        `Deleting webhook subscription ${target.id} failed: status=${deleteResponse.status()}`
      )
    }
  }
}

export class WebhooksPage extends BasePage {
  readonly container: Locator
  readonly heading: Locator
  readonly addButton: Locator

  readonly formPage: Locator
  readonly pageTitle: Locator
  readonly endpointUrlInput: Locator
  readonly endpointUrlError: Locator
  readonly categoriesError: Locator
  readonly saveButton: Locator
  // Only the edit form shows them, above the fields.
  readonly formStatusBadge: Locator
  readonly formSecretHint: Locator

  readonly revealPage: Locator
  readonly secretValue: Locator
  readonly copyButton: Locator
  readonly doneButton: Locator

  readonly rotateDialog: Locator
  readonly rotateCancelButton: Locator
  readonly rotateConfirmButton: Locator

  readonly deleteDialog: Locator
  readonly deleteCancelButton: Locator
  readonly deleteConfirmButton: Locator

  constructor(page: Page, logger?: UnifiedLogger) {
    super(page, logger)

    this.container = this.page.locator(SELECTORS.webhooks.page)
    this.heading = this.page.locator(SELECTORS.webhooks.heading)
    this.addButton = this.page.locator(SELECTORS.webhooks.addButton)

    this.formPage = this.page.locator(SELECTORS.webhookForm.page)
    this.pageTitle = this.page.locator(SELECTORS.webhookForm.pageTitle)
    this.endpointUrlInput = this.page.locator(SELECTORS.webhookForm.endpointUrlInput)
    this.endpointUrlError = this.page.locator(SELECTORS.webhookForm.endpointUrlError)
    this.categoriesError = this.page.locator(SELECTORS.webhookForm.categoriesError)
    this.saveButton = this.page.locator(SELECTORS.webhookForm.saveButton)
    this.formStatusBadge = this.page.locator(SELECTORS.webhookForm.statusBadge)
    this.formSecretHint = this.page.locator(SELECTORS.webhookForm.secretHint)

    this.revealPage = this.page.locator(SELECTORS.webhookReveal.page)
    this.secretValue = this.page.locator(SELECTORS.webhookReveal.secretValue)
    this.copyButton = this.page.locator(SELECTORS.webhookReveal.copyButton)
    this.doneButton = this.page.locator(SELECTORS.webhookReveal.doneButton)

    this.rotateDialog = this.page.locator(SELECTORS.webhookRotateSecret.dialog)
    this.rotateCancelButton = this.page.locator(SELECTORS.webhookRotateSecret.cancelButton)
    this.rotateConfirmButton = this.page.locator(SELECTORS.webhookRotateSecret.confirmButton)
    this.deleteDialog = this.page.locator(SELECTORS.webhookDelete.dialog)
    this.deleteCancelButton = this.page.locator(SELECTORS.webhookDelete.cancelButton)
    this.deleteConfirmButton = this.page.locator(SELECTORS.webhookDelete.confirmButton)
  }

  async goto(realmId: string = 'admin'): Promise<void> {
    // Route through super.goto so the path composes with BASE_URL (a bare relative path
    // would resolve against Playwright's localhost baseURL)
    await super.goto(`/${realmId}/manage/webhooks`)
    await this.waitForReady()
  }

  // Sidebar entry only renders for holders of webhooks.view
  async openFromSidebar(): Promise<void> {
    await this.smartClick(this.page.locator(SELECTORS.sidebar.menuWebhooks))
    await this.waitForReady()
  }

  async waitForReady(): Promise<void> {
    await expect(this.container).toBeVisible()
    await expect(this.heading).toBeVisible()
  }

  async clickAddButton(): Promise<void> {
    await this.smartClick(this.addButton)
    await this.waitForFormPage()
    this.logger?.testCode.log('New Webhook Subscription form page opened')
  }

  async gotoEditPage(row: Locator): Promise<void> {
    await this.smartClick(row.locator(SELECTORS.webhooks.editButton))
    await this.waitForFormPage()
    this.logger?.testCode.log('Edit Webhook Subscription form page opened')
  }

  async waitForFormPage(): Promise<void> {
    await expect(this.formPage).toBeVisible()
    await expect(this.pageTitle).toBeVisible()
  }

  // Callback URLs are unique per realm, so the URL identifies the row
  async waitForSubscription(endpointUrl: string, timeout: number = 10000): Promise<Locator> {
    const urlCell = this.page.getByText(endpointUrl, { exact: true })
    await expect(urlCell, `Webhook subscription "${endpointUrl}" to be listed`).toBeVisible({
      timeout,
    })
    return urlCell.locator('xpath=ancestor::tr[1]')
  }

  async waitForSubscriptionToBeGone(endpointUrl: string): Promise<void> {
    await expect(
      this.page.getByText(endpointUrl, { exact: true }),
      `Webhook subscription "${endpointUrl}" to be gone`
    ).toBeHidden({ timeout: 10000 })
  }

  async getStatusText(row: Locator): Promise<string> {
    return (await row.locator(SELECTORS.webhooks.statusBadge).textContent())?.trim() ?? ''
  }

  // List refetches after a status write, so the badge flips a moment after the response
  async expectStatus(row: Locator, status: string): Promise<void> {
    await expect(row.locator(SELECTORS.webhooks.statusBadge)).toHaveText(status)
  }

  async getCategoryLabels(row: Locator): Promise<string[]> {
    const badges = row.locator(SELECTORS.webhooks.categories).locator(':scope > *')
    return (await badges.allTextContents()).map((text) => text.trim())
  }

  async getSecretHint(row: Locator): Promise<string> {
    return (await row.locator(SELECTORS.webhooks.secretHint).textContent())?.trim() ?? ''
  }

  private categoryCheckbox(category: WebhookEventCategory): Locator {
    return this.page.locator(SELECTORS.webhookForm.categoryCheckbox(category))
  }

  // Checkboxes are driven to absolute states — works on the empty create form
  // and on a pre-filled edit form alike
  async fillSubscriptionForm(data: WebhookSubscriptionFormData): Promise<void> {
    await this.fillField(this.endpointUrlInput, data.endpointUrl)
    for (const category of WEBHOOK_EVENT_CATEGORIES) {
      await this.setCheckbox(
        this.categoryCheckbox(category),
        data.eventCategories.includes(category)
      )
    }
  }

  async getFormValues(): Promise<WebhookSubscriptionFormData> {
    const eventCategories: WebhookEventCategory[] = []
    for (const category of WEBHOOK_EVENT_CATEGORIES) {
      if (await this.categoryCheckbox(category).isChecked()) {
        eventCategories.push(category)
      }
    }
    return {
      endpointUrl: await this.endpointUrlInput.inputValue(),
      eventCategories,
    }
  }

  async getFormSecretHint(): Promise<string> {
    return (await this.formSecretHint.textContent())?.replace(/^.*?:\s*/, '') ?? ''
  }

  // No response wait — for submits the form must reject on its own (no request sent)
  async clickSave(): Promise<void> {
    await this.smartClick(this.saveButton)
  }

  // List GET shares the collection path, so only write methods are matched; caller asserts what follows
  async saveForm(): Promise<void> {
    await expect(this.saveButton).toBeEnabled()
    const [response] = await Promise.all([
      this.page.waitForResponse(
        (resp) =>
          new URL(resp.url()).pathname.startsWith('/api/webhooks') &&
          (resp.request().method() === 'POST' || resp.request().method() === 'PUT'),
        { timeout: 10000 },
      ),
      this.clickSave(),
    ])
    // Status asserted after the wait: a rejected save surfaces its real status, not a timeout
    expect(
      response.ok(),
      `Webhook save rejected: ${response.request().method()} ${response.url()}`
    ).toBe(true)
    this.logger?.testCode.log(`Save completed with status ${response?.status() ?? 'unknown'}`)
  }

  async waitForRevealPage(): Promise<void> {
    await expect(this.revealPage).toBeVisible({ timeout: 10000 })
    this.logger?.testCode.log('Signing secret reveal page visible')
  }

  async getRevealedSecret(): Promise<string> {
    await expect(this.secretValue).toBeVisible()
    return (await this.secretValue.textContent())?.trim() ?? ''
  }

  // The button only shows "Copied" after the clipboard write resolved — the feedback is the success signal
  async copySecret(): Promise<void> {
    await this.smartClick(this.copyButton)
    // The feedback reverts after ~2s; auto-wait catches it as soon as it shows
    await expect(this.copyButton).toContainText('Copied')
    this.logger?.testCode.log('Signing secret copied')
  }

  async returnToListFromReveal(): Promise<void> {
    await this.smartClick(this.doneButton)
    await this.waitForReady()
  }

  // The row offers exactly one status action per state; paused → Resume is system-set and not driven here
  async setSubscriptionStatus(row: Locator, status: 'disabled' | 'active'): Promise<void> {
    const button = row.locator(
      status === 'disabled' ? SELECTORS.webhooks.disableButton : SELECTORS.webhooks.enableButton
    )
    // Register the waiter before any click and race it with the click flow:
    // the status POST can complete before an awaited click returns, and a
    // Promise.all ensures the waiter's rejection is handled even if a click
    // fails first.
    const [response] = await Promise.all([
      this.page.waitForResponse(
        (resp) =>
          /\/api\/webhooks\/[^/]+\/status$/.test(new URL(resp.url()).pathname) &&
          resp.request().method() === 'POST',
        { timeout: 10000 },
      ),
      (async () => {
        // Disabling a live subscription asks for confirmation before the
        // status POST fires; enabling runs directly. Confirm when present.
        if (status === 'disabled') {
          await this.smartClick(button)
          const dialogShown = await this.page
            .locator('[data-testid="disable-webhook-dialog"]')
            .waitFor({ state: 'visible', timeout: 5000 })
            .then(() => true)
            .catch(() => false)
          if (dialogShown) {
            await this.smartClick(
              this.page.locator('[data-testid="confirm-disable-webhook-button"]')
            )
          }
        } else {
          await this.smartClick(button)
        }
      })(),
    ] as const)
    expect(
      response.ok(),
      `Subscription status write rejected: POST ${response.url()}`
    ).toBe(true)
    this.logger?.testCode.log(`Subscription status set to "${status}"`)
  }

  async openRotateDialog(row: Locator): Promise<void> {
    await this.smartClick(row.locator(SELECTORS.webhooks.rotateSecretButton))
    await expect(this.rotateDialog).toBeVisible({ timeout: 10000 })
  }

  async cancelRotate(): Promise<void> {
    await this.smartClick(this.rotateCancelButton)
    await expect(this.rotateDialog).toBeHidden({ timeout: 5000 })
  }

  async confirmRotate(): Promise<void> {
    const [response] = await Promise.all([
      this.page.waitForResponse(
        (resp) =>
          /\/api\/webhooks\/[^/]+\/rotate-secret$/.test(new URL(resp.url()).pathname) &&
          resp.request().method() === 'POST',
        { timeout: 10000 },
      ),
      this.smartClick(this.rotateConfirmButton),
    ])
    expect(
      response.ok(),
      `Secret rotation rejected: POST ${response.url()}`
    ).toBe(true)
    await this.waitForRevealPage()
  }

  async rotateSecret(row: Locator): Promise<void> {
    await this.openRotateDialog(row)
    await this.confirmRotate()
  }

  async openDeleteDialog(row: Locator): Promise<void> {
    await this.smartClick(row.locator(SELECTORS.webhooks.deleteButton))
    await expect(this.deleteDialog).toBeVisible({ timeout: 10000 })
  }

  async cancelDelete(): Promise<void> {
    await this.smartClick(this.deleteCancelButton)
    await expect(this.deleteDialog).toBeHidden({ timeout: 5000 })
  }

  async confirmDelete(endpointUrl: string): Promise<void> {
    const [response] = await Promise.all([
      this.page.waitForResponse(
        (resp) =>
          /\/api\/webhooks\/[^/]+$/.test(new URL(resp.url()).pathname) &&
          resp.request().method() === 'DELETE',
        { timeout: 10000 },
      ),
      this.smartClick(this.deleteConfirmButton),
    ])
    expect(
      response.ok(),
      `Webhook subscription delete rejected: DELETE ${response.url()}`
    ).toBe(true)
    await this.waitForSubscriptionToBeGone(endpointUrl)
    this.logger?.testCode.log(`Deleted Webhook subscription "${endpointUrl}"`)
  }

  async deleteSubscription(row: Locator, endpointUrl: string): Promise<void> {
    await this.openDeleteDialog(row)
    await this.confirmDelete(endpointUrl)
  }
}
