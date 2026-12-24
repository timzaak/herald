/**
 * Transport layer (DEC-js-sdk-007): wraps a generated fetch client with the
 * Bearer access/refresh token model — request interceptor injects the Bearer
 * token; response interceptor runs a single-flight refresh on a single 401 and
 * replays the request exactly once (loop-guarded with `X-Herald-Refresh-Retried`).
 */

import { createClient } from './generated/client/client.gen'
import type { Client, ResolvedRequestOptions } from './generated/client/types.gen'
import { refresh } from './generated/sdk.gen'
import type { BrowserTokenResponse } from './generated/types.gen'
import { toHeraldError } from './errors'
import type { LocaleSetting } from './config'
import type { AccessTokenHolder, SessionStore } from './session'
import type { TokenStorage } from './storage'

/** Marker header so the response interceptor only retries each request once. */
const RETRY_HEADER = 'X-Herald-Refresh-Retried'
/** Path of the refresh endpoint — never Bearer-injected, never auto-refreshed. */
const REFRESH_PATH = '/api/auth/browser-token/refresh'

export interface TransportDeps {
  baseUrl: string
  accessTokenHolder: AccessTokenHolder
  storage: TokenStorage
  session: SessionStore
  /** Optional preferred language (static or getter) → `Accept-Language`. */
  locale?: LocaleSetting
}

export interface Transport {
  /** The per-instance generated client; pass to generated ops as `{ client }`. */
  readonly client: Client
  /**
   * Single-flight refresh core shared by the 401 interceptor and `auth.refresh()`:
   * resolves the rotated token set, or `null` when refresh failed (emits `session-expired`).
   */
  readonly refreshTokens: () => Promise<BrowserTokenResponse | null>
}

/** In-flight refresh promise keyed on the client instance (single-flight). */
type RefreshSlot = { __heraldRefresh?: Promise<BrowserTokenResponse | null> | null }

/** Cross-tab lock key prefix: keyed on the shared storage slot. */
const REFRESH_LOCK_PREFIX = 'herald-refresh:'

// Cross-tab refresh lock: tabs sharing one storage slot hold the same rotating
// refresh token; unsynchronized refreshes are reuse-detection bait (backend
// revokes the whole token family).
async function withCrossTabRefreshLock(
  deps: TransportDeps,
  attempt: () => Promise<BrowserTokenResponse | null>,
): Promise<BrowserTokenResponse | null> {
  const scopeKey = deps.storage.scopeKey
  if (scopeKey && typeof navigator !== 'undefined' && navigator.locks) {
    return navigator.locks.request(`${REFRESH_LOCK_PREFIX}${scopeKey}`, attempt)
  }
  return attempt()
}

/**
 * Refresh exactly once for concurrent callers sharing this client instance.
 * No stored token ⇒ `null` without an HTTP call (emits `session-expired`);
 * failure ⇒ clears session + emits, then `null`; success ⇒ rotated token set.
 */
function refreshTokens(client: Client, deps: TransportDeps): Promise<BrowserTokenResponse | null> {
  const rt = deps.storage.getRefreshToken()
  if (!rt) {
    deps.session.emit({ type: 'session-expired', reason: 'refresh-failed' })
    return Promise.resolve(null)
  }

  const inFlight = (client as unknown as RefreshSlot).__heraldRefresh
  if (inFlight) return inFlight

  const promise = (async () => {
    try {
      return await withCrossTabRefreshLock(deps, async () => {
        // Re-read inside the lock: rotate the CURRENT stored token — replaying
        // the pre-wait read is exactly the reuse the backend revokes families for.
        const current = deps.storage.getRefreshToken()
        if (!current) {
          deps.session.emit({ type: 'session-expired', reason: 'refresh-failed' })
          return null
        }
        const { data, error } = await refresh({ client, body: { refreshToken: current } })
        if (error || !data) {
          // 401 reuse-detected / expired / family revoked → clean re-login required.
          deps.session.emit({ type: 'session-expired', reason: 'family-revoked' })
          return null
        }
        deps.accessTokenHolder.set(data.accessToken)
        deps.storage.setRefreshToken(data.refreshToken)
        return data
      })
    } catch {
      deps.session.emit({ type: 'session-expired', reason: 'refresh-failed' })
      return null
    } finally {
      ;(client as unknown as RefreshSlot).__heraldRefresh = null
    }
  })()

  ;(client as unknown as RefreshSlot).__heraldRefresh = promise
  return promise
}

