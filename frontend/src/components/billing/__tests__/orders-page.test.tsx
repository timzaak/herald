import { describe, it, expect, vi } from 'vitest'
import { screen, fireEvent, within } from '@testing-library/react'
import { http, HttpResponse } from 'msw'
import { server } from '@/test/mocks/server'
import { renderWithProviders } from '@/test/utils/render'
import { m } from '@/paraglide/messages'
import { OrdersPage } from '../orders-page'

const { navigate, search } = vi.hoisted(() => ({ navigate: vi.fn(), search: vi.fn() }))
vi.mock('@tanstack/react-router', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@tanstack/react-router')>()),
  useNavigate: () => navigate,
  Link: ({ to, children }: { to: string; children: React.ReactNode }) => (
    <a href={to}>{children}</a>
  ),
}))
vi.mock('@/hooks/use-permission', () => ({ usePermission: () => ({ hasPermission: () => false }) }))
vi.mock('@/lib/realm-routing', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/lib/realm-routing')>()),
  useResolvedRealmContext: () => ({ realmId: 'test', isCustomDomain: false }),
  useCurrentSearch: search,
}))

const order = {
  id: 'eae9fa70-58a7-4c92-a23e-ea03467e282a',
  userId: 'user-1',
  targetId: 'product-1',
  paymentProvider: 'stripe',
  product: 'Starter',
  amount: 999,
  currency: 'USD',
  refunded: 200,
  status: 'Succeeded',
  createdAt: '2026-01-01T00:00:00Z',
}

describe('Payment orders', () => {
  it('preserves filters when paging and starts over when searching for a refund', async () => {
    search.mockReturnValue({ page: 2, provider: 'stripe' })
    server.use(
      http.get('/api/bill/orders', ({ request }) => {
        const params = new URL(request.url).searchParams
        return HttpResponse.json({
          items: params.get('provider') === 'stripe' && params.get('page') === '2' ? [order] : [],
          hasMore: true,
        })
      })
    )
    renderWithProviders(<OrdersPage />)
    expect(await screen.findByText(m['orders.partial']())).toBeVisible()
    fireEvent.click(screen.getByText(m['orders.next']()))
    expect(navigate).toHaveBeenCalledWith(
      expect.objectContaining({ search: expect.objectContaining({ page: 3, provider: 'stripe' }) })
    )
    fireEvent.change(screen.getByRole('searchbox'), { target: { value: ' refund-1 ' } })
    fireEvent.click(screen.getByRole('checkbox'))
    fireEvent.click(screen.getByRole('button', { name: m['orders.search']() }))
    expect(navigate).toHaveBeenLastCalledWith(
      expect.objectContaining({
        search: expect.objectContaining({
          page: 1,
          provider: 'stripe',
          search: 'refund-1',
          refunded: true,
        }),
      })
    )
  })
  it('offers a retry instead of reporting an empty list when the lookup fails', async () => {
    search.mockReturnValue({})
    server.use(http.get('/api/bill/orders', () => HttpResponse.json({}, { status: 500 })))
    renderWithProviders(<OrdersPage />)
    expect(await screen.findByRole('alert')).toHaveTextContent(m['orders.error']())
    expect(screen.queryByText(m['orders.empty']())).toBeNull()
    server.use(
      http.get('/api/bill/orders', () =>
        HttpResponse.json({ items: [{ ...order, refunded: 999 }], hasMore: false })
      )
    )
    fireEvent.click(screen.getByRole('button', { name: m['common.retry']() }))
    expect(await screen.findByText(m['orders.refunded']())).toBeVisible()
  })
  it.each([{ roles: null }, { roles: [] }])(
    'distinguishes restricted and empty roles while showing actual clawbacks (%j)',
    async ({ roles }) => {
      search.mockReturnValue({ orderId: order.id })
      server.use(
        http.get('/api/bill/orders', () => HttpResponse.json({ items: [], hasMore: false })),
        http.get('/api/bill/orders/' + order.id, () =>
          HttpResponse.json({
            order,
            roles,
            subscriptions: [],
            invoices: [],
            refunds: [{ refundId: 'refund-1', amount: 200, createdAt: order.createdAt }],
            grants: [
              {
                bucket: 'Credits',
                granted: 100,
                revoked: 15,
                status: 'active',
                createdAt: order.createdAt,
              },
            ],
          })
        )
      )
      renderWithProviders(<OrdersPage />)
      const dialog = within(await screen.findByRole('dialog'))
      expect(await dialog.findByText(/refund-1/)).toBeVisible()
      expect(dialog.getByText('Credits').parentElement).toHaveTextContent(
        m['orders.grant']({ amount: 100, revoked: 15 })
      )
      expect(dialog.getByText(m['orders.roles']()).parentElement).toHaveTextContent(
        roles === null ? m['orders.limited']() : m['orders.none']()
      )
      expect(dialog.queryByRole('link', { name: order.userId })).toBeNull()
    }
  )
})
