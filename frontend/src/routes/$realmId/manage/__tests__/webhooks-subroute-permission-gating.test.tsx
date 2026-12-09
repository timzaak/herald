/**
 * Webhooks sub-route permission gating test (US-WEP-001).
 *
 * The list page answers a visitor without `webhooks.view` with an
 * access-denied notice, and hides every management entry point from a
 * visitor without `webhooks.manage`. The sub-routes used to skip those
 * checks: a direct URL rendered the form (or threw the fetch's 403 into the
 * error boundary) while the menu entry was hidden — one visitor, two
 * different answers. Pins that the reveal route answers like the list page
 * (view only; a direct visit without router state bounces back to the list
 * inside the page), the form routes render nothing short of view+manage —
 * a view-only visitor's every save would only 403 — and that the edit
 * route decides before it fetches.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, screen, waitFor } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { Suspense } from 'react'

vi.mock('@/hooks/use-permission', () => ({
  usePermission: vi.fn(),
}))

vi.mock('@tanstack/react-router', () => ({
  createFileRoute: () => (config: Record<string, unknown>) => config,
}))

vi.mock('@/lib/realm-routing', () => ({
  useResolvedRealmId: () => 'test-realm',
  useLastPathSegment: () => 'webhook-1',
}))

vi.mock('@/data/query-options', () => ({
  webhookQueryOptions: vi.fn(),
}))

// The lazy pages are stubbed so "did the sub-route mount its page?" is a
// plain testid lookup.
vi.mock('@/components/webhooks/webhook-subscription-form-page', () => ({
  WebhookSubscriptionFormPage: ({ mode }: { mode: string }) => (
    <div data-testid="webhook-form-stub">{mode}</div>
  ),
}))

vi.mock('@/components/webhooks/webhook-secret-reveal-page', () => ({
  WebhookSecretRevealPage: () => <div data-testid="webhook-reveal-stub" />,
}))

vi.mock('@/components/shared', () => ({
  AccessDenied: ({ message }: { message?: string }) => (
    <div data-testid="access-denied">{message}</div>
  ),
  SpinnerFallback: () => <div data-testid="spinner" />,
}))

import { usePermission } from '@/hooks/use-permission'
import { webhookQueryOptions } from '@/data/query-options'
import { NewWebhookPage } from '../webhooks.new'
import { EditWebhookPage } from '../webhooks.$webhookId.edit'
import { RevealWebhookSecretPage } from '../webhooks.reveal'

const ACCESS_DENIED_TEXT = 'Access denied: You do not have permission to view webhook subscriptions'

const formRoutes = [
  { name: 'new', Page: NewWebhookPage },
  { name: 'edit', Page: EditWebhookPage },
] as const

function grantPermissions(permissions: string[]) {
  vi.mocked(usePermission).mockReturnValue({
    hasPermission: (permission: string) => permissions.includes(permission),
    hasAnyPermission: (list: string[]) => list.some((p) => permissions.includes(p)),
    hasAllPermissions: (list: string[]) => list.every((p) => permissions.includes(p)),
    hasRole: () => false,
    hasAnyRole: () => false,
    hasAdminPermission: false,
    permissions,
    roles: [],
    isLoading: false,
  })
}

function renderPage(ui: React.ReactElement) {
  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } })
  return render(
    <QueryClientProvider client={queryClient}>
      <Suspense fallback={<div data-testid="suspense" />}>{ui}</Suspense>
    </QueryClientProvider>
  )
}

describe('webhooks sub-route permission gating', () => {
  beforeEach(() => {
    vi.clearAllMocks()
  })

  describe.each(formRoutes)('$name', ({ Page }) => {
    it('answers a visitor without webhooks.view with the list page notice, never the page', () => {
      grantPermissions([])

      renderPage(<Page />)

      expect(screen.getByTestId('access-denied')).toHaveTextContent(ACCESS_DENIED_TEXT)
      expect(screen.queryByTestId('webhook-form-stub')).not.toBeInTheDocument()
    })

    it('answers a view-only visitor with the notice too — the form is a management surface (every save would only 403)', () => {
      grantPermissions(['webhooks.view'])

      renderPage(<Page />)

      expect(screen.getByTestId('access-denied')).toHaveTextContent(ACCESS_DENIED_TEXT)
      expect(screen.queryByTestId('webhook-form-stub')).not.toBeInTheDocument()
    })

    it('renders the form for a visitor holding webhooks.view and webhooks.manage', async () => {
      grantPermissions(['webhooks.view', 'webhooks.manage'])
      vi.mocked(webhookQueryOptions).mockReturnValue({
        queryKey: ['webhook', 'test-realm', 'webhook-1'],
        queryFn: () => Promise.resolve({ id: 'webhook-1' }),
      } as ReturnType<typeof webhookQueryOptions>)

      renderPage(<Page />)

      expect(await screen.findByTestId('webhook-form-stub')).toBeInTheDocument()
      expect(screen.queryByTestId('access-denied')).not.toBeInTheDocument()
    })
  })

  describe('reveal sub-route', () => {
    it('answers a visitor without webhooks.view with the list page notice, never the page', () => {
      grantPermissions([])

      renderPage(<RevealWebhookSecretPage />)

      expect(screen.getByTestId('access-denied')).toHaveTextContent(ACCESS_DENIED_TEXT)
      expect(screen.queryByTestId('webhook-reveal-stub')).not.toBeInTheDocument()
    })

    it('renders the page for a visitor holding webhooks.view (a stateless direct visit bounces back to the list inside the page)', async () => {
      grantPermissions(['webhooks.view'])

      renderPage(<RevealWebhookSecretPage />)

      expect(await screen.findByTestId('webhook-reveal-stub')).toBeInTheDocument()
      expect(screen.queryByTestId('access-denied')).not.toBeInTheDocument()
    })
  })

  it('edit decides on the permissions before fetching the webhook (the fetch would only be a 403)', () => {
    grantPermissions([])

    renderPage(<EditWebhookPage />)

    expect(screen.getByTestId('access-denied')).toBeInTheDocument()
    expect(webhookQueryOptions).not.toHaveBeenCalled()
  })

  it('edit fetches the webhook addressed by the URL once the permissions hold', async () => {
    grantPermissions(['webhooks.view', 'webhooks.manage'])
    vi.mocked(webhookQueryOptions).mockReturnValue({
      queryKey: ['webhook', 'test-realm', 'webhook-1'],
      queryFn: () => Promise.resolve({ id: 'webhook-1' }),
    } as ReturnType<typeof webhookQueryOptions>)

    renderPage(<EditWebhookPage />)

    await waitFor(() => {
      expect(webhookQueryOptions).toHaveBeenCalledWith('test-realm', 'webhook-1')
    })
  })
})
