import { Page, expect } from '@playwright/test'
import { SELECTORS } from '../../selectors'

export const EVENT_TYPES = {
  created: 'created',
  upgraded: 'upgraded',
  downgraded: 'downgraded',
  canceled: 'canceled',
  renewed: 'renewed',
  reactivated: 'reactivated',
  expired: 'expired',
} as const

export const EVENT_DISPLAY_TYPES = {
  created: 'Created',
  upgraded: 'Upgraded',
  downgraded: 'Downgraded',
  canceled: 'Canceled',
  renewed: 'Renewed',
  reactivated: 'Reactivated',
  expired: 'Expired',
} as const

// SPA nav via window.router avoids the flaky reload-time auth restore (full goto 401s back to /auth/login).
// Note: selectors.ts constants are FULL CSS attribute selectors — use page.locator(...), not getByTestId(...).
export async function navigateToSubscriptionHistory(page: Page, realmId: string): Promise<void> {
  const targetPath = `/${realmId}/manage/subscription-history`
  const pageLocator = page.locator(SELECTORS.subscriptionHistory.page)

  await waitForAuthenticatedLanding(page, realmId)

  const navigatedViaSpa = await navigateViaRouter(page, targetPath)
  if (!navigatedViaSpa) {
    await page.goto(targetPath)
  }

  await page
    .waitForSelector('[data-testid="page-loading"]', { state: 'detached', timeout: 5000 })
    .catch(() => {
    })

    // testid container avoids the strict-mode dup of getByText('History Events') on empty lists.
  await expect(pageLocator).toBeVisible({ timeout: 15000 })
  await expect(page.locator(SELECTORS.subscriptionHistory.filterContainer)).toBeVisible({ timeout: 10000 })
  await expect(page.locator(SELECTORS.subscriptionHistory.listContainer)).toBeVisible({ timeout: 10000 })
}

// loginAsAdmin resolves before the post-login redirect completes; navigating early leaves a half-established session.
async function waitForAuthenticatedLanding(page: Page, realmId: string): Promise<void> {
  await page
    .waitForURL(
      (url) => !url.pathname.includes('/auth/login'),
      { timeout: 15000 }
    )
    .catch(() => {
    })
    // Accept the legacy realm root /{realmId} too (backward-compat).
  await page
    .waitForURL(
      (url) => {
        const p = url.pathname
        return p.startsWith(`/${realmId}/manage`)
          || p.startsWith(`/${realmId}/user`)
          || p.startsWith('/manage')
          || p.startsWith('/user')
          || p === `/${realmId}`
      },
      { timeout: 15000 }
    )
    .catch(() => {
      // Best-effort; the page-container assertion below surfaces real failures.
    })
}

// Returns false if window.router (dev-only) is unavailable or navigation rejects; caller falls back to goto.
export async function navigateViaRouter(page: Page, path: string): Promise<boolean> {
  try {
    const ok = await page.evaluate(async (target) => {
      const w = window as unknown as { router?: { navigate: (opts: { to: string }) => Promise<unknown> | unknown } }
      if (!w.router || typeof w.router.navigate !== 'function') {
        return false
      }
      try {
        await w.router.navigate({ to: target })
        return true
      } catch {
        return false
      }
    }, path)
    return ok === true
  } catch {
    return false
  }
}

export async function navigateToSubscriptionDetailHistory(page: Page, realmId: string, subscriptionId: string): Promise<void> {
  await page.goto(`/${realmId}/user/my-subscriptions/${subscriptionId}/history`)
  await expect(page.locator(SELECTORS.subscriptionDetailHistory.page)).toBeVisible()
}

export async function setEventTypeFilter(page: Page, eventType: string): Promise<void> {
  await page.getByLabel('Event Type').click()
  await expect(page.getByRole('option').first()).toBeVisible()
  await page.getByRole('option', { name: eventType }).click()
}

export async function setPlanFilter(page: Page, planId: string): Promise<void> {
  await page.getByTestId('subscription-history-filter').getByLabel('Plan').click()
  await expect(page.getByRole('option').first()).toBeVisible()
  await page.getByRole('option', { name: planId }).click()
}

export async function setUserIdFilter(page: Page, userId: string): Promise<void> {
  const filterInput = page.locator(SELECTORS.subscriptionHistory.filterUserId)
  await filterInput.clear()
  await filterInput.fill(userId)
}

/**
 * Helper function to set date range filter
 */
export async function setDateRangeFilter(page: Page, fromDate: string, toDate: string): Promise<void> {
  const fromInput = page.getByLabel('From Date')
  await fromInput.clear()
  await fromInput.fill(fromDate)

  const toInput = page.getByLabel('To Date')
  await toInput.clear()
  await toInput.fill(toDate)
}

export async function applyFilters(page: Page): Promise<void> {
  await page.getByRole('button', { name: 'Apply Filters' }).click()
  await page.waitForLoadState('networkidle')
}

export async function resetFilters(page: Page): Promise<void> {
  await page.getByRole('button', { name: 'Reset' }).click()
}

export async function viewTimelineEventDetails(page: Page, eventIndex: number): Promise<void> {
  await page.getByTestId(SELECTORS.subscriptionDetailHistory.viewEventDetailsButton(eventIndex)).click()
}

export async function closeEventDetailDialog(page: Page): Promise<void> {
  await page.getByRole('button', { name: 'Close' }).click()
  await expect(page.getByTestId(SELECTORS.subscriptionDetailHistory.eventDetailDialog)).not.toBeVisible()
}

export async function verifyEventBadge(page: Page, eventType: keyof typeof EVENT_TYPES): Promise<void> {
  const badgeSelector = SELECTORS.subscriptionDetailHistory.eventBadge(eventType)
  await expect(page.locator(badgeSelector)).toBeVisible()
}

export async function isTimelineEmpty(page: Page): Promise<boolean> {
  const isEmpty = await page.getByTestId(SELECTORS.subscriptionDetailHistory.timelineEmpty).isVisible().catch(() => false)
  return isEmpty
}

export async function isTimelineLoading(page: Page): Promise<boolean> {
  const isLoading = await page.getByTestId(SELECTORS.subscriptionDetailHistory.timelineLoading).isVisible().catch(() => false)
  return isLoading
}

export async function waitForTimelineToLoad(page: Page): Promise<void> {
  await page.waitForFunction(
    async () => {
      const loadingIndicator = document.querySelector('[data-testid="timeline-loading"]')
      return !loadingIndicator || loadingIndicator === null
    },
    { timeout: 10000 }
  )
}

export async function clickBackButton(page: Page): Promise<void> {
  await page.getByRole('button', { name: 'Back' }).click()
}
