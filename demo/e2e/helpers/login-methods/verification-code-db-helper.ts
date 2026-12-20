/**
 * Verification Code Debug-Echo Helper for Demo Tests
 *
 * E2E flows that must read a one-time verification code the backend issued
 * (register/verify_email, signup, change_email, reset_password). Since the
 * digest-at-rest change, the `email_verification_code`
 * table stores ONLY the sha256 digest of the code — never the redeemable
 * plaintext. The demo environment has no readable mailbox (its Resend key is
 * fake, so the send fails AFTER the code is persisted), so tests take the raw
 * code from the non-production Redis debug echo the backend writes alongside
 * the digest row (`store_otp_debug_echo` + `email_code_debug_key`); production
 * never writes it.
 *
 * The key derivation
 * (`emailcode:{realm_id}:{type}:{sha256(normalize_email(email))}:debug`) is
 * reproduced EXACTLY from the backend — verified against
 * `backend/api-base/src/application/http/auth/util.rs`
 * (`email_code_debug_key` / `otp_debug_key` / `normalize_email`). Any drift
 * here breaks the demo's ability to read the code.
 *
 * The `type` discriminates the flow — e.g. 'change_email' rows/echoes live
 * under the NEW address, 'reset_password' under the account address.
 *
 * @see ../../../../backend/api-base/src/application/http/auth/util.rs (`email_code_debug_key`, `otp_debug_key`)
 * @see ../../../../backend/api/src/tests/helpers/otp_helpers.rs (reference derivation)
 * @see ../../../../demo/e2e/helpers/login-methods/email-otp-redis-helper.ts (same pattern for OTP)
 */

import { createHash } from 'node:crypto'
import Redis from 'ioredis'

const DEFAULT_REDIS_URL = process.env.REDIS_URL || 'redis://127.0.0.1:6379/0'

// A single shared client, mirroring `email-otp-redis-helper.ts`.
const redisClient = new Redis(DEFAULT_REDIS_URL)

/**
 * Reproduce the backend `normalize_email` (trim + ASCII lowercase). Rust
 * `to_ascii_lowercase` folds ONLY ASCII A-Z and leaves every other code point
 * untouched, while JS `.toLowerCase()` applies full Unicode folding (e.g.
 * `İ` → `i` + combining dot) — the two digests would fork for non-ASCII
 * emails, so mirror the ASCII-only behavior instead of relying on the demo
 * staying all-ASCII.
 */
function normalizeEmail(email: string): string {
  return email
    .trim()
    .replace(/[A-Z]/g, (char) => char.toLowerCase())
}

/**
 * Reproduce `herald_api_base::email_code_debug_key` + `otp_debug_key`:
 * `emailcode:{realm_id}:{type}:{sha256(normalize_email(email))}:debug`
 * (lowercase hex digest).
 */
function emailCodeDebugEchoKey(realmId: string, type: string, email: string): string {
  const digest = createHash('sha256').update(normalizeEmail(email)).digest('hex')
  return `emailcode:${realmId}:${type}:${digest}:debug`
}

/**
 * Fetch the raw verification code issued for a (realm, email, type) triple
 * from the non-production debug echo.
 *
 * Returns `null` when no code exists (e.g. the request was gated or the code
 * was never persisted) — same shape the former DB read returned.
 *
 * @param realmId The realm whose backend wrote the code (the request's path realm).
 * @param email   The address the code is stored under (flow-dependent —
 *                change-email codes live under the NEW address).
 * @param type    The flow's code type ('change_email', 'reset_password', ...).
 * @returns The verification code string, or null if none found.
 */
export async function getLatestVerificationCode(
  realmId: string,
  email: string,
  type: string
): Promise<string | null> {
  const key = emailCodeDebugEchoKey(realmId, type, email)
  const code = await redisClient.get(key)
  if (code === null) {
    console.log(`[VerificationCode Helper] No ${type} debug echo found for ${email}`)
    return null
  }
  return code
}

/**
 * Delete the debug echo for a (realm, email, type) triple.
 *
 * Use in test cleanup to avoid leaking codes between test runs. (The digest
 * row's newest-wins delete is handled by the backend on the next issuance.)
 *
 * @param realmId The realm whose backend wrote the code.
 * @param email   The address to clear the echo for.
 * @param type    The flow's code type ('change_email', 'reset_password', ...).
 */
export async function clearVerificationCodes(
  realmId: string,
  email: string,
  type: string
): Promise<void> {
  const key = emailCodeDebugEchoKey(realmId, type, email)
  await redisClient.del(key)
  console.log(`[VerificationCode Helper] Cleared ${type} debug echo for ${email}`)
}
