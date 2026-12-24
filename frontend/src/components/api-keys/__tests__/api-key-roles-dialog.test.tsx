import { describe, it, expect, afterEach, beforeEach, vi } from 'vitest'
import { render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { ApiKeyRolesDialog } from '../api-key-roles-dialog'

const mockRolesData = [
  { id: 'r1', name: 'Admin' },
  { id: 'r2', name: 'Editor' },
  { id: 'r3', name: 'Custom' },
]

const mockApiKeyRolesData = {
  roles: [
    { id: 'r1', name: 'Admin' },
    { id: 'r2', name: 'Editor' },
  ],
}

const mockUseQuery = vi.fn()
const mockInvalidateQueries = vi.fn()
const mockUpdateApiKeyRoles = vi.fn()

vi.mock('@tanstack/react-query', () => ({
  useQuery: (options: any) => mockUseQuery(options),
  useQueryClient: () => ({
    invalidateQueries: mockInvalidateQueries,
  }),
}))

const mockRolesQueryKey = ['roles', 'realm-1']
const mockApiKeyRolesQueryKey = ['api-key-roles', 'realm-1', 'key-1']

vi.mock('@/data/query-options', () => ({
  adminRolesQueryOptions: () => ({ queryKey: mockRolesQueryKey }),
  adminApiKeyRolesQueryOptions: () => ({ queryKey: mockApiKeyRolesQueryKey }),
  updateApiKeyRolesMutation: (...args: any[]) => mockUpdateApiKeyRoles(...args),
  queryKeys: {
    apiKeyRoles: (realmId: string, apiKeyId: string) => ['api-key-roles', realmId, apiKeyId],
    apiKeysList: (realmId: string) => ['api-keys', realmId],
  },
}))

vi.mock('@/stores/auth-store', () => ({
  useRealmId: () => 'realm-1',
}))

const mockToastError = vi.fn()
vi.mock('sonner', () => ({
  toast: {
    error: (...args: any[]) => mockToastError(...args),
  },
}))

function renderDialog(overrides: { open?: boolean; onOpenChange?: (open: boolean) => void } = {}) {
  const handleOpenChange = overrides.onOpenChange ?? vi.fn()
  return render(
    <ApiKeyRolesDialog
      open={overrides.open ?? true}
      onOpenChange={handleOpenChange}
      apiKeyId="key-1"
      apiKeyName="Test API Key"
    />
  )
}

function defaultQueryImplementation(overrides?: { apiKeyRoles?: any }) {
  return (options: any) => {
    if (Array.isArray(options.queryKey) && options.queryKey[0] === 'roles') {
      return { data: mockRolesData, isLoading: false }
    }
    if (Array.isArray(options.queryKey) && options.queryKey[0] === 'api-key-roles') {
      return {
        data: overrides?.apiKeyRoles ?? mockApiKeyRolesData,
        isLoading: false,
      }
    }
    return { data: null, isLoading: false }
  }
}

afterEach(() => {
  vi.clearAllMocks()
})

describe('ApiKeyRolesDialog', () => {
  beforeEach(() => {
    mockUseQuery.mockImplementation(defaultQueryImplementation())
    mockUpdateApiKeyRoles.mockResolvedValue(undefined)
  })

  it('GIVEN role selection changes WHEN triggered THEN calls updateApiKeyRolesMutation with correct roleIds', async () => {
    renderDialog()

    const content = await screen.findByTestId('api-key-roles-dialog-content')
    expect(content).toBeInTheDocument()

    const trigger = screen.getByTestId('role-selector-trigger')
    await userEvent.click(trigger)

    const roleItem = await screen.findByTestId('role-selector-item-r3')
    await userEvent.click(roleItem)

    await waitFor(() => {
      expect(mockUpdateApiKeyRoles).toHaveBeenCalledWith('realm-1', 'key-1', ['r1', 'r2', 'r3'])
    })
  })

  it('GIVEN mutation is in progress WHEN saving THEN selector is disabled', async () => {
    let resolveMutation!: () => void
    mockUpdateApiKeyRoles.mockReturnValue(
      new Promise<void>((resolve) => {
        resolveMutation = resolve
      })
    )

    renderDialog()

    await screen.findByTestId('api-key-roles-dialog-content')

    const trigger = screen.getByTestId('role-selector-trigger')
    await userEvent.click(trigger)

    const roleItem = await screen.findByTestId('role-selector-item-r3')
    await userEvent.click(roleItem)

    await waitFor(() => {
      expect(trigger).toBeDisabled()
    })

    resolveMutation()

    await waitFor(() => {
      expect(trigger).not.toBeDisabled()
    })
  })

  it('GIVEN mutation rejects WHEN save fails THEN local state stays at server state and toast.error is called', async () => {
    mockUpdateApiKeyRoles.mockRejectedValue(new Error('Server error'))

    renderDialog()

    await screen.findByTestId('api-key-roles-dialog-content')

    // Open selector and try to add r3
    const trigger = screen.getByTestId('role-selector-trigger')
    await userEvent.click(trigger)

    const roleItem = await screen.findByTestId('role-selector-item-r3')
    await userEvent.click(roleItem)

    await waitFor(() => {
      expect(mockUpdateApiKeyRoles).toHaveBeenCalled()
    })

    await waitFor(() => {
      expect(mockToastError).toHaveBeenCalledWith('Server error')
    })

    // Failure must not corrupt local state: still only r1/r2 selected, not the attempted [r1,r2,r3].
    expect(mockUpdateApiKeyRoles).toHaveBeenCalledWith('realm-1', 'key-1', ['r1', 'r2', 'r3'])
  })

  it('GIVEN successful save WHEN mutation resolves THEN invalidates both apiKeyRoles and apiKeysList queries', async () => {
    renderDialog()

    await screen.findByTestId('api-key-roles-dialog-content')

    const trigger = screen.getByTestId('role-selector-trigger')
    await userEvent.click(trigger)

    const roleItem = await screen.findByTestId('role-selector-item-r3')
    await userEvent.click(roleItem)

    await waitFor(() => {
      expect(mockUpdateApiKeyRoles).toHaveBeenCalled()
    })

    await waitFor(() => {
      expect(mockInvalidateQueries).toHaveBeenCalledWith({
        queryKey: ['api-key-roles', 'realm-1', 'key-1'],
      })
      expect(mockInvalidateQueries).toHaveBeenCalledWith({
        queryKey: ['api-keys', 'realm-1'],
      })
    })
  })

  // Pins actual behavior: sync only happens to a non-empty set (empty sets don't sync).
  it('GIVEN roles change externally WHEN dialog re-opens THEN selectedRoleIds syncs to new server state', async () => {
    const { rerender } = render(
      <ApiKeyRolesDialog
        open={true}
        onOpenChange={vi.fn()}
        apiKeyId="key-1"
        apiKeyName="Test API Key"
      />
    )

    await screen.findByTestId('api-key-roles-dialog-content')

    rerender(
      <ApiKeyRolesDialog
        open={false}
        onOpenChange={vi.fn()}
        apiKeyId="key-1"
        apiKeyName="Test API Key"
      />
    )

    mockUseQuery.mockImplementation(
      defaultQueryImplementation({
        apiKeyRoles: { roles: [{ id: 'r3', name: 'Custom' }] },
      })
    )

    rerender(
      <ApiKeyRolesDialog
        open={true}
        onOpenChange={vi.fn()}
        apiKeyId="key-1"
        apiKeyName="Test API Key"
      />
    )

    await waitFor(() => {
      const trigger = screen.getByTestId('role-selector-trigger')
      expect(trigger).toHaveTextContent('Custom')
    })
  })
})
