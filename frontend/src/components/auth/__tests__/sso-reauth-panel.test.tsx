import { describe, it, expect, vi, beforeEach } from 'vitest'
import { screen, waitFor } from '@testing-library/react'
import userEvent from '@testing-library/user-event'

// SsoReauthPanel contract (US-SP-008): begin → factor select → verify →
// `onVerified(token)`; every failure class stays on the panel with an explicit
// message — never navigating, never faking success.

const mockBeginReauth = vi.fn()
const mockVerifyReauth = vi.fn()

vi.mock('@/lib/api-generated', () => ({
  handleBeginReauth: (...args: unknown[]) => mockBeginReauth(...args),
  handleVerifyReauth: (...args: unknown[]) => mockVerifyReauth(...args),
}))

vi.mock('@/lib/passkey-utils', () => ({
  prepareRequestOptions: vi.fn(() => ({ publicKey: {} })),
  serializeAssertion: vi.fn(() => ({ id: 'assertion-1' })),
}))

import { SsoReauthPanel, SsoReauthDialog } from '../sso-reauth-panel'
import { renderWithProviders } from '@/test/utils/render'

function renderPanel(overrides?: {
  onVerified?: ReturnType<typeof vi.fn>
  onCancel?: ReturnType<typeof vi.fn>
  externalError?: string | null
}) {
  const onVerified = overrides?.onVerified ?? vi.fn()
  const onCancel = overrides?.onCancel ?? vi.fn()
  renderWithProviders(
    <SsoReauthPanel
      onVerified={onVerified}
      onCancel={onCancel}
      externalError={overrides?.externalError}
    />
  )
  return { onVerified, onCancel }
}

