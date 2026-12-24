// Database-level TOTP disable/reset helpers that bypass UI and login (for test cleanup).

import { Pool, PoolClient, QueryResult } from 'pg'

const DEFAULT_DATABASE_URL =
  process.env.DATABASE_URL || 'postgres://postgres:postgres@127.0.0.1:5432/herald_demo'

const pool = new Pool({
  connectionString: DEFAULT_DATABASE_URL,
})

export interface UserTOTPConfig {
  id: string
  user_id: string
  realm_id: string
  enabled: boolean
  verified_at: Date | null
  last_used_at: Date | null
  created_at: Date
  updated_at: Date
}

export interface RealmTOTPSettings {
  enabled: boolean
  force_enabled: boolean
}

export async function disableUserTOTP(
  userId: string,
  realmId: string = 'admin'
): Promise<void> {
  const client = await pool.connect()
  try {
    const result: QueryResult = await client.query(
      `UPDATE user_totp_config
       SET enabled = false, updated_at = NOW()
       WHERE user_id = $1 AND realm_id = $2
       RETURNING id, user_id, realm_id, enabled`,
      [userId, realmId]
    )

    if (result.rowCount === 0) {
      console.log(
        `[TOTP DB Helper] No TOTP config found for user ${userId} in realm ${realmId}`
      )
      return
    }

    console.log(
      `[TOTP DB Helper] Disabled TOTP for user ${userId} in realm ${realmId}`
    )
  } finally {
    client.release()
  }
}

export async function disableRealmUserTOTP(realmId: string): Promise<number> {
  const client = await pool.connect()
  try {
    const result: QueryResult = await client.query(
      `UPDATE user_totp_config
       SET enabled = false, updated_at = NOW()
       WHERE realm_id = $1
       RETURNING id, user_id, realm_id, enabled`,
      [realmId]
    )

    console.log(
      `[TOTP DB Helper] Disabled TOTP for ${result.rowCount} users in realm ${realmId}`
    )

    return result.rowCount || 0
  } finally {
    client.release()
  }
}

export async function disableRealmTOTP(realmId: string = 'admin'): Promise<void> {
  const client = await pool.connect()
  try {
    await client.query(
      `UPDATE realm_config
       SET config_value = jsonb_build_object(
         'enabled', to_jsonb(false),
         'force_enabled', to_jsonb(false)
       ),
       updated_at = NOW()
       WHERE realm_id = $1 AND config_type = 'totp' AND config_key = 'settings'`,
      [realmId]
    )

    console.log(
      `[TOTP DB Helper] Disabled Realm TOTP for realm ${realmId}`
    )
  } finally {
    client.release()
  }
}

export async function getUserTOTPConfig(
  userId: string,
  realmId: string = 'admin'
): Promise<UserTOTPConfig | null> {
  const client = await pool.connect()
  try {
    const result: QueryResult = await client.query(
      `SELECT id, user_id, realm_id, enabled, verified_at, last_used_at, created_at, updated_at
       FROM user_totp_config
       WHERE user_id = $1 AND realm_id = $2`,
      [userId, realmId]
    )

    if (result.rowCount === 0) {
      return null
    }

    return result.rows[0] as UserTOTPConfig
  } finally {
    client.release()
  }
}

export async function getRealmTOTPSettings(
  realmId: string = 'admin'
): Promise<RealmTOTPSettings | null> {
  const client = await pool.connect()
  try {
    const result: QueryResult = await client.query(
      `SELECT config_value
       FROM realm_config
       WHERE realm_id = $1 AND config_type = 'totp' AND config_key = 'settings'`,
      [realmId]
    )

    if (result.rowCount === 0) {
      return {
        enabled: false,
        force_enabled: false,
      }
    }

    const configValue = result.rows[0].config_value
    return {
      enabled: configValue.enabled || false,
      force_enabled: configValue.force_enabled || false,
    }
  } finally {
    client.release()
  }
}

export async function listUsersWithTOTPEnabled(
  realmId: string
): Promise<string[]> {
  const client = await pool.connect()
  try {
    const result: QueryResult = await client.query(
      `SELECT user_id
       FROM user_totp_config
       WHERE realm_id = $1 AND enabled = true`,
      [realmId]
    )

    return result.rows.map((row) => row.user_id)
  } finally {
    client.release()
  }
}

