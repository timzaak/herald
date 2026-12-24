// Purchase page uses price cards (purchase-price-card-${priceId}, period-invariant) in two grids:
// purchase-price-grid-${period} (recurring) + purchase-price-grid-credit-packs (one_time). Exported names are
// preserved; locators flow only from selectors.ts.

import { expect, type Page } from '@playwright/test'
import { SELECTORS } from '../../selectors'
import {
  selectPeriod,
  selectPriceCard,
  type PurchasePeriod,
} from './multi-price-purchase-helpers'

export type { PurchasePeriod }

export { selectPeriod, selectPriceCard }

export const TEST_DATA = {
  REALMS: {
    REALM_001: 'realm-001',
  },
  USERS: {
    ADMIN_REALM_001: 'admin@realm-001.com',
    USER_REALM_001: 'user@realm-001.com',
  },
  CREDENTIALS: {
    DEFAULT_PASSWORD: 'password',
  },
  TIMEOUTS: {
    DEFAULT_NAVIGATION: 5000,
    PAYMENT_POLLING: 15000,
    ATTEMPT_CREATION: 2000,
    ELEMENT_VISIBLE: 10000,
  },
  PAYMENT_PROVIDERS: {
    STRIPE: 'stripe',
    CREEM: 'creem',
    WECHAT: 'wechat',
  } as const,
} as const

export type PaymentProvider =
  (typeof TEST_DATA.PAYMENT_PROVIDERS)[keyof typeof TEST_DATA.PAYMENT_PROVIDERS]

export async function extractPaymentAttemptId(page: Page): Promise<string> {
  await page.waitForTimeout(TEST_DATA.TIMEOUTS.ATTEMPT_CREATION)

  const attemptId = await page.evaluate(() => {
    const state = localStorage.getItem('cas-purchase-flow')
    if (state) {
      const parsed = JSON.parse(state)
      return parsed?.state?.attemptId
    }
    return null
  })

  if (!attemptId) {
    throw new Error('Payment attempt ID not found in localStorage')
  }

  return attemptId
}

// Returns (priceId, period) of the first purchasable card; searches the requested-period Subscriptions grid then
// the Credit-packs grid, skipping disabled cards (they carry a -reason child row).
async function discoverFirstPurchasablePriceCard(
  page: Page,
  period: PurchasePeriod = 'month',
): Promise<{ priceId: string; period: PurchasePeriod }> {
  // Price grids render only after the purchase-options response lands; a one-shot isVisible races a slow response
    // and misreads a loading page as "no cards". Wait for any grid or the empty state first.
  const contentLoaded = page.locator(
    [
      SELECTORS.purchasePriceCard.subscriptionsGrid,
      SELECTORS.purchasePriceCard.creditPacksGrid,
      SELECTORS.purchasePriceCard.emptyState,
    ].join(','),
  )
  await expect(contentLoaded.first()).toBeVisible({
    timeout: TEST_DATA.TIMEOUTS.ELEMENT_VISIBLE,
  })

  const candidateGrids = [
    SELECTORS.purchasePriceCard.priceGrid(period),
    SELECTORS.purchasePriceCard.creditPacksGrid,
  ]

  for (const gridSelector of candidateGrids) {
    const grid = page.locator(gridSelector)
    if (!(await grid.isVisible().catch(() => false))) continue

    const cards = grid.locator('[data-testid^="purchase-price-card-"]')
    const count = await cards.count()
    for (let i = 0; i < count; i++) {
      const card = cards.nth(i)
      const testid = (await card.getAttribute('data-testid')) ?? ''
      if (testid.endsWith('-reason')) continue
      const priceId = testid.replace(/^purchase-price-card-/, '')
      const reason = card.locator(`[data-testid="${testid}-reason"]`)
      if ((await reason.count()) > 0) continue
      return { priceId, period }
    }
  }

  throw new Error(
    `No purchasable price card found (Subscriptions ${period} + Credit packs; all disabled or seed empty?).`,
  )
}

