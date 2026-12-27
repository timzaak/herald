/**
 * US-EE-001 regression: paraglide's getLocale reads localStorage bare, which
 * throws SecurityError in storage-blocked documents (sandboxed iframes). The
 * interceptor must degrade to a header-free request, never fail the channel.
 */
import { describe, expect, it, vi } from 'vitest'
import { http, HttpResponse } from 'msw'

vi.mock('@/paraglide/runtime', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/paraglide/runtime')>()
  return {
    ...actual,
    getLocale: () => {
      throw new DOMException('Access is denied for this document.', 'SecurityError')
    },
  }
})

import { server } from '@/test/mocks/server'
import { initBearerClient } from '@/lib/api-client'
import { getProfile } from '@/lib/api-generated'

initBearerClient()

describe('api-client locale-resolution failure degrades to legacy request', () => {
  it('throwing_locale_resolution_sends_header_free_request', async () => {
    let seenAcceptLanguage: string | null = 'unset'
    let seenAuthorization: string | null = 'unset'
    server.use(
      http.get('*/api/user/profile', ({ request }) => {
        // msw 3 normalizes requests browser-style, adding the synthetic
        // default `accept-language: *` when the sender set none; map it back
        // to null so "header-free request" stays observable.
        const acceptLanguage = request.headers.get('accept-language')
        seenAcceptLanguage = acceptLanguage === '*' ? null : acceptLanguage
        seenAuthorization = request.headers.get('authorization')
        return HttpResponse.json({
          id: 'u-1',
          email: 'user@example.com',
          nickname: null,
          status: 1,
        })
      })
    )

    await getProfile()

    expect(seenAcceptLanguage).toBeNull()
    expect(seenAuthorization).toBeNull()
  })
})
