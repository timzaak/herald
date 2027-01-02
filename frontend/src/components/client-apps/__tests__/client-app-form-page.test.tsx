// Generated SDK create/updateClientApp mocked. Turnstile secret is write-only:
// empty always omits turnstileSecretKey; the stored secret is never echoed.

import { describe, it, expect, vi, beforeEach } from 'vitest'
import { render, screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { ClientAppFormPage } from '../client-app-form-page'
import type { ClientAppItem } from '@/lib/api-generated'

const createClientAppMock = vi.fn()
const updateClientAppMock = vi.fn()

vi.mock('@/lib/api-generated', () => ({
  createClientApp: (...args: unknown[]) => createClientAppMock(...args),
  updateClientApp: (...args: unknown[]) => updateClientAppMock(...args),
}))

// Mock useNavigate so the form renders without a router provider.
vi.mock('@tanstack/react-router', async () => {
  const actual =
    await vi.importActual<typeof import('@tanstack/react-router')>('@tanstack/react-router')
  return {
    ...actual,
    useNavigate: () => vi.fn(),
    // The form page wires the unsaved-changes guard (useBlocker needs router
    // context this test does not mount); hand back an idle blocker.
    useBlocker: () => ({ status: 'idle', proceed: undefined, reset: undefined }),
  }
})

// Mock realm routing to avoid URL/router dependence.
vi.mock('@/lib/realm-routing', () => ({
  realmPath: (_ctx: unknown, path: string) => path,
  useResolvedRealmContext: () => ({ realmId: 'test-realm', mode: 'default' }),
}))

function createTestQueryClient() {
  return new QueryClient({
    defaultOptions: {
      queries: { retry: false },
      mutations: { retry: false },
    },
  })
}

const REALM_ID = 'test-realm'

function renderForm({ mode, clientApp }: { mode: 'create' | 'edit'; clientApp?: ClientAppItem }) {
  const queryClient = createTestQueryClient()
  return render(
    <QueryClientProvider client={queryClient}>
      <ClientAppFormPage mode={mode} realmId={REALM_ID} clientApp={clientApp} />
    </QueryClientProvider>
  )
}

// Minimal valid `ClientAppItem` for edit mode, override Turnstile fields per test.
function makeClientApp(overrides: Partial<ClientAppItem> = {}): ClientAppItem {
  return {
    id: 'app-uuid-1',
    realmId: REALM_ID,
    clientId: 'existing-client',
    name: 'Existing App',
    description: null,
    redirectUris: ['https://app.example.com/callback'],
    iconUrl: null,
    enabled: true,
    browserRefreshAbsoluteTtlSeconds: 2592000,
    allowedOrigins: [],
    deviceCodeGrantEnabled: false,
    isFirstParty: true,
    isSystemBuiltin: false,
    turnstileEnabled: false,
    turnstileSiteKey: null,
    ...overrides,
  }
}

// Minimal required fields; redirect URIs live on their own tab and must be added there.
async function fillRequiredCreateFields(user: ReturnType<typeof userEvent.setup>) {
  await user.type(screen.getByTestId('client-id-input'), 'turnstile-app')
  await user.type(screen.getByTestId('client-app-name-input'), 'Turnstile App')
  await user.click(screen.getByTestId('tab-redirect-uris'))
  await user.type(
    screen.getByTestId('redirect-uris-input-field') as HTMLInputElement,
    'https://app.example.com/callback'
  )
  await user.click(screen.getByTestId('redirect-uris-input-add-button'))
}

// Switch to the Security tab to reach the Turnstile controls.
async function openSecurityTab(user: ReturnType<typeof userEvent.setup>) {
  await user.click(screen.getByTestId('tab-security'))
}

describe('ClientAppFormPage — Turnstile fields (FE-D03)', () => {
  const user = userEvent.setup({ delay: null })

  beforeEach(() => {
    createClientAppMock.mockReset()
    updateClientAppMock.mockReset()
    createClientAppMock.mockResolvedValue({ data: { id: 'new-id' }, error: undefined })
    updateClientAppMock.mockResolvedValue({ data: { id: 'app-uuid-1' }, error: undefined })
  })

  it('create mode renders the Turnstile switch off by default and hides site/secret inputs', async () => {
    renderForm({ mode: 'create' })
    await openSecurityTab(user)

    const enabledSwitch = screen.getByTestId('client-app-turnstile-enabled-switch')
    expect(enabledSwitch).not.toBeChecked()
    expect(screen.queryByTestId('client-app-turnstile-site-key-input')).not.toBeInTheDocument()
    expect(screen.queryByTestId('client-app-turnstile-secret-key-input')).not.toBeInTheDocument()
  })

  it('create mode: enabling Turnstile + filling site/secret composes a payload with all three fields', async () => {
    renderForm({ mode: 'create' })

    await fillRequiredCreateFields(user)
    await openSecurityTab(user)

    await user.click(screen.getByTestId('client-app-turnstile-enabled-switch'))
    const siteInput = (await screen.findByTestId(
      'client-app-turnstile-site-key-input'
    )) as HTMLInputElement
    const secretInput = (await screen.findByTestId(
      'client-app-turnstile-secret-key-input'
    )) as HTMLInputElement
    await user.type(siteInput, 'site-key-abc')
    await user.type(secretInput, 'secret-key-xyz')

    await user.click(screen.getByTestId('submit-button'))

    await waitFor(() => {
      expect(createClientAppMock).toHaveBeenCalledTimes(1)
    })
    const call = createClientAppMock.mock.calls[0][0] as {
      body: Record<string, unknown>
    }
    expect(call.body.turnstileEnabled).toBe(true)
    expect(call.body.turnstileSiteKey).toBe('site-key-abc')
    expect(call.body.turnstileSecretKey).toBe('secret-key-xyz')
  })

  it('create mode: an empty secret OMITS turnstileSecretKey from the payload', async () => {
    renderForm({ mode: 'create' })

    await fillRequiredCreateFields(user)
    await openSecurityTab(user)

    await user.click(screen.getByTestId('client-app-turnstile-enabled-switch'))
    const siteInput = (await screen.findByTestId(
      'client-app-turnstile-site-key-input'
    )) as HTMLInputElement
    await user.type(siteInput, 'site-key-abc')

    await user.click(screen.getByTestId('submit-button'))

    await waitFor(() => {
      expect(createClientAppMock).toHaveBeenCalledTimes(1)
    })
    const body = (createClientAppMock.mock.calls[0][0] as { body: Record<string, unknown> }).body
    expect(body.turnstileEnabled).toBe(true)
    expect(body.turnstileSiteKey).toBe('site-key-abc')
    expect(body).not.toHaveProperty('turnstileSecretKey')
  })

  it('edit mode: pre-fills turnstileEnabled + turnstileSiteKey from the clientApp prop but NEVER pre-fills the secret', async () => {
    const clientApp = makeClientApp({
      turnstileEnabled: true,
      turnstileSiteKey: 'stored-site-key',
    })
    renderForm({ mode: 'edit', clientApp })
    await openSecurityTab(user)

    const enabledSwitch = await screen.findByTestId('client-app-turnstile-enabled-switch')
    expect(enabledSwitch).toBeChecked()
    const siteInput = (await screen.findByTestId(
      'client-app-turnstile-site-key-input'
    )) as HTMLInputElement
    expect(siteInput.value).toBe('stored-site-key')
    // Write-only: the form must never echo a stored secret back.
    const secretInput = screen.getByTestId(
      'client-app-turnstile-secret-key-input'
    ) as HTMLInputElement
    expect(secretInput.value).toBe('')
  })

  it('edit mode: an empty secret OMITS turnstileSecretKey so the stored secret is left untouched', async () => {
    const clientApp = makeClientApp({
      turnstileEnabled: true,
      turnstileSiteKey: 'stored-site-key',
    })
    renderForm({ mode: 'edit', clientApp })
    await openSecurityTab(user)

    await screen.findByTestId('client-app-turnstile-secret-key-input')
    await user.click(screen.getByTestId('submit-button'))

    await waitFor(() => {
      expect(updateClientAppMock).toHaveBeenCalledTimes(1)
    })
    const call = updateClientAppMock.mock.calls[0][0] as {
      path: { clientAppId?: string }
      body: Record<string, unknown>
    }
    expect(call.path.clientAppId).toBe('app-uuid-1')
    expect(call.body.turnstileEnabled).toBe(true)
    expect(call.body.turnstileSiteKey).toBe('stored-site-key')
    expect(call.body).not.toHaveProperty('turnstileSecretKey')
  })

  it('edit mode: typing a new secret INCLUDES turnstileSecretKey to replace the stored one', async () => {
    const clientApp = makeClientApp({
      turnstileEnabled: true,
      turnstileSiteKey: 'stored-site-key',
    })
    renderForm({ mode: 'edit', clientApp })
    await openSecurityTab(user)

    const secretInput = (await screen.findByTestId(
      'client-app-turnstile-secret-key-input'
    )) as HTMLInputElement
    await user.type(secretInput, 'new-secret-123')
    await user.click(screen.getByTestId('submit-button'))

    await waitFor(() => {
      expect(updateClientAppMock).toHaveBeenCalledTimes(1)
    })
    const body = (updateClientAppMock.mock.calls[0][0] as { body: Record<string, unknown> }).body
    expect(body.turnstileSecretKey).toBe('new-secret-123')
  })
})

describe('ClientAppFormPage — phone policy section (US-SP-007 / DEC-006/008)', () => {
  const user = userEvent.setup({ delay: null })

  beforeEach(() => {
    createClientAppMock.mockReset()
    updateClientAppMock.mockReset()
    createClientAppMock.mockResolvedValue({ data: { id: 'new-id' }, error: undefined })
    updateClientAppMock.mockResolvedValue({ data: { id: 'app-uuid-1' }, error: undefined })
  })

  it('create mode defaults to inherit / no number-read grant / empty default language', async () => {
    renderForm({ mode: 'create' })
    await openSecurityTab(user)

    expect(await screen.findByTestId('client-app-phone-policy-section')).toBeInTheDocument()
    // Radix Select renders the selected value into its trigger.
    expect(screen.getByTestId('client-app-phone-policy-select')).toHaveTextContent(/inherit/i)
    expect(screen.getByTestId('client-app-allow-phone-read-switch')).not.toBeChecked()
    expect((screen.getByTestId('client-app-default-locale-input') as HTMLInputElement).value).toBe(
      ''
    )
  })

  it('edit mode pre-fills the stored phone policy fields', async () => {
    renderForm({
      mode: 'edit',
      clientApp: makeClientApp({
        phonePolicy: 'bind_only',
        allowPhoneRead: true,
        defaultLocale: 'zh-CN',
      }),
    })
    await openSecurityTab(user)

    await screen.findByTestId('client-app-phone-policy-section')
    expect(screen.getByTestId('client-app-phone-policy-select')).toHaveTextContent(/binding only/i)
    expect(screen.getByTestId('client-app-allow-phone-read-switch')).toBeChecked()
    expect((screen.getByTestId('client-app-default-locale-input') as HTMLInputElement).value).toBe(
      'zh-CN'
    )
  })

  it('create: picking bind_only + enabling number read submits the composed payload', async () => {
    renderForm({ mode: 'create' })
    await fillRequiredCreateFields(user)
    await openSecurityTab(user)

    await screen.findByTestId('client-app-phone-policy-section')
    await user.click(screen.getByTestId('client-app-phone-policy-select'))
    await user.click(await screen.findByTestId('client-app-phone-policy-option-bind_only'))
    await user.click(screen.getByTestId('client-app-allow-phone-read-switch'))
    await user.type(screen.getByTestId('client-app-default-locale-input'), 'en')

    await user.click(screen.getByTestId('submit-button'))
    await waitFor(() => {
      expect(createClientAppMock).toHaveBeenCalledTimes(1)
    })
    const body = (createClientAppMock.mock.calls[0][0] as { body: Record<string, unknown> }).body
    expect(body.phonePolicy).toBe('bind_only')
    expect(body.allowPhoneRead).toBe(true)
    expect(body.defaultLocale).toBe('en')
  })

  it('edit: clearing the default language submits "" so the backend clears the stored value', async () => {
    renderForm({
      mode: 'edit',
      clientApp: makeClientApp({ defaultLocale: 'zh-CN' }),
    })
    await openSecurityTab(user)

    const localeInput = (await screen.findByTestId(
      'client-app-default-locale-input'
    )) as HTMLInputElement
    await user.clear(localeInput)
    await user.click(screen.getByTestId('submit-button'))

    await waitFor(() => {
      expect(updateClientAppMock).toHaveBeenCalledTimes(1)
    })
    const body = (updateClientAppMock.mock.calls[0][0] as { body: Record<string, unknown> }).body
    expect(body.defaultLocale).toBe('')
  })

  it('an invalid BCP 47 tag blocks the submit with the localized validation error', async () => {
    renderForm({
      mode: 'edit',
      clientApp: makeClientApp({ defaultLocale: '中文' }),
    })
    await openSecurityTab(user)

    await screen.findByTestId('client-app-phone-policy-section')
    await user.click(screen.getByTestId('submit-button'))

    expect(updateClientAppMock).not.toHaveBeenCalled()
    expect(await screen.findByText(/BCP 47/i)).toBeInTheDocument()
  })
})

describe('enterprise app policy', () => {
  beforeEach(() => {
    updateClientAppMock.mockReset().mockResolvedValue({ data: { id: 'app' } })
  })
  it('saves SAML-only apps without callbacks only after confirming the new restriction', async () => {
    const user = userEvent.setup({ delay: null })
    renderForm({ mode: 'edit', clientApp: makeClientApp({ redirectUris: [] }) })
    expect(screen.getByRole('tab', { name: 'SAML SP' }).closest('form')).toBeNull()
    await user.click(screen.getByTestId('tab-security'))
    await user.click(screen.getByLabelText(/Restrict access/))
    await user.click(screen.getByTestId('submit-button'))
    const confirm = await screen.findByRole('button', { name: 'Confirm' })
    expect(updateClientAppMock).not.toHaveBeenCalled()
    await user.click(confirm)
    await waitFor(() =>
      expect(updateClientAppMock).toHaveBeenCalledWith(
        expect.objectContaining({
          body: expect.objectContaining({ assignmentRequired: true, redirectUris: [] }),
        })
      )
    )
    expect(screen.getByTestId('tab-security')).toHaveAttribute('aria-selected', 'true')
  })
  it('hides enterprise configuration for built-in clients', () => {
    renderForm({ mode: 'edit', clientApp: makeClientApp({ isSystemBuiltin: true }) })
    expect(screen.queryByRole('tab', { name: 'SAML SP' })).toBeNull()
    expect(screen.queryByLabelText(/App sign-in URL/)).toBeNull()
  })
  it('keeps unsaved OAuth fields when the administrator cancels switching panels', async () => {
    const user = userEvent.setup({ delay: null })
    renderForm({ mode: 'edit', clientApp: makeClientApp() })
    await user.type(screen.getByLabelText(/App sign-in URL/), 'https://app.test')
    await user.click(screen.getByRole('tab', { name: 'SAML SP' }))
    await user.click(await screen.findByRole('button', { name: 'Cancel' }))
    expect(screen.getByLabelText(/App sign-in URL/)).toHaveValue('https://app.test')
  })
})
