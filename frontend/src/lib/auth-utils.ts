/**
 * FirstParty login = OAuth Authorization Code + PKCE: seed state via `/authorize`
 * → login with OAuth params → exchange the code on `redirectTo` (AT in memory,
 * RT in store). 2FA detours carry the pending PKCE state through.
 */

import type {
  LoginRequestPayload,
  LoginResponse,
  VerifyTotpResponse,
  PasskeyVerifyResponse,
  OneTapDirectResponse,
  SignupResponse,
} from '@/lib/api-generated'
import {
  fetchAuthData,
  ClientSwitchError,
  performLogin,
  performLogout,
  performPkceTokenExchange,
  switchFirstPartyClient,
} from '@/lib/auth-service'
import { useAuthStore, clearAuthStorage } from '@/stores/auth-store'
import type { HeraldClient } from 'herald-auth-web'
import {
  applyTokenSet,
  bindHeraldClientId,
  ensureHeraldClient,
  getActiveHeraldClient,
  runTokenSwitch,
  assertActiveHeraldClient,
  realmSessionChangedError,
} from '@/lib/herald-client'
import {
  ADMIN_WEB_CONSOLE_CLIENT_ID,
  USER_ACCOUNT_CENTER_CLIENT_ID,
  type FirstPartyClientId,
  hasAdminPermission,
  firstPermittedManagePath,
  PERMISSION,
  DEFAULT_USER_REDIRECT,
  DEFAULT_ADMIN_REDIRECT,
  getSafeRedirectPath,
  AUTH_STORAGE_KEY,
  FIRST_PARTY_CALLBACK_PATH,
} from '@/lib/constants/auth-constants'
import { realmPath, resolvedRealmFromPath } from '@/lib/realm-routing'
import { getErrorMessage, resolveApiError } from '@/lib/error-utils'
import { m } from '@/paraglide/messages'
import { generatePkcePair, generateStateToken, extractAuthorizationCode } from '@/lib/pkce-utils'
import { FIRST_PARTY_CLIENT_ID } from '@/lib/constants/auth-constants'

// Re-exported for existing call sites; canonical value in auth-constants.
export { FIRST_PARTY_CLIENT_ID }

// Match OAUTH_STATE_TTL_SECONDS in backend/domain/src/security_constants.rs.
const FIRST_PARTY_PKCE_TTL_MS = 5 * 60 * 1000

export interface LoginFlowResult {
  response: LoginResponse
  redirectPath: string
}

function redirectPathForPermissions(permissions: string[]): string {
  // /manage needs dashboard.view: route section-scoped admins (e.g.
  // billing-only) to the first manage section they can open instead.
  const canAccessAdminDashboard = permissions.some(
    (permission) => permission.replace(':', '.') === PERMISSION.DASHBOARD_VIEW
  )
  if (canAccessAdminDashboard) return DEFAULT_ADMIN_REDIRECT
  return firstPermittedManagePath(permissions) ?? DEFAULT_USER_REDIRECT
}

/** True when the response flags (re-)consent; the backend may send either casing. Shared by every login path. */
export function isConsentRequired(response: {
  consentRequired?: boolean | null
  consent_required?: boolean | null
}): boolean {
  return (
    !!response.consentRequired ||
    !!(response as { consent_required?: boolean | null }).consent_required
  )
}

/**
 * Map an LDAP login failure to a user-facing message: 503/429 use dedicated
 * localized keys (the backend 503 body is a generic English sentence); other
 * failures surface the backend message verbatim (anti-enumeration copy).
 */
export function resolveLdapLoginError(error: unknown): string {
  const status = resolveApiError(error).status
  if (status === 503) return m['auth.ldap.unavailable']()
  if (status === 429) return m['auth.ldap.rate_limited']()
  return getErrorMessage(error)
}

