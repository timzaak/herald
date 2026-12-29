import { useState, type ReactNode } from 'react'
import { Link, useNavigate } from '@tanstack/react-router'
import { useQuery } from '@tanstack/react-query'
import { RefreshCw, Search } from 'lucide-react'
import { PageHeader, RetryAlert } from '@/components/shared'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogDescription,
} from '@/components/ui/dialog'
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from '@/components/ui/table'
import { usePermission } from '@/hooks/use-permission'
import { realmPath, useCurrentSearch, useResolvedRealmContext } from '@/lib/realm-routing'
import { type PaymentOrder, type OrderDetail, type InvoiceStatus } from '@/lib/api-generated'
import { orderStatuses, type OrderSearch } from '@/lib/schemas/search-params'
import {
  formatInvoiceAmount,
  getInvoiceStatusLabel,
  getPaymentStatusLabel,
  getPaymentStatusBadgeVariant,
} from '@/lib/invoice-utils'
import { PAYMENT_PROVIDERS } from '@/lib/billing-constants'
import {
  paymentOrderDetailQueryOptions,
  paymentOrdersQueryOptions,
  subscriptionHistoryQueryOptions,
} from '@/data/query-options'
import { getSubscriptionStatusLabels, type SubscriptionStatus } from '@/types/billing'
import { m } from '@/paraglide/messages'
import { SubscriptionTimeline } from './subscription-timeline'
import { InvoiceDetailDialog } from './invoices/invoice-detail-dialog'
import { formatProviderName } from './format-provider-name'

function paymentLabel(status: string) {
  const known = orderStatuses.find((value) => value === status)
  if (status === 'Succeeded') return m['orders.paid']()
  if (status === 'Pending') return m['points.payment_pending_title']()
  return known ? getPaymentStatusLabel(known) : status
}

function Status({ order }: { order: PaymentOrder }) {
  const status = orderStatuses.find((value) => value === order.status)
  return (
    <div className="flex flex-wrap gap-1">
      <Badge variant={status ? getPaymentStatusBadgeVariant(status) : 'outline'}>
        {paymentLabel(order.status)}
      </Badge>
      {order.refunded > 0 && (
        <Badge variant="outline">
          {order.refunded >= order.amount ? m['orders.refunded']() : m['orders.partial']()}
        </Badge>
      )}
    </div>
  )
}

function LoadError({ retry }: { retry: () => void }) {
  return (
    <RetryAlert
      message={m['orders.error']()}
      onRetry={retry}
      variant="outline"
      className="space-y-2 py-6 text-center"
    />
  )
}

