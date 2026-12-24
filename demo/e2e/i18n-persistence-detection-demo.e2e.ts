// US-I18N-001 Scenarios 2-4

import { test, expect, loginPageTest } from './fixtures/demo-auth.fixtures'
import { SELECTORS } from './selectors'
import {
  switchToLocale,
  getLocaleFromStorage,
  setLocaleInStorage,
  assertSidebarInEnglish,
  assertSidebarInChinese,
} from './helpers/i18n-helpers'

test.describe('[i18n] US-I18N-001: Persistence and Browser Detection', () => {
  test('US-I18N-001 Scenario 2: Language preference persists after page reload', async ({
    authenticatedPage,
  }) => {
    // Step 1: Switch to Chinese via language switcher
    await switchToLocale(authenticatedPage, 'zh-CN')

    // Step 2: Verify localStorage reflects the Chinese locale
    const localeBeforeReload = await getLocaleFromStorage(authenticatedPage)
    expect(localeBeforeReload).toBe('zh-CN')

    // Step 3: Reload the page
    await authenticatedPage.reload()

    // Step 4: Wait for sidebar to be visible after reload
    await expect(
      authenticatedPage.locator(SELECTORS.sidebar.container),
    ).toBeVisible()

    // Step 5: Assert sidebar dashboard text is still Chinese (persisted)
    await assertSidebarInChinese(authenticatedPage)

    // Step 6: Verify localStorage still has zh-CN after reload
    const localeAfterReload = await getLocaleFromStorage(authenticatedPage)
    expect(localeAfterReload).toBe('zh-CN')
  })

  // Playwright forces --lang=en-US, so browser detection is simulated by pre-setting localStorage 'zh-CN'.
  // The explicit goto before setLocaleInStorage is required: page.evaluate needs the page on the right origin
  // to access localStorage; loginAsAdmin re-navigates but localStorage persists by origin.
  loginPageTest(
    'US-I18N-001 Scenario 3: Browser language zh defaults to Chinese',
    async ({ page, loginPage, demoLogger }) => {
      // Navigate to login page to set localStorage on the correct origin
      await page.goto('/admin/auth/login')

      // Simulate browser detection result: set localStorage to zh-CN
      await setLocaleInStorage(page, 'zh-CN')

      // Login as admin; loginAsAdmin clears cookies but not localStorage
      await loginPage.loginAsAdmin('admin@cas.com', 'password', 'admin')

      // After login, the sidebar should render in Chinese
      await assertSidebarInChinese(page)
    },
  )

  loginPageTest(
    'US-I18N-001 Scenario 4: Unsupported locale falls back to English',
    async ({ page, loginPage, demoLogger }) => {
      // Navigate to login page to set localStorage on the correct origin
      await page.goto('/admin/auth/login')

      // Set localStorage to an unsupported locale (French)
      await setLocaleInStorage(page, 'fr')

      // Login as admin; loginAsAdmin clears cookies but not localStorage
      await loginPage.loginAsAdmin('admin@cas.com', 'password', 'admin')

      // After login, the sidebar should fall back to English
      await assertSidebarInEnglish(page)
    },
  )
})