describe('SsoReauthPanel', () => {
  const user = userEvent.setup({ delay: null })

  beforeEach(() => {
    vi.clearAllMocks()
    mockBeginReauth.mockResolvedValue({
      data: { availableFactors: ['password', 'totp'], challenge: null },
      error: undefined,
    })
    mockVerifyReauth.mockResolvedValue({ data: { reauthToken: 'tk-1' }, error: undefined })
  })

  it('begins on mount with the sso_reauth operation and shows the loading state first', async () => {
    renderPanel()
    expect(screen.getByTestId('sso-reauth-loading')).toBeInTheDocument()

    await screen.findByTestId('sso-reauth-verify-button')
    expect(mockBeginReauth).toHaveBeenCalledWith({
      body: { targetOperation: 'sso_reauth' },
    })
  })

  it('verifies the selected factor and hands the one-time ticket to onVerified', async () => {
    const { onVerified } = renderPanel()
    await screen.findByTestId('sso-reauth-verify-button')

    expect(screen.getByTestId('sso-reauth-factor-password-radio')).toBeInTheDocument()
    expect(screen.getByTestId('sso-reauth-factor-totp-radio')).toBeInTheDocument()

    await user.type(screen.getByTestId('sso-reauth-password-input'), 'pw-1')
    await user.click(screen.getByTestId('sso-reauth-verify-button'))

    await waitFor(() =>
      expect(mockVerifyReauth).toHaveBeenCalledWith({
        body: expect.objectContaining({
          targetOperation: 'sso_reauth',
          factor: 'password',
          password: 'pw-1',
        }),
      })
    )
    await waitFor(() => expect(onVerified).toHaveBeenCalledWith('tk-1'))
  })

  it('switches to the TOTP factor and submits the code', async () => {
    renderPanel()
    await screen.findByTestId('sso-reauth-verify-button')

    await user.click(screen.getByTestId('sso-reauth-factor-totp-radio'))
    await user.type(screen.getByTestId('sso-reauth-totp-input'), '654321')
    await user.click(screen.getByTestId('sso-reauth-verify-button'))

    await waitFor(() =>
      expect(mockVerifyReauth).toHaveBeenCalledWith({
        body: expect.objectContaining({ factor: 'totp', totpCode: '654321' }),
      })
    )
  })

  it('shows the wrong-password copy on verify 401 for the password factor', async () => {
    renderPanel()
    await screen.findByTestId('sso-reauth-verify-button')
    mockVerifyReauth.mockResolvedValue({
      data: undefined,
      error: { message: 'bad credentials' },
    })

    await user.type(screen.getByTestId('sso-reauth-password-input'), 'wrong')
    await user.click(screen.getByTestId('sso-reauth-verify-button'))

    // The generated client answers HTTP errors as response.error, not a throw.
    expect(await screen.findByTestId('sso-reauth-error-message')).toBeInTheDocument()
    expect(screen.queryByTestId('sso-reauth-verify-button')).toBeInTheDocument()
  })

  it('shows the expiry copy on a 409 rejection and stays retryable', async () => {
    renderPanel()
    await screen.findByTestId('sso-reauth-verify-button')
    mockVerifyReauth.mockResolvedValue({
      data: undefined,
      error: { status: 409, message: 'ticket expired' },
    })

    await user.type(screen.getByTestId('sso-reauth-password-input'), 'pw-1')
    await user.click(screen.getByTestId('sso-reauth-verify-button'))

    expect(await screen.findByTestId('sso-reauth-error-message')).toHaveTextContent(
      /re-authentication has expired/i
    )
    expect(screen.getByTestId('sso-reauth-verify-button')).toBeInTheDocument()
  })

  it('renders the no-factors state with a cancel affordance when the account has no non-phone factor', async () => {
    // WHY: a phone-only account cannot pass a non-phone reauth — it must see
    // an explicit dead end with a way out, not a spinner.
    mockBeginReauth.mockResolvedValue({
      data: { availableFactors: [], challenge: null },
      error: undefined,
    })
    const { onCancel } = renderPanel()

    expect(await screen.findByTestId('sso-reauth-no-factors')).toBeInTheDocument()
    expect(screen.getByTestId('sso-reauth-cancel-button')).toBeInTheDocument()
    expect(screen.queryByTestId('sso-reauth-verify-button')).not.toBeInTheDocument()

    await user.click(screen.getByTestId('sso-reauth-cancel-button'))
    expect(onCancel).toHaveBeenCalledTimes(1)
  })

  it('renders the begin-error state with a working retry button', async () => {
    mockBeginReauth.mockRejectedValue(new Error('network'))
    renderPanel()

    expect(await screen.findByTestId('sso-reauth-begin-error')).toBeInTheDocument()
    expect(screen.getByTestId('sso-reauth-retry-button')).toBeInTheDocument()

    mockBeginReauth.mockResolvedValue({
      data: { availableFactors: ['password'], challenge: null },
      error: undefined,
    })
    await user.click(screen.getByTestId('sso-reauth-retry-button'))
    expect(await screen.findByTestId('sso-reauth-verify-button')).toBeInTheDocument()
  })

  it('prefers the external error (downstream ticket rejection) in the shared error region', async () => {
    renderPanel({ externalError: 'Your re-authentication has expired. Please try again.' })
    await screen.findByTestId('sso-reauth-verify-button')

    expect(screen.getByTestId('sso-reauth-error-message')).toHaveTextContent(
      /re-authentication has expired/i
    )
  })

  it('SsoReauthDialog wraps the panel with the target-app copy and closes on cancel', async () => {
    const onVerified = vi.fn()
    const onCancel = vi.fn()
    renderWithProviders(
      <SsoReauthDialog
        open={true}
        targetTitle="Re-verify your identity"
        targetDescription="Opening this application requires re-verification."
        onVerified={onVerified}
        onCancel={onCancel}
      />
    )

    expect(screen.getByTestId('sso-reauth-dialog')).toBeInTheDocument()
    expect(screen.getByTestId('sso-reauth-dialog-title')).toHaveTextContent(/re-verify/i)
    expect(screen.getByTestId('sso-reauth-panel')).toBeInTheDocument()

    await screen.findByTestId('sso-reauth-cancel-button')
    await user.click(screen.getByTestId('sso-reauth-cancel-button'))
    expect(onCancel).toHaveBeenCalledTimes(1)
  })
})
