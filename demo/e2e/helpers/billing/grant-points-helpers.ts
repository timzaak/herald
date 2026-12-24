// US-PO-008 (admin UI grant) / US-TP-017 (SDK ext-API grant)

import { Page, expect, type APIRequestContext } from '@playwright/test'
import { SELECTORS } from '../../selectors'
import { makeExtApiRequest } from '../ext-api-helper'
import {
  CREDIT_BUCKET_NAMES,
  REGISTRATION_POOL_KEY,
} from './bucket-seed-ids'

// bucketId is REQUIRED on every grant (credit-bucket change): omitting it yields 400 grant_bucket_required
// (or the submit button stays disabled).
export interface GrantFormOptions {
  email: string
  amount: number
  reason: string
  // REQUIRED target Credit Bucket UUID (matched against the option's visible bucket display name).
  bucketId: string
  validityDays?: number
  permanent?: boolean
}

// bucketId is REQUIRED — a missing field yields a structured 400 grant_bucket_required.
export interface GrantPointsExtApiBody {
  userId: string
  amount: number
  reason: string
  bucketId: string
  validityDays?: number
  idempotencyKey?: string
}

export interface ApiKeyWithPermission {
  apiKey: string
  clientId: string
}


export async function openGrantDialog(
  page: Page,
  realmId: string,
): Promise<void> {
  const gp = SELECTORS.grantPoints
  const walletsUrl = `/${realmId}/manage/points/wallets`

  await page.goto(walletsUrl)
  await expect(page.locator('[data-testid="points-wallets-page"]')).toBeVisible()

  await page.locator(gp.grantPointsButton).click()
  await expect(page.locator(gp.formDialog)).toBeVisible()
}

export async function fillGrantForm(
  page: Page,
  options: GrantFormOptions,
): Promise<void> {
  const gp = SELECTORS.grantPoints

  const searchInput = page.locator(gp.userSearchInput)
  await searchInput.fill(options.email)

  const firstUserButton = page.locator(
    `${SELECTORS.grantPoints.formDialog} button:has-text("${options.email}")`,
  )
  await expect(firstUserButton).toBeVisible({ timeout: 10000 })
  await firstUserButton.click()

  const amountInput = page.locator(gp.amountInput)
  await amountInput.clear()
  await amountInput.fill(options.amount.toString())

  if (options.permanent) {
    const toggle = page.locator(gp.permanentToggle)
    const isChecked = await toggle.getAttribute('data-state')
    if (isChecked !== 'checked') {
      await toggle.click()
    }
  } else {
    // Dialog defaults to permanent mode; uncheck the toggle to enable the validity-days input.
    // Uncheck the toggle to enable the validity days input.
    const validityInput = page.locator(gp.validityDaysInput)
    if (await validityInput.isDisabled()) {
      await page.locator(gp.permanentToggle).click()
      await expect(validityInput).toBeEnabled({ timeout: 5000 })
    }
    const days = options.validityDays ?? 30
    const currentValue = await validityInput.inputValue()
    if (currentValue !== days.toString()) {
      await validityInput.clear()
      await validityInput.fill(days.toString())
    }
  }

  const reasonInput = page.locator(gp.reasonInput)
  await reasonInput.clear()
  await reasonInput.fill(options.reason)

  // Select is a Radix Select; options are matched by visible bucket display name resolved from bucket-seed-ids.ts.
  const bucketName = bucketDisplayName(options.bucketId)
  await page.locator(gp.bucketSelect).click()
  await page.getByRole('option', { name: bucketName }).click()
}

// Maps a seeded bucket KEY to its display name; any other value (UUID) is returned as-is and must match an
// option's visible name.
function bucketDisplayName(bucketIdOrKey: string): string {
  switch (bucketIdOrKey) {
    case REGISTRATION_POOL_KEY:
      return CREDIT_BUCKET_NAMES.PRIMARY_POOL
    case 'promo-pool':
      return CREDIT_BUCKET_NAMES.SECONDARY_POOL
    default:
      return bucketIdOrKey
  }
}

export async function confirmGrantDialog(page: Page): Promise<void> {
  const gp = SELECTORS.grantPoints

  await page.locator(gp.submitButton).click()

  await expect(page.locator(gp.confirmDialog)).toBeVisible({ timeout: 10000 })

  await page.locator(gp.confirmButton).click()

  await expect(page.locator(SELECTORS.common.toast)).toBeVisible({ timeout: 10000 })
}

export async function grantPointsViaUI(
  page: Page,
  realmId: string,
  options: GrantFormOptions,
): Promise<void> {
  await openGrantDialog(page, realmId)
  await fillGrantForm(page, options)
  await confirmGrantDialog(page)
}


export async function grantPointsViaExtApi(
  apiKey: string,
  realmId: string,
  body: GrantPointsExtApiBody,
): Promise<{ status: number; responseBody: unknown }> {
  const { status, body: responseBody } = await makeExtApiRequest({
    apiKey,
    method: 'POST',
    path: `/points/${realmId}/grant`,
    body,
  })

  return { status, responseBody }
}


