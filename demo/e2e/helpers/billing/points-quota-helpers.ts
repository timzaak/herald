// US-PU-010 / US-PO-009 / US-FU-005

import { Page, expect, type APIRequestContext, type Locator } from '@playwright/test'
import { SELECTORS } from '../../selectors'
import { makeExtApiRequest } from '../ext-api-helper'
import { loginAsAdmin, loginWithCredentials } from '../auth'
import { registerUser, POINTS_ROUTES } from './points-helpers'
import type { QuotaWindowFixture } from '../../fixtures/points-quota.fixtures'

export type { QuotaWindowFixture }

export interface ConsumePointsExtApiBody {
  userId: string
  amount: number
  clientAppId: string
  description?: string
  idempotencyKey?: string
}

export interface ConsumePointsResult {
  status: number
  body: unknown
}

export async function clearQuotaEditorRows(
  page: Page,
  prefix: string,
): Promise<void> {
  const editor = page.locator(SELECTORS.pointsQuotaEditor.editor(prefix))
  await expect(editor).toBeVisible()

  // Defensive: cap iterations at the component MAX_WINDOWS (8) + margin.
  for (let attempts = 0; attempts < 12; attempts += 1) {
    const firstRow = editor.locator(SELECTORS.pointsQuotaEditor.row(prefix, 0))
    if ((await firstRow.count()) === 0) break

    const deleteButton = editor.locator(
      SELECTORS.pointsQuotaEditor.deleteRow(prefix, 0),
    )
    if ((await deleteButton.count()) === 0) break

    await deleteButton.click()
  }
}

// Editor is normalized to seconds before each fill, avoiding display-unit derivation surprises.
export async function fillQuotaEditorRows(
  page: Page,
  prefix: string,
  windows: QuotaWindowFixture[],
): Promise<void> {
  const editor = page.locator(SELECTORS.pointsQuotaEditor.editor(prefix))
  await expect(editor).toBeVisible()

  for (let index = 0; index < windows.length; index += 1) {
    const rowCount = await editor
      .locator(SELECTORS.pointsQuotaEditor.row(prefix, 0))
      .count()

    if (rowCount <= index) {
      await editor.locator(SELECTORS.pointsQuotaEditor.addButton(prefix)).click()
    }

    const lengthInput = editor.locator(
      SELECTORS.pointsQuotaEditor.lengthRow(prefix, index),
    )
    const unitTrigger = editor.locator(
      SELECTORS.pointsQuotaEditor.unitRow(prefix, index),
    )
    const limitInput = editor.locator(
      SELECTORS.pointsQuotaEditor.limitRow(prefix, index),
    )

    await expect(lengthInput).toBeVisible()
    await expect(unitTrigger).toBeVisible()
    await expect(limitInput).toBeVisible()

    await unitTrigger.click()
    await page.getByRole('option', { name: 'seconds' }).click()

    await lengthInput.fill(windows[index].windowSeconds.toString())
    await limitInput.fill(windows[index].limit.toString())
  }
}

// Detail panel embeds a PointDistributionRuleEditor per price row; the grant-mode select switches fixed/quota and
// quota mode reveals an embedded MultiWindowQuotaEditor with prefix point-rule-quota-${key} (rule.id ?? new-${index}).
export async function createEntitlementMappingWithQuotaWindows(
  page: Page,
  realmId: string,
  productHint: string,
  windows: QuotaWindowFixture[],
): Promise<void> {
  await loginAsAdmin(page, { realmId, waitNavigation: true })
  await page.goto(`/${realmId}/manage/billing/entitlement-mappings`)
  await expect(page.locator(SELECTORS.multiPriceMapping.page)).toBeVisible()

  const productRow = page.locator(
    SELECTORS.multiPriceMapping.mappingProductRow(productHint),
  )
  await expect(productRow).toBeVisible()
  await productRow.click()
  await expect(page.locator(SELECTORS.multiPriceMapping.mappingDetailPanel)).toBeVisible()

  // Scope to the FIRST price row's editor — unscoped lookups are ambiguous when a product has multiple prices.
  const priceRow = page.locator('[data-testid^="price-edit-row-"]').first()
  await expect(priceRow).toBeVisible()

  // Unsaved rules get the React key new-${index} (index === pre-add rule count); NOTE the card testid uses the
    // bare index while child testids and the quota-editor prefix use the new-${index} key.
  const ruleList = priceRow.locator('[data-testid="point-rule-list"]')
  await expect(ruleList).toBeVisible()
  const ruleCountBefore = await ruleList.locator(':scope > div').count()
  await priceRow.locator('[data-testid="point-rule-add"]').click()

  // The new rule card is the LAST direct child div of the list (the add
  // button is a sibling outside the list container).
  const newRuleCard = ruleList.locator(':scope > div').last()
  await expect(newRuleCard).toBeVisible()
  const ruleKey = `new-${ruleCountBefore}`

  // Select option text is the bucket NAME ("Primary Pool"); match case-insensitively.
  await newRuleCard.locator('[data-testid="point-rule-bucket"]').click()
  await page.getByRole('option', { name: /primary pool/i }).click()

  // Pick quota by ORDER (second option in the open list) to avoid localization coupling.
  await newRuleCard.locator('[data-testid="point-rule-mode"]').click()
  const quotaOption = page.locator('[role="option"]').nth(1)
  await expect(quotaOption).toBeVisible()
  await quotaOption.click()

  const prefix = `point-rule-quota-${ruleKey}`
  await expect(page.locator(SELECTORS.pointsQuotaEditor.editor(prefix))).toBeVisible()

  await clearQuotaEditorRows(page, prefix)
  await fillQuotaEditorRows(page, prefix, windows)

  await page.locator(SELECTORS.multiPriceMapping.saveMappingButton).click()
  await page.waitForLoadState('networkidle')
}

