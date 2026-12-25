import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { UserPhoneManageDialog } from '../user-phone-manage-dialog'

// Admin user-phone disposition (US-SP-002): a privilege-exceeding target makes
// the backend reject unbind/rebind-send with 403 — surface it verbatim, never
// advance to the code step or fake success; the binding shown stays untouched.

const mockUnbind = vi.fn()
const mockRebindSend = vi.fn()
const mockRebindConfirm = vi.fn()

vi.mock('@/lib/api-generated', () => ({
  adminUserPhoneUnbind: (...args: unknown[]) => mockUnbind(...args),
  adminUserPhoneRebindSend: (...args: unknown[]) => mockRebindSend(...args),
  adminUserPhoneRebindConfirm: (...args: unknown[]) => mockRebindConfirm(...args),
}))

vi.mock('@/data/query-options', () => ({
  adminUserQueryOptions: () => ({
    queryKey: ['admin-user', 'test-realm', 'user-1'],
    queryFn: async () => ({
      id: 'user-1',
      email: 'user@example.com',
      phoneMasked: '138****8000',
    }),
  }),
  queryKeys: {
    adminUser: (realmId: string, userId: string) => ['admin-user', realmId, userId],
    usersList: (realmId: string) => ['users', realmId],
  },
}))

function createTestQueryClient() {
  return new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  })
}

function renderDialog() {
  return render(
    <QueryClientProvider client={createTestQueryClient()}>
      <UserPhoneManageDialog
        open={true}
        onOpenChange={vi.fn()}
        realmId="test-realm"
        userId="user-1"
        userEmail="user@example.com"
      />
    </QueryClientProvider>
  )
}

const PRIVILEGE_403 = {
  status: 403,
  code: 'insufficient_privilege',
  message: 'Target user privilege level is higher than yours',
}

describe('UserPhoneManageDialog — 403 privilege feedback (US-SP-002)', () => {
  const user = userEvent.setup({ delay: null })

  beforeEach(() => {
    vi.clearAllMocks()
    mockUnbind.mockResolvedValue({ data: { message: 'unbound' }, error: undefined })
    mockRebindSend.mockResolvedValue({
      data: { maskedNewPhone: '139****9999', expiresInSeconds: 300 },
      error: undefined,
    })
  })

  it('shows the backend rejection on a 403 unbind, closes the confirm, and keeps the binding snapshot', async () => {
    mockUnbind.mockResolvedValue({ data: undefined, error: PRIVILEGE_403 })

    renderDialog()
    await screen.findByTestId('user-phone-bound-value')

    await user.click(screen.getByTestId('user-phone-unbind-button'))
    await user.click(screen.getByTestId('confirm-unbind-user-phone-button'))

    expect(await screen.findByTestId('user-phone-error-message')).toHaveTextContent(
      /privilege level is higher/i
    )
    await waitFor(() => {
      expect(screen.queryByTestId('user-phone-unbind-confirm-dialog')).not.toBeInTheDocument()
    })
    expect(screen.getByTestId('user-phone-view-panel')).toBeInTheDocument()
    expect(screen.getByTestId('user-phone-bound-value')).toHaveTextContent('138****8000')
    expect(screen.queryByTestId('user-phone-rebind-code-step')).not.toBeInTheDocument()
  })

  it('shows the backend rejection on a 403 rebind/send and stays on the phone-input step', async () => {
    mockRebindSend.mockResolvedValue({ data: undefined, error: PRIVILEGE_403 })

    renderDialog()
    await screen.findByTestId('user-phone-bound-value')

    await user.click(screen.getByTestId('user-phone-rebind-button'))
    await user.type(screen.getByTestId('user-phone-rebind-phone-input'), '+8613900009999')
    await user.click(screen.getByTestId('user-phone-rebind-send-btn'))

    expect(await screen.findByTestId('user-phone-error-message')).toHaveTextContent(
      /privilege level is higher/i
    )
    expect(screen.getByTestId('user-phone-rebind-phone-input')).toBeInTheDocument()
    expect(screen.queryByTestId('user-phone-rebind-code-step')).not.toBeInTheDocument()
    expect(screen.queryByTestId('user-phone-rebind-done-panel')).not.toBeInTheDocument()
  })
})
