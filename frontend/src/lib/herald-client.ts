/**
 * Herald SDK binding — the own frontend as first-party consumer of
 * `herald-auth-web` (DEC-js-sdk-013). One client per realm (each realm's
 * refresh token persists under its own storage slot so coexisting realm
 * sessions never overwrite each other); the SDK owns the token family, while
 * the generated client reads tokens / delegates refresh through this bridge
 * (PKCE + switch-client stay in the app, DEC-js-sdk-008).
 */

import { createHeraldClient, type HeraldClient, type SessionEvent } from 'herald-auth-web'
import { getLocale } from '@/paraglide/runtime'
import { useAuthStore } from '@/stores/auth-store'
import { FIRST_PARTY_CLIENT_ID } from '@/lib/constants/auth-constants'

/**
 * localStorage key prefix for persisted refresh tokens — one slot per realm
 * (`herald.refreshToken:{realmId}`) so one realm's login never overwrites
 * another realm's session. The bare prefix is the legacy shared key, dropped
 * on client creation: a stale shared token is a live credential no UI flow
 * can log out.
 */
export const HERALD_REFRESH_TOKEN_STORAGE_PREFIX = 'herald.refreshToken'

/** The per-realm localStorage key the SDK persists the refresh token under. */
export function heraldRefreshTokenStorageKey(realmId: string): string {
  return `${HERALD_REFRESH_TOKEN_STORAGE_PREFIX}:${realmId}`
}

let baseUrlOverride: string | null = null
let active: { realmId: string; client: HeraldClient } | null = null

/**
 * In-flight first-party client switch (HTTP call + local `applyTokenSet`):
 * storage still holds the pre-rotation refresh token until applyTokenSet runs,
 * so a 401 recovery in that window would refresh with the superseded token →
 * family revocation + logout of the just-established session. Recovery awaits
 * `waitForTokenSwitch()`; the switch runs inside `runTokenSwitch`.
 */
let tokenSwitchInFlight: Promise<unknown> | null = null

/** Run a token-family switch as one critical section covering the HTTP switch AND the local applyTokenSet. */
export function runTokenSwitch<T>(switchOp: () => Promise<T>): Promise<T> {
  const gated = switchOp().finally(() => {
    if (tokenSwitchInFlight === gated) {
      tokenSwitchInFlight = null
    }
  })
  tokenSwitchInFlight = gated
  return gated
}

/** Wait for any in-flight switch to settle; never rejects — a failed switch is its caller's problem. */
export async function waitForTokenSwitch(): Promise<void> {
  if (tokenSwitchInFlight) {
    await tokenSwitchInFlight.catch(() => undefined)
  }
}

function handleSessionEvent(event: SessionEvent, client: HeraldClient): void {
  if (event.type === 'authenticated' && active?.client === client) {
    // US-I18N-004: converge account.locale to the UI language on login and
    // session restore (covers a login-page switch made while anonymous).
    // Lazy import: an eager api-generated import would bypass the tests' vi.mock.
    void import('@/lib/locale-sync')
      .then(({ syncAccountLocale }) => syncAccountLocale(getLocale()))
      .catch((error) => console.warn('[locale-sync] failed to sync account locale', error))
    return
  }
  if (event.type === 'session-expired' && active?.client === client) {
    // Clear the stale family so it is not retried; reset UI auth state.
    // Navigation stays with the route loaders.
    client.tokens.clear()
    useAuthStore.getState().logout()
  } else if (
    event.type === 'session-expired' &&
    (event.reason === 'family-revoked' || event.reason === 'client-app-disabled')
  ) {
    // A realm this tab has left: the family is server-side dead — purge its
    // per-realm slot, else returning retries a known-dead RT. 'refresh-failed'
    // (e.g. network blip) may still be valid, so it never purges.
    client.tokens.clear()
  }
  // 'authenticated' handles only the locale sync (above) — session hydration
  // stays with initializeAuth (login-success session is a placeholder);
  // 'logged-out' → logoutFlow owns reset + navigation.
}

