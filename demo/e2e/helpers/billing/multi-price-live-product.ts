// Create-or-reuse a REAL Stripe multi-price product (monthly 1000 + annual 12000, shared pro-plan key) for
// live demo tests; ids are runtime-resolved, never the removed placeholder seed ids.

export type PurchasePeriod = 'month' | 'year'

export const MULTI_PRICE_PRODUCT_NAME = 'Herald Live Multi-Price Pro'
export const METADATA_PRODUCT_NAME = 'Herald Live Sync Metadata Pro'
export const MULTI_PRICE_SHARED_KEY = 'pro-plan'
export const MONTHLY_POINTS_STRATEGY = 1000
export const ANNUAL_POINTS_STRATEGY = 12000

export interface MultiPriceProduct {
  productId: string
  monthlyPriceId: string
  annualPriceId: string
  created: boolean
}

export interface MetadataProduct {
  productId: string
  priceId: string
  created: boolean
}

export interface MetadataProductInput {
  productMetadata: Record<string, string>
  priceMetadata: Record<string, string>
}

export async function ensureMultiPriceProduct(
  secretKey: string,
): Promise<MultiPriceProduct> {
  const listResp = await fetch('https://api.stripe.com/v1/products?limit=100', {
    headers: { Authorization: `Bearer ${secretKey}` },
  })
  if (!listResp.ok) {
    throw new Error(`Stripe list products failed: ${listResp.status} ${await listResp.text()}`)
  }
  const listBody = (await listResp.json()) as {
    data: Array<{ id: string; name: string; active: boolean }>
  }
  const existing = listBody.data.find((p) => p.name === MULTI_PRICE_PRODUCT_NAME)

  if (existing) {
    // The sibling live test archives this product during cleanup and Herald's provider sync only fetches
        // active=true products — re-activate so reuse stays consistent with the sync.
    if (!existing.active) {
      const reactivateResp = await fetch(
        `https://api.stripe.com/v1/products/${existing.id}`,
        {
          method: 'POST',
          headers: {
            Authorization: `Bearer ${secretKey}`,
            'Content-Type': 'application/x-www-form-urlencoded',
          },
          body: new URLSearchParams({ active: 'true' }).toString(),
        },
      )
      if (!reactivateResp.ok) {
        throw new Error(
          `Stripe reactivate product failed: ${reactivateResp.status} ${await reactivateResp.text()}`,
        )
      }
    }

    const pricesResp = await fetch(
      `https://api.stripe.com/v1/prices?product=${existing.id}&limit=100`,
      { headers: { Authorization: `Bearer ${secretKey}` } },
    )
    if (!pricesResp.ok) {
      throw new Error(`Stripe list prices failed: ${pricesResp.status} ${await pricesResp.text()}`)
    }
    const pricesBody = (await pricesResp.json()) as {
      data: Array<{
        id: string
        type: string
        recurring?: { interval: string }
        unit_amount: number
        active: boolean
      }>
    }
    // Herald only syncs active=true Stripe prices; picking an inactive price would hand the sync an id it never
        // upserts, so the subsequent mapping lookup fails.
    const monthly = pricesBody.data.find(
      (pr) =>
        pr.type === 'recurring' &&
        pr.recurring?.interval === 'month' &&
        pr.active === true,
    )
    const annual = pricesBody.data.find(
      (pr) =>
        pr.type === 'recurring' &&
        pr.recurring?.interval === 'year' &&
        pr.active === true,
    )
    if (monthly && annual) {
      return {
        productId: existing.id,
        monthlyPriceId: monthly.id,
        annualPriceId: annual.id,
        created: false,
      }
    }
    const monthlyFinal =
      monthly?.id ??
      (await createRecurringPrice(secretKey, existing.id, 'month', MONTHLY_POINTS_STRATEGY)).id
    const annualFinal =
      annual?.id ??
      (await createRecurringPrice(secretKey, existing.id, 'year', ANNUAL_POINTS_STRATEGY)).id
    return {
      productId: existing.id,
      monthlyPriceId: monthlyFinal,
      annualPriceId: annualFinal,
      created: false,
    }
  }

  const productResp = await fetch('https://api.stripe.com/v1/products', {
    method: 'POST',
    headers: {
      Authorization: `Bearer ${secretKey}`,
      'Content-Type': 'application/x-www-form-urlencoded',
    },
    body: new URLSearchParams({ name: MULTI_PRICE_PRODUCT_NAME }).toString(),
  })
  if (!productResp.ok) {
    throw new Error(`Stripe create product failed: ${productResp.status} ${await productResp.text()}`)
  }
  const product = (await productResp.json()) as { id: string }
  const monthlyCreated = await createRecurringPrice(
    secretKey,
    product.id,
    'month',
    MONTHLY_POINTS_STRATEGY,
  )
  const annualCreated = await createRecurringPrice(
    secretKey,
    product.id,
    'year',
    ANNUAL_POINTS_STRATEGY,
  )
  return {
    productId: product.id,
    monthlyPriceId: monthlyCreated.id,
    annualPriceId: annualCreated.id,
    created: true,
  }
}