// Map an SMS-OTP failure to user-facing copy: 403 client-disabled and 429 get
// dedicated localized keys (plus 502 on send — its body is a generic English
// sentence); other failures surface the backend message verbatim.
export function resolveSmsOtpError(error: unknown, step: 'send' | 'verify'): string {
  const resolved = resolveApiError(error)
  if (resolved.status === 403 && resolved.code === 'phone_login_disabled_for_client')
    return m['auth.phone_otp.disabled_for_client']()
  if (resolved.status === 429) return m['auth.phone_otp.rate_limited']()
  if (step === 'send' && resolved.status === 502) return m['auth.phone_otp.send_failed']()
  return getErrorMessage(error)
}

// Ticket-class sso-reauth failure (401/409 — the single-use ticket expired or
// was consumed) gets the expiry copy; other failures return `null` so the
// caller applies its own fallback.
export function resolveReauthTicketError(error: unknown): string | null {
  const resolved = resolveApiError(error)
  if (resolved.status === 401 || resolved.status === 409) return m['reauth.expired']()
  return null
}

/** Realm whose auth data is initialized this session: survives in-app navigation, resets on full reload. */
let initializedRealm: string | null = null
let initializedClientId: string | null = null

function currentRealmClient(realmId: string) {
  const herald = getActiveHeraldClient()
  if (!herald || useAuthStore.getState().realmId !== realmId) {
    throw realmSessionChangedError()
  }
  return herald
}

type AuthStoreSnapshot = ReturnType<typeof useAuthStore.getState>

/** Reset the UI session to anonymous, keeping the tab bound to `realmId` (field set differs from `logout()` on purpose). */
function resetUiSession(store: AuthStoreSnapshot, realmId: string): void {
  store.setAuthStatus(false, realmId)
  store.setUserPermissions([], [])
  store.setUserProfile(null)
  store.setRefreshClientId(null)
}

/** Shared catch arm: abort when the realm session changed mid-flight; otherwise tear down the partial session before propagating. */
function failLoginCompletion(
  herald: HeraldClient,
  store: AuthStoreSnapshot,
  error: unknown
): never {
  assertActiveHeraldClient(herald)
  store.logout()
  throw error
}

/** Must exactly equal `{origin}/callback` to pass backend `validate_first_party_redirect`. */
function firstPartyRedirectUri(): string {
  const origin = typeof window !== 'undefined' ? window.location.origin : 'http://localhost'
  return `${origin}${FIRST_PARTY_CALLBACK_PATH}`
}

/**
 * Bootstrap FirstParty PKCE: verifier/challenge + state persisted in the store
 * and seeded via `/authorize`. Idempotent within a flow (a re-submit after
 * consent reuses the verifier). Returns `null` when PKCE cannot be established;
 * the caller then falls back to a non-PKCE direct login.
 */
export async function beginFirstPartyPkceFlow(
  realmId: string,
  clientId: string = FIRST_PARTY_CLIENT_ID
): Promise<{
  oauthClientId: string
  redirectUri: string
  state: string
} | null> {
  const herald = ensureHeraldClient(realmId, clientId)
  // getPkceState drops expired flows, so this matches only a live transaction.
  const existing = useAuthStore.getState().getPkceState()
  if (existing?.realmId === realmId && existing.clientId === clientId) {
    return {
      oauthClientId: existing.clientId,
      redirectUri: existing.redirectUri,
      state: existing.state,
    }
  }

  const { codeVerifier, codeChallenge } = await generatePkcePair()
  const state = generateStateToken()
  const redirectUri = firstPartyRedirectUri()

  // Seed the backend OAuth state (Redis `oauth:state:{state}`); the 302 body
  // is ignored — we are already on the login page.
  try {
    const { oauthAuthorize } = await import('@/lib/api-generated')
    const result = await oauthAuthorize({
      path: { realmId },
      query: {
        client_id: clientId,
        redirect_uri: redirectUri,
        state,
        response_type: 'code',
        code_challenge: codeChallenge,
        code_challenge_method: 'S256',
      },
    })
    // A 302 is the success path here; treat a hard error as PKCE-unavailable.
    if (result.error) {
      return null
    }
  } catch {
    return null
  }

  // Stamp the TTL only after /authorize accepted — the backend TTL starts
  // there; stamping earlier drops the flow while the server still has it live.
  const expiresAt = Date.now() + FIRST_PARTY_PKCE_TTL_MS
  assertActiveHeraldClient(herald)
  useAuthStore.getState().setPkceState({
    realmId,
    expiresAt,
    codeVerifier,
    clientId,
    redirectUri,
    state,
  })

  return { oauthClientId: clientId, redirectUri, state }
}

