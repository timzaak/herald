/**
 * @vitest-environment jsdom
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'
import { QueryClient } from '@tanstack/react-query'
import { isRedirect } from '@tanstack/react-router'
import { USER_ACCOUNT_CENTER_CLIENT_ID } from '@/lib/constants/auth-constants'
import { useAuthStore } from '@/stores/auth-store'

/**
 * The __root loader's OAuth-consent exemption, pinned at loader level: /auth/
 * consent mounts for authenticated users (completing a pending third-party
 * authorize), so it must NOT bounce them — that silently drops the OAuth
 * continuation params. Only this file runs the real loader, so the exemption
 * cannot regress silently.
 */

const mockInitializeAuth = vi.fn()

vi.mock('@/lib/auth-utils', async (importOriginal) => ({
  // Only initializeAuth/logoutFlow are faked; permission readers run for
  // real so the loader's routing decisions stay the production ones.
  ...(await importOriginal<typeof import('@/lib/auth-utils')>()),
  initializeAuth: (...args: unknown[]) => mockInitializeAuth(...args),
  logoutFlow: vi.fn(),
}))

vi.mock('@/lib/realm-routing', async () => {
  const actual = await vi.importActual<typeof import('@/lib/realm-routing')>('@/lib/realm-routing')
  return {
    ...actual,
    resolveRealmContext: async (pathname: string) => ({
      realmId: 'test-realm',
      isCustomDomain: pathname.startsWith('/auth/'),
    }),
  }
})

// Return the raw route config so `loader` sits at the top level of the
// exported Route object (the real types nest it under `.options`).
vi.mock('@tanstack/react-router', async () => {
  const actual =
    await vi.importActual<typeof import('@tanstack/react-router')>('@tanstack/react-router')
  return {
    ...actual,
    createRootRouteWithContext: () => (config: Record<string, unknown>) => config,
  }
})

import { Route as RootRoute } from '../__root'
import { runRootBeforeLoad } from '@/test/utils/root-route'

describe('__root loader OAuth consent exemption', () => {
  beforeEach(() => {
    // initializeAuth is mocked here, so its store side effect — recording the
    // session's realm — must be simulated; the loader's cross-realm routing
    // reads exactly that. 'test-realm' matches every path used below.
    useAuthStore.setState({ realmId: 'test-realm' })
  })

  it.each(['/auth/saml-continue', '/test-realm/auth/saml-continue'])(
    'preserves the SAML transaction on %s',
    async (path) => {
      mockInitializeAuth.mockResolvedValue({
        authenticated: true,
        clientId: USER_ACCOUNT_CENTER_CLIENT_ID,
      })
      await expect(runRootBeforeLoad(RootRoute, path, undefined, '?tx=abc')).resolves.toMatchObject(
        { realmContext: { realmId: 'test-realm' } }
      )
    }
  )
  it('does not let a forged SAML redirect bypass the login guard', async () => {
    mockInitializeAuth.mockResolvedValue({
      authenticated: true,
      clientId: USER_ACCOUNT_CENTER_CLIENT_ID,
    })
    await expect(
      runRootBeforeLoad(
        RootRoute,
        '/test-realm/auth/login',
        undefined,
        '?redirect=%2Fauth%2Fsaml-continue%3Ftx%3Dabc'
      )
    ).rejects.toSatisfy(isRedirect)
  })
  it('lets an authenticated user stay on /auth/consent (no redirect, continuation params survive)', async () => {
    mockInitializeAuth.mockResolvedValue({
      authenticated: true,
      clientId: USER_ACCOUNT_CENTER_CLIENT_ID,
    })

    await expect(runRootBeforeLoad(RootRoute, '/test-realm/auth/consent')).resolves.toMatchObject({
      realmContext: { realmId: 'test-realm' },
    })
  })

  it('still bounces an authenticated user off a regular /auth page (the contrast that makes the exemption necessary)', async () => {
    mockInitializeAuth.mockResolvedValue({
      authenticated: true,
      clientId: USER_ACCOUNT_CENTER_CLIENT_ID,
    })

    const error = await runRootBeforeLoad(RootRoute, '/test-realm/auth/login').catch(
      (thrown) => thrown
    )
    expect(isRedirect(error)).toBe(true)
    expect(JSON.stringify(error)).toContain('user/profile')
  })

  it('lets a same-realm session reach /auth/login after a failed consent-ticket handoff (consentTicketFailed=1)', async () => {
    // The consent page forwards a failed ticket handoff to login: consent must
    // continue as the freshly logged-in account, not the restored session.
    // Without this exemption the authenticated-bounce above would drop the
    // OAuth continuation params and the flow could never finish.
    mockInitializeAuth.mockResolvedValue({
      authenticated: true,
      clientId: USER_ACCOUNT_CENTER_CLIENT_ID,
    })

    await expect(
      runRootBeforeLoad(
        RootRoute,
        '/test-realm/auth/login',
        new QueryClient(),
        'consentTicketFailed=1'
      )
    ).resolves.toMatchObject({
      realmContext: { realmId: 'test-realm' },
    })
  })

  it('lets an anonymous visitor reach /auth/consent (the page forwards to login itself, params preserved)', async () => {
    mockInitializeAuth.mockResolvedValue({
      authenticated: false,
      clientId: USER_ACCOUNT_CENTER_CLIENT_ID,
    })

    await expect(runRootBeforeLoad(RootRoute, '/test-realm/auth/consent')).resolves.toMatchObject({
      realmContext: { realmId: 'test-realm' },
    })
  })

  it('lets a cross-realm session reach /auth/login (the consent page forwards it there to re-authenticate)', async () => {
    // The refresh-token storage is shared across realms, so an admin-console
    // session can be restored on a third-party realm's pages. Bouncing such
    // a user off /auth/login would strand the consent forward — this is the
    // loader half of the cross-realm consent fix, the page half lives in
    // consent.tsx.
    useAuthStore.setState({ realmId: 'admin' })
    mockInitializeAuth.mockResolvedValue({
      authenticated: true,
      clientId: USER_ACCOUNT_CENTER_CLIENT_ID,
    })

    await expect(runRootBeforeLoad(RootRoute, '/test-realm/auth/login')).resolves.toMatchObject({
      realmContext: { realmId: 'test-realm' },
    })
  })

  it('requires the route realm on protected pages even if an unrelated session is authenticated', async () => {
    useAuthStore.setState({ realmId: 'admin' })
    mockInitializeAuth.mockResolvedValue({
      authenticated: true,
      clientId: USER_ACCOUNT_CENTER_CLIENT_ID,
    })
    const outcome = await runRootBeforeLoad(RootRoute, '/test-realm/user/profile').catch(
      (error) => error
    )
    expect(isRedirect(outcome)).toBe(true)
    expect(outcome.options).toMatchObject({ to: '/test-realm/auth/login' })
  })
})
