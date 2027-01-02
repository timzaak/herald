import { vi, it, expect, beforeEach, afterEach } from 'vitest'
import { StrictMode } from 'react'
import { screen, fireEvent, waitFor } from '@testing-library/react'
import { renderWithProviders } from '@/test/utils/render'
import { SamlContinuePage } from '../saml-continue'
import { matchesFreshLogin } from '@/lib/saml-fresh-login'

const api = vi.hoisted(() => ({
  probeSamlIdpTransaction: vi.fn(),
  decideSamlIdpTransaction: vi.fn(),
  abortPassiveSamlIdpTransaction: vi.fn(),
  handleBeginReauth: vi.fn(),
  recordConsent: vi.fn(),
}))
vi.mock('@/lib/api-generated', () => api)
let search: Record<string, string>
let auth = true
const navigate = vi.fn()
vi.mock('@tanstack/react-router', async (original) => ({
  ...(await original<typeof import('@tanstack/react-router')>()),
  useRouter: () => ({ navigate }),
}))
vi.mock('@/lib/realm-routing', () => ({
  useCurrentSearch: () => search,
  useResolvedRealmContext: () => ({ realmId: 'acme' }),
  realmPath: (_: unknown, path: string) => '/acme' + path,
}))
vi.mock('@/stores/auth-store', () => ({ useIsAuthenticated: () => auth, useRealmId: () => 'acme' }))

const probe = {
  realmId: 'acme',
  txId: 'abc',
  status: 'ready_to_decide',
  clientAppName: 'Payroll',
  spEntityId: 'urn:payroll',
  disclosureConfirmationRequired: false,
  disclosureAttributes: [],
  mfaRequired: false,
  reauthRequired: false,
}
const payload = {
  acsUrl: 'https://payroll.test/acs',
  samlResponse: 'signed-response',
  relayState: 'opaque',
}
const submit = vi.fn()
function render() {
  return renderWithProviders(
    <StrictMode>
      <SamlContinuePage />
    </StrictMode>
  )
}
beforeEach(() => {
  vi.clearAllMocks()
  vi.spyOn(HTMLFormElement.prototype, 'submit').mockImplementation(submit)
  auth = true
  search = { tx: 'abc' }
  api.probeSamlIdpTransaction.mockResolvedValue({ data: probe })
  api.decideSamlIdpTransaction.mockResolvedValue({ data: { status: 'issued', formPost: payload } })
})
afterEach(() => vi.restoreAllMocks())

