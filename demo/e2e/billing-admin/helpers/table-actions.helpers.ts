import { Page, expect } from '@playwright/test'

// Menus render via React Portal, so locate them globally on the page; searches across pagination.
export async function clickRowMenuItem(
  page: Page,
  rowText: string,
  menuItemName: string
): Promise<void> {
  const maxPages = 10 // Safety limit to prevent infinite loops
  let currentPage = 0

  while (currentPage < maxPages) {
    const row = page.locator(`tr:has-text("${rowText}")`)
    const rowCount = await row.count()

    if (rowCount > 0) {
      await row.first().scrollIntoViewIfNeeded()
      await expect(row.first()).toBeVisible()
      const menuTrigger = row.first().getByRole('button', { name: 'Open menu' })
      await expect(menuTrigger).toBeVisible()
      await menuTrigger.click()

      await expect(page.getByRole('menu')).toBeVisible()
      await page.getByRole('menuitem', { name: menuItemName }).click()
      return
    }

    const nextButton = page.getByRole('button', { name: /next|»|>/i })
    const nextButtonExists = await nextButton.count() > 0

    if (!nextButtonExists) {
      throw new Error(`Row with text "${rowText}" not found in table after checking ${currentPage + 1} page(s)`)
    }

    const isDisabled = await nextButton.isDisabled().catch(() => false)
    if (isDisabled) {
      throw new Error(`Row with text "${rowText}" not found in table (reached last page)`)
    }

    await nextButton.click()
    await page.waitForLoadState('networkidle')
    await page.waitForTimeout(500)
    currentPage++
  }

  throw new Error(`Row with text "${rowText}" not found in table after searching ${maxPages} pages`)
}
