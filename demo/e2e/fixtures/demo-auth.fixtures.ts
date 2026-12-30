
import { test as base, type Page } from '@playwright/test'
import { UnifiedLogger, type NetworkLoggerOptions } from 'playwright-unified-logger'
import { verifyTestEnvironment } from '../helpers/environment-setup'
import { loginAsAdmin } from '../helpers/auth'
import { LoginPage } from '../pages/login-page'

export const test = base.extend<{
  networkOptions: NetworkLoggerOptions
  demoLogger: UnifiedLogger
  authenticatedPage: Page
  testStartTime: number
}>({
  networkOptions: [{}, { option: true }],
  demoLogger: async ({ page, networkOptions }, use, testInfo) => {
    const logger = new UnifiedLogger(page, testInfo.title, { network: networkOptions })
    await use(logger)
    logger.printSummary('[Demo] Test Summary')
    await logger.finalize()
  },

  testStartTime: async ({}, use) => {
    const startTime = Date.now()
    await use(startTime)
  },

  authenticatedPage: async ({ page, demoLogger, testStartTime }, use) => {
    await verifyTestEnvironment(page, {
      requiredRealms: ['admin'],
      requiredUsers: ['admin@cas.com'],
    })

    await loginAsAdmin(page, {
      realmId: 'admin',
    })

    await use(page)
  },
})

export const realmTest = base.extend<{
  demoLogger: UnifiedLogger
  authenticatedRealmPage: Page
  realmId: string
  testStartTime: number
}>({
  demoLogger: async ({ page }, use, testInfo) => {
    const logger = new UnifiedLogger(page, testInfo.title)
    await use(logger)
    logger.printSummary('[Realm Demo] Test Summary')
    await logger.finalize()
  },

  testStartTime: async ({}, use) => {
    const startTime = Date.now()
    await use(startTime)
  },

  realmId: async ({}, use) => {
    await use('admin') // Default realm
  },

  authenticatedRealmPage: async ({ page, demoLogger, realmId, testStartTime }, use) => {
    await verifyTestEnvironment(page, {
      requiredRealms: [realmId],
      requiredUsers: ['admin@cas.com'],
    })

    await loginAsAdmin(page, {
      realmId,
    })

    await use(page)
  },
})

export const loginPageTest = base.extend<{
  demoLogger: UnifiedLogger
  loginPage: LoginPage
  testStartTime: number
}>({
  demoLogger: async ({ page }, use, testInfo) => {
    const logger = new UnifiedLogger(page, testInfo.title)
    await use(logger)
    logger.printSummary('[Login Demo] Test Summary')
    await logger.finalize()
  },

  testStartTime: async ({}, use) => {
    const startTime = Date.now()
    await use(startTime)
  },

  // Does NOT perform login — the test controls the login flow.
  loginPage: async ({ page, demoLogger }, use) => {
    const loginPage = new LoginPage(page, demoLogger)
    await use(loginPage)
  },
})

export { expect } from '@playwright/test'
