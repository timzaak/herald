/**
 * Live Real-Client Full-Chain Test: pi + external MCP server.
 * @see docs/user-stories/integration/mcp-server-auth.md (US-MSA-003 S1, US-MSA-004 S1; S5 long-session refresh not covered here)
 * Run with backend [frontend].url and DEMO_FIRST_PARTY_REDIRECT_URI set to the tunnel origin.
 */

import { test, expect } from '../../../fixtures/demo-auth.fixtures'
import type { APIRequestContext } from '@playwright/test'
import { execFile, spawn } from 'node:child_process'
import { mkdtemp, rm } from 'node:fs/promises'
import { copyFileSync, existsSync } from 'node:fs'
import * as crypto from 'node:crypto'
import * as os from 'node:os'
import * as path from 'node:path'
import { createBearerApiContext, DEMO_ADMIN } from '../../../helpers/auth'
import { generatePKCEPair, oauthAuthorize, oauthTokenExchange } from '../../../helpers/oauth-helpers'
import {
  startExternalMcpServerGateway,
  ensureLiveTunnel,
  stopLiveTunnel,
  fetchExternalMcpVerifications,
  waitForCapturedAuthorizeRedirect,
  type ExternalMcpServerHandle,
} from '../../../helpers/external-mcp-server-helpers'
import {
  cleanupExternalMcpWhitelistByUri,
  seedExternalMcpWhitelistEntry,
} from '../../../helpers/external-mcp-client-helpers'

const REALM_ID = 'admin'
const SERVER_NAME = 'herald-demo-external'
const DEMO_ADMIN_CLIENT_ID = 'admin-web-console'
const LOCAL_BASE_URL = 'http://localhost:3000'
const LOGIN_TIMEOUT_SECONDS = 600

function runPi(args: string[], options: { timeoutMs: number }): Promise<{ code: number; stdout: string; stderr: string }> {
  return new Promise((resolve) => {
    const child = spawn('pi', args, { stdio: ['ignore', 'pipe', 'pipe'] })
    let stdout = ''
    let stderr = ''
    child.stdout?.on('data', (chunk: Buffer) => {
      const text = chunk.toString()
      stdout += text
      process.stdout.write(`[pi] ${text}`)
    })
    child.stderr?.on('data', (chunk: Buffer) => {
      const text = chunk.toString()
      stderr += text
      process.stderr.write(`[pi:err] ${text}`)
    })
    const timer = setTimeout(() => child.kill('SIGKILL'), options.timeoutMs)
    child.on('error', (error) => {
      clearTimeout(timer)
      resolve({ code: -1, stdout, stderr: stderr + String(error) })
    })
    child.on('close', (code) => {
      clearTimeout(timer)
      resolve({ code: code ?? -1, stdout, stderr })
    })
  })
}

function getPiVersion(): Promise<string | null> {
  return new Promise((resolve) => {
    execFile('pi', ['--version'], { timeout: 15_000 }, (error, stdout) =>
      resolve(error ? null : stdout.trim()),
    )
  })
}

// First-party admin routes reject CustomUserUi tokens from plain logins.
// redirect_uri must match backend [frontend].url, which is the tunnel origin in live runs.
async function adminApiViaFirstPartyLogin(tunnelOrigin: string): Promise<APIRequestContext> {
  const redirectUri = `${tunnelOrigin}/callback`
  const pkce = generatePKCEPair()
  const state = crypto.randomUUID()

  const authorize = await oauthAuthorize(LOCAL_BASE_URL, REALM_ID, {
    client_id: DEMO_ADMIN_CLIENT_ID,
    redirect_uri: redirectUri,
    state,
    code_challenge: pkce.code_challenge,
  })
  if (authorize.status !== 302) {
    throw new Error(`first-party authorize bootstrap failed: HTTP ${authorize.status}`)
  }

  const loginResponse = await fetch(`${LOCAL_BASE_URL}/api/auth/${REALM_ID}/login`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({
      clientId: DEMO_ADMIN_CLIENT_ID,
      email: DEMO_ADMIN.email,
      password: DEMO_ADMIN.password,
      oauthClientId: DEMO_ADMIN_CLIENT_ID,
      redirectUri,
      state,
    }),
  })
  if (!loginResponse.ok) {
    throw new Error(`first-party login failed: HTTP ${loginResponse.status}`)
  }
  const redirectTo = ((await loginResponse.json()) as { redirectTo?: string }).redirectTo ?? ''
  const authCode = new URL(redirectTo).searchParams.get('code')
  if (!authCode) {
    throw new Error('first-party login returned no code in redirectTo')
  }

  const tokens = await oauthTokenExchange(LOCAL_BASE_URL, REALM_ID, {
    grant_type: 'authorization_code',
    code: authCode,
    redirect_uri: redirectUri,
    client_id: DEMO_ADMIN_CLIENT_ID,
    code_verifier: pkce.code_verifier,
  })
  if (!('access_token' in tokens)) {
    throw new Error(`first-party token exchange failed: ${JSON.stringify(tokens)}`)
  }
  return createBearerApiContext(tokens.access_token)
}

