import { describe, it, expect, vi } from 'vitest'
import { render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { http, HttpResponse } from 'msw'
import { server } from '@/test/mocks/server'
import { creditBucketsHandlers } from '@/test/mocks/handlers/credit-buckets'
import { CreditBucketEditor } from '../credit-bucket-editor'

function makeQueryClient() {
  return new QueryClient({
    defaultOptions: {
      queries: { retry: false, gcTime: 0, staleTime: 0 },
      mutations: { retry: false },
    },
  })
}

function withQueryClient(ui: React.ReactNode) {
  const client = makeQueryClient()
  return render(<QueryClientProvider client={client}>{ui}</QueryClientProvider>)
}

// Regression guard: the UPDATE branch genuinely wiped typed values when a fresh
// per-render defaults object re-triggered TanStack Form's update effect; this
// locks down that the CREATE flow does not share that bug.

describe('CreditBucketEditor (create) — value persistence across re-render', () => {
  it('keeps the typed bucket name after another field triggers a re-render', async () => {
    const user = userEvent.setup()
    server.use(
      ...creditBucketsHandlers,
      // POST stub so a stray submit would not 500 (we never submit here).
      http.post('http://localhost:3000/api/bill/credit-buckets', () =>
        HttpResponse.json({ id: 'b-new' }, { status: 201 })
      )
    )

    withQueryClient(
      <CreditBucketEditor realmId="r1" bucket={null} formKey="new" onSaved={vi.fn()} />
    )

    const nameInput = await screen.findByTestId('credit-bucket-editor-name')
    expect(nameInput).toBeInTheDocument()
    await user.type(nameInput, 'Seasonal Promo')

    expect((nameInput as HTMLInputElement).value).toBe('Seasonal Promo')

    expect(screen.queryByRole('switch', { name: /registration/i })).not.toBeInTheDocument()
    const enabledSwitch = screen.getByRole('switch', { name: /enabled/i })
    expect(enabledSwitch).toBeChecked()
    await user.click(enabledSwitch)
    expect(enabledSwitch).not.toBeChecked()

    expect(screen.getByDisplayValue('Seasonal Promo')).toBeInTheDocument()
    expect((nameInput as HTMLInputElement).value).toBe('Seasonal Promo')
  })
})