export async function consumePointsViaExtApi(
  apiKey: string,
  realmId: string,
  body: ConsumePointsExtApiBody,
): Promise<ConsumePointsResult> {
  const { status, body: responseBody } = await makeExtApiRequest({
    apiKey,
    method: 'POST',
    path: `/points/${realmId}/consume`,
    body,
  })

  return { status, body: responseBody }
}

export async function registerNewUserWithRealmDefaultQuota(
  page: Page,
  realmId: string,
  email: string,
  password: string = 'password123',
): Promise<void> {
  await page.context().clearCookies()
  await page.evaluate(() => {
    localStorage.clear()
    sessionStorage.clear()
  })
  await registerUser(page, realmId, email, password)
  await loginWithCredentials(page, { realmId, email, password })

  await page.goto(POINTS_ROUTES.USER_POINTS(realmId))
  await expect(page.locator(SELECTORS.pointsUser.page)).toBeVisible()
  await expect(
    page.locator(SELECTORS.pointsUsageDashboard.page),
  ).toBeVisible({ timeout: 15000 })

  const windowRows = page.locator('[data-testid^="points-window-row-"]')
  await expect(windowRows).toHaveCount(2)
}

export function getWindowRow(
  page: Page,
  bucketId: string,
  winKey: string,
): Locator {
  return page.locator(SELECTORS.pointsUsageDashboard.windowRow(bucketId, winKey))
}

export async function getWindowRemaining(
  page: Page,
  bucketId: string,
  winKey: string,
): Promise<number> {
  const row = getWindowRow(page, bucketId, winKey)
  await expect(row).toBeVisible()
  const text = (await row.textContent()) || ''
  const match = text.match(/([\d,]+)\s*\//)
  return parseAmount(match?.[1])
}

// No dedicated testid is emitted; the copy is the last text span inside the row.
export async function getWindowResetsIn(
  page: Page,
  bucketId: string,
  winKey: string,
): Promise<string> {
  const row = getWindowRow(page, bucketId, winKey)
  await expect(row).toBeVisible()
  const spans = row.locator('span')
  const count = await spans.count()
  if (count === 0) return ''
  const text = (await spans.last().textContent()) || ''
  return text.trim()
}

// Frontend proxies :3000; the API lives on :8080 (out-of-band reads).
function walletsApiBaseUrl(): string {
  return (
    process.env.API_BASE_URL ||
    process.env.BASE_URL?.replace(/:\d+/, ':8080') ||
    'http://localhost:8080'
  )
}

// Bearer-token model: page.context().request is cookies-only and 401s. With a Bearer context use the user-scoped
// /api/user/wallets (points.view, same response shape); the no-context fallback keeps the legacy admin path (401 -> 0).
export interface WalletsByBucketItem {
  bucketId?: string
  bucketTotal?: number | null
  spendableFromPool?: number | null
}

export async function fetchWalletsByBucket(
  page: Page,
  realmId: string,
  apiContext?: APIRequestContext,
): Promise<WalletsByBucketItem[] | null> {
  const requestContext = apiContext ?? page.context().request
  const url = apiContext
    ? `${walletsApiBaseUrl()}/api/user/wallets`
    : `${walletsApiBaseUrl()}/api/points/wallets`
  const resp = await requestContext.get(url)
  if (!resp.ok()) return null
  const body = await resp.json()
  return (body?.items ?? []) as WalletsByBucketItem[]
}

// Lets the total-formula test assert spendableNow === smallestRemaining + pool without hardcoding the pool
// (it accumulates across runs — the ext grant API has no idempotency key). Pass a Bearer apiContext.
export async function getSpendableFromPool(
  page: Page,
  realmId: string,
  bucketId: string,
  apiContext?: APIRequestContext,
): Promise<number> {
  const items = await fetchWalletsByBucket(page, realmId, apiContext)
  if (!items) return 0
  const match = (items as {
    bucketId?: string
    spendableFromPool?: number | null
  }[]).find((i) => i.bucketId === bucketId)
  return match?.spendableFromPool ?? 0
}

function parseAmount(text: string | undefined | null): number {
  if (!text) return 0
  const cleaned = text.replace(/[^\d-]/g, '')
  const n = parseInt(cleaned, 10)
  return Number.isNaN(n) ? 0 : n
}
