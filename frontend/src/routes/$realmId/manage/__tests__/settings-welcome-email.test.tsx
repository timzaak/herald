/**
 * @vitest-environment jsdom
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, screen, waitFor } from '@testing-library/react'
import { userEvent } from '@testing-library/user-event'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { http, HttpResponse } from 'msw'
import { Suspense } from 'react'
import { server } from '@/test/mocks/server'
import type { RealmConfigResponse, UpsertRealmConfigRequest } from '@/lib/api-generated/types.gen'

/**
 * US-WE-002 — Settings Platform tab, welcome-email card save integration.
 *
 * Renders the real `SettingsPage` as the admin realm against MSW so the page's
 * own mutations run end-to-end (no internal mutation functions are mocked).
 *
 * The card saves two config rows whose write rules differ. The switch is a
 * plain upsert. The Reply-To address can only be *set* through an upsert: the
 * write boundary refuses a blank value (only a parseable mailbox may be
 * stored), so clearing it must delete the row instead — and if that delete
 * fails the save must stop, because the address is still in effect and saving
 * the switch alone would misreport the outcome.
 */

const API_BASE_URL = 'http://localhost:3000'

// Mock `sonner` so the failed-clear test can observe `toast.error`.
vi.mock('sonner', () => ({
  toast: {
    success: vi.fn(),
    error: vi.fn(),
  },
}))

vi.mock('@tanstack/react-router', async () => {
  const actual =
    await vi.importActual<typeof import('@tanstack/react-router')>('@tanstack/react-router')
  return {
    ...actual,
    createFileRoute: () => (config: Record<string, unknown>) => ({
      // The Platform tab only renders for the admin realm.
      useParams: () => ({ realmId: 'admin' }),
      ...config,
    }),
  }
})

vi.mock('@/hooks/use-auth', () => ({
  useAuth: () => ({
    isAuthenticated: true,
    isLoading: false,
    realmId: 'admin',
    user: null,
    permissions: ['settings.view', 'settings.manage'],
    roles: [],
    hasAdminPermission: true,
    login: vi.fn(),
    logout: vi.fn(),
    setAuthStatus: vi.fn(),
    setIsLoading: vi.fn(),
    setUserPermissions: vi.fn(),
    setUserProfile: vi.fn(),
    reset: vi.fn(),
  }),
}))

vi.mock('@/components/oauth-config/provider-config-page', () => ({
  ProviderConfigPage: () => <div data-testid="providers-stub" />,
}))
vi.mock('@/components/settings/LegalAgreementTab', () => ({
  LegalAgreementTab: () => <div data-testid="legal-stub" />,
}))

import { SettingsPage } from '../settings'
import { toast } from 'sonner'

function welcomeEmailRow(configKey: string, configValue: string): RealmConfigResponse {
  return {
    id: `row-${configKey}`,
    realmId: 'admin',
    configType: 'welcome_email',
    configKey,
    configValue,
    isSecret: false,
    enabled: true,
    createdAt: '2026-01-01T00:00:00Z',
    updatedAt: '2026-01-01T00:00:00Z',
  }
}

/** The seeded deployment state: switch ON, no Reply-To row. */
const SWITCH_ON_ROWS = [welcomeEmailRow('enabled', 'true')]

const REPLY_TO_ROW = welcomeEmailRow('reply_to', 'ops@example.test')

/**
 * MSW handlers for the generic configs endpoints the card writes through. The
 * batch + delete handlers record their calls and mirror the stored rows, so a
 * refetch after invalidation sees what was saved.
 */
