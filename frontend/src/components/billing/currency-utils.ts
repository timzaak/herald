import type { PurchaseOptionView } from '@/lib/api-generated'
import { m } from '@/paraglide/messages'
import { normalizeCurrencyCode } from '@/lib/currency-utils'
import { isNonRenewingMapping, normalizeBillingPeriod } from './provider-product-info'

// Stripe-synced rows carry lowercase currency codes ("usd"); grouping keys normalize to uppercase.

export function billingTerms(
  option: Pick<PurchaseOptionView, 'billingType' | 'billingPeriod'>
): string {
  if (isNonRenewingMapping(option.billingType)) return m['purchase.non_renewing']()
  if (option.billingType !== 'recurring') return m['purchase.once']()
  switch (normalizeBillingPeriod(option.billingPeriod)) {
    case 'month':
      return m['purchase.monthly']()
    case 'year':
      return m['purchase.yearly']()
    default:
      return m['purchase.recurring']()
  }
}

/** A single currency slice of one entitlement's price rows. */
export interface CurrencyOptionGroup {
  /** Uppercase currency code; `''` groups rows that carry no currency. */
  currency: string
  options: PurchaseOptionView[]
}

/** One entitlement's rows plus its currency slices. */
export interface EntitlementOptionGroup {
  entitlementKey: string
  displayName: string
  options: PurchaseOptionView[]
  currencyGroups: CurrencyOptionGroup[]
  currencies: string[]
}

export function groupByCurrency(options: PurchaseOptionView[]): CurrencyOptionGroup[] {
  const groups = new Map<string, PurchaseOptionView[]>()
  for (const option of options) {
    const key = normalizeCurrencyCode(option.currency)
    const bucket = groups.get(key)
    if (bucket) {
      bucket.push(option)
    } else {
      groups.set(key, [option])
    }
  }
  return [...groups.entries()].map(([currency, groupOptions]) => ({
    currency,
    options: groupOptions,
  }))
}

export function groupByEntitlement(options: PurchaseOptionView[]): EntitlementOptionGroup[] {
  const byKey = new Map<string, PurchaseOptionView[]>()
  for (const option of options) {
    const bucket = byKey.get(option.entitlementKey)
    if (bucket) {
      bucket.push(option)
    } else {
      byKey.set(option.entitlementKey, [option])
    }
  }
  return [...byKey.entries()].map(([entitlementKey, groupOptions]) => {
    const currencyGroups = groupByCurrency(groupOptions)
    return {
      entitlementKey,
      displayName: groupOptions.find((o) => o.displayName)?.displayName ?? entitlementKey,
      options: groupOptions,
      currencyGroups,
      currencies: currencyGroups.map((g) => g.currency).filter((c) => c !== ''),
    }
  })
}

export function isCurrencySwitchable(group: EntitlementOptionGroup): boolean {
  const allStripe = group.options.every((o) => o.paymentProvider === 'stripe')
  return allStripe && group.currencies.length >= 2
}
