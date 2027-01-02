import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'

// WHY these tests exist: the consent page is the branch point that was
// missing when session-holding users were bounced off /auth/* — each test
// pins one branch (login forward / consent UI / silent continuation) so the
// original "authorization can never complete" failure cannot return silently.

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
  }
})

let currentSearch: Record<string, string | undefined> = {}

vi.mock('@/lib/realm-routing', () => ({
  useOptionalRouteParams: () => ({ realmId: 'test-realm' }),
  useResolvedRealmContext: () => ({ realmId: 'test-realm', isCustomDomain: false }),
  useCurrentSearch: () => currentSearch,
  realmPath: (_ctx: unknown, path: string) => `/test-realm${path}`,
}))

let authenticated = false
let sessionRealm = 'test-realm'

vi.mock('@/stores/auth-store', () => ({
  useIsAuthenticated: () => authenticated,
  useRealmId: () => sessionRealm,
}))

const mockProbe = vi.fn()
const mockDecision = vi.fn()
const mockRecordConsent = vi.fn()
const mockBeginReauth = vi.fn()
const mockVerifyReauth = vi.fn()

vi.mock('@/lib/api-generated', () => ({
  oauthConsentProbe: (...args: unknown[]) => mockProbe(...args),
  oauthConsentDecision: (...args: unknown[]) => mockDecision(...args),
  recordConsent: (...args: unknown[]) => mockRecordConsent(...args),
  handleBeginReauth: (...args: unknown[]) => mockBeginReauth(...args),
  handleVerifyReauth: (...args: unknown[]) => mockVerifyReauth(...args),
}))

vi.mock('@/data/query-options', () => ({
  publicConfigQueryOptions: () => ({
    queryKey: ['public-config', 'test-realm'],
    queryFn: () =>
      Promise.resolve({ realmName: 'Test Realm', whiteLabel: null, oauthProviders: [] }),
  }),
}))

import { OAuthConsentPage } from '../consent'
import { renderWithProviders } from '@/test/utils/render'

const OAUTH_SEARCH = {
  clientId: 'admin-web-console',
  oauthClientId: 'oncewise-flow',
  redirectUri: 'https://oncewise.example/callback',
  state: 'st-123',
}

