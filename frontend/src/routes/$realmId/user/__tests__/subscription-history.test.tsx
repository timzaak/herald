import { describe, it, expect, vi } from 'vitest'
import { screen, waitFor } from '@testing-library/react'
import { userEvent } from '@testing-library/user-event'
import { http, HttpResponse } from 'msw'
import { server } from '@/test/mocks/server'
import { renderWithProviders } from '@/test/utils/render'
import { m } from '@/paraglide/messages'
import { PurchaseRecordsRoute } from '../subscription-history'

vi.mock('@tanstack/react-router', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@tanstack/react-router')>()),
  useNavigate: () => vi.fn(),
}))
vi.mock('@/lib/realm-routing', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/lib/realm-routing')>()),
  useResolvedRealmContext: () => ({ realmId: 'test' }),
  useCurrentSearch: () => ({ attemptId: 'att-1' }),
}))

describe('Purchase records', () => {
  it('tracks an in-flight payment separately and reloads receipts when payment succeeds', async () => {
    let paid = false
    server.use(
      http.get('/api/user/feature-availability', () =>
        HttpResponse.json({ user: { hasWallet: true } })
      ),
      http.get('/api/bill/purchase/payment-attempts/att-1', () =>
        HttpResponse.json({
          id: 'att-1',
          status: paid ? 'Succeeded' : 'Pending',
          amount: 999,
          currency: 'USD',
        })
      ),
      http.get('/api/user/bill/purchase/history', () =>
        HttpResponse.json({
          items: paid
            ? [
                {
                  attemptId: 'att-1',
                  productName: 'Example plan',
                  createdAt: '2026-01-01T00:00:00Z',
                  amount: 999,
                  currency: 'USD',
                  paymentProvider: 'stripe',
                  status: 'Succeeded',
                },
              ]
            : [],
          total: paid ? 1 : 0,
        })
      )
    )
    renderWithProviders(<PurchaseRecordsRoute />)
    expect(await screen.findByText(m['purchase.check_first']())).toBeInTheDocument()
    expect(await screen.findByTestId('purchase-history-empty')).toBeInTheDocument()
    paid = true
    await userEvent.click(screen.getByText(m['purchase.refresh']()))
    await waitFor(() =>
      expect(screen.getByTestId('tracked-payment')).toHaveTextContent(m['purchase.paid']())
    )
    expect(await screen.findByText('Example plan')).toBeInTheDocument()
  })
})