// When permission is points.manage a custom role is created+assigned (built-in roles cannot be assigned to API
// keys — backend 400s). Other permission values assign no role.
// realmId param (default 'admin'): ext-API consume enforces realm isolation, so SDK demos targeting a user in
// realm-001 must mint the key there. Caller must be an admin of that realm.
// When provided and non-empty, temp client-app creation is SKIPPED and the key binds to this id — pass a seeded
// app (e.g. points-demo-app) so ensure_client_app_scope passes. Empty = create temp grant-test-app-${suffix}.
export async function createTestApiKeyWithPermission(
  page: Page,
  permission: string,
  testStartTime: number,
  realmId: string = 'admin',
  boundClientAppId: string = '',
  requestContext: APIRequestContext = page.context().request,
): Promise<ApiKeyWithPermission> {
  const suffix = testStartTime
  const clientAppName = `grant-test-app-${suffix}`
  const apiKeyName = `grant-test-key-${suffix}`

  const backendUrl =
    process.env.API_BASE_URL ||
    process.env.BASE_URL?.replace(/:\d+/, ':8080') ||
    'http://localhost:8080'

  // Skipped when the caller passed an existing boundClientAppId.
  let clientId: string
  if (boundClientAppId) {
    clientId = boundClientAppId
  } else {
    const clientAppResponse = await requestContext.post(
      `${backendUrl}/api/client`,
      {
        data: {
          clientId: clientAppName,
          name: clientAppName,
          redirectUris: ['https://example.com/callback'],
          enabled: true,
        },
      },
    )

    if (!clientAppResponse.ok()) {
      const text = await clientAppResponse.text()
      throw new Error(
        `Failed to create client app "${clientAppName}": ${clientAppResponse.status()} ${text}`,
      )
    }

    const clientAppBody = await clientAppResponse.json()
    clientId = clientAppBody.id ?? clientAppName
  }

  // All admin-plane routes (/api/client, /api/api-keys, ...) are session-scoped: the realm is pinned by the
    // admin-console bearer token, never by a path segment.
  // (/api/client, /api/api-keys, ...) are session-scoped: the realm is pinned
  // by the admin-console bearer token, never by a path segment.
  const apiKeyResponse = await requestContext.post(`${backendUrl}/api/api-keys`, {
    data: {
      name: apiKeyName,
      clientAppId: clientId,
    },
  })

  if (!apiKeyResponse.ok()) {
    const text = await apiKeyResponse.text()
    throw new Error(
      `Failed to create API key "${apiKeyName}": ${apiKeyResponse.status()} ${text}`,
    )
  }

  const apiKeyBody = await apiKeyResponse.json()
  const apiKey = apiKeyBody.key ?? ''
  const apiKeyId = apiKeyBody.id ?? ''

  if (apiKeyId) {
    await assignPermissionRoleToApiKey(
      requestContext,
      backendUrl,
      realmId,
      apiKeyId,
      suffix,
      permission,
    )
  }

  return { apiKey, clientId }
}

// Steps (session-scoped admin routes): find permission id, create custom role, assign permission, assign role to key.
async function assignPermissionRoleToApiKey(
  request: APIRequestContext,
  backendUrl: string,
  realmId: string,
  apiKeyId: string,
  suffix: number,
  permission: string,
): Promise<void> {
  const permListResponse = await request.get(
    `${backendUrl}/api/permission/define`,
  )
  if (!permListResponse.ok()) {
    throw new Error(
      `Failed to list permissions: ${permListResponse.status()} ${await permListResponse.text()}`,
    )
  }
  const permListBody = await permListResponse.json()
  // The response is ApiResult<Vec<PermissionResponse>>, serialized as bare array
  const permissions: { id: string; name: string }[] = Array.isArray(permListBody)
    ? permListBody
    : permListBody.items ?? []
  const targetPerm = permissions.find((p) => p.name === permission)
  if (!targetPerm) {
    throw new Error(
      `${permission} permission not found in realm ${realmId}. ` +
        `Available: ${permissions.map((p) => p.name).join(', ')}`,
    )
  }

  // is_builtin=false is required for API key assignment.
  const roleName = `test-${permission.replace('.', '-')}-${suffix}`
  const roleCreateResponse = await request.post(
    `${backendUrl}/api/roles/define`,
    {
      data: {
        name: roleName,
        description: `Auto-created test role with ${permission} permission`,
        clientId: 'admin-web-console',
      },
    },
  )
  if (!roleCreateResponse.ok()) {
    throw new Error(
      `Failed to create role "${roleName}": ${roleCreateResponse.status()} ${await roleCreateResponse.text()}`,
    )
  }
  const roleBody = await roleCreateResponse.json()
  const roleId = roleBody.id

  const assignPermResponse = await request.post(
    `${backendUrl}/api/roles/define/${roleId}/permissions`,
    {
      data: { permissionId: targetPerm.id },
    },
  )
  if (!assignPermResponse.ok()) {
    throw new Error(
      `Failed to assign ${permission} to role ${roleId}: ${assignPermResponse.status()} ${await assignPermResponse.text()}`,
    )
  }

  const assignRoleResponse = await request.put(
    `${backendUrl}/api/api-keys/${apiKeyId}/roles`,
    {
      data: { roleIds: [roleId] },
    },
  )
  if (!assignRoleResponse.ok()) {
    throw new Error(
      `Failed to assign role to API key ${apiKeyId}: ${assignRoleResponse.status()} ${await assignRoleResponse.text()}`,
    )
  }
}
