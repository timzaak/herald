/** Reference external MCP server fixture (US-MSA-004); spawned via `tsx`. */

import * as http from 'node:http'
import { McpServer } from '@modelcontextprotocol/server'
import { NodeStreamableHTTPServerTransport } from '@modelcontextprotocol/node'
import { createRemoteJWKSet, jwtVerify, decodeJwt } from 'jose'
import type { IncomingMessage, ServerResponse } from 'node:http'

const MODE = process.env.EXT_MCP_MODE ?? 'local'
const PORT = Number(process.env.EXT_MCP_PORT ?? 8081)
const RESOURCE_URI = requiredEnv('EXT_MCP_RESOURCE_URI')
const AUTH_SERVER_ISSUER = requiredEnv('EXT_MCP_AUTH_SERVER_ISSUER')
const JWKS_URL = requiredEnv('EXT_MCP_JWKS_URL')
const PROXY_BACKEND = process.env.EXT_MCP_PROXY_BACKEND
const PROXY_FRONTEND = process.env.EXT_MCP_PROXY_FRONTEND
// Herald refuses scope-less external authorizations; clients like pi rely on this hint.
const SCOPES_SUPPORTED = (process.env.EXT_MCP_SCOPES ?? '')
  .split(',')
  .map((entry) => entry.trim())
  .filter(Boolean)

if (MODE !== 'local' && MODE !== 'gateway') {
  fail(`EXT_MCP_MODE must be "local" or "gateway", got ${JSON.stringify(MODE)}`)
}
if (MODE === 'gateway' && (!PROXY_BACKEND || !PROXY_FRONTEND)) {
  fail('gateway mode requires EXT_MCP_PROXY_BACKEND and EXT_MCP_PROXY_FRONTEND')
}

function requiredEnv(name: string): string {
  const value = process.env[name]
  if (!value) fail(`missing required env ${name}`)
  return value
}

function fail(message: string): never {
  console.error(`[external-mcp-server] ${message}`)
  process.exit(1)
}

interface VerifiedClaims {
  iss: string
  sub: string
  aud: string | string[]
  client_id?: string
  scope?: string
  iat?: number
  exp?: number
}

interface VerificationRecord {
  ts: string
  result: 'ok' | 'rejected'
  reason?: string
  claims?: VerifiedClaims
  tool?: string
}

// Caches JWKS and re-fetches on unknown kid to match Herald rotation overlap (US-MSA-004 S2).
const remoteJWKS = createRemoteJWKSet(new URL(JWKS_URL))

const verifications: VerificationRecord[] = []
const MAX_VERIFICATIONS = 500

function recordVerification(entry: VerificationRecord): void {
  verifications.push(entry)
  if (verifications.length > MAX_VERIFICATIONS) {
    verifications.splice(0, verifications.length - MAX_VERIFICATIONS)
  }
}

async function verifyBearer(authorization: string | undefined): Promise<VerifiedClaims> {
  if (!authorization?.startsWith('Bearer ')) {
    const reason = 'missing bearer token'
    recordVerification({ ts: new Date().toISOString(), result: 'rejected', reason })
    throw new VerificationError(reason)
  }
  const token = authorization.slice('Bearer '.length)
  try {
    const { payload } = await jwtVerify(token, remoteJWKS, {
      issuer: AUTH_SERVER_ISSUER,
      audience: RESOURCE_URI,
      algorithms: ['RS256'],
    })
    const claims = payload as unknown as VerifiedClaims
    recordVerification({ ts: new Date().toISOString(), result: 'ok', claims })
    return claims
  } catch (error) {
    let claims: VerifiedClaims | undefined
    try {
      claims = decodeJwt(token) as unknown as VerifiedClaims
    } catch {
      claims = undefined
    }
    const reason = error instanceof Error ? error.message : String(error)
    recordVerification({ ts: new Date().toISOString(), result: 'rejected', reason, claims })
    throw new VerificationError(reason)
  }
}

class VerificationError extends Error {}

