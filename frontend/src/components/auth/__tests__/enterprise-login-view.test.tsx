import { initBearerClient } from '@/lib/api-client'
import { ensureHeraldClient } from '@/lib/herald-client'
import { verifyPendingEmailOtp } from '@/lib/api-generated'
import { afterEach, expect, it, vi } from 'vitest'
import { render, screen, waitFor, fireEvent } from '@testing-library/react'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { http, HttpResponse } from 'msw'
import { server } from '@/test/mocks/server'
import { EnterpriseLoginView } from '../enterprise-login-view'
import {
  samlCallbackOrigin,
  samlReturnUrl,
  restoreSamlCallback,
  scrubEnterpriseParams,
} from '@/lib/enterprise-callback'
import { loginSearchSchema } from '@/lib/schemas/search-params'
import { enterpriseError } from '@/lib/enterprise-identity'

const base = 'http://localhost:3000/api/auth'
const status = base + '/enterprise/acme/team/status'
const pending = base + '/enterprise/pending/one'
const navigate = vi.fn()
const onSession = vi.fn()
const secondFactor = vi.fn()
const search = {
  oauthClientId: 'reports',
  redirectUri: 'https://reports.example/finish',
  state: 'original',
  codeChallenge: 'proof',
  codeChallengeMethod: 'S256',
}
function show(challenge?: string, error?: string) {
  render(
    <QueryClientProvider client={new QueryClient()}>
      <EnterpriseLoginView
        realm="acme"
        org="team"
        client="reports"
        challenge={challenge}
        error={error}
        search={search}
        navigate={navigate}
        onSession={onSession}
        onSecondFactorRequired={secondFactor}
      />
    </QueryClientProvider>
  )
}
afterEach(() => {
  history.replaceState(null, '', '/')
  sessionStorage.clear()
})
const button = (name: RegExp) => screen.findByRole('button', { name })
function answer(label: RegExp, value: string) {
  const input = screen.getByLabelText(label)
  fireEvent.change(input, { target: { value } })
  fireEvent.submit(input.closest('form')!)
}

