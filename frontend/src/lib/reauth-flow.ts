/**
 * Reauth flow for high-risk operations (design §4.2.2): obtain a single-use,
 * short-lived (~120s) `reauthToken` bound to a target operation — must be
 * fetched immediately before the protected call. Errors: 401 = invalid
 * factor/credential; 409 = expired / consumed / target mismatch (re-prompt).
 */
import { handleBeginReauth, handleVerifyReauth } from '@/lib/api-generated'
import type { TargetOperation } from '@/lib/api-generated'
import { resolveApiError } from '@/lib/error-utils'
import { m } from '@/paraglide/messages'

/** Error thrown when re-authentication fails (bad password, expired, etc.). */
export class ReauthError extends Error {
  /** HTTP status from the failing reauth call, when available. */
  readonly status?: number

  constructor(message: string, status?: number) {
    super(message)
    this.name = 'ReauthError'
    this.status = status
  }
}

/** 401 → wrong password / invalid factor; 409 → expired/consumed/mismatch; other → generic. */
function reauthFailureMessage(status: number | undefined): string {
  switch (status) {
    case 401:
      return m['reauth.wrong_password']()
    case 409:
      return m['reauth.expired']()
    default:
      return m['reauth.failed']()
  }
}

/**
 * Obtain a single-use `reauthToken` for a high-risk operation via the password
 * factor (begin → verify). Throws {@link ReauthError} (with HTTP status) on any
 * failure so the caller can surface a message and let the user retry.
 */
export async function obtainReauthToken(
  targetOperation: TargetOperation,
  password: string
): Promise<string> {
  const beginResponse = await handleBeginReauth({ body: { targetOperation } })
  if (beginResponse.error) {
    const { status } = resolveApiError(beginResponse.error)
    throw new ReauthError(reauthFailureMessage(status), status)
  }
  const availableFactors = beginResponse.data?.availableFactors ?? []
  if (!availableFactors.includes('password')) {
    // Password factor unavailable for this user/op — cannot proceed.
    throw new ReauthError(reauthFailureMessage(undefined), undefined)
  }

  const verifyResponse = await handleVerifyReauth({
    body: {
      targetOperation,
      factor: 'password',
      password,
    },
  })
  if (verifyResponse.error) {
    const { status } = resolveApiError(verifyResponse.error)
    throw new ReauthError(reauthFailureMessage(status), status)
  }
  const reauthToken = verifyResponse.data?.reauthToken
  if (!reauthToken) {
    throw new ReauthError(reauthFailureMessage(undefined), undefined)
  }
  return reauthToken
}