/**
 * Complete the PKCE exchange for a `redirectTo` of the form
 * `{redirect_uri}?code=...&state=...` (AT in memory, RT in store; hydration
 * stays with the caller). Returns `false` — the caller keeps treating the
 * redirect as external — when there is no PKCE state, no code, or a
 * state mismatch (CSRF).
 */
export async function tryCompletePkceExchange(
  realmId: string,
  redirectTo: string | null | undefined
): Promise<boolean> {
  const herald = currentRealmClient(realmId)
  if (!redirectTo) return false
  const pkce = useAuthStore.getState().getPkceState()
  if (!pkce || pkce.realmId !== realmId) {
    // Our first-party callback can only complete via the pending PKCE flow;
    // without it the code is unexchangeable — fail loudly rather than handing
    // back a URL that lands on a dead page (/callback is not a route).
    if (extractAuthorizationCode(redirectTo) && redirectTo.startsWith(firstPartyRedirectUri())) {
      useAuthStore.getState().setPkceState(null)
      throw new Error('PKCE token exchange failed; please sign in again.')
    }
    return false
  }
  const parsed = extractAuthorizationCode(redirectTo)
  if (!parsed) return false
  // CSRF guard (RFC 6749 §10.12): returned state MUST equal what we sent to /authorize.
  if (parsed.state !== pkce.state) {
    useAuthStore.getState().setPkceState(null)
    return false
  }
  try {
    const tokenSet = await performPkceTokenExchange(realmId, {
      code: parsed.code,
      codeVerifier: pkce.codeVerifier,
      redirectUri: pkce.redirectUri,
      clientId: pkce.clientId,
    })
    applyTokenSet(
      {
        accessToken: tokenSet.accessToken,
        refreshToken: tokenSet.refreshToken,
        clientId: pkce.clientId,
      },
      herald
    )
    useAuthStore.getState().setPkceState(null)
    return true
  } catch {
    assertActiveHeraldClient(herald)
    // Exchange failed (bad verifier / expired code) — force a clean re-login.
    useAuthStore.getState().logout()
    useAuthStore.getState().setPkceState(null)
    throw new Error('PKCE token exchange failed; please sign in again.')
  }
}

/**
 * Restore the session from a persisted refresh token when present (refresh-first
 * so the post-reload status call is authenticated), then fetch auth data and
 * populate the store on first call per realm; later calls reuse the store state.
 *
 * @param targetClientId Required product; null restores the existing binding on public pages
 */
