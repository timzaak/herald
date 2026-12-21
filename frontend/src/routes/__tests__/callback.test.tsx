/**
 * @vitest-environment jsdom
 */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { render, screen, waitFor } from '@testing-library/react'

/**
 * The FirstParty OAuth callback landing route (/callback).
 *
 * WHY this matters: the provider redirect lands here as a TOP-LEVEL
 * navigation with a single-use authorization code. The route must (a) run the
 * exchange exactly once per mount (a double-fire would burn the code and log
 * the user out), (b) route to the authenticated landing page on success, and
 * (c) bounce back to the login page of the originating realm on denial
 * (?error=...) or exchange failure — never leave the user on a dead page.
 */

const mockNavigate = vi.fn()

vi.mock('@tanstack/react-router', async () => {
  const actual =
    await vi.importActual<typeof import('@tanstack/react-router')>('@tanstack/react-router')
  return {
    ...actual,
    useNavigate: () => mockNavigate,
    createFileRoute: () => (config: Record<string, unknown>) => config,
  }
})

const mockComplete = vi.fn()
const mockToastError = vi.fn()
const mockSetPkceState = vi.fn()

vi.mock('@/lib/auth-utils', () => ({
  completeFirstPartyPkceCallback: (...args: unknown[]) => mockComplete(...args),
}))

vi.mock('@/stores/auth-store', () => ({
  useAuthStore: {
    getState: () => ({
      // `undefined` = default live transaction; tests may set `null` to
      // simulate a missing/expired flow.
      getPkceState: () =>
        mockPkceState === undefined
          ? {
              realmId: 'test-realm',
              clientId: 'admin-web-console',
              redirectUri: 'http://localhost:3000/callback',
              state: 'st-1',
              codeVerifier: 'v',
              expiresAt: Date.now() + 60_000,
            }
          : mockPkceState,
      setPkceState: mockSetPkceState,
    }),
  },
}))

vi.mock('sonner', () => ({
  toast: { error: (...args: unknown[]) => mockToastError(...args) },
}))

import { FirstPartyCallbackPage } from '../callback'

// Mutable so individual cases can simulate a missing PKCE transaction.
let mockPkceState: Record<string, unknown> | null | undefined

function setUrl(url: string) {
  window.history.pushState({}, '', url)
}

describe('FirstParty callback route', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    mockPkceState = undefined
  })

  afterEach(() => {
    setUrl('/callback')
  })

  it('completes the exchange once and routes to the authenticated landing page', async () => {
    setUrl('/callback?code=ac_single_use&state=st-1')
    mockComplete.mockResolvedValue('/user/profile')

    render(<FirstPartyCallbackPage />)

    await waitFor(() => {
      expect(mockNavigate).toHaveBeenCalledWith({
        href: '/test-realm/user/profile',
        replace: true,
      })
    })
    expect(mockComplete).toHaveBeenCalledTimes(1)
    expect(mockToastError).not.toHaveBeenCalled()
  })

  it('bounces to the originating realm login on provider denial', async () => {
    setUrl('/callback?error=access_denied&state=st-1')

    render(<FirstPartyCallbackPage />)

    await waitFor(() => {
      expect(mockNavigate).toHaveBeenCalledWith({
        href: '/test-realm/auth/login',
        replace: true,
      })
    })
    expect(mockToastError).toHaveBeenCalledTimes(1)
    // The backend consumed the downstream state on denial, so the route must
    // clear the local PKCE transaction too — otherwise the next social-login
    // attempt would reuse the spent state and fail until the TTL lapses.
    expect(mockSetPkceState).toHaveBeenCalledWith(null)
    // Denial never attempts an exchange — there is no code to exchange.
    expect(mockComplete).not.toHaveBeenCalled()
  })

  it('bounces to login when the exchange fails or the flow is gone', async () => {
    setUrl('/callback?code=ac_expired&state=st-1')
    mockComplete.mockRejectedValue(new Error('PKCE token exchange failed; please sign in again.'))

    render(<FirstPartyCallbackPage />)

    await waitFor(() => {
      expect(mockNavigate).toHaveBeenCalledWith({
        href: '/test-realm/auth/login',
        replace: true,
      })
    })
    expect(mockToastError).toHaveBeenCalledTimes(1)
  })

  it('falls back to / when no PKCE transaction reveals the realm', async () => {
    mockPkceState = null
    setUrl('/callback?error=access_denied')

    render(<FirstPartyCallbackPage />)

    await waitFor(() => {
      expect(mockNavigate).toHaveBeenCalledWith({ href: '/', replace: true })
    })
  })

  it('renders a pending state while the exchange is in flight', async () => {
    setUrl('/callback?code=ac_slow&state=st-1')
    let resolveExchange: (path: string) => void = () => {}
    mockComplete.mockReturnValue(
      new Promise<string>((resolve) => {
        resolveExchange = resolve
      })
    )

    render(<FirstPartyCallbackPage />)
    expect(await screen.findByTestId('first-party-callback-pending')).toBeInTheDocument()

    resolveExchange('/user/profile')
    await waitFor(() => {
      expect(mockNavigate).toHaveBeenCalled()
    })
  })
})
