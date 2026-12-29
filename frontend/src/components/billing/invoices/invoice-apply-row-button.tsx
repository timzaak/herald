import { FileText } from 'lucide-react'
import { useQuery } from '@tanstack/react-query'
import { Button } from '@/components/ui/button'
import { invoiceApplyEligibilityQueryOptions } from '@/data/invoice-query-options'
import { getProviderLabel } from '@/lib/invoice-utils'
import { m } from '@/paraglide/messages'

type ReferenceType = 'payment_attempt' | 'subscription'

interface InvoiceApplyRowButtonProps {
  realmId: string
  referenceType: ReferenceType
  referenceId: string
  /** Called only when eligible for a manual invoice (route manual_fallback, canApply true). */
  onApply: () => void
  label?: string
  srLabel?: string
  variant?: 'ghost' | 'outline'
  testIdPrefix: string
}

/**
 * Reflects the apply-eligibility verdict before submit; callers gate rendering
 * on realm-level `invoicesVisible` so the per-row query stays off otherwise.
 */
export function InvoiceApplyRowButton({
  realmId,
  referenceType,
  referenceId,
  onApply,
  label,
  srLabel,
  variant = 'ghost',
  testIdPrefix,
}: InvoiceApplyRowButtonProps) {
  const { data: eligibility, isLoading: eligibilityLoading } = useQuery(
    invoiceApplyEligibilityQueryOptions(realmId, referenceType, referenceId)
  )

  const route = eligibility?.route
  const disabled = !eligibility || !(route === 'manual_fallback' && eligibility.canApply === true)

  let disabledReason: string | undefined
  if (eligibility && disabled) {
    if (route === 'external_provider') {
      disabledReason = m['billing.invoice_apply_managed_external']({
        provider: getProviderLabel(eligibility.provider ?? ''),
      })
    } else {
      // `disabled` route: prefer backend reason, fall back to contact-admin.
      disabledReason = eligibility.reason ?? m['billing.invoice_apply_disabled_contact_admin']()
    }
  }

  return (
    <div className="flex flex-col items-start gap-0.5">
      <Button
        type="button"
        variant={variant}
        size="sm"
        disabled={disabled}
        loading={eligibilityLoading}
        onClick={onApply}
        data-testid={testIdPrefix}
      >
        <FileText className={variant === 'ghost' ? 'h-4 w-4' : 'mr-2 h-4 w-4'} />
        {label}
        {srLabel && <span className="sr-only">{srLabel}</span>}
      </Button>
      {disabledReason && (
        <span className="text-xs text-muted-foreground" data-testid={`${testIdPrefix}-reason`}>
          {disabledReason}
        </span>
      )}
    </div>
  )
}