describe('OAuthConsentPage', () => {
  const user = userEvent.setup({ delay: null })
  const originalHref = window.location.href

  beforeEach(() => {
    vi.clearAllMocks()
    authenticated = false
    sessionRealm = 'test-realm'
    currentSearch = { ...OAUTH_SEARCH }
    mockProbe.mockResolvedValue({ data: undefined, error: undefined })
    mockDecision.mockResolvedValue({ data: undefined, error: undefined })
    Object.defineProperty(window, 'location', { writable: true, value: { href: originalHref } })
  })

  afterEach(() => {
    Object.defineProperty(window, 'location', { writable: true, value: { href: originalHref } })
  })

  it('forwards an anonymous visitor to the login page with every continuation param', async () => {
    authenticated = false
    renderWithProviders(<OAuthConsentPage />)

    await waitFor(() =>
      expect(mockNavigate).toHaveBeenCalledWith({
        to: '/test-realm/auth/login',
        params: { realmId: 'test-realm' },
        search: {
          clientId: 'admin-web-console',
          oauthClientId: 'oncewise-flow',
          redirectUri: 'https://oncewise.example/callback',
          state: 'st-123',
        },
      })
    )
    // The session-only API is never touched for an anonymous visitor.
    expect(mockProbe).not.toHaveBeenCalled()
  })

  it('forwards a session minted for another realm to the login page instead of probing into the invalid-link dead end', async () => {
    // The shared refresh-token storage restores e.g. an admin-console session
    // on a third-party realm's consent URL; the backend would answer the
    // probe 403 (identity.realm_id != flow realm) and the page used to render
    // the misleading "invalid link" error. The user must be sent to this
    // realm's login with the continuation params so the flow can finish as a
    // credential login.
    authenticated = true
    sessionRealm = 'admin'

    renderWithProviders(<OAuthConsentPage />)

    await waitFor(() =>
      expect(mockNavigate).toHaveBeenCalledWith({
        to: '/test-realm/auth/login',
        params: { realmId: 'test-realm' },
        search: {
          clientId: 'admin-web-console',
          oauthClientId: 'oncewise-flow',
          redirectUri: 'https://oncewise.example/callback',
          state: 'st-123',
        },
      })
    )
    expect(mockProbe).not.toHaveBeenCalled()
  })

  it('shows the authorize UI for a session user without a remembered grant', async () => {
    authenticated = true
    mockProbe.mockResolvedValue({
      data: {
        consent_required: true,
        client_app_name: 'OnceWise Flow',
        client_app_icon_url: null,
      },
      error: undefined,
    })

    renderWithProviders(<OAuthConsentPage />)

    expect(await screen.findByText('OnceWise Flow')).toBeInTheDocument()
    // No code request happens before the user decides.
    expect(mockDecision).not.toHaveBeenCalled()
  })

  it('issues the code on approval and follows the redirect', async () => {
    authenticated = true
    mockProbe.mockResolvedValue({
      data: {
        consent_required: true,
        client_app_name: 'OnceWise Flow',
        client_app_icon_url: null,
      },
      error: undefined,
    })
    mockDecision.mockResolvedValue({
      data: {
        status: 'authorized',
        redirect_to: 'https://oncewise.example/callback?code=ac_1&state=st-123',
      },
      error: undefined,
    })

    renderWithProviders(<OAuthConsentPage />)
    await user.click(await screen.findByTestId('device-authorize-button'))

    await waitFor(() =>
      expect(mockDecision).toHaveBeenCalledWith(
        expect.objectContaining({
          body: expect.objectContaining({ approved: true, state: 'st-123' }),
        })
      )
    )
    await waitFor(() =>
      expect(window.location.href).toBe('https://oncewise.example/callback?code=ac_1&state=st-123')
    )
  })

  it('silently continues when the probe reports a remembered grant', async () => {
    authenticated = true
    mockProbe.mockResolvedValue({
      data: {
        consent_required: false,
        client_app_name: 'OnceWise Flow',
        client_app_icon_url: null,
      },
      error: undefined,
    })
    mockDecision.mockResolvedValue({
      data: {
        status: 'authorized',
        redirect_to: 'https://oncewise.example/callback?code=ac_2&state=st-123',
      },
      error: undefined,
    })

    renderWithProviders(<OAuthConsentPage />)

    // No interaction: the approval fires by itself and the browser leaves.
    await waitFor(() =>
      expect(mockDecision).toHaveBeenCalledWith(
        expect.objectContaining({ body: expect.objectContaining({ approved: true }) })
      )
    )
    await waitFor(() =>
      expect(window.location.href).toBe('https://oncewise.example/callback?code=ac_2&state=st-123')
    )
  })

  it('follows the access_denied redirect on deny', async () => {
    authenticated = true
    mockProbe.mockResolvedValue({
      data: {
        consent_required: true,
        client_app_name: 'OnceWise Flow',
        client_app_icon_url: null,
      },
      error: undefined,
    })
    mockDecision.mockResolvedValue({
      data: {
        status: 'denied',
        redirect_to: 'https://oncewise.example/callback?error=access_denied&state=st-123',
      },
      error: undefined,
    })

    renderWithProviders(<OAuthConsentPage />)
    await user.click(await screen.findByTestId('device-deny-button'))

    await waitFor(() =>
      expect(mockDecision).toHaveBeenCalledWith(
        expect.objectContaining({ body: expect.objectContaining({ approved: false }) })
      )
    )
    await waitFor(() =>
      expect(window.location.href).toBe(
        'https://oncewise.example/callback?error=access_denied&state=st-123'
      )
    )
  })

  it('shows the restart hint when the pending state is gone', async () => {
    authenticated = true
    mockProbe.mockResolvedValue({
      data: undefined,
      error: { status: 400, body: { message: 'OAuth state not found' } },
    })

    renderWithProviders(<OAuthConsentPage />)

    expect(await screen.findByTestId('oauth-consent-probe-error')).toBeInTheDocument()
    expect(mockDecision).not.toHaveBeenCalled()
  })

  // WHY (US-MSA-003 S1/S3): the consent page is the only place a user sees
  // what they are handing over — the resource row, the self-asserted
  // client's identifier, and the NEW-scope delta each prevent a blind or
  // misleading approval.

  it('renders the target resource and the CIMD https identifier for a self-asserted client; empty scopes render no chip block', async () => {
    authenticated = true
    currentSearch = {
      ...OAUTH_SEARCH,
      oauthClientId: 'https://cli.example.com/.well-known/oauth-client-metadata',
    }
    mockProbe.mockResolvedValue({
      data: {
        consent_required: true,
        client_app_name: 'Example CLI',
        client_app_icon_url: null,
        clientKind: 'cimd',
        resourceUri: 'https://mcp.example.com',
        requestedScopes: [],
        grantedScopes: null,
      },
      error: undefined,
    })

    renderWithProviders(<OAuthConsentPage />)

    expect(await screen.findByTestId('oauth-consent-resource-uri')).toHaveTextContent(
      'https://mcp.example.com'
    )
    expect(screen.getByTestId('oauth-consent-client-identifier')).toHaveTextContent(
      'https://cli.example.com/.well-known/oauth-client-metadata'
    )
    // An empty scope ask is the strictest authorization: no chip block
    // renders.
    expect(screen.queryAllByTestId('oauth-consent-scope-chip')).toHaveLength(0)
    expect(screen.getByTestId('device-authorize-button')).toBeEnabled()
    expect(mockDecision).not.toHaveBeenCalled()
  })

  it('marks only the newly-requested scopes against the remembered grant', async () => {
    authenticated = true
    mockProbe.mockResolvedValue({
      data: {
        consent_required: true,
        client_app_name: 'Example CLI',
        client_app_icon_url: null,
        clientKind: 'registered',
        resourceUri: 'https://mcp.example.com',
        requestedScopes: ['notes:read', 'notes:write'],
        grantedScopes: ['notes:read'],
      },
      error: undefined,
    })

    renderWithProviders(<OAuthConsentPage />)

    const chips = await screen.findAllByTestId('oauth-consent-scope-chip')
    expect(chips).toHaveLength(2)
    // Exactly the delta carries the NEW marker — an expanded ask must be
    // distinguishable from the already-granted baseline (US-MSA-003 S3).
    const newMarkers = screen.getAllByTestId('oauth-consent-scope-new')
    expect(newMarkers).toHaveLength(1)
    expect(newMarkers[0].closest('[data-testid="oauth-consent-scope-chip"]')).toHaveTextContent(
      'notes:write'
    )
  })

  it('renders every requested scope plain on a first authorization (no remembered grant, no diff)', async () => {
    authenticated = true
    mockProbe.mockResolvedValue({
      data: {
        consent_required: true,
        client_app_name: 'Example CLI',
        client_app_icon_url: null,
        clientKind: 'cimd',
        resourceUri: 'https://mcp.example.com',
        requestedScopes: ['notes:read', 'notes:write'],
        grantedScopes: null,
      },
      error: undefined,
    })

    renderWithProviders(<OAuthConsentPage />)

    expect(await screen.findAllByTestId('oauth-consent-scope-chip')).toHaveLength(2)
    expect(screen.queryAllByTestId('oauth-consent-scope-new')).toHaveLength(0)
  })
})

