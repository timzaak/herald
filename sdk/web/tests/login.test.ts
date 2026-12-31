import { describe, it, expect, afterEach } from 'vitest'
import { http, HttpResponse } from 'msw'
import { server } from './mocks/server'
import { performPasskeyAssertion } from '../src'
import { CLIENT, fakeCredential, makeClient, makeTokens, urls } from './helpers'

describe('login (US-JS-004 / DEC-010)', () => {
  it('password_login_success_returns_session', async () => {
    const tokens = makeTokens({ accessToken: 'at-ok', refreshToken: 'rt-ok' })
    server.use(http.post(urls.login, () => HttpResponse.json(tokens)))

    const { client, events } = makeClient()
    const result = await client.login({ email: 'a@b.c', password: 'pw' })

    expect(result.kind).toBe('success')
    if (result.kind !== 'success') return
    expect(result.session.authenticated).toBe(true)
    expect(result.session.credentialClass).toBe('custom_user_ui')
    // Success stores the rotated token set.
    expect(client.storage.getRefreshToken()).toBe('rt-ok')
    expect(events.some((e) => e.type === 'authenticated')).toBe(true)
  })

  it('requires_second_factor_only_totp_passkey', async () => {
    server.use(
      http.post(
        urls.login,
        () =>
          HttpResponse.json({
            // The backend only ever returns totp/passkey; unknown values are
            // filtered out by the SDK.
            secondFactors: ['totp', 'passkey', 'sms'],
            tempToken: 'tt-1',
            expiresInSeconds: 300,
            userId: 'u-1',
            realmId: 'realm-1',
            message: '2fa',
          }),
        { once: true },
      ),
    )

    const { client } = makeClient()
    const result = await client.login({ email: 'a@b.c', password: 'pw' })
    expect(result.kind).toBe('requires-second-factor')
    if (result.kind !== 'requires-second-factor') return
    expect(result.secondFactors).toEqual(['totp', 'passkey'])
    expect(result.tempToken).toBe('tt-1')
    expect(result.expiresInSeconds).toBe(300)
    // No tokens are issued at the challenge stage.
    expect(client.storage.getRefreshToken()).toBeNull()
  })

  it('consent_required_returns_agreements', async () => {
    server.use(
      http.post(
        urls.login,
        () =>
          HttpResponse.json({
            consentRequired: true,
            agreements: [
              {
                agreement_type: 'terms_of_service',
                version_id: 'v1',
                title: 'Terms',
                version_no: 1,
                effective_at: '2026-01-01',
                mode: 'active',
              },
            ],
          }),
        { once: true },
      ),
    )

    const { client } = makeClient()
    const result = await client.login({ email: 'a@b.c', password: 'pw' })
    expect(result.kind).toBe('consent-required')
    if (result.kind !== 'consent-required') return
    // snake_case summaries normalized to the camelCase re-submit shape…
    expect(result.agreements).toEqual([
      {
        agreementType: 'terms_of_service',
        versionId: 'v1',
        raw: {
          agreement_type: 'terms_of_service',
          version_id: 'v1',
          title: 'Terms',
          version_no: 1,
          effective_at: '2026-01-01',
          mode: 'active',
        },
      },
    ])
    // …while `raw` keeps the original summary for host apps that render the list.
    expect(result.agreements[0]?.raw?.['version_no']).toBe(1)
  })

  it('oauth_redirect_branch', async () => {
    server.use(
      http.post(urls.login, () => HttpResponse.json({ redirectTo: 'https://app/callback' }), {
        once: true,
      }),
    )
    const { client } = makeClient()
    const result = await client.login({ email: 'a@b.c', password: 'pw' })
    expect(result.kind).toBe('oauth-redirect')
    if (result.kind !== 'oauth-redirect') return
    expect(result.redirectTo).toBe('https://app/callback')
  })

  it('deferred_consent_applies_tokens_and_returns_oauth_redirect', async () => {
    // First-time OAuth login with an unremembered grant: the backend mints the
    // first-party session AND the consent URL in one 200 body. The SDK must
    // both persist the session and surface the redirect — classifying it as a
    // plain success would drop the consent URL and dead-end the flow.
    server.use(
      http.post(
        urls.login,
        () =>
          HttpResponse.json({
            ...makeTokens({ accessToken: 'at-dc', refreshToken: 'rt-dc' }),
            redirectTo: 'https://realm.example/auth/consent?state=st-1',
          }),
        { once: true },
      ),
    )
    const { client, events } = makeClient()
    const result = await client.login({ email: 'a@b.c', password: 'pw' })
    expect(result.kind).toBe('oauth-redirect')
    if (result.kind !== 'oauth-redirect') return
    expect(result.redirectTo).toBe('https://realm.example/auth/consent?state=st-1')
    expect(client.storage.getRefreshToken()).toBe('rt-dc')
    expect(events.some((e) => e.type === 'authenticated')).toBe(true)
  })

  it('verify_totp_success_returns_browser_token_response', async () => {
    server.use(
      http.post(urls.verifyTotp, () => HttpResponse.json(makeTokens({ accessToken: 'at-2' }))),
    )
    const { client } = makeClient()
    const result = await client.verifyTotp({ tempToken: 'tt-1', code: '123456' })
    expect(result.kind).toBe('success')
    expect(client.storage.getRefreshToken()).toBe('rt-1')
  })

  describe('passkey login', () => {
    const originalCredentials = (navigator as unknown as { credentials?: unknown }).credentials

    afterEach(() => {
      Object.defineProperty(navigator, 'credentials', {
        value: originalCredentials,
        configurable: true,
      })
    })

    it('passkey_login_begin_finish', async () => {
      Object.defineProperty(navigator, 'credentials', {
        value: { get: async () => fakeCredential() },
        configurable: true,
      })

      server.use(
        http.post(urls.passkeyOptions, () =>
          HttpResponse.json({ authToken: 'pk-auth', options: { challenge: 'Y2hhbGxlbmdl', rpId: 'example.com' } }),
        ),
        http.post(urls.passkeyVerify, () => HttpResponse.json(makeTokens({ accessToken: 'at-pk' }))),
      )

      const { client } = makeClient()
      const begin = await client.passkey.loginBegin({})
      expect(begin.authToken).toBe('pk-auth')
      expect((begin.options as { challenge: string }).challenge).toBe('Y2hhbGxlbmdl')

      const assertion = await performPasskeyAssertion(
        begin.options as { challenge: string },
      )
      expect(assertion.type).toBe('public-key')
      expect(assertion.response.signature).toBeTruthy()

      const result = await client.passkey.loginFinish({ authToken: begin.authToken, assertion })
      expect(result.kind).toBe('success')
      expect(client.storage.getRefreshToken()).toBe('rt-1')
    })
  })

  it('email_otp_is_passwordless_two_step', async () => {
    server.use(
      http.post(urls.emailOtpSend, () =>
        HttpResponse.json({ message: 'code sent', expiresInSeconds: 300 }),
      ),
      http.post(urls.emailOtpVerify, () => HttpResponse.json(makeTokens({ accessToken: 'at-otp' }))),
    )

    const { client } = makeClient()
    const send = await client.loginWithEmailOtp.send({ email: 'a@b.c' })
    expect(send).toEqual({ kind: 'sent', message: 'code sent', expiresInSeconds: 300 })

    const result = await client.loginWithEmailOtp.verify({ email: 'a@b.c', code: '123456' })
    expect(result.kind).toBe('success')
    expect(client.storage.getRefreshToken()).toBe('rt-1')
  })

  it('email_otp_send_409_consent_required_is_a_conflict_branch_with_raw_agreements', async () => {
    server.use(
      http.post(
        urls.emailOtpSend,
        () =>
          HttpResponse.json(
            {
              code: 'consent_required',
              consentRequired: true,
              message: 'consent needed',
              agreements: [
                {
                  agreement_type: 'terms_of_service',
                  version_id: 'tos-v2',
                  title: 'Terms',
                  version_no: 2,
                  effective_at: '2026-06-30T00:00:00Z',
                  mode: 'active',
                },
              ],
            },
            { status: 409 },
          ),
        { once: true },
      ),
      // Re-send with the accepted agreements succeeds.
      http.post(urls.emailOtpSend, () =>
        HttpResponse.json({ message: 'code sent', expiresInSeconds: 300 }),
      ),
    )

    const { client } = makeClient()
    const first = await client.loginWithEmailOtp.send({ email: 'a@b.c' })
    expect(first).toMatchObject({ kind: 'conflict', code: 'consent_required', consentRequired: true })
    if (first.kind !== 'conflict') return
    // `raw` carries the backend summary for host apps that render the gate.
    expect(first.agreements[0]).toMatchObject({
      agreementType: 'terms_of_service',
      versionId: 'tos-v2',
    })
    expect(first.agreements[0]?.raw?.['version_no']).toBe(2)

    const second = await client.loginWithEmailOtp.send({
      email: 'a@b.c',
      agreements: first.agreements,
    })
    expect(second).toEqual({ kind: 'sent', message: 'code sent', expiresInSeconds: 300 })
  })

  it('email_otp_send_409_email_not_registered_is_a_conflict_branch', async () => {
    server.use(
      http.post(
        urls.emailOtpSend,
        () =>
          HttpResponse.json(
            { code: 'email_not_registered', message: 'register first' },
            { status: 409 },
          ),
        { once: true },
      ),
    )

    const { client } = makeClient()
    const result = await client.loginWithEmailOtp.send({ email: 'a@b.c' })
    expect(result).toEqual({
      kind: 'conflict',
      code: 'email_not_registered',
      message: 'register first',
      consentRequired: false,
      agreements: [],
    })
  })

  it('email_otp_send_other_409_still_throws', async () => {
    server.use(
      http.post(
        urls.emailOtpSend,
        () => HttpResponse.json({ code: 'other_conflict', message: 'nope' }, { status: 409 }),
        { once: true },
      ),
    )
    const { client } = makeClient()
    await expect(client.loginWithEmailOtp.send({ email: 'a@b.c' })).rejects.toMatchObject({
      kind: 'api',
      status: 409,
    })
  })

  it('login_failure_401_returns_unauthorized', async () => {
    server.use(
      http.post(urls.login, () =>
        HttpResponse.json({ status: 401, code: 'invalid_credentials', message: 'no' }, { status: 401 }),
      ),
    )
    const { client } = makeClient()
    await expect(client.login({ email: 'a@b.c', password: 'bad' })).rejects.toMatchObject({
      kind: 'unauthorized',
    })
  })

  it('rate_limited_429', async () => {
    server.use(
      http.post(urls.login, () =>
        HttpResponse.json({ status: 429, code: 'rate_limited', message: 'slow' }, { status: 429 }),
      ),
    )
    const { client } = makeClient()
    await expect(client.login({ email: 'a@b.c', password: 'pw' })).rejects.toMatchObject({
      kind: 'rate-limited',
    })
  })
})

