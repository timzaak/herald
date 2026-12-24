import { useState } from 'react'
import { formatProviderName } from './format-provider-name'
import { Badge } from '@/components/ui/badge'
import { Card, CardContent } from '@/components/ui/card'
import { Check } from 'lucide-react'
import type { PurchaseOptionView } from '@/lib/api-generated'
import { m } from '@/paraglide/messages'
import { formatInvoiceAmount } from '@/lib/invoice-utils'
import { deriveSharedKeyColor } from '@/components/billing/shared-key-color'
import {
  billingTerms,
  isCurrencySwitchable,
  type EntitlementOptionGroup,
} from '@/components/billing/currency-utils'

// `grantsRole` is only true for one_time+role mappings, so already-owned gating needs no billing_type check.
// eslint-disable-next-line react-refresh/only-export-components -- exported for unit testing
export function disabledReason(
  option: PurchaseOptionView
): { key: 'purchase.not_enabled_reason' | 'purchase.already_owned_reason' } | null {
  if (!option.enabled || !option.paymentProvider) {
    return { key: 'purchase.not_enabled_reason' }
  }
  if (option.grantsRole && option.alreadyOwned) {
    return { key: 'purchase.already_owned_reason' }
  }
  return null
}

export function PriceCard({
  option,
  isSelected,
  onSelect,
}: {
  option: PurchaseOptionView
  isSelected: boolean
  onSelect: () => void
}) {
  const reason = disabledReason(option)
  const activeRules = option.pointRules.filter((rule) => rule.enabled !== false)
  const isDisabled = reason !== null
  const color = deriveSharedKeyColor(option.entitlementKey)
  // Falls back to mappingId for price-less providers (Creem) so the testid stays stable.
  const priceId = option.externalPriceId ?? option.mappingId

  return (
    <Card
      className={`cursor-pointer transition-all ${
        isSelected
          ? 'border-primary ring-2 ring-primary'
          : 'border-muted-foreground/25 hover:border-muted-foreground/50'
      } ${isDisabled ? 'opacity-60' : ''}`}
      role="button"
      aria-pressed={isSelected}
      aria-disabled={isDisabled}
      tabIndex={isDisabled ? -1 : 0}
      onKeyDown={(event) => {
        if (!isDisabled && (event.key === 'Enter' || event.key === ' ')) {
          event.preventDefault()
          onSelect()
        }
      }}
      onClick={isDisabled ? undefined : onSelect}
      data-testid={`purchase-price-card-${priceId}`}
    >
      <CardContent className="p-4">
        <div className="flex w-full items-start justify-between gap-3">
          <div className="flex-1 space-y-1">
            <div className="flex items-center gap-2">
              <span
                className="inline-block h-3 w-3 rounded-full"
                style={
                  color.hue !== 0 ? { backgroundColor: `hsl(${color.hue} 70% 50%)` } : undefined
                }
                aria-hidden
              />
              <div className="font-medium">{option.displayName || option.entitlementKey}</div>
            </div>
            <Badge variant="secondary" data-testid={`price-card-billing-type-${priceId}`}>
              {billingTerms(option)}
            </Badge>
            {activeRules.length > 0 && (
              <div className="space-y-1 text-sm text-muted-foreground">
                {activeRules.map((rule) => (
                  <div
                    key={rule.id}
                    data-testid={`purchase-point-rule-${rule.id}`}
                    className="rounded border px-2 py-1"
                  >
                    <span className="font-mono text-xs">{rule.bucketId}</span>
                    {rule.grantMode === 'fixed' ? (
                      <span>
                        {' '}
                        ·{' '}
                        {m['purchase.points_count']({
                          count: rule.pointsAmount?.toLocaleString() ?? '0',
                        })}
                      </span>
                    ) : (
                      <span>
                        {' '}
                        ·{' '}
                        {(rule.quotaWindows ?? [])
                          .map(
                            (window) =>
                              `${window.limit.toLocaleString()} / ${window.windowSeconds}s`
                          )
                          .join(', ')}
                      </span>
                    )}
                  </div>
                ))}
              </div>
            )}
            {option.amount != null && option.currency ? (
              <div className="text-sm font-medium">
                {formatInvoiceAmount(option.amount, option.currency)}{' '}
                <span className="text-muted-foreground">{option.currency.toUpperCase()}</span>
              </div>
            ) : (
              <div className="text-sm text-muted-foreground">
                {m['points.purchase_price_at_checkout']()}
              </div>
            )}
            {option.paymentProvider && (
              <div className="text-xs text-muted-foreground">
                {formatProviderName(option.paymentProvider)}
              </div>
            )}
            {isDisabled && reason && (
              <div
                className="text-xs text-muted-foreground"
                data-testid={`purchase-price-card-${priceId}-reason`}
              >
                {m[reason.key]()}
              </div>
            )}
          </div>
          {isSelected && (
            <div className="flex h-6 w-6 shrink-0 items-center justify-center rounded-full bg-primary">
              <Check className="h-4 w-4 text-primary-foreground" />
            </div>
          )}
        </div>
      </CardContent>
    </Card>
  )
}