describe('OAuthConsentPage — cross-app SSO reauth (US-SP-008 / DEC-support-phone-003)', () => {
  const user = userEvent.setup({ delay: null })
  const originalHref = window.location.href

  beforeEach(() => {
    vi.clearAllMocks()
    authenticated = true
    sessionRealm = 'test-realm'
    currentSearch = { ...OAUTH_SEARCH }
    mockProbe.mockResolvedValue({ data: undefined, error: undefined })
    mockDecision.mockResolvedValue({ data: undefined, error: undefined })
    mockBeginReauth.mockResolvedValue({
      data: { availableFactors: ['password'], challenge: null },
      error: undefined,
    })
    mockVerifyReauth.mockResolvedValue({
      data: { reauthToken: 'tk-1' },
      error: undefined,
    })
    Object.defineProperty(window, 'location', { writable: true, value: { href: originalHref } })
  })

  afterEach(() => {
    Object.defineProperty(window, 'location', { writable: true, value: { href: originalHref } })
  })

  it('reauthRequired blocks the silent auto-approval and renders the inline reauth panel', async () => {
    // WHY: a session minted by SMS login must not silently authorize an app
    // whose phone policy forbids SMS-authenticated sessions (US-SP-008).
    mockProbe.mockResolvedValue({
      data: {
        consent_required: false,
        reauthRequired: true,
        client_app_name: 'OnceWise Flow',
        client_app_icon_url: null,
      },
      error: undefined,
    })

    renderWithProviders(<OAuthConsentPage />)

    expect(await screen.findByTestId('sso-reauth-panel')).toBeInTheDocument()
    // No ticket-less approval may fire while reauth is pending.
    expect(mockDecision).not.toHaveBeenCalled()
  })

  it('completes the authorization with the verified sso_reauth ticket and follows the redirect', async () => {
    mockProbe.mockResolvedValue({
      data: {
        consent_required: false,
        reauthRequired: true,
        client_app_name: 'OnceWise Flow',
        client_app_icon_url: null,
      },
      error: undefined,
    })
    mockDecision.mockResolvedValue({
      data: {
        status: 'authorized',
        redirect_to: 'https://oncewise.example/callback?code=ac_3&state=st-123',
      },
      error: undefined,
    })

    renderWithProviders(<OAuthConsentPage />)
    await screen.findByTestId('sso-reauth-panel')

    await user.type(await screen.findByTestId('sso-reauth-password-input'), 'pw-123')
    await user.click(screen.getByTestId('sso-reauth-verify-button'))

    await waitFor(() =>
      expect(mockVerifyReauth).toHaveBeenCalledWith({
        body: expect.objectContaining({
          targetOperation: 'sso_reauth',
          factor: 'password',
          password: 'pw-123',
        }),
      })
    )
    await waitFor(() =>
      expect(mockDecision).toHaveBeenCalledWith({
        path: { realmId: 'test-realm' },
        body: expect.objectContaining({
          approved: true,
          state: 'st-123',
          reauth_token: 'tk-1',
        }),
      })
    )
    await waitFor(() =>
      expect(window.location.href).toBe('https://oncewise.example/callback?code=ac_3&state=st-123')
    )
  })

  it('deny passes through without reauth; approve switches into the reauth panel first', async () => {
    mockProbe.mockResolvedValue({
      data: {
        consent_required: true,
        reauthRequired: true,
        client_app_name: 'OnceWise Flow',
        client_app_icon_url: null,
      },
      error: undefined,
    })

    renderWithProviders(<OAuthConsentPage />)
    await screen.findByText('OnceWise Flow')
    expect(screen.queryByTestId('sso-reauth-panel')).not.toBeInTheDocument()

    // Deny is policy-free: submitted immediately, no ticket.
    await user.click(screen.getByTestId('device-deny-button'))
    await waitFor(() =>
      expect(mockDecision).toHaveBeenCalledWith({
        path: { realmId: 'test-realm' },
        body: expect.objectContaining({ approved: false, state: 'st-123' }),
      })
    )
    expect(mockDecision.mock.calls[0]?.[0]).not.toHaveProperty('body.reauth_token')
    expect(mockBeginReauth).not.toHaveBeenCalled()
  })

  it('approve on a consent-required + reauthRequired probe goes through the panel before submitting the ticket', async () => {
    mockProbe.mockResolvedValue({
      data: {
        consent_required: true,
        reauthRequired: true,
        client_app_name: 'OnceWise Flow',
        client_app_icon_url: null,
      },
      error: undefined,
    })

    renderWithProviders(<OAuthConsentPage />)
    await screen.findByText('OnceWise Flow')

    // Approving must NOT send a ticket-less request (the backend would answer
    // reauth_required); it switches into the panel instead.
    await user.click(screen.getByTestId('device-authorize-button'))
    expect(await screen.findByTestId('sso-reauth-panel')).toBeInTheDocument()
    expect(mockDecision).not.toHaveBeenCalled()

    await user.type(await screen.findByTestId('sso-reauth-password-input'), 'pw-123')
    await user.click(screen.getByTestId('sso-reauth-verify-button'))

    await waitFor(() =>
      expect(mockDecision).toHaveBeenCalledWith({
        path: { realmId: 'test-realm' },
        body: expect.objectContaining({ approved: true, reauth_token: 'tk-1' }),
      })
    )
  })

  it('a defensive reauth_required decision answer switches into the panel instead of navigating', async () => {
    // Probe race / stale probe: the ticket-less approval comes back
    // reauth_required — the OAuth state was NOT consumed, so the flow must
    // recover in the panel, never dead-end on the invalid-link error.
    mockProbe.mockResolvedValue({
      data: {
        consent_required: false,
        client_app_name: 'OnceWise Flow',
        client_app_icon_url: null,
      },
      error: undefined,
    })
    mockDecision.mockResolvedValue({
      data: { status: 'reauth_required', redirect_to: null },
      error: undefined,
    })

    renderWithProviders(<OAuthConsentPage />)

    await waitFor(() => expect(mockDecision).toHaveBeenCalled())
    expect(await screen.findByTestId('sso-reauth-panel')).toBeInTheDocument()
    expect(screen.queryByTestId('oauth-consent-probe-error')).not.toBeInTheDocument()
  })

  it('an expired ticket keeps the panel open, shows the expiry copy, and remounts a fresh challenge', async () => {
    mockProbe.mockResolvedValue({
      data: {
        consent_required: false,
        reauthRequired: true,
        client_app_name: 'OnceWise Flow',
        client_app_icon_url: null,
      },
      error: undefined,
    })
    mockBeginReauth.mockResolvedValue({
      data: { availableFactors: ['password'], challenge: null },
      error: undefined,
    })
    mockVerifyReauth.mockResolvedValue({ data: { reauthToken: 'tk-expired' }, error: undefined })
    mockDecision.mockRejectedValue(Object.assign(new Error('ticket expired'), { status: 409 }))

    renderWithProviders(<OAuthConsentPage />)
    await screen.findByTestId('sso-reauth-panel')
    await user.type(await screen.findByTestId('sso-reauth-password-input'), 'pw-123')
    await user.click(screen.getByTestId('sso-reauth-verify-button'))

    expect(await screen.findByTestId('sso-reauth-error-message')).toHaveTextContent(
      /re-authentication has expired/i
    )
    // The panel remounts a fresh begin challenge instead of navigating.
    await waitFor(() => {
      expect(mockBeginReauth).toHaveBeenCalledTimes(2)
    })
    expect(window.location.href).not.toContain('oncewise.example')
  })
})

