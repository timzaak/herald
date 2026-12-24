// US-CB-001 / US-CB-002 / US-CB-003
// UI helpers orchestrate clicks/fills only — NO business assertions; assertions live in the .e2e.ts flow tests.

import { Page, expect, type APIRequestContext, type APIResponse } from '@playwright/test'
import { SELECTORS } from '../../selectors'
import {
  createBearerApiContext,
  clearSessionData,
  DEMO_ADMIN,
  REALM_ADMINS,
} from '../auth'
import { LoginPage } from '../../pages/login-page'

export interface CreateBucketOptions {
  bucketKey: string
  name: string
  description?: string
  displayOrder?: number
  enabled?: boolean
  /** Client App UUIDs to bind as the coverage set (≥1 required by the API). */
  clientAppIds: string[]
}

/** Partial fields for `editBucketViaUI`. `undefined` fields are left as-is. */
export interface EditBucketFields {
  name?: string
  description?: string
  displayOrder?: number
  enabled?: boolean
}

export interface DeleteBucketResult {
  success: boolean
  // Backend refusal code surfaced in delete-bucket-error-message (e.g. bucket_in_use); undefined on success.
  errorCode?: string
  errorMessage?: string
}

export interface CreateBucketApiPayload {
  bucketKey: string
  name: string
  description?: string
  displayOrder?: number
  enabled?: boolean
  clientAppIds: string[]
}

/** Matches the backend BucketResponse: mapping→bucket binding is expressed via distribution rules (read-only ruleReferences on the detail response). */
export interface CreditBucketListItem {
  id: string
  bucketKey: string
  name: string
  displayOrder: number
  enabled: boolean
  coveredClientAppCount: number
  ruleReferenceCount: number
}

export async function parseBucketIdFromListItem(
  page: Page,
  bucketKey: string,
): Promise<string> {
  const item = page.locator('[data-testid^="credit-bucket-list-item-"]').filter({
    hasText: bucketKey,
  })
  await expect(item.first()).toBeVisible({ timeout: 10000 })
  const testid = await item.first().getAttribute('data-testid')
  if (!testid) {
    throw new Error(`Could not read data-testid from list item for bucket ${bucketKey}`)
  }
  return testid.replace('credit-bucket-list-item-', '')
}

export async function createBucketViaUI(
  page: Page,
  realmId: string,
  options: CreateBucketOptions,
): Promise<string> {
  const cb = SELECTORS.creditBucket

  await page.goto(`/${realmId}/manage/billing/credit-buckets`)
  await expect(page.locator(cb.directoryPage)).toBeVisible()

  await page.locator(cb.newButton).click()
  await expect(page.locator(cb.editor)).toBeVisible()

  await page.locator(cb.editorBucketKey).fill(options.bucketKey)
  await page.locator(cb.editorName).fill(options.name)
  if (options.description !== undefined) {
    await page.locator(cb.editorDescription).fill(options.description)
  }

  await bindCoverageSetViaUI(page, options.clientAppIds)

  await page.locator(cb.editorSubmit).click()
  await expect(page.locator(cb.editor)).toBeHidden({ timeout: 15000 })

  return parseBucketIdFromListItem(page, options.bucketKey)
}

export async function openBucketEditor(
  page: Page,
  bucketId: string,
): Promise<void> {
  const cb = SELECTORS.creditBucket
  await page.locator(cb.listItem(bucketId)).click()
  await expect(page.locator(cb.editor)).toBeVisible({ timeout: 10000 })
}

