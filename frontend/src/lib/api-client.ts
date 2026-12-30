/**
 * Bearer API client wiring (design §4.4 / DEC-js-sdk-013): adapts the generated
 * @hey-api client to the SDK-owned token family — request interceptor injects
 * the Bearer token; a single 401 recovers via the SDK's single-flight refresh +
 * one replay; a 403 replays only when a client switch superseded the used token.
 * `initBearerClient()` is called from `main.tsx` before `createRouter`/render.
 */

import { client } from '@/lib/api-generated/client.gen'
import type { ResolvedRequestOptions } from '@/lib/api-generated/client/types.gen'
import type { HeraldClient } from 'herald-auth-web'
import { localeHeaderValue } from 'herald-auth-web'
import { getLocale } from '@/paraglide/runtime'
import {
  getActiveHeraldClient,
  getHeraldAccessToken,
  waitForTokenSwitch,
} from '@/lib/herald-client'

/** Interceptor argument types (fetch client → DOM Request/Response). */
type ReqOptions = ResolvedRequestOptions

/** Marker header so the response interceptor only retries each request once. */
const RETRY_HEADER = 'X-Herald-Refresh-Retried'
/** The path of the refresh endpoint, to avoid refreshing the refresh call. */
const REFRESH_PATH = '/api/auth/browser-token/refresh'
/** Its own 401s must not wait on the token-switch gate: the gate is held by the flow that issued this request — waiting would deadlock. */
const SWITCH_CLIENT_PATH = '/api/auth/browser-token/switch-client'
const requestClients = new WeakMap<Request, HeraldClient | null>()

/**
 * Run the refresh exactly once for concurrent 401s (the SDK transport provides
 * the single-flight promise). On failure the SDK emits `session-expired`
 * (bridged to token clear + store logout) and the 401 propagates.
 */
function refreshOnce(herald: HeraldClient): Promise<boolean> {
  if (getActiveHeraldClient() !== herald || !herald.storage.getRefreshToken()) {
    return Promise.resolve(false)
  }
  return herald.refresh().then(
    () => true,
    () => false
  )
}

/**
 * Replay after a successful refresh: the generated client rebuilds a fresh
 * `Request` per call (the old body stream is already consumed), so re-issue
 * through `client.request` with the same options.
 */
async function replayRequest(options: Record<string, unknown>): Promise<Response> {
  // `client.request` fully consumes + parses the body; the outer pipeline would
  // read the body a second time ("Body is unusable"), so reconstruct a fresh
  // Response from the already-parsed payload.
  const result = (await client.request(options as never)) as {
    response?: Response
    data?: unknown
    error?: unknown
  }
  if (!result.response) {
    // Network error path — synthesize a 401 so the caller surfaces re-login.
    return new Response(null, { status: 401 })
  }
  const status = result.response.status
  const headers = new Headers(result.response.headers)
  const payload = result.data !== undefined ? result.data : result.error
  // Binary payloads (e.g. PDF blobs) must pass through untouched:
  // JSON.stringify would reduce them to "{}" behind the original
  // content-type, silently corrupting the download.
  const body =
    payload instanceof Blob
      ? payload
      : payload !== undefined && payload !== null
        ? JSON.stringify(payload)
        : null
  return new Response(body, { status, headers })
}

/** Replay with the loop-guard marker so a 401 on the replay surfaces to the caller. */
async function replayMarkedRequest(options: ReqOptions, herald: HeraldClient): Promise<Response> {
  // Preserve the original per-request headers (a Headers instance — spreading
  // as a plain object would drop them) and add the loop-guard marker.
  const replayOptions: Record<string, unknown> = { ...options }
  const headers = new Headers(
    (replayOptions.headers as Headers | Record<string, string> | undefined) ?? undefined
  )
  headers.set(RETRY_HEADER, '1')
  const token = herald.tokens.getAccessToken()
  if (token) headers.set('Authorization', `Bearer ${token}`)
  replayOptions.headers = headers
  return replayRequest(replayOptions)
}

/**
 * Wait for any in-flight client switch, then report whether the request went
 * out with an access token since superseded — the ONLY rejection treated as
 * "the switch raced me"; a still-current token means the rejection was earned.
 */
async function usedSupersededAccessToken(request: Request): Promise<boolean> {
  await waitForTokenSwitch()
  if (requestClients.get(request) !== getActiveHeraldClient()) return false
  const accessToken = getHeraldAccessToken()
  const usedAuthorization = request.headers.get('Authorization')
  return Boolean(accessToken && usedAuthorization && usedAuthorization !== `Bearer ${accessToken}`)
}

/** Install the Bearer + 401 silent-refresh interceptors on the generated client (idempotent). */
export function initBearerClient(): void {
  client.interceptors.request.use((request: Request, options: ReqOptions) => {
    // Skip the refresh endpoint itself — it authenticates with the refresh
    // token in the body, not a Bearer access token.
    const url = options.url
    const herald = getActiveHeraldClient()
    requestClients.set(request, herald)
    if (url === REFRESH_PATH) {
      return request
    }
    // Per-request UI language for backend-rendered emails — anonymous signup
    // / email-code requests too; never override a pre-set header; getLocale
    // throws in storage-blocked docs → no header. Twin: sdk/web/src/transport.ts.
    let locale = ''
    try {
      locale = localeHeaderValue(getLocale()) ?? ''
    } catch {
      // No readable UI language → legacy header-free request.
    }
    const accessToken = getHeraldAccessToken()
    if (!accessToken && !locale) {
      return request
    }
    const injectLocale = Boolean(locale) && !request.headers.has('Accept-Language')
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
    const authenticatedRequest = new Request(request, { headers })
    requestClients.set(authenticatedRequest, herald)
    return authenticatedRequest
  })

  client.interceptors.response.use(
    async (response: Response, request: Request, options: ReqOptions) => {
      const herald = requestClients.get(request)
      // Recovery belongs to the identity that sent this request. A late 401
      // from another realm must never refresh or replay using the new realm.
      if (!herald || herald !== getActiveHeraldClient()) return response
      // Enterprise credentials and OTPs are single attempts. A rejection here
      // is unrelated to the browser session and must never replay the POST.
      if (
        request.method === 'POST' &&
        (options.url.startsWith('/api/auth/org-ldap/') ||
          options.url.startsWith('/api/auth/enterprise/pending/'))
      )
        return response
      // Admin-console endpoints reject a mid-switch token with 403. Replay only
      // when the token rotated mid-flight; a genuine permission 403 must pass
      // through (replaying loops; refreshing needlessly rotates the family).
      if (response.status === 403) {
        if (
          options.url !== SWITCH_CLIENT_PATH &&
          !request.headers.get(RETRY_HEADER) &&
          (await usedSupersededAccessToken(request))
        ) {
          return replayMarkedRequest(options, herald)
        }
        return response
      }
      if (response.status !== 401) {
        return response
      }
      const url = options.url
      if (url === REFRESH_PATH) {
        return response
      }
      const retried = request.headers.get(RETRY_HEADER)
      if (retried) {
        return response
      }

      // A client switch may be rotating the family under this request: wait for
      // it to settle, and replay directly when the access token rotated mid-flight
      // (refreshing with the superseded RT would revoke the family).
      if (url !== SWITCH_CLIENT_PATH && (await usedSupersededAccessToken(request))) {
        return replayMarkedRequest(options, herald)
      }

      const refreshed = await refreshOnce(herald)
      if (!refreshed || herald !== getActiveHeraldClient()) {
        return response
      }
      return replayMarkedRequest(options, herald)
    }
  )
}
