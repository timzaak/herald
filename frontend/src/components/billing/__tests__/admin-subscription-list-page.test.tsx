import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, screen, waitFor } from '@testing-library/react'
import { userEvent } from '@testing-library/user-event'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import type { ReactNode } from 'react'
import type { SubscriptionListItemResponse } from '@/lib/api-generated'

// Canned subscription list via mutable holder; the page is read-only (no mutations to mock).
const { subscriptionsHolder } = vi.hoisted(() => ({
  subscriptionsHolder: {
    current: { items: [] as SubscriptionListItemResponse[], total: 0 },
  },
}))

vi.mock('@/data/query-options', () => ({
  subscriptionsQueryOptions: () => ({
    queryKey: ['admin-subscriptions', 'realm-1'],
    queryFn: async () => subscriptionsHolder.current,
  }),
}))

import { AdminSubscriptionListPage } from '../admin-subscription-list-page'
import { m } from '@/paraglide/messages'

function makeSubscription(
  overrides: Partial<SubscriptionListItemResponse> & { id: string }
): SubscriptionListItemResponse {
  return {
    id: overrides.id,
    entitlementKey: 'pro-plan',
    paymentProvider: 'stripe',
    externalPriceId: null,
    syncedAt: '2026-01-01T00:00:00Z',
    billingType: 'recurring',
    status: 'active',
    currentPeriodStart: null,
    currentPeriodEnd: null,
    userId: 'owner',
    createdAt: '2026-01-01T00:00:00Z',
    updatedAt: '2026-01-01T00:00:00Z',
    ...overrides,
  } as SubscriptionListItemResponse
}

function makeQueryClient() {
  return new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  })
}

function makeWrapper(client: QueryClient) {
  return function Wrapper({ children }: { children: ReactNode }) {
    return <QueryClientProvider client={client}>{children}</QueryClientProvider>
  }
}

type SubscriptionSearch = {
  page?: number
  pageSize?: number
  entitlementKey?: string
  status?: string
  paymentProvider?: string
}

function renderPage(items: SubscriptionListItemResponse[], search: SubscriptionSearch = {}) {
  const client = makeQueryClient()
  subscriptionsHolder.current = { items, total: items.length }
  const onSearchChange = vi.fn()
  const wrapper = makeWrapper(client)
  const view = render(
    <AdminSubscriptionListPage realmId="realm-1" search={search} onSearchChange={onSearchChange} />,
    { wrapper }
  )
  return { onSearchChange, view }
}

beforeEach(() => {
  vi.clearAllMocks()
  subscriptionsHolder.current = { items: [], total: 0 }
})

describe('AdminSubscriptionListPage — billing type column', () => {
  // DEC-pay_model-007: billingType + service-period-end come from the list snapshot column.

  it('renders the recurring billing-type label for a recurring subscription', async () => {
    renderPage([makeSubscription({ id: 'sub-recurring', billingType: 'recurring' })])

    const cell = await screen.findByTestId('billing-type-sub-recurring')
    expect(cell.textContent).toContain(String(m['billing.billing_type_recurring']()))
    // Recurring has no service-period-end date; cell shows the '---' placeholder.
    const periodCell = screen.getByTestId('service-period-end-sub-recurring')
    expect(periodCell.textContent).toBe('---')
  })

  it('renders the non_renewing label and service-period-end for a non_renewing subscription (DEC-pay_model-007)', async () => {
    renderPage([
      makeSubscription({
        id: 'sub-nr',
        billingType: 'non_renewing',
        currentPeriodEnd: '2026-08-31T00:00:00Z',
      }),
    ])

    const typeCell = await screen.findByTestId('billing-type-sub-nr')
    expect(typeCell.textContent).toContain(String(m['billing.billing_type_non_renewing']()))

    // Assert a date fragment (year + month) rather than the full locale string — locale-stable.
    const periodCell = screen.getByTestId('service-period-end-sub-nr')
    expect(periodCell.textContent).toContain('2026')
    expect(periodCell.textContent).toMatch(/Aug/i)
  })

  it('renders the raw billingType as a fallback for an unknown value', async () => {
    // Unknown billing types render verbatim (never blank) so new types stay visible.
    renderPage([
      makeSubscription({
        id: 'sub-future',
        billingType: 'future_type' as unknown as string,
      }),
    ])

    const cell = await screen.findByTestId('billing-type-sub-future')
    expect(cell.textContent).toContain('future_type')
    expect(screen.getByTestId('service-period-end-sub-future').textContent).toBe('---')
  })
})

