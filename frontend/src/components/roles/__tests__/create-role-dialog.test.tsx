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
    // INTENT: client_id 是管理命名空间而非授权边界；默认必须保持控制台
    // 命名空间，否则存量建角流程（内置角色同命名空间、e2e、审计）会被静默改变。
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
    // INTENT: 角色页需能为 realm 内其它 Client App 定义角色（列表已展示
    // 跨 client 角色）；提交的 clientId 必须来自所选应用，而非硬编码。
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
    // INTENT: roles.manage 持有者可能没有 clients.view；降级时建角必须仍可用，
    // 且不能因缺少选择而提交空 clientId（后端要求非空）。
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
    // INTENT: 选择器的数据在对话框打开后异步到达，会触发本组件重渲染；
    // 共享对话框按 defaultValues 引用变化执行 form.reset()。若引用不稳定，
    // 慢网络下用户已填的名称/描述会被静默清空（e2e run roles-client-ns-1211 捕获）。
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
