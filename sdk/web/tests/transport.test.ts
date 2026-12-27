import { describe, it, expect } from 'vitest'
import { http, HttpResponse } from 'msw'
import { server } from './mocks/server'
import { makeClient, makeStatus, makeTokens, observedAcceptLanguage, urls } from './helpers'

const RETRY = 'X-Herald-Refresh-Retried'

/** Status handler: 401 on the initial call, 200 (authenticated) on the replay
 *  (recognized via the loop-guard header). */
function status401Then200() {
  return http.get(urls.status, ({ request }) =>
    request.headers.get(RETRY)
      ? HttpResponse.json(makeStatus())
      : new HttpResponse(null, { status: 401 }),
  )
}

describe('transport (US-JS-005 / DEC-007)', () => {
  it('single_flight_concurrent_401_shares_one_refresh', async () => {
    let refreshCalls = 0
    server.use(
      status401Then200(),
      http.post(urls.refresh, async () => {
        refreshCalls += 1
        // Delay so the concurrent 401s all arrive while the first refresh is in flight.
        await new Promise((r) => setTimeout(r, 20))
        return HttpResponse.json(makeTokens({ refreshToken: 'rt-new' }))
      }),
    )

    const { client } = makeClient()
    client.storage.setRefreshToken('rt-old')

    const results = await Promise.all([client.getStatus(), client.getStatus(), client.getStatus()])
    expect(results.every((r) => r.authenticated)).toBe(true)
    expect(refreshCalls).toBe(1)
    expect(client.storage.getRefreshToken()).toBe('rt-new')
  })

  it('rotates_both_tokens_and_replays_once', async () => {
    let statusCalls = 0
    server.use(
      http.get(urls.status, ({ request }) => {
        statusCalls += 1
        return request.headers.get(RETRY)
          ? HttpResponse.json(makeStatus())
          : new HttpResponse(null, { status: 401 })
      }),
      http.post(urls.refresh, () =>
        HttpResponse.json(makeTokens({ accessToken: 'at-new', refreshToken: 'rt-new' })),
      ),
    )

    const { client } = makeClient()
    client.storage.setRefreshToken('rt-old')

    const data = await client.getStatus()
    expect(data.authenticated).toBe(true)
    expect(client.storage.getRefreshToken()).toBe('rt-new') // RT rotated
    expect(statusCalls).toBe(2) // initial 401 + single replay 200
  })

  it('replay_401_loop_guard_terminates', async () => {
    let refreshCalls = 0
    server.use(
      // Always 401 — even the replayed (retried) request must not loop.
      http.get(urls.status, () => new HttpResponse(null, { status: 401 })),
      http.post(urls.refresh, () => {
        refreshCalls += 1
        return HttpResponse.json(makeTokens({ refreshToken: 'rt-new' }))
      }),
    )

    const { client } = makeClient()
    client.storage.setRefreshToken('rt-old')

    await expect(client.getStatus()).rejects.toMatchObject({ kind: 'unauthorized' })
    expect(refreshCalls).toBe(1) // refreshed once, then the loop guard terminated
  })

  it('refresh_reuse_401_clears_session_emits_expired', async () => {
    server.use(
      http.get(urls.status, () => new HttpResponse(null, { status: 401 })),
      // Refresh itself 401s (reuse detected → family revoked server-side).
      http.post(urls.refresh, () => new HttpResponse(null, { status: 401 })),
    )

    const { client, events } = makeClient()
    client.storage.setRefreshToken('rt-old')

    await expect(client.getStatus()).rejects.toMatchObject({ kind: 'unauthorized' })
    expect(events.some((e) => e.type === 'session-expired')).toBe(true)
    expect(client.session.getSession().authenticated).toBe(false)
    // Refresh failed, so the stored RT was NOT rotated.
    expect(client.storage.getRefreshToken()).toBe('rt-old')
  })

  it('refresh_endpoint_not_bearer_injected', async () => {
    let refreshHeaders: Headers | null = null
    server.use(
      http.post(urls.login, () => HttpResponse.json(makeTokens({ accessToken: 'at-present' }))),
      status401Then200(),
      http.post(urls.refresh, ({ request }) => {
        refreshHeaders = request.headers
        return HttpResponse.json(makeTokens({ accessToken: 'at-2', refreshToken: 'rt-2' }))
      }),
    )

    const { client } = makeClient()
    await client.login({ email: 'a@b.c', password: 'pw' }) // puts 'at-present' in the holder

    await client.getStatus() // 401 -> refresh (must skip Bearer) -> replay 200

    expect(refreshHeaders).not.toBeNull()
    // The refresh request carries the refresh token in the body, never a Bearer AT.
    expect(refreshHeaders!.get('authorization')).toBeNull()
  })

  it('no_refresh_token_emits_session_expired', async () => {
    let refreshCalls = 0
    server.use(
      http.get(urls.status, () => new HttpResponse(null, { status: 401 })),
      http.post(urls.refresh, () => {
        refreshCalls += 1
        return HttpResponse.json(makeTokens())
      }),
    )

    const { client, events } = makeClient()
    // No refresh token stored.
    await expect(client.getStatus()).rejects.toMatchObject({ kind: 'unauthorized' })
    expect(events.some((e) => e.type === 'session-expired')).toBe(true)
    expect(refreshCalls).toBe(0) // not attempted without an RT
  })
})