export async function editBucketViaUI(
  page: Page,
  bucketId: string,
  fields: EditBucketFields,
): Promise<void> {
  const cb = SELECTORS.creditBucket
  await openBucketEditor(page, bucketId)

  if (fields.name !== undefined) {
    await page.locator(cb.editorName).fill(fields.name)
  }
  if (fields.description !== undefined) {
    await page.locator(cb.editorDescription).fill(fields.description)
  }
  if (fields.enabled !== undefined) {
    const enabledSwitch = page.locator(cb.editorEnabled)
    const wantChecked = fields.enabled ? 'checked' : 'unchecked'
    // Wait for Radix Switch's data-state transition — it flips the form's state value; a fast submit can otherwise
        // race past the React update and persist the OLD value.
    let state = await enabledSwitch.getAttribute('data-state')
    if (state !== wantChecked) {
      await enabledSwitch.click()
      await expect(async () => {
        state = await enabledSwitch.getAttribute('data-state')
        expect(state).toBe(wantChecked)
      }).toPass({ timeout: 3000 })
    }
  }

  await page.locator(cb.editorSubmit).click()
  // Wait for the PUT to settle so the list/detail refetch completes before the caller reads back state; the editor
    // stays open on update, so it remaining mounted (no submission error) is the stable signal.
  await expect(page.locator(cb.editor)).toBeVisible({ timeout: 5000 })
}

export async function toggleBucketEnabledViaUI(
  page: Page,
  bucketId: string,
): Promise<void> {
  const cb = SELECTORS.creditBucket
  await openBucketEditor(page, bucketId)
  await page.locator(cb.editorEnabled).click()
  await page.locator(cb.editorSubmit).click()
}

// Re-clicking an item deselects it (toggle) — callers pass the FULL desired set each time.
export async function bindCoverageSetViaUI(
  page: Page,
  clientAppIds: string[],
): Promise<void> {
  const cb = SELECTORS.creditBucket
  if (clientAppIds.length === 0) {
    // Coverage set must be non-empty on create (400 from backend); caller owns the validation assertion.
    return
  }

  // The search input lives inside Radix PopoverContent and only exists after the trigger is clicked — clicking the
    // input directly times out. Trigger carries the bucket-coverage-multiselect testid.
  await page.locator(cb.coverageMultiselect).click()
  const search = page.locator(cb.coverageMultiselectSearch)
  await expect(search).toBeVisible({ timeout: 5000 })
  await search.click()

  for (const appId of clientAppIds) {
    const item = page.locator(cb.coverageMultiselectItem(appId))
    await expect(item).toBeVisible({ timeout: 5000 })
    await item.click()
  }

  // search.blur() does NOT close a Radix Popover; left open it intercepts the editor submit click
    // (element-detached retries), so close via Escape.
  await page.keyboard.press('Escape')
  await expect(search).toBeHidden({ timeout: 2000 })
}

// The delete button renders in the right-pane editor only when a bucket is selected (not in the list item),
// so this opens the editor first.
export async function requestDeleteBucketViaUI(
  page: Page,
  bucketId: string,
): Promise<void> {
  const cb = SELECTORS.creditBucket
  await openBucketEditor(page, bucketId)
  await page.locator(cb.deleteButton).click()
  await expect(page.locator(cb.deleteConfirmDialog)).toBeVisible({ timeout: 5000 })
}

export async function confirmDeleteBucket(
  page: Page,
): Promise<DeleteBucketResult> {
  const cb = SELECTORS.creditBucket
  const dialog = page.locator(cb.deleteConfirmDialog)
  await expect(dialog).toBeVisible()

  await page.locator(cb.deleteConfirmButton).click()

  const errorLocator = page.locator(cb.deleteErrorMessage)
  let outcome: DeleteBucketResult
  try {
    await Promise.race([
      expect(dialog).toBeHidden({ timeout: 10000 }),
      expect(errorLocator).toBeVisible({ timeout: 10000 }),
    ])
  } catch {
    return { success: false }
  }

  const errorVisible = await errorLocator.isVisible().catch(() => false)
  if (errorVisible) {
    const rawMessage = (await errorLocator.textContent()) || ''
    return {
      success: false,
      errorCode: classifyDeleteErrorCode(rawMessage),
      errorMessage: rawMessage.trim(),
    }
  }
  return { success: true }
}

function classifyDeleteErrorCode(message: string): string | undefined {
  const lower = message.toLowerCase()
  if (lower.includes('bucket_in_use')) return 'bucket_in_use'
  if (lower.includes('in use') || lower.includes('active subscription')) {
    return 'bucket_in_use'
  }
  return undefined
}