export async function initializeAuth(
  realmId: string,
  targetClientId: FirstPartyClientId | null = USER_ACCOUNT_CENTER_CLIENT_ID,
  forceRefresh: boolean = false
): Promise<{
  authenticated: boolean
  redirectPath: string
  clientId: string | null
  /** Set when the target product's phone policy demands SSO re-auth (US-SP-008); the source session stays hydrated. */
  reauthRequiredForClientId?: FirstPartyClientId
}> {
  const store = useAuthStore.getState()

  if (
    initializedRealm === realmId &&
    store.realmId === realmId &&
    store.isAuthenticated &&
    getActiveHeraldClient()?.tokens.getAccessToken() &&
    (targetClientId === null || initializedClientId === targetClientId) &&
    !forceRefresh
  ) {
    const redirectPath =
      store.refreshClientId === ADMIN_WEB_CONSOLE_CLIENT_ID && hasAdminPermission(store.permissions)
        ? DEFAULT_ADMIN_REDIRECT
        : DEFAULT_USER_REDIRECT
    return {
      authenticated: store.isAuthenticated,
      redirectPath,
      clientId: initializedClientId,
    }
  }

  store.setIsLoading(true)

  // The SDK client owns the token family from here (DEC-js-sdk-013): storage
  // holds the refresh token, in-memory holder the access token.
  const herald = ensureHeraldClient(realmId, targetClientId ?? FIRST_PARTY_CLIENT_ID)
  window.localStorage.removeItem(AUTH_STORAGE_KEY)

  try {
    if (!herald.storage.getRefreshToken() && !herald.tokens.getAccessToken()) {
      resetUiSession(store, realmId)
      return { authenticated: false, redirectPath: DEFAULT_USER_REDIRECT, clientId: null }
    }
    // Persisted RT without an in-memory AT (normal after reload): refresh
    // before status so the session restores instead of appearing logged out.
    if (herald.storage.getRefreshToken() && !herald.tokens.getAccessToken()) {
      try {
        await herald.refresh()
      } catch {
        assertActiveHeraldClient(herald)
        // Refresh failed → force full re-login. (The SDK's session-expired
        // event is bridged to a token clear + store logout.)
        store.logout()
        initializedRealm = null
        initializedClientId = null
        return {
          authenticated: false,
          redirectPath: DEFAULT_USER_REDIRECT,
          clientId: null,
        }
      }
    }

    let { authStatus, userPermissions, userProfile } = await fetchAuthData(herald, realmId)
    let reauthRequiredForClientId: FirstPartyClientId | undefined

    if (authStatus.authenticated && targetClientId && authStatus.clientId !== targetClientId) {
      try {
        // The switch rotates the token family while in-flight queries still use
        // the old AT; run as one critical section so 401 recovery waits for the
        // new tokens instead of refreshing with the superseded RT (revocation).
        await runTokenSwitch(async () => {
          const tokenSet = await switchFirstPartyClient(targetClientId, herald)
          applyTokenSet(
            {
              accessToken: tokenSet.accessToken,
              refreshToken: tokenSet.refreshToken,
              clientId: tokenSet.clientId,
            },
            herald
          )
        })
        ;({ authStatus, userPermissions, userProfile } = await fetchAuthData(herald, realmId))
      } catch (error) {
        // SSO policy interception (US-SP-008): the auth method fails the target
        // app's phone policy; the switch failed before any rotation, so keep
        // the intact source family and report the pending target for the dialog.
        if (
          error instanceof ClientSwitchError &&
          error.status === 403 &&
          error.code === 'reauth_required'
        ) {
          reauthRequiredForClientId = targetClientId
        } else if (
          // A denied admin switch is an authorization outcome, not a logout:
          // keep the source product session.
          targetClientId !== ADMIN_WEB_CONSOLE_CLIENT_ID ||
          !(error instanceof ClientSwitchError) ||
          error.status !== 403
        ) {
          throw error
        }
      }
    }

    assertActiveHeraldClient(herald)
    store.setRefreshClientId(authStatus.clientId || null)
    if (authStatus.clientId) herald.tokens.bindClientId(authStatus.clientId)
    store.setAuthStatus(
      authStatus.authenticated,
      authStatus.realmId || realmId,
      authStatus.clientAppId
    )
    store.setUserPermissions(userPermissions.permissions, userPermissions.roles)
    store.setUserProfile(userProfile)

    initializedRealm = realmId
    initializedClientId = authStatus.clientId

    const redirectPath =
      authStatus.clientId === ADMIN_WEB_CONSOLE_CLIENT_ID &&
      hasAdminPermission(userPermissions.permissions)
        ? DEFAULT_ADMIN_REDIRECT
        : DEFAULT_USER_REDIRECT

    return {
      authenticated: authStatus.authenticated,
      redirectPath,
      clientId: authStatus.clientId,
      ...(reauthRequiredForClientId ? { reauthRequiredForClientId } : {}),
    }
  } catch {
    assertActiveHeraldClient(herald)
    // Its storage is the source of truth for an established token family.
    if (herald.storage.getRefreshToken()) {
      // Status/switch failures can be transient: clear stale UI auth data but
      // keep the token family for a retry or refresh-first restore.
      store.setAuthStatus(false)
      store.setUserPermissions([], [])
      store.setUserProfile(null)
    } else {
      resetUiSession(store, realmId)
    }
    initializedRealm = null
    initializedClientId = null
    return {
      authenticated: false,
      redirectPath: DEFAULT_USER_REDIRECT,
      clientId: null,
    }
  } finally {
    if (getActiveHeraldClient() === herald) store.setIsLoading(false)
  }
}

