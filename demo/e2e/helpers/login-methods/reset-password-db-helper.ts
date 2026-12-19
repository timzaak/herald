/**
 * Reset Password Debug-Echo Helper for Demo Tests
 *
 * Retrieves the password-reset verification code issued by
 * `UserService::reset_password_request` (type = 'reset_password'). Since the
 * digest-at-rest change (backend audit F-17), the `email_verification_code`
 * table stores ONLY the sha256 digest — the demo environment does not expose
 * a readable mailbox, so the E2E flow reads the raw code from the
 * non-production Redis debug echo the backend writes alongside the digest row
 * (`store_otp_debug_echo` + `email_code_debug_key`); production never writes
 * it.
 *
 * The key derivation
 * (`emailcode:{realm_id}:reset_password:{sha256(normalize_email(email))}:debug`)
 * is reproduced EXACTLY from the backend — verified against
 * `backend/api-base/src/application/http/auth/util.rs`
 * (`email_code_debug_key` / `otp_debug_key` / `normalize_email`). Any drift
 * here breaks the demo's ability to read the code.
 *
 * @see ../../../../backend/domain/src/user/services/basic.rs (reset_password_request/confirm)
 * @see ../../../../backend/api-auth/src/reset_password.rs (debug echo write)
 * @see ../../../../backend/api-base/src/application/http/auth/util.rs (`email_code_debug_key`, `otp_debug_key`)
 * @see ../../../../demo/e2e/helpers/login-methods/email-otp-redis-helper.ts (same pattern for OTP)
 */

import { createHash } from 'node:crypto'
import Redis from 'ioredis'

const DEFAULT_REDIS_URL = process.env.REDIS_URL || 'redis://127.0.0.1:6379/0'

// A single shared client, mirroring `email-otp-redis-helper.ts`.
const redisClient = new Redis(DEFAULT_REDIS_URL)

const RESET_CODE_TYPE = 'reset_password'

/**
 * Reproduce the backend `normalize_email` (trim + ASCII lowercase).
 */
function normalizeEmail(email: string): string {
  return email.trim().toLowerCase()
}

/**
 * Reproduce `herald_api_base::email_code_debug_key` + `otp_debug_key`.
 */
function resetCodeDebugEchoKey(realmId: string, email: string): string {
  const digest = createHash('sha256').update(normalizeEmail(email)).digest('hex')
  return `emailcode:${realmId}:${RESET_CODE_TYPE}:${digest}:debug`
}

/**
 * Fetch the raw password-reset code issued for a (realm, email) pair from the
 * non-production debug echo.
 *
 * Returns `null` when no code exists (matches the backend's anti-enumeration
 * behavior: the request endpoint always returns ok even for unknown emails).
 *
 * @param realmId The realm whose backend wrote the code (the request's path realm).
 * @param email   The account email the reset link was requested for.
 * @returns The verification code string, or null if none found.
 *
 * @example
 * const code = await getLatestResetCode('realm-001', 'user@example.com')
 */
export async function getLatestResetCode(
  realmId: string,
  email: string
): Promise<string | null> {
  const key = resetCodeDebugEchoKey(realmId, email)
  const code = await redisClient.get(key)
  if (code === null) {
    console.log(`[ResetPwd Helper] No reset code debug echo found for ${email}`)
    return null
  }
  return code
}

/**
 * Delete the debug echo for a (realm, email) pair.
 *
 * Use in test cleanup to avoid leaking codes between test runs. (The digest
 * row's newest-wins delete is handled by the backend on the next issuance.)
 *
 * @param realmId The realm whose backend wrote the code.
 * @param email   The account email to clear the reset echo for.
 *
 * @example
 * await clearResetCodes('realm-001', 'user@example.com')
 */
export async function clearResetCodes(realmId: string, email: string): Promise<void> {
  const key = resetCodeDebugEchoKey(realmId, email)
  await redisClient.del(key)
  console.log(`[ResetPwd Helper] Cleared reset code debug echo for ${email}`)
}