export function OrdersPage() {
  const { realmId } = useResolvedRealmContext()
  const navigate = useNavigate()
  const search = useCurrentSearch<OrderSearch>()
  const { orderId, page = 1, provider, status, refunded } = search
  const query = { page, provider, status, refunded, search: search.search }
  const orders = useQuery(paymentOrdersQueryOptions(realmId, query))
  const change = (patch: Partial<OrderSearch>) =>
    navigate({ to: '.', search: { ...query, page: 1, ...patch } })
  const showOrder = (id?: string) =>
    navigate({ to: '.', search: { ...query, orderId: id }, replace: !id })
  const selectClass = 'h-10 rounded-md border bg-background px-3 text-sm'
  return (
    <div className="space-y-5" data-testid="payment-orders">
      <div className="flex items-center justify-between gap-3">
        <PageHeader title={m['orders.title']()} subtitle={m['orders.help']()} />
        <Button
          variant="outline"
          size="icon"
          disabled={orders.isFetching}
          aria-label={m['purchase.refresh']()}
          onClick={() => orders.refetch()}
        >
          <RefreshCw className="h-4 w-4" />
        </Button>
      </div>
      <form
        key={JSON.stringify(query)}
        className="flex flex-wrap items-center gap-2"
        onSubmit={(event) => {
          event.preventDefault()
          const values = new FormData(event.currentTarget)
          change({
            search: String(values.get('search') ?? '').trim() || undefined,
            provider: (values.get('provider') as OrderSearch['provider']) || undefined,
            status: (values.get('status') as OrderSearch['status']) || undefined,
            refunded: values.has('refunded') || undefined,
          })
        }}
      >
        <Input
          name="search"
          type="search"
          className="h-10 min-w-48 flex-1"
          aria-label={m['orders.help']()}
          placeholder={m['purchase.reference']()}
          defaultValue={query.search}
          data-testid="orders-search-input"
        />
        <select
          name="provider"
          className={selectClass}
          defaultValue={provider}
          aria-label={m['orders.all_providers']()}
          data-testid="orders-provider-select"
        >
          <option value="">{m['orders.all_providers']()}</option>
          {Object.values(PAYMENT_PROVIDERS).map((p) => (
            <option key={p} value={p}>
              {formatProviderName(p)}
            </option>
          ))}
        </select>
        <select
          name="status"
          className={selectClass}
          defaultValue={status}
          aria-label={m['orders.all_status']()}
          data-testid="orders-status-select"
        >
          <option value="">{m['orders.all_status']()}</option>
          {orderStatuses.map((s) => (
            <option key={s} value={s}>
              {paymentLabel(s)}
            </option>
          ))}
        </select>
        <label className="flex items-center gap-2 px-2 text-sm">
          <input
            type="checkbox"
            name="refunded"
            defaultChecked={refunded}
            data-testid="orders-refunded-checkbox"
          />
          {m['orders.refunded_only']()}
        </label>
        <Button type="submit" data-testid="orders-search-button">
          <Search className="h-4 w-4" />
          {m['orders.search']()}
        </Button>
        <Button
          type="reset"
          variant="ghost"
          data-testid="orders-reset-button"
          onClick={() => navigate({ to: '.', search: {} })}
        >
          {m['orders.reset']()}
        </Button>
      </form>
      {orders.isLoading ? (
        <p role="status">{m['common.loading']()}</p>
      ) : orders.isError ? (
        <LoadError retry={() => orders.refetch()} />
      ) : !orders.data?.items.length ? (
        <p
          className="rounded-lg border border-dashed py-14 text-center text-muted-foreground"
          data-testid="orders-empty"
        >
          {provider || status || refunded || query.search
            ? m['orders.empty']()
            : m['orders.none_yet']()}
        </p>
      ) : (
        <div className="rounded-lg border" data-testid="orders-table">
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>
                  {m['points.purchase_history_product']()} / {m['purchase.reference']()}
                </TableHead>
                <TableHead className="hidden lg:table-cell">{m['orders.account']()}</TableHead>
                <TableHead className="hidden md:table-cell">
                  {m['points.purchase_history_provider']()}
                </TableHead>
                <TableHead>{m['points.purchase_history_amount']()}</TableHead>
                <TableHead>{m['common.status']()}</TableHead>
                <TableHead className="sr-only">{m['common.actions']()}</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {orders.data.items.map((order) => (
                <TableRow key={order.id} data-testid={`orders-row-${order.id}`}>
                  <TableCell className="whitespace-normal">
                    <button
                      className="text-left font-medium hover:underline"
                      onClick={() => showOrder(order.id)}
                    >
                      {order.product || m['points.purchase_history_unknown_product']()}
                    </button>
                    <div
                      className="max-w-56 truncate font-mono text-xs text-muted-foreground"
                      title={order.id}
                    >
                      {order.id}
                    </div>
                    <div className="text-xs text-muted-foreground">
                      {new Date(order.createdAt).toLocaleString()}
                    </div>
                  </TableCell>
                  <TableCell className="hidden font-mono text-xs lg:table-cell">
                    {order.userId}
                  </TableCell>
                  <TableCell className="hidden md:table-cell">
                    {formatProviderName(order.paymentProvider)}
                  </TableCell>
                  <TableCell className="tabular-nums">
                    {formatInvoiceAmount(order.amount, order.currency)}
                    <div className="text-xs text-muted-foreground">
                      {order.currency.toUpperCase()}
                    </div>
                  </TableCell>
                  <TableCell>
                    <Status order={order} />
                  </TableCell>
                  <TableCell>
                    <Button
                      variant="ghost"
                      size="sm"
                      data-testid={`orders-details-${order.id}`}
                      onClick={() => showOrder(order.id)}
                    >
                      {m['orders.details']()}
                    </Button>
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </div>
      )}
      {(page > 1 || orders.data?.hasMore) && (
        <div className="flex items-center justify-end gap-3 text-sm">
          <Button
            variant="outline"
            disabled={page === 1}
            onClick={() => change({ page: page - 1 })}
          >
            {m['orders.previous']()}
          </Button>
          {m['orders.page']({ page })}
          <Button
            variant="outline"
            disabled={!orders.data?.hasMore}
            onClick={() => change({ page: page + 1 })}
          >
            {m['orders.next']()}
          </Button>
        </div>
      )}
      {orderId && (
        <OrderDialog key={orderId} realmId={realmId} id={orderId} close={() => showOrder()} />
      )}
    </div>
  )
}

function OrderDialog({ realmId, id, close }: { realmId: string; id: string; close: () => void }) {
  const detail = useQuery(paymentOrderDetailQueryOptions(realmId, id))
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) close()
      }}
    >
      <DialogContent
        className="max-h-[90dvh] overflow-y-auto sm:max-w-2xl"
        data-testid="orders-detail-dialog"
      >
        <DialogHeader>
          <DialogTitle>{m['orders.order']()}</DialogTitle>
          <DialogDescription className="break-all">
            {m['purchase.reference']()} · {id}
          </DialogDescription>
        </DialogHeader>
        {detail.isError ? (
          <LoadError retry={() => detail.refetch()} />
        ) : detail.data ? (
          <OrderRecords detail={detail.data} />
        ) : (
          <p>{m['common.loading']()}</p>
        )}
        {!detail.isError && (
          <Button disabled={detail.isFetching} variant="outline" onClick={() => detail.refetch()}>
            {m['purchase.refresh']()}
          </Button>
        )}
      </DialogContent>
    </Dialog>
  )
}

