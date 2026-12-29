import { useCallback, useEffect, useState } from 'react'
import { purchaseHistorySearchSchema } from '@/lib/schemas/search-params'
import { createFileRoute, Link, useNavigate } from '@tanstack/react-router'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import { Plus } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { ListPagination, PageHeader } from '@/components/shared'
import { PurchaseHistoryList } from '@/components/purchase/purchase-history-list'
import { PurchaseDetailsDialog } from '@/components/purchase/purchase-details-dialog'
import {
  userFeatureAvailabilityQueryOptions,
  purchaseHistoryQueryOptions,
  paymentAttemptStatusQueryOptions,
  invalidatePurchaseCaches,
  requireUserFeature,
} from '@/data/query-options'
import { initializeAuth } from '@/lib/auth-utils'
import { USER_ACCOUNT_CENTER_CLIENT_ID } from '@/lib/constants/auth-constants'
import { canBrowseProducts, canViewPurchases } from '@/lib/points-entry'
import { DEFAULT_PAGE_SIZE } from '@/lib/constants'
import type { PurchaseHistoryItem } from '@/lib/api-generated'
import { m } from '@/paraglide/messages'
import { formatInvoiceAmount, getPaymentStatusLabel } from '@/lib/invoice-utils'
import { usePurchaseFlowStore } from '@/stores/purchase-flow-store'
import { realmPath, useCurrentSearch, useResolvedRealmContext } from '@/lib/realm-routing'

export const Route = createFileRoute('/$realmId/user/subscription-history')({
  beforeLoad: async ({ context, params }) => {
    // Route beforeLoads run ahead of the __root loader, so on a cold reload
    // the feature query below would fire before initializeAuth restores the
    // Bearer token (401 → route error boundary). Idempotent: short-circuits
    // once the realm/client is initialized.
    await initializeAuth(params.realmId, USER_ACCOUNT_CENTER_CLIENT_ID)
    await requireUserFeature(context.queryClient, (f) => canViewPurchases(f.user), {
      to: '/$realmId/user/profile',
      params: { realmId: params.realmId },
    })
  },
  validateSearch: purchaseHistorySearchSchema,
  component: PurchaseRecordsRoute,
})