export async function createRecurringPrice(
  secretKey: string,
  productId: string,
  interval: PurchasePeriod,
  unitAmount: number,
): Promise<{ id: string }> {
  const params = new URLSearchParams({
    product: productId,
    currency: 'usd',
    unit_amount: String(unitAmount),
    'recurring[interval]': interval,
  })
  const resp = await fetch('https://api.stripe.com/v1/prices', {
    method: 'POST',
    headers: {
      Authorization: `Bearer ${secretKey}`,
      'Content-Type': 'application/x-www-form-urlencoded',
    },
    body: params.toString(),
  })
  if (!resp.ok) {
    throw new Error(
      `Stripe create ${interval} price failed: ${resp.status} ${await resp.text()}`,
    )
  }
  return (await resp.json()) as { id: string }
}

export async function ensureMetadataProduct(
  secretKey: string,
  input: MetadataProductInput,
): Promise<MetadataProduct> {
  const listResp = await fetch('https://api.stripe.com/v1/products?limit=100', {
    headers: { Authorization: `Bearer ${secretKey}` },
  })
  if (!listResp.ok) {
    throw new Error(`Stripe list products failed: ${listResp.status} ${await listResp.text()}`)
  }
  const listBody = (await listResp.json()) as {
    data: Array<{ id: string; name: string; active: boolean }>
  }
  const existing = listBody.data.find((p) => p.name === METADATA_PRODUCT_NAME)

  if (existing) {
    await updateProductMetadata(secretKey, existing.id, input.productMetadata, true)
    const pricesResp = await fetch(
      `https://api.stripe.com/v1/prices?product=${existing.id}&limit=100`,
      { headers: { Authorization: `Bearer ${secretKey}` } },
    )
    if (!pricesResp.ok) {
      throw new Error(`Stripe list prices failed: ${pricesResp.status} ${await pricesResp.text()}`)
    }
    const pricesBody = (await pricesResp.json()) as {
      data: Array<{
        id: string
        type: string
        recurring?: { interval: string }
        active: boolean
      }>
    }
    const monthly = pricesBody.data.find(
      (pr) =>
        pr.type === 'recurring' &&
        pr.recurring?.interval === 'month' &&
        pr.active === true,
    )
    const priceId =
      monthly?.id ??
      (await createRecurringPriceWithMetadata(
        secretKey,
        existing.id,
        'month',
        999,
        input.priceMetadata,
      )).id
    if (monthly) {
      await updatePriceMetadata(secretKey, monthly.id, input.priceMetadata)
    }
    await verifyStripeMetadata(secretKey, existing.id, priceId, input)
    return { productId: existing.id, priceId, created: false }
  }

  const productParams = new URLSearchParams({ name: METADATA_PRODUCT_NAME })
  appendMetadata(productParams, input.productMetadata)
  const productResp = await fetch('https://api.stripe.com/v1/products', {
    method: 'POST',
    headers: {
      Authorization: `Bearer ${secretKey}`,
      'Content-Type': 'application/x-www-form-urlencoded',
    },
    body: productParams.toString(),
  })
  if (!productResp.ok) {
    throw new Error(`Stripe create product failed: ${productResp.status} ${await productResp.text()}`)
  }
  const product = (await productResp.json()) as { id: string }
  const price = await createRecurringPriceWithMetadata(
    secretKey,
    product.id,
    'month',
    999,
    input.priceMetadata,
  )
  await verifyStripeMetadata(secretKey, product.id, price.id, input)
  return { productId: product.id, priceId: price.id, created: true }
}

