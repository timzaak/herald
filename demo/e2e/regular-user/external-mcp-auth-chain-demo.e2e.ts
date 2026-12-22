/**
 * External MCP Authorization Chain Demo.
 * @see docs/user-stories/integration/mcp-server-auth.md (US-MSA-003/004)
 * Controlled counterpart to the live real-client test: "zero-registration"
 * below = no manual registration by the *user* (client is seeded); the CIMD
 * self-asserted clause of US-MSA-003 S1 is carried by that live test only.
 */

import { test, expect } from '../fixtures/demo-auth.fixtures'
import type { APIRequestContext } from '@playwright/test'
import { verifyTestEnvironment } from '../helpers/environment-setup'
import { DEMO_USERS, createAdminApiContext } from '../helpers/auth'
import { seedOAuthClientApp, type SeedOAuthClientAppResult } from '../helpers/oauth-helpers'
import {
  startExternalMcpServerLocal,
  fetchExternalMcpVerifications,
  type ExternalMcpServerHandle,
} from '../helpers/external-mcp-server-helpers'
import {
  authorizeOnExternalResource,
  buildSelfSignedJwt,
  callToolOnExternalServer,
  decodeExternalAccessToken,
  deleteExternalMcpWhitelistEntry,
  discoverAsMetadata,
  discoverProtectedResourceMetadata,
  exchangeCodeOnExternalResource,
  rawMcpPost,
  refreshOnExternalResource,
  seedExternalMcpWhitelistEntry,
  type ExternalMcpResourceItem,
} from '../helpers/external-mcp-client-helpers'

const REALM_ID = 'admin'
const REDIRECT_URI = 'https://example.com/oauth/callback'
const OTHER_RESOURCE_URI = 'https://demo-external-mcp-other.example.com/external-mcp'

