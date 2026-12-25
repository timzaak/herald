import { describe, it, expect } from 'vitest'
import { http, HttpResponse } from 'msw'
import { server } from './mocks/server'
import { CLIENT, makeClient, urls } from './helpers'

describe('register / reset (US-JS-002 / US-JS-003)', () => {
  it('register_returns_verification_required', async () => {
    let receivedBody: Record<string, unknown> | undefined
    server.use(
      http.post(urls.register, async ({ request }) => {
        receivedBody = (await request.json()) as Record<string, unknown>
        return HttpResponse.json({ message: 'registered', verificationRequired: true })
      }),
    )

    const { client } = makeClient()
    const res = await client.register({ email: 'a@b.c', password: 'pw', username: 'a' })
    expect(res).toEqual({ message: 'registered', verificationRequired: true })
    // clientId is injected from config, not required on the payload.
    expect(receivedBody?.['clientId']).toBe(CLIENT)
    expect(receivedBody?.['email']).toBe('a@b.c')
  })

  it('trigger_verify_email', async () => {
    server.use(
      http.post(urls.verifyEmailTrigger, () => HttpResponse.json({ message: 'sent' })),
    )
    const { client } = makeClient()
    const res = await client.triggerVerifyEmail({ email: 'a@b.c' })
    expect(res).toEqual({ message: 'sent' })
  })

  it('request_password_reset_always_ok', async () => {
    server.use(
      http.post(urls.resetPasswordRequest, () => HttpResponse.json({ message: 'ok' })),
    )
    const { client } = makeClient()
    const res = await client.requestPasswordReset({ email: 'a@b.c' })
    expect(res).toEqual({ message: 'ok' })
  })

  it('confirm_is_not_wrapped_documented', () => {
    // Email-verification / password-reset CONFIRM endpoints are 302 browser
    // redirects (no JSON), so the SDK intentionally does NOT wrap them.
    const { client } = makeClient()
    expect((client as Record<string, unknown>)['verifyEmailConfirm']).toBeUndefined()
    expect((client as Record<string, unknown>)['resetPasswordConfirm']).toBeUndefined()
    expect((client as Record<string, unknown>)['confirmEmail']).toBeUndefined()
    expect((client as Record<string, unknown>)['confirmPasswordReset']).toBeUndefined()
  })
})

describe('method-level locale → Accept-Language (US-EE-001 / DEC-email-enhance-007)', () => {
  function emailEndpointsCapturing(seen: Record<string, string | null>) {
    const ok = (message: string, extra: Record<string, unknown> = {}) =>
      HttpResponse.json({ message, ...extra })
    return [
      http.post(urls.register, ({ request }) => {
        seen['register'] = request.headers.get('accept-language')
        return ok('registered', { verificationRequired: true })
      }),
      http.post(urls.verifyEmailTrigger, ({ request }) => {
        seen['verifyEmail'] = request.headers.get('accept-language')
        return ok('sent')
      }),
      http.post(urls.resetPasswordRequest, ({ request }) => {
        seen['resetPassword'] = request.headers.get('accept-language')
        return ok('ok')
      }),
      http.post(urls.emailOtpSend, ({ request }) => {
        seen['emailOtpSend'] = request.headers.get('accept-language')
        return ok('code sent', { expiresInSeconds: 300 })
      }),
    ]
  }

  it('locale_on_each_email_method_sends_accept_language', async () => {
    // WHY: the email a method triggers must follow the caller's language for
    // THAT call — a per-call override, independent of any client default.
    const seen: Record<string, string | null> = {}
    server.use(...emailEndpointsCapturing(seen))

    const { client } = makeClient()
    await client.register({ email: 'a@b.c', password: 'pw', locale: 'zh-CN' })
    await client.triggerVerifyEmail({ email: 'a@b.c', locale: 'zh-CN' })
    await client.requestPasswordReset({ email: 'a@b.c', locale: 'zh-CN' })
    await client.loginWithEmailOtp.send({ email: 'a@b.c', locale: 'zh-CN' })

    expect(seen).toEqual({
      register: 'zh-CN',
      verifyEmail: 'zh-CN',
      resetPassword: 'zh-CN',
      emailOtpSend: 'zh-CN',
    })
  })

  it('omitted_locale_keeps_legacy_header_free_requests', async () => {
    // WHY: existing integrations pass no locale; their requests must stay
    // byte-identical (no header) so the backend's English fallback — and any
    // intermediary header-sensitive behavior — is unchanged.
    const seen: Record<string, string | null> = {}
    server.use(...emailEndpointsCapturing(seen))

    const { client } = makeClient()
    await client.register({ email: 'a@b.c', password: 'pw' })
    await client.triggerVerifyEmail({ email: 'a@b.c' })
    await client.requestPasswordReset({ email: 'a@b.c' })
    await client.loginWithEmailOtp.send({ email: 'a@b.c' })

    expect(seen).toEqual({
      register: null,
      verifyEmail: null,
      resetPassword: null,
      emailOtpSend: null,
    })
  })

  it('unusable_method_locale_degrades_to_legacy_request', async () => {
    // WHY: non-ASCII display names cannot be header bytes — degrade to the
    // legacy header-free request instead of a raw TypeError breaking the
    // HeraldError contract.
    const seen: Record<string, string | null> = {}
    server.use(...emailEndpointsCapturing(seen))

    const { client } = makeClient()
    await client.register({ email: 'a@b.c', password: 'pw', locale: '简体中文' })

    expect(seen['register']).toBeNull()
  })
})

