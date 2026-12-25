// Phone input is deliberately loose (DEC-phone-login-004): no client-side
// format rejection to assert.

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { render, screen, waitFor, act, within } from '@testing-library/react'
import userEvent from '@testing-library/user-event'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { SmsOtpLoginForm } from '../sms-otp-login-form'

const sendMock = vi.fn()
const verifyMock = vi.fn()
const bindClientIdMock = vi.fn()
const applyTokenSetMock = vi.fn()
const recordConsentMock = vi.fn()

const heraldFake = {
  tokens: { bindClientId: bindClientIdMock },
  loginWithSmsOtp: { send: sendMock, verify: verifyMock },
}

vi.mock('@/lib/herald-client', () => ({
  ensureHeraldClient: () => heraldFake,
  getActiveHeraldClient: () => heraldFake,
  applyTokenSet: (...args: unknown[]) => applyTokenSetMock(...args),
  bindHeraldClientId: vi.fn(),
}))

// Only `recordConsent` is consumed at runtime by the form (consent-gate Agree
// path); everything else from this module in the import graph is used lazily.
vi.mock('@/lib/api-generated', () => ({
  recordConsent: (...args: unknown[]) => recordConsentMock(...args),
}))

const beginPkceMock = vi.fn()
const completePkceExchangeMock = vi.fn()

vi.mock('@/lib/auth-utils', async () => {
  const actual = await vi.importActual<typeof import('@/lib/auth-utils')>('@/lib/auth-utils')
  return {
    ...actual,
    beginFirstPartyPkceFlow: (...args: unknown[]) => beginPkceMock(...args),
    tryCompletePkceExchange: (...args: unknown[]) => completePkceExchangeMock(...args),
  }
})

// Auto-incrementing (not constant) so submitting a stale/consumed token becomes observable.
let mockTokenCounter = 0

vi.mock('../turnstile-widget', () => ({
  TurnstileWidget: ({ onTokenChange }: { onTokenChange: (t: string | null) => void }) => (
    <div data-testid="turnstile-widget-mock">
      {/* type="button": default submit would fire the login form. */}
      <button type="button" onClick={() => onTokenChange(`turnstile-token-${++mockTokenCounter}`)}>
        arm
      </button>
    </div>
  ),
}))

vi.mock('react-otp-input', () => ({
  __esModule: true,
  default: ({ value, onChange }: { value: string; onChange: (v: string) => void }) => (
    <input
      type="text"
      inputMode="numeric"
      maxLength={6}
      value={value}
      onChange={(e) => onChange(e.target.value)}
    />
  ),
}))

vi.mock('@tanstack/react-router', async () => {
  const actual =
    await vi.importActual<typeof import('@tanstack/react-router')>('@tanstack/react-router')
  return {
    ...actual,
    Link: ({
      to,
      params,
      children,
      ...props
    }: {
      to: string
      params?: Record<string, string>
      children?: React.ReactNode
    }) => {
      let href = to as string
      if (params) {
        Object.entries(params).forEach(([key, value]) => {
          href = href.replace(new RegExp(`\\$\\{${key}\\}|\\$${key}`, 'g'), value)
        })
      }
      return (
        <a href={href} {...props}>
          {children}
        </a>
      )
    },
  }
})

function createTestQueryClient() {
  return new QueryClient({
    defaultOptions: {
      queries: { retry: false },
      mutations: { retry: false },
    },
  })
}

