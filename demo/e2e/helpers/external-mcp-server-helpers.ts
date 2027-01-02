/** Lifecycle helpers for the test-local external MCP server fixture. */

import { spawn, execFileSync, type ChildProcess } from 'node:child_process'
import { fileURLToPath } from 'node:url'
import path from 'node:path'
import * as fs from 'node:fs'
import { BASE_URL } from './environment-setup'

const DEMO_DIR = path.resolve(fileURLToPath(new URL('../..', import.meta.url)))

// RFC 2606 reserved domain: whitelist validates the string without fetching DNS.
export const EXT_MCP_LOCAL_RESOURCE_URI = 'https://demo-external-mcp.example.com/external-mcp'

const EXT_MCP_DEFAULT_PORT = 8081

const NGROK_INSPECTOR_URL = 'http://127.0.0.1:4040'

export interface ExternalMcpServerHandle {
  mode: 'local' | 'gateway'
  port: number
  localBaseUrl: string
  resourceUri: string
  authServerIssuer: string
  stop: () => Promise<void>
}

export interface StartLocalOptions {
  realmId: string
  port?: number
}

export interface StartGatewayOptions {
  realmId: string
  publicBaseUrl: string
  port?: number
  advertisedScopes?: string[]
}

export async function startExternalMcpServerLocal(options: StartLocalOptions): Promise<ExternalMcpServerHandle> {
  const port = options.port ?? EXT_MCP_DEFAULT_PORT
  const realmId = options.realmId
  return startServer({
    mode: 'local',
    port,
    resourceUri: EXT_MCP_LOCAL_RESOURCE_URI,
    authServerIssuer: `${BASE_URL.replace(/\/$/, '')}/api/oauth/${realmId}`,
    jwksUrl: `http://localhost:8080/api/oauth/${realmId}/.well-known/jwks.json`,
  })
}

export async function startExternalMcpServerGateway(options: StartGatewayOptions): Promise<ExternalMcpServerHandle> {
  const port = options.port ?? EXT_MCP_DEFAULT_PORT
  const publicBase = options.publicBaseUrl.replace(/\/$/, '')
  const realmId = options.realmId
  return startServer({
    mode: 'gateway',
    port,
    resourceUri: `${publicBase}/external-mcp`,
    authServerIssuer: `${publicBase}/api/oauth/${realmId}`,
    jwksUrl: `http://localhost:8080/api/oauth/${realmId}/.well-known/jwks.json`,
    proxyBackend: 'http://localhost:8080',
    proxyFrontend: 'http://localhost:3000',
    scopes: options.advertisedScopes,
  })
}

async function startServer(config: {
  mode: 'local' | 'gateway'
  port: number
  resourceUri: string
  authServerIssuer: string
  jwksUrl: string
  proxyBackend?: string
  proxyFrontend?: string
  scopes?: string[]
}): Promise<ExternalMcpServerHandle> {
  const env: Record<string, string> = {
    ...(process.env as Record<string, string>),
    EXT_MCP_MODE: config.mode,
    EXT_MCP_PORT: String(config.port),
    EXT_MCP_RESOURCE_URI: config.resourceUri,
    EXT_MCP_AUTH_SERVER_ISSUER: config.authServerIssuer,
    EXT_MCP_JWKS_URL: config.jwksUrl,
  }
  if (config.scopes && config.scopes.length > 0) {
    env.EXT_MCP_SCOPES = config.scopes.join(',')
  }
  if (config.proxyBackend) env.EXT_MCP_PROXY_BACKEND = config.proxyBackend
  if (config.proxyFrontend) env.EXT_MCP_PROXY_FRONTEND = config.proxyFrontend

  // Windows resolves npm shims as .cmd batch files, and Node (CVE-2024-27980
  // fix) refuses spawning those without a shell — plain spawn('npx') fails
  // with ENOENT/EINVAL. shell:true resolves npx.cmd on win32, no-op elsewhere.
  const child = spawn('npx', ['tsx', 'e2e/fixtures/external-mcp-server.ts'], {
    cwd: DEMO_DIR,
    env,
    stdio: ['ignore', 'pipe', 'pipe'],
    shell: process.platform === 'win32',
  })

  const startupErrors: string[] = []
  child.stderr?.on('data', (chunk: Buffer) => {
    const text = chunk.toString().trim()
    if (text) startupErrors.push(text)
  })
  child.stdout?.on('data', (chunk: Buffer) => {
    const text = chunk.toString().trim()
    if (text) console.log(`[external-mcp-server] ${text}`)
  })

  const localBaseUrl = `http://127.0.0.1:${config.port}`
  try {
    await waitForPrm(localBaseUrl, config.resourceUri)
  } catch (error) {
    await killChild(child)
    const detail = startupErrors.length > 0 ? `\nstderr:\n  ${startupErrors.join('\n  ')}` : ''
    throw new Error(
      `[external-mcp-server] failed to become ready on ${localBaseUrl}: ${error instanceof Error ? error.message : String(error)}${detail}`,
      { cause: error },
    )
  }

  return {
    mode: config.mode,
    port: config.port,
    localBaseUrl,
    resourceUri: config.resourceUri,
    authServerIssuer: config.authServerIssuer,
    stop: () => killChild(child),
  }
}

