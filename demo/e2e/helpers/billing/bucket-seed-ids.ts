// Mirrors scripts/lib/demo_seed.py _ensure_credit_buckets — change keys in both places together. Exactly one
// bucket per realm is the registration pool (REGISTRATION_POOL).

// bucket_key matches ^[a-z0-9-]{1,64}$ (backend validation).
export const CREDIT_BUCKET_KEYS = {
  // The single registration pool per realm; seeded balances/one-time mappings/subscription land here.
  PRIMARY_POOL: 'primary-pool',
  // Covers the points demo client app; holds no seeded balance — grant explicitly if needed.
  SECONDARY_POOL: 'promo-pool',
} as const

export type CreditBucketKey = (typeof CREDIT_BUCKET_KEYS)[keyof typeof CREDIT_BUCKET_KEYS]

export const CREDIT_BUCKET_NAMES = {
  PRIMARY_POOL: 'Primary Pool',
  SECONDARY_POOL: 'Promo Pool',
} as const

// At most one bucket per realm may carry this flag (uq_credit_buckets_registration_pool).
export const REGISTRATION_POOL_KEY: CreditBucketKey = CREDIT_BUCKET_KEYS.PRIMARY_POOL

export const CREDIT_BUCKET_REALMS = {
  POINTS: 'realm-001',
  ADMIN: 'admin',
} as const