/** Fetch status/profile/permissions for an authenticated session, hydrate the store, and mark the realm initialized. */
async function hydrateAuthenticatedSession(
  store: ReturnType<typeof useAuthStore.getState>,
  realmId: string
): Promise<Awaited<ReturnType<typeof fetchAuthData>>> {
  const herald = currentRealmClient(realmId)
  const fetched = await fetchAuthData(herald, realmId)
  assertActiveHeraldClient(herald)
  store.setRefreshClientId(fetched.authStatus.clientId || null)
  if (fetched.authStatus.clientId) herald.tokens.bindClientId(fetched.authStatus.clientId)
  store.setAuthStatus(fetched.authStatus.authenticated, fetched.authStatus.realmId || realmId)
  store.setUserPermissions(fetched.userPermissions.permissions, fetched.userPermissions.roles)
  store.setUserProfile(fetched.userProfile)
  initializedRealm = realmId
  initializedClientId = fetched.authStatus.clientId
  return fetched
}

// The switch applied and persisted but the post-switch hydration failed
// transiently: the session is valid and re-running the switch is rejected
// (`target client is already active`) — navigate and let the target retry.
export class ClientSwitchHydrationError extends Error {
  constructor(cause: unknown) {
    super('Client switch completed but session hydration failed; retry the navigation.')
    this.name = 'ClientSwitchHydrationError'
    this.cause = cause
  }
}

// Complete a switch intercepted by the SSO phone-policy gate (US-SP-008):
// re-run it with the one-time `sso_reauth` ticket inside the token-switch
// critical section, then hydrate. On failure the caller keeps the source
// session; post-switch failures throw ClientSwitchHydrationError.
export async function completeFirstPartyClientSwitchWithReauth(
  realmId: string,
  targetClientId: FirstPartyClientId,
  reauthToken: string
): Promise<void> {
  const herald = ensureHeraldClient(realmId, targetClientId)
  const store = useAuthStore.getState()
  await runTokenSwitch(async () => {
    const tokenSet = await switchFirstPartyClient(targetClientId, herald, reauthToken)
    applyTokenSet(
      {
        accessToken: tokenSet.accessToken,
        refreshToken: tokenSet.refreshToken,
        clientId: tokenSet.clientId,
      },
      herald
    )
  })
  try {
    await hydrateAuthenticatedSession(store, realmId)
  } catch (err) {
    throw new ClientSwitchHydrationError(err)
  }
}

/** First-factor performer contract: password uses the default `performLogin`, LDAP injects `performLdapLogin`; PKCE/consent/hydration are shared. */
export type LoginPerformer = (
  realmId: string,
  credentials: LoginRequestPayload
) => Promise<LoginResponse>

/**
 * Full login process. FirstParty path: bootstrap PKCE, attach the OAuth params,
 * and on a `redirectTo` response complete the PKCE token exchange instead of
 * relying on a cookie session; fall back to a direct login when PKCE could not
 * be bootstrapped.
 *
 * @param options.performer First-factor performer (default `performLogin`; LDAP passes `performLdapLogin`)
 * @throws Error if login fails or requires TOTP
 */
