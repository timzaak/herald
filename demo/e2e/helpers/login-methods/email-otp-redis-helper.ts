
import { createHash } from 'node:crypto'
import Redis from 'ioredis'

const DEFAULT_REDIS_URL = process.env.REDIS_URL || 'redis://127.0.0.1:6379/0'

// Single shared client (mirrors verification-code-db-helper.ts); closeOtpRedis() tears it down at suite end.
// constructs its `Pool` once at module scope. The demo suite reuses this
// client across tests; `closeOtpRedis()` tears it down at suite end.
const redisClient = new Redis(DEFAULT_REDIS_URL)

function normalizeEmail(email: string): string {
  return email.trim().toLowerCase()
}

function otpRedisKey(realmId: string, email: string): string {
  const digest = createHash('sha256').update(normalizeEmail(email)).digest('hex')
  return `emailotp:${realmId}:${digest}`
}

export async function getLatestOtpCode(
  realmId: string,
  email: string
): Promise<string | null> {
  const key = otpRedisKey(realmId, email)
  // Stored record carries only the sha256 digest; the raw code is mirrored (non-production) under the debug key.
  const raw = await redisClient.get(`${key}:debug`)

  if (!raw) {
    console.log(`[EmailOtp Redis Helper] No OTP code found for ${email} in realm ${realmId}`)
    return null
  }

  console.log(`[EmailOtp Redis Helper] Found OTP code for ${email} in realm ${realmId}`)
  return raw
}

export async function clearOtpCode(realmId: string, email: string): Promise<void> {
  const key = otpRedisKey(realmId, email)
  await redisClient.del(key, `${key}:debug`)
  console.log(`[EmailOtp Redis Helper] Cleared OTP code for ${email} in realm ${realmId}`)
}

export async function closeOtpRedis(): Promise<void> {
  await redisClient.quit()
  console.log('[EmailOtp Redis Helper] Redis connection closed')
}