test.describe('[Live][External MCP] US-MSA-003: real client (pi) full chain', () => {
  let server: ExternalMcpServerHandle
  let agentDir: string
  let tunnelUrl: string
  let adminApi: APIRequestContext
  let versionRecord: string
  let restoreMcpClient: (() => Promise<void>) | null = null

  // Built-in herald-mcp seeds disabled (migration 0001); enable only for this run.
  async function ensureBuiltinMcpClientEnabled(): Promise<void> {
    const listResponse = await adminApi.get(`${LOCAL_BASE_URL}/api/client`)
    if (!listResponse.ok()) {
      throw new Error(`client app list failed: HTTP ${listResponse.status()}`)
    }
    const body = (await listResponse.json()) as { items?: Array<{ id: string; clientId: string; enabled: boolean }> }
    const target = body.items?.find((item) => item.clientId === 'herald-mcp')
    if (!target) {
      throw new Error('built-in herald-mcp client not found in the realm')
    }
    if (target.enabled) return
    const update = await adminApi.put(`${LOCAL_BASE_URL}/api/client/${target.id}`, {
      data: { enabled: true },
    })
    if (!update.ok()) {
      throw new Error(`herald-mcp enable failed: HTTP ${update.status()} ${await update.text()}`)
    }
    const appId = target.id
    restoreMcpClient = async () => {
      await adminApi.put(`${LOCAL_BASE_URL}/api/client/${appId}`, { data: { enabled: false } }).catch(() => undefined)
    }
  }

  test.beforeEach(async () => {
    test.setTimeout((LOGIN_TIMEOUT_SECONDS + 300) * 1000)

    const version = await getPiVersion()
    test.skip(!version, 'pi CLI not found on PATH')

    tunnelUrl = await ensureLiveTunnel(8081)

    versionRecord = version!
    console.log(`[live] pi --version → ${versionRecord}`)

    server = await startExternalMcpServerGateway({
      realmId: REALM_ID,
      publicBaseUrl: tunnelUrl,
      advertisedScopes: ['notes:read'],
    })
    console.log(`[live] reference server: resource=${server.resourceUri} issuer=${server.authServerIssuer}`)

    adminApi = await adminApiViaFirstPartyLogin(tunnelUrl)
    await ensureBuiltinMcpClientEnabled()
    await cleanupExternalMcpWhitelistByUri(adminApi, server.resourceUri).catch(() => undefined)
    await seedExternalMcpWhitelistEntry(adminApi, REALM_ID, {
      resourceUri: server.resourceUri,
      displayName: 'Live Real-Client Demo Server',
      scopes: ['notes:read'],
    })

    const metadataResponse = await fetch(
      `${tunnelUrl}/.well-known/oauth-authorization-server/api/oauth/${REALM_ID}`,
    )
    const metadata = (await metadataResponse.json()) as { issuer?: string }
    console.log(`[live] AS metadata issuer through tunnel → ${metadata.issuer}`)
    expect(
      metadata.issuer,
      'backend still advertises a non-tunnel issuer: set backend/config/demo.toml [frontend] url to the tunnel URL and restart the demo backend',
    ).toBe(server.authServerIssuer)

    // Fresh agent-dir keeps MCP/OAuth state empty; copy only provider auth.json.
    agentDir = await mkdtemp(path.join(os.tmpdir(), 'pi-msa-live-'))
    const providerAuth = path.join(os.homedir(), '.pi', 'agent', 'auth.json')
    if (existsSync(providerAuth)) {
      copyFileSync(providerAuth, path.join(agentDir, 'auth.json'))
    }
  })

  test.afterEach(async () => {
    if (restoreMcpClient) {
      await restoreMcpClient()
      restoreMcpClient = null
    }
    if (adminApi) {
      await cleanupExternalMcpWhitelistByUri(adminApi, server?.resourceUri ?? '').catch((error) => {
        console.error('[live] whitelist cleanup failed:', error)
      })
      await adminApi.dispose().catch(() => undefined)
    }
    if (server) await server.stop()
    if (agentDir) await rm(agentDir, { recursive: true, force: true }).catch(() => undefined)
    stopLiveTunnel()
  })

  test('US-MSA-003 S1 + US-MSA-004 S1: pi completes discovery, client registration, browser authorization, and tool calls', async ({ page }) => {
    test.setTimeout((LOGIN_TIMEOUT_SECONDS + 420) * 1000)

    await test.step('Register the server in a fresh pi configuration', async () => {
      const add = await runPi(
        ['--agent-dir', agentDir, 'mcp', 'add', SERVER_NAME, '--url', `${server.resourceUri}`],
        { timeoutMs: 60_000 },
      )
      expect(add.code, `pi mcp add failed: ${add.stderr}`).toBe(0)
    })

    await test.step('pi starts OAuth and the browser login + consent complete it', async () => {
      const loginPromise = runPi(
        ['--agent-dir', agentDir, 'mcp', 'login', SERVER_NAME, '--timeout', String(LOGIN_TIMEOUT_SECONDS)],
        { timeoutMs: (LOGIN_TIMEOUT_SECONDS + 60) * 1000 },
      )

      // pi pre-fetches /authorize, which consumes the state under Herald's replay guard.
      // Enter at the captured 302 consent URL instead of hitting /authorize again.
      const consentUrl = await waitForCapturedAuthorizeRedirect(server, 60_000)
      console.log(`[live] entering at captured consent URL: ${consentUrl}`)

      // Budget covers Vite dev SPA cold boot (~55-90s over the tunnel) + client redirect to login.
      await page.context().setExtraHTTPHeaders({ 'ngrok-skip-browser-warning': 'herald-demo' })
      const entryUrl = consentUrl.startsWith('http')
        ? consentUrl
        : `${tunnelUrl}${consentUrl}`
      await page.goto(entryUrl, { waitUntil: 'domcontentloaded', timeout: 180_000 })

      await expect(page.getByTestId('login-card')).toBeVisible({ timeout: 180_000 })
      await page.getByTestId('email-input').fill(DEMO_ADMIN.email)
      await page.getByTestId('password-input').fill(DEMO_ADMIN.password)
      await page.getByTestId('login-submit-button').click()

      const reconsent = page.getByTestId('login-reconsent-view')
      if (await reconsent.waitFor({ state: 'visible', timeout: 10_000 }).then(() => true).catch(() => false)) {
        await page.getByTestId('login-agree-and-continue-button').click()
      }

      // Login with OAuth continuation may mint the code directly (deemed consent) or show the card.
      const consentCard = page.getByTestId('oauth-consent-card')
      if (await consentCard.waitFor({ state: 'visible', timeout: 30_000 }).then(() => true).catch(() => false)) {
        await expect(page.getByTestId('oauth-consent-resource-uri')).toContainText('/external-mcp')
        await page.getByTestId('device-authorize-button').click()
      }

      await expect(page.getByRole('heading', { name: 'Authentication successful' })).toBeVisible({
        timeout: 60_000,
      })

      const login = await loginPromise
      console.log(`[live] pi mcp login exit=${login.code}`)
      expect(login.code, `pi mcp login failed: ${login.stderr}`).toBe(0)
    })

    await test.step('The authenticated session lists the reference server tools', async () => {
      const list = await runPi(['--agent-dir', agentDir, 'mcp', 'list', '--json'], { timeoutMs: 120_000 })
      expect(list.code, `pi mcp list failed: ${list.stderr}`).toBe(0)
      console.log(`[live] pi mcp list --json → ${list.stdout.slice(0, 2000)}`)
      expect(list.stdout).toContain(SERVER_NAME)
      expect(list.stdout).toContain('echo_token_claims')
    })

    await test.step('The model invokes echo_token_claims on the external server', async () => {
      const invocation = await runPi(
        [
          '--agent-dir',
          agentDir,
          '--no-session',
          '-p',
          `Call the echo_token_claims tool of the ${SERVER_NAME} MCP server and print its result verbatim.`,
        ],
        { timeoutMs: 240_000 },
      )
      console.log(`[live] pi -p exit=${invocation.code}`)
      console.log(`[live] pi -p output → ${invocation.stdout.slice(0, 2000)}`)
      expect(invocation.code, `pi -p failed (is pi authenticated with a model provider? stderr follows):\n${invocation.stderr}`).toBe(0)
    })

    await test.step('The reference server recorded a fully verified real-client chain', async () => {
      await expect
        .poll(
          async () => {
            const records = await fetchExternalMcpVerifications(server)
            return records.filter(
              (record) =>
                record.result === 'ok' &&
                record.claims?.iss === server.authServerIssuer &&
                record.claims?.aud === server.resourceUri &&
                typeof record.claims?.client_id === 'string' &&
                record.claims.client_id.length > 0 &&
                typeof record.claims?.sub === 'string' &&
                record.claims.sub.length > 0,
            ).length
          },
          { timeout: 60_000 },
        )
        .toBeGreaterThan(0)

      const records = await fetchExternalMcpVerifications(server)
      const toolRecord = records.find((record) => record.tool === 'echo_token_claims')
      expect(toolRecord, 'echo_token_claims execution record missing').toBeTruthy()
      expect(toolRecord!.result).toBe('ok')

      const okRecords = records.filter((record) => record.result === 'ok')
      console.log('[live] verification evidence:')
      for (const record of okRecords.slice(-5)) {
        console.log(
          `  ${record.ts} tool=${record.tool ?? '-'} sub=${record.claims?.sub} client_id=${record.claims?.client_id}`,
        )
      }
      console.log(`[live] tunnel=${tunnelUrl} pi=${versionRecord}`)
    })
  })
})
