// US-TP-017

import { test, expect } from '../fixtures/demo-page.fixtures'
import type { APIRequestContext } from '@playwright/test'
import { createBearerApiContext, DEMO_ADMIN } from '../helpers/auth'
import { LoginPage } from '../pages/login-page'
import { verifyTestEnvironment } from '../helpers/environment-setup'
import {
  grantPointsViaExtApi,
  createTestApiKeyWithPermission,
  type ApiKeyWithPermission,
} from '../helpers/billing/grant-points-helpers'
import { makeExtApiRequest } from '../helpers/ext-api-helper'
import { listBucketsViaApi } from '../helpers/billing/bucket-helpers'
import { CREDIT_BUCKET_KEYS } from '../helpers/billing/bucket-seed-ids'

// Must be valid UUID format — a non-UUID string triggers 400 InvalidUserIdFormat instead of 404.
const NONEXISTENT_USER_ID = '00000000-0000-0000-0000-000000000000'

const CROSS_REALM_ID = 'nonexistent-realm'

// Scope-hardened grant_points_ext rejects keys on ordinary client apps unless the bucket is covered; the seeded
// admin-realm primary-pool has no coverage rows, so the happy-path key binds to the scope-exempt admin-api-client.
const ADMIN_API_CLIENT_ID = 'admin-api-client'