function renderForm(overrides?: {
  turnstileStatus?: { enabled: boolean; siteKey?: string | null } | null
  oauthParams?: { oauthClientId: string; redirectUri: string; state: string } | null
  onSuccess?: ReturnType<typeof vi.fn>
  onBack?: ReturnType<typeof vi.fn>
  onSecondFactorRequired?: ReturnType<typeof vi.fn>
  onOAuthRedirect?: ReturnType<typeof vi.fn>
}) {
  const onSuccess = overrides?.onSuccess ?? vi.fn()
  const onBack = overrides?.onBack ?? vi.fn()
  const onSecondFactorRequired = overrides?.onSecondFactorRequired ?? vi.fn()
  const onOAuthRedirect = overrides?.onOAuthRedirect ?? vi.fn()
  const queryClient = createTestQueryClient()
  const view = render(
    <QueryClientProvider client={queryClient}>
      <SmsOtpLoginForm
        realmId="test-realm"
        clientId="admin-web-console"
        turnstileStatus={overrides?.turnstileStatus ?? null}
        oauthParams={overrides?.oauthParams ?? null}
        onSuccess={onSuccess}
        onSecondFactorRequired={onSecondFactorRequired}
        onOAuthRedirect={onOAuthRedirect}
        onBack={onBack}
      />
    </QueryClientProvider>
  )
  return { ...view, onSuccess, onBack, onSecondFactorRequired, onOAuthRedirect }
}

const PHONE = ' 13800138000 '

async function typePhoneAndSend(user: ReturnType<typeof userEvent.setup>) {
  await user.type(screen.getByTestId('phone-otp-phone-input'), PHONE)
  await user.click(screen.getByTestId('phone-otp-send-btn'))
}

const SENT = {
  kind: 'sent' as const,
  message: 'sent',
  expiresInSeconds: 300,
  maskedPhone: '138****8000',
}

async function advanceToCodeStep(user: ReturnType<typeof userEvent.setup>) {
  sendMock.mockResolvedValue(SENT)
  renderForm()
  await typePhoneAndSend(user)
  await screen.findByTestId('phone-otp-code-input')
}

async function typeCodeAndVerify(user: ReturnType<typeof userEvent.setup>, code: string) {
  const codeRegion = screen.getByTestId('phone-otp-code-input')
  const codeInput = codeRegion.querySelector('input') as HTMLInputElement
  await user.type(codeInput, code)
  await user.click(screen.getByTestId('phone-otp-verify-btn'))
  return codeRegion
}