it.each(['/acme/auth/login', '/auth/login'])(
  'starts SAML from %s in one click and restores the original realm without retaining a challenge',
  async (path) => {
    history.replaceState(null, '', path)
    server.use(
      http.get(status, ({ request }) =>
        HttpResponse.json({
          available: new URL(request.url).searchParams.get('client_id') === 'reports',
          protocol: 'saml',
          orgDisplayName: 'Atlas',
        })
      )
    )
    show()
    fireEvent.click(await button(/SAML/))
    const url = new URL(navigate.mock.calls[0][0])
    expect(url.pathname).toBe('/api/auth/saml/acme/team/login')
    expect(Object.fromEntries(url.searchParams)).toMatchObject({
      oauth_client_id: 'reports',
      state: 'original',
      redirect_uri: search.redirectUri,
      code_challenge: 'proof',
      code_challenge_method: 'S256',
    })
    expect(screen.queryByRole('combobox')).toBeNull()
    history.replaceState(null, '', '/login?org_challenge=private&org_id=team')
    restoreSamlCallback()
    expect(location.pathname).toBe(path)
    expect(
      loginSearchSchema.parse(Object.fromEntries(new URLSearchParams(location.search)))
    ).toMatchObject({ orgChallenge: 'private', orgId: 'team', state: 'original' })
    scrubEnterpriseParams()
    expect(location.href + JSON.stringify(sessionStorage)).not.toContain('private')
  }
)
it('does not reveal a name when no method is available', async () => {
  server.use(
    http.get(status, () =>
      HttpResponse.json({
        available: false,
        orgDisplayName: 'Hidden',
        reasonCode: 'no_login_method_available',
      })
    )
  )
  show()
  expect(await screen.findByRole('alert')).toHaveTextContent('No enterprise')
  expect(screen.queryByText('Hidden')).toBeNull()
  fireEvent.click(await button(/Cancel/))
  expect(screen.getByRole('status')).toHaveTextContent(/original application/)
  expect(navigate).not.toHaveBeenCalled()
})
it.each([
  'enterprise_org_access_denied',
  'scim_user_not_provisioned',
  'saml_response_replayed',
  'saml_response_invalid',
  'identity_link_conflict',
  'org_ldap_unavailable',
  'email_delivery_failed',
  'no_login_method_available',
  'scim_paused',
  'org_admin_protection_violated',
  'login_method_conflict',
  'version_conflict',
  'enterprise_identity_disabled',
])('translates %s without exposing raw diagnostics', (code) => {
  const message = enterpriseError({ code: 'conflict', message: code + ': raw XML' })?.()
  expect(message).toBeTruthy()
  expect(message).not.toContain('raw XML')
  expect(message).not.toContain(code)
})
it('clears LDAP secrets and stays on the organization after a directory failure', async () => {
  const bodies: unknown[] = []
  server.use(
    http.get(status, () =>
      HttpResponse.json({ available: true, protocol: 'ldap', orgDisplayName: 'Atlas' })
    ),
    http.post(base + '/org-ldap/acme/team/login', async ({ request }) => {
      bodies.push(await request.json())
      return HttpResponse.json(
        { code: 'org_ldap_unavailable', message: 'secret stack' },
        { status: 503 }
      )
    })
  )
  show()
  fireEvent.change(await screen.findByLabelText('Corporate username'), { target: { value: 'sam' } })
  answer(/Corporate password/, 'secret')
  expect(await screen.findByRole('alert')).toHaveTextContent('Organization LDAP')
  expect(bodies).toEqual([
    expect.objectContaining({
      clientId: 'reports',
      username: 'sam',
      password: 'secret',
      state: 'original',
    }),
  ])
  expect(screen.getByLabelText('Corporate password')).toHaveValue('')
  expect(screen.getByLabelText('Corporate username')).toHaveValue('sam')
  expect(screen.queryByText(/secret stack|Back to password login/)).toBeNull()
  expect(navigate).not.toHaveBeenCalled()
})
it('does not advance on delivery failure and only completes after email verification', async () => {
  let sends = 0
  server.use(
    http.get(pending, () => HttpResponse.json({ status: 'needs_email' })),
    http.post(pending + '/submit-email', () =>
      ++sends === 1
        ? HttpResponse.json({ code: 'email_delivery_failed' }, { status: 503 })
        : HttpResponse.json({ nextStep: 'verify_email_otp', maskedEmail: 'a***@example.org' })
    ),
    http.post(pending + '/verify-email-otp', async ({ request }) =>
      ((await request.json()) as { code: string }).code === '123456'
        ? HttpResponse.json({
            nextStep: 'completed',
            redirectUrl: 'https://reports.example/finish?code=ok',
          })
        : HttpResponse.json({ status: 401 }, { status: 401 })
    )
  )
  show('one')
  await screen.findByLabelText('Email address')
  answer(/Email address/, 'a@example.org')
  expect(await screen.findByRole('alert')).toHaveTextContent('No account was created')
  fireEvent.click(await button(/Send code/))
  expect(await screen.findByText('a***@example.org')).toBeVisible()
  expect(await button(/Resend/)).toBeDisabled()
  answer(/Email verification/, 'expired')
  expect(await screen.findByRole('alert')).toHaveTextContent(/expired/)
  expect(navigate).not.toHaveBeenCalled()
  answer(/Email verification/, '123456')
  await waitFor(() =>
    expect(navigate).toHaveBeenCalledWith('https://reports.example/finish?code=ok')
  )
})
it('continues with the rotated MFA handle after account proof, before issuing a session', async () => {
  const methods: string[] = []
  server.use(
    http.get(pending, () =>
      HttpResponse.json({
        status: 'needs_existing_account_verification',
        maskedEmail: 's***@test.org',
      })
    ),
    http.post(pending + '/verify-existing-account', async ({ request }) => {
      const { method } = (await request.json()) as { method: string }
      methods.push(method)
      if (method === 'password') return HttpResponse.json({ status: 401 }, { status: 401 })
      return method === 'send_existing_otp'
        ? HttpResponse.json({ nextStep: 'verify_existing_otp' })
        : HttpResponse.json({ nextStep: 'needs_mfa', challengeToken: 'rotated' })
    }),
    http.get(base + '/enterprise/pending/rotated', () =>
      HttpResponse.json({ status: 'needs_mfa', secondFactors: ['passkey', 'totp'] })
    )
  )
  show('one')
  await screen.findByText('s***@test.org')
  answer(/Password/, 'wrong')
  await screen.findByRole('alert')
  expect(screen.getByLabelText('Password')).toHaveValue('')
  fireEvent.click(await button(/Send code/))
  await screen.findByLabelText('Email verification code')
  answer(/Email verification/, '123456')
  await waitFor(() => expect(secondFactor).toHaveBeenCalledWith('rotated', ['passkey', 'totp']))
  expect(onSession).not.toHaveBeenCalled()
  expect(methods).toEqual(['password', 'send_existing_otp', 'email_otp'])
  expect(navigate).not.toHaveBeenCalled()
})

