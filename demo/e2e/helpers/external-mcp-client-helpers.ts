/** Controlled MCP client role for external-resource demos (US-MSA-003/004). */

import { type APIRequestContext, type Page, expect } from '@playwright/test'
import * as crypto from 'node:crypto'
import { generateKeyPair, SignJWT } from 'jose'
import { Client } from '@modelcontextprotocol/client'
import { StreamableHTTPClientTransport } from '@modelcontextprotocol/client'
import { waitForRealmSessionPersisted } from './realm-session'
import { clearSessionData, loginWithCredentials } from './auth'
import {
  BASE_URL,
  blockExternalCallback,
  generatePKCEPair,
  oauthAuthorize,
  oauthTokenExchange,
  type OAuthPKCEPair,
} from './oauth-helpers'
import type { ExternalMcpServerHandle } from './external-mcp-server-helpers'

export interface ProtectedResourceMetadata {
  resource: string
  authorization_servers: string[]
}

export async function discoverProtectedResourceMetadata(
  handle: ExternalMcpServerHandle,
): Promise<ProtectedResourceMetadata> {
  const response = await fetch(`${handle.localBaseUrl}/.well-known/oauth-protected-resource`)
  expect(response.status).toBe(200)
  return (await response.json()) as ProtectedResourceMetadata
}

function asMetadataUrl(realmId: string): string {
  return `${BASE_URL.replace(/\/$/, '')}/.well-known/oauth-authorization-server/api/oauth/${realmId}`
}

export interface AsMetadata {
  issuer: string
  authorization_endpoint: string
  token_endpoint: string
  scopes_supported?: string[]
}

export async function discoverAsMetadata(realmId: string): Promise<AsMetadata> {
  const response = await fetch(asMetadataUrl(realmId))
  expect(response.status).toBe(200)
  return (await response.json()) as AsMetadata
}

export interface ExternalAuthorizationResult {
  authCode: string
  pkce: OAuthPKCEPair
  consentShown: boolean
}

export interface ExternalAuthorizeOptions {
  page: Page
  realmId: string
  clientId: string
  redirectUri: string
  credentials: { email: string; password: string }
  resource: string
  scope?: string
  decision?: 'approve' | 'deny'
  onConsentPage?: (page: Page) => Promise<void>
}

// Logs in without OAuth params so the authenticated visitor hits the explicit consent card.
export async function authorizeOnExternalResource(options: ExternalAuthorizeOptions): Promise<ExternalAuthorizationResult> {
  const { page, realmId, clientId, redirectUri, credentials, resource, scope, decision = 'approve' } = options

  // Return to app origin first so storage clear does not run on a blocked external callback.
  if (!page.url().startsWith(BASE_URL)) {
    await page.goto(`${BASE_URL}/${realmId}/auth/login`, { waitUntil: 'domcontentloaded' }).catch(() => undefined)
  }
  await clearSessionData(page)
  await loginWithCredentials(page, {
    realmId,
    email: credentials.email,
    password: credentials.password,
    waitNavigation: false,
    dismissOnboarding: false,
  })
  await waitForRealmSessionPersisted(page, realmId)

  const state = crypto.randomUUID()
  const pkce = generatePKCEPair()
  const authorizeResult = await oauthAuthorize(BASE_URL, realmId, {
    client_id: clientId,
    redirect_uri: redirectUri,
    state,
    code_challenge: pkce.code_challenge,
    ...(scope !== undefined ? { scope } : {}),
    resource,
  })
  expect(authorizeResult.status).toBe(302)
  expect(authorizeResult.redirectLocation).toBeTruthy()
  expect(authorizeResult.redirectLocation).toContain(`/${realmId}/auth/consent`)

  await blockExternalCallback(page)
  let capturedProbe: { consent_required?: boolean } | undefined
  let capturedDecision: { status?: string; redirect_to?: string } | undefined
  // Pathname predicate avoids query-string mismatch from glob `**/consent`.
  const consentRoutePredicate = (url: URL) => url.pathname === `/api/oauth/${realmId}/consent`
  await page.route(
    consentRoutePredicate,
    async (route) => {
      const response = await route.fetch()
      const body = await response.text()
      try {
        const parsed = JSON.parse(body)
        if (route.request().method() === 'GET') {
          capturedProbe = parsed
        } else {
          capturedDecision = parsed
        }
      } catch {
        /* not JSON */
      }
      await route.fulfill({ response, body })
    },
  )

  try {
    await page.goto(`${BASE_URL}${authorizeResult.redirectLocation}`, { waitUntil: 'domcontentloaded' })
    await expect
      .poll(() => capturedProbe !== undefined || capturedDecision !== undefined, { timeout: 15_000 })
      .toBe(true)

    const consentShown = capturedProbe?.consent_required === true
    if (consentShown) {
      await expect(page.getByTestId('oauth-consent-card')).toBeVisible({ timeout: 10_000 })
      await expect(page.getByTestId('oauth-consent-resource-uri')).toContainText(resource)
      if (options.onConsentPage) {
        await options.onConsentPage(page)
      }
      await page.getByTestId(decision === 'approve' ? 'device-authorize-button' : 'device-deny-button').click()
    }

    await expect
      .poll(() => capturedDecision?.redirect_to ?? '', { timeout: 15_000 })
      .not.toBe('')
    const redirectTo = capturedDecision!.redirect_to!

    if (decision === 'deny') {
      expect(redirectTo).not.toContain('code=')
      expect(new URL(redirectTo).searchParams.get('error')).toBeTruthy()
      return { authCode: '', pkce, consentShown }
    }

    expect(redirectTo).toContain('code=')
    const authCode = new URL(redirectTo).searchParams.get('code')!
    expect(authCode).toBeTruthy()
    return { authCode, pkce, consentShown }
  } finally {
    await page.unroute(consentRoutePredicate).catch(() => undefined)
  }
}

