/**
 * Webhooks Page Object
 *
 * Encapsulates outbound webhook subscription management pages:
 * - List: /{realmId}/manage/webhooks
 * - Create: /{realmId}/manage/webhooks/new
 * - Edit: /{realmId}/manage/webhooks/{subscriptionId}/edit
 * - Secret reveal: /{realmId}/manage/webhooks/reveal — reached only through
 *   router state right after create/rotate; a direct visit or a refresh has no
 *   state and bounces back to the list.
 *
 * @see frontend/src/components/webhooks/ (the data-testid source)
 */

import { Page, Locator, expect, type APIRequestContext } from '@playwright/test'
import { SELECTORS } from '../selectors'
import { BACKEND_BASE_URL } from '../helpers/ext-api-helper'
import { BasePage } from './base-page'
import type { UnifiedLogger } from 'playwright-unified-logger'

/** Event categories a subscription can pick, as sent on the wire. */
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

/**
 * URL of the management API's subscription collection. The management API is
 * reached on the backend port (BACKEND_BASE_URL), not through the frontend
 * dev server.
 */
export function webhookSubscriptionsApiUrl(): string {
  return `${BACKEND_BASE_URL}/api/webhooks`
}

/**
 * List the realm's webhook subscriptions through the management API
 *
 * @param api Bearer-authenticated context of one of the realm's admins
 * @returns Every subscription of that admin's realm (a realm holds at most 20)
 */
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

/**
 * Delete, through the management API, every subscription whose callback URL
 * starts with `endpointUrlPrefix`.
 *
 * The runner's generic cleanup covers users and subscription plans only, so a
 * demo that fails midway would otherwise leave its subscriptions behind (they
 * are unique per realm + URL, so a rerun would then hit a 409).
 *
 * @returns how many subscriptions were removed
 */
export async function deleteWebhookSubscriptionsViaApi(
  api: APIRequestContext,
  endpointUrlPrefix: string
): Promise<number> {
  // Re-list after every delete instead of walking pages: deleting shifts the
  // offsets of every later page.
  for (let removed = 0; ; removed++) {
    const target = (await listWebhookSubscriptionsViaApi(api)).find((item) =>
      item.endpointUrl.startsWith(endpointUrlPrefix)
    )
    if (!target) {
      return removed
    }
    const deleteResponse = await api.delete(`${BACKEND_BASE_URL}/api/webhooks/${target.id}`)
    // 404 means another cleanup already removed it.
    if (!deleteResponse.ok() && deleteResponse.status() !== 404) {
      throw new Error(
        `Deleting webhook subscription ${target.id} failed: status=${deleteResponse.status()}`
      )
    }
  }
}