function Records({
  title,
  testId,
  children,
}: {
  title: string
  testId: string
  children?: ReactNode
}) {
  return (
    <section className="space-y-2 border-t pt-4" data-testid={testId}>
      <h3 className="font-semibold">{title}</h3>
      {children ?? <p className="text-muted-foreground">{m['orders.none']()}</p>}
    </section>
  )
}

function SubscriptionEvents({ realmId, id }: { realmId: string; id: string }) {
  const history = useQuery(subscriptionHistoryQueryOptions(realmId, id))
  return history.isError ? (
    <LoadError retry={() => history.refetch()} />
  ) : (
    <SubscriptionTimeline events={history.data?.events ?? []} loading={history.isLoading} />
  )
}

function OrderRecords({ detail }: { detail: OrderDetail }) {
  const realm = useResolvedRealmContext()
  const { hasPermission } = usePermission()
  const [invoice, setInvoice] = useState<string | null>(null)
  const [timeline, setTimeline] = useState<string | null>(null)
  const { order, refunds, invoices, subscriptions, grants, roles } = detail
  const money = (amount: number) => formatInvoiceAmount(amount, order.currency)
  const restricted = <p className="text-muted-foreground">{m['orders.limited']()}</p>
  const grantStatus: Record<string, string> = {
    active: m['orders.active'](),
    expired: m['orders.expired'](),
    fully_used: m['orders.fully_used'](),
    revoked: m['orders.revoked'](),
  }
  return (
    <div className="space-y-4 break-words text-sm">
      <div className="space-y-2 rounded-lg border bg-muted/30 p-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <strong>{order.product || m['points.purchase_history_unknown_product']()}</strong>
          <Status order={order} />
        </div>
        <p className="text-xl font-semibold tabular-nums">
          {money(order.amount)} {order.currency.toUpperCase()}
        </p>
        <p>
          {m['orders.account']()} ·{' '}
          {hasPermission('users.view') ? (
            <Link className="underline" to={realmPath(realm, '/manage/users/' + order.userId)}>
              {order.userId}
            </Link>
          ) : (
            order.userId
          )}
        </p>
        <p className="break-all">
          {formatProviderName(order.paymentProvider)} · {m['orders.reference']()} ·{' '}
          {order.providerReference ?? '—'}
        </p>
        <p>
          {m['points.purchase_history_date']()} · {new Date(order.createdAt).toLocaleString()}
        </p>
        {order.completedAt && (
          <p>
            {m['orders.completed']()} · {new Date(order.completedAt).toLocaleString()}
          </p>
        )}
        {order.product != null && (
          <Link
            className="inline-block underline"
            to={realmPath(realm, '/manage/billing/entitlement-mappings')}
            search={{ mappingId: order.targetId }}
          >
            {m['orders.product']()}
          </Link>
        )}
      </div>
      <p className="text-muted-foreground">{m['orders.attribution']()}</p>
      <Records title={m['orders.refunds']()} testId="orders-section-refunds">
        <p className="text-xs text-muted-foreground">{m['orders.refund_note']()}</p>
        {refunds.length ? (
          <>
            <strong>
              {m['orders.refund_total']()} · {money(order.refunded)}
            </strong>
            {refunds.map((refund) => (
              <p className="break-all" key={refund.refundId}>
                {new Date(refund.createdAt).toLocaleString()} · {refund.refundId} ·{' '}
                {money(refund.amount)}
              </p>
            ))}
          </>
        ) : (
          <p>{m['orders.none']()}</p>
        )}
      </Records>
      <Records title={m['orders.grants']()} testId="orders-section-grants">
        {grants == null
          ? restricted
          : grants.length
            ? grants.map((grant, index) => (
                <div key={index}>
                  <strong>{grant.bucket}</strong> ·{' '}
                  {grant.granted == null
                    ? m['orders.quota']()
                    : m['orders.grant']({
                        amount: grant.granted,
                        revoked: grant.revoked ?? 0,
                      })}{' '}
                  · {grantStatus[grant.status] ?? grant.status}
                  <div className="text-xs text-muted-foreground">
                    {new Date(grant.createdAt).toLocaleString()}
                  </div>
                </div>
              ))
            : null}
      </Records>
      <Records title={m['orders.roles']()} testId="orders-section-roles">
        {roles == null ? restricted : roles.length ? roles.join(', ') : null}
      </Records>
      <Records title={m['orders.subscriptions']()} testId="orders-section-subscriptions">
        {subscriptions.length
          ? subscriptions.map((sub) => (
              <div key={sub.id}>
                <p>
                  {sub.id} ·{' '}
                  {getSubscriptionStatusLabels()[sub.status as SubscriptionStatus] ?? sub.status}
                </p>
                {sub.currentPeriodEnd && (
                  <p>
                    {m['orders.end']()} · {new Date(sub.currentPeriodEnd).toLocaleString()}
                  </p>
                )}
                <Button
                  variant="link"
                  className="px-0"
                  aria-expanded={timeline === sub.id}
                  onClick={() => setTimeline(timeline === sub.id ? null : sub.id)}
                >
                  {m['orders.timeline']()}
                </Button>
                {timeline === sub.id && <SubscriptionEvents realmId={realm.realmId} id={sub.id} />}
              </div>
            ))
          : null}
      </Records>
      <Records title={m['orders.invoices']()} testId="orders-section-invoices">
        {invoices.length
          ? invoices.map((item) => (
              <Button
                key={item.id}
                variant="link"
                className="px-0"
                onClick={() => setInvoice(item.id)}
              >
                {item.invoiceNumber} ·{' '}
                {getInvoiceStatusLabel(item.status as InvoiceStatus) ?? item.status}
              </Button>
            ))
          : null}
      </Records>
      {invoice && (
        <InvoiceDetailDialog
          open
          invoiceId={invoice}
          realmId={realm.realmId}
          onOpenChange={(open) => {
            if (!open) setInvoice(null)
          }}
        />
      )}
    </div>
  )
}