describe('sms-otp login (US-SP-003 / US-SP-007 / DEC-support-phone-001)', () => {
  it('sms_otp_send_resolves_sent_and_forwards_client_id_and_turnstile', async () => {
    let captured: Record<string, unknown> | undefined
    server.use(
      http.post(urls.smsOtpSend, async ({ request }) => {
        captured = (await request.json()) as Record<string, unknown>
        return HttpResponse.json({
          message: 'code sent',
          expiresInSeconds: 300,
          maskedPhone: '138****8000',
        })
      }),
    )

    const { client } = makeClient()
    const result = await client.loginWithSmsOtp.send({
      phone: '+8613800138000',
      turnstileToken: 'ts-token',
    })

    expect(result).toEqual({
      kind: 'sent',
      message: 'code sent',
      expiresInSeconds: 300,
      maskedPhone: '138****8000',
    })
    expect(captured).toMatchObject({ clientId: CLIENT, phone: '+8613800138000', turnstileToken: 'ts-token' })
  })

  it('sms_otp_send_unregistered_uniform_200_resolves_identical_sent_shape', async () => {
    server.use(
      http.post(urls.smsOtpSend, () =>
        HttpResponse.json({
          message: 'code sent',
          expiresInSeconds: 300,
          maskedPhone: '139****9999',
        }),
      ),
    )
    const { client } = makeClient()
    // The uniform fake-success for unregistered/inactive numbers resolves to
    // exactly the same shape as a real send — never a conflict branch, never
    // a throw (anti-enumeration).
    const result = await client.loginWithSmsOtp.send({ phone: '+8613900009999' })
    expect(result).toEqual({
      kind: 'sent',
      message: 'code sent',
      expiresInSeconds: 300,
      maskedPhone: '139****9999',
    })
  })

  it('sms_otp_send_403_client_disabled_throws_forbidden_preserving_code', async () => {
    server.use(
      http.post(urls.smsOtpSend, () =>
        HttpResponse.json(
          {
            status: 403,
            code: 'phone_login_disabled_for_client',
            message: 'phone login disabled for this client',
            requestId: 'req-1',
          },
          { status: 403 },
        ),
      ),
    )
    const { client } = makeClient()
    // Not a fake success: a client app with phone login disabled is an explicit rejection.
    await expect(client.loginWithSmsOtp.send({ phone: '+8613800138000' })).rejects.toMatchObject({
      kind: 'forbidden',
      status: 403,
      code: 'phone_login_disabled_for_client',
      requestId: 'req-1',
    })
  })

  it('sms_otp_send_legacy_409_is_no_longer_conflict_branch', async () => {
    server.use(
      http.post(urls.smsOtpSend, () =>
        HttpResponse.json(
          { code: 'phone_not_registered', message: 'register first' },
          { status: 409 },
        ),
      ),
    )
    const { client } = makeClient()
    // Anti-fake-green: if the removed 409 branch ever returns, this resolves
    // `{ kind: 'conflict' }` and the assertion fails.
    await expect(client.loginWithSmsOtp.send({ phone: '+8613800138000' })).rejects.toMatchObject({
      kind: 'api',
      status: 409,
      code: 'phone_not_registered',
    })
  })

  it('sms_otp_send_400_and_429_map_to_validation_and_rate_limited', async () => {
    server.use(
      http.post(
        urls.smsOtpSend,
        () =>
          HttpResponse.json(
            { code: 'region_not_served', message: 'region not served' },
            { status: 400 },
          ),
        { once: true },
      ),
      http.post(
        urls.smsOtpSend,
        () => HttpResponse.json({ code: 'rate_limited', message: 'slow down' }, { status: 429 }),
        { once: true },
      ),
    )
    const { client } = makeClient()
    await expect(client.loginWithSmsOtp.send({ phone: '+8613800138000' })).rejects.toMatchObject({
      kind: 'validation',
      status: 400,
    })
    await expect(client.loginWithSmsOtp.send({ phone: '+8613800138000' })).rejects.toMatchObject({
      kind: 'rate-limited',
      status: 429,
    })
  })

  it('sms_otp_verify_success_applies_tokens_and_emits_authenticated', async () => {
    let captured: Record<string, unknown> | undefined
    server.use(
      http.post(urls.smsOtpVerify, async ({ request }) => {
        captured = (await request.json()) as Record<string, unknown>
        return HttpResponse.json(makeTokens({ accessToken: 'at-sms', refreshToken: 'rt-sms' }))
      }),
    )

    const { client, events } = makeClient()
    const result = await client.loginWithSmsOtp.verify({ phone: '+8613800138000', code: '123456' })

    expect(result.kind).toBe('success')
    if (result.kind !== 'success') return
    expect(result.session.authenticated).toBe(true)
    expect(client.storage.getRefreshToken()).toBe('rt-sms')
    expect(events.some((e) => e.type === 'authenticated')).toBe(true)
    // The bound client id rides every sms-otp request body.
    expect(captured).toMatchObject({ clientId: CLIENT, phone: '+8613800138000', code: '123456' })
  })

  it('sms_otp_verify_supports_second_factor_consent_and_oauth_redirect', async () => {
    server.use(
      http.post(
        urls.smsOtpVerify,
        () =>
          HttpResponse.json({
            secondFactors: ['totp', 'passkey'],
            tempToken: 'tt-sms',
            expiresInSeconds: 300,
            userId: 'u-1',
            realmId: 'realm-1',
            message: '2fa',
          }),
        { once: true },
      ),
      http.post(
        urls.smsOtpVerify,
        () =>
          HttpResponse.json({
            consentRequired: true,
            agreements: [
              {
                agreement_type: 'terms_of_service',
                version_id: 'v1',
                title: 'Terms',
                version_no: 1,
                effective_at: '2026-01-01',
                mode: 'active',
              },
            ],
          }),
        { once: true },
      ),
      http.post(urls.smsOtpVerify, () => HttpResponse.json(makeTokens({ accessToken: 'at-final' })), {
        once: true,
      }),
      http.post(
        urls.smsOtpVerify,
        () => HttpResponse.json({ redirectTo: 'https://downstream/callback?code=x' }),
        { once: true },
      ),
    )

    const { client } = makeClient()

    const second = await client.loginWithSmsOtp.verify({ phone: '+8613800138000', code: '123456' })
    expect(second.kind).toBe('requires-second-factor')
    if (second.kind !== 'requires-second-factor') return
    expect(second.tempToken).toBe('tt-sms')
    expect(second.secondFactors).toEqual(['totp', 'passkey'])
    // No tokens at the challenge stage.
    expect(client.storage.getRefreshToken()).toBeNull()

    const consent = await client.loginWithSmsOtp.verify({ phone: '+8613800138000', code: '123456' })
    expect(consent.kind).toBe('consent-required')
    if (consent.kind !== 'consent-required') return
    expect(consent.agreements[0]).toMatchObject({ agreementType: 'terms_of_service', versionId: 'v1' })

    // Re-submit carrying the accepted agreements: body must contain them and login succeeds.
    let resubmitBody: Record<string, unknown> | undefined
    server.use(
      http.post(urls.smsOtpVerify, async ({ request }) => {
        resubmitBody = (await request.json()) as Record<string, unknown>
        return HttpResponse.json(makeTokens({ accessToken: 'at-consented' }))
      }),
    )
    const final = await client.loginWithSmsOtp.verify({
      phone: '+8613800138000',
      code: '123456',
      agreements: consent.agreements.map(({ agreementType, versionId }) => ({
        agreementType,
        versionId,
      })),
    })
    expect(final.kind).toBe('success')
    expect(client.storage.getRefreshToken()).toBe('rt-1')
    expect(resubmitBody?.['agreements']).toEqual([
      { agreementType: 'terms_of_service', versionId: 'v1' },
    ])
  })

  it('sms_otp_verify_oauth_context_answers_redirect_without_local_tokens', async () => {
    let captured: Record<string, unknown> | undefined
    server.use(
      http.post(urls.smsOtpVerify, async ({ request }) => {
        captured = (await request.json()) as Record<string, unknown>
        return HttpResponse.json({ redirectTo: 'https://downstream/callback?code=x' })
      }),
    )

    const { client } = makeClient()
    const redirect = await client.loginWithSmsOtp.verify({
      phone: '+8613800138000',
      code: '123456',
      oauthClientId: 'downstream-app',
      redirectUri: 'https://downstream/callback',
      state: 'st-1',
    })
    expect(redirect).toEqual({
      kind: 'oauth-redirect',
      redirectTo: 'https://downstream/callback?code=x',
    })
    // The OAuth context reaches the backend untouched; no local token family.
    expect(captured).toMatchObject({
      oauthClientId: 'downstream-app',
      redirectUri: 'https://downstream/callback',
      state: 'st-1',
    })
    expect(client.storage.getRefreshToken()).toBeNull()
  })

  it('sms_otp_verify_uniform_400_client_403_and_removed_409', async () => {
    server.use(
      http.post(
        urls.smsOtpVerify,
        () =>
          HttpResponse.json(
            { message: 'Invalid or expired verification code' },
            { status: 400 },
          ),
        { once: true },
      ),
      http.post(
        urls.smsOtpVerify,
        () =>
          HttpResponse.json(
            {
              status: 403,
              code: 'phone_login_disabled_for_client',
              message: 'phone login disabled for this client',
              requestId: 'req-2',
            },
            { status: 403 },
          ),
        { once: true },
      ),
      http.post(
        urls.smsOtpVerify,
        () =>
          HttpResponse.json(
            { code: 'phone_not_registered', message: 'register first' },
            { status: 409 },
          ),
        { once: true },
      ),
    )

    const { client } = makeClient()
    // Wrong code / unknown number / expired / exhausted / invalidated context:
    // one uniform validation failure — no registration-state signal.
    await expect(
      client.loginWithSmsOtp.verify({ phone: '+8613800138000', code: '000000' }),
    ).rejects.toMatchObject({ kind: 'validation', status: 400 })
    await expect(
      client.loginWithSmsOtp.verify({ phone: '+8613800138000', code: '123456' }),
    ).rejects.toMatchObject({
      kind: 'forbidden',
      status: 403,
      code: 'phone_login_disabled_for_client',
      requestId: 'req-2',
    })
    // Anti-fake-green: the legacy 409 must surface as an api error, not a conflict result.
    await expect(
      client.loginWithSmsOtp.verify({ phone: '+8613800138000', code: '123456' }),
    ).rejects.toMatchObject({ kind: 'api', status: 409 })
  })
})
