import { useState } from 'react'
import { Link } from '@tanstack/react-router'
import { useQuery, useMutation, useQueryClient } from '@tanstack/react-query'
import { Button } from '@/components/ui/button'
import { Badge } from '@/components/ui/badge'
import { Card, CardContent, CardHeader, CardTitle } from '@/components/ui/card'
import { PageHeader } from '@/components/shared/page-header'
import { ConfirmDialog, RetryAlert, ListPagination } from '@/components/shared'
import { formatDate } from '@/lib/date-utils'
import { DEFAULT_PAGE_SIZE } from '@/lib/constants'
import { userSubscriptionsQueryOptions } from '@/data/query-options'
import { cancelMySubscription } from '@/lib/api-generated'
import { formatProviderName } from '@/components/billing/format-provider-name'
import { m } from '@/paraglide/messages'
import { toast } from 'sonner'
import { getErrorMessage } from '@/lib/error-utils'

interface MySubscriptionsPageProps {
  realmId: string
}

/**
 * Self-service cancel action for a single subscription.
 *
 * Provider routing:
 * - stripe / creem: call the provider cancel API; the local status is updated
 *   later by the provider webhook (the success message reflects this).
 * - apple / google: developer-initiated cancel is not supported by the platform
 *   APIs, so only a static hint to manage the subscription in the store is
 *   shown — no cancel button, no API call.
 */
function SubscriptionCancelAction({
  realmId,
  subscriptionId,
  paymentProvider,
  active,
}: {
  realmId: string
  subscriptionId: string
  paymentProvider: string
  active: boolean
}) {
  const queryClient = useQueryClient()
  const [confirmOpen, setConfirmOpen] = useState(false)

  const cancelMutation = useMutation({
    mutationFn: async () => {
      const response = await cancelMySubscription({
        path: { subscriptionId },
        body: { cancelAtPeriodEnd: false },
      })
      if (response.error) throw response.error
      return response.data
    },
    onSuccess: () => {
      toast.success(m['billing.subscription_canceled_success']())
      setConfirmOpen(false)
      // Local status updates via webhook; refetch to pick it up when it lands.
      queryClient.invalidateQueries({ queryKey: ['user-subscriptions', realmId] })
    },
    onError: (error: unknown) => {
      toast.error(m['billing.subscription_cancel_failed']({ message: getErrorMessage(error) }))
    },
  })

  // Apple / Google: no developer cancel API; show only the store hint.
  if (paymentProvider === 'apple' || paymentProvider === 'google') {
    return (
      <p
        className="text-sm text-muted-foreground"
        data-testid={`subscription-manage-hint-${subscriptionId}`}
      >
        {paymentProvider === 'apple'
          ? m['billing.subscription_manage_via_app_store']()
          : m['billing.subscription_manage_via_google_play']()}
      </p>
    )
  }

  // Other/unknown providers: also cannot self-cancel, generic hint.
  if (paymentProvider !== 'stripe' && paymentProvider !== 'creem') {
    return (
      <p className="text-sm text-muted-foreground">
        {m['billing.subscription_cancel_provider_unsupported']()}
      </p>
    )
  }

  if (!active) {
    return null
  }

  return (
    <>
      <Button
        variant="destructive"
        size="sm"
        className="w-full"
        onClick={() => setConfirmOpen(true)}
        disabled={cancelMutation.isPending}
        data-testid={`subscription-cancel-${subscriptionId}`}
      >
        {cancelMutation.isPending
          ? m['billing.subscription_canceling']()
          : m['billing.subscription_cancel_button']()}
      </Button>
      <ConfirmDialog
        open={confirmOpen}
        onOpenChange={setConfirmOpen}
        title={m['billing.subscription_cancel_confirm_title']()}
        description={m['billing.subscription_cancel_confirm_description']()}
        onConfirm={() => {
          cancelMutation.mutateAsync().catch(() => {})
        }}
        confirmLabel={m['billing.subscription_cancel_button']()}
        isPending={cancelMutation.isPending}
      />
    </>
  )
}

