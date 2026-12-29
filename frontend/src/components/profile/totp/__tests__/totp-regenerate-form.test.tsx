import { describe, it, expect, afterEach, vi } from 'vitest'
import { render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { TotpRegenerateForm } from '../totp-regenerate-form'

// UX-01: TOTP 重新生成被拒时 onSuccess 曾读取 data.secret 抛 TypeError；
// TOTP 验证被拒时仍回调 onSuccess，界面按“验证通过”继续，而服务端并未启用。
// 两条路径都必须停在当前步骤并给出错误。

const mockObtainReauthToken = vi.fn()
const mockRegenerate = vi.fn()
const mockVerify = vi.fn()

vi.mock('@/lib/reauth-flow', () => ({
  obtainReauthToken: (...args: unknown[]) => mockObtainReauthToken(...args),
}))

vi.mock('@/lib/api-generated', () => ({
  handleRegenerateTotp: (...args: unknown[]) => mockRegenerate(...args),
  handleVerifyTotpSetup: (...args: unknown[]) => mockVerify(...args),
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
  const onSuccess = vi.fn()
  render(
    <QueryClientProvider client={createTestQueryClient()}>
      <TotpRegenerateForm onSuccess={onSuccess} onCancel={vi.fn()} />
    </QueryClientProvider>
  )
  return { onSuccess }
}

describe('TotpRegenerateForm — 被拒时不推进流程（UX-01）', () => {
  const user = userEvent.setup({ delay: null })

  afterEach(() => {
    vi.clearAllMocks()
  })

  beforeEach(() => {
    mockObtainReauthToken.mockResolvedValue('reauth-ticket')
  })

  it('GIVEN 重新生成请求失败 WHEN 提交密码 THEN 停在确认步骤且不抛 TypeError', async () => {
    mockRegenerate.mockResolvedValue({
      data: undefined,
      error: { status: 500, code: 'internal', message: 'Storage unavailable' },
    })
    renderForm()

    await user.type(screen.getByTestId('totp-regenerate-password-input'), 'my-password')
    await user.click(screen.getByTestId('totp-regenerate-submit-button'))

    await waitFor(() => expect(toast.error).toHaveBeenCalled())
    expect(toast.success).not.toHaveBeenCalled()
    expect(screen.getByTestId('totp-regenerate-form-confirm')).toBeInTheDocument()
    expect(screen.queryByTestId('totp-regenerate-form-verify')).not.toBeInTheDocument()
  })

  it('GIVEN 新密钥验证被后端拒绝 WHEN 提交验证码 THEN 不调用 onSuccess 且停在验证步骤', async () => {
    mockRegenerate.mockResolvedValue({
      data: {
        secret: 'NEWSECRET',
        qrCodeUrl: 'otpauth://x',
        backupCodes: ['111111', '222222'],
        tempToken: 'temp-1',
      },
      error: undefined,
    })
    mockVerify.mockResolvedValue({
      data: undefined,
      error: { status: 422, code: 'bad_code', message: 'Invalid verification code' },
    })
    const { onSuccess } = renderForm()

    await user.type(screen.getByTestId('totp-regenerate-password-input'), 'my-password')
    await user.click(screen.getByTestId('totp-regenerate-submit-button'))

    const codeInput = await screen.findByTestId('totp-regenerate-verify-code-input')
    await user.type(codeInput, '000000')
    await user.click(screen.getByTestId('totp-regenerate-verify-button'))

    await waitFor(() => expect(toast.error).toHaveBeenCalled())
    expect(onSuccess).not.toHaveBeenCalled()
    expect(screen.getByTestId('totp-regenerate-form-verify')).toBeInTheDocument()
  })
})