// Defaults to 'month' so one-time and month-recurring products both resolve; the page derives the checkout
// mappingId from the clicked option, so the click is the load-bearing act.
export async function selectFirstMappingAndProceed(
  page: Page,
  opts?: { period?: PurchasePeriod },
): Promise<void> {
  const period = opts?.period ?? 'month'
  const { priceId, period: resolvedPeriod } =
    await discoverFirstPurchasablePriceCard(page, period)
  await selectPriceCard(page, priceId, resolvedPeriod)

  await expect(
    page.locator(SELECTORS.purchasePriceCard.nextButton),
  ).toBeEnabled()

  await page.locator(SELECTORS.purchasePriceCard.nextButton).click()
}

// priceId = externalPriceId ?? mappingId (Creem NULL-price rows use mappingId).
export async function selectMappingAndProceed(
  page: Page,
  priceId: string,
  period?: PurchasePeriod,
): Promise<void> {
  await selectPriceCard(page, priceId, period)

  await expect(
    page.locator(SELECTORS.purchasePriceCard.nextButton),
  ).toBeEnabled()
  await page.locator(SELECTORS.purchasePriceCard.nextButton).click()
}

export async function selectPaymentMethodAndProceed(
  page: Page,
  provider: PaymentProvider
): Promise<void> {
  await page.getByTestId(`payment-method-select-${provider}`).click()
  await expect(page.getByTestId(`payment-method-selected-${provider}`)).toBeVisible()

  await expect(page.locator(SELECTORS.purchasePoints.nextButton)).toBeEnabled()
  await page.locator(SELECTORS.purchasePoints.nextButton).click()
}

// Two provider contracts: stripe (and creem) redirect the SAME TAB to the provider host (localStorage unreadable
// afterwards — see initiateHostedCheckoutPurchaseFlow); wechat never redirects and the attempt id stays readable
// (see initiateInAppProcessingPurchaseFlow). Creem takes the in-app branch — known-broken, flagged not forked.
export async function initiatePurchaseFlow(
  page: Page,
  provider: PaymentProvider,
  realmId: string = TEST_DATA.REALMS.REALM_001,
  opts?: { period?: PurchasePeriod; priceId?: string }
): Promise<string> {
  if (provider === TEST_DATA.PAYMENT_PROVIDERS.STRIPE) {
    return initiateHostedCheckoutPurchaseFlow(page, provider, realmId, opts)
  }
  return initiateInAppProcessingPurchaseFlow(page, provider, realmId, opts)
}

// Auto-skip: a single matching provider submits straight from the packages step; race payment-step vs response.
async function initiateInAppProcessingPurchaseFlow(
  page: Page,
  provider: PaymentProvider,
  realmId: string,
  opts?: { period?: PurchasePeriod; priceId?: string }
): Promise<string> {
  await page.evaluate(() => localStorage.removeItem('cas-purchase-flow'))
  await page.goto(`/${realmId}/user/purchase-points`)
  await expect(page.locator(SELECTORS.purchasePoints.page)).toBeVisible()

  if (opts?.priceId) {
    await selectMappingAndProceed(page, opts.priceId)
  } else {
    await selectFirstMappingAndProceed(page, opts)
  }

  const reachedPayment = await page
    .locator(SELECTORS.purchasePoints.stepPayment)
    .waitFor({ state: 'visible', timeout: 4000 })
    .then(() => true)
    .catch(() => false)

  if (reachedPayment) {
    await selectPaymentMethodAndProceed(page, provider)
  }
  await expect(page.locator(SELECTORS.purchasePoints.stepProcessing)).toBeVisible({
    timeout: TEST_DATA.TIMEOUTS.ELEMENT_VISIBLE,
  })

  return extractPaymentAttemptId(page)
}

// A prior purchase leaves the tab on the aborted stripe redirect's chrome-error document; a goto fired while it
// settles either rejects or resolves ON the error document. Detect and retry (max 3 attempts, 200ms apart).
export async function gotoAppPageWithInterruptRetry(page: Page, url: string): Promise<void> {
  for (let attempt = 1; attempt <= 3; attempt++) {
    try {
      await page.goto(url)
      await page.waitForLoadState('domcontentloaded')
      if (/chrome-error/i.test(page.url())) {
        throw new Error(`goto landed on chrome-error document instead of ${url}`)
      }
      return
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error)
      const isNavigationRace =
        /interrupted by another navigation/i.test(message) ||
        /ERR_ABORTED|chrome-error/i.test(message)
      if (attempt < 3 && isNavigationRace) {
        await page.waitForTimeout(200)
        continue
      }
      throw error
    }
  }
}