export async function loginFlow(
  realmId: string,
  credentials: LoginRequestPayload,
  options?: { performer?: LoginPerformer }
): Promise<LoginFlowResult> {
  const herald = ensureHeraldClient(realmId, credentials.clientId)
  const store = useAuthStore.getState()
  // True once the Bearer family is issued + persisted. Guards the catch: a
  // failure AFTER this (e.g. transient 401 fetching auth data) must NOT destroy
  // the persisted RT, or a full-page nav to a protected route bounces to login.
  let tokensEstablished = false

  try {
    // Attach FirstParty PKCE params unless the caller supplied an explicit OAuth context.
    let loginCredentials = credentials
    if (!credentials.oauthClientId) {
      const pkceParams = await beginFirstPartyPkceFlow(realmId, credentials.clientId)
      if (pkceParams) {
        loginCredentials = {
          ...credentials,
          oauthClientId: pkceParams.oauthClientId,
          redirectUri: pkceParams.redirectUri,
          state: pkceParams.state,
        }
      }
    }

    const loginResponse = await (options?.performer ?? performLogin)(realmId, loginCredentials)
    assertActiveHeraldClient(herald)
    if (loginResponse.realmId && loginResponse.realmId !== realmId) {
      throw new Error('Login response does not match the route realm')
    }

    if (loginResponse.requiresTotp) {
      // 2FA detour: keep the PKCE state for the post-TOTP exchange.
      return { response: loginResponse, redirectPath: DEFAULT_USER_REDIRECT }
    }

    if (isConsentRequired(loginResponse)) {
      return { response: loginResponse, redirectPath: DEFAULT_USER_REDIRECT }
    }

    // PKCE path: complete the exchange and store the token set instead of navigating.
    if (loginResponse.redirectTo) {
      const exchanged = await tryCompletePkceExchange(realmId, loginResponse.redirectTo)
      if (exchanged) {
        tokensEstablished = true
        const userRealmId = loginResponse.realmId || realmId
        store.login(userRealmId)
        const { userPermissions } = await hydrateAuthenticatedSession(store, userRealmId)
        const redirectPath = redirectPathForPermissions(userPermissions.permissions)
        // Null redirectTo so the caller uses its post-login redirect instead of navigating to /callback.
        return {
          response: { ...loginResponse, redirectTo: null },
          redirectPath,
        }
      }
      // Exchange not applicable (no active flow / no code) → preserve redirectTo for external navigation.
      return { response: loginResponse, redirectPath: DEFAULT_USER_REDIRECT }
    }

    const userRealmId = loginResponse.realmId || realmId
    store.login(userRealmId)

    const { userPermissions } = await hydrateAuthenticatedSession(store, userRealmId)
    const redirectPath = redirectPathForPermissions(userPermissions.permissions)

    return { response: loginResponse, redirectPath }
  } catch (error) {
    assertActiveHeraldClient(herald)
    // Tear down only when no Bearer family was established (bad credentials,
    // exchange failure). If the exchange succeeded, a transient failure must
    // not destroy the persisted RT — a full-page navigation can still restore
    // the session via refresh-first.
    if (!tokensEstablished) {
      store.logout()
    }
    throw error
  }
}

/**
 * Complete a browser-level FirstParty PKCE callback (social login redirected
 * the top-level nav to /callback): recover the pending PKCE transaction,
 * exchange the code, hydrate the session, and return the redirect path.
 * Throws when no flow is pending or the exchange fails.
 */
export async function completeFirstPartyPkceCallback(): Promise<string> {
  const pkce = useAuthStore.getState().getPkceState()
  if (!pkce) {
    throw new Error('PKCE token exchange failed; please sign in again.')
  }
  const realmId = pkce.realmId
  ensureHeraldClient(realmId, pkce.clientId)
  const exchanged = await tryCompletePkceExchange(realmId, window.location.href)
  if (!exchanged) {
    throw new Error('PKCE token exchange failed; please sign in again.')
  }
  const store = useAuthStore.getState()
  store.login(realmId)
  const { userPermissions } = await hydrateAuthenticatedSession(store, realmId)
  return redirectPathForPermissions(userPermissions.permissions)
}

