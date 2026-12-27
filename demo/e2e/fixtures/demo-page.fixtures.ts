
import { test as base, type Page } from '@playwright/test'
import { UnifiedLogger } from 'playwright-unified-logger'
import { verifyTestEnvironment, cleanupDemoTestData } from '../helpers/environment-setup'
import {
  AdminLegalHelper,
  LegalConsentHelper,
  DeleteAccountHelper,
} from '../helpers/legal-consent'
import { LoginPage } from '../pages/login-page'
import { UsersPage } from '../pages/users-page'
import { RolesPage } from '../pages/roles-page'
import { PermissionsPage } from '../pages/permissions-page'
import { RealmsPage } from '../pages/realms-page'
import { ClientAppsPage } from '../pages/client-apps-page'
import { AuditPage } from '../pages/audit-page'
import { DashboardPage } from '../pages/dashboard-page'
import { ApiKeysPage } from '../pages/api-keys-page'
import { EntitlementMappingsPage } from '../pages/entitlement-mappings-page'
import { AdminSubscriptionListPage } from '../pages/admin-subscription-list-page'
import { SELECTORS } from '../selectors'

export const test = base.extend<{
  demoLogger: UnifiedLogger
  loginPage: LoginPage
  usersPage: UsersPage
  realmAdminPage: UsersPage
  rolesPage: RolesPage
  permissionsPage: PermissionsPage
  realmsPage: RealmsPage
  clientAppsPage: ClientAppsPage
  auditPage: AuditPage
  dashboardPage: DashboardPage
  apiKeyPage: ApiKeysPage
  entitlementMappingsPage: EntitlementMappingsPage
  adminSubscriptionListPage: AdminSubscriptionListPage
  adminLegalHelper: AdminLegalHelper
  legalConsentHelper: LegalConsentHelper
  deleteAccountHelper: DeleteAccountHelper
  testStartTime: number
  page: Page
}>({
  page: async ({ page }, use) => {
    // Answer Google Fonts locally: a stalled font request blocks networkidle (waited on after settings tab
        // switches/saves); the app falls back to system fonts.
    await page.context().route(/^https:\/\/fonts\.googleapis\.com\//, (route) =>
      route.fulfill({ status: 200, contentType: 'text/css', body: '' })
    )

    await clearBrowserStorage(page)
    await use(page)
    await clearBrowserStorage(page)
  },

  demoLogger: async ({ page }, use, testInfo) => {
    const logger = new UnifiedLogger(page, testInfo.title)
    await use(logger)
    logger.printSummary('[Demo] Test Summary')
    await logger.finalize()
  },

  testStartTime: async ({}, use) => {
    const startTime = Date.now()
    await use(startTime)
  },

  // Does NOT perform login — the test controls when to login.
  loginPage: async ({ page, demoLogger }, use) => {
    const loginPage = new LoginPage(page, demoLogger)
    await use(loginPage)
  },

  usersPage: async ({ page, demoLogger, testStartTime, loginPage }, use) => {
    await verifyTestEnvironment(page, {
      requiredRealms: ['admin'],
      requiredUsers: ['admin@cas.com'],
    })

    await loginPage.loginAsAdmin('admin@cas.com', 'password', 'admin')

    const usersPage = new UsersPage(page, demoLogger)
    await usersPage.goto('admin')

    await use(usersPage)
  },

  realmAdminPage: async ({ page, demoLogger, testStartTime, loginPage }, use) => {
    await verifyTestEnvironment(page, {
      requiredRealms: ['admin'],
      requiredUsers: ['admin@cas.com'],
    })

    await loginPage.loginAsAdmin('admin@cas.com', 'password', 'admin')

    const realmsPage = new RealmsPage(page, demoLogger)
    await realmsPage.goto()

    await ensureRealm1Exists(page, demoLogger, realmsPage)

    await loginPage.loginAsAdmin('realm1-admin@test.com', 'password', 'realm1')

    const usersPage = new UsersPage(page, demoLogger)
    await usersPage.goto('realm1')

    await use(usersPage)
  },

  rolesPage: async ({ page, demoLogger, testStartTime, loginPage }, use) => {
    await verifyTestEnvironment(page, {
      requiredRealms: ['admin'],
      requiredUsers: ['admin@cas.com'],
    })

    await loginPage.loginAsAdmin('admin@cas.com', 'password', 'admin')

    const rolesPage = new RolesPage(page, demoLogger)
    await rolesPage.goto()

    await use(rolesPage)
  },

  permissionsPage: async ({ page, demoLogger, testStartTime, loginPage }, use) => {
    await verifyTestEnvironment(page, {
      requiredRealms: ['admin'],
      requiredUsers: ['admin@cas.com'],
    })

    await loginPage.loginAsAdmin('admin@cas.com', 'password', 'admin')

    const permissionsPage = new PermissionsPage(page, demoLogger)
    await permissionsPage.goto()

    await use(permissionsPage)
  },

  // Does NOT login or navigate — the test controls that.
  realmsPage: async ({ page, demoLogger }, use) => {
    const realmsPage = new RealmsPage(page, demoLogger)
    await use(realmsPage)
  },

  clientAppsPage: async ({ page, demoLogger, testStartTime, loginPage }, use) => {
    await verifyTestEnvironment(page, {
      requiredRealms: ['admin'],
      requiredUsers: ['admin@cas.com'],
    })

    await loginPage.loginAsAdmin('admin@cas.com', 'password', 'admin')

    const clientAppsPage = new ClientAppsPage(page, demoLogger)
    await clientAppsPage.goto()

    await use(clientAppsPage)
  },

  auditPage: async ({ page, demoLogger, testStartTime, loginPage }, use) => {
    await verifyTestEnvironment(page, {
      requiredRealms: ['admin'],
      requiredUsers: ['admin@cas.com'],
    })

    await loginPage.loginAsAdmin('admin@cas.com', 'password', 'admin')

    const auditPage = new AuditPage(page, demoLogger)
    await auditPage.goto()

    await use(auditPage)
  },

  dashboardPage: async ({ page, demoLogger, testStartTime, loginPage }, use) => {
    await verifyTestEnvironment(page, {
      requiredRealms: ['admin'],
      requiredUsers: ['admin@cas.com'],
    })

    await loginPage.loginAsAdmin('admin@cas.com', 'password', 'admin')

    const dashboardPage = new DashboardPage(page, demoLogger)
    await dashboardPage.goto()

    // Reload so the dashboard stats GET fires after the admin-web-console credential is in auth-storage: without it
        // the stats query races the switch-client call, 403s, and retry:false caches the error permanently (US-RA-010/011/012).
    await page.reload({ waitUntil: 'networkidle', timeout: 15000 })

    await use(dashboardPage)
  },

  apiKeyPage: async ({ page, demoLogger, testStartTime, loginPage }, use) => {
    await verifyTestEnvironment(page, {
      requiredRealms: ['admin'],
      requiredUsers: ['admin@cas.com'],
    })

    await loginPage.loginAsAdmin('admin@cas.com', 'password', 'admin')

    const apiKeyPage = new ApiKeysPage(page, demoLogger)
    await apiKeyPage.goto()

    await use(apiKeyPage)
  },

  // Navigate by route — the sidebar entry testid is i18n-derived and must not be relied on. POM surface:
    // selectProduct/configureFixedPointRule/saveChanges/sync (see pages/entitlement-mappings-page.ts).
  entitlementMappingsPage: async ({ page, demoLogger, testStartTime, loginPage }, use) => {
    await verifyTestEnvironment(page, {
      requiredRealms: ['admin'],
      requiredUsers: ['admin@cas.com'],
    })

    await loginPage.loginAsAdmin('admin@cas.com', 'password', 'admin')

    const entitlementMappingsPage = new EntitlementMappingsPage(page, demoLogger)
    await entitlementMappingsPage.goto('admin')

    await use(entitlementMappingsPage)
  },

  adminSubscriptionListPage: async ({ page, demoLogger, testStartTime, loginPage }, use) => {
    await verifyTestEnvironment(page, {
      requiredRealms: ['admin'],
      requiredUsers: ['admin@cas.com'],
    })

    await loginPage.loginAsAdmin('admin@cas.com', 'password', 'admin')

    const adminSubscriptionListPage = new AdminSubscriptionListPage(page, demoLogger)
    await adminSubscriptionListPage.goto('admin')

    await use(adminSubscriptionListPage)
  },

  adminLegalHelper: async ({ page, demoLogger }, use) => {
    const helper = new AdminLegalHelper(page, demoLogger)
    await use(helper)
  },

  legalConsentHelper: async ({ page, demoLogger }, use) => {
    const helper = new LegalConsentHelper(page, demoLogger)
    await use(helper)
  },

  deleteAccountHelper: async ({ page, demoLogger }, use) => {
    const helper = new DeleteAccountHelper(page, demoLogger)
    await use(helper)
  },
})

