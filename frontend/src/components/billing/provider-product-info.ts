import { m } from '@/paraglide/messages'

// Companion type for the `provider_product_info` JSONB. The generated OpenAPI
// client types it as `unknown`; this file is the single snake_case→camelCase
// narrowing point and does not touch generated files.
export interface ProviderProductInfo {
  name?: string | null
  description?: string | null
  /** Integer cents (Stripe `unit_amount` / Creem price); display divides by 100. */
  price?: number | null
  currency?: string | null
  billingType?: string | null
  billingPeriod?: string | null
  productMetadata?: Record<string, string> | null
  priceMetadata?: Record<string, string> | null
}

/** Single narrowing point from the generated `unknown` JSONB; do not re-narrow `unknown` elsewhere. */
export function readProviderProductInfo(raw: unknown): ProviderProductInfo {
  if (raw === null || typeof raw !== 'object') {
    return {}
  }
  const r = raw as Record<string, unknown>
  const pick = <T>(key: string): T | undefined => {
    const v = r[key]
    // null means absent — surfaced as undefined; the type keeps null for raw-JSON readers.
    return v === null ? undefined : (v as T | undefined)
  }
  return {
    name: pick<string>('name'),
    description: pick<string>('description'),
    price: pick<number>('price'),
    currency: pick<string>('currency'),
    billingType: pick<string>('billing_type'),
    billingPeriod: pick<string>('billing_period'),
    productMetadata: pick<Record<string, string>>('product_metadata'),
    priceMetadata: pick<Record<string, string>>('price_metadata'),
  }
}

export function primaryProductLabel(
  productName?: string | null,
  externalProductId?: string | null
): string {
  return productName ?? externalProductId ?? ''
}

export function isOneTimeMapping(billingType?: string | null): boolean {
  return billingType === 'one_time'
}

export function isNonRenewingMapping(billingType?: string | null): boolean {
  return billingType === 'non_renewing'
}

export interface PointRuleTriggerOption {
  value: string
  label: string
}

/** Localized trigger label; must run at render time (not module scope) to honor the active locale. */
export function pointRuleTriggerLabel(value: string): string {
  switch (value) {
    case 'topup':
      return m['points.rule_editor_trigger_topup']()
    case 'subscription_initial':
      return m['points.rule_editor_trigger_subscription_initial']()
    case 'subscription_renewal':
      return m['points.rule_editor_trigger_subscription_renewal']()
    case 'subscription_upgrade':
      return m['points.rule_editor_trigger_subscription_upgrade']()
    case 'registration':
      return m['points.rule_editor_trigger_registration']()
    case 'free_periodic_grant':
      return m['points.rule_editor_trigger_free_periodic_grant']()
    default:
      return value
  }
}

const TOPUP_POINT_RULE_TRIGGERS = ['topup']
const NON_RENEWING_POINT_RULE_TRIGGERS = ['subscription_initial']
const SUBSCRIPTION_POINT_RULE_TRIGGERS = [
  'subscription_initial',
  'subscription_renewal',
  'subscription_upgrade',
]

export function pointRuleTriggersForBillingType(
  billingType?: string | null
): PointRuleTriggerOption[] {
  const values = isOneTimeMapping(billingType)
    ? TOPUP_POINT_RULE_TRIGGERS
    : isNonRenewingMapping(billingType)
      ? NON_RENEWING_POINT_RULE_TRIGGERS
      : SUBSCRIPTION_POINT_RULE_TRIGGERS
  return values.map((value) => ({ value, label: pointRuleTriggerLabel(value) }))
}

// Providers emit aliases for the same period (Stripe 'month', Creem 'monthly', webhooks 'every-month').
const MONTHLY_PERIODS = new Set(['month', 'monthly', 'every-month'])
const YEARLY_PERIODS = new Set(['year', 'yearly', 'every-year'])

export function normalizeBillingPeriod(period: string | null | undefined): 'month' | 'year' | null {
  if (!period) return null
  if (MONTHLY_PERIODS.has(period)) return 'month'
  if (YEARLY_PERIODS.has(period)) return 'year'
  return null
}

export function mapBillingPeriodLabel(period: string | null | undefined): string {
  switch (normalizeBillingPeriod(period)) {
    case 'month':
      return m['billing.billing_period_month']()
    case 'year':
      return m['billing.billing_period_year']()
    default:
      return period ?? ''
  }
}
