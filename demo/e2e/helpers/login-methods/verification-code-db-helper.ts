
import { createHash } from 'node:crypto'
import Redis from 'ioredis'

const DEFAULT_REDIS_URL = process.env.REDIS_URL || 'redis://127.0.0.1:6379/0'

// Single shared client (mirrors email-otp-redis-helper.ts).
const redisClient = new Redis(DEFAULT_REDIS_URL)

function normalizeEmail(email: string): string {
  return email
    .trim()
    .replace(/[A-Z]/g, (char) => char.toLowerCase())
}

function emailCodeDebugEchoKey(realmId: string, type: string, email: string): string {
  const digest = createHash('sha256').update(normalizeEmail(email)).digest('hex')
  return `emailcode:${realmId}:${type}:${digest}:debug`
}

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

export async function clearVerificationCodes(
  realmId: string,
  email: string,
  type: string
): Promise<void> {
  const key = emailCodeDebugEchoKey(realmId, type, email)
  await redisClient.del(key)
  console.log(`[VerificationCode Helper] Cleared ${type} debug echo for ${email}`)
}
