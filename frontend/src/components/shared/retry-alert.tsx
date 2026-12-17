import type { ComponentProps, ReactNode } from 'react'
import { Button } from '@/components/ui/button'
import { m } from '@/paraglide/messages'

interface RetryAlertProps {
  /** Localized failure message; pages with dual outcomes pass the chosen one. */
  message: ReactNode
  onRetry: () => void
  variant?: ComponentProps<typeof Button>['variant']
  className?: string
}

/**
 * Shared query-failure block: an alert-role message plus a retry button
 * wired to the failed query's refetch. Gated data pages must not re-inline
 * this markup.
 */
export function RetryAlert({
  message,
  onRetry,
  variant = 'default',
  className = 'space-y-3 text-center',
}: RetryAlertProps) {
  return (
    <div role="alert" className={className}>
      <p>{message}</p>
      <Button variant={variant} onClick={onRetry}>
        {m['common.retry']()}
      </Button>
    </div>
  )
}
