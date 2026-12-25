import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { render, screen, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'

// Login-page phone gating by the target client app's policy (US-SP-007):
// `phone-login/status?clientId=...` flags are scoped to the TARGET app (OAuth
// flows pass `oauthClientId` FIRST). Both entries render ONLY on explicit
// `=== true` — a mistimed render hands the user an entry that 403s on submit,
// worse than no entry at all (fail-closed; `bind_only`/`disabled` hide both).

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
          href = href.replace(new RegExp(`\\$\\${key}|\\$\\{${key}\\}`, 'g'), value)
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

let mockOauthParams: { oauthClientId: string; redirectUri: string; state: string } | null = null

vi.mock('@/lib/auth-utils', () => ({
  loginFlow: vi.fn(),
  completeLoginAfterTotp: vi.fn(),
  completeLoginAfterPasskey: vi.fn(),
  completeLoginAfterEmailOtp: vi.fn(),
  completeLoginAfterOneTap: vi.fn(),
  isConsentRequired: (response: { consentRequired?: boolean | null }) => !!response.consentRequired,
  getSafeRedirect: (path: string | undefined) => path ?? '/user/profile',
  checkAdminPermission: () => false,
  validateOAuthParams: () => ({ oauthParams: mockOauthParams, hasPartialOAuth: false }),
  FIRST_PARTY_CLIENT_ID: 'admin-web-console',
}))

vi.mock('@/hooks/use-oauth-login', () => ({
  useOAuthLogin: () => ({ initiateOAuthLogin: vi.fn() }),
}))

// Heavy card bodies become stable markers so the test asserts the route's
// mounting decision only.
vi.mock('@/components/auth/passkey-login-form', () => ({
  PasskeyLoginForm: () => <div data-testid="passkey-entry-mounted" />,
}))
vi.mock('@/components/auth/one-tap-login', () => ({
  OneTapLogin: () => <div data-testid="one-tap-entry-mounted" />,
}))
vi.mock('@/components/auth/email-otp-login-form', () => ({
  EmailOtpLoginForm: () => <div data-testid="email-otp-form-mounted" />,
}))
vi.mock('@/components/auth/ldap-login-form', () => ({
  LdapLoginForm: () => <div data-testid="ldap-form-mounted" />,
}))
vi.mock('@/components/auth/sms-otp-login-form', () => ({
  SmsOtpLoginForm: () => <div data-testid="sms-otp-form-mounted" />,
}))

let mockSmsOtpEnabled: boolean | 'loading' = false
let mockPhonePasswordEnabled = false
/** Captured query-option invocations: asserts clientId scoping + OAuth priority. */
const phoneStatusCalls: Array<string | undefined> = []

vi.mock('@/data/query-options', () => ({
  publicConfigQueryOptions: () => ({
    queryKey: ['public-config', 'test-realm'],
    queryFn: () =>
      Promise.resolve({
        realmName: 'Test Realm',
        oauthProviders: [],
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
  ldapStatusQueryOptions: () => ({
    queryKey: ['ldap-status', 'test-realm'],
    queryFn: () => Promise.resolve({ enabled: false }),
  }),
  passkeyStatusQueryOptions: () => ({
    queryKey: ['passkey-status', 'test-realm'],
    queryFn: () => Promise.resolve({ enabled: false }),
  }),
  // THE flags under test. `loading` never resolves: the gates must hold while
  // the status query is in flight (fail-closed beats optimistic).
  phoneLoginStatusQueryOptions: (realmId: string, clientId?: string) => {
    phoneStatusCalls.push(clientId)
    return {
      queryKey: ['phone-login-status', realmId, clientId ?? null],
      queryFn: () =>
        mockSmsOtpEnabled === 'loading'
          ? new Promise<boolean>(() => {})
          : Promise.resolve({
              enabled: mockSmsOtpEnabled || mockPhonePasswordEnabled,
              smsOtpEnabled: mockSmsOtpEnabled,
              phonePasswordEnabled: mockPhonePasswordEnabled,
              bindAllowed: false,
            }),
    }
  },
  toAuthConsentAgreements: () => [],
}))

import { LoginPage } from '../login'

function createTestQueryClient() {
  return new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  })
}

function renderLoginPage() {
  return render(
    <QueryClientProvider client={createTestQueryClient()}>
      <LoginPage />
    </QueryClientProvider>
  )
}

describe('LoginPage phone entry gating by target client app phone policy', () => {
  beforeEach(() => {
    mockSmsOtpEnabled = false
    mockPhonePasswordEnabled = false
    mockOauthParams = null
    phoneStatusCalls.length = 0
  })

  afterEach(() => {
    vi.clearAllMocks()
  })

  it('queries the status with the resolved first-party client id when no OAuth context exists', async () => {
    renderLoginPage()
    await screen.findByTestId('login-form')
    expect(phoneStatusCalls).toContain('user-account-center')
  })

  it('passes the downstream oauthClientId to the status query when an OAuth context exists', async () => {
    // WHY: a third-party authorize is governed by the TARGET app's policy —
    // not the first-party product this page resolves to.
    mockOauthParams = {
      oauthClientId: 'downstream-app',
      redirectUri: 'https://downstream/callback',
      state: 'st-1',
    }
    renderLoginPage()
    await screen.findByTestId('login-form')
    expect(phoneStatusCalls).toContain('downstream-app')
    expect(phoneStatusCalls).not.toContain('user-account-center')
  })

  it('sms_otp_only: renders the SMS entry but keeps the default identifier label', async () => {
    mockSmsOtpEnabled = true
    mockPhonePasswordEnabled = false
    renderLoginPage()

    expect(await screen.findByTestId('phone-otp-toggle')).toBeInTheDocument()
    expect(screen.getByTestId('login-form')).toHaveTextContent(/username or email/i)
    expect(screen.getByTestId('login-form')).not.toHaveTextContent(/phone/i)
  })

  it('password_only: no SMS entry but the identifier label promises phone support', async () => {
    mockSmsOtpEnabled = false
    mockPhonePasswordEnabled = true
    renderLoginPage()

    await screen.findByTestId('login-form')
    expect(screen.queryByTestId('phone-otp-toggle')).not.toBeInTheDocument()
    await waitFor(() => {
      expect(screen.getByTestId('login-form')).toHaveTextContent('Email / phone / username')
    })
  })

  it('disabled/bind_only policy (both false): both entries hidden', async () => {
    renderLoginPage()

    await screen.findByTestId('login-form')
    expect(screen.queryByTestId('phone-otp-toggle')).not.toBeInTheDocument()
    expect(screen.getByTestId('login-form')).toHaveTextContent(/username or email/i)
    expect(screen.getByTestId('login-form')).not.toHaveTextContent(/phone/i)
  })

  it('loading status query keeps both gates closed (fail-closed)', async () => {
    mockSmsOtpEnabled = 'loading'
    mockPhonePasswordEnabled = true
    renderLoginPage()

    await screen.findByTestId('login-form')
    // The password label must NOT promise phone support on an unresolved query.
    expect(screen.getByTestId('login-form')).toHaveTextContent(/username or email/i)
    expect(screen.getByTestId('login-form')).not.toHaveTextContent(/phone/i)
    expect(screen.queryByTestId('phone-otp-toggle')).not.toBeInTheDocument()
  })

  it('renders the SMS entry only on an explicit smsOtpEnabled === true', async () => {
    mockSmsOtpEnabled = true
    mockPhonePasswordEnabled = true
    renderLoginPage()

    expect(await screen.findByTestId('phone-otp-toggle')).toBeInTheDocument()
    expect(screen.getByTestId('login-form')).toHaveTextContent('Email / phone / username')
  })
})
