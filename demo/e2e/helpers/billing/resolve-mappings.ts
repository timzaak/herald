// Trigger a provider sync, then locate mapping rows by real externalProductId/externalPriceId (seed credentials
// -> POST sync -> GET + match).

import type { APIRequestContext } from '@playwright/test'
import { ensureMultiPriceProduct, type MultiPriceProduct } from './multi-price-live-product'
import {
  ensureMultiCurrencyProduct,
  MULTI_CURRENCY_PRICE_SPECS,
  type MultiCurrencyPriceSlot,
  type MultiCurrencyProduct,
} from './multiple-currency-live-product'

interface MappingListItem {
  id: string
  externalProductId: string
  externalPriceId: string | null
  entitlementKey: string
  enabled: boolean
}

interface PageLike {
  request: {
    post: (url: string, opts?: { data?: unknown }) => Promise<{ ok: () => boolean; text: () => Promise<string> }>
    get: (url: string) => Promise<{ ok: () => boolean; json: () => Promise<unknown> }>
  }
}

export async function syncAndListMappings(
  page: PageLike,
  baseUrl: string,
  realmId: string,
  provider: string,
): Promise<MappingListItem[]> {
  const syncResp = await page.request.post(
    `${baseUrl}/api/bill/entitlement-mappings/sync`,
    { data: { paymentProvider: provider } },
  )
  if (!syncResp.ok()) {
    throw new Error(`provider sync failed: ${await syncResp.text().catch(() => '')}`)
  }

  const mappingsResp = await page.request.get(
    `${baseUrl}/api/bill/entitlement-mappings?paymentProvider=${provider}`,
  )
  if (!mappingsResp.ok()) {
    throw new Error('listing entitlement-mappings failed')
  }
  const body = (await mappingsResp.json()) as { items?: MappingListItem[] } | MappingListItem[]
  return Array.isArray(body) ? body : (body.items ?? [])
}

export function findMappingByProduct(
  items: MappingListItem[],
  externalProductId: string,
): MappingListItem | null {
  return items.find((m) => m.externalProductId === externalProductId) ?? null
}

export function findMappingByPrice(
  items: MappingListItem[],
  externalPriceId: string,
): MappingListItem | null {
  return items.find((m) => m.externalPriceId === externalPriceId) ?? null
}

export interface MultiPriceCatalog {
  product: MultiPriceProduct
  mappings: MappingListItem[]
  monthlyMappingId: string
  annualMappingId: string
}

export async function ensureMultiPriceCatalog(
  request: APIRequestContext,
  opts: {
    baseUrl: string
    realmId: string
    stripeSecretKey: string
    stripePublishableKey: string
    stripeWebhookSecret: string
  },
): Promise<MultiPriceCatalog> {
  const { baseUrl, realmId, stripeSecretKey, stripePublishableKey, stripeWebhookSecret } = opts

  const product = await ensureMultiPriceProduct(stripeSecretKey)

  const { seedStripeConfig } = await import('../../secrets/realm-seed')
  await seedStripeConfig(request, realmId, {
    publishableKey: stripePublishableKey,
    secretKey: stripeSecretKey,
    webhookSecret: stripeWebhookSecret,
  })

  const syncResp = await request.post(`${baseUrl}/api/bill/entitlement-mappings/sync`, {
    data: { paymentProvider: 'stripe' },
  })
  if (!syncResp.ok()) {
    throw new Error(`provider sync failed: ${await syncResp.text().catch(() => '')}`)
  }

  const listResp = await request.get(
    `${baseUrl}/api/bill/entitlement-mappings?paymentProvider=stripe`,
  )
  if (!listResp.ok()) {
    throw new Error('listing entitlement-mappings failed')
  }
  const body = (await listResp.json()) as { items?: MappingListItem[] } | MappingListItem[]
  const items: MappingListItem[] = Array.isArray(body) ? body : (body.items ?? [])

  const monthly = items.find((m) => m.externalPriceId === product.monthlyPriceId)
  const annual = items.find((m) => m.externalPriceId === product.annualPriceId)
  if (!monthly) {
    throw new Error(
      `synced monthly price-level mapping not found (price=${product.monthlyPriceId})`,
    )
  }
  if (!annual) {
    throw new Error(
      `synced annual price-level mapping not found (price=${product.annualPriceId})`,
    )
  }

  return {
    product,
    mappings: items,
    monthlyMappingId: monthly.id,
    annualMappingId: annual.id,
  }
}

