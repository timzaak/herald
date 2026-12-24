/**
 * Accept-Language injection in `initBearerClient` (US-EE-001): email-triggering
 * requests must carry the current UI language — anonymously too — and follow a
 * runtime language switch on the very next request.
 */

import { afterEach, beforeEach, describe, expect, it } from 'vitest'
import { http, HttpResponse } from 'msw'
import { server } from '@/test/mocks/server'
import { setLocale } from '@/paraglide/runtime'
import { initBearerClient } from '@/lib/api-client'
import { getProfile } from '@/lib/api-generated'
import { ensureHeraldClient } from '@/lib/herald-client'

initBearerClient()

let seenAcceptLanguage: string | null = 'unset'
let seenAuthorization: string | null = 'unset'

beforeEach(() => {
  seenAcceptLanguage = 'unset'
  seenAuthorization = 'unset'
  server.use(
    http.get('*/api/user/profile', ({ request }) => {
      seenAcceptLanguage = request.headers.get('accept-language')
      seenAuthorization = request.headers.get('authorization')
      return HttpResponse.json({
        id: 'u-1',
        email: 'user@example.com',
        nickname: null,
        status: 1,
      })
    })
  )
})

afterEach(async () => {
  // setup.ts pins the suite to English; restore it after locale-switch cases.
  await setLocale('en', { reload: false })
})

describe('api-client Accept-Language injection', () => {
  it('anonymous_requests_carry_the_ui_language', async () => {
    await getProfile()
    expect(seenAcceptLanguage).toBe('en')
    expect(seenAuthorization).toBeNull()
  })

  it('language_switch_applies_to_the_next_request', async () => {
    await setLocale('zh-CN', { reload: false })
    await getProfile()
    expect(seenAcceptLanguage).toBe('zh-CN')

    await setLocale('en', { reload: false })
    await getProfile()
    expect(seenAcceptLanguage).toBe('en')
  })

  it('explicit_request_level_accept_language_is_not_overridden', async () => {
    await setLocale('en', { reload: false })
    await getProfile({ headers: { 'Accept-Language': 'fr' } })
    expect(seenAcceptLanguage).toBe('fr')
  })

  it('authenticated_requests_carry_token_and_language_together', async () => {
    const herald = ensureHeraldClient('admin')
    herald.tokens.setTokens({ accessToken: 'at-admin', refreshToken: 'rt-admin' })
    try {
      await getProfile()
      expect(seenAuthorization).toBe('Bearer at-admin')
      expect(seenAcceptLanguage).toBe('en')
    } finally {
      herald.tokens.clear()
    }
  })
})