export interface ExternalTokenSet {
  access_token: string
  token_type: string
  expires_in: number
  refresh_token: string
  scope?: string
}

export async function exchangeCodeOnExternalResource(params: {
  realmId: string
  clientId: string
  redirectUri: string
  authCode: string
  pkce: OAuthPKCEPair
  resource: string
}): Promise<ExternalTokenSet> {
  const result = await oauthTokenExchange(BASE_URL, params.realmId, {
    grant_type: 'authorization_code',
    code: params.authCode,
    redirect_uri: params.redirectUri,
    client_id: params.clientId,
    code_verifier: params.pkce.code_verifier,
    resource: params.resource,
  })
  expect('access_token' in result).toBe(true)
  expect('error' in result).toBe(false)
  return result as ExternalTokenSet
}

// Flat outcome because demo tsconfig uses strict: false (no discriminant narrowing).
export interface ExternalRefreshOutcome {
  ok: boolean
  tokens?: ExternalTokenSet
  error?: string
}

export async function refreshOnExternalResource(params: {
  realmId: string
  clientId: string
  refreshToken: string
  resource: string
  scope?: string
}): Promise<ExternalRefreshOutcome> {
  const body: Record<string, string> = {
    grant_type: 'refresh_token',
    refresh_token: params.refreshToken,
    client_id: params.clientId,
    resource: params.resource,
  }
  if (params.scope !== undefined) body.scope = params.scope
  const response = await fetch(`${BASE_URL.replace(/\/$/, '')}/api/oauth/${params.realmId}/token`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body),
  })
  const data = (await response.json()) as Partial<ExternalTokenSet> & { error?: string }
  if (!response.ok) {
    return { ok: false, error: data.error ?? `HTTP ${response.status}` }
  }
  return { ok: true, tokens: data as ExternalTokenSet }
}

export interface ExternalJwtShape {
  header: { alg: string; kid?: string; typ?: string }
  claims: {
    iss: string
    sub: string
    aud: string | string[]
    client_id?: string
    scope?: string
    iat?: number
    exp?: number
  }
}

export function decodeExternalAccessToken(jwt: string): ExternalJwtShape {
  const parts = jwt.split('.')
  expect(parts).toHaveLength(3)
  const header = JSON.parse(Buffer.from(parts[0], 'base64url').toString('utf8'))
  const claims = JSON.parse(Buffer.from(parts[1], 'base64url').toString('utf8'))
  return { header, claims }
}

export interface SdkToolCallResult {
  isError: boolean
  text: string
}

