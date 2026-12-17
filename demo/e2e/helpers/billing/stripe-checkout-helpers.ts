/**
 * Stripe hosted-checkout form driving helpers for live tests.
 *
 * Stripe's guacamole checkout renders the whole payment form (email, card
 * fields, name on card, and the Pay/Subscribe submit button) inside the
 * `elements-inner-habanero` iframe — main-frame locators never see them. The
 * fields ignore bulk `.fill()`; they need real key events, so each value is
 * typed via pressSequentially and verified to have landed (digits only —
 * Stripe formats the number as "4242 4242 4242 4242" and expiry as "12 / 34").
 *
 * Structure verified against the real test-mode checkout (DOM probe
 * 2026-12-17): the iframe exposes input#payment-numberInput / -expiryInput /
 * -cvcInput / -nameInput and exactly one submit button ("Pay $X.YY" or
 * "Subscribe"). Creem's hosted checkout is NOT this shape — it renders inside
 * a Yuno SDK iframe with placeholder-addressed inputs (see
 * us-pa-001-creem-checkout-live.e2e.ts).
 */
import { type Locator, type Page } from '@playwright/test'
import { expect } from '@playwright/test'

/**
 * Wait until Stripe's payment-element iframe is attached. The card form lives
 * inside this iframe; probing before it mounts always fails.
 *
 * Throws on timeout: callers rely on this as the "hosted checkout actually
 * rendered" signal — a swallowed timeout would fake-pass the redirect check
 * while the payment form never mounted.
 */
export async function waitForStripePaymentIframe(page: Page): Promise<void> {
  await page.waitForSelector('iframe[src*="elements-inner-habanero"]', { timeout: 20000 })
}

/**
 * Fill the Stripe hosted checkout card form and submit it.
 *
 * The checkout is created with `fields[card][billingDetails][name]=always`, so
 * "Name on card" is REQUIRED — without it the form stays incomplete and the
 * submit click never reaches Stripe (no charge, no webhook). The name is
 * always "Test User".
 */
export async function fillStripeCardAndSubmit(page: Page): Promise<void> {
  const fullName = 'Test User'
  const form = page.frameLocator('iframe[src*="elements-inner-habanero"]')

  const fillField = async (field: Locator, value: string, label: string) => {
    // The payment form hydrates well after the iframe mounts (observed 30s+
    // on a slow network while the order summary already renders), so the
    // visibility budget must cover the full hydration window.
    await field.waitFor({ state: 'visible', timeout: 45000 })
    await field.click()
    await field.pressSequentially(value, { delay: 30 })
    // Stripe reformats as you type ("4242 4242 …"); poll until the digits
    // land instead of a fixed sleep (page.waitForTimeout is a P0 lint hit).
    const expectedDigits = value.replace(/\D/g, '')
    let filledDigits = ''
    try {
      await expect
        .poll(async () => {
          filledDigits = (await field.inputValue().catch(() => '')).replace(/\D/g, '')
          return filledDigits
        }, { timeout: 5000 })
        .toContain(expectedDigits)
    } catch {
      throw new Error(
        `Stripe checkout ${label} field did not accept input. Expected digits "${expectedDigits}", got "${filledDigits}".`,
      )
    }
  }

  await fillField(form.locator('input#payment-numberInput'), '4242424242424242', 'card number')
  await fillField(form.locator('input#payment-expiryInput'), '1234', 'expiry')
  await fillField(form.locator('input#payment-cvcInput'), '123', 'cvc')

  const nameField = form.locator('input#payment-nameInput')
  if (await nameField.waitFor({ state: 'visible', timeout: 5000 }).catch(() => false)) {
    await nameField.click()
    await nameField.pressSequentially(fullName, { delay: 20 })
  }

  // The iframe also carries an express-checkout button ("Pay securely with
  // Link", type="button"); the real submit is the only type="submit" button.
  const submitButton = form.locator('button[type="submit"]')
  await expect(submitButton).toBeVisible({ timeout: 15000 })
  await expect(submitButton).toBeEnabled({ timeout: 15000 })
  await submitButton.scrollIntoViewIfNeeded()
  await submitButton.click()
}