// Re-export expect for convenience
export { expect, type Page } from '@playwright/test'

export async function cleanupTestData(
  page: Parameters<typeof cleanupDemoTestData>[0],
  realmId: Parameters<typeof cleanupDemoTestData>[1],
  options?: Parameters<typeof cleanupDemoTestData>[2]
) {
  await cleanupDemoTestData(page, realmId, options)
}

export async function ensureRealm1Exists(
  page: Page,
  demoLogger: UnifiedLogger,
  realmsPage: RealmsPage
): Promise<void> {
  console.log('[ensureRealm1Exists] 检查 realm1 是否存在...')

  try {
    await page.waitForLoadState('networkidle', { timeout: 5000 }).catch(() => {
      console.log('[ensureRealm1Exists] Network idle timeout, continuing anyway')
    })

    const realm1Exists = await realmsPage.realmExists('realm1')
    if (!realm1Exists) {
      console.log('[ensureRealm1Exists] realm1 不存在，创建 realm1...')
      await realmsPage.createRealm({
        id: 'realm1',
        name: 'Realm 1',
        adminEmail: 'realm1-admin@test.com',
        adminPassword: 'password',
      }, false)
      console.log('[ensureRealm1Exists] realm1 创建成功')
    } else {
      console.log('[ensureRealm1Exists] realm1 已存在')
    }
  } catch (error) {
    console.error('[ensureRealm1Exists] 检查或创建 realm1 时出错:', error)
    throw new Error(`Failed to ensure realm1 exists: ${error}`, { cause: error })
  }
}