/**
 * Webhooks Page Object
 *
 * @example
 * ```typescript
 * const webhooksPage = new WebhooksPage(page, logger)
 * await webhooksPage.goto()
 * await webhooksPage.clickAddButton()
 * await webhooksPage.fillSubscriptionForm({ endpointUrl, eventCategories: ['role_events'] })
 * await webhooksPage.saveForm()
 * await webhooksPage.waitForRevealPage()
 * ```
 */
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

  /**
   * Navigate to the Webhooks list page
   *
   * @param realmId Realm ID (defaults to 'admin')
   */
  async goto(realmId: string = 'admin'): Promise<void> {
    // Route through BasePage.goto so the path composes with BASE_URL (the
    // convention LoginPage and SettingsPage follow); a bare relative path
    // would resolve against Playwright's localhost baseURL instead.
    await super.goto(`/${realmId}/manage/webhooks`)
    await this.waitForReady()
  }

  /**
   * Open the Webhooks list through the sidebar entry — the path a Realm Admin
   * takes. The entry itself only renders for holders of `webhooks.view`.
   */
  async openFromSidebar(): Promise<void> {
    await this.smartClick(this.page.locator(SELECTORS.sidebar.menuWebhooks))
    await this.waitForReady()
  }

  /**
   * Wait for the list page to be visible
   */
  async waitForReady(): Promise<void> {
    await expect(this.container).toBeVisible()
    await expect(this.heading).toBeVisible()
  }

  /**
   * Open the create form from the list page's action button
   */
  async clickAddButton(): Promise<void> {
    await this.smartClick(this.addButton)
    await this.waitForFormPage()
    this.logger?.testCode.log('New Webhook Subscription form page opened')
  }

  /**
   * Open the edit form from a list row
   *
   * @param row List row of the subscription
   */
  async gotoEditPage(row: Locator): Promise<void> {
    await this.smartClick(row.locator(SELECTORS.webhooks.editButton))
    await this.waitForFormPage()
    this.logger?.testCode.log('Edit Webhook Subscription form page opened')
  }

  /**
   * Wait for the create/edit form to be visible
   */
  async waitForFormPage(): Promise<void> {
    await expect(this.formPage).toBeVisible()
    await expect(this.pageTitle).toBeVisible()
  }

  /**
   * Wait for the subscription with exactly this callback URL to be listed
   *
   * Callback URLs are unique per realm, so the URL identifies the row. Uses
   * `expect(...).toBeVisible({ timeout })` so Playwright auto-waits for the
   * list to settle after a write (React Query refetch).
   *
   * @param endpointUrl Callback URL of the subscription
   * @param timeout Timeout in milliseconds (default 10000)
   * @returns Locator for the table row
   */
  async waitForSubscription(endpointUrl: string, timeout: number = 10000): Promise<Locator> {
    const urlCell = this.page.getByText(endpointUrl, { exact: true })
    await expect(urlCell, `Webhook subscription "${endpointUrl}" to be listed`).toBeVisible({
      timeout,
    })
    return urlCell.locator('xpath=ancestor::tr[1]')
  }

  /**
   * Wait for the subscription with this callback URL to be gone from the list
   *
   * @param endpointUrl Callback URL of the subscription
   */
  async waitForSubscriptionToBeGone(endpointUrl: string): Promise<void> {
    await expect(
      this.page.getByText(endpointUrl, { exact: true }),
      `Webhook subscription "${endpointUrl}" to be gone`
    ).toBeHidden({ timeout: 10000 })
  }

  /**
   * Status text of a list row (the three-state badge)
   *
   * @param row List row of the subscription
   */
  async getStatusText(row: Locator): Promise<string> {
    return (await row.locator(SELECTORS.webhooks.statusBadge).textContent())?.trim() ?? ''
  }

  /**
   * Wait until a list row's status badge reads `status` — the list refetches
   * after a status write, so the badge flips a moment after the response.
   *
   * @param row List row of the subscription
   * @param status Expected badge text ('active' / 'disabled' / 'paused (system)')
   */
  async expectStatus(row: Locator, status: string): Promise<void> {
    await expect(row.locator(SELECTORS.webhooks.statusBadge)).toHaveText(status)
  }

  /**
   * Event category labels shown on a list row, in display order
   *
   * @param row List row of the subscription
   */
  async getCategoryLabels(row: Locator): Promise<string[]> {
    const badges = row.locator(SELECTORS.webhooks.categories).locator(':scope > *')
    return (await badges.allTextContents()).map((text) => text.trim())
  }

  /**
   * Secret hint shown on a list row — the last 4 characters of the live secret
   *
   * @param row List row of the subscription
   */
  async getSecretHint(row: Locator): Promise<string> {
    return (await row.locator(SELECTORS.webhooks.secretHint).textContent())?.trim() ?? ''
  }

  private categoryCheckbox(category: WebhookEventCategory): Locator {
    return this.page.locator(SELECTORS.webhookForm.categoryCheckbox(category))
  }

  /**
   * Fill the callback URL and make the category checkboxes equal `eventCategories`
   *
   * Checkboxes are driven to absolute states, so the method works on the empty
   * create form and on a pre-filled edit form alike.
   *
   * @param data Callback URL and the exact set of event categories to subscribe to
   */
  async fillSubscriptionForm(data: WebhookSubscriptionFormData): Promise<void> {
    await this.fillField(this.endpointUrlInput, data.endpointUrl)
    for (const category of WEBHOOK_EVENT_CATEGORIES) {
      await this.setCheckbox(
        this.categoryCheckbox(category),
        data.eventCategories.includes(category)
      )
    }
  }

  /**
   * Read the form's current callback URL and checked categories
   */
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

  /**
   * Secret hint shown on the edit form (the last 4 characters of the live secret)
   */
  async getFormSecretHint(): Promise<string> {
    return (await this.formSecretHint.textContent())?.replace(/^.*?:\s*/, '') ?? ''
  }

  /**
   * Click Save without waiting for a response — for submits the form must
   * reject on its own, where no request is ever sent.
   */
  async clickSave(): Promise<void> {
    await this.smartClick(this.saveButton)
  }

  /**
   * Click Save and wait for the management API's successful write response.
   *
   * Create POSTs to /api/webhooks and edit PUTs to /api/webhooks/{id}; the list
   * GET shares the collection path, so only the write methods are matched. The
   * caller asserts what follows (reveal page after create, list after edit).
   */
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
    // The status is asserted after the wait, not inside the predicate: a
    // rejected save (409 duplicate, 404, …) surfaces its real status here
    // instead of a timeout pointing inside this page object.
    expect(
      response.ok(),
      `Webhook save rejected: ${response.request().method()} ${response.url()}`
    ).toBe(true)
    this.logger?.testCode.log(`Save completed with status ${response?.status() ?? 'unknown'}`)
  }

  /**
   * Wait for the one-time secret reveal page
   */
  async waitForRevealPage(): Promise<void> {
    await expect(this.revealPage).toBeVisible({ timeout: 10000 })
    this.logger?.testCode.log('Signing secret reveal page visible')
  }

  /**
   * Get the revealed signing secret
   *
   * @returns The plaintext signing secret (`whsec_…`)
   */
  async getRevealedSecret(): Promise<string> {
    await expect(this.secretValue).toBeVisible()
    return (await this.secretValue.textContent())?.trim() ?? ''
  }

  /**
   * Copy the secret and wait for the copied feedback
   *
   * The frontend only switches the button to "Copied" after the clipboard
   * write resolved, so the feedback is the copy's success signal.
   */
  async copySecret(): Promise<void> {
    await this.smartClick(this.copyButton)
    // The feedback reverts after ~2s; auto-wait catches it as soon as it shows.
    await expect(this.copyButton).toContainText('Copied')
    this.logger?.testCode.log('Signing secret copied')
  }

  /**
   * Leave the reveal page with its Done button and land on the list
   */
  async returnToListFromReveal(): Promise<void> {
    await this.smartClick(this.doneButton)
    await this.waitForReady()
  }

  /**
   * Disable or re-enable a subscription from its list row
   *
   * The row offers exactly one status action for its current state (active →
   * Disable, disabled → Enable; paused → Resume is system-set and not driven
   * here).
   *
   * @param row List row of the subscription
   * @param status Target status: 'disabled' or 'active'
   */
  async setSubscriptionStatus(row: Locator, status: 'disabled' | 'active'): Promise<void> {
    const button = row.locator(
      status === 'disabled' ? SELECTORS.webhooks.disableButton : SELECTORS.webhooks.enableButton
    )
    const [response] = await Promise.all([
      this.page.waitForResponse(
        (resp) =>
          /\/api\/webhooks\/[^/]+\/status$/.test(new URL(resp.url()).pathname) &&
          resp.request().method() === 'POST',
        { timeout: 10000 },
      ),
      this.smartClick(button),
    ])
    // Asserted after the wait so a rejected status write surfaces its real
    // status instead of a timeout (see saveForm).
    expect(
      response.ok(),
      `Subscription status write rejected: POST ${response.url()}`
    ).toBe(true)
    this.logger?.testCode.log(`Subscription status set to "${status}"`)
  }

  /**
   * Open the rotate-secret confirmation from a list row
   *
   * @param row List row of the subscription
   */
  async openRotateDialog(row: Locator): Promise<void> {
    await this.smartClick(row.locator(SELECTORS.webhooks.rotateSecretButton))
    await expect(this.rotateDialog).toBeVisible({ timeout: 10000 })
  }

  /**
   * Dismiss the rotate-secret confirmation without rotating
   */
  async cancelRotate(): Promise<void> {
    await this.smartClick(this.rotateCancelButton)
    await expect(this.rotateDialog).toBeHidden({ timeout: 5000 })
  }

  /**
   * Confirm the rotation and wait for the new secret's reveal page
   */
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
    // Asserted after the wait so a rejected rotation surfaces its real
    // status instead of a timeout (see saveForm).
    expect(
      response.ok(),
      `Secret rotation rejected: POST ${response.url()}`
    ).toBe(true)
    await this.waitForRevealPage()
  }

  /**
   * Rotate from the list in one go: open the confirmation, confirm, and land
   * on the reveal page.
   *
   * @param row List row of the subscription
   */
  async rotateSecret(row: Locator): Promise<void> {
    await this.openRotateDialog(row)
    await this.confirmRotate()
  }

  /**
   * Open the delete confirmation from a list row
   *
   * @param row List row of the subscription
   */
  async openDeleteDialog(row: Locator): Promise<void> {
    await this.smartClick(row.locator(SELECTORS.webhooks.deleteButton))
    await expect(this.deleteDialog).toBeVisible({ timeout: 10000 })
  }

  /**
   * Dismiss the delete confirmation without deleting
   */
  async cancelDelete(): Promise<void> {
    await this.smartClick(this.deleteCancelButton)
    await expect(this.deleteDialog).toBeHidden({ timeout: 5000 })
  }

  /**
   * Confirm the deletion and wait for the row to leave the list
   *
   * @param endpointUrl Callback URL of the subscription being deleted
   */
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
    // Asserted after the wait so a rejected delete surfaces its real status
    // instead of a timeout (see saveForm).
    expect(
      response.ok(),
      `Webhook subscription delete rejected: DELETE ${response.url()}`
    ).toBe(true)
    await this.waitForSubscriptionToBeGone(endpointUrl)
    this.logger?.testCode.log(`Deleted Webhook subscription "${endpointUrl}"`)
  }

  /**
   * Delete from the list in one go: open the confirmation, confirm, and wait
   * for the row to leave the list.
   *
   * @param row List row of the subscription
   * @param endpointUrl Callback URL of the subscription being deleted
   */
  async deleteSubscription(row: Locator, endpointUrl: string): Promise<void> {
    await this.openDeleteDialog(row)
    await this.confirmDelete(endpointUrl)
  }
}