function buildMcpServer(claims: VerifiedClaims): McpServer {
  const server = new McpServer(
    { name: 'herald-demo-external-mcp', version: '0.1.0' },
    { instructions: `Reference external MCP server bound to resource ${RESOURCE_URI}.` },
  )

  server.registerTool(
    'echo_token_claims',
    {
      description:
        'Returns the verified JWT claims this server derived locally from the bearer token (no introspection).',
    },
    async () => ({
      content: [
        {
          type: 'text' as const,
          text: JSON.stringify(
            {
              iss: claims.iss,
              sub: claims.sub,
              aud: claims.aud,
              client_id: claims.client_id ?? null,
              scope: claims.scope ?? '',
              iat: claims.iat ?? null,
              exp: claims.exp ?? null,
            },
            null,
            2,
          ),
        },
      ],
    }),
  )

  server.registerTool(
    'get_notes',
    {
      description:
        'Returns demo notes. Requires the notes:read scope on the access token (entry-scope ↔ grant linkage demo).',
    },
    async () => {
      const scopes = (claims.scope ?? '').split(/\s+/).filter(Boolean)
      if (!scopes.includes('notes:read')) {
        return {
          isError: true,
          content: [
            {
              type: 'text' as const,
              text: `insufficient_token_scope: notes:read not granted (token scopes: [${scopes.join(', ')}])`,
            },
          ],
        }
      }
      return {
        content: [
          {
            type: 'text' as const,
            text: JSON.stringify(
              {
                notes: [
                  { id: 1, title: 'Herald demo note', body: 'Issued by the external MCP reference server.' },
                  { id: 2, title: 'Audience-bound', body: 'This payload is only reachable with a token whose aud matches this resource.' },
                ],
              },
              null,
              2,
            ),
          },
        ],
      }
    },
  )

  return server
}

const PRM_PATHS = new Set([
  '/.well-known/oauth-protected-resource',
  '/.well-known/oauth-protected-resource/external-mcp',
])

const MCP_ENDPOINT_PATH = '/external-mcp'

function servePrm(res: ServerResponse): void {
  const body = JSON.stringify({
    resource: RESOURCE_URI,
    authorization_servers: [AUTH_SERVER_ISSUER],
    ...(SCOPES_SUPPORTED.length > 0 ? { scopes_supported: SCOPES_SUPPORTED } : {}),
  })
  res.writeHead(200, { 'Content-Type': 'application/json' })
  res.end(body)
}

function unauthorized(res: ServerResponse, reason: string): void {
  res.writeHead(401, {
    'WWW-Authenticate': `Bearer error="invalid_token", error_description=${JSON.stringify(reason)}`,
    'Content-Type': 'application/json',
  })
  res.end(JSON.stringify({ error: 'invalid_token', error_description: reason }))
}

// Fresh server + transport per POST lets tool closures capture verified claims safely.
async function handleMcpPost(req: IncomingMessage, res: ServerResponse): Promise<void> {
  let claims: VerifiedClaims
  try {
    claims = await verifyBearer(req.headers.authorization)
  } catch (error) {
    if (error instanceof VerificationError) {
      unauthorized(res, error.message)
      return
    }
    throw error
  }

  const rawBody = await readBody(req)
  let parsedBody: unknown
  try {
    parsedBody = JSON.parse(rawBody)
  } catch {
    res.writeHead(400, { 'Content-Type': 'application/json' })
    res.end(JSON.stringify({ jsonrpc: '2.0', error: { code: -32700, message: 'Parse error' }, id: null }))
    return
  }

  const toolName = extractCalledToolName(parsedBody)
  if (toolName) {
    const latest = verifications[verifications.length - 1]
    if (latest && latest.result === 'ok') latest.tool = toolName
  }

  const server = buildMcpServer(claims)
  const transport = new NodeStreamableHTTPServerTransport({ sessionIdGenerator: undefined })
  await server.connect(transport)
  await transport.handleRequest(req, res, parsedBody)
  server.close().catch(() => undefined)
}

function extractCalledToolName(body: unknown): string | undefined {
  const messages = Array.isArray(body) ? body : [body]
  for (const message of messages) {
    if (
      typeof message === 'object' &&
      message !== null &&
      (message as { method?: unknown }).method === 'tools/call'
    ) {
      const name = (message as { params?: { name?: unknown } }).params?.name
      if (typeof name === 'string') return name
    }
  }
  return undefined
}

function readBody(req: IncomingMessage): Promise<string> {
  return new Promise((resolve, reject) => {
    const chunks: Buffer[] = []
    req.on('data', (chunk: Buffer) => chunks.push(chunk))
    req.on('end', () => resolve(Buffer.concat(chunks).toString('utf8')))
    req.on('error', reject)
  })
}