function installConfigHandlers(initialRows: RealmConfigResponse[], deleteStatus = 204) {
  let rows = initialRows
  const calls = {
    batch: vi.fn(),
    del: vi.fn(),
  }

  server.use(
    http.get(`${API_BASE_URL}/api/configs`, () => HttpResponse.json(rows)),
    http.post(`${API_BASE_URL}/api/configs/batch`, async ({ request }) => {
      const body = (await request.json()) as { configs: UpsertRealmConfigRequest[] }
      calls.batch(body.configs)
      for (const config of body.configs) {
        rows = [
          ...rows.filter((row) => row.configKey !== config.configKey),
          welcomeEmailRow(config.configKey, config.configValue ?? ''),
        ]
      }
      return HttpResponse.json(rows)
    }),
    http.delete(`${API_BASE_URL}/api/configs/welcome_email/reply_to`, () => {
      calls.del()
      if (deleteStatus !== 204) {
        return HttpResponse.json({ message: 'clear failed' }, { status: deleteStatus })
      }
      rows = rows.filter((row) => row.configKey !== 'reply_to')
      return new HttpResponse(null, { status: 204 })
    })
  )

  return { calls }
}

/**
 * Minimal handlers for the *other* Settings-page queries so mounting every tab
 * does not fire unhandled requests. Not under test.
 *
 * Radix keeps inactive TabsContent mounted (hidden), so EVERY tab's parse
 * helpers run on each render — an unmocked endpoint is passed through by MSW,
 * so anything listening on the local port 3000 leaks real responses into the
 * page and can crash it.
 */
function installSiblingTabHandlers() {
  server.use(
    http.get(`${API_BASE_URL}/api/realms/admin`, () =>
      HttpResponse.json({ id: 'admin', name: 'Platform', description: '' })
    ),
    http.get(`${API_BASE_URL}/api/configs/ldap`, () => HttpResponse.json([])),
    http.get(`${API_BASE_URL}/api/configs/email/status`, () =>
      HttpResponse.json({ configured: false })
    ),
    http.get(`${API_BASE_URL}/api/configs/sms/status`, () =>
      HttpResponse.json({ configured: false, missingFields: [] })
    ),
    http.get(`${API_BASE_URL}/api/realms/admin/config/passkey`, () =>
      HttpResponse.json({
        enabled: false,
        userVerification: 'preferred',
        crossPlatformAuthenticator: true,
      })
    ),
    http.get(`${API_BASE_URL}/api/realms/admin/config/email-otp`, () =>
      HttpResponse.json({ enabled: false, autoRegister: false })
    ),
    http.get(`${API_BASE_URL}/api/realms/admin/config/phone-login`, () =>
      HttpResponse.json({ enabled: false, defaultCountryCode: '+86', smsConfigured: false })
    ),
    http.get(`${API_BASE_URL}/api/realms/admin/config/white-label`, () =>
      HttpResponse.json({
        published: null,
        draft: null,
        hasPrevious: false,
        publishedUpdatedAt: null,
        draftUpdatedAt: null,
      })
    ),
    http.get(`${API_BASE_URL}/api/legal/admin/agreements`, () =>
      HttpResponse.json({ agreements: [] })
    )
  )
}

function renderSettingsPage() {
  const queryClient = new QueryClient({
    defaultOptions: {
      queries: { retry: false, gcTime: 0, staleTime: 0 },
      mutations: { retry: false },
    },
  })
  return render(
    <QueryClientProvider client={queryClient}>
      <Suspense fallback={<div data-testid="settings-suspense">Loading…</div>}>
        <SettingsPage />
      </Suspense>
    </QueryClientProvider>
  )
}

/** Switches the visible tab to the admin-only Platform tab and waits for the card. */
async function openPlatformTab(user: ReturnType<typeof userEvent.setup>) {
  await screen.findByTestId('platform-signup-tab', undefined, { timeout: 5000 })
  await user.click(screen.getByTestId('platform-signup-tab'))
  await screen.findByTestId('welcome-email-save-button')
}

