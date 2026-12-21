import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'

const mockNavigate = vi.fn()

vi.mock('@tanstack/react-router', async () => {
  const actual =
    await vi.importActual<typeof import('@tanstack/react-router')>('@tanstack/react-router')
  return {
    ...actual,
    createFileRoute: () => (config: Record<string, unknown>) => ({
      useParams: () => ({ realmId: 'test-realm' }),
      useSearch: () => ({}),
      ...config,
    }),
    useRouter: () => ({ navigate: mockNavigate }),
    Link: ({
      to,
      params,
      children,
      ...props
    }: {
      to: string
      params?: Record<string, string>
      children?: React.ReactNode
    }) => {
      let href = to as string
      if (params) {
        Object.entries(params).forEach(([key, value]) => {
          href = href.replace(new RegExp(`\\$\\{${key}\\}|\\$${key}`, 'g'), value)
        })
      }
      return (
        <a href={href} {...props}>
          {children}
        </a>
      )
    },
  }
})

vi.mock('@/lib/auth-utils', () => ({
  loginFlow: vi.fn(),
  completeLoginAfterTotp: vi.fn(),
  completeLoginAfterPasskey: vi.fn(),
  isConsentRequired: (response: {
    consentRequired?: boolean | null
    consent_required?: boolean | null
  }) => !!response.consentRequired || !!response.consent_required,
  getSafeRedirect: (path: string | undefined) => path ?? '/user/profile',
  checkAdminPermission: () => false,
  validateOAuthParams: () => ({ oauthParams: null, hasPartialOAuth: false }),
  beginFirstPartyPkceFlow: vi.fn(() =>
    Promise.resolve({
      oauthClientId: 'admin-web-console',
      redirectUri: 'http://localhost:3000/callback',
      state: 'pkce-state-1',
    })
  ),
  FIRST_PARTY_CLIENT_ID: 'admin-web-console',
}))

const mockInitiateOAuthLogin = vi.fn()

vi.mock('@/hooks/use-oauth-login', () => ({
  useOAuthLogin: () => ({ initiateOAuthLogin: mockInitiateOAuthLogin }),
}))

vi.mock('@/data/query-options', () => ({
  publicConfigQueryOptions: () => ({
    queryKey: ['public-config', 'test-realm'],
    queryFn: () =>
      Promise.resolve({
        realmName: 'Test Realm',
        realmDescription: '',
        oauthProviders: [
          { name: 'github', displayName: 'GitHub', enabled: true, clientId: 'ov23li-test' },
        ],
        registration: { enabled: true },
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
}))

import { LoginPage } from '../login'

function createTestQueryClient() {
  return new QueryClient({
    defaultOptions: {
      queries: { retry: false },
      mutations: { retry: false },
    },
  })
}

function renderLoginPage() {
  const queryClient = createTestQueryClient()
  return render(
    <QueryClientProvider client={queryClient}>
      <LoginPage />
    </QueryClientProvider>
  )
}

// WHY these tests exist: the third-party entrances record DEEMED consent at
// the provider callback (backend ConsentSource::OAuthCallback). The only
// consent act the user ever performs is this login-page checkbox, so it MUST
// gate the provider redirect — otherwise the social button becomes a one-click
// consent bypass the audit trail cannot honestly attribute to the user.
describe('LoginPage third-party consent gate', () => {
  const user = userEvent.setup({ delay: null })

  beforeEach(() => {
    vi.clearAllMocks()
    mockInitiateOAuthLogin.mockReset()
  })

  it('blocks the provider redirect and surfaces an inline error before consent', async () => {
    renderLoginPage()
    const githubButton = await screen.findByTestId('oauth-login-button-github')
    expect(screen.getByTestId('oauth-consent-checkbox')).toBeInTheDocument()

    await user.click(githubButton)

    expect(await screen.findByTestId('oauth-consent-error')).toBeInTheDocument()
    expect(mockInitiateOAuthLogin).not.toHaveBeenCalled()
  })

  it('seeds first-party PKCE and redirects with its state after consent', async () => {
    renderLoginPage()
    const githubButton = await screen.findByTestId('oauth-login-button-github')

    await user.click(screen.getByTestId('oauth-consent-checkbox'))
    await user.click(githubButton)

    await waitFor(() => {
      expect(mockInitiateOAuthLogin).toHaveBeenCalledTimes(1)
    })
    // The PKCE state is the downstream_state binding the provider callback to
    // the /callback exchange — without it the callback answers the top-level
    // navigation with a JSON session body instead of a 302.
    expect(mockInitiateOAuthLogin).toHaveBeenCalledWith('test-realm', 'github', 'pkce-state-1')
  })

  it('clears the consent error once the checkbox is checked', async () => {
    renderLoginPage()
    const githubButton = await screen.findByTestId('oauth-login-button-github')

    await user.click(githubButton)
    expect(await screen.findByTestId('oauth-consent-error')).toBeInTheDocument()

    await user.click(screen.getByTestId('oauth-consent-checkbox'))
    expect(screen.queryByTestId('oauth-consent-error')).not.toBeInTheDocument()
  })
})