describe('AdminSubscriptionListPage — URL-driven filters', () => {
  // URL search params are the single source of truth (deep links/back-forward stay in sync).

  // 6x the 500ms debounce in useUrlSyncedInput — headroom for CI jitter.
  const DEBOUNCE_WAIT_MS = 3000

  it('seeds the controls from URL search props', async () => {
    renderPage([makeSubscription({ id: 'sub-1' })], {
      entitlementKey: 'pro-plan',
      status: 'active',
    })
    await screen.findByTestId('billing-type-sub-1')
    expect(screen.getByTestId('entitlement-key-filter-input')).toHaveValue('pro-plan')
    expect(screen.getByTestId('status-filter-select')).toHaveTextContent('Active')
    expect(screen.getByTestId('payment-provider-filter-select')).toHaveTextContent('All')
  })

  it('follows URL-driven search changes after mount', async () => {
    const { view } = renderPage([makeSubscription({ id: 'sub-1' })], {
      entitlementKey: 'pro-plan',
      status: 'active',
    })
    await screen.findByTestId('billing-type-sub-1')

    view.rerender(
      <AdminSubscriptionListPage
        realmId="realm-1"
        search={{ entitlementKey: 'gold-plan', status: 'canceled' }}
        onSearchChange={vi.fn()}
      />
    )
    await waitFor(() => {
      expect(screen.getByTestId('entitlement-key-filter-input')).toHaveValue('gold-plan')
    })
    expect(screen.getByTestId('status-filter-select')).toHaveTextContent('Canceled')
  })

  it('commits select edits as search patches with page reset', async () => {
    const user = userEvent.setup()
    const { onSearchChange } = renderPage([makeSubscription({ id: 'sub-1' })], { page: 3 })
    await screen.findByTestId('billing-type-sub-1')

    await user.click(screen.getByTestId('status-filter-select'))
    await user.click(await screen.findByRole('option', { name: 'Active' }))
    expect(onSearchChange).toHaveBeenCalledWith({ status: 'active', page: 0 })

    await user.click(screen.getByTestId('payment-provider-filter-select'))
    await user.click(await screen.findByRole('option', { name: 'Stripe' }))
    expect(onSearchChange).toHaveBeenCalledWith({ paymentProvider: 'stripe', page: 0 })
  })

  it("choosing the localized 'all' status removes the filter instead of sending a sentinel", async () => {
    const user = userEvent.setup()
    const { onSearchChange } = renderPage([makeSubscription({ id: 'sub-1' })], {
      status: 'active',
    })
    await screen.findByTestId('billing-type-sub-1')

    await user.click(screen.getByTestId('status-filter-select'))
    await user.click(
      await screen.findByRole('option', {
        name: String(m['billing.subscription_filter_all_statuses']()),
      })
    )
    expect(onSearchChange).toHaveBeenCalledWith({ status: undefined, page: 0 })
  })

  it('debounces the entitlement-key filter into a page-resetting patch', async () => {
    const user = userEvent.setup()
    const { onSearchChange } = renderPage([makeSubscription({ id: 'sub-1' })], { page: 2 })
    await screen.findByTestId('billing-type-sub-1')

    await user.type(screen.getByTestId('entitlement-key-filter-input'), 'pro')
    await waitFor(
      () =>
        expect(onSearchChange).toHaveBeenCalledWith({
          entitlementKey: 'pro',
          page: 0,
        }),
      { timeout: DEBOUNCE_WAIT_MS }
    )
  })
})
