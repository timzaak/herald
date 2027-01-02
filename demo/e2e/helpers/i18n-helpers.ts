
import { Page, expect } from '@playwright/test'
import { SELECTORS } from '../selectors'

// Verifies via localStorage key herald-locale reflecting the target locale.
export async function switchToLocale(
  page: Page,
  locale: 'en' | 'zh-CN',
): Promise<void> {
  const itemSelector =
    locale === 'en'
      ? SELECTORS.languageSwitcher.enItem
      : SELECTORS.languageSwitcher.zhItem
  // A concurrent re-render (route data still settling) can swallow the Radix
  // Select's open toggle, leaving the menu closed after the click. Retry the
  // click-until-open block as a whole — clicking a closed trigger only opens it.
  await expect(async () => {
    await page.locator(SELECTORS.languageSwitcher.trigger).click()
    await page.locator(itemSelector).waitFor({ state: 'visible', timeout: 2000 })
  }).toPass({ timeout: 15000 })
  await page.locator(itemSelector).click()

  // Wait until the locale is persisted in localStorage
  await page.waitForFunction(
    (lang: string) => localStorage.getItem('herald-locale') === lang,
    locale,
  )
}

export async function getLocaleFromStorage(
  page: Page,
): Promise<string | null> {
  return page.evaluate(() => localStorage.getItem('herald-locale'))
}

// Typed as string (not union) to allow unsupported locale values for fallback testing.
export async function setLocaleInStorage(
  page: Page,
  locale: string,
): Promise<void> {
  await page.evaluate(
    (lang: string) => localStorage.setItem('herald-locale', lang),
    locale,
  )
}

// The testid targets a parent element; the label lives in an inner <span> (first truncate span).
export async function getSidebarMenuText(
  page: Page,
  menuTestId: string,
): Promise<string> {
  const menuItem = page.locator(menuTestId)
  await expect(menuItem).toBeVisible()

  const text = await menuItem.locator('span[class*="truncate"]').first().textContent()
  return (text ?? '').trim()
}

export async function assertSidebarInEnglish(page: Page): Promise<void> {
  const text = await getSidebarMenuText(page, SELECTORS.sidebar.menuDashboard)
  expect(text).toBe('Dashboard')
}

export async function assertSidebarInChinese(page: Page): Promise<void> {
  const text = await getSidebarMenuText(page, SELECTORS.sidebar.menuDashboard)
  expect(text).toBe('仪表盘') // "仪表盘"
}
