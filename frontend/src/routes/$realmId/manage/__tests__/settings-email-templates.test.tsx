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
import { makeEmailTemplateList } from '@/test/fixtures/email-templates'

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

// Radix keeps every TabsContent mounted (hidden): heavy sibling panels stay
// stubbed so only the email tab's surfaces are under test.
vi.mock('@/components/oauth-config/provider-config-page', () => ({
  ProviderConfigPage: () => <div data-testid="providers-stub" />,
}))
vi.mock('@/components/settings/LegalAgreementTab', () => ({
  LegalAgreementTab: () => <div data-testid="legal-stub" />,
}))

import { SettingsPage } from '../settings'

function installEmailTemplatesHandler() {
  server.use(
    http.get(`${API_BASE_URL}/api/configs/email/templates`, () =>
      HttpResponse.json(makeEmailTemplateList())
    )
  )
}

// Minimal handlers for the OTHER Settings-page queries: mounting every tab
// would otherwise fire MSW-unhandled requests. Not under test.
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
    http.get(`${API_BASE_URL}/api/configs/sms/status`, () =>
      HttpResponse.json({ configured: false, missingFields: [] })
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
      HttpResponse.json({ enabled: false, defaultCountryCode: '+86', smsConfigured: false })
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

describe('Settings email tab wiring (email-template)', () => {
  let queryClient: QueryClient

  beforeEach(() => {
    vi.clearAllMocks()
    queryClient = createTestQueryClient()
    installEmailTemplatesHandler()
    installSiblingTabHandlers()
  })

  it('GIVEN the settings page WHEN opening the email tab THEN the channel form and the templates panel render together, panel below the form, with sources resolved from the list endpoint', async () => {
    const user = userEvent.setup({ delay: null })

    render(
      <QueryClientProvider client={queryClient}>
        <Suspense fallback={<div data-testid="settings-suspense">Loading…</div>}>
          <SettingsPage />
        </Suspense>
      </QueryClientProvider>
    )

    await screen.findByTestId('email-tab', undefined, { timeout: 5000 })
    await user.click(screen.getByTestId('email-tab'))

    const channelSaveButton = await screen.findByTestId('email-save-button')
    const panel = await screen.findByTestId('email-templates-panel')
    expect(channelSaveButton).toBeInTheDocument()
    expect(panel).toBeInTheDocument()
    expect(
      channelSaveButton.compareDocumentPosition(panel) & Node.DOCUMENT_POSITION_FOLLOWING
    ).toBeTruthy()

    expect(await screen.findByTestId('email-template-slot-verify_email-source')).toHaveTextContent(
      'Custom'
    )
    expect(screen.getByTestId('email-template-slot-verify_email:zh-CN-source')).toHaveTextContent(
      'Custom'
    )
    expect(screen.getByTestId('email-template-slot-reset_password-source')).toHaveTextContent(
      'Global'
    )
    expect(
      screen.getByTestId('email-template-card-verify_email-add-variant-button')
    ).not.toBeDisabled()
  })
})