test.describe('[SDK Ext API] Grant Points Demo Tests (US-TP-017)', () => {
  let apiKeyWithPermission: ApiKeyWithPermission
  let apiKeyWithoutPermission: ApiKeyWithPermission
  let adminUserUuid: string
  // bucketId is REQUIRED on ext-API grants; the '' sentinel is tolerated by error-path tests (S4-S6) whose
  // realm/permission/user check fails first.
  let targetBucketId: string
  let setupStartTime: number

  test.beforeAll(async ({ browser }) => {
    setupStartTime = Date.now()

    const context = await browser.newContext()
    const page = await context.newPage()
    let apiContext: APIRequestContext | undefined

    try {
      const loginPage = new LoginPage(page)
      await loginPage.loginAsAdmin(
        DEMO_ADMIN.email,
        DEMO_ADMIN.password,
        DEMO_ADMIN.realmId,
      )
      apiContext = await createBearerApiContext(loginPage.getAccessToken())

      const adminApiAppId = await resolveClientAppId(
        apiContext,
        DEMO_ADMIN.realmId,
        ADMIN_API_CLIENT_ID,
      )

      // The permission param is a placeholder — actual permissions come from roles assigned to the key; the demo env
      // must have a points.manage role for S1-S3 to pass.
      apiKeyWithPermission = await createTestApiKeyWithPermission(
        page,
        'points.manage',
        setupStartTime,
        DEMO_ADMIN.realmId,
        adminApiAppId,
        apiContext,
      )

      apiKeyWithoutPermission = await createTestApiKeyWithPermission(
        page,
        'clients.view',
        setupStartTime + 1,
        DEMO_ADMIN.realmId,
        '',
        apiContext,
      )

      const backendUrl =
        process.env.API_BASE_URL ||
        process.env.BASE_URL?.replace(/:\d+/, ':8080') ||
        'http://localhost:8080'

      const usersResponse = await apiContext.get(
        `${backendUrl}/api/users?email=${encodeURIComponent(DEMO_ADMIN.email)}`,
      )
      if (usersResponse.ok()) {
        const usersBody = await usersResponse.json()
        const items = usersBody.items ?? []
        const adminUser = items.find(
          (u: { email: string }) => u.email === DEMO_ADMIN.email,
        )
        if (adminUser) {
          adminUserUuid = adminUser.id
        }
      }

      if (!adminUserUuid) {
        console.warn(
          '[SDK Grant Points] Could not resolve admin user UUID. ' +
            'Happy-path tests (S1-S3) will fail. ' +
            'Ensure the demo environment has the admin user seeded.',
        )
        adminUserUuid = ''
      }

      try {
        const buckets = await listBucketsViaApi(page, DEMO_ADMIN.realmId, apiContext)
        const primary = buckets.find(
          (b) => b.bucketKey === CREDIT_BUCKET_KEYS.PRIMARY_POOL,
        )
        targetBucketId = primary?.id ?? ''
      } catch (error) {
        console.warn(
          '[SDK Grant Points] Could not resolve admin-realm primary-pool bucket:',
          error,
        )
        targetBucketId = ''
      }

      if (!targetBucketId) {
        console.warn(
          '[SDK Grant Points] primary-pool bucket not found in admin realm. ' +
            'Happy-path tests (S1-S3) will fail with 400 grant_bucket_required. ' +
            'Ensure scripts/lib/demo_seed.py::_ensure_credit_buckets has run.',
        )
      }
    } finally {
      await apiContext?.dispose()
      await context.close()
    }
  })

  test.beforeEach(async ({ page }) => {
    await verifyTestEnvironment(page, {
      requiredRealms: [DEMO_ADMIN.realmId],
      requiredUsers: [DEMO_ADMIN.email],
    })
  })

  test.afterAll(async ({ browser }) => {
    if (!setupStartTime) return

    const context = await browser.newContext()
    const page = await context.newPage()
    let apiContext: APIRequestContext | undefined

    try {
      const loginPage = new LoginPage(page)
      await loginPage.loginAsAdmin(
        DEMO_ADMIN.email,
        DEMO_ADMIN.password,
        DEMO_ADMIN.realmId,
      )
      apiContext = await createBearerApiContext(loginPage.getAccessToken())

      const backendUrl =
        process.env.API_BASE_URL ||
        process.env.BASE_URL?.replace(/:\d+/, ':8080') ||
        'http://localhost:8080'

      // Cleanup: delete client apps created during beforeAll (grant-test-app-${suffix1} no longer exists; lookup no-ops).
      const suffix1 = setupStartTime
      const suffix2 = setupStartTime + 1
      const appNames = [`grant-test-app-${suffix1}`, `grant-test-app-${suffix2}`]

      for (const appName of appNames) {
        try {
          const listRes = await apiContext.get(
            `${backendUrl}/api/client?page=0&pageSize=100`,
          )
          if (!listRes.ok()) continue
          const listBody = await listRes.json()
          const items = listBody.items ?? []
          const app = items.find((item: { clientId: string }) => item.clientId === appName)
          if (!app?.id) continue

          await apiContext.delete(`${backendUrl}/api/client/${app.id}`)
        } catch (error) {
          console.warn(`[Cleanup] Failed to delete client app "${appName}":`, error)
        }
      }
    } catch (error) {
      console.warn('[Cleanup] Failed to delete test client apps:', error)
    } finally {
      await apiContext?.dispose()
      await context.close()
    }
  })

  test('S1: Grant points with validity days returns 200 with transaction details', async () => {
    const amount = 100
    const reason = 'Level up bonus'
    const validityDays = 30

    await test.step('Given: SDK is initialized with API key that has points.manage permission', async () => {
      expect(apiKeyWithPermission.apiKey.length).toBeGreaterThan(0)
      expect(adminUserUuid.length).toBeGreaterThan(0)
    })

    let response: { status: number; responseBody: unknown }

    await test.step('When: Grant 100 points with 30-day validity to a user', async () => {
      response = await grantPointsViaExtApi(
        apiKeyWithPermission.apiKey,
        DEMO_ADMIN.realmId,
        {
          userId: adminUserUuid,
          amount,
          reason,
          validityDays,
          bucketId: targetBucketId,
        },
      )
    })

    await test.step('Then: Response status is 200 and contains transaction details with expiresAt', async () => {
      expect(response!.status).toBe(200)

      const body = response!.responseBody as Record<string, unknown>
      expect(body.transactionId).toBeDefined()
      expect(typeof body.transactionId).toBe('string')
      expect(body.amount).toBe(amount)
      expect(body.expiresAt).toBeDefined()
      expect(body.expiresAt).not.toBeNull()
    })
  })

  test('S2: Grant permanent points returns 200 with null expiresAt', async () => {
    const amount = 50
    const reason = 'Permanent reward'

    await test.step('Given: SDK is initialized with API key that has points.manage permission', async () => {
      expect(apiKeyWithPermission.apiKey.length).toBeGreaterThan(0)
      expect(adminUserUuid.length).toBeGreaterThan(0)
    })

    let response: { status: number; responseBody: unknown }

    await test.step('When: Grant 50 permanent points (no validityDays) to a user', async () => {
      response = await grantPointsViaExtApi(
        apiKeyWithPermission.apiKey,
        DEMO_ADMIN.realmId,
        {
          userId: adminUserUuid,
          amount,
          reason,
          bucketId: targetBucketId,
        },
      )
    })

    await test.step('Then: Response status is 200 and expiresAt is null (permanent)', async () => {
      expect(response!.status).toBe(200)

      const body = response!.responseBody as Record<string, unknown>
      expect(body.transactionId).toBeDefined()
      expect(body.amount).toBe(amount)
      expect(body.expiresAt).toBeNull()
    })
  })

  test('S3: Amount = 0 returns 400 validation error', async () => {
    await test.step('Given: SDK is initialized with a valid API key', async () => {
      expect(apiKeyWithPermission.apiKey.length).toBeGreaterThan(0)
      expect(adminUserUuid.length).toBeGreaterThan(0)
    })

    let response: { status: number; responseBody: unknown }

    await test.step('When: Attempt to grant 0 points', async () => {
      response = await grantPointsViaExtApi(
        apiKeyWithPermission.apiKey,
        DEMO_ADMIN.realmId,
        {
          userId: adminUserUuid,
          amount: 0,
          reason: 'Invalid amount test',
          bucketId: targetBucketId,
        },
      )
    })

    await test.step('Then: Response status is 400 with validation error', async () => {
      expect(response!.status).toBe(400)

      const body = response!.responseBody as Record<string, unknown>
      expect(body.message).toBeDefined()
    })
  })

  test('S4: API key without points.manage permission returns 403', async () => {
    await test.step('Given: SDK uses API key WITHOUT points.manage permission', async () => {
      expect(apiKeyWithoutPermission.apiKey.length).toBeGreaterThan(0)
    })

    let response: { status: number; responseBody: unknown }

    await test.step('When: Attempt to grant points using unprivileged API key', async () => {
      response = await grantPointsViaExtApi(
        apiKeyWithoutPermission.apiKey,
        DEMO_ADMIN.realmId,
        {
          userId: adminUserUuid || NONEXISTENT_USER_ID,
          amount: 100,
          reason: 'Should be rejected',
          bucketId: targetBucketId,
        },
      )
    })

    await test.step('Then: Response status is 403 (permission denied)', async () => {
      expect(response!.status).toBe(403)

      const body = response!.responseBody as Record<string, unknown>
      expect(body.message).toBeDefined()
    })
  })

  test('S5: Non-existent user with valid UUID returns 404', async () => {
    await test.step('Given: SDK is initialized and target user does not exist', async () => {
      expect(apiKeyWithPermission.apiKey.length).toBeGreaterThan(0)
    })

    let response: { status: number; responseBody: unknown }

    await test.step('When: Attempt to grant points to non-existent user', async () => {
      response = await grantPointsViaExtApi(
        apiKeyWithPermission.apiKey,
        DEMO_ADMIN.realmId,
        {
          userId: NONEXISTENT_USER_ID,
          amount: 100,
          reason: 'User not found test',
          // 4b bucket-scope check runs before user lookup; the scope-exempt key lets this reach the 404 branch.
          bucketId: targetBucketId,
        },
      )
    })

    await test.step('Then: Response status is 404 (user not found)', async () => {
      expect(response!.status).toBe(404)

      const body = response!.responseBody as Record<string, unknown>
      expect(body.message).toBeDefined()
    })
  })

  test('S6: Cross-realm grant returns 403 forbidden', async () => {
    await test.step('Given: API key belongs to admin realm', async () => {
      expect(apiKeyWithPermission.apiKey.length).toBeGreaterThan(0)
    })

    let response: { status: number; responseBody: unknown }

    await test.step('When: Attempt to grant points in a different realm', async () => {
      response = await grantPointsViaExtApi(
        apiKeyWithPermission.apiKey,
        CROSS_REALM_ID,
        {
          userId: NONEXISTENT_USER_ID,
          amount: 100,
          reason: 'Cross-realm test',
          bucketId: targetBucketId,
        },
      )
    })

    await test.step('Then: Response status is 403 (cross-realm forbidden)', async () => {
      expect(response!.status).toBe(403)

      const body = response!.responseBody as Record<string, unknown>
      expect(body.message).toBeDefined()
    })
  })
})

async function resolveClientAppId(
  request: APIRequestContext,
  realmId: string,
  clientId: string,
): Promise<string> {
  const backendUrl =
    process.env.API_BASE_URL ||
    process.env.BASE_URL?.replace(/:\d+/, ':8080') ||
    'http://localhost:8080'
  const resp = await request.get(`${backendUrl}/api/client?page=0&pageSize=100`)
  if (!resp.ok()) {
    throw new Error(
      `could not list client apps in ${realmId}: ${resp.status()} ${await resp.text()}`,
    )
  }
  const body = await resp.json()
  const raw: unknown = Array.isArray(body)
    ? body
    : (body as { data?: unknown }).data ??
      (body as { items?: unknown }).items ??
      []
  const apps: { id: string; clientId?: string; client_id?: string }[] =
    Array.isArray(raw) ? raw : []
  const hit = apps.find((a) => (a.clientId ?? a.client_id) === clientId)
  if (!hit) {
    throw new Error(
      `client app ${clientId} not found in ${realmId}; available: ${apps.map((a) => a.clientId ?? a.client_id).join(', ')}`,
    )
  }
  return hit.id
}