export async function deleteUserTOTP(
  userId: string,
  realmId: string = 'admin'
): Promise<void> {
  const client = await pool.connect()
  try {
    await client.query('BEGIN')

    const result: QueryResult = await client.query(
      `DELETE FROM user_totp_config
       WHERE user_id = $1 AND realm_id = $2
       RETURNING id`,
      [userId, realmId]
    )

    await client.query('COMMIT')

    if (result.rowCount === 0) {
      console.log(
        `[TOTP DB Helper] No TOTP config found to delete for user ${userId} in realm ${realmId}`
      )
      return
    }

    console.log(
      `[TOTP DB Helper] Deleted TOTP config for user ${userId} in realm ${realmId}`
    )
  } catch (error) {
    await client.query('ROLLBACK')
    throw error
  } finally {
    client.release()
  }
}

export async function resetRealmTOTP(realmId: string): Promise<void> {
  console.log(`[TOTP DB Helper] Resetting TOTP for realm ${realmId}`)

  const userCount = await disableRealmUserTOTP(realmId)

  await disableRealmTOTP(realmId)

  console.log(
    `[TOTP DB Helper] Realm ${realmId} TOTP reset complete (${userCount} users disabled)`
  )
}

export async function closePool(): Promise<void> {
  await pool.end()
  console.log('[TOTP DB Helper] Database connection pool closed')
}

export async function executeQuery(
  sql: string,
  params: any[] = []
): Promise<QueryResult> {
  const client = await pool.connect()
  try {
    return await client.query(sql, params)
  } finally {
    client.release()
  }
}

export function getPool(): Pool {
  return pool
}

export async function disableAdminTOTP(
  adminUserId: string,
  realmId: string = 'admin'
): Promise<void> {
  return disableUserTOTP(adminUserId, realmId)
}

export async function disableAdminTOTPByEmail(
  adminEmail: string = 'admin@cas.com',
  realmId: string = 'admin'
): Promise<void> {
  const client = await pool.connect()
  try {
    const result: QueryResult = await client.query(
      `SELECT id FROM account WHERE email = $1 AND realm_id = $2`,
      [adminEmail, realmId]
    )

    if (result.rowCount === 0) {
      console.log(
        `[TOTP DB Helper] User ${adminEmail} not found in realm ${realmId}`
      )
      return
    }

    const userId = result.rows[0].id
    await disableUserTOTP(userId, realmId)
  } finally {
    client.release()
  }
}

export async function ensureAdminNoTOTP(
  adminEmail: string = 'admin@cas.com',
  realmId: string = 'admin'
): Promise<boolean> {
  const client = await pool.connect()
  let userId: string | null = null

  try {
    const result: QueryResult = await client.query(
      `SELECT id FROM account WHERE email = $1 AND realm_id = $2`,
      [adminEmail, realmId]
    )

    if (result.rowCount === 0) {
      console.log(
        `[TOTP DB Helper] User ${adminEmail} not found in realm ${realmId}`
      )
      return false
    }

    userId = result.rows[0].id
  } finally {
    client.release()
  }

  const config = await getUserTOTPConfig(userId, realmId)

  if (!config || !config.enabled) {
    console.log(`[TOTP DB Helper] Admin ${adminEmail} does not have TOTP enabled`)
    return false
  }

  await disableUserTOTP(userId, realmId)
  console.log(`[TOTP DB Helper] Admin ${adminEmail} TOTP disabled`)

  return true
}

export async function exampleUsage(): Promise<void> {
  console.log('=== TOTP Database Helper Example ===\n')

  console.log('1. Checking admin TOTP status...')
  const adminEmail = 'admin@cas.com'
  const realmId = 'admin'

  try {
    const adminHasTOTP = await ensureAdminNoTOTP(adminEmail, realmId)
    console.log(`   Admin TOTP disabled: ${adminHasTOTP}\n`)
  } catch (error) {
    console.log(`   Error: ${error}\n`)
  }

  console.log('2. Listing users with TOTP enabled...')
  try {
    const userIds = await listUsersWithTOTPEnabled(realmId)
    console.log(`   Found ${userIds.length} users with TOTP enabled`)
    if (userIds.length > 0) {
      console.log(`   User IDs: ${userIds.join(', ')}`)
    }
    console.log()
  } catch (error) {
    console.log(`   Error: ${error}\n`)
  }

  console.log('3. Getting realm TOTP settings...')
  try {
    const settings = await getRealmTOTPSettings(realmId)
    console.log(`   TOTP enabled: ${settings?.enabled}`)
    console.log(`   Force enabled: ${settings?.force_enabled}`)
    console.log()
  } catch (error) {
    console.log(`   Error: ${error}\n`)
  }

  console.log('4. Resetting realm TOTP...')
  try {
    await resetRealmTOTP(realmId)
    console.log('   Realm TOTP reset complete\n')
  } catch (error) {
    console.log(`   Error: ${error}\n`)
  }

  await closePool()
  console.log('=== Example Complete ===')
}

if (import.meta.url === `file://${process.argv[1]}`) {
  exampleUsage().catch(console.error)
}