export async function updateProductMetadata(
  secretKey: string,
  productId: string,
  metadata: Record<string, string>,
  active: boolean | null = null,
): Promise<void> {
  const params = new URLSearchParams()
  if (active !== null) {
    params.set('active', String(active))
  }
  appendMetadata(params, metadata)
  const resp = await fetch(`https://api.stripe.com/v1/products/${productId}`, {
    method: 'POST',
    headers: {
      Authorization: `Bearer ${secretKey}`,
      'Content-Type': 'application/x-www-form-urlencoded',
    },
    body: params.toString(),
  })
  if (!resp.ok) {
    throw new Error(`Stripe update product failed: ${resp.status} ${await resp.text()}`)
  }
}

async function updatePriceMetadata(
  secretKey: string,
  priceId: string,
  metadata: Record<string, string>,
): Promise<void> {
  const params = new URLSearchParams()
  appendMetadata(params, metadata)
  const resp = await fetch(`https://api.stripe.com/v1/prices/${priceId}`, {
    method: 'POST',
    headers: {
      Authorization: `Bearer ${secretKey}`,
      'Content-Type': 'application/x-www-form-urlencoded',
    },
    body: params.toString(),
  })
  if (!resp.ok) {
    throw new Error(`Stripe update price failed: ${resp.status} ${await resp.text()}`)
  }
}

async function createRecurringPriceWithMetadata(
  secretKey: string,
  productId: string,
  interval: PurchasePeriod,
  unitAmount: number,
  metadata: Record<string, string>,
): Promise<{ id: string }> {
  const params = new URLSearchParams({
    product: productId,
    currency: 'usd',
    unit_amount: String(unitAmount),
    'recurring[interval]': interval,
  })
  appendMetadata(params, metadata)
  const resp = await fetch('https://api.stripe.com/v1/prices', {
    method: 'POST',
    headers: {
      Authorization: `Bearer ${secretKey}`,
      'Content-Type': 'application/x-www-form-urlencoded',
    },
    body: params.toString(),
  })
  if (!resp.ok) {
    throw new Error(
      `Stripe create metadata price failed: ${resp.status} ${await resp.text()}`,
    )
  }
  return (await resp.json()) as { id: string }
}

async function verifyStripeMetadata(
  secretKey: string,
  productId: string,
  priceId: string,
  input: MetadataProductInput,
): Promise<void> {
  const productResp = await fetch(`https://api.stripe.com/v1/products/${productId}`, {
    headers: { Authorization: `Bearer ${secretKey}` },
  })
  const priceResp = await fetch(`https://api.stripe.com/v1/prices/${priceId}`, {
    headers: { Authorization: `Bearer ${secretKey}` },
  })
  if (!productResp.ok || !priceResp.ok) {
    throw new Error('Stripe metadata verification fetch failed')
  }
  const product = (await productResp.json()) as { metadata?: Record<string, string> }
  const price = (await priceResp.json()) as { metadata?: Record<string, string> }
  for (const [key, value] of Object.entries(input.productMetadata)) {
    if (product.metadata?.[key] !== value) {
      throw new Error(`Stripe product metadata verification failed for ${key}`)
    }
  }
  for (const [key, value] of Object.entries(input.priceMetadata)) {
    if (price.metadata?.[key] !== value) {
      throw new Error(`Stripe price metadata verification failed for ${key}`)
    }
  }
}

function appendMetadata(params: URLSearchParams, metadata: Record<string, string>): void {
  for (const [key, value] of Object.entries(metadata)) {
    params.append(`metadata[${key}]`, value)
  }
}

// Stripe does not delete products/prices; archiving is the supported cleanup.
export async function archiveProduct(secretKey: string, productId: string): Promise<void> {
  const resp = await fetch(`https://api.stripe.com/v1/products/${productId}`, {
    method: 'POST',
    headers: {
      Authorization: `Bearer ${secretKey}`,
      'Content-Type': 'application/x-www-form-urlencoded',
    },
    body: new URLSearchParams({ active: 'false' }).toString(),
  })
  if (!resp.ok) {
    console.error(`[cleanup] Stripe archive product ${productId} failed: ${resp.status}`)
  }
}