it('offers email entry instead of a resend without the original address', async () => {
  server.use(
    http.get(pending, () =>
      HttpResponse.json({ status: 'needs_email_otp', maskedEmail: 's***@test.org' })
    )
  )
  show('one')
  await screen.findByLabelText('Email verification code')
  expect(screen.queryByRole('button', { name: /Resend/ })).toBeNull()
  fireEvent.click(await button(/Change email/))
  expect(await screen.findByLabelText('Email address')).toBeVisible()
})

it('disables cancellation once session application begins', async () => {
  let finish!: () => void
  onSession.mockImplementationOnce(
    () =>
      new Promise<void>((resolve) => {
        finish = resolve
      })
  )
  server.use(
    http.get(pending, () => HttpResponse.json({ status: 'needs_email_otp' })),
    http.post(pending + '/verify-email-otp', () =>
      HttpResponse.json({ nextStep: 'completed', accessToken: 'access', refreshToken: 'refresh' })
    )
  )
  show('one')
  await screen.findByLabelText('Email verification code')
  answer(/Email verification/, '123456')
  await waitFor(() => expect(onSession).toHaveBeenCalled())
  const cancel = await button(/Cancel/)
  expect(cancel).toBeDisabled()
  finish()
  await waitFor(() => expect(cancel).toBeEnabled())
})

it('never returns to an untrusted application after cancellation, even when LDAP finishes late', async () => {
  let release!: () => void
  const pendingRequest = new Promise<void>((resolve) => {
    release = resolve
  })
  const received = vi.fn()
  server.use(
    http.get(status, () =>
      HttpResponse.json({ available: true, protocol: 'ldap', orgDisplayName: 'Atlas' })
    ),
    http.post(base + '/org-ldap/acme/team/login', async () => {
      received()
      await pendingRequest
      return HttpResponse.json({
        status: 'authenticated',
        redirectUrl: 'https://reports.example/finish?code=late',
      })
    })
  )
  show()
  fireEvent.change(await screen.findByLabelText('Corporate username'), { target: { value: 'sam' } })
  answer(/Corporate password/, 'secret')
  await waitFor(() => expect(received).toHaveBeenCalled())
  fireEvent.click(await button(/Cancel/))
  release()
  await pendingRequest
  expect(await screen.findByText(/Return to the original application/)).toBeVisible()
  expect(navigate).not.toHaveBeenCalled()
})

it('moves only the original OAuth fields to the SP callback origin, ignoring untrusted URL parameters', () => {
  const xml =
    '<md:EntityDescriptor xmlns:md="urn:oasis:names:tc:SAML:2.0:metadata"><md:SPSSODescriptor><md:AssertionConsumerService Location="https://public.example/api/auth/saml/acme/team/acs"/></md:SPSSODescriptor></md:EntityDescriptor>'
  const origin = samlCallbackOrigin(xml, 'acme', 'team')
  const target = samlReturnUrl(origin, '/acme/auth/login', 'team', 'reports', {
    ...search,
    org_challenge: 'secret',
    enterpriseError: 'ignored',
    redirect: 'https://untrusted.example',
  })
  expect(target.origin).toBe('https://public.example')
  expect(Object.fromEntries(target.searchParams)).toEqual({ ...search, orgId: 'team' })
  expect(() => samlCallbackOrigin(xml, 'acme', 'other')).toThrow()
  expect(() => samlCallbackOrigin(xml.replace('https:', 'http:'), 'acme', 'team')).toThrow()
  expect(() => samlCallbackOrigin(xml.replace('https:', 'javascript:'), 'acme', 'team')).toThrow()
})
it('discards callbacks that lack a matching tab-local organization and offers recovery', () => {
  history.replaceState(null, '', '/login?org_challenge=private&org_id=team')
  restoreSamlCallback()
  expect(location.pathname).toBe('/auth/login')
  expect(location.href).not.toContain('private')
  expect(new URLSearchParams(location.search).get('enterpriseError')).toBe('expired_context')
})

it('does not refresh an existing browser session or replay an invalid enterprise OTP', async () => {
  initBearerClient()
  const herald = ensureHeraldClient('acme')
  herald.tokens.setTokens({ accessToken: 'existing', refreshToken: 'refresh' })
  const refresh = vi.spyOn(herald, 'refresh').mockRejectedValue(new Error('unexpected refresh'))
  const verify = vi.fn(() => HttpResponse.json({ status: 401 }, { status: 401 }))
  server.use(http.post(pending + '/verify-email-otp', verify))
  try {
    const result = await verifyPendingEmailOtp({
      path: { challengeToken: 'one' },
      body: { code: 'wrong' },
    })
    expect(result.response.status).toBe(401)
    expect(verify).toHaveBeenCalledTimes(1)
    expect(refresh).not.toHaveBeenCalled()
  } finally {
    refresh.mockRestore()
    herald.tokens.clear()
  }
})
