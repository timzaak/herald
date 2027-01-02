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
 * #17 cleared-row semantics (real SettingsPage over MSW): the batch upsert
 * rejects empty `config_value`, so clearing a saved email field must delete
 * its row — and a failed delete must stop the save, else the still-effective
 * value hides behind the switch's success toast (welcome-email precedent).
 */

const API_BASE_URL = 'http://localhost:3000'

// Mock `sonner` so the failed-delete test can observe `toast.error`.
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

function emailRow(configKey: string, configValue: string, isSecret = false): RealmConfigResponse {
  return {
    id: `row-${configKey}`,
    realmId: 'admin',
    configType: 'email',
    configKey,
    configValue,
    isSecret,
    enabled: true,
    createdAt: '2026-01-01T00:00:00Z',
    updatedAt: '2026-01-01T00:00:00Z',
  }
}

/** An SMTP realm whose stored username the admin is about to clear. */
const SMTP_ROWS = [
  emailRow('provider', 'smtp'),
  emailRow('from_address', 'no-reply@example.test'),
  emailRow('smtp_host', 'smtp.example.test'),
  emailRow('smtp_port', '587'),
  emailRow('smtp_username', 'mailer'),
  emailRow('smtp_encryption', 'starttls'),
  emailRow('smtp_password', '••••••••', true),
]

/**
 * MSW handlers for the generic configs endpoints the email card writes
 * through. The batch + delete handlers record their calls and mirror the
 * stored rows, so a refetch after invalidation sees what was saved.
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
          emailRow(config.configKey, config.configValue ?? '', config.isSecret ?? false),
        ]
      }
      return HttpResponse.json(rows)
    }),
    http.delete(`${API_BASE_URL}/api/configs/email/smtp_username`, () => {
      calls.del()
      if (deleteStatus !== 204) {
        return HttpResponse.json({ message: 'clear failed' }, { status: deleteStatus })
      }
      rows = rows.filter((row) => row.configKey !== 'smtp_username')
      return new HttpResponse(null, { status: 204 })
    })
  )

  return { calls }
}

/**
 * Minimal handlers for the *other* Settings-page queries so mounting every tab
 * does not fire unhandled requests. Not under test.
 */
function installSiblingTabHandlers() {
  server.use(
    http.get(`${API_BASE_URL}/api/realms/admin`, () =>
      HttpResponse.json({ id: 'admin', name: 'Platform', description: '' })
    ),
    http.get(`${API_BASE_URL}/api/configs/ldap`, () => HttpResponse.json([])),
    http.get(`${API_BASE_URL}/api/configs/email/status`, () =>
      HttpResponse.json({ configured: true })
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

/** Switches the visible tab to Email and waits for the card. */
async function openEmailTab(user: ReturnType<typeof userEvent.setup>) {
  await screen.findByTestId('email-tab', undefined, { timeout: 5000 })
  await user.click(screen.getByTestId('email-tab'))
  await screen.findByTestId('email-save-button')
}

describe('Settings Email tab — clearing a saved field (#17)', () => {
  beforeEach(() => {
    vi.clearAllMocks()
  })

  it('deletes the cleared row; the batch never carries an empty config_value', async () => {
    const user = userEvent.setup({ delay: null })
    const { calls } = installConfigHandlers(SMTP_ROWS)
    installSiblingTabHandlers()

    renderSettingsPage()
    await openEmailTab(user)

    // Read path: the stored username is what the admin is about to clear.
    const usernameInput = screen.getByTestId('email-smtp-username-input')
    await waitFor(() => {
      expect(usernameInput).toHaveValue('mailer')
    })

    await user.clear(usernameInput)
    await user.click(screen.getByTestId('email-save-button'))

    await waitFor(() => {
      expect(calls.batch).toHaveBeenCalledTimes(1)
    })
    // The write boundary rejects empty values, so the cleared username leaves
    // via DELETE — skipping it would leave the stored one silently in effect.
    expect(calls.del).toHaveBeenCalledTimes(1)
    const batchKeys = (calls.batch.mock.calls[0][0] as UpsertRealmConfigRequest[]).map(
      (row) => row.configKey
    )
    expect(batchKeys).not.toContain('smtp_username')
    expect(batchKeys).toEqual(
      expect.arrayContaining([
        'provider',
        'from_address',
        'smtp_host',
        'smtp_port',
        'smtp_encryption',
      ])
    )
    expect(calls.del.mock.invocationCallOrder[0]).toBeLessThan(
      calls.batch.mock.invocationCallOrder[0]
    )
  })

  it('stops the save when the cleared-row delete fails (the stored username is still in effect)', async () => {
    const user = userEvent.setup({ delay: null })
    const { calls } = installConfigHandlers(SMTP_ROWS, 500)
    installSiblingTabHandlers()

    // Registered after the sibling handlers, so it wins and can count refetches.
    const statusGets = vi.fn()
    server.use(
      http.get(`${API_BASE_URL}/api/configs/email/status`, () => {
        statusGets()
        return HttpResponse.json({ configured: true })
      })
    )

    renderSettingsPage()
    await openEmailTab(user)

    const statusGetsAfterMount = statusGets.mock.calls.length
    await user.clear(screen.getByTestId('email-smtp-username-input'))
    await user.click(screen.getByTestId('email-save-button'))

    await waitFor(() => {
      expect(toast.error).toHaveBeenCalledTimes(1)
    })
    expect(calls.del).toHaveBeenCalledTimes(1)
    expect(calls.batch).not.toHaveBeenCalled()
    // A delete may land before the failing one, so the aborted save must still
    // refresh the status — else the page keeps showing the pre-clear state.
    await waitFor(() => {
      expect(statusGets.mock.calls.length).toBeGreaterThan(statusGetsAfterMount)
    })
  })
})
