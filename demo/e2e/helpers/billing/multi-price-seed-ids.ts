// Realm/provider constants for the multi-price demos; real Stripe product/price ids are resolved at runtime
// (ensureMultiPriceProduct) — the placeholder seed ids no longer exist.

export const MULTI_PRICE_REALM_ID = 'realm-001' as const

// Stripe-first: Creem is price-less and seeds a single NULL-price row.
export const MULTI_PRICE_PAYMENT_PROVIDER = 'stripe' as const
