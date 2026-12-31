/**
 * Login-family calls (login, logout, status) go through the `herald-auth-web`
 * SDK client, which owns the token family and its silent-refresh transport;
 * everything else uses the generated @hey-api client (Bearer + silent refresh).
 */

import { clearPurchaseFlowStorage } from '@/stores/purchase-flow-store'
import {
  getCurrentUserPermissions,
  getUserRoles,
  getProfile,
  switchClient,
  oauthToken,
} from '@/lib/api-generated'
import type {
  StatusResponse,
  LoginRequestPayload,
  LoginResponse,
  UserProfile,
  BrowserTokenResponse,
  SwitchClientResponse,
} from '@/lib/api-generated'
import type { ConsentAgreement, HeraldClient, LoginResult } from 'herald-auth-web'
import { ensureHeraldClient, assertActiveHeraldClient } from '@/lib/herald-client'
import { resolveApiError } from '@/lib/error-utils'

export interface ExtendedStatusResponse extends StatusResponse {
  permissions?: string[]
}

export async function fetchAuthStatus(herald: HeraldClient): Promise<StatusResponse> {
  const data = await herald.getStatus()
  assertActiveHeraldClient(herald)
  return data as StatusResponse
}

function authHeaders(herald: HeraldClient): HeadersInit {
  assertActiveHeraldClient(herald)
  const token = herald.tokens.getAccessToken()
  return token ? { Authorization: `Bearer ${token}` } : {}
}

export async function fetchUserPermissions(
  herald: HeraldClient
): Promise<{ permissions: string[]; roles: string[] }> {
  const [permissionsResult, rolesResult] = await Promise.all([
    getCurrentUserPermissions({ headers: authHeaders(herald) }),
    getUserRoles({ headers: authHeaders(herald) }),
  ])
  assertActiveHeraldClient(herald)

  if (permissionsResult.error || rolesResult.error) {
    return { permissions: [], roles: [] }
  }

  return {
    permissions: permissionsResult.data?.permissions || [],
    roles: rolesResult.data?.roles || [],
  }
}

export async function fetchUserProfile(herald: HeraldClient): Promise<UserProfile | null> {
  const { data, error } = await getProfile({ headers: authHeaders(herald) })
  assertActiveHeraldClient(herald)
  if (error || !data) {
    return null
  }
  return data
}

/**
 * Map the SDK's `LoginResult` union back onto the legacy `LoginResponse` branch
 * shape consumed by `loginFlow` and the login forms. The consent branch restores
 * the raw snake_case agreement summaries from the SDK passthrough.
 */
export function mapLoginResultToResponse(result: LoginResult): LoginResponse {
  switch (result.kind) {
    case 'success':
      // Tokens are already applied inside the SDK; direct-path callers only read realmId / branch flags.
      return { realmId: result.session.realmId ?? '' } as unknown as LoginResponse
    case 'requires-second-factor':
      return {
        requiresTotp: true,
        secondFactors: result.secondFactors,
        tempToken: result.tempToken,
        expiresInSeconds: result.expiresInSeconds,
        userId: result.userId,
        realmId: result.realmId,
        message: '',
      } as unknown as LoginResponse
    case 'consent-required':
      return {
        consentRequired: true,
        agreements: result.agreements.map(
          (a) => a.raw ?? { agreement_type: a.agreementType, version_id: a.versionId }
        ),
      } as unknown as LoginResponse
    case 'oauth-redirect':
      return { redirectTo: result.redirectTo } as unknown as LoginResponse
  }
}

/** Shared first-factor context spread: new Turnstile/consent/OAuth fields land here once, not per performer. */
function firstFactorContext(credentials: LoginRequestPayload) {
  return {
    turnstileToken: credentials.turnstileToken ?? undefined,
    ...(credentials.agreements ? { agreements: credentials.agreements as ConsentAgreement[] } : {}),
    ...(credentials.oauthClientId ? { oauthClientId: credentials.oauthClientId } : {}),
    ...(credentials.redirectUri ? { redirectUri: credentials.redirectUri } : {}),
    ...(credentials.state ? { state: credentials.state } : {}),
  }
}

/**
 * Perform login via the SDK client. The SDK applies the token set on success;
 * the PKCE/OAuth context passes through so the backend answers with `redirectTo`
 * (the code exchange stays with the caller, DEC-js-sdk-008).
 */