describe('sms-otp send locale → Accept-Language (US-SP-006 / DEC-support-phone-001)', () => {
  function smsSendCapturing(seen: { header: string | null }) {
    return http.post(urls.smsOtpSend, ({ request }) => {
      seen.header = request.headers.get('accept-language')
      return HttpResponse.json({ message: 'code sent', expiresInSeconds: 300, maskedPhone: '138****8000' })
    })
  }

  it('per_call_locale_rides_sms_send', async () => {
    // WHY: the SMS template language follows the caller's language for THAT call.
    const seen = { header: null as string | null }
    server.use(smsSendCapturing(seen))
    const { client } = makeClient()
    await client.loginWithSmsOtp.send({ phone: '+8613800138000', locale: 'zh-CN' })
    expect(seen.header).toBe('zh-CN')
  })

  it('omitted_locale_sends_no_header', async () => {
    const seen = { header: null as string | null }
    server.use(smsSendCapturing(seen))
    const { client } = makeClient()
    await client.loginWithSmsOtp.send({ phone: '+8613800138000' })
    expect(seen.header).toBeNull()
  })

  it('per_call_locale_wins_over_client_level_setting', async () => {
    const seen = { header: null as string | null }
    server.use(smsSendCapturing(seen))
    const dynamic = makeClient({ locale: () => 'fr' })
    await dynamic.client.loginWithSmsOtp.send({ phone: '+8613800138000', locale: 'de' })
    expect(seen.header).toBe('de')
    const clientLevel = makeClient({ locale: 'fr' })
    await clientLevel.client.loginWithSmsOtp.send({ phone: '+8613800138000' })
    expect(seen.header).toBe('fr')
  })

  it('unusable_locale_degrades_to_header_free_request_without_throwing', async () => {
    const seen = { header: null as string | null }
    server.use(smsSendCapturing(seen))
    const { client } = makeClient()
    const result = await client.loginWithSmsOtp.send({
      phone: '+8613800138000',
      locale: '简体中文',
    })
    expect(seen.header).toBeNull()
    expect(result.kind).toBe('sent')
  })
})

describe('setPreferredLocale (US-I18N-004)', () => {
  it('sends_the_put_with_body_and_bearer', async () => {
    // WHY: a UI-language switch in the host app must reach account.locale —
    // once stored, auth emails follow it regardless of later request headers.
    let receivedBody: Record<string, unknown> | undefined
    let authorization: string | null = null
    server.use(
      http.put(urls.updateMyLocale, async ({ request }) => {
        receivedBody = (await request.json()) as Record<string, unknown>
        authorization = request.headers.get('authorization')
        return HttpResponse.json({
          id: 'u-1',
          email: 'a@b.c',
          nickname: null,
          locale: 'zh-CN',
          status: 1,
        })
      }),
    )

    const { client } = makeClient()
    client.tokens.setTokens({ accessToken: 'at-1', refreshToken: 'rt-1' })
    await client.setPreferredLocale('zh-CN')

    expect(receivedBody).toEqual({ locale: 'zh-CN' })
    expect(authorization).toBe('Bearer at-1')
  })

  it('blank_locale_is_rejected_before_any_request', async () => {
    // WHY: a blank tag would ride into the stored column (and into
    // "{email kind}:{locale}" template keys) — reject it client-side.
    const { client } = makeClient()
    await expect(client.setPreferredLocale('   ')).rejects.toThrow(
      'locale must not be blank'
    )
  })
})
