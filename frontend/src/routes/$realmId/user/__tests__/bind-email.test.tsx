/**
 * @vitest-environment jsdom
 *
 * Bind-email page flow tests: the placeholder account's first-mailbox send
 * (no reauth step — the backend substitutes session freshness), the sent
 * panel, and the two dead-end escapes (stale session → re-login,
 * unconfigured mail channel → contact-admin + logout). The gate
 * that funnels users here is covered by root-email-completion-gate.test.tsx;
 * the mailed-link confirm half by change-email-confirm.test.tsx.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, screen } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { BindEmailPage } from '../bind-email'
import { useAuthStore } from '@/stores/auth-store'

vi.mock('@/lib/api-generated', async (importOriginal) => {
  const original = await importOriginal<typeof import('@/lib/api-generated')>()
  return {
    ...original,
    changeEmailRequest: vi.fn(),
  }
})

vi.mock('@/data/query-options', async (importOriginal) => {
  const original = await importOriginal<typeof import('@/data/query-options')>()
  return {
    ...original,
    publicConfigQueryOptions: (realmId: string) => ({
      queryKey: ['public-config', realmId, mockEmailConfigured],
      queryFn: async () => ({ emailChannelConfigured: mockEmailConfigured }),
    }),
  }
})

vi.mock('@/lib/realm-routing', () => ({
  useResolvedRealmId: () => 'realm-001',
}))

vi.mock('@/lib/auth-utils', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/lib/auth-utils')>()),
  logoutFlow: vi.fn(),
}))

import { changeEmailRequest } from '@/lib/api-generated'
import { logoutFlow } from '@/lib/auth-utils'

const mockChangeEmailRequest = vi.mocked(changeEmailRequest)
const mockLogoutFlow = vi.mocked(logoutFlow)

let mockEmailConfigured = true

function createTestQueryClient() {
  return new QueryClient({
    defaultOptions: {
      queries: { retry: false },
      mutations: { retry: false },
    },
  })
}

function renderPage() {
  return render(
    <QueryClientProvider client={createTestQueryClient()}>
      <BindEmailPage />
    </QueryClientProvider>
  )
}

beforeEach(() => {
  vi.clearAllMocks()
  mockEmailConfigured = true
  mockChangeEmailRequest.mockResolvedValue({ data: { message: 'ok' }, error: undefined })
  useAuthStore.setState({
    realmId: 'realm-001',
    user: {
      id: 'user-1',
      email: 'apple-sub@apple.placeholder',
      nickname: null,
      status: 'normal' as const,
    },
  })
})

describe('BindEmailPage', () => {
  const user = userEvent.setup()

  it('GIVEN a configured mail channel WHEN the page loads THEN the form offers a real mailbox send without any reauth step', async () => {
    renderPage()

    expect(await screen.findByTestId('bind-email-new-email-input')).toBeInTheDocument()
    // The placeholder account owns no second factor — there must be no reauth
    // UI to get stuck on.
    expect(screen.queryByTestId('change-email-verify-button')).not.toBeInTheDocument()
    expect(screen.getByTestId('bind-email-current')).toHaveTextContent(
      'apple-sub@apple.placeholder'
    )
  })

  it('GIVEN a valid address WHEN submitted THEN the request omits reauthToken and the sent panel shows', async () => {
    renderPage()

    await user.type(await screen.findByTestId('bind-email-new-email-input'), 'real@cas.com')
    await user.click(screen.getByTestId('bind-email-submit-button'))

    expect(await screen.findByTestId('bind-email-sent-panel')).toBeInTheDocument()
    expect(mockChangeEmailRequest).toHaveBeenCalledWith({
      path: { realmId: 'realm-001' },
      body: { newEmail: 'real@cas.com' },
    })
  })

  it('GIVEN the freshness window closed WHEN the backend answers session_stale THEN the page routes to re-login instead of a retry dead end', async () => {
    mockChangeEmailRequest.mockResolvedValue({
      data: undefined,
      error: { status: 401, code: 'session_stale', message: 'stale' },
    })
    renderPage()

    await user.type(await screen.findByTestId('bind-email-new-email-input'), 'real@cas.com')
    await user.click(screen.getByTestId('bind-email-submit-button'))

    expect(await screen.findByTestId('bind-email-session-stale')).toBeInTheDocument()
    await user.click(screen.getByTestId('bind-email-relogin-button'))
    expect(mockLogoutFlow).toHaveBeenCalledWith('realm-001')
  })

  it('GIVEN no usable mail channel WHEN the page loads THEN the form is replaced by a contact-admin notice that still offers logout', async () => {
    mockEmailConfigured = false
    renderPage()

    expect(await screen.findByTestId('bind-email-unconfigured')).toBeInTheDocument()
    expect(screen.queryByTestId('bind-email-new-email-input')).not.toBeInTheDocument()
    await user.click(screen.getByTestId('bind-email-logout-button'))
    expect(mockLogoutFlow).toHaveBeenCalledWith('realm-001')
  })

  it('GIVEN a placeholder-shaped target WHEN submitted THEN client validation rejects it before any request', async () => {
    renderPage()

    await user.type(await screen.findByTestId('bind-email-new-email-input'), 'x@wechat.placeholder')
    await user.click(screen.getByTestId('bind-email-submit-button'))

    // The form must not fire the request — the backend 400s placeholder
    // targets, and the error copy would misattribute it to the mail channel.
    await expect(screen.findByTestId('bind-email-sent-panel')).rejects.toThrow()
    expect(mockChangeEmailRequest).not.toHaveBeenCalled()
  })
})