function backendBaseUrl(): string {
  return (
    process.env.API_BASE_URL ||
    process.env.BASE_URL?.replace(/:\d+/, ':8080') ||
    'http://localhost:8080'
  )
}

// inject_token_identity endpoints read ONLY the Authorization header — page.context().request (cookies only)
// 401s. Logs in inside an isolated disposable context to avoid clobbering the caller's session; caller MUST dispose.
export async function createAdminBearerContext(
  page: Page,
  realmId: string,
): Promise<APIRequestContext> {
  const browser = page.context().browser()
  if (!browser) {
    throw new Error(
      'createAdminBearerContext: page.context().browser() returned null — ' +
        'a Browser is required to spawn an isolated admin login context.',
    )
  }
  const context = await browser.newContext()
  try {
    const adminPage = await context.newPage()
    await clearSessionData(adminPage)
    const loginPage = new LoginPage(adminPage)
    const creds = REALM_ADMINS[realmId] || DEMO_ADMIN
    await loginPage.loginAsAdmin(creds.email, creds.password, realmId)
    return createBearerApiContext(loginPage.getAccessToken())
  } finally {
    // Closing the page context does NOT invalidate the token (token family lives server-side in Redis); the returned
        // context keeps it in extraHTTPHeaders and stays usable.
    await context.close().catch(() => {})
  }
}

export async function createBucketViaApi(
  page: Page,
  realmId: string,
  payload: CreateBucketApiPayload,
  apiContext?: APIRequestContext,
): Promise<{ status: number; body: CreditBucketListItem | Record<string, unknown> }> {
  const url = `${backendBaseUrl()}/api/bill/credit-buckets`
  const ownsContext = !apiContext
  const requestContext = apiContext ?? (await createAdminBearerContext(page, realmId))
  try {
    const response = await requestContext.post(url, { data: payload })

    const body = await parseJsonBody(response)
    if (!response.ok() && response.status() !== 409) {
      throw new Error(
        `createBucketViaApi failed: status=${response.status()} body=${JSON.stringify(body)}`,
      )
    }
    return { status: response.status(), body: body as CreditBucketListItem | Record<string, unknown> }
  } finally {
    if (ownsContext) {
      await requestContext.dispose().catch(() => {})
    }
  }
}

export async function listBucketsViaApi(
  page: Page,
  realmId: string,
  requestContext?: APIRequestContext,
): Promise<CreditBucketListItem[]> {
  const url = `${backendBaseUrl()}/api/bill/credit-buckets`
  const ownsContext = !requestContext
  const apiContext = requestContext ?? (await createAdminBearerContext(page, realmId))
  try {
    const response = await apiContext.get(url)
    const body = await parseJsonBody(response)
    if (!response.ok()) {
      throw new Error(
        `listBucketsViaApi failed: status=${response.status()} body=${JSON.stringify(body)}`,
      )
    }
    if (Array.isArray(body)) {
      return body as CreditBucketListItem[]
    }
    if (body && Array.isArray((body as { items?: unknown }).items)) {
      return (body as { items: CreditBucketListItem[] }).items
    }
    if (body && Array.isArray((body as { data?: unknown }).data)) {
      return (body as { data: CreditBucketListItem[] }).data
    }
    throw new Error(
      `listBucketsViaApi returned unexpected body shape: ${JSON.stringify(body)}`,
    )
  } finally {
    if (ownsContext) {
      await apiContext.dispose().catch(() => {})
    }
  }
}

async function parseJsonBody(
  response: APIResponse,
): Promise<Record<string, unknown> | unknown[]> {
  const contentType = response.headers()['content-type'] || ''
  if (contentType.includes('application/json')) {
    try {
      return (await response.json()) as Record<string, unknown> | unknown[]
    } catch {
      return { raw: await response.text() }
    }
  }
  return { raw: await response.text() }
}