const HOP_BY_HOP_HEADERS = new Set([
  'connection',
  'keep-alive',
  'proxy-authenticate',
  'proxy-authorization',
  'te',
  'trailer',
  'transfer-encoding',
  'upgrade',
])

// Captured so tests can bypass Herald's state replay guard after clients pre-fetch /authorize.
let lastAuthorizeRedirect: { url: string; location: string; ts: string } | null = null

function proxyTo(req: IncomingMessage, res: ServerResponse, target: string): void {
  const targetUrl = new URL(target)
  const headers: http.OutgoingHttpHeaders = {}
  for (const [name, value] of Object.entries(req.headers)) {
    if (value === undefined || HOP_BY_HOP_HEADERS.has(name.toLowerCase())) continue
    headers[name] = value
  }
  // Preserve original Host so backend redirects stay on the public tunnel origin.
  headers.host = req.headers.host ?? targetUrl.host

  const proxyReq = http.request(
    {
      hostname: targetUrl.hostname,
      port: targetUrl.port,
      method: req.method,
      path: req.url,
      headers,
    },
    (proxyRes) => {
      const responseHeaders: http.OutgoingHttpHeaders = {}
      for (const [name, value] of Object.entries(proxyRes.headers)) {
        if (value !== undefined && !HOP_BY_HOP_HEADERS.has(name.toLowerCase())) {
          responseHeaders[name] = value
        }
      }
      if (
        req.method === 'GET' &&
        (req.url ?? '').includes('/authorize') &&
        (proxyRes.statusCode === 302 || proxyRes.statusCode === 303) &&
        typeof proxyRes.headers.location === 'string'
      ) {
        lastAuthorizeRedirect = {
          url: req.url ?? '',
          location: proxyRes.headers.location,
          ts: new Date().toISOString(),
        }
      }
      res.writeHead(proxyRes.statusCode ?? 502, responseHeaders)
      proxyRes.pipe(res)
    },
  )
  proxyReq.on('error', (error) => {
    console.error(`[external-mcp-server] proxy error (${target}${req.url}):`, error.message)
    if (!res.headersSent) {
      res.writeHead(502, { 'Content-Type': 'text/plain' })
    }
    res.end('bad gateway')
  })
  req.pipe(proxyReq)
}

const server = http.createServer((req, res) => {
  const path = (req.url ?? '/').split('?')[0]

  if (req.method === 'GET' && PRM_PATHS.has(path)) {
    servePrm(res)
    return
  }

  if (req.method === 'GET' && path === '/__demo/verifications') {
    res.writeHead(200, { 'Content-Type': 'application/json' })
    res.end(JSON.stringify({ items: verifications }))
    return
  }

  if (req.method === 'GET' && path === '/__demo/last-authorize-redirect') {
    res.writeHead(200, { 'Content-Type': 'application/json' })
    res.end(JSON.stringify(lastAuthorizeRedirect))
    return
  }

  if (path === MCP_ENDPOINT_PATH) {
    if (req.method !== 'POST') {
      res.writeHead(405, { Allow: 'POST', 'Content-Type': 'application/json' })
      res.end(
        JSON.stringify({
          jsonrpc: '2.0',
          error: { code: -32000, message: 'Method not allowed.' },
          id: null,
        }),
      )
      return
    }
    handleMcpPost(req, res).catch((error) => {
      console.error('[external-mcp-server] MCP POST handling failed:', error)
      if (!res.headersSent) {
        res.writeHead(500, { 'Content-Type': 'application/json' })
      }
      res.end(JSON.stringify({ error: 'internal error' }))
    })
    return
  }

  if (MODE === 'gateway') {
    const target = path.startsWith('/api/') ? PROXY_BACKEND! : PROXY_FRONTEND!
    proxyTo(req, res, target)
    return
  }

  res.writeHead(404, { 'Content-Type': 'application/json' })
  res.end(JSON.stringify({ error: 'not found' }))
})

server.listen(PORT, '127.0.0.1', () => {
  console.log(
    `[external-mcp-server] listening on http://127.0.0.1:${PORT} (mode=${MODE}, resource=${RESOURCE_URI}, issuer=${AUTH_SERVER_ISSUER})`,
  )
})

process.on('SIGTERM', () => {
  server.close(() => process.exit(0))
  setTimeout(() => process.exit(0), 2000).unref()
})
