/**
 * API Keys 页删除确认框流程（UX-03）。
 *
 * 关闭只能发生在 mutation onSuccess：失败或进行中时对话框保持打开，
 * 否则用户以为已删除而密钥仍在生效。
 */
import { describe, it, expect, afterEach, vi, beforeEach } from 'vitest'
import { render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import type { ReactNode } from 'react'

const mockListApiKeys = vi.fn()
const mockDeleteApiKey = vi.fn()

vi.mock('@/lib/api-generated', () => ({
  listApiKeys: (...args: unknown[]) => mockListApiKeys(...args),
  deleteApiKey: (...args: unknown[]) => mockDeleteApiKey(...args),
}))

vi.mock('@/hooks/use-permission', () => ({
  usePermission: () => ({ hasPermission: () => true }),
}))

vi.mock('@tanstack/react-router', () => ({
  createFileRoute: () => {
    const routeObj = { useParams: () => ({ realmId: 'realm-1' }) }
    return (config: Record<string, unknown>) => ({ ...routeObj, ...config })
  },
  useNavigate: () => vi.fn(),
}))

vi.mock('@/lib/realm-routing', () => ({
  realmPath: (_ctx: unknown, path: string) => path,
  useCurrentSearch: () => ({ page: 0, pageSize: 20 }),
  useResolvedRealmContext: () => ({ realmId: 'realm-1' }),
}))

vi.mock('@/components/api-keys/api-key-table', () => ({
  ApiKeyTable: ({ onDelete }: { onDelete: (key: { id: string; name: string }) => void }) => (
    <button data-testid="trigger-delete" onClick={() => onDelete({ id: 'key-1', name: 'ci-key' })}>
      delete
    </button>
  ),
}))

vi.mock('@/components/shared', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/components/shared')>()
  return {
    ...actual,
    PageHeader: ({ title, headingTestId }: { title: string; headingTestId?: string }) => (
      <h1 data-testid={headingTestId ?? 'heading'}>{title}</h1>
    ),
    ListPagination: () => <div data-testid="pagination" />,
    AccessDenied: ({ message }: { message?: string }) => <div>{message}</div>,
  }
})

vi.mock('sonner', () => ({
  toast: { success: vi.fn(), error: vi.fn() },
}))

import { toast } from 'sonner'
import { ApiKeysPage } from '../index'

function makeKeyItem() {
  return {
    id: 'key-1',
    name: 'ci-key',
    enabled: true,
    createdAt: '2026-01-01T00:00:00Z',
    updatedAt: '2026-01-01T00:00:00Z',
  }
}

function renderPage() {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  })
  return render(
    <QueryClientProvider client={queryClient}>
      <ApiKeysPage />
    </QueryClientProvider>
  )
}

function setupList() {
  mockListApiKeys.mockResolvedValue({
    data: { items: [makeKeyItem()], page: 0, pageSize: 20, total: 1 },
    error: undefined,
  })
}

describe('ApiKeysPage — 删除确认框只随请求结果关闭（UX-03）', () => {
  const user = userEvent.setup({ delay: null })

  beforeEach(() => {
    setupList()
  })

  afterEach(() => {
    vi.clearAllMocks()
  })

  it('GIVEN 删除请求进行中 WHEN 点击确认 THEN 对话框保持打开并显示进行中状态', async () => {
    let resolveDelete: (value: { data?: unknown; error?: undefined }) => void = () => {}
    mockDeleteApiKey.mockReturnValue(
      new Promise((resolve) => {
        resolveDelete = resolve
      })
    )
    renderPage()
    await screen.findByTestId('trigger-delete')

    await user.click(screen.getByTestId('trigger-delete'))
    const confirmButton = screen.getByTestId('confirm-delete-button')
    await user.click(confirmButton)

    expect(mockDeleteApiKey).toHaveBeenCalled()
    expect(screen.getByTestId('delete-confirmation-dialog')).toBeInTheDocument()
    expect(confirmButton).toBeDisabled()
    expect(confirmButton).toHaveTextContent(/\.\.\./)

    resolveDelete({ data: undefined, error: undefined })
    await waitFor(() => expect(toast.success).toHaveBeenCalled())
    await waitFor(() =>
      expect(screen.queryByTestId('delete-confirmation-dialog')).not.toBeInTheDocument()
    )
  })

  it('GIVEN 删除请求失败 WHEN 点击确认 THEN 对话框仍在并显示错误，不提示成功', async () => {
    mockDeleteApiKey.mockResolvedValue({
      data: undefined,
      error: { status: 403, code: 'forbidden', message: 'Not allowed' },
    })
    renderPage()
    await screen.findByTestId('trigger-delete')

    await user.click(screen.getByTestId('trigger-delete'))
    await user.click(screen.getByTestId('confirm-delete-button'))

    await waitFor(() => expect(toast.error).toHaveBeenCalled())
    expect(toast.success).not.toHaveBeenCalled()
    expect(screen.getByTestId('delete-confirmation-dialog')).toBeInTheDocument()
  })
})
