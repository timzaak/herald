/**
 * @vitest-environment jsdom
 */

import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, screen, waitFor } from '@testing-library/react'
import { userEvent } from '@testing-library/user-event'
import { http, HttpResponse } from 'msw'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { toast } from 'sonner'
import { server } from '@/test/mocks/server'
import {
  createGrantPointsErrorHandler,
  createUserSearchEmptyHandler,
  userSearchHandler,
} from '@/test/mocks/handlers/points'
import { GrantPointsDialog } from '../grant-points-dialog'

vi.mock('@/hooks/use-permission', () => ({
  usePermission: vi.fn(),
}))

import { usePermission } from '@/hooks/use-permission'

function createTestQueryClient() {
  return new QueryClient({
    defaultOptions: {
      queries: { retry: false, gcTime: 0 },
      mutations: { retry: false },
    },
  })
}

function renderDialog(
  overrides: {
    open?: boolean
    onOpenChange?: (open: boolean) => void
    realmId?: string
    queryClient?: QueryClient
  } = {}
) {
  const onOpenChange = overrides.onOpenChange ?? vi.fn()
  const qc = overrides.queryClient ?? createTestQueryClient()

  const result = render(
    <QueryClientProvider client={qc}>
      <GrantPointsDialog
        open={overrides.open ?? true}
        onOpenChange={onOpenChange}
        realmId={overrides.realmId ?? 'test-realm'}
      />
    </QueryClientProvider>
  )

  return { ...result, onOpenChange, queryClient: qc }
}

function mockPermissionGranted() {
  vi.mocked(usePermission).mockReturnValue({
    hasPermission: (p: string) => p === 'points.manage',
    hasAnyPermission: vi.fn(() => true),
    hasAllPermissions: vi.fn(() => true),
    hasRole: vi.fn(() => false),
    hasAnyRole: vi.fn(() => false),
    hasAdminPermission: false,
    permissions: ['points.manage'],
    roles: [],
    isLoading: false,
  })
}

function mockPermissionDenied() {
  vi.mocked(usePermission).mockReturnValue({
    hasPermission: () => false,
    hasAnyPermission: vi.fn(() => false),
    hasAllPermissions: vi.fn(() => false),
    hasRole: vi.fn(() => false),
    hasAnyRole: vi.fn(() => false),
    hasAdminPermission: false,
    permissions: [],
    roles: [],
    isLoading: false,
  })
}

async function fillValidForm() {
  const user = userEvent.setup()

  const searchInput = screen.getByTestId('users-search-input')
  await user.type(searchInput, 'alice@example.com')

  const aliceButton = await screen.findByRole('button', { name: /alice@example.com/i })
  await user.click(aliceButton)

  await user.click(screen.getByTestId('grant-points-bucket-select'))
  const bucketOption = await screen.findByRole('option', { name: /default bucket/i })
  await user.click(bucketOption)

  const reasonInput = screen.getByTestId('grant-points-reason-input')
  await user.type(reasonInput, 'Promotional grant')

  return user
}

// grantPointsSchema itself is covered in src/lib/schemas/__tests__/points-forms.test.ts.