it('posts a backend-issued assertion and relay state exactly once under StrictMode', async () => {
  const { container } = render()
  await waitFor(() => expect(submit).toHaveBeenCalledTimes(1))
  expect(api.decideSamlIdpTransaction).toHaveBeenCalledTimes(1)
  expect(api.decideSamlIdpTransaction).toHaveBeenCalledWith({
    path: { realmId: 'acme', txId: 'abc' },
    body: { approved: true },
  })
  const form = container.querySelector('form')!
  expect(form.action).toBe(payload.acsUrl)
  expect(form.method).toBe('post')
  expect(Object.fromEntries(new FormData(form))).toEqual({
    SAMLResponse: 'signed-response',
    RelayState: 'opaque',
  })
})
it('never probes or posts when a security error accompanies a tx', () => {
  search.error = 'EIC_SAML_SIGNATURE_INVALID'
  const { container } = render()
  expect(screen.getByRole('alert')).toHaveTextContent(/Cannot verify/)
  expect(container.querySelector('form')).toBeNull()
  expect(api.probeSamlIdpTransaction).not.toHaveBeenCalled()
})
it('sends only the signed NoPassive response for anonymous passive requests', async () => {
  auth = false
  search.passive = '1'
  api.abortPassiveSamlIdpTransaction.mockResolvedValue({ data: payload })
  render()
  await waitFor(() => expect(submit).toHaveBeenCalledTimes(1))
  expect(api.abortPassiveSamlIdpTransaction).toHaveBeenCalledTimes(1)
  expect(api.decideSamlIdpTransaction).not.toHaveBeenCalled()
})
it('returns anonymous interactive visitors through realm login with their original tx', async () => {
  auth = false
  const replace = vi.fn()
  vi.stubGlobal('location', { ...window.location, replace })
  try {
    render()
    expect(replace).toHaveBeenCalledWith(
      '/acme/auth/login?redirect=%2Fauth%2Fsaml-continue%3Ftx%3Dabc'
    )
    expect(api.abortPassiveSamlIdpTransaction).not.toHaveBeenCalled()
  } finally {
    vi.unstubAllGlobals()
  }
})
it('fresh authentication requires an explicit restart scoped to the same realm and transaction', async () => {
  api.probeSamlIdpTransaction.mockResolvedValue({
    data: { ...probe, forceFreshLoginRequired: true },
  })
  render()
  fireEvent.click(await screen.findByText(/Sign in again/))
  expect(navigate).toHaveBeenCalledOnce()
  expect(matchesFreshLogin('acme', '/auth/login', '/auth/saml-continue?tx=abc')).toBe(true)
  expect(matchesFreshLogin('elsewhere', '/auth/login', '/auth/saml-continue?tx=abc')).toBe(false)
  expect(api.decideSamlIdpTransaction).not.toHaveBeenCalled()
})
it('keeps identity private on expansion denial and omits unverified email', async () => {
  api.probeSamlIdpTransaction.mockResolvedValue({
    data: {
      ...probe,
      disclosureConfirmationRequired: true,
      disclosureAttributes: [
        {
          attributeKey: 'email',
          newlyRequested: true,
          willSend: false,
          omittedReason: 'EMAIL_NOT_VERIFIED',
          previewValue: 'hidden@example.com',
        },
      ],
    },
  })
  api.decideSamlIdpTransaction.mockResolvedValue({ data: { status: 'denied' } })
  render()
  expect(await screen.findByText('New request')).toBeVisible()
  expect(screen.queryByText('hidden@example.com')).toBeNull()
  expect(screen.getByText(/Unverified email/)).toBeVisible()
  fireEvent.click(screen.getByText('Decline'))
  expect(await screen.findByText(/Sign-in cancelled/)).toBeVisible()
  expect(api.decideSamlIdpTransaction).toHaveBeenCalledWith(
    expect.objectContaining({ body: { approved: false } })
  )
  expect(submit).not.toHaveBeenCalled()
})
it('blocks silent issuance during enrollment or strong-factor verification', async () => {
  api.probeSamlIdpTransaction.mockResolvedValue({
    data: { ...probe, mfaRequired: true, allowedReauthFactors: ['totp'] },
  })
  api.handleBeginReauth.mockResolvedValue({ data: { availableFactors: ['password', 'totp'] } })
  render()
  expect(await screen.findByTestId('sso-reauth-totp-input')).toBeVisible()
  expect(api.decideSamlIdpTransaction).not.toHaveBeenCalled()
})
it('does not replay an expired decision', async () => {
  api.decideSamlIdpTransaction.mockResolvedValue({
    error: { code: 'EIC_SAML_TRANSACTION_CONSUMED_OR_EXPIRED' },
  })
  render()
  expect(await screen.findByRole('alert')).toHaveTextContent(/Restart/)
  expect(submit).not.toHaveBeenCalled()
})
it('blocks duplicate or opposite legal choices until the refusal resolves', async () => {
  api.probeSamlIdpTransaction.mockResolvedValue({
    data: { ...probe, legalConsentRequired: true, pendingAgreements: [] },
  })
  let finish!: () => void
  api.decideSamlIdpTransaction.mockImplementation(
    () =>
      new Promise((resolve) => {
        finish = () => resolve({ data: { status: 'denied' } })
      })
  )
  render()
  const decline = await screen.findByTestId('saml-consent-cancel-button')
  fireEvent.click(decline)
  await waitFor(() => expect(decline).toBeDisabled())
  const agree = screen.getByTestId('saml-agree-and-continue-button')
  expect(agree).toBeDisabled()
  fireEvent.click(agree)
  fireEvent.click(decline)
  expect(api.recordConsent).not.toHaveBeenCalled()
  expect(api.decideSamlIdpTransaction).toHaveBeenCalledTimes(1)
  finish()
  await waitFor(() => expect(decline).not.toBeInTheDocument())
  expect(submit).not.toHaveBeenCalled()
})
