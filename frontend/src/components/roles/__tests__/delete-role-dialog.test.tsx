import { describe, it, expect, afterEach, vi } from 'vitest'
import { render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { DeleteRoleDialog } from '../delete-role-dialog'
import type { RoleResponse } from '@/lib/api-generated'

// UX-01: 生成的 SDK 默认不抛错，失败时 resolve { error }。
// 删除角色失败（409/网络）绝不能提示成功或关闭对话框——用户会以为记录已删，
// 而角色仍在，后续授权引用全部悬空。

const mockDeleteRole = vi.fn()

vi.mock('@/lib/api-generated', () => ({
  deleteRole: (...args: unknown[]) => mockDeleteRole(...args),
}))

vi.mock('sonner', () => ({
  toast: { success: vi.fn(), error: vi.fn() },
}))

vi.mock('@/stores/auth-store', () => ({
  useRealmId: () => 'realm-1',
}))

import { toast } from 'sonner'

function makeRole(overrides: Partial<RoleResponse> = {}): RoleResponse {
  return {
    clientId: 'admin-web-console',
    description: null,
    id: 'role-1',
    isBuiltin: false,
    name: 'editor',
    realmId: 'realm-1',
    ...overrides,
  }
}

function renderDialog(onOpenChange: (open: boolean) => void) {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  })
  return render(
    <QueryClientProvider client={queryClient}>
      <DeleteRoleDialog
        open={true}
        onOpenChange={onOpenChange}
        role={makeRole()}
        realmId="realm-1"
      />
    </QueryClientProvider>
  )
}

describe('DeleteRoleDialog — 失败不得伪装成成功（UX-01）', () => {
  const user = userEvent.setup({ delay: null })

  afterEach(() => {
    vi.clearAllMocks()
  })

  it('GIVEN 后端以 409 拒绝删除 WHEN 确认删除 THEN 不提示成功、对话框保持打开', async () => {
    mockDeleteRole.mockResolvedValue({
      data: undefined,
      error: { status: 409, code: 'role_in_use', message: 'Role is still assigned' },
    })
    const onOpenChange = vi.fn()
    renderDialog(onOpenChange)

    await user.click(screen.getByTestId('role-delete-confirm-button'))

    await waitFor(() => expect(mockDeleteRole).toHaveBeenCalled())
    await waitFor(() => expect(toast.error).toHaveBeenCalled())
    expect(toast.success).not.toHaveBeenCalled()
    expect(onOpenChange).not.toHaveBeenCalledWith(false)
  })

  it('GIVEN 请求网络失败 WHEN 确认删除 THEN 出现可读错误且对话框保持打开', async () => {
    mockDeleteRole.mockRejectedValue(new Error('Network request failed'))
    const onOpenChange = vi.fn()
    renderDialog(onOpenChange)

    await user.click(screen.getByTestId('role-delete-confirm-button'))

    await waitFor(() => expect(toast.error).toHaveBeenCalled())
    expect(toast.success).not.toHaveBeenCalled()
    expect(onOpenChange).not.toHaveBeenCalledWith(false)
    expect(screen.getByTestId('role-delete-confirm-button')).toBeInTheDocument()
  })

  it('GIVEN 删除成功 WHEN 确认删除 THEN 提示带角色名并关闭对话框', async () => {
    mockDeleteRole.mockResolvedValue({ data: undefined, error: undefined })
    const onOpenChange = vi.fn()
    renderDialog(onOpenChange)

    await user.click(screen.getByTestId('role-delete-confirm-button'))

    await waitFor(() =>
      expect(toast.success).toHaveBeenCalledWith(expect.stringContaining('editor'))
    )
    await waitFor(() => expect(onOpenChange).toHaveBeenCalledWith(false))
  })
})