// Contract: the attempt POST response carries stripeCheckoutUrl and the page redirects the SAME TAB (localStorage
// unreadable after). Capture the attempt id NODE-side via a route handler that proxies the real POST (route.fetch
// + fulfill) — the only capture immune to the redirect; the glob matches only the POST path, not status polls.
async function initiateHostedCheckoutPurchaseFlow(
  page: Page,
  provider: PaymentProvider,
  realmId: string,
  opts?: { period?: PurchasePeriod; priceId?: string }
): Promise<string> {
  // Kept registered for the page's lifetime: the redirect fires only after the POST response reaches the page.
  await page.route('https://checkout.stripe.com/**', (route) => route.abort())

  await page.evaluate(() => localStorage.removeItem('cas-purchase-flow'))

  let createdAttemptId = ''
  let resolveAttemptCreated: () => void = () => {}
  const attemptCreated = new Promise<void>((resolve) => {
    resolveAttemptCreated = resolve
  })
  await page.route('**/purchase/payment-attempts', async (route) => {
    const resp = await route.fetch()
    if (resp.status() === 201) {
      try {
        createdAttemptId = ((await resp.json()) as { id: string }).id
      } catch {
        // Leave empty — the expect.poll below fails loudly if the id never
        // arrives.
      }
    }
    await route.fulfill({ response: resp })
    resolveAttemptCreated()
  })

  await gotoAppPageWithInterruptRetry(page, `/${realmId}/user/purchase-points`)
  await expect(page.locator(SELECTORS.purchasePoints.page)).toBeVisible()

  if (opts?.priceId) {
    await selectMappingAndProceed(page, opts.priceId)
  } else {
    await selectFirstMappingAndProceed(page, opts)
  }

  try {
    const reachedPayment = await Promise.race([
      page
        .locator(SELECTORS.purchasePoints.stepPayment)
        .waitFor({ state: 'visible', timeout: TEST_DATA.TIMEOUTS.PAYMENT_POLLING })
        .then(() => true),
      attemptCreated.then(() => false),
    ])

    if (reachedPayment) {
      await selectPaymentMethodAndProceed(page, provider)
    }

    await expect
      .poll(() => createdAttemptId, {
        timeout: TEST_DATA.TIMEOUTS.PAYMENT_POLLING,
      })
      .toBeTruthy()
  } finally {
    await page.unroute('**/purchase/payment-attempts')
  }

  return createdAttemptId
}

export async function verifyRedirectPromptOrDegraded(
  page: Page,
  providerName: string
): Promise<void> {
  await expect(
    page
      .locator(SELECTORS.paymentProviderUI.redirectPrompt)
      .or(page.locator(SELECTORS.paymentProviderUI.contextDegraded))
  ).toBeVisible({ timeout: 5000 })

  const redirectPrompt = page.locator(SELECTORS.paymentProviderUI.redirectPrompt)
  const isRedirectPromptVisible = await redirectPrompt.isVisible()

  if (isRedirectPromptVisible) {
    const manualLink = page.locator(SELECTORS.paymentProviderUI.redirectManualLink)
    await expect(manualLink).toBeVisible()

    const href = await manualLink.getAttribute('href')
    expect(href).toBeTruthy()

    const promptText = await redirectPrompt.textContent()
    expect(promptText).toMatch(new RegExp(`${providerName}|Redirecting`, 'i'))
    // Do not cancel: the redirect is user-initiated and cancelling would clearPurchaseState(), wiping the persisted
        // attemptId the caller verifies; cleanup happens in afterEach.
  } else {
    const degraded = page.locator(SELECTORS.paymentProviderUI.contextDegraded)
    await expect(degraded).toBeVisible()
    await expect(degraded).toContainText('Payment Information Unavailable')

    const cancelButton = page.locator(SELECTORS.paymentProviderUI.cancelButton)
    await expect(cancelButton).toBeVisible()
  }
}
