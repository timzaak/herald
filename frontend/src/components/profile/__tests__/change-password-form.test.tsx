import { describe, it, expect, afterEach, vi } from 'vitest'
import { render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { ChangePasswordForm } from '../change-password-form'

// UX-01: 修改密码失败（旧密码错、422 校验、网络断）时，表单曾被无条件清空——
// 用户失去了正在输入的新密码，且看到的仍是成功路径。失败必须保留输入并报错。

const mockObtainReauthToken = vi.fn()
const mockChangeUserPassword = vi.fn()

vi.mock('@/lib/reauth-flow', () => ({
  obtainReauthToken: (...args: unknown[]) => mockObtainReauthToken(...args),
}))

vi.mock('@/lib/api-generated', () => ({
  changeUserPassword: (...args: unknown[]) => mockChangeUserPassword(...args),
}))

vi.mock('sonner', () => ({
  toast: { success: vi.fn(), error: vi.fn() },
}))

import { toast } from 'sonner'

function createTestQueryClient() {
  return new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  })
}

function renderForm() {
  return render(
    <QueryClientProvider client={createTestQueryClient()}>
      <ChangePasswordForm />
    </QueryClientProvider>
  )
}

async function fillAndSubmit(oldPass: string, newPass: string) {
  await userEvent.type(screen.getByTestId('change-password-old-input'), oldPass)
  await userEvent.type(screen.getByTestId('change-password-new-input'), newPass)
  await userEvent.type(screen.getByTestId('change-password-confirm-input'), newPass)
  await userEvent.click(screen.getByTestId('change-password-submit-button'))
}

describe('ChangePasswordForm — 失败保留输入（UX-01）', () => {
  const user = userEvent.setup({ delay: null })

  afterEach(() => {
    vi.clearAllMocks()
  })

  beforeEach(() => {
    mockObtainReauthToken.mockResolvedValue('reauth-ticket')
  })

  it('GIVEN 后端拒绝修改 WHEN 提交 THEN 表单不被清空且出现错误', async () => {
    mockChangeUserPassword.mockResolvedValue({
      data: undefined,
      error: { status: 400, code: 'wrong_password', message: 'Current password is incorrect' },
    })
    renderForm()

    await fillAndSubmit('old-secret', 'NewPassw0rd!')

    await waitFor(() => expect(toast.error).toHaveBeenCalled())
    expect(toast.success).not.toHaveBeenCalled()
    expect(screen.getByTestId('change-password-old-input')).toHaveValue('old-secret')
    expect(screen.getByTestId('change-password-new-input')).toHaveValue('NewPassw0rd!')
    expect(screen.getByTestId('change-password-confirm-input')).toHaveValue('NewPassw0rd!')
  })

  it('GIVEN 修改成功 WHEN 提交 THEN 清空表单并提示成功', async () => {
    mockChangeUserPassword.mockResolvedValue({ data: {}, error: undefined })
    renderForm()

    await fillAndSubmit('old-secret', 'NewPassw0rd!')

    await waitFor(() => expect(toast.success).toHaveBeenCalled())
    await waitFor(() => {
      expect(screen.getByTestId('change-password-old-input')).toHaveValue('')
      expect(screen.getByTestId('change-password-new-input')).toHaveValue('')
    })
  })
})
