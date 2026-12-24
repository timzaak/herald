/**
 * PKCE (RFC 7636) helpers for the FirstParty login (design §4.4): generate a
 * verifier + S256 challenge, seed `/authorize`, then exchange the `code` from
 * the login `redirectTo` via `performPkceTokenExchange`. Web Crypto based.
 */

/** Unreserved URL-safe alphabet per RFC 7636 §4.1. */
const PKCE_CHARSET = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~'

/** 64 chars from the unreserved set (≈384 bits of entropy; RFC 7636 §4.1 wants 43–128). */
export function generateCodeVerifier(size: number = 64): string {
  const randomValues = new Uint32Array(size)
  crypto.getRandomValues(randomValues)
  let verifier = ''
  for (let i = 0; i < size; i++) {
    verifier += PKCE_CHARSET[randomValues[i] % PKCE_CHARSET.length]
  }
  return verifier
}

/** S256 `code_challenge` = BASE64URL(SHA-256(verifier)) (RFC 7636 §4.2). */
export async function computeCodeChallenge(verifier: string): Promise<string> {
  const encoder = new TextEncoder()
  const digest = await crypto.subtle.digest('SHA-256', encoder.encode(verifier))
  return base64UrlEncode(new Uint8Array(digest))
}

export async function generatePkcePair(): Promise<{
  codeVerifier: string
  codeChallenge: string
}> {
  const codeVerifier = generateCodeVerifier()
  const codeChallenge = await computeCodeChallenge(codeVerifier)
  return { codeVerifier, codeChallenge }
}

/** Random opaque `state` for CSRF protection: 32 hex chars (128 bits). */
export function generateStateToken(): string {
  const bytes = new Uint8Array(16)
  crypto.getRandomValues(bytes)
  return Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('')
}

/**
 * Extract the OAuth `code`/`state` from a login `redirectTo`
 * (`{redirect_uri}?code=...&state=...`); `null` when there is no `code`.
 */
export function extractAuthorizationCode(redirectTo: string): {
  code: string
  state: string | null
} | null {
  try {
    const url = new URL(
      redirectTo,
      typeof window !== 'undefined' ? window.location.origin : 'http://localhost'
    )
    const code = url.searchParams.get('code')
    if (!code) return null
    return { code, state: url.searchParams.get('state') }
  } catch {
    return null
  }
}

/** BASE64URL-encode (no padding) per RFC 4648 §5. Browser-only (`btoa`). */
function base64UrlEncode(bytes: Uint8Array): string {
  let binary = ''
  for (let i = 0; i < bytes.length; i++) {
    binary += String.fromCharCode(bytes[i])
  }
  const base64 = btoa(binary)
  return base64.replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '')
}