export async function performLogin(
  realmId: string,
  credentials: LoginRequestPayload
): Promise<LoginResponse> {
  const herald = ensureHeraldClient(realmId)
  // The login page targets a product client (console vs account center) per
  // flow — rebind the SDK's request-body clientId accordingly.
  herald.tokens.bindClientId(credentials.clientId)
  const result = await herald.login({
    email: credentials.email ?? undefined,
    username: credentials.username ?? undefined,
    password: credentials.password,
    ...firstFactorContext(credentials),
  })
  return mapLoginResultToResponse(result)
}

/** LDAP login: the directory username is passed through verbatim (not split into email/username); otherwise mirrors `performLogin`. */
export async function performLdapLogin(
  realmId: string,
  credentials: LoginRequestPayload
): Promise<LoginResponse> {
  const herald = ensureHeraldClient(realmId)
  herald.tokens.bindClientId(credentials.clientId)
  const result = await herald.loginWithLdap({
    username: credentials.username ?? '',
    password: credentials.password,
    ...firstFactorContext(credentials),
  })
  return mapLoginResultToResponse(result)
}

export async function performLogout(herald: HeraldClient): Promise<void> {
  clearPurchaseFlowStorage()
  await herald.logout()
}

/**
 * Replace the active first-party token family with one bound to another
 * built-in Herald product.
 */
export class ClientSwitchError extends Error {
  constructor(
    public readonly status: number,
    /** Backend error code; `'reauth_required'` marks the SSO policy interception (US-SP-008). */
    public readonly code?: string,
    cause?: unknown
  ) {
    super('Client switch failed', { cause })
  }
}

export async function switchFirstPartyClient(
  targetClientId: string,
  herald: HeraldClient,
  reauthToken?: string
): Promise<SwitchClientResponse> {
  const refreshToken = herald.storage.getRefreshToken()
  const { data, error, response } = await switchClient({
    body: {
      targetClientId,
      ...(refreshToken ? { refreshToken } : {}),
      ...(reauthToken ? { reauthToken } : {}),
    },
    headers: authHeaders(herald),
  })
  assertActiveHeraldClient(herald)
  if (!data) {
    // hey-api 0.99 types `response` as optional; a missing response carries no status.
    throw new ClientSwitchError(response?.status ?? 0, resolveApiError(error).code, error)
  }
  return data
}

export interface PkceTokenExchangeInput {
  /** The authorization `code` returned in the login `redirectTo` URL. */
  code: string
  /** The PKCE `code_verifier` paired with the challenge sent to authorize. */
  codeVerifier: string
  /** The pre-registered `redirect_uri` the code was issued for. */
  redirectUri: string
  /** First-party product Client App the authorization code was issued for. */
  clientId: string
}

/**
 * Exchange an OAuth authorization code for a FirstParty Bearer token set
 * (`POST /api/oauth/{realmId}/token`): the endpoint verifies the PKCE verifier
 * against the stored S256 challenge. Response uses OAuth snake_case per RFC 6749.
 */
export async function performPkceTokenExchange(
  realmId: string,
  input: PkceTokenExchangeInput
): Promise<BrowserTokenResponse> {
  const { data, error } = await oauthToken({
    path: { realmId },
    body: {
      grant_type: 'authorization_code',
      code: input.code,
      code_verifier: input.codeVerifier,
      redirect_uri: input.redirectUri,
      client_id: input.clientId,
    },
  })
  if (error) {
    throw error
  }
  if (!data) {
    throw new Error('PKCE token exchange failed: no response data')
  }
  // Normalize OAuth snake_case to the shared BrowserTokenResponse contract.
  return {
    accessToken: data.access_token,
    refreshToken: data.refresh_token,
    tokenType: data.token_type,
    expiresIn: data.expires_in,
    refreshExpiresIn: data.refresh_expires_in,
  }
}

/** Fetch auth status, then permissions + profile in parallel when authenticated. */
export async function fetchAuthData(
  herald: HeraldClient,
  realmId: string
): Promise<{
  authStatus: StatusResponse
  userPermissions: { permissions: string[]; roles: string[] }
  userProfile: UserProfile | null
}> {
  const authStatus = await fetchAuthStatus(herald)
  if (authStatus.authenticated && authStatus.realmId !== realmId) {
    herald.tokens.clear()
    throw new Error('Authenticated session does not match the route realm')
  }

  const [userPermissions, userProfile] = authStatus.authenticated
    ? await Promise.all([fetchUserPermissions(herald), fetchUserProfile(herald).catch(() => null)])
    : [{ permissions: [], roles: [] }, null]

  return {
    authStatus,
    userPermissions,
    userProfile,
  }
}
