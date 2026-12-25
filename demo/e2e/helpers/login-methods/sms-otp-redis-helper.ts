// The SMS channel FAILS LOUD when unconfigured (unlike email), so demos intercept the SEND via page.route and
// INJECT the code into Redis exactly where production wrote it; verify/confirm then consume it for real.
// Key derivations + ScopedSmsOtp shape are reproduced EXACTLY from the backend — `smsotp:{purpose}:…`
// client-scoped keys (backend/api-auth/src/sms_otp.rs, user_phone.rs) and the camelCase
// `ScopedSmsOtp` payload (backend/api-base/src/application/http/auth/util.rs). Drift breaks the demo.

import { createHash } from 'node:crypto'
import Redis from 'ioredis'
import { toE164 } from './phone-format'

const DEFAULT_REDIS_URL = process.env.REDIS_URL || 'redis://127.0.0.1:6379/0'

// The first-party client app the demo pages act under; both OTP key scopes include it (US-SP-001).
export const DEMO_FIRST_PARTY_CLIENT_ID = 'user-account-center'

// Backend constants (security_constants.rs + ScopedSmsOtp): the claim protocol reads max_attempts from
// the stored JSON; the TTL must keep the key alive until the UI fills the code.
const SMS_OTP_MAX_ATTEMPTS = 5
const SMS_OTP_CODE_TTL_SECONDS = 300

// Single shared client (mirrors email-otp-redis-helper.ts); closeSmsOtpRedis() tears it down at suite end.
const redisClient = new Redis(DEFAULT_REDIS_URL)

/** camelCase mirror of the backend `ScopedSmsOtp` (serde rename_all = "camelCase"). */
interface ScopedSmsOtp {
  code: string
  realmId: string
  clientId: string
  userId: string
  phoneE164: string
  purpose: 'login' | 'bind' | 'admin_rebind'
  phoneVersion: number
  maxAttempts: number
  expiresAtMs: number
}

function phoneDigest(e164: string): string {
  return createHash('sha256').update(e164).digest('hex')
}

function loginOtpKey(realmId: string, clientId: string, e164: string): string {
  return `smsotp:login:${realmId}:${clientId}:${phoneDigest(e164)}`
}

function loginAttemptsKey(realmId: string, clientId: string, e164: string): string {
  return `smsotp:login:attempts:${realmId}:${clientId}:${phoneDigest(e164)}`
}

function bindOtpKey(realmId: string, clientId: string, userId: string, e164: string): string {
  return `smsotp:bind:${realmId}:${clientId}:${userId}:${phoneDigest(e164)}`
}

function bindAttemptsKey(realmId: string, clientId: string, userId: string, e164: string): string {
  return `smsotp:bind:attempts:${realmId}:${clientId}:${userId}:${phoneDigest(e164)}`
}

async function injectCodeAtKeys(
  key: string,
  attemptsKey: string,
  record: ScopedSmsOtp,
  rawCode: string,
  ttlSecs: number
): Promise<void> {
  await redisClient.set(key, JSON.stringify(record), 'EX', ttlSecs)
  // The backend's non-production send mirrors the RAW code under the debug key (store_otp_debug_echo);
  // the read-back helper reads that mirror, so keep it byte-faithful here too.
  await redisClient.set(`${key}:debug`, rawCode, 'EX', ttlSecs)
  await redisClient.del(attemptsKey)
}

function scopedRecord(
  realmId: string,
  clientId: string,
  userId: string,
  phoneVersion: number,
  e164: string,
  purpose: ScopedSmsOtp['purpose'],
  code: string,
  ttlSecs: number
): ScopedSmsOtp {
  return {
    // Production stores the sha256 DIGEST (verify hashes and compares digests).
    code: createHash('sha256').update(code).digest('hex'),
    realmId,
    clientId,
    userId,
    phoneE164: e164,
    purpose,
    phoneVersion,
    maxAttempts: SMS_OTP_MAX_ATTEMPTS,
    expiresAtMs: Date.now() + ttlSecs * 1000,
  }
}

async function readCodeAtKey(key: string): Promise<string | null> {
  return redisClient.get(`${key}:debug`)
}

export async function injectSmsLoginCode(
  realmId: string,
  clientId: string,
  userId: string,
  phoneVersion: number,
  phone: string,
  code: string,
  ttlSecs: number = SMS_OTP_CODE_TTL_SECONDS
): Promise<void> {
  const e164 = toE164(phone)
  const key = loginOtpKey(realmId, clientId, e164)
  await injectCodeAtKeys(
    key,
    loginAttemptsKey(realmId, clientId, e164),
    scopedRecord(realmId, clientId, userId, phoneVersion, e164, 'login', code, ttlSecs),
    code,
    ttlSecs
  )
  console.log(`[SmsOtp Redis Helper] Injected login code for ${e164} in realm ${realmId}`)
}

export async function injectSmsBindCode(
  realmId: string,
  clientId: string,
  userId: string,
  phoneVersion: number,
  phone: string,
  code: string,
  ttlSecs: number = SMS_OTP_CODE_TTL_SECONDS
): Promise<void> {
  const e164 = toE164(phone)
  const key = bindOtpKey(realmId, clientId, userId, e164)
  await injectCodeAtKeys(
    key,
    bindAttemptsKey(realmId, clientId, userId, e164),
    scopedRecord(realmId, clientId, userId, phoneVersion, e164, 'bind', code, ttlSecs),
    code,
    ttlSecs
  )
  console.log(
    `[SmsOtp Redis Helper] Injected bind code for ${e164} (user ${userId}) in realm ${realmId}`
  )
}

export async function getSmsLoginCode(
  realmId: string,
  clientId: string,
  phone: string
): Promise<string | null> {
  return readCodeAtKey(loginOtpKey(realmId, clientId, toE164(phone)))
}

export async function getSmsBindCode(
  realmId: string,
  clientId: string,
  userId: string,
  phone: string
): Promise<string | null> {
  return readCodeAtKey(bindOtpKey(realmId, clientId, userId, toE164(phone)))
}

export async function clearSmsLoginCode(realmId: string, clientId: string, phone: string): Promise<void> {
  const e164 = toE164(phone)
  const key = loginOtpKey(realmId, clientId, e164)
  await redisClient.del(key, loginAttemptsKey(realmId, clientId, e164), `${key}:debug`)
}

export async function clearSmsBindCode(
  realmId: string,
  clientId: string,
  userId: string,
  phone: string
): Promise<void> {
  const e164 = toE164(phone)
  const key = bindOtpKey(realmId, clientId, userId, e164)
  await redisClient.del(key, bindAttemptsKey(realmId, clientId, userId, e164), `${key}:debug`)
}

export async function closeSmsOtpRedis(): Promise<void> {
  await redisClient.quit()
  console.log('[SmsOtp Redis Helper] Redis connection closed')
}
