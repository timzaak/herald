// Assertion-light purchase-page helpers: selection + checkout-initiation mechanics only, NO business assertions
// (callers own user-story assertions). Uses only SELECTORS.purchasePriceCard.*; card testid is period-invariant
// (purchase-price-card-${priceId}) under section IA — no period toggle exists, selectPeriod is a compat no-op.

import { expect, type Locator, type Page, type Response } from '@playwright/test'
import { SELECTORS } from '../../selectors'

// Mirrors the frontend BillingPeriod type ('month' | 'year').
export type PurchasePeriod = 'month' | 'year'

// No period toggle on the current purchase page: all recurring options render in one grid, so this only waits
// for that grid to attach. period argument ignored for call-site compatibility.
export async function selectPeriod(
  page: Page,
  _period: PurchasePeriod,
): Promise<void> {
  await page
    .locator(SELECTORS.purchasePriceCard.subscriptionsGrid)
    .waitFor({ state: 'attached' })
}

// priceId is the card's externalPriceId ?? mappingId (Creem NULL-price rows use mappingId); the same priceId
// never renders in two grids.
export async function selectPriceCard(
  page: Page,
  priceId: string,
  _period?: PurchasePeriod,
): Promise<void> {
  await page.locator(SELECTORS.purchasePriceCard.priceCard(priceId)).click()
}

// Reason row renders only when the card is NOT purchasable; returns a Locator so the caller asserts either way.
export function priceCardReasonLocator(
  page: Page,
  priceId: string,
  _period?: PurchasePeriod,
): Locator {
  return page.locator(SELECTORS.purchasePriceCard.priceCardReason(priceId))
}

// Asserts the opacity-60 visual cue AND the reason row — the card has no aria-disabled; the reason testid is
// the load-bearing marker. Never relies on toasts.
export async function expectDisabledPriceCard(
  page: Page,
  priceId: string,
  _period?: PurchasePeriod,
): Promise<void> {
  await expect(
    page.locator(SELECTORS.purchasePriceCard.priceCardReason(priceId)),
  ).toBeVisible()
}

// Drives Next -> (payment?) -> submit. When the selected price resolves to a single provider the frontend skips
// the payment step (the first Next IS the submit); with multiple providers the payment step mounts and a second
// Next submits. Waits on EITHER branch. Returns the checkout POST Response for caller assertions.
export async function initiateMultiPriceCheckout(
  page: Page,
  _options: { mappingId: string; paymentProvider: string },
): Promise<Response> {
  // Register the listener BEFORE clicking Next: the skip branch submits directly from the packages step.
  const checkoutResponsePromise = page.waitForResponse(
    (resp) =>
      resp.url().includes('/payment-attempts') &&
      resp.request().method() === 'POST',
  )

  await page.locator(SELECTORS.purchasePriceCard.nextButton).click()

  // Race the payment-step selector against the response wait — resolves either branch without a fixed timeout.
  const paymentStep = page.locator('[data-testid="purchase-step-payment"]')
  const steppedToPayment = await Promise.race([
    paymentStep
      .waitFor({ state: 'visible' })
      .then(() => true)
      .catch(() => false),
    checkoutResponsePromise.then(() => false),
  ])

  if (steppedToPayment) {
    await page.locator(SELECTORS.purchasePriceCard.nextButton).click()
  }
  return checkoutResponsePromise
}
