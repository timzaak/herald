/**
 * UI-language → account.locale sync wiring (US-I18N-004): the signup seed is
 * write-once, so without these wiring points a signed-in switch (or a login
 * after switching on the anonymous login page) would never change email language.
 */
import { describe, expect, it, beforeEach, afterEach, vi } from 'vitest'
import { http, HttpResponse } from 'msw'
import { server } from '@/test/mocks/server'
import { render, act } from '@testing-library/react'
import { setLocale } from '@/paraglide/runtime'
import { useAuthStore } from '@/stores/auth-store'
import { initBearerClient } from '@/lib/api-client'
import { ensureHeraldClient } from '@/lib/herald-client'
import { LocaleProvider, useLocale } from '@/components/shared/locale-provider'

initBearerClient()

let seenPuts: Array<{ locale: string | null; authorization: string | null }> = []

beforeEach(() => {
  seenPuts = []
  server.use(
    http.put('*/api/user/profile/locale', async ({ request }) => {
      const body = (await request.json().catch(() => null)) as { locale?: string } | null
      seenPuts.push({
        locale: body?.locale ?? null,
        authorization: request.headers.get('authorization'),
      })
      return HttpResponse.json({
        id: 'u-1',
        email: 'user@example.com',
        nickname: null,
        locale: body?.locale ?? null,
        status: 1,
      })
    })
  )
})

afterEach(async () => {
  await setLocale('en', { reload: false })
  localStorage.removeItem('herald-locale')
  useAuthStore.setState({ isAuthenticated: false, user: null })
})

function LocaleSwitchConsumer() {
  const { switchLocale } = useLocale()
  return <button data-testid="switch-zh-cn" onClick={() => switchLocale('zh-CN')} />
}

describe('UI-language → account.locale sync (US-I18N-004)', () => {
  it('switchLocale while anonymous does not sync — registration seeds the column instead', async () => {
    await setLocale('en', { reload: false })
    const result = render(
      <LocaleProvider>
        <LocaleSwitchConsumer />
      </LocaleProvider>
    )

    await act(async () => {
      result.getByTestId('switch-zh-cn').click()
    })

    expect(seenPuts).toEqual([])
  })

  it('switchLocale while authenticated fires the sync with the new locale', async () => {
    await setLocale('en', { reload: false })
    useAuthStore.setState({ isAuthenticated: true })
    const result = render(
      <LocaleProvider>
        <LocaleSwitchConsumer />
      </LocaleProvider>
    )

    await act(async () => {
      result.getByTestId('switch-zh-cn').click()
    })

    await vi.waitFor(() => {
      expect(seenPuts.map((put) => put.locale)).toEqual(['zh-CN'])
    })
  })

  it('the authenticated session event converges account.locale to the UI language', async () => {
    await setLocale('zh-CN', { reload: false })
    const herald = ensureHeraldClient('admin')
    herald.tokens.setTokens({ accessToken: 'at-admin', refreshToken: 'rt-admin' })
    server.use(
      http.get('*/api/auth/status', () =>
        HttpResponse.json({
          authenticated: true,
          clientAppId: 'ca-1',
          clientId: 'admin-web-console',
          credentialClass: 'first_party',
          permissions: [],
          realmId: 'admin',
          scopes: ['profile_write_locale'],
          userId: 'u-1',
        })
      )
    )

    try {
      await herald.getStatus()
      await vi.waitFor(() => {
        expect(seenPuts.map((put) => put.locale)).toEqual(['zh-CN'])
      })
      // The sync must ride the session's Bearer token — an anonymous-looking
      // PUT would 401 server-side and converge nothing.
      expect(seenPuts[0].authorization).toBe('Bearer at-admin')
    } finally {
      herald.tokens.clear()
    }
  })
})
