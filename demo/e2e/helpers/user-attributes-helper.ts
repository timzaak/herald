// US-UA-001/002/005. Definition names MUST use the `ua-demo-` prefix so cleanup never orphans into other demos.
// Cleanup order: clear the seeded user's values FIRST (null write is legal while the definition exists), then
// delete definitions — clearing an undeclared attribute is rejected (DEC-user-attributes-001).
import type { APIRequestContext } from '@playwright/test'

const BASE_URL = process.env.BASE_URL || 'http://localhost:3000'

export interface UserAttributeDefinitionSeed {
  name: string
  displayName: string
  valueType?: 'string' | 'integer' | 'decimal'
  required?: boolean
  maxLength?: number | null
  enumOptions?: string[] | null
  regex?: string | null
  multiValue?: boolean
  selfEditable?: boolean
  thirdPartyVisible?: boolean
}

/** One entry of GET /api/users/{userId}/attributes (definition fields inlined). */
export interface UserAttributeEntry {
  name: string
  values: string[]
  [key: string]: unknown
}

function assertUaDemoPrefix(name: string): void {
  if (!name.startsWith('ua-demo-')) {
    throw new Error(
      `[user-attributes-helper] definition name must use the "ua-demo-" prefix: got "${name}"`
    )
  }
}

async function readErrorBody(response: {
  status: () => number
  text: () => Promise<string>
}): Promise<string> {
  return `${response.status()} ${await response.text().catch(() => '<unreadable body>')}`
}

/** Declare one attribute definition (POST /api/user-attributes, 201). */
export async function declareUserAttribute(
  api: APIRequestContext,
  definition: UserAttributeDefinitionSeed
): Promise<void> {
  assertUaDemoPrefix(definition.name)
  const response = await api.post(`${BASE_URL}/api/user-attributes`, {
    data: {
      name: definition.name,
      displayName: definition.displayName,
      valueType: definition.valueType ?? 'string',
      required: definition.required ?? false,
      maxLength: definition.maxLength ?? null,
      enumOptions: definition.enumOptions ?? null,
      regex: definition.regex ?? null,
      multiValue: definition.multiValue ?? false,
      selfEditable: definition.selfEditable ?? false,
      thirdPartyVisible: definition.thirdPartyVisible ?? false,
    },
  })
  if (!response.ok()) {
    throw new Error(
      `[user-attributes-helper] declaring "${definition.name}" failed: ${await readErrorBody(response)}`
    )
  }
}

export async function deleteUserAttributeDefinition(
  api: APIRequestContext,
  name: string
): Promise<void> {
  assertUaDemoPrefix(name)
  try {
    const response = await api.delete(`${BASE_URL}/api/user-attributes/${name}`)
    if (!response.ok() && response.status() !== 404) {
      console.warn(
        `[user-attributes-helper] deleting "${name}" failed: ${await readErrorBody(response)}`
      )
    }
  } catch (error) {
    console.warn(`[user-attributes-helper] deleting "${name}" threw:`, error)
  }
}

export async function listUserAttributeDefinitions(
  api: APIRequestContext
): Promise<Array<{ name: string; [key: string]: unknown }>> {
  const response = await api.get(`${BASE_URL}/api/user-attributes`)
  if (!response.ok()) {
    throw new Error(
      `[user-attributes-helper] listing definitions failed: ${await readErrorBody(response)}`
    )
  }
  const data = (await response.json()) as { definitions?: Array<{ name: string }> }
  return data.definitions ?? []
}

export async function getUserAttributes(
  api: APIRequestContext,
  userId: string
): Promise<UserAttributeEntry[]> {
  const response = await api.get(`${BASE_URL}/api/users/${userId}/attributes`)
  if (!response.ok()) {
    throw new Error(
      `[user-attributes-helper] reading attributes of ${userId} failed: ${await readErrorBody(response)}`
    )
  }
  const data = (await response.json()) as { attributes?: UserAttributeEntry[] }
  return data.attributes ?? []
}

export async function setUserAttributes(
  api: APIRequestContext,
  userId: string,
  attributes: Record<string, string | string[] | null>
): Promise<void> {
  const response = await api.put(`${BASE_URL}/api/users/${userId}/attributes`, {
    data: { attributes },
  })
  if (!response.ok()) {
    throw new Error(
      `[user-attributes-helper] writing attributes of ${userId} failed: ${await readErrorBody(response)}`
    )
  }
}

export async function lookupUserIdByEmail(
  api: APIRequestContext,
  email: string
): Promise<string> {
  const response = await api.get(
    `${BASE_URL}/api/users?email=${encodeURIComponent(email)}&pageSize=50`
  )
  if (!response.ok()) {
    throw new Error(
      `[user-attributes-helper] looking up ${email} failed: ${await readErrorBody(response)}`
    )
  }
  const data = (await response.json()) as { items?: Array<{ id?: string; email?: string }> }
  const match = (data.items ?? []).find(user => user.email === email)
  if (!match?.id) {
    throw new Error(`[user-attributes-helper] no user with email "${email}" found`)
  }
  return match.id
}

export async function clearUserAttributes(
  api: APIRequestContext,
  userId: string,
  names: string[]
): Promise<void> {
  if (names.length === 0) return
  const attributes: Record<string, null> = {}
  for (const name of names) {
    assertUaDemoPrefix(name)
    attributes[name] = null
  }
  try {
    await setUserAttributes(api, userId, attributes)
  } catch (error) {
    // Best-effort: a leftover value in hidden state is the documented
    // fallback (delete-keeps-values); never mask the original test failure.
    console.warn(`[user-attributes-helper] clearing attributes of ${userId} failed:`, error)
  }
}
