import { vi, it, expect, beforeEach } from 'vitest'
import { fireEvent, screen, waitFor } from '@testing-library/react'
import { render } from '@testing-library/react'
import { createTestQueryClient } from '@/test/utils/render'
import { QueryClientProvider } from '@tanstack/react-query'
import { DeviceVerificationView } from '../device-verification-view'
const api = vi.hoisted(() => ({
  deviceVerify: vi.fn(),
  deviceConfirm: vi.fn(),
  handleBeginReauth: vi.fn(),
  handleVerifyReauth: vi.fn(),
}))
vi.mock('@/lib/api-generated', () => api)
vi.mock('@/data/query-options', () => ({
  publicConfigQueryOptions: () => ({ queryKey: ['config'], queryFn: async () => ({}) }),
}))
vi.mock('@/lib/realm-routing', () => ({
  useResolvedRealmContext: () => ({ realmId: 'acme' }),
  realmPath: (_: unknown, p: string) => p,
}))
beforeEach(() => {
  vi.clearAllMocks()
  api.deviceVerify.mockResolvedValue({ data: { client_app_name: 'TV' } })
  api.deviceConfirm.mockResolvedValue({ error: { code: 'EIC_MFA_STEP_UP_REQUIRED' } })
  api.handleBeginReauth.mockResolvedValue({ data: { availableFactors: ['password', 'totp'] } })
})
async function request() {
  const client = createTestQueryClient()
  const result = render(<DeviceVerificationView realmId="acme" initialCode="BCDFGHJK" />, {
    wrapper: ({ children }) => (
      <QueryClientProvider client={client}>{children}</QueryClientProvider>
    ),
  })
  fireEvent.click(await screen.findByTestId('device-authorize-button'))
  return result
}
async function verify() {
  fireEvent.change(await screen.findByTestId('sso-reauth-totp-input'), {
    target: { value: '123456' },
  })
  fireEvent.click(screen.getByTestId('sso-reauth-verify-button'))
}
it('retries only the original device with the verified one-time ticket', async () => {
  api.handleVerifyReauth.mockResolvedValue({ data: { reauthToken: 'one-time' } })
  await request()
  await verify()
  await waitFor(() => expect(api.deviceConfirm).toHaveBeenCalledTimes(2))
  expect(api.deviceConfirm).toHaveBeenLastCalledWith({
    path: { realmId: 'acme' },
    body: { user_code: 'BCDF-GHJK', approved: true, reauthToken: 'one-time' },
  })
})
it('keeps enrollment separate from approval', async () => {
  api.deviceConfirm.mockResolvedValue({ error: { code: 'EIC_MFA_ENROLLMENT_REQUIRED' } })
  await request()
  expect(await screen.findByText('Security settings')).toBeVisible()
  expect(api.deviceConfirm).toHaveBeenCalledOnce()
})
it('does not retry on cancellation or a failed verification', async () => {
  api.handleVerifyReauth.mockResolvedValue({ error: { status: 401 } })
  await request()
  await verify()
  await screen.findByTestId('sso-reauth-error-message')
  fireEvent.click(screen.getByTestId('sso-reauth-cancel-button'))
  expect(api.deviceConfirm).toHaveBeenCalledOnce()
})
it('ignores a ticket arriving after switching device codes', async () => {
  let finish!: (value: unknown) => void
  api.handleVerifyReauth.mockImplementation(
    () =>
      new Promise((resolve) => {
        finish = resolve
      })
  )
  const { rerender } = await request()
  await verify()
  await waitFor(() => expect(api.handleVerifyReauth).toHaveBeenCalledOnce())
  rerender(<DeviceVerificationView realmId="acme" initialCode="LMNPQRST" />)
  finish({ data: { reauthToken: 'late' } })
  await screen.findByTestId('device-authorize-button')
  expect(api.deviceConfirm).toHaveBeenCalledOnce()
})