export async function clearBrowserStorage(page: Page): Promise<void> {
  try {
    await page.evaluate(() => {
      const windowObj = window as typeof window & {
        __REACT_QUERY_CLIENT__?: { clear: () => void }
      }

      if (windowObj.__REACT_QUERY_CLIENT__) {
        try {
          windowObj.__REACT_QUERY_CLIENT__.clear()
          console.log('[clearBrowserStorage] React Query cache cleared via __REACT_QUERY_CLIENT__')
        } catch (error) {
          console.log('[clearBrowserStorage] Failed to clear React Query cache:', error)
        }
      }
    })

    await page.evaluate(() => {
      localStorage.clear()
    })

    await page.evaluate(() => {
      sessionStorage.clear()
    })

    await page.evaluate(() => {
      Object.keys(localStorage).forEach((key) => {
        if (key.includes('react-query') || key.includes('REACT_QUERY') || key.startsWith('RQ')) {
          localStorage.removeItem(key)
        }
      })
    })

    const context = page.context()
    await context.clearCookies()

    console.log('[clearBrowserStorage] Browser storage and React Query cache cleared successfully')
  } catch (error) {
    // Ignore errors when clearing storage (page might not have context yet)
    console.log('[clearBrowserStorage] Note: Could not clear storage:', error)
  }
}
