import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { render, screen, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import userEvent from '@testing-library/user-event'

const mockNavigate = vi.fn()
let mockSearch: Record<string, string> = {}
let mockOneTapResponse: unknown = {}

vi.mock('@tanstack/react-router', async () => {
  const actual =
    await vi.importActual<typeof import('@tanstack/react-router')>('@tanstack/react-router')
  return {
    ...actual,
    createFileRoute: () => (config: Record<string, unknown>) => ({
      useParams: () => ({ realmId: 'test-realm' }),
      useSearch: () => mockSearch,
      ...config,
    }),
    useRouter: () => ({ navigate: mockNavigate }),
    Link: ({ to, children, ...props }: { to: string; children?: React.ReactNode }) => (
      <a href={to} {...props}>
        {children}
      </a>
    ),
  }
})

vi.mock('@/lib/realm-routing', () => ({
  realmPath: (_ctx: unknown, path: string) => path,
  realmRelativePath: (_ctx: unknown, path: string) => path,
  useCurrentSearch: () => mockSearch,
  useOptionalRouteParams: () => ({ realmId: 'test-realm' }),
  useResolvedRealmContext: () => ({ realmId: 'test-realm', isCustomDomain: false }),
}))

const mockCompleteLoginAfterOneTap = vi.fn()

vi.mock('@/lib/auth-utils', () => ({
  loginFlow: vi.fn(),
  completeLoginAfterTotp: vi.fn(),
  completeLoginAfterPasskey: vi.fn(),
  completeLoginAfterEmailOtp: vi.fn(),
  completeLoginAfterOneTap: (...args: unknown[]) => mockCompleteLoginAfterOneTap(...args),
  beginFirstPartyPkceFlow: vi.fn(),
  isConsentRequired: (response: { consentRequired?: boolean | null }) => !!response.consentRequired,
  resolveLdapLoginError: (e: unknown) => String(e),
  getSafeRedirect: (path: string | undefined) => path ?? '/user/profile',
  validateOAuthParams: () => ({ oauthParams: null, hasPartialOAuth: false }),
}))

vi.mock('@/hooks/use-oauth-login', () => ({
  useOAuthLogin: () => ({ initiateOAuthLogin: vi.fn() }),
}))

vi.mock('@/components/auth/one-tap-login', () => ({
  OneTapLogin: (props: { onSuccess: (response: unknown) => void }) => (
    <button data-testid="one-tap-trigger" onClick={() => props.onSuccess(mockOneTapResponse)}>
      trigger
    </button>
  ),
}))

vi.mock('@/components/auth/totp-verification-form', () => ({
  TotpVerificationForm: (props: { tempToken: string }) => (
    <div data-testid="totp-2fa-step" data-temp-token={props.tempToken} />
  ),
}))

vi.mock('@/components/auth/passkey-2fa-form', () => ({
  Passkey2FaForm: (props: { tempToken: string; secondFactors?: string[] | null }) => (
    <div
      data-testid="passkey-2fa-step"
      data-temp-token={props.tempToken}
      data-second-factors={(props.secondFactors ?? []).join(',')}
    />
  ),
}))

vi.mock('@/lib/herald-client', () => ({
  applyTokenSet: vi.fn(),
}))

vi.mock('@/data/query-options', () => ({
  publicConfigQueryOptions: () => ({
    queryKey: ['public-config', 'test-realm'],
    queryFn: () =>
      Promise.resolve({
        realmName: 'Test Realm',
        oauthProviders: [
          { name: 'google', displayName: 'Google', enabled: true, clientId: 'google-client-123' },
        ],
        registration: { enabled: false },
      }),
  }),
  turnstileStatusQueryOptions: () => ({
    queryKey: ['turnstile-status', 'test-realm'],
    queryFn: () => Promise.resolve({ enabled: false, site_key: null }),
  }),
  emailOtpStatusQueryOptions: () => ({
    queryKey: ['email-otp-status', 'test-realm'],
    queryFn: () => Promise.resolve({ enabled: false }),
  }),
  phoneLoginStatusQueryOptions: () => ({
    queryKey: ['phone-login-status', 'test-realm'],
    queryFn: () => Promise.resolve({ enabled: false }),
  }),
  ldapStatusQueryOptions: () => ({
    queryKey: ['ldap-status', 'test-realm'],
    queryFn: () => Promise.resolve({ enabled: false }),
  }),
  passkeyStatusQueryOptions: () => ({
    queryKey: ['passkey-status', 'test-realm'],
    queryFn: () => Promise.resolve({ enabled: true }),
  }),
  toAuthConsentAgreements: () => [],
  toRecordConsentRequest: (agreements: unknown) => agreements,
  recordConsentMutation: vi.fn(),
}))

import { LoginPage } from '../login'

function renderLoginPage() {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  })
  return render(
    <QueryClientProvider client={client}>
      <LoginPage />
    </QueryClientProvider>
  )
}

describe('LoginPage social login 2FA enforcement', () => {
  beforeEach(() => {
    mockSearch = {}
    mockOneTapResponse = {}
    window.history.replaceState({}, '', '/test-realm/auth/login')
  })

  afterEach(() => {
    vi.clearAllMocks()
  })

  it('opens the TOTP step and scrubs query params on social callback 2FA redirect', async () => {
    mockSearch = { tempToken: 'totp_login_social_1', secondFactors: 'totp' }
    window.history.replaceState(
      {},
      '',
      '/test-realm/auth/login?tempToken=totp_login_social_1&secondFactors=totp'
    )

    renderLoginPage()

    const step = await screen.findByTestId('totp-2fa-step')
    expect(step).toHaveAttribute('data-temp-token', 'totp_login_social_1')
    await waitFor(() => {
      expect(window.location.search).toBe('')
    })
  })

  it('prefers the Passkey 2FA step when social callback reports both totp and passkey', async () => {
    mockSearch = { tempToken: 'totp_login_social_2', secondFactors: 'totp,passkey' }
    window.history.replaceState(
      {},
      '',
      '/test-realm/auth/login?tempToken=totp_login_social_2&secondFactors=totp,passkey'
    )

    renderLoginPage()

    const step = await screen.findByTestId('passkey-2fa-step')
    expect(step).toHaveAttribute('data-temp-token', 'totp_login_social_2')
    expect(step).toHaveAttribute('data-second-factors', 'totp,passkey')
    await waitFor(() => {
      expect(window.location.search).toBe('')
    })
  })

  it('routes a Google One Tap 2FA challenge to the TOTP step without minting a session', async () => {
    mockOneTapResponse = {
      message: 'ok',
      userId: 'user-1',
      requiresTotp: true,
      secondFactors: ['totp'],
      tempToken: 'totp_login_onetap_1',
      expiresInSeconds: 300,
    }

    renderLoginPage()

    await userEvent.click(await screen.findByTestId('one-tap-trigger'))

    const step = await screen.findByTestId('totp-2fa-step')
    expect(step).toHaveAttribute('data-temp-token', 'totp_login_onetap_1')
    expect(mockCompleteLoginAfterOneTap).not.toHaveBeenCalled()
    expect(mockNavigate).not.toHaveBeenCalled()
  })
})
