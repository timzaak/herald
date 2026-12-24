import { describe, it, expect } from 'vitest'
import {
  readProviderProductInfo,
  mapBillingPeriodLabel,
  primaryProductLabel,
  isOneTimeMapping,
  isNonRenewingMapping,
} from '../provider-product-info'
import { m } from '@/paraglide/messages'

// Unit contracts for provider-product-info.ts pure helpers: defensive JSON narrowing,
// snake_case→camelCase mapping, label fallback, period mapping, one-time field rule.

describe('readProviderProductInfo — defensive JSON narrowing', () => {
  it('returns {} for null', () => {
    expect(readProviderProductInfo(null)).toEqual({})
  })

  it.each([undefined, 42, 'string', true])('returns {} for non-object input (%s)', (input) => {
    expect(readProviderProductInfo(input)).toEqual({})
  })

  it('returns {} for an array input (typeof array === "object" but not a record)', () => {
    // Arrays pass the typeof 'object' guard; every pick finds nothing → deep-equal {}.
    expect(readProviderProductInfo([])).toEqual({})
  })

  it('reads known camelCase keys from a well-formed object', () => {
    const info = readProviderProductInfo({
      name: 'Pro',
      description: 'd',
      price: 999,
      currency: 'usd',
      billingType: 'recurring',
      billingPeriod: 'month',
      productMetadata: { tier: 'pro' },
      priceMetadata: { interval: 'month' },
    })

    // Only backend snake_case JSONB keys are read; camelCase-only variants of the
    // snake_case-only keys are NOT read and come back undefined.
    expect(info).toEqual({
      name: 'Pro',
      description: 'd',
      price: 999,
      currency: 'usd',
      billingType: undefined,
      billingPeriod: undefined,
      productMetadata: undefined,
      priceMetadata: undefined,
    })
  })

  it('maps backend snake_case JSONB keys to camelCase TS fields', () => {
    const info = readProviderProductInfo({
      name: 'Pro Plan',
      description: 'Pro tier',
      price: 1000,
      currency: 'usd',
      billing_type: 'one_time',
      billing_period: 'every-month',
      product_metadata: { tier: 'pro' },
      price_metadata: { interval: 'month' },
    })

    expect(info).toEqual({
      name: 'Pro Plan',
      description: 'Pro tier',
      price: 1000,
      currency: 'usd',
      billingType: 'one_time',
      billingPeriod: 'every-month',
      productMetadata: { tier: 'pro' },
      priceMetadata: { interval: 'month' },
    })
  })

  it('maps each snake_case JSONB key to its camelCase TS field individually', () => {
    // Pin each mapping independently so a single-key regression fails precisely.
    const info = readProviderProductInfo({
      product_metadata: { a: 1 },
      price_metadata: { b: 2 },
      billing_type: 'recurring',
      billing_period: 'year',
    })

    expect(info.productMetadata).toEqual({ a: 1 })
    expect(info.priceMetadata).toEqual({ b: 2 })
    expect(info.billingType).toBe('recurring')
    expect(info.billingPeriod).toBe('year')
  })

  it('does not throw on unknown keys or nested garbage', () => {
    const info = readProviderProductInfo({
      name: 'Pro',
      __type: 'surprise',
      nested: { a: { b: null } },
      extra: 1,
    })

    expect(info).toEqual({ name: 'Pro' })
  })

  it('treats a malformed metadata value defensively (returns it as-is, no throw)', () => {
    // The as-T cast is the only coercion: nested shapes are returned verbatim,
    // never validated — downstream consumers must tolerate raw values.
    const asString = readProviderProductInfo({ product_metadata: 'not-an-object' })
    expect(asString.productMetadata).toBe('not-an-object')

    const asNumber = readProviderProductInfo({ product_metadata: 7 })
    expect(asNumber.productMetadata).toBe(7)

    // Null metadata collapses to undefined → deep-equal {}.
    const asNull = readProviderProductInfo({ product_metadata: null })
    expect(asNull).toEqual({})
  })

  it('treats null values on known keys as absent (collapsed to undefined)', () => {
    // pick maps null → undefined, so explicit-null fields drop out of the deep-equal.
    const info = readProviderProductInfo({
      name: null,
      billing_type: null,
      billing_period: null,
      product_metadata: null,
    })

    expect(info).toEqual({})
  })
})

describe('mapBillingPeriodLabel', () => {
  it.each([
    ['every-month', m['billing.billing_period_month']()],
    ['month', m['billing.billing_period_month']()],
    ['every-year', m['billing.billing_period_year']()],
    ['year', m['billing.billing_period_year']()],
  ])('maps %s to the localized label', (input, expected) => {
    expect(mapBillingPeriodLabel(input)).toBe(expected)
  })

  it('returns the raw string for unmapped values', () => {
    expect(mapBillingPeriodLabel('quarterly')).toBe('quarterly')
  })

  it.each([null, undefined, ''])('returns empty string for null/undefined/empty (%s)', (input) => {
    expect(mapBillingPeriodLabel(input)).toBe('')
  })
})

describe('primaryProductLabel', () => {
  it('prefers productName when present', () => {
    expect(primaryProductLabel('Pro Plan', 'prod_1')).toBe('Pro Plan')
  })

  it.each([
    [undefined, 'prod_1'],
    [null, 'prod_1'],
  ] as const)(
    'falls back to externalProductId when name is missing (%s)',
    (name, externalProductId) => {
      expect(primaryProductLabel(name, externalProductId)).toBe('prod_1')
    }
  )

  it('treats an empty-string name as present (no fallback); the page composes `|| placeholder`', () => {
    // Empty-string name is not nullish and does not fall back; the page renders the placeholder itself.
    expect(primaryProductLabel('', 'prod_1')).toBe('')
  })

  it('returns empty string when both are missing', () => {
    expect(primaryProductLabel(undefined, undefined)).toBe('')
  })
})

describe('isOneTimeMapping', () => {
  it('returns true only for one_time', () => {
    expect(isOneTimeMapping('one_time')).toBe(true)
  })

  it.each(['recurring', null, undefined, '', 'subscription'])(
    'returns false for recurring, null, undefined, and unknown values (%s)',
    (input) => {
      expect(isOneTimeMapping(input)).toBe(false)
    }
  )
})

describe('isNonRenewingMapping', () => {
  // Disjoint from isOneTimeMapping: each billing type is exclusive.
  it('returns true only for non_renewing', () => {
    expect(isNonRenewingMapping('non_renewing')).toBe(true)
  })

  it.each(['recurring', 'one_time', null, undefined, '', 'subscription'])(
    'returns false for recurring, one_time, null, undefined, and unknown values (%s)',
    (input) => {
      expect(isNonRenewingMapping(input)).toBe(false)
    }
  )
})
