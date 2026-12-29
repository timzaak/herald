import { m } from '@/paraglide/messages'
import { memo, useMemo, type ReactNode } from 'react'
import { format } from 'date-fns'
import { ChevronRight, Calendar, Coins, CreditCard, AlertCircle } from 'lucide-react'
import { Button } from '@/components/ui/button'
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from '@/components/ui/table'
import { Badge } from '@/components/ui/badge'
import { Skeleton } from '@/components/ui/skeleton'
import type { PurchaseHistoryItem } from '@/lib/api-generated'
import { formatProviderName } from '@/components/billing/format-provider-name'
import {
  formatInvoiceAmount,
  getPaymentStatusBadgeVariant,
  getPaymentStatusLabel,
} from '@/lib/invoice-utils'
import { InvoiceApplyRowButton } from '@/components/billing/invoices/invoice-apply-row-button'
import { getErrorMessage } from '@/lib/error-utils'

interface PurchaseHistoryListProps {
  purchases: PurchaseHistoryItem[]
  isLoading: boolean
  error?: unknown
  onRetry?: () => void
  onDetailsClick: (attemptId: string) => void
  // Row Invoice button: hidden for Stripe purchases (webhook-pushed invoices;
  // applied via "My Invoices"), per-row eligibility via the apply-eligibility API.
  realmId?: string
  onApplyInvoice?: (attemptId: string) => void
  emptyAction?: ReactNode
}

interface HistoryTableRowProps {
  realmId?: string
  purchase: PurchaseHistoryItem
  onDetailsClick: (attemptId: string) => void
  onApplyInvoice?: (attemptId: string) => void
}

const HistoryTableRow = memo(
  ({ realmId, purchase, onDetailsClick, onApplyInvoice }: HistoryTableRowProps) => {
    const timestamp = useMemo(() => {
      try {
        return format(new Date(purchase.createdAt), 'PPp')
      } catch {
        return purchase.createdAt
      }
    }, [purchase.createdAt])

    return (
      <TableRow data-testid={`purchase-history-item-${purchase.attemptId}`}>
        <TableCell className="hidden whitespace-nowrap font-medium md:table-cell">
          {timestamp}
        </TableCell>
        <TableCell>
          <div className="max-w-[140px] truncate md:max-w-none md:whitespace-normal">
            {purchase.productName ?? (
              <span className="text-sm text-muted-foreground">
                {m['points.purchase_history_unknown_product']()}
              </span>
            )}
          </div>
          <div className="text-xs text-muted-foreground md:hidden">{timestamp}</div>
          <div className="text-xs md:hidden">{getPaymentStatusLabel(purchase.status)}</div>
        </TableCell>
        <TableCell className="hidden md:table-cell">
          {purchase.points != null ? (
            <div className="flex items-center gap-2">
              <Coins className="h-4 w-4 text-primary" />
              <span className="font-medium">{purchase.points.toLocaleString()}</span>
            </div>
          ) : (
            <span className="text-sm text-muted-foreground">--</span>
          )}
        </TableCell>
        <TableCell className="font-medium tabular-nums">
          <div className="text-sm">{formatInvoiceAmount(purchase.amount, purchase.currency)}</div>
        </TableCell>
        <TableCell className="hidden md:table-cell">
          <div className="flex items-center gap-2">
            <CreditCard className="h-4 w-4 text-muted-foreground" />
            <span className="text-sm">{formatProviderName(purchase.paymentProvider)}</span>
          </div>
        </TableCell>
        <TableCell className="hidden md:table-cell">
          <Badge variant={getPaymentStatusBadgeVariant(purchase.status)} className="text-xs">
            {getPaymentStatusLabel(purchase.status)}
          </Badge>
        </TableCell>
        <TableCell className="whitespace-nowrap text-right">
          <div className="flex justify-end gap-1">
            {onApplyInvoice && realmId && purchase.paymentProvider !== 'stripe' && (
              <InvoiceApplyRowButton
                realmId={realmId}
                referenceType="payment_attempt"
                referenceId={purchase.attemptId}
                onApply={() => onApplyInvoice(purchase.attemptId)}
                srLabel={m['points.purchase_history_invoice_sr']()}
                variant="ghost"
                testIdPrefix={`purchase-history-invoice-button-${purchase.attemptId}`}
              />
            )}
            <Button
              variant="ghost"
              size="sm"
              onClick={() => onDetailsClick(purchase.attemptId)}
              data-testid={`purchase-history-details-button-${purchase.attemptId}`}
            >
              <ChevronRight className="h-4 w-4" />
              <span className="sr-only">{m['points.purchase_history_details_sr']()}</span>
            </Button>
          </div>
        </TableCell>
      </TableRow>
    )
  }
)

HistoryTableRow.displayName = 'HistoryTableRow'

export function PurchaseHistoryList({
  purchases,
  isLoading,
  error,
  onRetry,
  onDetailsClick,
  realmId,
  onApplyInvoice,
  emptyAction,
}: PurchaseHistoryListProps) {
  if (isLoading) {
    return (
      <div data-testid="purchase-history-loading" className="space-y-4">
        {[...Array(5)].map((_, i) => (
          <div key={i} className="flex items-center space-x-4">
            <Skeleton className="h-12 w-full" />
          </div>
        ))}
      </div>
    )
  }

  if (error) {
    return (
      <div
        data-testid="purchase-history-error"
        className="flex flex-col items-center justify-center py-12 text-center"
      >
        <AlertCircle className="mb-4 h-12 w-12 text-destructive" />
        <h3 className="text-lg font-semibold">{m['points.purchase_history_error_title']()}</h3>
        <p className="text-sm text-muted-foreground">{getErrorMessage(error)}</p>
        {onRetry && (
          <Button className="mt-4" onClick={onRetry}>
            {m['common.retry']()}
          </Button>
        )}
      </div>
    )
  }

  if (!purchases || purchases.length === 0) {
    return (
      <div
        data-testid="purchase-history-empty"
        className="flex flex-col items-center justify-center py-12 text-center"
      >
        <Calendar className="mb-4 h-12 w-12 text-muted-foreground" />
        <h3 className="text-lg font-semibold">{m['points.purchase_history_empty_title']()}</h3>
        <p className="text-sm text-muted-foreground">
          {m['points.purchase_history_empty_description']()}
        </p>
        {emptyAction}
      </div>
    )
  }

  return (
    <div data-testid="purchase-history-list" className="rounded-md border">
      <Table>
        <TableHeader>
          <TableRow>
            <TableHead className="hidden md:table-cell">
              {m['points.purchase_history_date']()}
            </TableHead>
            <TableHead>{m['points.purchase_history_product']()}</TableHead>
            <TableHead className="hidden md:table-cell">
              {m['points.purchase_history_points']()}
            </TableHead>
            <TableHead>{m['points.purchase_history_amount']()}</TableHead>
            <TableHead className="hidden md:table-cell">
              {m['points.purchase_history_provider']()}
            </TableHead>
            <TableHead className="hidden md:table-cell">
              {m['points.purchase_history_status']()}
            </TableHead>
            <TableHead className="text-right">{m['points.purchase_history_actions']()}</TableHead>
          </TableRow>
        </TableHeader>
        <TableBody>
          {purchases.map((purchase) => (
            <HistoryTableRow
              key={purchase.attemptId}
              realmId={realmId}
              purchase={purchase}
              onDetailsClick={onDetailsClick}
              onApplyInvoice={onApplyInvoice}
            />
          ))}
        </TableBody>
      </Table>
    </div>
  )
}
