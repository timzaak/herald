import { beforeEach, describe, expect, it, vi } from 'vitest'
import { render, screen, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import {
  createMemoryHistory,
  createRootRouteWithContext,
  createRoute,
  createRouter,
  Outlet,
  RouterProvider,
} from '@tanstack/react-router'
import { http, HttpResponse } from 'msw'
import { server } from '@/test/mocks/server'
import { useAuthStore } from '@/stores/auth-store'

const session = vi.hoisted(() => ({ permissions: [] as string[] }))
vi.mock('@/lib/auth-utils', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/lib/auth-utils')>()),
  initializeAuth: (realmId: string, clientId: string) => {
    useAuthStore.setState({
      realmId,
      isAuthenticated: true,
      permissions: session.permissions,
      user: { id: 'guard-user', email: 'user@example.com', status: 1 },
    })
    return Promise.resolve({ authenticated: true, clientId })
  },
}))

import { Route as AppRoot } from '@/routes/__root'

function Probe() {
  return <div data-testid="probe">ok</div>
}

function renderAt(pathname: string) {
  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  const root = createRootRouteWithContext<{ queryClient: QueryClient }>()({
    beforeLoad: AppRoot.options.beforeLoad,
    component: Outlet,
    errorComponent: ({ error }) => <div data-testid="realm-error">{error.message}</div>,
  })
  const dashboard = createRoute({
    getParentRoute: () => root,
    path: '/$realmId/manage',
    component: Probe,
  })
  const billingSection = createRoute({
    getParentRoute: () => root,
    path: '/$realmId/manage/billing/payment-providers',
    component: Probe,
  })
  const profile = createRoute({
    getParentRoute: () => root,
    path: '/$realmId/user/profile',
    component: Probe,
  })
  const router = createRouter({
    routeTree: root.addChildren([dashboard, billingSection, profile]),
    context: { queryClient },
    history: createMemoryHistory({ initialEntries: [pathname] }),
  })
  render(
    <QueryClientProvider client={queryClient}>
      <RouterProvider router={router} />
    </QueryClientProvider>
  )
  return router
}

beforeEach(() => {
  useAuthStore.getState().reset()
  session.permissions = []
  // Main domain: the Host resolve lookup 404s, so the realm comes from the
  // /{realmId} path prefix.
  server.use(
    http.get(
      '*/api/public-config/custom-domain/resolve',
      () => new HttpResponse(null, { status: 404 })
    )
  )
})

/**
 * WHY: the /manage dashboard index is gated on `dashboard.view` (the stats
 * API behind it 403s otherwise). A section-scoped admin who enters /manage
 * must be forwarded to the first console section they can open instead of
 * staring at a dead dashboard; a user with no manage permission at all keeps
 * the legacy bounce to the user profile.
 */
describe('manage dashboard guard routes on what the page requires', () => {
  it('forwards a billing-only admin from /manage to the billing section', async () => {
    session.permissions = ['billing.view']
    const router = renderAt('/realm-001/manage')
    expect(await screen.findByTestId('probe')).toBeInTheDocument()
    await waitFor(() =>
      expect(router.state.location.pathname).toBe('/realm-001/manage/billing/payment-providers')
    )
  })

  it('keeps a dashboard.view holder on the dashboard', async () => {
    session.permissions = ['dashboard.view', 'billing.view']
    const router = renderAt('/realm-001/manage')
    expect(await screen.findByTestId('probe')).toBeInTheDocument()
    await waitFor(() => expect(router.state.location.pathname).toBe('/realm-001/manage'))
  })

  it('still bounces a no-admin-permission session to the user profile', async () => {
    session.permissions = []
    const router = renderAt('/realm-001/manage')
    expect(await screen.findByTestId('probe')).toBeInTheDocument()
    await waitFor(() => expect(router.state.location.pathname).toBe('/realm-001/user/profile'))
  })

  it('leaves section routes alone (their pages gate themselves)', async () => {
    session.permissions = ['billing.view']
    const router = renderAt('/realm-001/manage/billing/payment-providers')
    expect(await screen.findByTestId('probe')).toBeInTheDocument()
    await waitFor(() =>
      expect(router.state.location.pathname).toBe('/realm-001/manage/billing/payment-providers')
    )
  })
})