export function PurchaseRecordsRoute() {
  const realmContext = useResolvedRealmContext()
  const realmId = realmContext.realmId
  const navigate = useNavigate()
  const { attemptId } = useCurrentSearch<{ attemptId?: string }>()
  const queryClient = useQueryClient()
  // History only lists successful payments. Query the referenced attempt separately.
  const tracked = useQuery({
    ...paymentAttemptStatusQueryOptions(realmId, attemptId ?? '', { pollIntervalMs: 10_000 }),
    enabled: !!attemptId,
    staleTime: 0,
  })
  const status = tracked.data?.status
  useEffect(() => {
    if (!status || status === 'Pending' || status === 'RequiresAction') return
    const flow = usePurchaseFlowStore.getState()
    if (flow.realmId === realmId && flow.attemptId === attemptId) flow.clearPurchaseState()
    if (status === 'Succeeded') invalidatePurchaseCaches(queryClient, realmId)
  }, [queryClient, realmId, status, attemptId])
  const [purchaseHistoryPage, setPurchaseHistoryPage] = useState(1)
  const [selectedPurchase, setSelectedPurchase] = useState<PurchaseHistoryItem | null>(null)

  const {
    data: purchaseHistoryData,
    isLoading: purchaseHistoryLoading,
    error,
    refetch,
  } = useQuery(
    purchaseHistoryQueryOptions(realmId, {
      page: purchaseHistoryPage,
      pageSize: DEFAULT_PAGE_SIZE,
    })
  )
  const { data: features } = useQuery(userFeatureAvailabilityQueryOptions)
  const invoicesVisible = features?.user.invoicesVisible === true
  const canPurchasePoints = canBrowseProducts(features?.user)

  const handleDetailsClick = useCallback(
    (attemptId: string) => {
      const purchase = purchaseHistoryData?.items?.find((p) => p.attemptId === attemptId)
      if (purchase) setSelectedPurchase(purchase)
    },
    [purchaseHistoryData?.items]
  )

  const handleApplyInvoice = useCallback(
    (attemptId: string) => {
      navigate({
        to: realmPath(realmContext, '/user/invoices/new'),
        search: {
          paymentAttemptId: attemptId,
          returnTo: realmPath(realmContext, '/user/subscription-history'),
        },
      })
    },
    [realmContext, navigate]
  )

  return (
    <div className="space-y-6" data-testid="purchase-records-page">
      <div className="flex items-center justify-between gap-4">
        <PageHeader title={m['billing.purchase_records_page_title']()} />
        {canPurchasePoints && (
          <Button asChild data-testid="purchase-records-purchase-points-button">
            <Link to={realmPath(realmContext, '/user/purchase-points')}>
              <Plus className="mr-2 h-4 w-4" />
              {m['billing.my_subscriptions_browse_plans']()}
            </Link>
          </Button>
        )}
      </div>

      {attemptId && (
        <section className="space-y-2 rounded-lg border p-4" data-testid="tracked-payment">
          <h2 className="font-semibold">{m['purchase.current']()}</h2>
          <div className="text-sm text-muted-foreground break-all">
            {m['purchase.reference']()} · {attemptId}
          </div>
          <div aria-live="polite">
            {tracked.isError ? (
              <p role="alert">{m['points.purchase_processing_load_failed_description']()}</p>
            ) : tracked.data ? (
              <>
                <p className="font-semibold">
                  {getPaymentStatusLabel(tracked.data.status)} ·{' '}
                  {formatInvoiceAmount(tracked.data.amount, tracked.data.currency)}
                </p>
                {(status === 'Pending' || status === 'RequiresAction') && (
                  <p className="text-sm text-muted-foreground">{m['purchase.check_first']()}</p>
                )}
              </>
            ) : (
              m['common.loading']()
            )}
          </div>
          {(tracked.isError || status === 'Pending' || status === 'RequiresAction') && (
            <Button
              variant="outline"
              disabled={tracked.isFetching}
              onClick={() => tracked.refetch()}
            >
              {m['purchase.refresh']()}
            </Button>
          )}
        </section>
      )}

      <section>
        <h2 className="text-base font-semibold">{m['billing.purchase_records_history_title']()}</h2>
        <div className="mt-4 space-y-4 border-t border-border pt-4">
          <PurchaseHistoryList
            purchases={purchaseHistoryData?.items || []}
            isLoading={purchaseHistoryLoading}
            error={error}
            onRetry={() => refetch()}
            onDetailsClick={handleDetailsClick}
            realmId={invoicesVisible ? realmId : undefined}
            onApplyInvoice={invoicesVisible ? handleApplyInvoice : undefined}
            emptyAction={
              canPurchasePoints ? (
                <Button asChild variant="outline" className="mt-4">
                  <Link to={realmPath(realmContext, '/user/purchase-points')}>
                    {m['billing.my_subscriptions_browse_plans']()}
                  </Link>
                </Button>
              ) : undefined
            }
          />
          {purchaseHistoryData && purchaseHistoryData.total > 0 && (
            <ListPagination
              page={purchaseHistoryPage - 1}
              pageSize={DEFAULT_PAGE_SIZE}
              total={purchaseHistoryData.total}
              onPageChange={(page) => setPurchaseHistoryPage(page + 1)}
              testIdPrefix="purchase-records-pagination"
            />
          )}
        </div>
      </section>

      <PurchaseDetailsDialog
        purchase={selectedPurchase}
        open={selectedPurchase !== null}
        onOpenChange={(open) => {
          if (!open) setSelectedPurchase(null)
        }}
      />
    </div>
  )
}
