import type { Locator } from '@playwright/test'
import { SELECTORS } from '../selectors'
import { BasePage } from '../pages/base-page'
import type { UnifiedLogger } from 'playwright-unified-logger'

export function escapeRegex(value: string): string {
  return value.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
}

export function splitPermissionName(name: string): { resource: string; action: string } | null {
  const dotIndex = name.indexOf('.')
  if (dotIndex <= 0 || dotIndex === name.length - 1) return null
  return {
    resource: name.slice(0, dotIndex),
    action: name.slice(dotIndex + 1),
  }
}

/**
 * 通过侧边栏导航到 Authorization → Roles & Permissions，并确保给定 tab 激活。
 *
 * 先等待 /api/user/roles 完成（侧边栏子菜单依赖权限加载后才显示），
 * 必要时展开 Authorization 菜单，点击 Roles & Permissions，再在 tab 未选中时
 * 点击激活。页面自身的就绪断言由各页面对象的 waitForReady 处理。
 */
export async function openAccessControlTab(
  base: BasePage,
  logger: UnifiedLogger | undefined,
  tab: Locator
): Promise<void> {
  const page = base.page

  await page.waitForResponse(
    response => response.url().includes('/api/user/roles') && response.status() === 200,
    { timeout: 10000 }
  ).catch(() => {
    logger?.testCode.log('User roles request already completed or timeout, continuing...')
  })

  const authMenuLink = page.locator(SELECTORS.sidebar.menuAuthorization)
  await authMenuLink.waitFor({ state: 'visible', timeout: 10000 })

  const rolesPermissionsMenuLink = page.locator(SELECTORS.sidebar.menuRolesPermissions)
  if (!(await rolesPermissionsMenuLink.isVisible().catch(() => false))) {
    await authMenuLink.click()
    await rolesPermissionsMenuLink.waitFor({ state: 'visible', timeout: 10000 })
  }
  await base.smartClick(rolesPermissionsMenuLink)

  await tab.waitFor({ state: 'visible', timeout: 10000 })
  if ((await tab.getAttribute('aria-selected')) !== 'true') {
    await base.smartClick(tab)
  }
}