// US-MSA-004 tests below act as the third-party app developer authorizing
// their own external resource; the [Regular User] tag covers the end-user
// consent side of the same chain.
test.describe('[Regular User + App Developer][External MCP] US-MSA-003/004: external MCP authorization chain', () => {
  let server: ExternalMcpServerHandle
  let adminApi: APIRequestContext
  let seededEntries: ExternalMcpResourceItem[] = []
  let testStartIso: string

  test.beforeAll(async () => {
    server = await startExternalMcpServerLocal({ realmId: REALM_ID })
  })

  test.afterAll(async () => {
    await server.stop()
  })

  test.beforeEach(async ({ page, demoLogger }) => {
    testStartIso = new Date().toISOString()
    await verifyTestEnvironment(page, {
      requiredRealms: [REALM_ID],
      requiredUsers: ['admin@cas.com'],
    })
    adminApi = await createAdminApiContext(page, demoLogger, REALM_ID)
  })

  test.afterEach(async () => {
    const entries = seededEntries
    seededEntries = []
    await Promise.allSettled(
      entries.map((entry) =>
        deleteExternalMcpWhitelistEntry(adminApi, entry.id).catch((error) => {
          console.error('[cleanup] whitelist entry cleanup failed:', error)
        }),
      ),
    )
    await adminApi.dispose().catch(() => undefined)
  })

  async function seedChainFixtures(scopes: string[]): Promise<{
    entry: ExternalMcpResourceItem
    app: SeedOAuthClientAppResult
    appName: string
  }> {
    const now = Date.now()
    const appName = `External MCP Chain ${now}`
    const [entry, app] = await Promise.all([
      seedExternalMcpWhitelistEntry(adminApi, REALM_ID, {
        resourceUri: server.resourceUri,
        displayName: `Demo External MCP ${now}`,
        scopes,
      }),
      seedOAuthClientApp(adminApi, REALM_ID, {
        appName,
        redirectUris: [REDIRECT_URI],
      }),
    ])
    seededEntries.push(entry)
    return { entry, app, appName }
  }

  async function verificationsSinceTestStart() {
    const records = await fetchExternalMcpVerifications(server)
    return records.filter((record) => record.ts >= testStartIso)
  }

  test('US-MSA-003 S1 + US-MSA-004 S1: zero-registration first authorization full chain', async ({ page }) => {
    const { app, appName } = await seedChainFixtures(['notes:read'])

    const prm = await discoverProtectedResourceMetadata(server)
    expect(prm.resource).toBe(server.resourceUri)
    expect(prm.authorization_servers).toContain(server.authServerIssuer)

    const asMetadata = await discoverAsMetadata(REALM_ID)
    expect(asMetadata.issuer).toBe(server.authServerIssuer)
    expect(asMetadata.authorization_endpoint).toContain('/authorize')
    expect(asMetadata.token_endpoint).toContain('/token')
    expect(asMetadata.scopes_supported).toContain('notes:read')

    const flow = await authorizeOnExternalResource({
      page,
      realmId: REALM_ID,
      clientId: app.clientId,
      redirectUri: REDIRECT_URI,
      credentials: DEMO_USERS.user1,
      resource: server.resourceUri,
      scope: 'notes:read',
      onConsentPage: async (consentPage) => {
        await expect(
          consentPage.getByTestId('oauth-consent-scope-chip').filter({ hasText: 'notes:read' }),
        ).toBeVisible()
        await expect(consentPage.getByTestId('oauth-consent-card')).toContainText(appName)
      },
    })
    expect(flow.consentShown).toBe(true)

    const tokens = await exchangeCodeOnExternalResource({
      realmId: REALM_ID,
      clientId: app.clientId,
      redirectUri: REDIRECT_URI,
      authCode: flow.authCode,
      pkce: flow.pkce,
      resource: server.resourceUri,
    })
    expect(tokens.token_type).toBe('Bearer')

    const jwt = decodeExternalAccessToken(tokens.access_token)
    expect(jwt.header.alg).toBe('RS256')
    expect(jwt.header.kid).toBeTruthy()
    expect(jwt.claims.iss).toBe(server.authServerIssuer)
    expect(jwt.claims.aud).toBe(server.resourceUri)
    expect(jwt.claims.sub).toBeTruthy()
    expect(jwt.claims.client_id).toBe(app.clientId)
    expect(jwt.claims.scope).toContain('notes:read')
    expect(jwt.claims.exp! - jwt.claims.iat!).toBe(900)

    const echo = await callToolOnExternalServer({
      handle: server,
      accessToken: tokens.access_token,
      tool: 'echo_token_claims',
    })
    expect(echo.isError).toBe(false)
    const echoed = JSON.parse(echo.text) as { sub: string; client_id: string; aud: string }
    expect(echoed.sub).toBe(jwt.claims.sub)
    expect(echoed.client_id).toBe(app.clientId)
    expect(echoed.aud).toBe(server.resourceUri)

    const records = await verificationsSinceTestStart()
    expect(
      records.some(
        (record) =>
          record.result === 'ok' &&
          record.claims?.sub === jwt.claims.sub &&
          record.claims?.client_id === app.clientId,
      ),
    ).toBe(true)

    const notes = await callToolOnExternalServer({
      handle: server,
      accessToken: tokens.access_token,
      tool: 'get_notes',
    })
    expect(notes.isError).toBe(false)
    expect(notes.text).toContain('Herald demo note')
  })

  test('US-MSA-003 S2: same-scope re-authorization completes silently', async ({ page }) => {
    test.setTimeout(180_000)
    const { app } = await seedChainFixtures(['notes:read'])
    const authorization = {
      page,
      realmId: REALM_ID,
      clientId: app.clientId,
      redirectUri: REDIRECT_URI,
      credentials: DEMO_USERS.user1,
      resource: server.resourceUri,
      scope: 'notes:read',
    }

    // Grant memory is written at code exchange, not authorize.
    const first = await authorizeOnExternalResource(authorization)
    expect(first.consentShown).toBe(true)
    await exchangeCodeOnExternalResource({
      realmId: REALM_ID,
      clientId: app.clientId,
      redirectUri: REDIRECT_URI,
      authCode: first.authCode,
      pkce: first.pkce,
      resource: server.resourceUri,
    })

    const second = await authorizeOnExternalResource(authorization)
    expect(second.consentShown).toBe(false)

    const tokens = await exchangeCodeOnExternalResource({
      realmId: REALM_ID,
      clientId: app.clientId,
      redirectUri: REDIRECT_URI,
      authCode: second.authCode,
      pkce: second.pkce,
      resource: server.resourceUri,
    })
    expect(decodeExternalAccessToken(tokens.access_token).claims.scope).toContain('notes:read')
  })

  test('US-MSA-003 S3: scope escalation re-prompts with the new scope highlighted', async ({ page }) => {
    test.setTimeout(180_000)
    const { app } = await seedChainFixtures(['notes:read', 'notes:write'])

    const first = await authorizeOnExternalResource({
      page,
      realmId: REALM_ID,
      clientId: app.clientId,
      redirectUri: REDIRECT_URI,
      credentials: DEMO_USERS.user1,
      resource: server.resourceUri,
      scope: 'notes:read',
    })
    expect(first.consentShown).toBe(true)
    await exchangeCodeOnExternalResource({
      realmId: REALM_ID,
      clientId: app.clientId,
      redirectUri: REDIRECT_URI,
      authCode: first.authCode,
      pkce: first.pkce,
      resource: server.resourceUri,
    })

    const escalated = await authorizeOnExternalResource({
      page,
      realmId: REALM_ID,
      clientId: app.clientId,
      redirectUri: REDIRECT_URI,
      credentials: DEMO_USERS.user1,
      resource: server.resourceUri,
      scope: 'notes:read notes:write',
      onConsentPage: async (consentPage) => {
        const writeChip = consentPage
          .getByTestId('oauth-consent-scope-chip')
          .filter({ hasText: 'notes:write' })
        await expect(writeChip).toBeVisible()
        await expect(writeChip.getByTestId('oauth-consent-scope-new')).toBeVisible()
      },
    })
    expect(escalated.consentShown).toBe(true)

    const tokens = await exchangeCodeOnExternalResource({
      realmId: REALM_ID,
      clientId: app.clientId,
      redirectUri: REDIRECT_URI,
      authCode: escalated.authCode,
      pkce: escalated.pkce,
      resource: server.resourceUri,
    })
    const scope = decodeExternalAccessToken(tokens.access_token).claims.scope ?? ''
    expect(scope).toContain('notes:read')
    expect(scope).toContain('notes:write')
  })

  test('US-MSA-003 S4: denying authorization yields a recognizable rejection and no credential', async ({ page }) => {
    const { app } = await seedChainFixtures(['notes:read'])

    const flow = await authorizeOnExternalResource({
      page,
      realmId: REALM_ID,
      clientId: app.clientId,
      redirectUri: REDIRECT_URI,
      credentials: DEMO_USERS.user1,
      resource: server.resourceUri,
      scope: 'notes:read',
      decision: 'deny',
    })
    expect(flow.authCode).toBe('')

    const response = await rawMcpPost(server, null)
    expect(response.status).toBe(401)
    const records = await verificationsSinceTestStart()
    expect(records.some((record) => record.result === 'rejected' && record.reason === 'missing bearer token')).toBe(true)
  })

  test('US-MSA-003 S5: refresh keeps the session alive without re-consent', async ({ page }) => {
    const { app } = await seedChainFixtures(['notes:read'])

    const flow = await authorizeOnExternalResource({
      page,
      realmId: REALM_ID,
      clientId: app.clientId,
      redirectUri: REDIRECT_URI,
      credentials: DEMO_USERS.user1,
      resource: server.resourceUri,
      scope: 'notes:read',
    })
    const initial = await exchangeCodeOnExternalResource({
      realmId: REALM_ID,
      clientId: app.clientId,
      redirectUri: REDIRECT_URI,
      authCode: flow.authCode,
      pkce: flow.pkce,
      resource: server.resourceUri,
    })

    // Same-second RS256 refreshes can be byte-identical, so assert claims instead.
    const refreshed = await refreshOnExternalResource({
      realmId: REALM_ID,
      clientId: app.clientId,
      refreshToken: initial.refresh_token,
      resource: server.resourceUri,
    })
    expect(refreshed.ok).toBe(true)
    expect(refreshed.tokens?.access_token).toBeTruthy()

    const jwt = decodeExternalAccessToken(refreshed.tokens!.access_token)
    expect(jwt.claims.aud).toBe(server.resourceUri)
    expect(jwt.claims.scope).toContain('notes:read')

    const notes = await callToolOnExternalServer({
      handle: server,
      accessToken: refreshed.tokens!.access_token,
      tool: 'get_notes',
    })
    expect(notes.isError).toBe(false)
  })

  test('US-MSA-004 S3: untrusted credentials are rejected by the external server', async ({ page }) => {
    const { app } = await seedChainFixtures(['notes:read'])

    const none = await rawMcpPost(server, null)
    expect(none.status).toBe(401)

    const foreignAudience = await buildSelfSignedJwt({
      issuer: server.authServerIssuer,
      audience: 'https://some-other-resource.example.com/',
    })
    const wrongAud = await rawMcpPost(server, foreignAudience)
    expect(wrongAud.status).toBe(401)

    // Signature is checked before exp; a Herald-signed expired token cannot be minted (fixed 900s TTL).
    const expired = await buildSelfSignedJwt({
      issuer: server.authServerIssuer,
      audience: server.resourceUri,
      expired: true,
    })
    const expiredResponse = await rawMcpPost(server, expired)
    expect(expiredResponse.status).toBe(401)

    // External authorizations require at least one scope (empty scope fails with invalid_scope).
    const otherEntry = await seedExternalMcpWhitelistEntry(adminApi, REALM_ID, {
      resourceUri: OTHER_RESOURCE_URI,
      displayName: 'Other Demo External MCP',
      scopes: ['other:read'],
    })
    seededEntries.push(otherEntry)
    const otherFlow = await authorizeOnExternalResource({
      page,
      realmId: REALM_ID,
      clientId: app.clientId,
      redirectUri: REDIRECT_URI,
      credentials: DEMO_USERS.user1,
      resource: OTHER_RESOURCE_URI,
      scope: 'other:read',
    })
    const otherTokens = await exchangeCodeOnExternalResource({
      realmId: REALM_ID,
      clientId: app.clientId,
      redirectUri: REDIRECT_URI,
      authCode: otherFlow.authCode,
      pkce: otherFlow.pkce,
      resource: OTHER_RESOURCE_URI,
    })
    expect(decodeExternalAccessToken(otherTokens.access_token).claims.aud).toBe(OTHER_RESOURCE_URI)
    const crossResource = await rawMcpPost(server, otherTokens.access_token)
    expect(crossResource.status).toBe(401)

    const rejected = (await verificationsSinceTestStart()).filter((record) => record.result === 'rejected')
    expect(rejected.some((record) => record.reason === 'missing bearer token')).toBe(true)
    expect(rejected.some((record) => (record.reason ?? '').includes('key'))).toBe(true)
    expect(rejected.some((record) => (record.reason ?? '').includes('"aud"'))).toBe(true)
  })
})