describe('GrantPointsDialog', () => {
  beforeEach(() => {
    mockPermissionGranted()
    server.use(userSearchHandler)
    server.use(
      http.get('http://localhost:3000/api/bill/credit-buckets', () =>
        HttpResponse.json([
          {
            id: 'bucket-1',
            name: 'Default Bucket',
            bucketKey: 'default',
            enabled: true,
            coveredClientAppCount: 0,
            displayOrder: 0,
            entitlementMappingCount: 0,
            ruleReferenceCount: 0,
          },
        ])
      )
    )
  })

  describe('form validation', () => {
    it('shows validation errors when submitting empty form', async () => {
      renderDialog()

      const submitButton = screen.getByTestId('grant-points-submit-button')
      await userEvent.click(submitButton)

      await waitFor(() => {
        expect(screen.queryByTestId('grant-points-confirm-dialog')).not.toBeInTheDocument()
      })
    })
  })

  describe('permanent validity toggle', () => {
    it('starts with permanent toggle checked and validity days input disabled', () => {
      renderDialog()

      const permanentToggle = screen.getByTestId('grant-points-permanent-toggle')
      expect(permanentToggle).toBeChecked()

      const validityInput = screen.getByTestId('grant-points-validity-days-input')
      expect(validityInput).toBeDisabled()
    })
  })

  describe('user search', () => {
    it('shows loading state while searching', async () => {
      const user = userEvent.setup()
      // Delayed handler keeps the loading state observable.
      server.use(
        http.get('http://localhost:3000/api/users', async () => {
          await new Promise((resolve) => setTimeout(resolve, 200))
          return HttpResponse.json({
            items: [
              {
                id: 'user-1',
                email: 'alice@example.com',
                nickname: 'Alice',
                realmId: 'test-realm',
                status: 1,
                createdAt: '2026-01-01T00:00:00Z',
              },
            ],
            page: 0,
            pageSize: 20,
            total: 1,
          })
        })
      )

      renderDialog()

      const searchInput = screen.getByTestId('users-search-input')
      await user.type(searchInput, 'alice')

      expect(await screen.findByText(/searching/i)).toBeInTheDocument()
    })

    it('displays search results', async () => {
      renderDialog()
      const user = userEvent.setup()

      const searchInput = screen.getByTestId('users-search-input')
      await user.type(searchInput, 'alice')

      expect(
        await screen.findByText(/alice@example.com/i, {}, { timeout: 3000 })
      ).toBeInTheDocument()
    })

    it('shows "No users found" when search returns empty', async () => {
      server.use(createUserSearchEmptyHandler())
      renderDialog()
      const user = userEvent.setup()

      const searchInput = screen.getByTestId('users-search-input')
      await user.type(searchInput, 'nonexistent')

      expect(await screen.findByText(/no users found/i)).toBeInTheDocument()
    })

    it('selects a user from search results', async () => {
      renderDialog()
      const user = userEvent.setup()

      const searchInput = screen.getByTestId('users-search-input')
      await user.type(searchInput, 'alice')

      const aliceButton = await screen.findByRole('button', { name: /alice@example.com/i })
      await user.click(aliceButton)

      expect(screen.getByText('alice@example.com')).toBeInTheDocument()
      expect(screen.getByRole('button', { name: /change/i })).toBeInTheDocument()
    })

    it('does not fire query when input is empty', async () => {
      let queryMade = false
      server.use(
        http.get('http://localhost:3000/api/users', () => {
          queryMade = true
          return HttpResponse.json({ items: [], page: 0, pageSize: 20, total: 0 })
        })
      )

      renderDialog()

      await new Promise((resolve) => setTimeout(resolve, 100))
      expect(queryMade).toBe(false)
    })
  })

  describe('confirmation flow', () => {
    it('opens confirmation dialog when "Review Grant" is clicked with valid form', async () => {
      renderDialog()
      await fillValidForm()

      const submitButton = screen.getByTestId('grant-points-submit-button')
      await userEvent.click(submitButton)

      const confirmDialog = await screen.findByTestId('grant-points-confirm-dialog')
      expect(confirmDialog).toBeInTheDocument()
      expect(confirmDialog).toHaveTextContent('Confirm Grant')
      expect(confirmDialog).toHaveTextContent('alice@example.com')
      expect(confirmDialog).toHaveTextContent('Promotional grant')
    })

    it('triggers mutation when confirm is clicked', async () => {
      renderDialog()
      const user = await fillValidForm()

      const submitButton = screen.getByTestId('grant-points-submit-button')
      await user.click(submitButton)

      const confirmButton = await screen.findByTestId('grant-points-confirm-button')
      await user.click(confirmButton)

      await waitFor(() => {
        expect(toast.success).toHaveBeenCalled()
      })
    })

    it('returns to form when cancel is clicked in confirmation dialog', async () => {
      renderDialog()
      const user = await fillValidForm()

      const submitButton = screen.getByTestId('grant-points-submit-button')
      await user.click(submitButton)

      expect(screen.getByTestId('grant-points-confirm-dialog')).toBeInTheDocument()

      const cancelButtons = screen.getAllByRole('button', { name: /cancel/i })
      const confirmDialogCancelButton = cancelButtons[cancelButtons.length - 1]
      await user.click(confirmDialogCancelButton)

      await waitFor(() => {
        expect(screen.queryByTestId('grant-points-confirm-dialog')).not.toBeInTheDocument()
      })
      expect(screen.getByTestId('grant-points-form-dialog')).toBeInTheDocument()
    })
  })

  describe('successful submission', () => {
    it('calls toast.success and onOpenChange(false)', async () => {
      const onOpenChange = vi.fn()
      renderDialog({ onOpenChange })
      const user = await fillValidForm()

      const submitButton = screen.getByTestId('grant-points-submit-button')
      await user.click(submitButton)

      const confirmButton = await screen.findByTestId('grant-points-confirm-button')
      await user.click(confirmButton)

      await waitFor(() => {
        expect(toast.success).toHaveBeenCalledWith(expect.stringContaining('Successfully granted'))
      })
      expect(onOpenChange).toHaveBeenCalledWith(false)
    })
  })

  describe('server error handling', () => {
    it.each([
      { status: 403, message: 'Insufficient permissions' },
      { status: 500, message: 'Internal server error' },
    ])(
      'shows inline error alert for $status and keeps dialog open',
      async ({ status, message }) => {
        server.use(createGrantPointsErrorHandler(status, message))
        renderDialog()
        const user = await fillValidForm()

        const submitButton = screen.getByTestId('grant-points-submit-button')
        await user.click(submitButton)

        const confirmButton = await screen.findByTestId('grant-points-confirm-button')
        await user.click(confirmButton)

        const errorAlert = await screen.findByTestId('grant-points-error-message')
        expect(errorAlert).toBeInTheDocument()

        expect(screen.getByTestId('grant-points-form-dialog')).toBeInTheDocument()
      }
    )
  })

  describe('permission gating', () => {
    it('shows permission denied message when user lacks points.manage', () => {
      mockPermissionDenied()
      renderDialog()

      expect(screen.getByText(/do not have permission to grant points/i)).toBeInTheDocument()
    })
  })
})
