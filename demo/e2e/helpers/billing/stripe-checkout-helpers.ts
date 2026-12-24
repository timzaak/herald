// Stripe renders the whole checkout form inside the elements-inner-habanero iframe — main-frame locators never see
// it; fields ignore bulk fill() and need real key events (pressSequentially), verified digits-only since Stripe
// reformats "4242 4242 …". Creem's checkout is a different shape (Yuno SDK iframe).
import { type Locator, type Page } from '@playwright/test'
import { expect } from '@playwright/test'

// Throws on timeout: callers treat this as the "hosted checkout actually rendered" signal — a swallowed timeout
// would fake-pass the redirect check while the payment form never mounted.
export async function waitForStripePaymentIframe(page: Page): Promise<void> {
  await page.waitForSelector('iframe[src*="elements-inner-habanero"]', { timeout: 20000 })
}

// "Name on card" is REQUIRED (fields[card][billingDetails][name]=always) — without it the form stays incomplete
// and the submit click never reaches Stripe (no charge, no webhook). Always "Test User".
export async function fillStripeCardAndSubmit(page: Page): Promise<void> {
  const fullName = 'Test User'
  const form = page.frameLocator('iframe[src*="elements-inner-habanero"]')

  const fillField = async (field: Locator, value: string, label: string) => {
    // The payment form hydrates well after the iframe mounts (30s+ on slow networks) — budget covers full hydration.
    await field.waitFor({ state: 'visible', timeout: 45000 })
    await field.click()
    await field.pressSequentially(value, { delay: 30 })
    // Stripe reformats as you type ("4242 4242 …"); poll until the digits land instead of a fixed sleep.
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

  // The iframe also carries express-checkout buttons; the real submit is the only type="submit" button.
  const submitButton = form.locator('button[type="submit"]')
  await expect(submitButton).toBeVisible({ timeout: 15000 })
  await expect(submitButton).toBeEnabled({ timeout: 15000 })
  await submitButton.scrollIntoViewIfNeeded()
  await submitButton.click()
}
