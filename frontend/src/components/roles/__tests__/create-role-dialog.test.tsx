import { describe, it, expect, afterEach, vi } from 'vitest'
import { render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { CreateRoleDialog } from '../create-role-dialog'
import type { ClientAppItem } from '@/lib/api-generated'

const mockCreateRole = vi.fn().mockResolvedValue({ data: { id: 'role-1', name: 'test-role' } })
const mockListClientApps = vi.fn()

vi.mock('@/lib/api-generated', () => ({
  createRole: (...args: unknown[]) => mockCreateRole(...args),
  listClientApps: (...args: unknown[]) => mockListClientApps(...args),
}))

vi.mock('sonner', () => ({
  toast: { success: vi.fn(), error: vi.fn() },
}))

vi.mock('@/stores/auth-store', () => ({
  useRealmId: () => 'realm-1',
}))

function makeClientApp(overrides: Partial<ClientAppItem>): ClientAppItem {
  return {
    allowedOrigins: [],
    browserRefreshAbsoluteTtlSeconds: 0,
    clientId: '',
    enabled: true,
    id: '',
    name: '',
    ...overrides,
  } as ClientAppItem
}

const consoleApp = makeClientApp({
  id: 'app-console',
  name: 'Admin Client App',
  clientId: 'admin-web-console',
})
const mobileApp = makeClientApp({
  id: 'app-mobile',
  name: 'Mobile App',
  clientId: 'mobile-app-client',
})

function renderDialog() {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  })
  return render(
    <QueryClientProvider client={queryClient}>
      <CreateRoleDialog open={true} onOpenChange={vi.fn()} realmId="realm-1" />
    </QueryClientProvider>
  )
}

async function fillAndSubmit(roleName: string) {
  await userEvent.type(screen.getByTestId('role-create-name-input'), roleName)
  await userEvent.click(screen.getByTestId('role-create-submit-button'))
}

describe('CreateRoleDialog client namespace selection (permissions.md §7)', () => {
  afterEach(() => {
    vi.clearAllMocks()
  })

  it('GIVEN no explicit selection WHEN creating a role THEN it lands in the admin-web-console namespace', async () => {
    // INTENT: client_id 是管理命名空间；默认必须保持控制台命名空间，否则存量建角流程被静默改变。
    mockListClientApps.mockResolvedValue({
      data: { items: [consoleApp, mobileApp], page: 0, pageSize: 100, total: 2 },
    })
    renderDialog()

    await fillAndSubmit('console-role')

    await waitFor(() =>
      expect(mockCreateRole).toHaveBeenCalledWith(
        expect.objectContaining({
          body: expect.objectContaining({ clientId: 'admin-web-console', name: 'console-role' }),
        })
      )
    )
  })

  it('GIVEN another client app is selected WHEN creating a role THEN it lands in that client namespace', async () => {
    // INTENT: 提交的 clientId 必须来自所选应用，而非硬编码。
    mockListClientApps.mockResolvedValue({
      data: { items: [consoleApp, mobileApp], page: 0, pageSize: 100, total: 2 },
    })
    renderDialog()

    await userEvent.click(await screen.findByTestId('client-app-selector-trigger'))
    await userEvent.click(await screen.findByRole('option', { name: /Mobile App/ }))
    await fillAndSubmit('mobile-role')

    await waitFor(() =>
      expect(mockCreateRole).toHaveBeenCalledWith(
        expect.objectContaining({
          body: expect.objectContaining({ clientId: 'mobile-app-client', name: 'mobile-role' }),
        })
      )
    )
  })

  it('GIVEN the client app list fails to load WHEN creating a role THEN the selector is hidden and the console namespace is used', async () => {
    // INTENT: roles.manage 持有者可能没有 clients.view；降级时建角仍可用，且不提交空 clientId。
    mockListClientApps.mockRejectedValue(new Error('403 Forbidden'))
    renderDialog()

    expect(screen.queryByTestId('client-app-selector-trigger')).not.toBeInTheDocument()
    await fillAndSubmit('fallback-role')

    await waitFor(() =>
      expect(mockCreateRole).toHaveBeenCalledWith(
        expect.objectContaining({
          body: expect.objectContaining({ clientId: 'admin-web-console' }),
        })
      )
    )
  })

  it('GIVEN the client app list resolves after typing WHEN the list renders THEN already-typed fields must not be reset', async () => {
    // INTENT: defaultValues 引用不稳定会在慢网络下静默清空已填字段（e2e roles-client-ns-1211）。
    let resolveList: (value: { data: { items: ClientAppItem[] } }) => void = () => {}
    mockListClientApps.mockReturnValue(
      new Promise((resolve) => {
        resolveList = resolve
      })
    )
    renderDialog()

    await userEvent.type(screen.getByTestId('role-create-name-input'), 'typed-role')
    await userEvent.type(screen.getByTestId('role-create-description-input'), 'typed description')
    resolveList({
      data: { items: [consoleApp, mobileApp], page: 0, pageSize: 100, total: 2 },
    })
    await screen.findByTestId('client-app-selector-trigger')

    expect(screen.getByTestId('role-create-name-input')).toHaveValue('typed-role')
    expect(screen.getByTestId('role-create-description-input')).toHaveValue('typed description')
  })
})