export type { MappingListItem, PageLike }

async function listStripeMappings(
  request: APIRequestContext,
  baseUrl: string,
  realmId: string,
): Promise<MappingListItem[]> {
  const listResp = await request.get(
    `${baseUrl}/api/bill/entitlement-mappings?paymentProvider=stripe`,
  )
  if (!listResp.ok()) {
    throw new Error('listing entitlement-mappings failed')
  }
  const body = (await listResp.json()) as { items?: MappingListItem[] } | MappingListItem[]
  return Array.isArray(body) ? body : (body.items ?? [])
}

export interface MultiCurrencyCatalog {
  product: MultiCurrencyProduct
  entitlementKey: string
  mappingIds: Record<MultiCurrencyPriceSlot, string>
}

// Fresh sync rows land enabled=false with a product-scoped draft entitlement key; batch-enable after resolve.
// All four prices must share ONE key — the purchase page groups by key, so the currency switcher depends on it.
export async function ensureMultiCurrencyCatalog(
  request: APIRequestContext,
  opts: {
    baseUrl: string
    realmId: string
    stripeSecretKey: string
    stripePublishableKey: string
    stripeWebhookSecret: string
  },
): Promise<MultiCurrencyCatalog> {
  const { baseUrl, realmId, stripeSecretKey, stripePublishableKey, stripeWebhookSecret } = opts

  const product = await ensureMultiCurrencyProduct(stripeSecretKey)

  const { seedStripeConfig } = await import('../../secrets/realm-seed')
  await seedStripeConfig(request, realmId, {
    publishableKey: stripePublishableKey,
    secretKey: stripeSecretKey,
    webhookSecret: stripeWebhookSecret,
  })

  const syncResp = await request.post(`${baseUrl}/api/bill/entitlement-mappings/sync`, {
    data: { paymentProvider: 'stripe' },
  })
  if (!syncResp.ok()) {
    throw new Error(`provider sync failed: ${await syncResp.text().catch(() => '')}`)
  }

  const items = await listStripeMappings(request, baseUrl, realmId)

  const mappingIds = {} as Record<MultiCurrencyPriceSlot, string>
  const keys = new Set<string>()
  for (const spec of MULTI_CURRENCY_PRICE_SPECS) {
    const row = findMappingByPrice(items, product.priceIds[spec.slot])
    if (!row) {
      throw new Error(
        `synced multi-currency mapping not found (slot=${spec.slot} price=${product.priceIds[spec.slot]})`,
      )
    }
    mappingIds[spec.slot] = row.id
    keys.add(row.entitlementKey)
  }
  if (keys.size !== 1) {
    throw new Error(
      `multi-currency rows do not share one entitlement key (${[...keys].join(', ')}); ` +
        'grouping substrate is broken',
    )
  }
  const entitlementKey = [...keys][0]

  const enableResp = await request.put(
    `${baseUrl}/api/bill/entitlement-mappings/batch`,
    {
      data: {
        paymentProvider: 'stripe',
        externalProductId: product.productId,
        updates: MULTI_CURRENCY_PRICE_SPECS.map((spec) => ({
          mappingId: mappingIds[spec.slot],
          enabled: true,
        })),
      },
    },
  )
  if (!enableResp.ok()) {
    throw new Error(
      `batch enable multi-currency mappings failed: ${await enableResp.text().catch(() => '')}`,
    )
  }

  return { product, entitlementKey, mappingIds }
}

export async function disableMultiCurrencyMappings(
  request: APIRequestContext,
  opts: { baseUrl: string; realmId: string; product: MultiCurrencyProduct },
): Promise<void> {
  const { baseUrl, realmId, product } = opts
  const items = await listStripeMappings(request, baseUrl, realmId)
  const rowIds = MULTI_CURRENCY_PRICE_SPECS.map((spec) =>
    findMappingByPrice(items, product.priceIds[spec.slot]),
  ).filter((m): m is MappingListItem => m !== null)
  if (rowIds.length === 0) return

  const resp = await request.put(`${baseUrl}/api/bill/entitlement-mappings/batch`, {
    data: {
      paymentProvider: 'stripe',
      externalProductId: product.productId,
      updates: rowIds.map((row) => ({ mappingId: row.id, enabled: false })),
    },
  })
  if (!resp.ok()) {
    throw new Error(`batch disable multi-currency mappings failed: ${resp.status()}`)
  }
}
