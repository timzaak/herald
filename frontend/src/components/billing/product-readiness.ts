import type { EntitlementMappingResponse } from '@/lib/api-generated'
import {
  PAYMENT_PROVIDERS,
  providerAllowsRecurringBilling,
  providerRequiresManualPrice,
} from '@/lib/billing-constants'
import { isValidCurrencyCode } from '@/lib/currency-utils'
import { m } from '@/paraglide/messages'
import { readProviderProductInfo } from './provider-product-info'

// A configured provider is not proof of a successful charge.
export function productIssues(
  price: EntitlementMappingResponse,
  providers?: ReadonlySet<string>
): string[] {
  const issues: string[] = []
  const provider = price.paymentProvider
  if (providers && !providers.has(provider)) issues.push(m['billing.catalog_missing_provider']())
  if (!price.billingType) issues.push(m['billing.catalog_missing_type']())
  if (price.billingType === 'recurring') {
    if (!providerAllowsRecurringBilling(provider))
      issues.push(m['billing.catalog_recurring_invalid']())
    if (!price.billingPeriod) issues.push(m['billing.catalog_missing_period']())
  }
  if (
    price.billingType === 'non_renewing' &&
    (!Number.isInteger(price.serviceDurationDays) || (price.serviceDurationDays ?? 0) < 1)
  ) {
    issues.push(m['billing.catalog_missing_duration']())
  }
  const info = readProviderProductInfo(price.providerProductInfo)
  const validPrice =
    Number.isSafeInteger(info.price) &&
    typeof info.currency === 'string' &&
    isValidCurrencyCode(info.currency.toUpperCase())
  if (provider === PAYMENT_PROVIDERS.STRIPE && (!validPrice || (info.price ?? -1) < 0))
    issues.push(m['billing.catalog_stripe_price']())
  if (providerRequiresManualPrice(provider) && (!validPrice || (info.price ?? 0) < 1))
    issues.push(m['billing.catalog_manual_price']())
  return issues
}