describe('application MFA', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    authenticated = true
    sessionRealm = 'test-realm'
    currentSearch = { ...OAUTH_SEARCH }
  })
  it('never silently approves a remembered grant or offers a password under MFA', async () => {
    mockProbe.mockResolvedValue({
      data: {
        consent_required: false,
        mfaRequired: true,
        allowedReauthFactors: ['password', 'totp'],
      },
    })
    mockBeginReauth.mockResolvedValue({ data: { availableFactors: ['password', 'totp'] } })
    renderWithProviders(<OAuthConsentPage />)
    expect(await screen.findByTestId('sso-reauth-totp-input')).toBeVisible()
    expect(screen.queryByTestId('sso-reauth-password-input')).toBeNull()
    expect(mockDecision).not.toHaveBeenCalled()
  })
  it('requires enrollment instead of approving', async () => {
    mockProbe.mockResolvedValue({ data: { consent_required: false, mfaEnrollmentRequired: true } })
    renderWithProviders(<OAuthConsentPage />)
    expect(await screen.findByRole('link', { name: 'Security settings' })).toHaveAttribute(
      'href',
      '/test-realm/user/security'
    )
    expect(mockDecision).not.toHaveBeenCalled()
  })
  it('explains missing assignment without offering approval', async () => {
    mockProbe.mockResolvedValue({ error: { code: 'EIC_ASSIGNMENT_REQUIRED' } })
    renderWithProviders(<OAuthConsentPage />)
    expect(await screen.findByText(/assign this app/)).toBeVisible()
    expect(mockDecision).not.toHaveBeenCalled()
  })
})