async function waitForPrm(baseUrl: string, expectedResource: string, timeoutMs = 15_000): Promise<void> {
  const deadline = Date.now() + timeoutMs
  let lastError = 'unknown error'
  while (Date.now() < deadline) {
    try {
      const response = await fetch(`${baseUrl}/.well-known/oauth-protected-resource`)
      if (response.ok) {
        const body = (await response.json()) as { resource?: string }
        if (body.resource === expectedResource) return
        lastError = `PRM resource mismatch: ${JSON.stringify(body)}`
      } else {
        lastError = `PRM status ${response.status}`
      }
    } catch (error) {
      lastError = error instanceof Error ? error.message : String(error)
    }
    await new Promise((resolve) => setTimeout(resolve, 250))
  }
  throw new Error(`PRM not ready: ${lastError}`)
}

async function killChild(child: ChildProcess): Promise<void> {
  if (child.exitCode !== null) return
  if (process.platform === 'win32' && child.pid !== undefined) {
    // With shell:true the shell is the direct child; signaling only it leaves
    // the npx→node fixture tree running. taskkill /T ends the whole tree.
    const killed = spawn('taskkill', ['/PID', String(child.pid), '/T', '/F'], {
      stdio: 'ignore',
    })
    await new Promise<void>((resolve) => killed.once('exit', () => resolve()))
    return
  }
  child.kill('SIGTERM')
  await new Promise<void>((resolve) => {
    const timer = setTimeout(() => {
      child.kill('SIGKILL')
      resolve()
    }, 3000)
    child.once('exit', () => {
      clearTimeout(timer)
      resolve()
    })
  })
}

async function readNgrokTunnelUrl(): Promise<string> {
  const response = await fetch(`${NGROK_INSPECTOR_URL}/api/tunnels`)
  if (!response.ok) {
    throw new Error(`ngrok inspector returned ${response.status}`)
  }
  const body = (await response.json()) as { tunnels?: Array<{ name: string; public_url: string; proto: string }> }
  const tunnel = body.tunnels?.find((entry) => entry.proto === 'https' || entry.public_url.startsWith('https://'))
  if (!tunnel) {
    throw new Error('no https tunnel found in ngrok inspector')
  }
  return tunnel.public_url.replace(/\/$/, '')
}

const NGROK_CONTAINER = 'herald-ngrok'
const NGROK_IMAGE = 'ngrok/ngrok:3'

function readNgrokEnvFile(): { authtoken?: string; domain?: string } {
  try {
    const raw = fs.readFileSync(path.join(DEMO_DIR, '.env.demo'), 'utf8')
    const result: { authtoken?: string; domain?: string } = {}
    for (const line of raw.split('\n')) {
      const match = line.match(/^\s*(NGROK_AUTHTOKEN|NGROK_DOMAIN)\s*=\s*(.+?)\s*$/)
      if (!match) continue
      if (match[1] === 'NGROK_AUTHTOKEN') result.authtoken = match[2]
      if (match[1] === 'NGROK_DOMAIN') result.domain = match[2]
    }
    return result
  } catch {
    return {}
  }
}

