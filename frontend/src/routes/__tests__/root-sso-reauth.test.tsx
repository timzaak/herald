/**
 * @vitest-environment jsdom
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'
import { isRedirect } from '@tanstack/react-router'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import {
  ADMIN_WEB_CONSOLE_CLIENT_ID,
  USER_ACCOUNT_CENTER_CLIENT_ID,
} from '@/lib/constants/auth-constants'
import { useAuthStore } from '@/stores/auth-store'

// First-party switch-client SSO re-auth interception (US-SP-008) at the root route:
// record the pending switch and fall back to the SOURCE home BEFORE the target loaders
// fire; a verified ticket completes it; a plain 403 (no admin permission) never opens the dialog.

const mockInitializeAuth = vi.fn()
const mockCompleteSwitch = vi.fn()

vi.mock('@/lib/auth-utils', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/lib/auth-utils')>()),
  initializeAuth: (...args: unknown[]) => mockInitializeAuth(...args),
  logoutFlow: vi.fn(),
  completeFirstPartyClientSwitchWithReauth: (...args: unknown[]) => mockCompleteSwitch(...args),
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
    useRouter: () => ({
      // A tenant-prefixed path so resolvedRealmFromPath yields 'test-realm'
      // (matching the pending switch's realm) in RootComponent.
      state: { location: { pathname: '/test-realm/user/profile' } },
      navigate: mockRouterNavigate,
    }),
    // RootComponent renders <Outlet /> outside any RouterProvider; the child
    // tree is irrelevant to the dialog contract under test.
    Outlet: () => null,
  }
})

const mockRouterNavigate = vi.fn()
const mockBeginReauth = vi.fn()
const mockVerifyReauth = vi.fn()

vi.mock('@/lib/api-generated', () => ({
  handleBeginReauth: (...args: unknown[]) => mockBeginReauth(...args),
  handleVerifyReauth: (...args: unknown[]) => mockVerifyReauth(...args),
}))

vi.mock('@/data/query-options', () => ({
  consentStatusQueryOptions: () => ({
    queryKey: ['consent-status', 'test-realm'],
    queryFn: async () => ({ items: [] }),
    enabled: false,
  }),
  recordConsentMutation: vi.fn(),
  toRecordConsentRequestFromStatus: () => ({}),
  queryKeys: { consentStatus: () => ['consent-status'] },
}))

vi.mock('@/components/legal/ReconsentDialog', () => ({
  ReconsentDialog: () => <div data-testid="reconsent-dialog" />,
}))

vi.mock('@/components/ui/sonner', () => ({
  Toaster: () => null,
}))

vi.mock('@/components/devtools', () => ({
  Devtools: () => null,
}))

import { Route as RootRoute } from '../__root'
import { runRootBeforeLoad } from '@/test/utils/root-route'

// RootComponent is module-private in __root.tsx; the raw-config router mock
// exposes it via the route's `component` field.
const RootComponent = (RootRoute as unknown as { component: React.ComponentType }).component

function renderRootComponent() {
  return render(
    <QueryClientProvider
      client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}
    >
      <RootComponent />
    </QueryClientProvider>
  )
}

describe('root route switch-client SSO reauth interception', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    useAuthStore.setState({
      realmId: 'test-realm',
      isAuthenticated: true,
      pendingSsoReauth: null,
      user: { id: 'user-1', email: 'user@example.com', nickname: null, status: 'normal' as const },
    })
    mockBeginReauth.mockResolvedValue({
      data: { availableFactors: ['password'], challenge: null },
      error: undefined,
    })
    mockVerifyReauth.mockResolvedValue({ data: { reauthToken: 'tk-1' }, error: undefined })
  })

  it('records the pending switch and falls back to the source user home before the target route loads', async () => {
    mockInitializeAuth.mockResolvedValue({
      authenticated: true,
      clientId: USER_ACCOUNT_CENTER_CLIENT_ID,
      reauthRequiredForClientId: ADMIN_WEB_CONSOLE_CLIENT_ID,
    })

    const error = await runRootBeforeLoad(RootRoute, '/test-realm/manage/users').catch(
      (thrown) => thrown
    )
    expect(useAuthStore.getState().pendingSsoReauth).toEqual({
      realmId: 'test-realm',
      targetClientId: ADMIN_WEB_CONSOLE_CLIENT_ID,
      targetPath: '/test-realm/manage/users',
    })
    expect(isRedirect(error)).toBe(true)
    expect(JSON.stringify(error)).toContain('user/profile')
  })

  it('falls back to /manage when the source session is the admin console', async () => {
    mockInitializeAuth.mockResolvedValue({
      authenticated: true,
      clientId: ADMIN_WEB_CONSOLE_CLIENT_ID,
      reauthRequiredForClientId: USER_ACCOUNT_CENTER_CLIENT_ID,
    })

    const error = await runRootBeforeLoad(RootRoute, '/test-realm/user/profile').catch(
      (thrown) => thrown
    )
    expect(isRedirect(error)).toBe(true)
    expect(JSON.stringify(error)).toContain('/manage')
  })

  it('a plain 403 (no admin permission) never records a pending switch', async () => {
    mockInitializeAuth.mockResolvedValue({
      authenticated: true,
      clientId: USER_ACCOUNT_CENTER_CLIENT_ID,
    })

    await expect(runRootBeforeLoad(RootRoute, '/test-realm/user/profile')).resolves.toMatchObject({
      realmContext: { realmId: 'test-realm' },
    })
    expect(useAuthStore.getState().pendingSsoReauth).toBeNull()
  })

  it('renders the dialog for a pending switch and completes the switch + original-path navigation on verify', async () => {
    useAuthStore.setState({
      pendingSsoReauth: {
        realmId: 'test-realm',
        targetClientId: ADMIN_WEB_CONSOLE_CLIENT_ID,
        targetPath: '/test-realm/manage/users',
      },
    })
    mockCompleteSwitch.mockResolvedValue(undefined)

    renderRootComponent()

    expect(await screen.findByTestId('sso-reauth-dialog')).toBeInTheDocument()

    await userEvent
      .setup({ delay: null })
      .type(screen.getByTestId('sso-reauth-password-input'), 'pw-1')
    await userEvent.setup({ delay: null }).click(screen.getByTestId('sso-reauth-verify-button'))

    await waitFor(() =>
      expect(mockCompleteSwitch).toHaveBeenCalledWith(
        'test-realm',
        ADMIN_WEB_CONSOLE_CLIENT_ID,
        'tk-1'
      )
    )
    await waitFor(() => {
      expect(useAuthStore.getState().pendingSsoReauth).toBeNull()
    })
    await waitFor(() =>
      expect(mockRouterNavigate).toHaveBeenCalledWith({ href: '/test-realm/manage/users' })
    )
    expect(screen.queryByTestId('sso-reauth-dialog')).not.toBeInTheDocument()
  })

  it('cancelling closes the dialog, clears the pending switch, and never navigates', async () => {
    useAuthStore.setState({
      pendingSsoReauth: {
        realmId: 'test-realm',
        targetClientId: ADMIN_WEB_CONSOLE_CLIENT_ID,
        targetPath: '/test-realm/manage/users',
      },
    })

    renderRootComponent()
    await screen.findByTestId('sso-reauth-dialog')

    await userEvent.setup({ delay: null }).click(screen.getByTestId('sso-reauth-cancel-button'))

    expect(useAuthStore.getState().pendingSsoReauth).toBeNull()
    expect(screen.queryByTestId('sso-reauth-dialog')).not.toBeInTheDocument()
    expect(mockRouterNavigate).not.toHaveBeenCalled()
    expect(mockCompleteSwitch).not.toHaveBeenCalled()
  })

  it('a failed switch (expired ticket) keeps the dialog open with the error copy and the pending switch', async () => {
    useAuthStore.setState({
      pendingSsoReauth: {
        realmId: 'test-realm',
        targetClientId: ADMIN_WEB_CONSOLE_CLIENT_ID,
        targetPath: '/test-realm/manage/users',
      },
    })
    mockCompleteSwitch.mockRejectedValue(Object.assign(new Error('expired'), { status: 409 }))

    renderRootComponent()
    await screen.findByTestId('sso-reauth-dialog')

    const user = userEvent.setup({ delay: null })
    await user.type(await screen.findByTestId('sso-reauth-password-input'), 'pw-1')
    await user.click(screen.getByTestId('sso-reauth-verify-button'))

    expect(await screen.findByTestId('sso-reauth-error-message')).toHaveTextContent(
      /re-authentication has expired/i
    )
    expect(useAuthStore.getState().pendingSsoReauth).not.toBeNull()
    expect(mockRouterNavigate).not.toHaveBeenCalled()
  })
})