export async function callToolOnExternalServer(params: {
  handle: ExternalMcpServerHandle
  accessToken: string | null
  tool: string
  args?: Record<string, unknown>
}): Promise<SdkToolCallResult> {
  const client = new Client({ name: 'herald-demo-controlled-client', version: '0.0.1' })
  const transport = new StreamableHTTPClientTransport(new URL(`${params.handle.localBaseUrl}/external-mcp`), {
    requestInit: {
      headers: params.accessToken ? { Authorization: `Bearer ${params.accessToken}` } : {},
    },
  })
  try {
    await client.connect(transport)
    const result = await client.callTool({ name: params.tool, arguments: params.args ?? {} })
    const content = (result.content as Array<{ type: string; text?: string }> | undefined) ?? []
    return {
      isError: result.isError === true,
      text: content
        .filter((entry) => entry.type === 'text' && typeof entry.text === 'string')
        .map((entry) => entry.text)
        .join('\n'),
    }
  } finally {
    await client.close().catch(() => undefined)
  }
}

export async function rawMcpPost(
  handle: ExternalMcpServerHandle,
  accessToken: string | null,
): Promise<Response> {
  return fetch(`${handle.localBaseUrl}/external-mcp`, {
    method: 'POST',
    headers: {
      'Content-Type': 'application/json',
      Accept: 'application/json, text/event-stream',
      ...(accessToken ? { Authorization: `Bearer ${accessToken}` } : {}),
    },
    body: JSON.stringify({
      jsonrpc: '2.0',
      id: 1,
      method: 'initialize',
      params: {
        protocolVersion: '2025-06-18',
        capabilities: {},
        clientInfo: { name: 'herald-demo-negative-probe', version: '0.0.1' },
      },
    }),
  })
}

// Untrusted-token probe (US-MSA-004 S3); signature is verified before exp claims.
export async function buildSelfSignedJwt(params: {
  issuer: string
  audience: string
  expired?: boolean
}): Promise<string> {
  const { publicKey, privateKey } = await generateKeyPair('RS256')
  void publicKey
  const now = Math.floor(Date.now() / 1000)
  return new SignJWT({ client_id: 'self-signed-probe' })
    .setProtectedHeader({ alg: 'RS256', kid: 'demo-self-signed-key' })
    .setIssuer(params.issuer)
    .setAudience(params.audience)
    .setIssuedAt(params.expired ? now - 7200 : now)
    .setExpirationTime(params.expired ? now - 3600 : now + 900)
    .sign(privateKey)
}

export interface ExternalMcpResourceItem {
  id: string
  realmId: string
  resourceUri: string
  displayName: string
  scopes: string[]
  enabled: boolean
  createdAt: string
  updatedAt: string
}

export async function seedExternalMcpWhitelistEntry(
  request: APIRequestContext,
  realmId: string,
  entry: { resourceUri: string; displayName?: string; scopes?: string[]; enabled?: boolean },
): Promise<ExternalMcpResourceItem> {
  const response = await request.post(`${BASE_URL}/api/mcp-resources`, {
    data: {
      resourceUri: entry.resourceUri,
      displayName: entry.displayName ?? entry.resourceUri,
      scopes: entry.scopes ?? [],
      enabled: entry.enabled ?? true,
    },
  })
  if (!response.ok()) {
    const body = await response.text()
    throw new Error(`[external-mcp-client-helpers] whitelist seed failed (${realmId}): ${response.status()} ${body}`)
  }
  return (await response.json()) as ExternalMcpResourceItem
}

async function listExternalMcpResources(
  request: APIRequestContext,
): Promise<ExternalMcpResourceItem[]> {
  const response = await request.get(`${BASE_URL}/api/mcp-resources`)
  if (!response.ok()) {
    throw new Error(`[external-mcp-client-helpers] whitelist list failed: ${response.status()}`)
  }
  const body = (await response.json()) as { items: ExternalMcpResourceItem[] }
  return body.items
}

export async function deleteExternalMcpWhitelistEntry(
  request: APIRequestContext,
  resourceId: string,
): Promise<void> {
  const response = await request.delete(`${BASE_URL}/api/mcp-resources/${resourceId}`)
  if (!response.ok() && response.status() !== 404) {
    const body = await response.text()
    throw new Error(`[external-mcp-client-helpers] whitelist delete failed: ${response.status()} ${body}`)
  }
}

export async function cleanupExternalMcpWhitelistByUri(
  request: APIRequestContext,
  resourceUri: string,
): Promise<void> {
  const items = await listExternalMcpResources(request)
  for (const item of items) {
    if (item.resourceUri === resourceUri) {
      await deleteExternalMcpWhitelistEntry(request, item.id)
    }
  }
}

export { generatePKCEPair }
