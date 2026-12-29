/**
 * UX-05: 重新生成 Client Secret 原来只是编辑表单里的一个普通开关，随“保存更改”
 * 一起提交——一次点击就作废当前密钥、断连所有集成方，没有确认也没有撤销。
 * 现在提交前必须先出现写明应用名与后果的确认框；取消则不提交。
 */
import { describe, it, expect, afterEach, vi } from 'vitest'
import { render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { ClientAppFormPage } from '../client-app-form-page'
import type { ClientAppItem } from '@/lib/api-generated'

const mockUpdateClientApp = vi.fn()
const mockCreateClientApp = vi.fn()

vi.mock('@/lib/api-generated', () => ({
  updateClientApp: (...args: unknown[]) => mockUpdateClientApp(...args),
  createClientApp: (...args: unknown[]) => mockCreateClientApp(...args),
}))

vi.mock('@tanstack/react-router', () => ({
  useNavigate: () => vi.fn(),
  useBlocker: () => ({ status: 'idle', proceed: undefined, reset: undefined }),
}))

vi.mock('@/lib/realm-routing', () => ({
  useResolvedRealmContext: () => ({ realmId: 'realm-1' }),
  realmPath: (_ctx: unknown, path: string) => path,
}))

vi.mock('@/data/query-options', () => ({
  queryKeys: {
    clientAppsList: (realmId: string) => ['client-apps', realmId],
    clientApp: (realmId: string, id: string) => ['client-app', realmId, id],
    phoneLoginStatus: (realmId: string) => ['phone-login-status', realmId],
    userPhoneStatus: () => ['user-phone-status'],
  },
}))

vi.mock('sonner', () => ({
  toast: { success: vi.fn(), error: vi.fn() },
}))

function makeClientApp(): ClientAppItem {
  return {
    id: 'app-1',
    clientId: 'test-client',
    name: 'Test App',
    description: '',
    redirectUris: ['https://app.example.com/callback'],
    iconUrl: '',
    enabled: true,
    browserRefreshAbsoluteTtlSeconds: 86400,
    allowedOrigins: [],
    deviceCodeGrantEnabled: false,
    isSystemBuiltin: false,
  } as ClientAppItem
}

function renderPage() {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  })
  return render(
    <QueryClientProvider client={queryClient}>
      <ClientAppFormPage mode="edit" realmId="realm-1" clientApp={makeClientApp()} />
    </QueryClientProvider>
  )
}

describe('ClientAppFormPage — 轮换密钥必须先确认（UX-05）', () => {
  const user = userEvent.setup({ delay: null })

  afterEach(() => {
    vi.clearAllMocks()
  })

  async function enableRegenerateAndSave() {
    await user.click(await screen.findByTestId('tab-security'))
    await user.click(screen.getByTestId('regenerate-secret-switch'))
    await user.click(screen.getByTestId('submit-button'))
  }

  it('GIVEN 开启轮换开关并保存 THEN 先出现写明应用名与后果的确认框，不直接提交', async () => {
    renderPage()
    await enableRegenerateAndSave()

    const dialog = await screen.findByTestId('regenerate-secret-dialog')
    expect(dialog).toBeInTheDocument()
    expect(dialog).toHaveTextContent('Test App')
    expect(mockUpdateClientApp).not.toHaveBeenCalled()
  })

  it('GIVEN 确认框出现后点取消 THEN 不提交，输入与开关保留', async () => {
    renderPage()
    await enableRegenerateAndSave()
    await screen.findByTestId('regenerate-secret-dialog')

    await user.click(screen.getByTestId('cancel-regenerate-button'))

    await waitFor(() =>
      expect(screen.queryByTestId('regenerate-secret-dialog')).not.toBeInTheDocument()
    )
    expect(mockUpdateClientApp).not.toHaveBeenCalled()
    // 开关仍处于开启状态；切回 basic 页签确认表单输入未被重置。
    expect(screen.getByTestId('regenerate-secret-switch')).toBeChecked()
    await user.click(screen.getByTestId('tab-basic'))
    expect(screen.getByTestId('client-app-name-input')).toHaveValue('Test App')
  })

  it('GIVEN 用户在确认框中确认 THEN 以 regenerateSecret=true 提交', async () => {
    mockUpdateClientApp.mockResolvedValue({ data: makeClientApp(), error: undefined })
    renderPage()
    await enableRegenerateAndSave()
    await screen.findByTestId('regenerate-secret-dialog')

    await user.click(screen.getByTestId('confirm-regenerate-button'))

    await waitFor(() => expect(mockUpdateClientApp).toHaveBeenCalled())
    expect(mockUpdateClientApp).toHaveBeenCalledWith(
      expect.objectContaining({
        body: expect.objectContaining({ regenerateSecret: true }),
      })
    )
    expect(mockCreateClientApp).not.toHaveBeenCalled()
  })
})
