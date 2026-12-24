// The SMS channel FAILS LOUD when unconfigured (unlike email), so demos intercept the SEND via page.route and
// INJECT the code into Redis exactly where production wrote it; verify/confirm then consume it for real.
// Key derivations + StoredOtp shape are reproduced EXACTLY from backend/api-auth/src/sms_otp.rs — drift breaks the demo.

import { createHash } from 'node:crypto'
import Redis from 'ioredis'
import { toE164 } from './phone-format'

const DEFAULT_REDIS_URL = process.env.REDIS_URL || 'redis://127.0.0.1:6379/0'

// Backend constants (security_constants.rs): the claim protocol reads max_attempts from the stored JSON;
// the TTL must keep the key alive until the UI fills the code.
const SMS_OTP_MAX_ATTEMPTS = 5
const SMS_OTP_CODE_TTL_SECONDS = 300

// Single shared client (mirrors email-otp-redis-helper.ts); closeSmsOtpRedis() tears it down at suite end.
const redisClient = new Redis(DEFAULT_REDIS_URL)

interface StoredSmsOtp {
  code: string
  max_attempts: number
  expires_at_ms: number
}

function phoneDigest(e164: string): string {
  return createHash('sha256').update(e164).digest('hex')
}

function loginOtpKey(realmId: string, e164: string): string {
  return `smsotp:${realmId}:${phoneDigest(e164)}`
}

function loginAttemptsKey(realmId: string, e164: string): string {
  return `smsotp:attempts:${realmId}:${phoneDigest(e164)}`
}

function bindOtpKey(realmId: string, userId: string, e164: string): string {
  return `smsotp:bind:${realmId}:${userId}:${phoneDigest(e164)}`
}

function bindAttemptsKey(realmId: string, userId: string, e164: string): string {
  return `smsotp:bind:attempts:${realmId}:${userId}:${phoneDigest(e164)}`
}

async function injectCodeAtKeys(
  key: string,
  attemptsKey: string,
  code: string,
  ttlSecs: number
): Promise<void> {
  // Production stores the sha256 DIGEST (verify hashes and compares digests); the raw code is mirrored under the
  // non-production debug companion key for read-back assertions.
  const stored: StoredSmsOtp = {
    code: createHash('sha256').update(code).digest('hex'),
    max_attempts: SMS_OTP_MAX_ATTEMPTS,
    expires_at_ms: Date.now() + ttlSecs * 1000,
  }
  await redisClient.set(key, JSON.stringify(stored), 'EX', ttlSecs)
  await redisClient.set(`${key}:debug`, code, 'EX', ttlSecs)
  await redisClient.del(attemptsKey)
}

async function readCodeAtKey(key: string): Promise<string | null> {
  return redisClient.get(`${key}:debug`)
}

export async function injectSmsLoginCode(
  realmId: string,
  phone: string,
  code: string,
  ttlSecs: number = SMS_OTP_CODE_TTL_SECONDS
): Promise<void> {
  const e164 = toE164(phone)
  await injectCodeAtKeys(
    loginOtpKey(realmId, e164),
    loginAttemptsKey(realmId, e164),
    code,
    ttlSecs
  )
  console.log(`[SmsOtp Redis Helper] Injected login code for ${e164} in realm ${realmId}`)
}

export async function injectSmsBindCode(
  realmId: string,
  userId: string,
  phone: string,
  code: string,
  ttlSecs: number = SMS_OTP_CODE_TTL_SECONDS
): Promise<void> {
  const e164 = toE164(phone)
  await injectCodeAtKeys(
    bindOtpKey(realmId, userId, e164),
    bindAttemptsKey(realmId, userId, e164),
    code,
    ttlSecs
  )
  console.log(
    `[SmsOtp Redis Helper] Injected bind code for ${e164} (user ${userId}) in realm ${realmId}`
  )
}

export async function getSmsLoginCode(
  realmId: string,
  phone: string
): Promise<string | null> {
  return readCodeAtKey(loginOtpKey(realmId, toE164(phone)))
}

export async function getSmsBindCode(
  realmId: string,
  userId: string,
  phone: string
): Promise<string | null> {
  return readCodeAtKey(bindOtpKey(realmId, userId, toE164(phone)))
}

export async function clearSmsLoginCode(realmId: string, phone: string): Promise<void> {
  const e164 = toE164(phone)
  const key = loginOtpKey(realmId, e164)
  await redisClient.del(key, loginAttemptsKey(realmId, e164), `${key}:debug`)
}

export async function clearSmsBindCode(
  realmId: string,
  userId: string,
  phone: string
): Promise<void> {
  const e164 = toE164(phone)
  const key = bindOtpKey(realmId, userId, e164)
  await redisClient.del(key, bindAttemptsKey(realmId, userId, e164), `${key}:debug`)
}

export async function closeSmsOtpRedis(): Promise<void> {
  await redisClient.quit()
  console.log('[SmsOtp Redis Helper] Redis connection closed')
}