export function MySubscriptionsPage({ realmId }: MySubscriptionsPageProps) {
  const [page, setPage] = useState(0)
  const {
    data,
    isLoading,
    isError: failed,
    refetch,
  } = useQuery(userSubscriptionsQueryOptions(realmId, page))
  const subscriptions = data?.items ?? []

  const getStatusBadge = (status: string) => {
    switch (status.toLowerCase()) {
      case 'active':
        return (
          <Badge className="bg-success/10 text-success">
            {m['billing.subscription_status_label_active']()}
          </Badge>
        )
      case 'past_due':
        return (
          <Badge variant="destructive">{m['billing.subscription_status_label_past_due']()}</Badge>
        )
      case 'canceled':
        return (
          <Badge variant="secondary">{m['billing.subscription_status_label_canceled']()}</Badge>
        )
      case 'scheduled_cancel':
        return (
          <Badge className="bg-warning/10 text-warning">
            {m['billing.subscription_status_label_scheduled_cancel']()}
          </Badge>
        )
      default:
        return <Badge variant="outline">{status}</Badge>
    }
  }

  if (isLoading) {
    return (
      <div className="flex items-center justify-center h-64">
        <div className="text-muted-foreground">{m['billing.my_subscriptions_loading']()}</div>
      </div>
    )
  }

  return (
    <div className="space-y-6" data-testid="my-subscriptions-page">
      <PageHeader title={m['billing.my_subscriptions_title']()} />

      {failed && (
        <RetryAlert message={m['billing.subscriptions_load_failed']()} onRetry={() => refetch()} />
      )}
      {failed && !subscriptions.length ? null : subscriptions.length === 0 ? (
        <Card className="border-dashed">
          <CardContent className="flex flex-col items-center justify-center py-12">
            <div className="text-4xl mb-4">📦</div>
            <h3 className="text-lg font-semibold mb-2">
              {m['billing.my_subscriptions_empty_title']()}
            </h3>
            <p className="text-sm text-muted-foreground text-center">
              {m['billing.my_subscriptions_empty_description']()}
            </p>
            <Button asChild className="mt-4" data-testid="my-subscriptions-browse-plans">
              <Link to="/$realmId/user/purchase-points" params={{ realmId }}>
                {m['billing.my_subscriptions_browse_plans']()}
              </Link>
            </Button>
          </CardContent>
        </Card>
      ) : (
        <div className="grid gap-4 md:grid-cols-2 lg:grid-cols-3" data-testid="subscription-list">
          {subscriptions.map((subscription) => (
            <Card key={subscription.id}>
              <CardHeader>
                <div className="flex items-start justify-between">
                  <div>
                    <CardTitle className="text-lg">
                      {subscription.entitlementKey ?? 'Subscription'}
                    </CardTitle>
                  </div>
                  {getStatusBadge(subscription.status)}
                </div>
              </CardHeader>
              <CardContent className="space-y-4">
                <div>
                  <div className="text-sm text-muted-foreground">
                    {m['billing.my_subscriptions_current_period']()}
                  </div>
                  <div className="text-sm font-medium">
                    {subscription.currentPeriodStart && subscription.currentPeriodEnd
                      ? `${formatDate(subscription.currentPeriodStart)} - ${formatDate(subscription.currentPeriodEnd)}`
                      : m['billing.my_subscriptions_not_available']()}
                  </div>
                </div>

                <div>
                  <div className="text-sm text-muted-foreground">
                    {m['billing.subscription_payment_provider']()}
                  </div>
                  <div className="text-2xl font-bold">
                    {formatProviderName(subscription.paymentProvider ?? '')}
                  </div>
                </div>

                {subscription.status.toLowerCase() === 'active' && (
                  <Button
                    asChild
                    variant="secondary"
                    size="sm"
                    className="w-full"
                    data-testid={`subscription-change-plan-${subscription.id}`}
                  >
                    <Link to="/$realmId/user/purchase-points" params={{ realmId }}>
                      {m['billing.my_subscriptions_change_plan']()}
                    </Link>
                  </Button>
                )}

                <SubscriptionCancelAction
                  realmId={realmId}
                  subscriptionId={subscription.id}
                  paymentProvider={subscription.paymentProvider ?? ''}
                  active={subscription.status.toLowerCase() === 'active'}
                />

                <Button asChild variant="outline" size="sm" className="w-full">
                  <Link
                    to="/$realmId/user/my-subscriptions/$subscriptionId/history"
                    params={{ realmId, subscriptionId: subscription.id }}
                  >
                    {m['billing.my_subscriptions_view_history']()}
                  </Link>
                </Button>
              </CardContent>
            </Card>
          ))}
        </div>
      )}
      {data && data.total > DEFAULT_PAGE_SIZE && (
        <ListPagination
          page={page}
          pageSize={DEFAULT_PAGE_SIZE}
          total={data.total}
          onPageChange={setPage}
          testIdPrefix="my-subscriptions-pagination"
        />
      )}
    </div>
  )
}
