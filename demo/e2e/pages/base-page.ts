import { Page, Locator, expect } from '@playwright/test'
import { SELECTORS } from '../selectors'
import type { UnifiedLogger } from 'playwright-unified-logger'

const BASE_URL = process.env.BASE_URL || 'http://localhost:3000'

export class BasePage {
  protected logger?: UnifiedLogger

  constructor(public readonly page: Page, logger?: UnifiedLogger) {
    this.logger = logger
  }

  async goto(path: string, waitForSelector?: string): Promise<void> {
    const url = path.startsWith('http') ? path : `${BASE_URL}${path}`
    await this.page.goto(url)

    if (waitForSelector) {
      await expect(this.page.locator(waitForSelector)).toBeVisible()
    }
  }

  protected async waitForLoad(state: 'load' | 'domcontentloaded' | 'networkidle' = 'domcontentloaded'): Promise<void> {
    await this.page.waitForLoadState(state)
  }

  protected async waitForVisible(locator: Locator, timeout: number = 5000): Promise<void> {
    await expect(locator).toBeVisible({ timeout })
  }

  protected async waitForHidden(locator: Locator, timeout: number = 5000): Promise<void> {
    await expect(locator).toBeHidden({ timeout })
  }

  public async smartClick(element: Locator, force: boolean = false): Promise<void> {
    await expect(element).toBeVisible()
    await element.click({ force })
  }

  getUrl(): string {
    return this.page.url()
  }

  async isVisible(locator: Locator): Promise<boolean> {
    return await locator.isVisible().catch(() => false)
  }

  protected async waitForApiResponse(
    url: string,
    method: 'GET' | 'POST' | 'PUT' | 'DELETE' | 'PATCH' = 'GET',
    timeout: number = 10000
  ): Promise<void> {
    await this.page.waitForResponse(
      response =>
        response.url().includes(url) &&
        response.request().method() === method,
      { timeout }
    )
  }

  // blur() after fill so TanStack Form validation re-runs and canSubmit/submit state updates
  protected async fillField(locator: Locator, value: string, waitForValidation: boolean = true): Promise<void> {
    await expect(locator).toBeVisible()

    await locator.selectText()
    await locator.fill(value)

    await locator.blur()

    if (waitForValidation) {
      await expect(async () => {
        const inputValue = await locator.inputValue()
        expect(inputValue).toBe(value)
      }).toPass({ timeout: 2000 })
    }
  }

  // click({force}) instead of setChecked(): custom checkboxes (e.g. Radix) can fail state
  // detection ("clicking did not change its state") — see .claude/mistakes/demo-repair.md
  protected async setCheckbox(locator: Locator, checked: boolean): Promise<void> {
    await expect(locator).toBeVisible()

    const isChecked = await locator.isChecked()

    if (isChecked !== checked) {
      await locator.click({ force: true })

      await expect(async () => {
        const newCheckedState = await locator.isChecked()
        expect(newCheckedState).toBe(checked)
      }).toPass({ timeout: 5000 })
    }
  }

  // Radix Switch: read data-state (isChecked() can race the React update) and use a plain
  // click() (not force) so Playwright actionability checks hit the real interactive layer.
  protected async setSwitch(locator: Locator, on: boolean): Promise<void> {
    await expect(locator).toBeVisible()

    const wantState = on ? 'checked' : 'unchecked'

    const state = await locator.getAttribute('data-state')
    if (state === wantState) {
      return
    }

    await locator.click()

    await expect(async () => {
      const newState = await locator.getAttribute('data-state')
      expect(newState).toBe(wantState)
    }).toPass({ timeout: 5000 })
  }

  protected async selectOption(locator: Locator, value: string): Promise<void> {
    await expect(locator).toBeVisible()
    await locator.selectOption(value)
  }

  protected async getText(locator: Locator): Promise<string> {
    await expect(locator).toBeVisible()
    return await locator.textContent() || ''
  }

  protected async getAttribute(locator: Locator, attribute: string): Promise<string | null> {
    return await locator.getAttribute(attribute)
  }

  protected async screenshot(name: string): Promise<void> {
    await this.page.screenshot({ path: `test-results/screenshots/${name}.png` })
  }

  protected async selectRadixOption(triggerLocator: Locator, value: string): Promise<void> {
    await this.smartClick(triggerLocator)

    const listbox = this.page.locator('[data-slot="select-content"]')
    await expect(listbox).toBeVisible({ timeout: 3000 })

    const optionByValue = listbox.locator(`[data-value="${value}"]`)
    const optionCount = await optionByValue.count()

    if (optionCount > 0) {
      await optionByValue.click()
    } else {
      const optionByText = listbox.locator(`[data-slot="select-item"]`).filter({ hasText: value })
      await optionByText.first().click()
    }

    await expect(listbox).toBeHidden({ timeout: 3000 })
  }
}
