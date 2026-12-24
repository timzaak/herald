// Create-or-reuse a REAL Stripe product spanning multiple currencies on one entitlement (USD month/year pair =
// same-currency multi-period catalog shape; EUR/CNY for switcher assertions). Mirrors multi-price-live-product.ts.

export type PurchasePeriod = 'month' | 'year'

export const MULTI_CURRENCY_PRODUCT_NAME = 'Herald Live Multi-Currency Pro'

export type MultiCurrencyPriceSlot = 'usd-month' | 'usd-year' | 'eur-month' | 'cny-month'

interface PriceSpec {
  slot: MultiCurrencyPriceSlot
  currency: string
  interval: PurchasePeriod
  unitAmount: number
}

// Currency codes are lowercase — Stripe stores/returns lowercase codes on Price objects.
export const MULTI_CURRENCY_PRICE_SPECS: readonly PriceSpec[] = [
  { slot: 'usd-month', currency: 'usd', interval: 'month', unitAmount: 1000 },
  { slot: 'usd-year', currency: 'usd', interval: 'year', unitAmount: 12000 },
  { slot: 'eur-month', currency: 'eur', interval: 'month', unitAmount: 1000 },
  { slot: 'cny-month', currency: 'cny', interval: 'month', unitAmount: 6800 },
]

export interface MultiCurrencyProduct {
  productId: string
  priceIds: Record<MultiCurrencyPriceSlot, string>
  created: boolean
}

interface StripePrice {
  id: string
  type: string
  currency: string
  recurring?: { interval: string }
  active: boolean
}

async function stripeFormPost(
  secretKey: string,
  path: string,
  params: URLSearchParams,
): Promise<{ ok: boolean; status: number; text: () => Promise<string> }> {
  const resp = await fetch(`https://api.stripe.com/v1/${path}`, {
    method: 'POST',
    headers: {
      Authorization: `Bearer ${secretKey}`,
      'Content-Type': 'application/x-www-form-urlencoded',
    },
    body: params.toString(),
  })
  return {
    ok: resp.ok,
    status: resp.status,
    text: () => resp.text(),
  }
}

async function listProducts(
  secretKey: string,
): Promise<Array<{ id: string; name: string; active: boolean }>> {
  const resp = await fetch('https://api.stripe.com/v1/products?limit=100', {
    headers: { Authorization: `Bearer ${secretKey}` },
  })
  if (!resp.ok) {
    throw new Error(`Stripe list products failed: ${resp.status} ${await resp.text()}`)
  }
  const body = (await resp.json()) as { data: Array<{ id: string; name: string; active: boolean }> }
  return body.data
}

async function listPrices(secretKey: string, productId: string): Promise<StripePrice[]> {
  const resp = await fetch(`https://api.stripe.com/v1/prices?product=${productId}&limit=100`, {
    headers: { Authorization: `Bearer ${secretKey}` },
  })
  if (!resp.ok) {
    throw new Error(`Stripe list prices failed: ${resp.status} ${await resp.text()}`)
  }
  const body = (await resp.json()) as { data: StripePrice[] }
  return body.data
}

export async function ensureMultiCurrencyProduct(
  secretKey: string,
): Promise<MultiCurrencyProduct> {
  const existing = (await listProducts(secretKey)).find(
    (p) => p.name === MULTI_CURRENCY_PRODUCT_NAME,
  )

  let productId: string
  let created: boolean

  if (existing) {
    if (!existing.active) {
      const reactivate = await stripeFormPost(
        secretKey,
        `products/${existing.id}`,
        new URLSearchParams({ active: 'true' }),
      )
      if (!reactivate.ok) {
        throw new Error(
          `Stripe reactivate product failed: ${reactivate.status} ${await reactivate.text()}`,
        )
      }
    }
    productId = existing.id
    created = false
  } else {
    const create = await stripeFormPost(
      secretKey,
      'products',
      new URLSearchParams({ name: MULTI_CURRENCY_PRODUCT_NAME }),
    )
    if (!create.ok) {
      throw new Error(`Stripe create product failed: ${create.status} ${await create.text()}`)
    }
    productId = (JSON.parse(await create.text()) as { id: string }).id
    created = true
  }

  const prices = await listPrices(secretKey, productId)
  const priceIds = {} as Record<MultiCurrencyPriceSlot, string>
  for (const spec of MULTI_CURRENCY_PRICE_SPECS) {
    const match = prices.find(
      (pr) =>
        pr.type === 'recurring' &&
        pr.recurring?.interval === spec.interval &&
        pr.currency === spec.currency &&
        pr.active === true,
    )
    if (match) {
      priceIds[spec.slot] = match.id
      continue
    }
    const priceResp = await stripeFormPost(
      secretKey,
      'prices',
      new URLSearchParams({
        product: productId,
        currency: spec.currency,
        unit_amount: String(spec.unitAmount),
        'recurring[interval]': spec.interval,
      }),
    )
    if (!priceResp.ok) {
      throw new Error(
        `Stripe create ${spec.currency}/${spec.interval} price failed: ` +
          `${priceResp.status} ${await priceResp.text()}`,
      )
    }
    priceIds[spec.slot] = (JSON.parse(await priceResp.text()) as { id: string }).id
  }

  return { productId, priceIds, created }
}
