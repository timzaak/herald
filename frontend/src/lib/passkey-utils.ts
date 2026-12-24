/**
 * Pure WebAuthn / passkey helpers (no React dependency). Bridge between the
 * backend's JSON-serialised WebAuthn options (camelCase, unpadded base64url
 * binary fields — webauthn-rs W3C JSON encoding) and `navigator.credentials`.
 */

/** SSR-safe: `false` off-browser so callers can hide passkey UI without crashing. */
export function isWebAuthnSupported(): boolean {
  return typeof window !== 'undefined' && 'PublicKeyCredential' in window
}

/** Decode unpadded base64url (WebAuthn wire format) into an ArrayBuffer. */
export function base64urlToBuffer(value: string): ArrayBuffer {
  const base64 = value.replace(/-/g, '+').replace(/_/g, '/')
  const padded = base64.length % 4 === 0 ? base64 : base64 + '='.repeat(4 - (base64.length % 4))
  const binary = atob(padded)
  const bytes = new Uint8Array(binary.length)
  for (let i = 0; i < binary.length; i++) {
    bytes[i] = binary.charCodeAt(i)
  }
  return bytes.buffer
}

/** Encode as unpadded base64url for the backend's WebAuthn request DTOs. */
export function bufferToBase64url(value: ArrayBuffer | Uint8Array): string {
  const bytes = value instanceof Uint8Array ? value : new Uint8Array(value)
  let binary = ''
  for (let i = 0; i < bytes.byteLength; i++) {
    binary += String.fromCharCode(bytes[i])
  }
  return btoa(binary).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '')
}

/**
 * `webauthn-rs` returns the options JSON directly, but some flows wrap it under
 * a `publicKey` key — normalise both shapes to the inner object.
 */
function unwrapPublicKey(serverOptions: unknown): Record<string, unknown> {
  if (
    serverOptions !== null &&
    typeof serverOptions === 'object' &&
    'publicKey' in serverOptions &&
    typeof (serverOptions as Record<string, unknown>).publicKey === 'object'
  ) {
    return (serverOptions as Record<string, unknown>).publicKey as Record<string, unknown>
  }
  return (serverOptions ?? {}) as Record<string, unknown>
}

/** Structured clone of a plain-JSON value (the server options are JSON only). */
function cloneJSON<T>(value: T): T {
  return JSON.parse(JSON.stringify(value)) as T
}

/**
 * Registration options → `navigator.credentials.create` argument shape: deep-clone
 * (never mutates the caller's object) and decode base64url fields to ArrayBuffer.
 */
export function prepareCreationOptions(serverOptions: unknown): CredentialCreationOptions {
  const source = cloneJSON(unwrapPublicKey(serverOptions))
  const publicKey = source as Record<string, unknown>

  if (typeof publicKey.challenge === 'string') {
    publicKey.challenge = base64urlToBuffer(publicKey.challenge)
  }

  const user = publicKey.user as Record<string, unknown> | undefined
  if (user && typeof user.id === 'string') {
    user.id = base64urlToBuffer(user.id)
  }

  if (Array.isArray(publicKey.excludeCredentials)) {
    for (const cred of publicKey.excludeCredentials as Array<Record<string, unknown>>) {
      if (cred && typeof cred.id === 'string') {
        cred.id = base64urlToBuffer(cred.id)
      }
    }
  }

  return { publicKey: publicKey as unknown as PublicKeyCredentialCreationOptions }
}

/**
 * Authentication options → `navigator.credentials.get` argument shape: deep-clone,
 * decode base64url fields to ArrayBuffer; `mediation` forwarded verbatim when
 * provided (e.g. 'conditional' for usernameless autofill).
 */
export function prepareRequestOptions(
  serverOptions: unknown,
  mediation?: 'conditional' | 'optional'
): CredentialRequestOptions {
  const source = cloneJSON(unwrapPublicKey(serverOptions))
  const publicKey = source as Record<string, unknown>

  if (typeof publicKey.challenge === 'string') {
    publicKey.challenge = base64urlToBuffer(publicKey.challenge)
  }

  if (Array.isArray(publicKey.allowCredentials)) {
    for (const cred of publicKey.allowCredentials as Array<Record<string, unknown>>) {
      if (cred && typeof cred.id === 'string') {
        cred.id = base64urlToBuffer(cred.id)
      }
    }
  }

  const options: CredentialRequestOptions = {
    publicKey: publicKey as unknown as PublicKeyCredentialRequestOptions,
  }
  if (mediation) {
    options.mediation = mediation
  }
  return options
}

/**
 * `credentials.create` result → `FinishRegistrationRequest.attestation` JSON
 * (camelCase, base64url — webauthn-rs wire format). Includes `transports` when
 * available so the server can persist conditional-UI hints.
 */
export function serializeAttestation(cred: PublicKeyCredential): unknown {
  const response = cred.response as AuthenticatorAttestationResponse
  const encodedResponse: Record<string, unknown> = {
    clientDataJSON: bufferToBase64url(response.clientDataJSON),
    attestationObject: bufferToBase64url(response.attestationObject),
  }

  if (typeof response.getTransports === 'function') {
    const transports = response.getTransports()
    if (Array.isArray(transports)) {
      encodedResponse.transports = transports
    }
  }

  return {
    id: cred.id,
    rawId: bufferToBase64url(cred.rawId),
    type: cred.type,
    response: encodedResponse,
  }
}

/**
 * `credentials.get` result → passkey assertion request JSON (camelCase, base64url
 * — webauthn-rs wire format); `userHandle` only when the authenticator returned one.
 */
export function serializeAssertion(cred: PublicKeyCredential): unknown {
  const response = cred.response as AuthenticatorAssertionResponse
  const encodedResponse: Record<string, unknown> = {
    authenticatorData: bufferToBase64url(response.authenticatorData),
    clientDataJSON: bufferToBase64url(response.clientDataJSON),
    signature: bufferToBase64url(response.signature),
  }

  if (response.userHandle) {
    encodedResponse.userHandle = bufferToBase64url(response.userHandle)
  }

  return {
    id: cred.id,
    rawId: bufferToBase64url(cred.rawId),
    type: cred.type,
    response: encodedResponse,
  }
}