/**
 * Ensure the SDK client exists for `realmId` (recreated on realm change; each
 * realm uses its own storage slot so token material never crosses realms). The
 * initial `clientId` applies at creation only; product flows rebind explicitly.
 */
export function ensureHeraldClient(
  realmId: string,
  clientId: string = FIRST_PARTY_CLIENT_ID
): HeraldClient {
  if (!active || active.realmId !== realmId) {
    const store = useAuthStore.getState()
    useAuthStore.setState({
      isAuthenticated: false,
      realmId,
      clientAppId: null,
      user: null,
      permissions: [],
      roles: [],
      refreshClientId: null,
      pkceState: store.pkceState?.realmId === realmId ? store.pkceState : null,
      // A pending switch belongs to the realm session being left behind.
      pendingSsoReauth: null,
    })
    // Drop the pre-per-realm shared key: nothing reads it and its token
    // family can no longer be revoked through the UI.
    window.localStorage.removeItem(HERALD_REFRESH_TOKEN_STORAGE_PREFIX)
    const client = createHeraldClient({
      baseUrl: baseUrlOverride ?? window.location.origin,
      realmId,
      clientId,
      // Getter, not a snapshot: the client survives a UI language switch —
      // the next SDK-triggered email picks up the new language.
      locale: () => getLocale(),
      storageKey: heraldRefreshTokenStorageKey(realmId),
      onSessionChange: (event) => handleSessionEvent(event, client),
    })
    active = { realmId, client }
  }
  return active.client
}

/** The current SDK client, or null before any realm was initialized. */
export function getActiveHeraldClient(): HeraldClient | null {
  return active?.client ?? null
}

/** Abort sentinel for results belonging to a realm session this tab has left; consumers match on name === 'AbortError' + message. */
export function realmSessionChangedError(): DOMException {
  return new DOMException('Realm session changed', 'AbortError')
}

/** Ignore results belonging to a realm that this tab has already left. */
export function assertActiveHeraldClient(client: HeraldClient): void {
  if (active?.client !== client) throw realmSessionChangedError()
}

/** Access token for the generated-client request interceptor. */
export function getHeraldAccessToken(): string | null {
  return active?.client.tokens.getAccessToken() ?? null
}

/**
 * Inject a token set obtained outside the SDK (PKCE exchange, switch-client,
 * direct-issue responses) and remember the bound client for redirect routing.
 */
export function applyTokenSet(
  tokens: {
    accessToken: string
    refreshToken: string
    clientId?: string
    realmId?: string
  },
  client: HeraldClient | null = getActiveHeraldClient()
): void {
  if (!client) {
    throw new Error('applyTokenSet called before the Herald client was initialized for a realm')
  }
  assertActiveHeraldClient(client)
  if (tokens.realmId && tokens.realmId !== active?.realmId) {
    throw realmSessionChangedError()
  }
  client.tokens.setTokens(tokens)
  if (tokens.clientId) {
    useAuthStore.getState().setRefreshClientId(tokens.clientId)
  }
}

/**
 * Rebind the SDK's request-body clientId and record the routing binding —
 * for flows whose tokens the SDK already applied itself (email-OTP verify).
 */
export function bindHeraldClientId(
  clientId: string,
  client: HeraldClient | null = getActiveHeraldClient()
): void {
  if (!client) {
    throw new Error(
      'bindHeraldClientId called before the Herald client was initialized for a realm'
    )
  }
  assertActiveHeraldClient(client)
  client.tokens.bindClientId(clientId)
  useAuthStore.getState().setRefreshClientId(clientId)
}

/** Test hook: point the SDK client at the MSW-intercepted origin. */
export function setHeraldBaseUrlOverride(url: string | null): void {
  baseUrlOverride = url
  active = null
}