function dockerExec(args: string[]): { code: number; stdout: string; stderr: string } {
  try {
    const stdout = execFileSync('docker', args, { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] })
    return { code: 0, stdout, stderr: '' }
  } catch (error) {
    const err = error as { status?: number; stdout?: string; stderr?: string; message: string }
    return { code: err.status ?? 1, stdout: err.stdout ?? '', stderr: err.stderr ?? err.message }
  }
}

// Uses --network host because bridge-mode host.docker.internal is blocked on firewalled hosts.
export async function ensureLiveTunnel(port: number): Promise<string> {
  const { authtoken, domain } = readNgrokEnvFile()
  if (!authtoken) {
    throw new Error('NGROK_AUTHTOKEN not set in demo/.env.demo')
  }

  const inspect = dockerExec([
    'inspect', '-f', '{{.HostConfig.NetworkMode}} {{.State.Running}}', NGROK_CONTAINER,
  ])
  const [networkMode, isRunning] = inspect.code === 0 ? inspect.stdout.trim().split(/\s+/) : ['', '']
  if (networkMode !== 'host' || isRunning !== 'true') {
    dockerExec(['rm', '-f', NGROK_CONTAINER])
    const start = dockerExec([
      'run', '-d', '--name', NGROK_CONTAINER, '--network', 'host',
      '-e', `NGROK_AUTHTOKEN=${authtoken}`,
      NGROK_IMAGE,
      'http', '--log=stdout',
      ...(domain ? ['--url', domain] : []),
      `http://127.0.0.1:${port}`,
    ])
    if (start.code !== 0) {
      throw new Error(`failed to start host-network ngrok container: ${start.stderr.trim()}`)
    }
  }

  const deadline = Date.now() + 30_000
  let lastError = 'inspector not reachable'
  while (Date.now() < deadline) {
    try {
      return await readNgrokTunnelUrl()
    } catch (error) {
      lastError = error instanceof Error ? error.message : String(error)
    }
    await new Promise((resolve) => setTimeout(resolve, 1000))
  }
  throw new Error(`ngrok agent did not publish a tunnel: ${lastError}`)
}

// Close tunnel after runs so demo internal endpoints do not stay publicly reachable.
export function stopLiveTunnel(): void {
  dockerExec(['rm', '-f', NGROK_CONTAINER])
}

export interface ExternalMcpVerificationRecord {
  ts: string
  result: 'ok' | 'rejected'
  reason?: string
  claims?: {
    iss?: string
    sub?: string
    aud?: string | string[]
    client_id?: string
    scope?: string
    iat?: number
    exp?: number
  }
  tool?: string
}

export async function fetchExternalMcpVerifications(
  handle: ExternalMcpServerHandle,
): Promise<ExternalMcpVerificationRecord[]> {
  const response = await fetch(`${handle.localBaseUrl}/__demo/verifications`)
  if (!response.ok) {
    throw new Error(`verifications endpoint returned ${response.status}`)
  }
  const body = (await response.json()) as { items: ExternalMcpVerificationRecord[] }
  return body.items
}

export async function waitForCapturedAuthorizeRedirect(
  handle: ExternalMcpServerHandle,
  timeoutMs = 30_000,
): Promise<string> {
  const deadline = Date.now() + timeoutMs
  while (Date.now() < deadline) {
    try {
      const response = await fetch(`${handle.localBaseUrl}/__demo/last-authorize-redirect`)
      if (response.ok) {
        const body = (await response.json()) as { location?: string } | null
        if (body?.location) return body.location
      }
    } catch {
      /* retry */
    }
    await new Promise((resolve) => setTimeout(resolve, 500))
  }
  throw new Error('no authorize redirect was captured on the gateway in time')
}