/** Kebab-case slug of an entitlement key, for per-entitlement testids. */
function entitlementSlug(entitlementKey: string): string {
  return entitlementKey.toLowerCase().replace(/[^a-z0-9]+/g, '-')
}

/**
 * Currency switcher only renders for Stripe-priced multi-currency groups; no
 * default currency (single currency is auto-selected as the only choice).
 */
export function CurrencyPurchaseGroup({
  group,
  selectedMappingId,
  onSelect,
  onClearSelection,
}: {
  group: EntitlementOptionGroup
  selectedMappingId: string | null
  onSelect: (mappingId: string) => void
  onClearSelection?: () => void
}) {
  const slug = entitlementSlug(group.entitlementKey)
  const switchable = isCurrencySwitchable(group)

  // Manual pick holds until the picked currency disappears from refreshed options.
  const [manualCurrency, setManualCurrency] = useState<string | null>(null)
  const activeCurrency =
    manualCurrency && group.currencies.includes(manualCurrency)
      ? manualCurrency
      : group.currencies.length === 1
        ? group.currencies[0]
        : null

  const visibleOptions = switchable
    ? (group.currencyGroups.find((g) => g.currency === activeCurrency)?.options ?? [])
    : group.options

  return (
    <div className="space-y-3" data-testid={`purchase-entitlement-${slug}`}>
      {switchable && (
        <div
          className="flex flex-wrap items-center gap-2"
          data-testid={`purchase-currency-switch-${slug}`}
        >
          {group.currencies.map((currency) => (
            <button
              key={currency}
              type="button"
              aria-pressed={currency === activeCurrency}
              onClick={() => {
                if (
                  currency !== activeCurrency &&
                  visibleOptions.some((o) => o.mappingId === selectedMappingId)
                )
                  onClearSelection?.()
                setManualCurrency(currency)
              }}
              data-testid={`purchase-currency-option-${slug}-${currency.toLowerCase()}`}
              className={`rounded-md border px-3 py-1 text-sm font-medium transition-colors ${
                currency === activeCurrency
                  ? 'border-primary bg-primary text-primary-foreground'
                  : 'border-muted-foreground/25 text-muted-foreground hover:border-muted-foreground/50'
              }`}
            >
              {currency}
            </button>
          ))}
          {/* Displayed (base) currency is not a promise of the final charge currency (Stripe Adaptive Pricing). */}
          <span
            className="text-xs text-muted-foreground"
            data-testid={`purchase-adaptive-pricing-note-${slug}`}
          >
            {m['purchase.adaptive_pricing_note']()}
          </span>
        </div>
      )}
      {switchable && activeCurrency === null ? (
        <p
          className="text-sm text-muted-foreground"
          data-testid={`purchase-currency-select-prompt-${slug}`}
        >
          {m['purchase.currency_select_prompt']()}
        </p>
      ) : (
        <div className="grid grid-cols-1 gap-4 md:grid-cols-2 lg:grid-cols-3">
          {visibleOptions.map((option) => (
            <PriceCard
              key={option.mappingId}
              option={option}
              isSelected={selectedMappingId === option.mappingId}
              onSelect={() => onSelect(option.mappingId)}
            />
          ))}
        </div>
      )}
    </div>
  )
}
