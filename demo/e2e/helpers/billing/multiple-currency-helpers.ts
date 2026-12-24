// Deterministic Given-state setup + afterAll cleanup for the multiple-currency demos; the UI flows live in the demos.

import type { APIRequestContext } from '@playwright/test'
import {
  disableMultiCurrencyMappings,
  ensureMultiCurrencyCatalog,
  type MultiCurrencyCatalog,
} from './resolve-mappings'

export type { MultiCurrencyCatalog }

export async function setupMultiCurrencyDemo(opts: {
  baseUrl: string
  realmId: string
  adminEmail: string
  stripeSecretKey: string
  stripePublishableKey: string
  stripeWebhookSecret: string
}): Promise<MultiCurrencyCatalog> {
  return withRealmAdminApiContext(
    { baseUrl: opts.baseUrl, realmId: opts.realmId, adminEmail: opts.adminEmail },
    (apiContext) =>
      ensureMultiCurrencyCatalog(apiContext, {
        baseUrl: opts.baseUrl,
        realmId: opts.realmId,
        stripeSecretKey: opts.stripeSecretKey,
        stripePublishableKey: opts.stripePublishableKey,
        stripeWebhookSecret: opts.stripeWebhookSecret,
      }),
  )
}

export async function teardownMultiCurrencyDemo(opts: {
  baseUrl: string
  realmId: string
  adminEmail: string
  catalog: MultiCurrencyCatalog
}): Promise<void> {
  await withRealmAdminApiContext(
    { baseUrl: opts.baseUrl, realmId: opts.realmId, adminEmail: opts.adminEmail },
    (apiContext) =>
      disableMultiCurrencyMappings(apiContext, {
        baseUrl: opts.baseUrl,
        realmId: opts.realmId,
        product: opts.catalog.product,
      }),
  )
}

export async function withRealmAdminApiContext<T>(
  opts: { baseUrl: string; realmId: string; adminEmail: string; password?: string },
  action: (ctx: APIRequestContext) => Promise<T>,
): Promise<T> {
  const { chromium } = await import('@playwright/test')
  const { LoginPage } = await import('../../pages/login-page')
  const { createBearerApiContext } = await import('../auth')
  const browser = await chromium.launch()
  const context = await browser.newContext()
  try {
    const page = await context.newPage()
    const loginPage = new LoginPage(page)
    await loginPage.loginAsAdmin(opts.adminEmail, opts.password ?? 'password', opts.realmId)
    const apiContext = await createBearerApiContext(loginPage.getAccessToken())
    try {
      return await action(apiContext)
    } finally {
      await apiContext.dispose()
    }
  } finally {
    await context.close()
    await browser.close()
  }
}

// Billing/profile endpoints reject the browser session cookie — use a Bearer context from the access token.
export async function withSessionApiContext<T>(
  loginPage: import('../../pages/login-page').LoginPage,
  action: (ctx: APIRequestContext) => Promise<T>,
): Promise<T> {
  const { createBearerApiContext } = await import('../auth')
  const apiContext = await createBearerApiContext(loginPage.getAccessToken())
  try {
    return await action(apiContext)
  } finally {
    await apiContext.dispose()
  }
}

export function slugifyEntitlementKey(key: string): string {
  return key.toLowerCase().replace(/[^a-z0-9]+/g, '-')
}