describe('client-level locale → Accept-Language (US-EE-001 / DEC-email-enhance-007)', () => {
  function registerCapturing(seen: Array<string | null>) {
    return http.post(urls.register, ({ request }) => {
      seen.push(observedAcceptLanguage(request))
      return HttpResponse.json({ message: 'registered', verificationRequired: true })
    })
  }

  it('omitted_locale_adds_no_accept_language', async () => {
    // WHY: integrations that never opt in must see byte-identical requests —
    // the backend then falls back to English exactly as before this feature.
    const seen: Array<string | null> = []
    server.use(registerCapturing(seen))
    const { client } = makeClient()
    await client.register({ email: 'a@b.c', password: 'pw' })
    expect(seen).toEqual([null])
  })

  it('static_locale_injected_on_anonymous_request', async () => {
    // WHY: register / reset / email-OTP send happen before any token exists;
    // the language must ride along anyway or the email renders in English.
    const seen: Array<string | null> = []
    server.use(registerCapturing(seen))
    const { client } = makeClient({ locale: 'zh-CN' })
    await client.register({ email: 'a@b.c', password: 'pw' })
    expect(seen).toEqual(['zh-CN'])
  })

  it('getter_locale_updates_next_request', async () => {
    // WHY: a UI language switch must apply to the very next email-triggering
    // call — a snapshot taken at client creation would keep the old language.
    const seen: Array<string | null> = []
    server.use(registerCapturing(seen))
    let current: string | undefined = 'zh-CN'
    const { client } = makeClient({ locale: () => current })
    await client.register({ email: 'a@b.c', password: 'pw' })
    current = 'en'
    await client.register({ email: 'a@b.c', password: 'pw' })
    expect(seen).toEqual(['zh-CN', 'en'])
  })

  it('locale_injected_on_authenticated_request_too', async () => {
    let seen: string | null = 'unset'
    server.use(
      http.get(urls.status, ({ request }) => {
        seen = observedAcceptLanguage(request)
        return HttpResponse.json(makeStatus())
      }),
    )
    const { client } = makeClient({ locale: 'zh-CN' })
    client.tokens.setTokens({ accessToken: 'at-1', refreshToken: 'rt-1' })
    await client.getStatus()
    expect(seen).toBe('zh-CN')
  })

  it('request_level_accept_language_not_overridden', async () => {
    // WHY: a per-call locale is an explicit choice for that specific email;
    // the client-level default must not silently rewrite it.
    const seen: Array<string | null> = []
    server.use(registerCapturing(seen))
    const { client } = makeClient({ locale: 'en' })
    await client.register({ email: 'a@b.c', password: 'pw', locale: 'zh-CN' })
    expect(seen).toEqual(['zh-CN'])
  })

  it('blank_locale_values_add_no_header', async () => {
    // WHY: undefined (getter before UI init) and whitespace-only strings are
    // "no preference" — injecting an empty header would be a protocol error.
    const seen: Array<string | null> = []
    server.use(registerCapturing(seen))
    let current: string | undefined = undefined
    const { client } = makeClient({ locale: () => current })
    await client.register({ email: 'a@b.c', password: 'pw' })
    current = '   '
    await client.register({ email: 'a@b.c', password: 'pw' })
    expect(seen).toEqual([null, null])
  })

  it('throwing_locale_getter_degrades_to_header_free_request', async () => {
    // WHY: no optional config may fail the request itself — a broken getter
    // must keep the pre-locale invariant (requests work, header omitted) and
    // must not escape the HeraldError contract as a raw rejection.
    const seen: Array<string | null> = []
    server.use(registerCapturing(seen))
    const { client } = makeClient({
      locale: () => {
        throw new Error('i18n not initialized')
      },
    })
    await client.register({ email: 'a@b.c', password: 'pw' })
    expect(seen).toEqual([null])
  })

  it('non_string_getter_return_degrades_to_header_free_request', async () => {
    // WHY: JS integrators bypass the types — an async getter (Promise return)
    // is the natural mistake and must not crash every request inside the
    // interceptor.
    const seen: Array<string | null> = []
    server.use(registerCapturing(seen))
    const asyncGetter = (async () => 'zh-CN') as unknown as () => string | undefined
    const { client } = makeClient({ locale: asyncGetter })
    await client.register({ email: 'a@b.c', password: 'pw' })
    expect(seen).toEqual([null])
  })

  it('non_ascii_locale_adds_no_header', async () => {
    // WHY: header values are ByteStrings — a display name like '简体中文' would
    // throw TypeError inside Headers.set and brick the whole client; the
    // legacy no-header request (backend language fallback) is the safe shape.
    const seen: Array<string | null> = []
    server.use(registerCapturing(seen))
    const { client } = makeClient({ locale: '简体中文' })
    await client.register({ email: 'a@b.c', password: 'pw' })
    expect(seen).toEqual([null])
  })

  it('copy_paste_contaminants_are_stripped_not_sent', async () => {
    // WHY: zero-width characters and soft hyphens survive trim() and would be
    // sent byte-for-byte, silently breaking backend language matching; after
    // stripping, the caller's actual tag still applies.
    const seen: Array<string | null> = []
    server.use(registerCapturing(seen))
    const { client } = makeClient({ locale: '\u200Bzh\u00AD-CN' })
    await client.register({ email: 'a@b.c', password: 'pw' })
    expect(seen).toEqual(['zh-CN'])
  })

  it('overlong_locale_adds_no_header', async () => {
    // WHY: Accept-Language values over 128 bytes leave the CORS safelist and
    // flip cross-origin requests into preflights; a longer string is not a
    // meaningful single tag, so degrade to the legacy no-header form.
    const seen: Array<string | null> = []
    server.use(registerCapturing(seen))
    const { client } = makeClient({ locale: `zh-CN,${'en;q=0.888,'.repeat(12)}fr` })
    await client.register({ email: 'a@b.c', password: 'pw' })
    expect(seen).toEqual([null])
  })
})
