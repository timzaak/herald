import { useMemo, useState } from 'react'
import { Link } from '@tanstack/react-router'
import { useQuery } from '@tanstack/react-query'
import { Button } from '@/components/ui/button'
import { PointsBalanceCard } from './PointsBalanceCard'
import { PointsUsageDashboard } from './PointsUsageDashboard'
import { TransactionHistoryTable } from './TransactionHistoryTable'
import { TransactionFilters } from './TransactionFilters'
import { deriveUserPointsView } from './user-points-view'
import {
  userPointsWalletsQueryOptions,
  userPointsTransactionsQueryOptions,
  userFeatureAvailabilityQueryOptions,
} from '@/data/query-options'
import { DEFAULT_PAGE_SIZE } from '@/lib/constants'
import { canBrowseProducts } from '@/lib/points-entry'
import { RetryAlert } from '@/components/shared'
import type { TransactionFilters as TransactionFiltersType } from '@/lib/schemas/points-forms'
import { m } from '@/paraglide/messages'

interface UserPointsPageProps {
  realmId: string
  userId: string
  bucketId?: string
  onBucketIdChange?: (bucketId: string | undefined) => void
}

const MAX_VISIBLE_TRANSACTIONS = 1000

export function UserPointsPage({
  realmId,
  userId,
  bucketId,
  onBucketIdChange,
}: UserPointsPageProps) {
  // TODO: migrate pagination and type/date filters to URL search params via /$realmId/user/points for shareability.
  // loadedPages counts expanded "Load More" windows; the server returns one growing page, never accumulated pages.
  const [loadedPages, setLoadedPages] = useState(1)
  // bucketId is URL-synced and merged in below, so shared links reflect immediately.
  const [transactionFilters, setTransactionFilters] = useState<TransactionFiltersType>({})

  const {
    data: walletsData,
    isLoading: walletsLoading,
    isError: walletsError,
    refetch: refetchWallets,
  } = useQuery(userPointsWalletsQueryOptions)

  const { data: features } = useQuery(userFeatureAvailabilityQueryOptions)
  // Purchase entry is independent of wallet existence (cold start): fulfillment of the
  // first purchase creates the wallet in the same transaction.
  const purchaseVisible = features?.user?.purchaseVisible === true
  // Shared predicate (purchase OR subscription visibility) — matches the
  // purchase-points route guard so entry CTAs never drift from what's reachable.
  const canPurchase = canBrowseProducts(features?.user)
  const hasWallet = features?.user?.hasWallet === true

  // The admin-only credit-buckets endpoint 403s for regular users, so bucket names
  // are resolved from the user's own wallets response.
  const bucketOptions = useMemo(() => {
    return (walletsData?.items ?? [])
      .filter((w): w is typeof w => Boolean(w.bucketId) && Boolean(w.name))
      .map((w) => ({
        id: w.bucketId as string,
        name: w.name as string,
        // enabled is boolean | null; a wallet row only exists for a bucket the user holds, so null means enabled.
        enabled: w.enabled ?? true,
      }))
  }, [walletsData?.items])

  const effectiveFilters: TransactionFiltersType = {
    ...transactionFilters,
    bucketId,
  }

  const requestedPageSize = Math.min(loadedPages * DEFAULT_PAGE_SIZE, MAX_VISIBLE_TRANSACTIONS)
  const {
    data: transactionsData,
    isLoading: transactionsLoading,
    isError: transactionsError,
    refetch: refetchTransactions,
  } = useQuery(
    userPointsTransactionsQueryOptions({
      page: 1,
      pageSize: requestedPageSize,
      ...effectiveFilters,
    })
  )

  const { showTotalBar, cards, crossBucketTotal } = deriveUserPointsView(
    walletsData?.items ?? [],
    userId
  )

  const transactions = transactionsData?.transactions ?? []
  // Keeps the transaction card mounted on empty filtered results so the empty state + Clear stay reachable.
  const hasActiveFilters = Boolean(
    effectiveFilters.transactionType ||
    effectiveFilters.startTime ||
    effectiveFilters.endTime ||
    effectiveFilters.clientAppId ||
    effectiveFilters.bucketId
  )
  const reachedLimit = transactions.length >= MAX_VISIBLE_TRANSACTIONS
  const canLoadMore =
    !transactionsLoading && transactions.length >= requestedPageSize && !reachedLimit

  function handleFiltersChange(filters: TransactionFiltersType) {
    const ephemeral: TransactionFiltersType = {
      transactionType: filters.transactionType,
      startTime: filters.startTime,
      endTime: filters.endTime,
      clientAppId: filters.clientAppId,
    }
    setTransactionFilters(ephemeral)
    setLoadedPages(1)
    onBucketIdChange?.(filters.bucketId)
  }

  function handleFiltersClear() {
    setTransactionFilters({})
    setLoadedPages(1)
    onBucketIdChange?.(undefined)
  }

  return (
    <div className="space-y-6" data-testid="user-points-page">
      <div className="flex items-center justify-between">
        <h1 className="text-xl font-semibold">{m['points.user_points_page_title']()}</h1>
      </div>

      {purchaseVisible && (
        <div
          className="flex flex-col items-start justify-between gap-4 sm:flex-row sm:items-center"
          data-testid="points-purchase-inline-block"
        >
          <div className="text-sm font-medium">{m['points.purchase_points_cta']()}</div>
          {/* TODO: quick-pack chips deep-linking with a preselected price, pending preselect interaction design. */}
          <Button asChild size="sm" data-testid="points-purchase-cta">
            <Link to="/$realmId/user/purchase-points" params={{ realmId }}>
              {m['points.purchase_points_cta']()}
            </Link>
          </Button>
        </div>
      )}

      {showTotalBar && (
        <div
          className="flex items-center justify-between border-t border-border py-4"
          data-testid="user-points-cross-bucket-total"
        >
          <span className="text-sm text-muted-foreground">{m['points.cross_bucket_total']()}</span>
          <span className="text-2xl font-bold">{crossBucketTotal.toLocaleString()}</span>
        </div>
      )}

      {walletsLoading ? (
        <div className="space-y-4">
          <PointsUsageDashboard
            card={{
              bucketId: '',
              name: null,
              enabled: null,
              bucketTotal: 0,
              balancesByType: {
                subscription: 0,
                topup: 0,
                registration: 0,
                freePeriodic: 0,
                granted: 0,
              },
              quotaWindows: undefined,
              spendableFromQuota: undefined,
              spendableFromPool: undefined,
              expiresAt: null,
            }}
            loading
          />
          <PointsBalanceCard
            card={{
              bucketId: '',
              name: null,
              enabled: null,
              bucketTotal: 0,
              balancesByType: {
                subscription: 0,
                topup: 0,
                registration: 0,
                freePeriodic: 0,
                granted: 0,
              },
              quotaWindows: undefined,
              spendableFromQuota: undefined,
              spendableFromPool: undefined,
              expiresAt: null,
            }}
            loading
          />
        </div>
      ) : walletsError ? (
        <RetryAlert message={m['points.wallets_load_failed']()} onRetry={() => refetchWallets()} />
      ) : cards.length === 0 ? (
        !hasWallet && (
          <div className="space-y-3" data-testid="user-points-empty-wallet">
            <p className="text-sm text-muted-foreground">{m['points.no_wallet_yet']()}</p>
            {canPurchase && (
              <Button asChild size="sm">
                <Link to="/$realmId/user/purchase-points" params={{ realmId }}>
                  {m['points.purchase_points_cta']()}
                </Link>
              </Button>
            )}
          </div>
        )
      ) : (
        <div className="space-y-4">
          {cards.map((card) => (
            <div key={card.bucketId || 'unnamed'} className="space-y-4">
              <PointsUsageDashboard card={card} />
              <PointsBalanceCard card={card} />
            </div>
          ))}
        </div>
      )}

      {/* Hide the transaction history card only for a genuinely-empty user:
          no transactions, not loading, AND no active filters. When a filter
          returns 0 results, keep the card visible so the empty-state
          (no-transactions) shows and the Clear button stays reachable —
          otherwise the user would be unable to recover from a 0-result filter. */}
      {!transactionsLoading && transactions.length === 0 && !hasActiveFilters ? null : (
        <section data-testid="user-points-transaction-history">
          <h2 className="text-base font-semibold">
            {m['points.user_points_transaction_history']()}
          </h2>
          <div className="mt-4 space-y-4 border-t border-border pt-4">
            <TransactionFilters
              filters={effectiveFilters}
              onChange={handleFiltersChange}
              onClear={handleFiltersClear}
              buckets={bucketOptions}
              admin={false}
              loading={transactionsLoading}
            />
            {transactionsError ? (
              <RetryAlert
                message={m['points.transactions_load_failed']()}
                onRetry={() => refetchTransactions()}
              />
            ) : (
              <TransactionHistoryTable
                transactions={transactions}
                loading={transactionsLoading && loadedPages === 1}
                filters={effectiveFilters}
                buckets={bucketOptions}
                admin={false}
              />
            )}
            {reachedLimit && (
              <p className="text-center text-sm text-muted-foreground">
                {m['points.transaction_load_limit_reached']({
                  count: MAX_VISIBLE_TRANSACTIONS.toLocaleString(),
                })}
              </p>
            )}
            {canLoadMore && (
              <div className="flex justify-center">
                <Button
                  variant="outline"
                  onClick={() => setLoadedPages((pages) => pages + 1)}
                  disabled={transactionsLoading}
                  data-testid="transaction-load-more"
                >
                  {m['points.transaction_load_more']()}
                </Button>
              </div>
            )}
          </div>
        </section>
      )}
    </div>
  )
}
