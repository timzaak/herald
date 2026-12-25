import { m } from '@/paraglide/messages'
import { getErrorMessage, resolveApiError } from '@/lib/error-utils'

interface SdkErrorResponse {
  error?: unknown
  response?: { status?: number }
}

/**
 * Throw the SDK error with the HTTP status attached: the parsed body alone
 * doesn't carry it, and resolveApiError's 400/401/403 routing keys off status.
 */
export function throwWithStatus(response: SdkErrorResponse): never {
  const status = response.response?.status
  throw status ? { ...(response.error as object), status } : response.error
}

/**
 * Toast copy for settings mutation failures outside the 400-inline path
 * (401/403 → dedicated permission copy, otherwise the backend message).
 * Duplicates settings.tsx's private resolveConfigSaveError on purpose:
 * importing from the route file would reverse the routes→components
 * dependency.
 */
export function resolveSaveErrorToast(error: unknown): string {
  const resolved = resolveApiError(error)
  return resolved.status === 401
    ? m['settings.config_save_unauthorized']()
    : resolved.status === 403
      ? m['settings.config_save_forbidden']()
      : resolved.message
        ? getErrorMessage(error)
        : m['settings.config_save_failed']()
}