describe('Settings Platform tab — welcome-email card save (US-WE-002)', () => {
  beforeEach(() => {
    vi.clearAllMocks()
  })

  it('saves the switch and the trimmed Reply-To as two upsert rows, without deleting anything', async () => {
    const user = userEvent.setup({ delay: null })
    const { calls } = installConfigHandlers(SWITCH_ON_ROWS)
    installSiblingTabHandlers()

    renderSettingsPage()
    await openPlatformTab(user)

    // Surrounding whitespace must not reach the write boundary: the stored
    // value has to be a parseable mailbox.
    await user.type(screen.getByTestId('welcome-email-reply-to-input'), ' ops@example.test ')
    await user.click(screen.getByTestId('welcome-email-save-button'))

    await waitFor(() => {
      expect(calls.batch).toHaveBeenCalledTimes(1)
    })
    expect(calls.batch).toHaveBeenCalledWith([
      {
        configType: 'welcome_email',
        configKey: 'enabled',
        configValue: 'true',
        isSecret: false,
        enabled: true,
      },
      {
        configType: 'welcome_email',
        configKey: 'reply_to',
        configValue: 'ops@example.test',
        isSecret: false,
        enabled: true,
      },
    ])
    expect(calls.del).not.toHaveBeenCalled()
  })

  it('shows the stored Reply-To, and clearing it deletes the row before saving the switch without it', async () => {
    const user = userEvent.setup({ delay: null })
    const { calls } = installConfigHandlers([...SWITCH_ON_ROWS, REPLY_TO_ROW])
    installSiblingTabHandlers()

    renderSettingsPage()
    await openPlatformTab(user)

    // Read path: the stored address is what the admin is about to clear.
    const replyToInput = screen.getByTestId('welcome-email-reply-to-input')
    await waitFor(() => {
      expect(replyToInput).toHaveValue('ops@example.test')
    })

    await user.clear(replyToInput)
    await user.click(screen.getByTestId('welcome-email-save-button'))

    await waitFor(() => {
      expect(calls.batch).toHaveBeenCalledTimes(1)
    })
    // A blank reply_to row can never be upserted (400 at the write boundary),
    // so the clear is a row delete and the batch carries the switch only.
    expect(calls.del).toHaveBeenCalledTimes(1)
    expect(calls.batch).toHaveBeenCalledWith([
      {
        configType: 'welcome_email',
        configKey: 'enabled',
        configValue: 'true',
        isSecret: false,
        enabled: true,
      },
    ])
    expect(calls.del.mock.invocationCallOrder[0]).toBeLessThan(
      calls.batch.mock.invocationCallOrder[0]
    )
  })

  it('stops the save when clearing the Reply-To fails (the address is still in effect, so a success toast for the switch alone would misreport it)', async () => {
    const user = userEvent.setup({ delay: null })
    const { calls } = installConfigHandlers([...SWITCH_ON_ROWS, REPLY_TO_ROW], 500)
    installSiblingTabHandlers()

    renderSettingsPage()
    await openPlatformTab(user)

    await user.clear(screen.getByTestId('welcome-email-reply-to-input'))
    await user.click(screen.getByTestId('welcome-email-save-button'))

    await waitFor(() => {
      expect(toast.error).toHaveBeenCalledTimes(1)
    })
    expect(calls.del).toHaveBeenCalledTimes(1)
    expect(calls.batch).not.toHaveBeenCalled()
  })

  it('treats an already-gone reply_to row as cleared: a 404 delete is idempotent success and the save proceeds', async () => {
    const user = userEvent.setup({ delay: null })
    // Another tab (or the demo teardown) deleted the row while this page's
    // configs cache still shows it — the DELETE then answers 404.
    const { calls } = installConfigHandlers([...SWITCH_ON_ROWS, REPLY_TO_ROW], 404)
    installSiblingTabHandlers()

    renderSettingsPage()
    await openPlatformTab(user)

    await waitFor(() => {
      expect(screen.getByTestId('welcome-email-reply-to-input')).toHaveValue('ops@example.test')
    })
    await user.clear(screen.getByTestId('welcome-email-reply-to-input'))
    await user.click(screen.getByTestId('welcome-email-save-button'))

    // The clear's end state is already achieved, so the save must reach the
    // switch row instead of reporting failure.
    await waitFor(() => {
      expect(calls.batch).toHaveBeenCalledTimes(1)
    })
    expect(calls.del).toHaveBeenCalledTimes(1)
    expect(toast.error).not.toHaveBeenCalled()
  })
})