/** Logout: Bearer family revocation, state reset, storage cleanup, navigation. */
export async function logoutFlow(realmId: string): Promise<void> {
  const realmContext = resolvedRealmFromPath(window.location.pathname)
  if (realmContext.realmId !== realmId)
    throw new Error('Logout realm does not match the route realm')
  const herald = ensureHeraldClient(realmId)
  const refreshToken = herald.storage.getRefreshToken()
  const store = useAuthStore.getState()
  store.setIsLoading(true)

  try {
    await performLogout(herald)
  } catch (error) {
    console.error('Logout API call failed:', error)
  } finally {
    // Always reset the store and clear the SDK token family + persisted storage.
    // A navigation during logout must not clear the newly active realm.
    if (getActiveHeraldClient() === herald || herald.storage.getRefreshToken() === refreshToken) {
      herald.tokens.clear()
    }
    if (getActiveHeraldClient() === herald) {
      store.reset()
      initializedRealm = null
      initializedClientId = null
      store.setIsLoading(false)
      clearAuthStorage()
      store.setAuthStatus(false, realmId)
      // Reload to clear the current tab's remaining in-memory UI state.
      window.location.href = realmPath(realmContext, '/auth/login')
    }
  }
}

export function checkAdminPermission(): boolean {
  const { permissions } = useAuthStore.getState()
  return hasAdminPermission(permissions)
}

export function hasDashboardViewPermission(): boolean {
  const { permissions } = useAuthStore.getState()
  return permissions.some(
    (permission) => permission.replace(':', '.') === PERMISSION.DASHBOARD_VIEW
  )
}

export function getRedirectPath(): string {
  return redirectPathForPermissions(useAuthStore.getState().permissions)
}

export function getSafeRedirect(
  redirectPath: string | undefined,
  fallback: string = DEFAULT_USER_REDIRECT
): string {
  return getSafeRedirectPath(redirectPath, fallback)
}

/** Complete login after TOTP verification, carrying the pending PKCE state through the 2FA detour (exchanges on `redirectTo`). */
export async function completeLoginAfterTotp(
  realmId: string,
  verifyResponse: VerifyTotpResponse
): Promise<{ redirectPath?: string; redirectTo?: string | null }> {
  const herald = currentRealmClient(realmId)
  if (verifyResponse.redirectTo) {
    const exchanged = await tryCompletePkceExchange(realmId, verifyResponse.redirectTo)
    if (exchanged) {
      const store = useAuthStore.getState()
      const { userPermissions } = await hydrateAuthenticatedSession(store, realmId)
      return { redirectPath: redirectPathForPermissions(userPermissions.permissions) }
    }
    // Not a PKCE redirect — return it so the caller can navigate externally.
    return { redirectTo: verifyResponse.redirectTo }
  }

  if (isConsentRequired(verifyResponse)) {
    return {}
  }

  const store = useAuthStore.getState()

  try {
    const { userPermissions } = await hydrateAuthenticatedSession(store, realmId)
    return { redirectPath: redirectPathForPermissions(userPermissions.permissions) }
  } catch (error) {
    failLoginCompletion(herald, store, error)
  }
}

/**
 * Complete login after Passkey verification (first or second factor). Mirrors
 * `completeLoginAfterTotp`; a separate strongly-typed entry point so call
 * sites need no unsafe cast and the consent interlock applies uniformly.
 */
export async function completeLoginAfterPasskey(
  realmId: string,
  verifyResponse: PasskeyVerifyResponse
): Promise<{ redirectPath?: string; redirectTo?: string | null }> {
  const herald = currentRealmClient(realmId)
  if (verifyResponse.redirectTo) {
    const exchanged = await tryCompletePkceExchange(realmId, verifyResponse.redirectTo)
    if (exchanged) {
      const store = useAuthStore.getState()
      const { userPermissions } = await hydrateAuthenticatedSession(store, realmId)
      return { redirectPath: redirectPathForPermissions(userPermissions.permissions) }
    }
    return { redirectTo: verifyResponse.redirectTo }
  }

  if (isConsentRequired(verifyResponse)) {
    return {}
  }

  const store = useAuthStore.getState()

  try {
    const { userPermissions } = await hydrateAuthenticatedSession(store, realmId)
    return { redirectPath: redirectPathForPermissions(userPermissions.permissions) }
  } catch (error) {
    failLoginCompletion(herald, store, error)
  }
}

