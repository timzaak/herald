import { describe, it, expect, vi } from 'vitest'
import { screen, waitFor } from '@testing-library/react'
import { http, HttpResponse } from 'msw'

// TanStack Router's <Link> needs a router context; mock it to a plain <a> so
// the entry CTAs (Change plan / Browse plans) render in jsdom. The mock
// forwards the literal `to`, which is enough for the "links to
// purchase-points" assertion.
vi.mock('@tanstack/react-router', () => ({
  Link: ({
    children,
    to,
    ...rest
  }: {
    children: React.ReactNode
    to: string
    params?: Record<string, string>
    [key: string]: unknown
  }) => (
    <a href={to} {...rest}>
      {children}
    </a>
  ),
}))

import { MySubscriptionsPage } from '../my-subscriptions-page'
import type { SubscriptionDetailResponse } from '@/lib/api-generated'
import { server } from '@/test/mocks/server'
import { renderWithProviders } from '@/test/utils/render'

const REALM_ID = 'realm-1'

function stubSubscriptions(items: SubscriptionDetailResponse[]) {
  server.use(
    http.get('/api/bill/my/subscriptions', () => HttpResponse.json({ items, total: items.length }))
  )
}

const baseSubscription = (overrides: Partial<SubscriptionDetailResponse>) =>
  ({
    id: 'sub-1',
    entitlementKey: 'pro-plan',
    status: 'active',
    paymentProvider: 'stripe',
    currentPeriodStart: '2026-01-01T00:00:00Z',
    currentPeriodEnd: '2026-02-01T00:00:00Z',
    ...overrides,
  }) as SubscriptionDetailResponse

describe('MySubscriptionsPage — Change plan / Browse plans entry', () => {
  it('renders a Change plan entry on an ACTIVE subscription (links to purchase-points)', async () => {
    stubSubscriptions([baseSubscription({ id: 'sub-active', status: 'active' })])

    renderWithProviders(<MySubscriptionsPage realmId={REALM_ID} />)

    // Change plan is gated on active status; assert it links to purchase-points.
    await waitFor(() =>
      expect(screen.queryByTestId('subscription-change-plan-sub-active')).toBeInTheDocument()
    )
    const changePlan = screen.getByTestId('subscription-change-plan-sub-active')
    expect(changePlan.getAttribute('href')).toContain('purchase-points')
  })

  it('does NOT render a Change plan entry on a non-active subscription', async () => {
    stubSubscriptions([baseSubscription({ id: 'sub-cancelled', status: 'canceled' })])

    renderWithProviders(<MySubscriptionsPage realmId={REALM_ID} />)

    // Card renders (history link present) but Change plan is absent.
    await waitFor(() => expect(screen.getByTestId('my-subscriptions-page')).toBeInTheDocument())
    expect(screen.queryByTestId('subscription-change-plan-sub-cancelled')).not.toBeInTheDocument()
  })

  it('shows two purchases of the same entitlement independently', async () => {
    stubSubscriptions([baseSubscription({}), baseSubscription({ id: 'sub-2' })])
    renderWithProviders(<MySubscriptionsPage realmId={REALM_ID} />)
    expect(await screen.findByTestId('subscription-change-plan-sub-1')).toBeInTheDocument()
    expect(screen.getByTestId('subscription-change-plan-sub-2')).toBeInTheDocument()
  })

  it('does not suggest buying again when the subscription lookup fails', async () => {
    server.use(
      http.get('/api/bill/my/subscriptions', () => new HttpResponse(null, { status: 503 }))
    )
    renderWithProviders(<MySubscriptionsPage realmId={REALM_ID} />)
    expect(await screen.findByRole('alert')).toBeInTheDocument()
    expect(screen.queryByTestId('my-subscriptions-browse-plans')).not.toBeInTheDocument()
  })

  it('renders a Browse plans CTA in the empty state (links to purchase-points)', async () => {
    stubSubscriptions([])

    renderWithProviders(<MySubscriptionsPage realmId={REALM_ID} />)

    await waitFor(() =>
      expect(screen.getByTestId('my-subscriptions-browse-plans')).toBeInTheDocument()
    )
    const browse = screen.getByTestId('my-subscriptions-browse-plans')
    expect(browse.getAttribute('href')).toContain('purchase-points')
  })
})