/**
 * Replay the original request after a successful refresh. We cannot return
 * `result.response` directly (the outer pipeline would read its body a second
 * time), so reconstruct a fresh `Response` from the parsed payload.
 */
async function replayRequest(client: Client, options: Record<string, unknown>): Promise<Response> {
  const result = (await client.request(options as never)) as {
    response?: Response
    data?: unknown
    error?: unknown
  }
  if (!result.response) {
    return new Response(null, { status: 401 })
  }
  const headers = new Headers(result.response.headers)
  const payload = result.data !== undefined ? result.data : result.error
  const body = payload !== undefined && payload !== null ? JSON.stringify(payload) : null
  return new Response(body, { status: result.response.status, headers })
}

/** Characters legal and meaningful in an `Accept-Language` value (ASCII langtags, q-weights). */
const LOCALE_VALUE_UNSAFE = /[^a-z0-9\-.,;=* ]/gi

/**
 * Normalize a caller-supplied locale to a safe `Accept-Language` value, or
 * `undefined` when unusable: header values are ByteStrings (`Headers.set`
 * throws on chars > 0xFF / controls) — degrade to the legacy header-free
 * request instead of failing; strip (not reject) so zero-width contaminants
 * don't silently break backend matching; cap at 128 bytes to stay inside the
 * CORS safelist (over-long values flip cross-origin requests into preflights).
 */
export function localeHeaderValue(locale: unknown): string | undefined {
  if (typeof locale !== 'string') {
    return undefined
  }
  const safe = locale.replace(LOCALE_VALUE_UNSAFE, '').trim()
  return safe !== '' && safe.length <= 128 ? safe : undefined
}

/** Create a per-instance generated client with the Bearer + silent-refresh interceptors. */
export function createTransport(deps: TransportDeps): Transport {
  const client = createClient({ baseUrl: deps.baseUrl })

  client.interceptors.request.use((request: Request, options: ResolvedRequestOptions) => {
    // The refresh endpoint authenticates with the refresh token in the body.
    if (options.url === REFRESH_PATH) {
      return request
    }
    // Per-request UI language for backend-rendered emails; anonymous register /
    // reset / email-OTP send carry it too; never override a pre-set header; a
    // throwing getter means no preference. Twin: frontend/src/lib/api-client.ts.
    let configured: unknown
    try {
      configured = typeof deps.locale === 'function' ? deps.locale() : deps.locale
    } catch {
      configured = undefined
    }
    const locale = localeHeaderValue(configured) ?? ''
    const accessToken = deps.accessTokenHolder.get()
    if (!accessToken && !locale) {
      return request
    }
    // Rebuild the Request only when a header would actually change; the
    // legacy path (no locale, anonymous) keeps its zero-allocation early return.
    const injectLocale = locale !== '' && !request.headers.has('Accept-Language')
    const injectAuth = Boolean(accessToken) && !request.headers.has('Authorization')
    if (!injectLocale && !injectAuth) {
      return request
    }
    const headers = new Headers(request.headers)
    if (injectLocale) {
      headers.set('Accept-Language', locale)
    }
    if (injectAuth) {
      headers.set('Authorization', `Bearer ${accessToken}`)
    }
    return new Request(request, { headers })
  })

  client.interceptors.response.use(
    async (response: Response, request: Request, options: ResolvedRequestOptions) => {
      if (response.status !== 401) {
        return response
      }
      if (options.url === REFRESH_PATH) {
        return response
      }
      if (request.headers.get(RETRY_HEADER)) {
        return response
      }

      const refreshed = (await refreshTokens(client, deps)) !== null
      if (!refreshed) {
        return response
      }

      // Mark the replay so a subsequent 401 is not refreshed again (loop guard).
      const replayOptions: Record<string, unknown> = { ...options }
      const headers = new Headers(
        (replayOptions.headers as Headers | Record<string, string> | undefined) ?? undefined,
      )
      headers.set(RETRY_HEADER, '1')
      replayOptions.headers = headers
      return replayRequest(client, replayOptions)
    },
  )

  return { client, refreshTokens: () => refreshTokens(client, deps) }
}

/**
 * Resolve a generated op result envelope to its `data`, or throw a `HeraldError`.
 * The generated client never throws by default — errors arrive as `{ error, response }`.
 */
export async function resolveOp<T>(
  promise: Promise<{ data?: T; error?: unknown; response?: Response }>,
): Promise<T> {
  const { data, error, response } = await promise
  if (data === undefined) {
    throw toHeraldError(error, response)
  }
  return data
}
