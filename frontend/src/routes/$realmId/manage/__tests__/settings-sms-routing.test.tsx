/**
 * @vitest-environment jsdom
 */
import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, screen } from '@testing-library/react'
import { userEvent } from '@testing-library/user-event'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { http, HttpResponse } from 'msw'
import { Suspense } from 'react'
import { server } from '@/test/mocks/server'

const API_BASE_URL = 'http://localhost:3000'

vi.mock('@tanstack/react-router', async () => {
  const actual =
    await vi.importActual<typeof import('@tanstack/react-router')>('@tanstack/react-router')
  return {
    ...actual,
    createFileRoute: () => (config: Record<string, unknown>) => ({
      useParams: () => ({ realmId: 'test-realm' }),
      ...config,
    }),
  }
})

vi.mock('@/hooks/use-auth', () => ({
  useAuth: () => ({
    isAuthenticated: true,
    isLoading: false,
    realmId: 'test-realm',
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

// Radix unmounts inactive TabsContent (no forceMount on the sibling tabs), so
// heavy sibling panels stay stubbed: only the sms tab's surfaces are under test.
vi.mock('@/components/oauth-config/provider-config-page', () => ({
  ProviderConfigPage: () => <div data-testid="providers-stub" />,
}))
vi.mock('@/components/settings/LegalAgreementTab', () => ({
  LegalAgreementTab: () => <div data-testid="legal-stub" />,
}))
vi.mock('@/components/settings/email-templates-panel', () => ({
  EmailTemplatesPanel: () => <div data-testid="email-templates-stub" />,
}))

import { SettingsPage } from '../settings'

// Wiring contract (US-SP-005): the sms tab hosts the single-channel
// `SmsConfigForm` with `SmsRoutingPanel` BELOW it; the routing GET returns a
// routed configuration so the panel resolves its draft from real MSW data.
function installSmsHandlers() {
  server.use(
    http.get(`${API_BASE_URL}/api/configs/sms/status`, () =>
      HttpResponse.json({
        configured: true,
        provider: null,
        missingFields: [],
        mode: 'routed',
        channelCount: 1,
        routeCount: 1,
        allowedRegions: ['CN'],
      })
    ),
    http.get(`${API_BASE_URL}/api/configs/sms/routing`, () =>
      HttpResponse.json({
        mode: 'routed',
        channels: [
          {
            id: 'aliyun-main',
            name: 'Aliyun Main',
            provider: 'aliyun',
            aliyunAccessKeyId: 'LTAI-1',
            aliyunSignName: 'Herald',
            hasSecret: true,
            defaultLocale: 'en',
            defaultTemplateId: 'SMS_1',
            templates: {},
          },
        ],
        routes: [{ id: 'r-1', name: 'CN route', channelId: 'aliyun-main', regions: ['CN'] }],
      })
    ),
    http.get(`${API_BASE_URL}/api/user/phone`, () =>
      HttpResponse.json({
        bound: false,
        maskedPhone: null,
        phoneLoginEnabled: false,
        smsConfigured: true,
        bindAllowed: false,
      })
    )
  )
}

// Minimal handlers for the OTHER Settings-page queries: the page fires these
// at the top level regardless of the active tab, so they need MSW coverage.
// Not under test.
function installSiblingTabHandlers() {
  server.use(
    http.get(`${API_BASE_URL}/api/realms/test-realm`, () =>
      HttpResponse.json({ id: 'test-realm', name: 'Test Realm', description: '' })
    ),
    http.get(`${API_BASE_URL}/api/configs`, () => HttpResponse.json([])),
    http.get(`${API_BASE_URL}/api/configs/ldap`, () => HttpResponse.json([])),
    http.get(`${API_BASE_URL}/api/configs/email/status`, () =>
      HttpResponse.json({ configured: false })
    ),
    http.get(`${API_BASE_URL}/api/realms/test-realm/config/passkey`, () =>
      HttpResponse.json({
        enabled: false,
        userVerification: 'preferred',
        crossPlatformAuthenticator: true,
      })
    ),
    http.get(`${API_BASE_URL}/api/realms/test-realm/config/email-otp`, () =>
      HttpResponse.json({ enabled: false, autoRegister: false })
    ),
    http.get(`${API_BASE_URL}/api/realms/test-realm/config/phone-login`, () =>
      HttpResponse.json({ enabled: false, defaultCountryCode: '+86', smsConfigured: true })
    ),
    http.get(`${API_BASE_URL}/api/realms/test-realm/config/white-label`, () =>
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

function createTestQueryClient() {
  return new QueryClient({
    defaultOptions: {
      queries: { retry: false, gcTime: 0, staleTime: 0 },
      mutations: { retry: false },
    },
  })
}

describe('Settings sms tab wiring (sms routing panel below the single-channel form)', () => {
  let queryClient: QueryClient

  beforeEach(() => {
    vi.clearAllMocks()
    queryClient = createTestQueryClient()
    installSmsHandlers()
    installSiblingTabHandlers()
  })

  it('GIVEN the settings page WHEN opening the sms tab THEN the single-channel form and the routing panel render together, panel below the form, seeded from the routing endpoint', async () => {
    const user = userEvent.setup({ delay: null })

    render(
      <QueryClientProvider client={queryClient}>
        <Suspense fallback={<div data-testid="settings-suspense">Loading…</div>}>
          <SettingsPage />
        </Suspense>
      </QueryClientProvider>
    )

    await screen.findByTestId('sms-tab', undefined, { timeout: 5000 })
    await user.click(screen.getByTestId('sms-tab'))

    const formSave = await screen.findByTestId('sms-save-button', undefined, { timeout: 5000 })
    const panel = await screen.findByTestId('sms-routing-panel', undefined, { timeout: 5000 })
    expect(formSave).toBeInTheDocument()
    expect(panel).toBeInTheDocument()
    expect(formSave.compareDocumentPosition(panel) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()

    expect(await screen.findByTestId('sms-routing-channel-0-has-secret-badge')).toBeInTheDocument()
    expect(screen.getByTestId('sms-config-mode-badge')).toBeInTheDocument()
    expect(screen.getByTestId('sms-config-allowed-regions')).toHaveTextContent('CN')
  })
})
