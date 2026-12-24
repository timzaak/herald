/**
 * Token-set factories for the FE-D01 suites (design §4.4). `makeTokenResponse()`
 * mirrors the raw RFC 6749 snake_case wire shape; `makeBrowserTokenResponse()`
 * mirrors the normalized camelCase contract.
 */

import type { BrowserTokenResponse, TokenResponse } from '@/lib/api-generated'

/**
 * A canonical token pair (access + refresh). Centralizing the strings keeps the
 * interceptor / refresh assertions readable and lets a test swap one field
 * (e.g. the rotated refresh token) while keeping the rest stable.
 */
export const TOKEN_FIXTURE = {
  accessToken: 'at-original-aaaa',
  rotatedAccessToken: 'at-rotated-bbbb',
  refreshToken: 'rt-original-1111',
  rotatedRefreshToken: 'rt-rotated-2222',
  expiredAccessToken: 'at-expired-cccc',
  clientId: 'admin-web-console',
} as const

/** Normalized (camelCase) `BrowserTokenResponse` as the SDK and PKCE exchange return. */
export function makeBrowserTokenResponse(
  overrides?: Partial<BrowserTokenResponse>
): BrowserTokenResponse {
  return {
    accessToken: TOKEN_FIXTURE.accessToken,
    refreshToken: TOKEN_FIXTURE.refreshToken,
    tokenType: 'Bearer',
    expiresIn: 900,
    refreshExpiresIn: 2592000,
    ...overrides,
  }
}

/**
 * Build a rotated token set (both access AND refresh rotated) — the normal
 * response of a successful refresh, which rotates the refresh token family.
 */
export function makeRotatedBrowserTokenResponse(
  overrides?: Partial<BrowserTokenResponse>
): BrowserTokenResponse {
  return makeBrowserTokenResponse({
    accessToken: TOKEN_FIXTURE.rotatedAccessToken,
    refreshToken: TOKEN_FIXTURE.rotatedRefreshToken,
    ...overrides,
  })
}

/**
 * Build a raw RFC 6749 snake_case `TokenResponse` — the wire shape of the
 * `/api/oauth/{realmId}/token` PKCE exchange BEFORE normalization.
 */
export function makeTokenResponse(overrides?: Partial<TokenResponse>): TokenResponse {
  return {
    access_token: TOKEN_FIXTURE.accessToken,
    refresh_token: TOKEN_FIXTURE.refreshToken,
    token_type: 'Bearer',
    expires_in: 900,
    refresh_expires_in: 2592000,
    ...overrides,
  }
}
