
import { Pool, QueryResult } from 'pg'
import { toE164 } from './phone-format'

const DEFAULT_DATABASE_URL =
  process.env.DATABASE_URL || 'postgres://postgres:postgres@127.0.0.1:5432/herald_demo'

const pool = new Pool({
  connectionString: DEFAULT_DATABASE_URL,
})

export interface AccountPhoneRow {
  id: string
  email: string
  phone: string | null
  phone_version: number
}

async function queryAccountByEmail(
  email: string,
  realmId: string
): Promise<AccountPhoneRow | null> {
  const client = await pool.connect()
  try {
    const result: QueryResult<AccountPhoneRow> = await client.query(
      `SELECT id, email, phone, phone_version FROM account WHERE email = $1 AND realm_id = $2`,
      [email, realmId]
    )
    return result.rowCount === 0 ? null : result.rows[0]
  } finally {
    client.release()
  }
}

export async function getUserIdByEmail(
  email: string,
  realmId: string
): Promise<string | null> {
  const row = await queryAccountByEmail(email, realmId)
  return row?.id ?? null
}

/**
 * The SMS-OTP verify re-derives the OTP scope from the live account row
 * (`record.user_id` fetch + `phone_version` equality), so Redis injections
 * must carry the real values, not placeholders.
 */
export async function getPhoneVersionByEmail(
  email: string,
  realmId: string
): Promise<number | null> {
  const row = await queryAccountByEmail(email, realmId)
  return row ? Number(row.phone_version) : null
}

export async function getUserPhoneByEmail(
  email: string,
  realmId: string
): Promise<string | null> {
  const row = await queryAccountByEmail(email, realmId)
  return row?.phone ?? null
}

export async function bindUserPhoneByEmail(
  email: string,
  bareCnPhone: string,
  realmId: string
): Promise<string | null> {
  const userId = await getUserIdByEmail(email, realmId)
  if (!userId) {
    console.log(`[Phone DB Helper] Account ${email} not found in realm ${realmId}; nothing bound`)
    return null
  }
  const e164 = toE164(bareCnPhone)
  const client = await pool.connect()
  try {
    // Mirrors the backend bind-confirm write semantics (backend.md §4.2): every
    // binding change invalidates outstanding OTPs by bumping phone_version.
    await client.query(
      `UPDATE account SET phone = $1, phone_version = phone_version + 1 WHERE id = $2`,
      [e164, userId]
    )
    console.log(`[Phone DB Helper] Bound ${e164} to ${email} (${userId})`)
    return userId
  } finally {
    client.release()
  }
}

export async function clearUserPhoneByEmail(email: string, realmId: string): Promise<void> {
  const client = await pool.connect()
  try {
    await client.query(
      `UPDATE account SET phone = NULL, phone_version = phone_version + 1
       WHERE email = $1 AND realm_id = $2`,
      [email, realmId]
    )
    console.log(`[Phone DB Helper] Cleared phone binding for ${email} in realm ${realmId}`)
  } finally {
    client.release()
  }
}

/** Close the shared pool. Call at the end of a test suite (mirrors totp-db-helper). */
export async function closePhoneDbPool(): Promise<void> {
  await pool.end()
  console.log('[Phone DB Helper] Database connection pool closed')
}
