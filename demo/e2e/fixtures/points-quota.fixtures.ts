// US-PU-010

export interface QuotaWindowFixture {
  windowSeconds: number
  limit: number
  key: string
}

export const QUOTA_DEMO_REALM = 'realm-001'

export const QUOTA_DEMO_USER_EMAIL = 'user@realm-001.com'

export const QUOTA_DEMO_ADMIN_EMAIL = 'admin@realm-001.com'

export const QUOTA_DEMO_PASSWORD = 'password'

// Live quota demos resolve the REAL Stripe product id at runtime (ensureMultiPriceProduct); the placeholder
// prod_stripe_multi_pro is gone from the seed. This shared key stays stable across seed and live catalogs.
export const QUOTA_DEMO_ENTITLEMENT_KEY = 'pro-plan'

export const QUOTA_DEMO_BUCKET_KEY = 'primary-pool'

// Mirrors US-PO-009 Scenario 1 / US-PU-010 Scenario 2 examples.
export const DEMO_QUOTA_WINDOWS: QuotaWindowFixture[] = [
  { windowSeconds: 5 * 60 * 60, limit: 500, key: '5h' },
  { windowSeconds: 7 * 24 * 60 * 60, limit: 5_000, key: 'week' },
  { windowSeconds: 30 * 24 * 60 * 60, limit: 20_000, key: 'month' },
]

// Mirrors US-PO-009 Scenario 2 and US-FU-005.
export const DEMO_FREE_QUOTA_WINDOWS: QuotaWindowFixture[] = [
  { windowSeconds: 24 * 60 * 60, limit: 50, key: '1d' },
  { windowSeconds: 7 * 24 * 60 * 60, limit: 200, key: '7d' },
]

/**
 * Editor testid prefixes from the converged FE-A07 contract.
 */
export const QUOTA_EDITOR_PREFIX = 'quota-window' as const
export const REALM_DEFAULT_EDITOR_PREFIX = 'realm-default-window' as const
