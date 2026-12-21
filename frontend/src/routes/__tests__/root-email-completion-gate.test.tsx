/**
 * @vitest-environment jsdom
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'
import { isRedirect } from '@tanstack/react-router'
import { USER_ACCOUNT_CENTER_CLIENT_ID } from '@/lib/constants/auth-constants'
import { useAuthStore } from '@/stores/auth-store'

/**
 * The __root loader's placeholder-email completion gate, pinned at the loader
 * level.
 *
 * Accounts created by third-party sign-ins that return no address hold a
 * deterministic `*.placeholder` mailbox; until a real one is bound they must
 * be kept on the bind page (non-skippable progressive profiling). Only this
 * file runs the real root loader for those paths, so the gate cannot regress
 * silently:
 * - any business page redirects a placeholder user to /user/bind-email;
 * - the bind page itself and the mailed-link confirm page stay reachable
 *   (otherwise the flow dead-ends on its own guard);
 * - /auth/consent stays reachable (downstream authorization completion is
 *   deliberately NOT gated — frontend-only interception for now);
 * - real-mailbox users are untouched.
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
      realmId: pathname.split('/')[1] || '',
      isCustomDomain: false,
    }),
  }
})

// Return the raw route config so `beforeLoad` sits at the top level of the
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

function signInAs(email: string) {
  useAuthStore.setState({
    realmId: 'test-realm',
    user: { id: 'user-1', email, nickname: null, status: 'normal' as const },
  })
}

describe('__root loader placeholder-email completion gate', () => {
  beforeEach(() => {
    mockInitializeAuth.mockResolvedValue({
      authenticated: true,
      clientId: USER_ACCOUNT_CENTER_CLIENT_ID,
    })
  })

  it('redirects a placeholder user from a business page to the bind page', async () => {
    signInAs('some-sub@apple.placeholder')

    const error = await runRootBeforeLoad(RootRoute, '/test-realm/user/profile').catch(
      (thrown) => thrown
    )
    expect(isRedirect(error)).toBe(true)
    expect(JSON.stringify(error)).toContain('user/bind-email')
  })

  it('lets the placeholder user stay on the bind page itself (the flow must not dead-end)', async () => {
    signInAs('some-sub@apple.placeholder')

    await expect(
      runRootBeforeLoad(RootRoute, '/test-realm/user/bind-email')
    ).resolves.toMatchObject({ realmContext: { realmId: 'test-realm' } })
  })

  it('lets the placeholder user open the mailed-link confirm page', async () => {
    // The emailed link must land on the confirm page in the SAME logged-in
    // browser; bouncing it would make the one-time code unusable.
    signInAs('some-sub@apple.placeholder')

    await expect(
      runRootBeforeLoad(RootRoute, '/test-realm/user/change-email/confirm')
    ).resolves.toMatchObject({ realmContext: { realmId: 'test-realm' } })
  })

  it('lets a placeholder user complete a pending downstream authorization on /auth/consent', async () => {
    // Downstream (third-party client) authorization is deliberately not
    // gated yet; stranding the consent continuation would drop
    // oauthClientId/redirectUri/state and break the authorize.
    signInAs('some-sub@apple.placeholder')

    await expect(runRootBeforeLoad(RootRoute, '/test-realm/auth/consent')).resolves.toMatchObject({
      realmContext: { realmId: 'test-realm' },
    })
  })

  it('does not intercept a real-mailbox user (the gate is inert without a placeholder)', async () => {
    signInAs('user@example.com')

    await expect(runRootBeforeLoad(RootRoute, '/test-realm/user/profile')).resolves.toMatchObject({
      realmContext: { realmId: 'test-realm' },
    })
  })
})
