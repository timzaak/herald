import { m } from '@/paraglide/messages'
import { type PaymentProviderInfo } from '@/lib/api-generated'
import { Card, CardContent } from '@/components/ui/card'
import { Check, Loader2 } from 'lucide-react'
import { formatProviderName } from '@/components/billing/format-provider-name'
import { handleButtonKeyActivation } from '@/components/shared'

interface PaymentMethodSelectorProps {
  availableProviders: PaymentProviderInfo[]
  isLoading?: boolean
  selectedProvider: string | null
  onSelect: (provider: string) => void
  disabled?: boolean
}

export function PaymentMethodSelector({
  availableProviders,
  isLoading = false,
  selectedProvider,
  onSelect,
  disabled = false,
}: PaymentMethodSelectorProps) {
  // The providers list is still resolving — an empty array here means "not
  // loaded yet", not "no providers"; rendering the empty state would be a
  // false dead end.
  if (isLoading) {
    return (
      <div
        className="flex items-center justify-center gap-2 rounded-lg border border-dashed p-8 text-muted-foreground"
        data-testid="payment-method-selector-loading"
      >
        <Loader2 className="h-5 w-5 animate-spin" />
        {m['common.loading']()}
      </div>
    )
  }

  if (availableProviders.length === 0) {
    return (
      <div className="space-y-1 rounded-lg border border-dashed p-8 text-center text-muted-foreground">
        <p>{m['points.payment_no_providers']()}</p>
        <p className="text-sm">{m['points.payment_no_providers_hint']()}</p>
      </div>
    )
  }

  return (
    <div data-testid="payment-method-selector" className="grid grid-cols-1 gap-4 md:grid-cols-3">
      {availableProviders.map((provider) => {
        const isSelected = selectedProvider === provider.platform
        // All listed providers are configured; no per-provider enable flag exists.
        const isAvailable = true

        return (
          <Card
            key={provider.platform}
            className={`cursor-pointer transition-all ${
              isSelected
                ? 'border-primary ring-2 ring-primary'
                : 'border-muted-foreground/25 hover:border-muted-foreground/50'
            } ${!isAvailable || disabled ? 'opacity-50 pointer-events-none' : ''}`}
            role="button"
            aria-pressed={isSelected}
            aria-disabled={!isAvailable || disabled}
            tabIndex={!isAvailable || disabled ? -1 : 0}
            onKeyDown={handleButtonKeyActivation(() => onSelect(provider.platform), {
              enabled: isAvailable && !disabled,
              ignoreNestedInteractive: true,
            })}
            onClick={() => isAvailable && !disabled && onSelect(provider.platform)}
            data-testid={`payment-method-button-${provider.platform}`}
            data-selected={isSelected ? true : undefined}
          >
            <CardContent className="p-4">
              <div
                className="flex w-full items-center justify-between"
                data-testid={`payment-method-select-${provider.platform}`}
              >
                <div className="flex items-center gap-3">
                  <div className="flex h-10 w-10 items-center justify-center rounded-full bg-muted">
                    <span className="text-lg font-bold">
                      {formatProviderName(provider.platform).charAt(0)}
                    </span>
                  </div>
                  <div className="text-left">
                    <div className="font-medium">{formatProviderName(provider.platform)}</div>
                    {!isAvailable && (
                      <div className="text-xs text-muted-foreground">
                        {m['points.payment_unavailable']()}
                      </div>
                    )}
                  </div>
                </div>
                {isSelected && (
                  <div className="flex h-6 w-6 items-center justify-center rounded-full bg-primary">
                    <Check
                      className="h-4 w-4 text-primary-foreground"
                      data-testid={`payment-method-selected-${provider.platform}`}
                    />
                  </div>
                )}
              </div>
            </CardContent>
          </Card>
        )
      })}
    </div>
  )
}