/**
 * Complete a login after Email-OTP verify. OTP login does NOT go through PKCE:
 * no `redirectTo`, no consent step (the send-phase gate is the only one). The
 * SDK applies the token set itself, so this only rebinds the routing `clientId`
 * (persisted with the token family so a later refresh stays bound to the same
 * product) and returns the safe redirect path.
 */
export async function completeLoginAfterEmailOtp(
  realmId: string,
  clientId: string
): Promise<{ redirectPath: string }> {
  const store = useAuthStore.getState()
  const herald = currentRealmClient(realmId)

  try {
    bindHeraldClientId(clientId, herald)
    store.login(realmId)

    const { userPermissions } = await hydrateAuthenticatedSession(store, realmId)
    return { redirectPath: redirectPathForPermissions(userPermissions.permissions) }
  } catch (error) {
    failLoginCompletion(herald, store, error)
  }
}

/**
 * Complete a login after a Google One Tap direct-session exchange (first-party,
 * non-PKCE; the backend returns a flattened `BrowserTokenSet` like the OTP
 * verify endpoint). Mirrors `completeLoginAfterEmailOtp`; the response body
 * carries no `clientId`, so the caller supplies the Client App id it used.
 */
export async function completeLoginAfterOneTap(
  realmId: string,
  tokenResponse: Pick<OneTapDirectResponse, 'accessToken' | 'refreshToken'>,
  clientId: string
): Promise<{ redirectPath: string }> {
  const store = useAuthStore.getState()
  const herald = currentRealmClient(realmId)

  try {
    applyTokenSet(
      {
        accessToken: tokenResponse.accessToken,
        refreshToken: tokenResponse.refreshToken,
        clientId,
      },
      herald
    )
    store.login(realmId)

    const { userPermissions } = await hydrateAuthenticatedSession(store, realmId)
    return { redirectPath: redirectPathForPermissions(userPermissions.permissions) }
  } catch (error) {
    failLoginCompletion(herald, store, error)
  }
}

/**
 * Complete a self-service realm signup session: the endpoint issues a
 * first-party `admin-web-console` token set (no PKCE). `realmId` is the new
 * realm's id; the response carries no `clientId`, so the caller supplies it.
 */
export async function completeSignup(
  realmId: string,
  tokenResponse: Pick<SignupResponse, 'accessToken' | 'refreshToken'>,
  clientId: string
): Promise<{ redirectPath: string }> {
  const store = useAuthStore.getState()
  const herald = ensureHeraldClient(realmId, clientId)

  try {
    applyTokenSet(
      {
        accessToken: tokenResponse.accessToken,
        refreshToken: tokenResponse.refreshToken,
        clientId,
      },
      herald
    )
    store.login(realmId)

    const { userPermissions } = await hydrateAuthenticatedSession(store, realmId)
    return { redirectPath: redirectPathForPermissions(userPermissions.permissions) }
  } catch (error) {
    failLoginCompletion(herald, store, error)
  }
}

/** All 3 params must be present together; partial params indicate a misconfigured OAuth flow. */
export function validateOAuthParams(search: {
  oauthClientId?: string
  redirectUri?: string
  state?: string
}): {
  oauthParams: { oauthClientId: string; redirectUri: string; state: string } | null
  hasPartialOAuth: boolean
} {
  const oauthParams =
    search.oauthClientId && search.redirectUri && search.state
      ? {
          oauthClientId: search.oauthClientId,
          redirectUri: search.redirectUri,
          state: search.state,
        }
      : null
  const hasPartialOAuth =
    !oauthParams && (!!search.oauthClientId || !!search.redirectUri || !!search.state)
  return { oauthParams, hasPartialOAuth }
}