describe('SmsOtpLoginForm', () => {
  const user = userEvent.setup({ delay: null })

  beforeEach(() => {
    sendMock.mockReset()
    verifyMock.mockReset()
    beginPkceMock.mockReset()
    completePkceExchangeMock.mockReset()
    beginPkceMock.mockResolvedValue(null)
    completePkceExchangeMock.mockResolvedValue(false)
    mockTokenCounter = 0
  })

  afterEach(() => {
    act(() => {
      vi.useRealTimers()
    })
  })

  it('renders the phone input and send button on mount', () => {
    renderForm()
    expect(screen.getByTestId('phone-otp-phone-input')).toBeInTheDocument()
    expect(screen.getByTestId('phone-otp-send-btn')).toBeInTheDocument()
    expect(screen.queryByTestId('phone-otp-code-input')).not.toBeInTheDocument()
  })

  it('advances to the code step after a successful send and submits the trimmed phone', async () => {
    sendMock.mockResolvedValue(SENT)

    renderForm()
    await typePhoneAndSend(user)

    expect(await screen.findByTestId('phone-otp-code-input')).toBeInTheDocument()
    // Masked number is backend-derived, displayed verbatim.
    expect(screen.getByText(/138\*\*\*\*8000/)).toBeInTheDocument()
    expect(screen.getByTestId('phone-otp-verify-btn')).toBeInTheDocument()
    expect(screen.getByTestId('phone-otp-resend-countdown')).toBeInTheDocument()
    expect(screen.queryByTestId('phone-otp-resend-btn')).not.toBeInTheDocument()

    await waitFor(() => {
      expect(sendMock).toHaveBeenCalledTimes(1)
    })
    expect(bindClientIdMock).toHaveBeenCalledWith('admin-web-console')
    expect(sendMock).toHaveBeenCalledWith({ phone: '13800138000' })
  })

  it('uniform 200 anti-enumeration: registered and unregistered sends both enter the code step with the neutral hint and never render the removed 409 UI', async () => {
    // WHY (US-SP-003): the response must not differ between registered and
    // unregistered numbers — both land here; the not-registered branch stays gone.
    sendMock.mockResolvedValue({ ...SENT, maskedPhone: '139****9999' })

    renderForm()
    await typePhoneAndSend(user)

    expect(await screen.findByTestId('phone-otp-code-input')).toBeInTheDocument()
    expect(screen.getByTestId('phone-otp-neutral-hint')).toBeInTheDocument()
    expect(screen.queryByTestId('phone-otp-not-registered-message')).not.toBeInTheDocument()
    expect(screen.queryByTestId('phone-otp-register-link')).not.toBeInTheDocument()
    expect(screen.queryByTestId('phone-otp-back-after-conflict-button')).not.toBeInTheDocument()

    sendMock.mockResolvedValue(SENT)
    await user.click(screen.getByTestId('phone-otp-back-to-phone-button'))
    await typePhoneAndSend(user)
    expect(await screen.findByTestId('phone-otp-code-input')).toBeInTheDocument()
    expect(screen.getByTestId('phone-otp-neutral-hint')).toBeInTheDocument()
    expect(screen.queryByTestId('phone-otp-not-registered-message')).not.toBeInTheDocument()
    expect(screen.queryByTestId('phone-otp-register-link')).not.toBeInTheDocument()
  })

  it('surfaces the explicit client-disabled rejection on send 403 and stays on the phone step', async () => {
    // WHY (US-SP-007): a client app with phone login disabled is a real business
    // rejection — never a fake success, never the code step.
    sendMock.mockRejectedValue(
      Object.assign(new Error('phone login disabled'), {
        status: 403,
        code: 'phone_login_disabled_for_client',
      })
    )

    renderForm()
    await typePhoneAndSend(user)

    expect(await screen.findByTestId('phone-otp-error-message')).toHaveTextContent(
      /not available for this application/i
    )
    expect(screen.queryByTestId('phone-otp-code-input')).not.toBeInTheDocument()
  })

  it('surfaces the explicit client-disabled rejection on verify 403', async () => {
    await advanceToCodeStep(user)
    verifyMock.mockRejectedValue(
      Object.assign(new Error('phone login disabled'), {
        status: 403,
        code: 'phone_login_disabled_for_client',
      })
    )

    await typeCodeAndVerify(user, '654321')

    expect(await screen.findByTestId('phone-otp-error-message')).toHaveTextContent(
      /not available for this application/i
    )
  })

  it('surfaces the localized channel-failure fallback on send 502', async () => {
    sendMock.mockRejectedValue(Object.assign(new Error('upstream send failed'), { status: 502 }))

    renderForm()
    await typePhoneAndSend(user)

    // A dead channel reads as an explicit localized failure, never silent success.
    expect(await screen.findByTestId('phone-otp-error-message')).toHaveTextContent(
      /SMS sending failed/i
    )
    expect(screen.queryByTestId('phone-otp-code-input')).not.toBeInTheDocument()
  })

  it('shows the generic uniform feedback on verify 400 (no registration-state signal) and clears the code', async () => {
    // WHY (US-SP-003): wrong code / unknown number / exhausted / invalidated
    // context all answer the same uniform 400 — the UI shows one generic error.
    await advanceToCodeStep(user)
    verifyMock.mockRejectedValue(
      Object.assign(new Error('Invalid or expired verification code'), { status: 400 })
    )

    const codeRegion = await typeCodeAndVerify(user, '000000')

    expect(await screen.findByTestId('phone-otp-error-message')).toHaveTextContent(
      /Invalid or expired verification code/i
    )
    // The failed attempt cleared the code for the retry.
    expect((codeRegion.querySelector('input') as HTMLInputElement).value).toBe('')
  })

  it('surfaces the localized rate-limit copy on verify 429', async () => {
    await advanceToCodeStep(user)
    verifyMock.mockRejectedValue(Object.assign(new Error('Too Many Requests'), { status: 429 }))

    await typeCodeAndVerify(user, '123456')

    expect(await screen.findByTestId('phone-otp-error-message')).toHaveTextContent(
      /Too many attempts/i
    )
  })

  it('surfaces the backend 401 verbatim on a Turnstile siteverify rejection and keeps the retry enabled', async () => {
    // WHY (US-SP-003): a Cloudflare siteverify 401 ("turnstile verification
    // failed", backend util.rs) is neither ticket-class nor auth-class — it
    // must surface verbatim with the standard retry reset, never a reauth copy.
    await advanceToCodeStep(user)
    verifyMock.mockRejectedValue(
      Object.assign(new Error('turnstile verification failed'), { status: 401 })
    )

    const codeRegion = await typeCodeAndVerify(user, '654321')

    expect(await screen.findByTestId('phone-otp-error-message')).toHaveTextContent(
      /turnstile verification failed/i
    )
    // The failed attempt cleared the code for the retry.
    expect((codeRegion.querySelector('input') as HTMLInputElement).value).toBe('')
  })

  it('records the consent gate through its restricted session on Agree (the one-time code is spent)', async () => {
    // WHY: the backend consumes the SMS code BEFORE evaluating the consent
    // gate, so re-verifying with agreements can only 400 — record via the
    // gate's scoped restrictedSession, then a fresh send+verify.
    await advanceToCodeStep(user)
    verifyMock.mockResolvedValue({
      kind: 'consent-required',
      agreements: [
        {
          agreementType: 'terms_of_service',
          versionId: 'v1',
          raw: { agreement_type: 'terms_of_service', version_id: 'v1' },
        },
      ],
      restrictedSession: { accessToken: 'rs-at', refreshToken: 'rs-rt' },
    })

    await typeCodeAndVerify(user, '654321')

    const panel = await screen.findByTestId('phone-otp-consent-panel')
    expect(panel).toBeInTheDocument()
    expect(screen.getByTestId('phone-otp-agreement-terms_of_service')).toBeInTheDocument()

    recordConsentMock.mockResolvedValue({ error: null })
    await user.click(screen.getByTestId('phone-otp-agree-and-continue-button'))

    await waitFor(() => {
      expect(applyTokenSetMock).toHaveBeenCalledWith(
        expect.objectContaining({
          realmId: 'test-realm',
          accessToken: 'rs-at',
          refreshToken: 'rs-rt',
          clientId: 'admin-web-console',
        })
      )
    })
    await waitFor(() => {
      expect(recordConsentMock).toHaveBeenCalledWith({
        body: {
          agreements: [{ agreement_type: 'terms_of_service', version_id: 'v1' }],
        },
      })
    })
    // The verify must NOT be replayed with the spent code; after recording,
    // the panel closes and the user lands back on the code step.
    await waitFor(() => {
      expect(screen.queryByTestId('phone-otp-consent-panel')).not.toBeInTheDocument()
    })
    expect(screen.getByTestId('phone-otp-code-input')).toBeInTheDocument()
    expect(verifyMock).toHaveBeenCalledTimes(1)
  })

  it('falls back to re-submitting verify with agreements when the gate has no restrictedSession', async () => {
    // Older backends without the scoped family: the best-effort replay is the
    // only path (it mirrors the email-OTP agreements resubmission shape).
    await advanceToCodeStep(user)
    verifyMock.mockResolvedValue({
      kind: 'consent-required',
      agreements: [
        {
          agreementType: 'terms_of_service',
          versionId: 'v1',
          raw: { agreement_type: 'terms_of_service', version_id: 'v1' },
        },
      ],
    })

    await typeCodeAndVerify(user, '654321')
    await screen.findByTestId('phone-otp-consent-panel')

    verifyMock.mockResolvedValue({ kind: 'success' })
    await user.click(screen.getByTestId('phone-otp-agree-and-continue-button'))

    await waitFor(() => {
      expect(verifyMock).toHaveBeenLastCalledWith(
        expect.objectContaining({
          phone: '13800138000',
          code: '654321',
          agreements: [{ agreementType: 'terms_of_service', versionId: 'v1' }],
        })
      )
    })
    expect(recordConsentMock).not.toHaveBeenCalled()
  })

  it('first-party verify bootstraps the shared PKCE flow and completes the local exchange on oauth-redirect', async () => {
    // WHY (US-SP-008 / FirstParty boundary): the issued session must be
    // FirstParty (PKCE exchange), not a direct-signed CustomUserUi family —
    // switch-client SsoReauth and first-party PhoneManage depend on it.
    beginPkceMock.mockResolvedValue({
      oauthClientId: 'admin-web-console',
      redirectUri: 'http://localhost:3000/callback',
      state: 'st-1',
    })
    sendMock.mockResolvedValue(SENT)
    verifyMock.mockResolvedValue({
      kind: 'oauth-redirect',
      redirectTo: 'http://localhost:3000/callback?code=abc&state=st-1',
    })
    completePkceExchangeMock.mockResolvedValue(true)

    renderForm()
    await typePhoneAndSend(user)
    await screen.findByTestId('phone-otp-code-input')
    await typeCodeAndVerify(user, '654321')

    await waitFor(() => {
      expect(beginPkceMock).toHaveBeenCalledWith('test-realm', 'admin-web-console')
    })
    expect(verifyMock).toHaveBeenCalledWith(
      expect.objectContaining({
        phone: '13800138000',
        code: '654321',
        oauthClientId: 'admin-web-console',
        redirectUri: 'http://localhost:3000/callback',
        state: 'st-1',
      })
    )
    expect(completePkceExchangeMock).toHaveBeenCalledWith(
      'test-realm',
      'http://localhost:3000/callback?code=abc&state=st-1'
    )
  })

  it('hands a third-party oauth-redirect to the route via onOAuthRedirect (no local exchange, no onSuccess)', async () => {
    // WHY (DEC-js-sdk-008 / route-owns-navigation): the SDK never exchanges a
    // third-party code and the form never touches window.location — the route
    // alone navigates; no login completion may run on top of it.
    const { onSuccess, onOAuthRedirect } = renderForm()
    sendMock.mockResolvedValue(SENT)
    verifyMock.mockResolvedValue({
      kind: 'oauth-redirect',
      redirectTo: 'https://app.example.com/callback?code=xyz&state=st-9',
    })
    completePkceExchangeMock.mockResolvedValue(false)

    await typePhoneAndSend(user)
    await screen.findByTestId('phone-otp-code-input')
    await typeCodeAndVerify(user, '654321')

    await waitFor(() => {
      expect(onOAuthRedirect).toHaveBeenCalledTimes(1)
    })
    expect(onOAuthRedirect).toHaveBeenCalledWith(
      'https://app.example.com/callback?code=xyz&state=st-9'
    )
    expect(onSuccess).not.toHaveBeenCalled()
  })

  it('notifies onSuccess (no payload — the token family is established) on verify success', async () => {
    const { onSuccess } = renderForm()
    sendMock.mockResolvedValue(SENT)
    verifyMock.mockResolvedValue({ kind: 'success' })

    await typePhoneAndSend(user)
    await screen.findByTestId('phone-otp-code-input')
    await typeCodeAndVerify(user, '654321')

    await waitFor(() => {
      expect(onSuccess).toHaveBeenCalledTimes(1)
    })
    expect(onSuccess).toHaveBeenCalledWith()
  })

  it('hands the second-factor step to the route when verify answers requires-second-factor', async () => {
    // OTP alone must never complete a login that needs 2FA (US-PL-002).
    const { onSuccess, onSecondFactorRequired } = renderForm()
    sendMock.mockResolvedValue(SENT)
    verifyMock.mockResolvedValue({
      kind: 'requires-second-factor',
      tempToken: 'temp-token-1',
      secondFactors: ['totp'],
    })

    await typePhoneAndSend(user)
    await screen.findByTestId('phone-otp-code-input')
    await typeCodeAndVerify(user, '654321')

    await waitFor(() => {
      expect(onSecondFactorRequired).toHaveBeenCalledTimes(1)
    })
    expect(onSecondFactorRequired).toHaveBeenCalledWith('temp-token-1', ['totp'])
    // Hook-level onSuccess must not fire here: it would run login completion on
    // top of the 2FA step and drop the temp token.
    expect(onSuccess).not.toHaveBeenCalled()
    expect(screen.queryByTestId('phone-otp-error-message')).not.toBeInTheDocument()
  })

  it('sends a fresh Turnstile token with verify when the widget is enabled', async () => {
    // Verify must carry the token from the code-step widget mount (single-use tokens).
    renderForm({ turnstileStatus: { enabled: true, siteKey: 'site-key' } })
    sendMock.mockResolvedValue(SENT)
    verifyMock.mockResolvedValue({ kind: 'success' })
    // Phone step: arm → token-1; send consumes it.
    await user.click(
      within(screen.getByTestId('turnstile-widget-mock')).getByRole('button', { name: 'arm' })
    )
    await typePhoneAndSend(user)
    await screen.findByTestId('phone-otp-code-input')

    // Code step: arm issues token-2; verify must send token-2, not consumed token-1.
    await user.click(
      within(screen.getByTestId('turnstile-widget-mock')).getByRole('button', { name: 'arm' })
    )
    const codeRegion = screen.getByTestId('phone-otp-code-input')
    const codeInput = codeRegion.querySelector('input') as HTMLInputElement
    await user.type(codeInput, '654321')
    await user.click(screen.getByTestId('phone-otp-verify-btn'))

    await waitFor(() => {
      expect(verifyMock).toHaveBeenCalledTimes(1)
    })
    expect(verifyMock).toHaveBeenCalledWith({
      phone: '13800138000',
      code: '654321',
      turnstileToken: 'turnstile-token-2',
    })
  })

  it('issues a fresh Turnstile token after a resend so the retry verify carries the new mount token', async () => {
    // Resend consumes the code-step token; the widget must remount or verify 400s forever.
    renderForm({ turnstileStatus: { enabled: true, siteKey: 'site-key' } })
    sendMock.mockResolvedValue({ ...SENT, expiresInSeconds: 0 }) // no countdown → resend available
    verifyMock.mockResolvedValue({ kind: 'success' })
    // Phone step: arm → token-1; send consumes it.
    await user.click(
      within(screen.getByTestId('turnstile-widget-mock')).getByRole('button', { name: 'arm' })
    )
    await typePhoneAndSend(user)
    await screen.findByTestId('phone-otp-code-input')

    await user.click(
      within(screen.getByTestId('turnstile-widget-mock')).getByRole('button', { name: 'arm' })
    )
    await user.click(screen.getByTestId('phone-otp-resend-btn'))
    await waitFor(() => {
      expect(sendMock).toHaveBeenCalledTimes(2)
    })
    expect(sendMock).toHaveBeenLastCalledWith({
      phone: '13800138000',
      turnstileToken: 'turnstile-token-2',
    })

    await user.click(
      within(screen.getByTestId('turnstile-widget-mock')).getByRole('button', { name: 'arm' })
    )
    const codeRegion = screen.getByTestId('phone-otp-code-input')
    const codeInput = codeRegion.querySelector('input') as HTMLInputElement
    await user.type(codeInput, '654321')
    await user.click(screen.getByTestId('phone-otp-verify-btn'))

    await waitFor(() => {
      expect(verifyMock).toHaveBeenCalledTimes(1)
    })
    expect(verifyMock).toHaveBeenCalledWith({
      phone: '13800138000',
      code: '654321',
      turnstileToken: 'turnstile-token-3',
    })
  })
})
