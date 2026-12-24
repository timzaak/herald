// US-PU-010 S5 - pre-granted future-effective credits are invisible and non-consumable; balance derivation
// and consume selection must both gate on effective_at <= NOW() (fails if either drops the clause).

import { expect } from '@playwright/test'

import { SELECTORS } from '../selectors'
import { verifyTestEnvironment } from '../helpers/environment-setup'
import { loginWithCredentials } from '../helpers/auth'
import { listBucketsViaApi, createAdminBearerContext } from '../helpers/billing/bucket-helpers'
import {
  createTestApiKeyWithPermission,
  type ApiKeyWithPermission,
} from '../helpers/billing/grant-points-helpers'
import { makeExtApiRequest } from '../helpers/ext-api-helper'
import { CREDIT_BUCKET_KEYS, CREDIT_BUCKET_REALMS } from '../helpers/billing/bucket-seed-ids'

// Shared demo fixtures: provides `demoLogger` (auto-finalized) + `loginPage`.
import { test, cleanupTestData } from '../fixtures/demo-page.fixtures'

const TEST_REALM = CREDIT_BUCKET_REALMS.POINTS // 'realm-001'
const POINTS_USER_EMAIL = 'user@realm-001.com'
const POINTS_USER_PASSWORD = 'password'
const REALM_ADMIN_EMAIL = 'admin@realm-001.com'
const REALM_ADMIN_PASSWORD = 'password'

const POINTS_DEMO_APP_CLIENT_ID = 'points-demo-app'

const GRANTED_TYPE_KEY = 'granted'

const PREGRANT_ISOLATION_GAP = 500

//
// Co-located IN-FILE rather than extracted to a helper module: this file is
// the single consumer and there is no reusable UI/POM surface around consume
// (it is a thin transport over the ext API). Mirrors the in-file consume
// helper shape already established by
// credit-bucket-purchase-consume-demo.e2e.ts.

interface ConsumePointsExtApiBody {
  userId: string
  amount: number
  clientAppId: string
  description?: string
  idempotencyKey?: string
}

/** Structured 409 error body (design). */
interface ConsumeErrorBody {
  code: string
  message: string
  have?: number
  need?: number
}

async function consumePointsViaExtApi(
  apiKey: string,
  realmId: string,
  body: ConsumePointsExtApiBody,
): Promise<{ status: number; body: ConsumeErrorBody | unknown }> {
  const { status, body: responseBody } = await makeExtApiRequest({
    apiKey,
    method: 'POST',
    path: `/points/${realmId}/consume`,
    body,
  })

  return { status, body: responseBody }
}

interface ExtPointsBalanceBody {
  balance: number
  topup_balance: number
  subscription_balance: number
  granted_balance: number
  registration_balance: number
  free_periodic_balance: number
}

async function readEffectiveBalanceViaExtApi(
  apiKey: string,
  realmId: string,
  userId: string,
): Promise<number> {
  const { status, body } = await makeExtApiRequest({
    apiKey,
    method: 'GET',
    path: `/points/${realmId}/balance?userId=${encodeURIComponent(userId)}`,
  })

  if (status !== 200) {
    throw new Error(
      `[DE-PU009] ext-API balance read failed: status=${status} body=${JSON.stringify(body)}`,
    )
  }

  const balanceBody = body as Partial<ExtPointsBalanceBody>
  if (typeof balanceBody?.balance !== 'number') {
    throw new Error(
      `[DE-PU009] ext-API balance response missing numeric balance: ${JSON.stringify(body)}`,
    )
  }

  return balanceBody.balance
}

interface SetupContext {
  primaryPoolBucketId: string
  demoUserId: string
  coveredClientAppId: string
  apiKey: ApiKeyWithPermission
}

let setupCtx: SetupContext | null = null

let setupStartTime = 0

// beforeAll — resolve ids + mint a realm-001 points.manage API key bound to
//             the covered client app

test.beforeAll(async ({ browser }) => {
  setupStartTime = Date.now()

  const context = await browser.newContext()
  const page = await context.newPage()

  try {
    // 1. Login as the realm-001 admin (carries points.manage; can mint API
    //    keys in realm-001). Same pattern as the credit-bucket
    //    purchase-consume demo's beforeAll.
    await loginWithCredentials(page, {
      realmId: TEST_REALM,
      email: REALM_ADMIN_EMAIL,
      password: REALM_ADMIN_PASSWORD,
    })

    // 2. Resolve the seeded primary-pool bucket UUID (the pregrant ledger row
    //    targets this bucket).
    const buckets = await listBucketsViaApi(page, TEST_REALM)
    const primary = buckets.find(
      (b) => b.bucketKey === CREDIT_BUCKET_KEYS.PRIMARY_POOL,
    )
    if (!primary) {
      throw new Error(
        `[DE-PU009 beforeAll] Seeded Credit Bucket directory missing primary-pool in ${TEST_REALM}. ` +
          `Ensure scripts/lib/demo_seed.py::_ensure_credit_buckets has run.`,
      )
    }

    // 3. Resolve the demo user UUID by email via the admin user list API.
    //    `context.request` only carries cookies, not the in-memory Bearer
    //    access token (auth-rewrite); admin user/client-app GETs 401 without
    //    the Bearer header. Build a one-shot Bearer context from the logged-in
    //    page (same pattern as bucket-helpers' listBucketsViaApi).
    const backendUrl =
      process.env.API_BASE_URL ||
      process.env.BASE_URL?.replace(/:\d+/, ':8080') ||
      'http://localhost:8080'
    const adminApi = await createAdminBearerContext(page, TEST_REALM)
    try {
    const usersResponse = await adminApi.get(
      `${backendUrl}/api/users?email=${encodeURIComponent(POINTS_USER_EMAIL)}`,
    )
    let demoUserId = ''
    if (usersResponse.ok()) {
      const usersBody = await usersResponse.json()
      const items = (usersBody?.items ?? []) as { id: string; email: string }[]
      const demoUser = items.find((u) => u.email === POINTS_USER_EMAIL)
      demoUserId = demoUser?.id ?? ''
    }
    if (!demoUserId) {
      throw new Error(
        `[DE-PU009 beforeAll] Could not resolve demo user UUID for ` +
          `${POINTS_USER_EMAIL} in ${TEST_REALM}.`,
      )
    }

    // 4. Resolve the `points-demo-app` client app UUID (covered by
    //    primary-pool; consume takes the UUID, not the client_id string).
    const clientAppResponse = await adminApi.get(
      `${backendUrl}/api/client`,
    )
    let coveredClientAppId = ''
    if (clientAppResponse.ok()) {
      const clientAppBody = await clientAppResponse.json()
      const items = (clientAppBody?.items ?? []) as {
        id: string
        clientId: string
      }[]
      const demoApp = items.find(
        (a) => a.clientId === POINTS_DEMO_APP_CLIENT_ID,
      )
      coveredClientAppId = demoApp?.id ?? ''
    }
    if (!coveredClientAppId) {
      throw new Error(
        `[DE-PU009 beforeAll] Could not resolve client app UUID for ` +
          `${POINTS_DEMO_APP_CLIENT_ID} in ${TEST_REALM}.`,
      )
    }

    // 5. Mint a realm-001 API key with points.manage, BOUND to the covered
    //    `points-demo-app` UUID. Binding lets consume's ensure_client_app_scope
    //    check (key's bound app == consume target app) pass, so the request
    //    reaches the real consume logic instead of a client_app-scope 403.
    //    Mirrors the purchase-consume demo's setup.
    const apiKey = await createTestApiKeyWithPermission(
      page,
      'points.manage',
      setupStartTime,
      TEST_REALM,
      coveredClientAppId,
      adminApi,
    )

    setupCtx = {
      primaryPoolBucketId: primary.id,
      demoUserId,
      coveredClientAppId,
      apiKey,
    }
    } finally {
      await adminApi.dispose().catch(() => {})
    }
  } finally {
    await context.close()
  }
})

test.afterEach(async ({ page }) => {
  await cleanupTestData(page, TEST_REALM, {
    keepUsers: [POINTS_USER_EMAIL],
  })
})

test.describe('[Regular User / SDK] 预发未来生效积分对普通用户不可见不可消费 (US-PU-010)', () => {
  test.beforeEach(async ({ page, loginPage }) => {
    await verifyTestEnvironment(page, {
      requiredRealms: [TEST_REALM],
      requiredUsers: [POINTS_USER_EMAIL],
    })

    // Login as the seeded regular user. `loginPage.loginAsUser` clears
    // cookies, goes through the real login form, and verifies the X-Auth
    // cookie — same pattern as the credit-bucket balance-history demo.
    await loginPage.loginAsUser(
      POINTS_USER_EMAIL,
      POINTS_USER_PASSWORD,
      TEST_REALM,
    )
  })

  test('US-PU-010 断言1: 预发积分不计入普通用户可见余额 (granted 类型芯片不渲染)', async ({
    page,
  }) => {
    expect(setupCtx, 'beforeAll must have resolved ids').not.toBeNull()
    const { primaryPoolBucketId } = setupCtx!

    await test.step('Given: 打开普通用户积分页并等待 primary-pool 卡片渲染', async () => {
      await page.goto(`/${TEST_REALM}/user/points`)
      await expect(page.locator(SELECTORS.pointsUser.page)).toBeVisible()

      // Wait for the primary-pool balance card to render (loading skeleton
      // uses the bucket-less `points-balance-card` testid; once loaded, the
      // per-bucket card appears).
      await expect(
        page.locator(
          SELECTORS.pointsUser.balanceCardByBucket(primaryPoolBucketId),
        ),
      ).toBeVisible({ timeout: 15000 })
    })

    await test.step('Then: granted 类型芯片不渲染 (预发积分被派生余额谓词排除)', async () => {
      // WHY this encodes intent (Rule 9): the seed's ONLY granted_credit row
      // for this user is the pregrant (effective_at = NOW() + 365d). The
      // derived `granted` balance is the SUM of granted_credit rows that pass
      // the availability predicate; the pregrant is excluded by
      //   (effective_at IS NULL OR effective_at <= NOW())
      // so the derived `granted` balance is 0. PointsBalanceCard renders a
      // per-type chip ONLY when `value` is truthy (`if (!value) return null`),
      // so the `granted` chip is structurally ABSENT. If the effective_at
      // predicate regresses on the balance read path, the pregrant would
      // count as 1000 and the chip WOULD render → this assertion fails.
      const grantedChip = page.locator(
        SELECTORS.pointsUser.balanceType(primaryPoolBucketId, GRANTED_TYPE_KEY),
      )
      await expect(
        grantedChip,
        'granted per-type chip must be absent: the future-effective pregrant ' +
          'is excluded from the derived balance (regression in the ' +
          'effective_at predicate would make this chip render with 1000)',
      ).toHaveCount(0)
    })

    await test.step('Sanity: primary-pool 总余额仍为正值 (其他有效积分可见)', async () => {
      // Positive control: the primary-pool total IS rendered and is positive
      // (topup 3000 + subscription 1900, possibly + registration/free). This
      // guards against a false pass where the whole card failed to render.
      const totalEl = page.locator(
        SELECTORS.pointsUser.balanceTotalByBucket(primaryPoolBucketId),
      )
      await expect(totalEl).toBeVisible()
      const total = parseAmount(await totalEl.textContent())
      expect(total, 'primary-pool effective total must be positive').toBeGreaterThan(0)
    })
  })

  // Assertion 2 — pregrant is NOT consumable (isolated insufficient_points)

  test('US-PU009 断言2: 预发积分不可消费 (E+500 → 409 insufficient_points)', async () => {
    expect(setupCtx, 'beforeAll must have resolved ids').not.toBeNull()
    const { demoUserId, coveredClientAppId, apiKey } = setupCtx!

    let effectiveTotal = 0

    await test.step('Given: 读取普通用户当前有效总余额 E (跨所有持有的桶)', async () => {
      // `balance` — NOT the FE-D04 UI card. After the FE-D04 refactor,
      // PointsBalanceCard renders ONLY the pool model (topup/registration/
      // granted) and excludes subscription, so summing the per-bucket UI cells
      // under-reports E (3000, not 4900). The ext-API `balance` is the
      // authoritative effective consumable total (topup + subscription +
      // granted + registration + free_periodic), derived under the SAME
      // availability predicate (effective_at/expires_at) as the consume path,
      // so it excludes the future-effective pregrant while INCLUDING
      // subscription. The `points.manage` key covers this endpoint via the
      // permission hierarchy (manage > view).
      effectiveTotal = await readEffectiveBalanceViaExtApi(
        apiKey.apiKey,
        TEST_REALM,
        demoUserId,
      )

      // E is at least the seeded effective primary-pool ledgers
      // (topup 3000 + subscription 1900 = 4900); read at test time to avoid
      // hardcoding (registration/free-periodic may add to it).
      expect(
        effectiveTotal,
        'effective available balance E must be >= 4900 (seeded topup 3000 + ' +
          'subscription 1900); if lower, the seed or the read path changed',
      ).toBeGreaterThanOrEqual(4900)
    })

    const consumeAmount = effectiveTotal + PREGRANT_ISOLATION_GAP

    let response: { status: number; body: ConsumeErrorBody | unknown }

    await test.step('When: SDK 消费 amount = E + 500 (隔离预发的 1000)', async () => {
      // WHY this isolates the pregrant: the gap (500) is < the pregrant
      // amount (1000) but > any plausible per-test free-periodic drift
      // (~50). If the pregrant were consumable, available would be
      // E + 1000 >= E + 500 → success; since it is NOT consumable,
      // available = E < E + 500 → 409 insufficient_points. The consume MUST
      // fail, so it spends nothing (no cleanup of spent points needed).
      response = await consumePointsViaExtApi(apiKey.apiKey, TEST_REALM, {
        userId: demoUserId,
        amount: consumeAmount,
        clientAppId: coveredClientAppId,
        description: 'DE-PU009 assertion 2: pregrant must not be consumable',
        idempotencyKey: `de-pu009-s2-${setupStartTime}-${Date.now()}`,
      })
    })

    await test.step('Then: 响应 409 insufficient_points (预发未被计入可消费额)', async () => {
      expect(response!.status).toBe(409)
      const body = response!.body as ConsumeErrorBody
      expect(body?.code, 'consume must be rejected as insufficient_points').toBe(
        'insufficient_points',
      )
      // The design contract surfaces have/need on this error. `need`
      // echoes the requested amount; `have` is the effective available total
      // (E, NOT E + the pregrant). Asserting need pins the requested amount
      // and have < need confirms the pregrant did not enlarge availability.
      expect(body?.need).toBe(consumeAmount)
      expect(typeof body?.have).toBe('number')
      expect(body!.have!, 'effective available (have) must be < requested').toBeLessThan(
        consumeAmount,
      )
    })
  })

  test('US-PU-010 断言3: 管理员/审计 effective_at 可见性 (loud-noted, deferred)', async ({
    page,
  }) => {
    // LOUD NOTE — assertion 3 SKIPPED at runtime with justification.
    //
    // The point-time design (US-PU-010, docs/user-stories/billing/points-user.md) exposes
    // `effective_at` to admins/auditors ONLY via `PointsTransactionResponse`
    // (admin path fills it; `points.view` path forces it to None + skips
    // serialization). But the seed inserts the pregrant as a LEDGER row
    // ONLY — there is NO corresponding `points_transactions` row — and
    // `effective_at` lives on the ledger, not the transactions table.
    // Therefore, today there is NO admin UI/API surface that surfaces a raw
    // ledger row's `effective_at`:
    //   - The admin transactions view (GET /api/points/{realmId}/transactions)
    //     has no transaction row to return for the pregrant.
    //   - The admin wallets view surfaces derived balances + analytics, not
    //     raw ledger rows or their `effective_at`.
    //
    // A clean admin-side assertion would require either:
    //   (a) adding a `points_transactions` row for the pregrant to the seed
    //       (out of scope — task says do NOT modify the seed), OR
    //   (b) a new admin ledger/audit view exposing raw ledger `effective_at`
    //       (out of scope — zero new frontend, PRD §7).
    //
    // US-PU-010 (the pregrant is invisible to the regular user and not
    // consumable). Assertion 3 is admin/audit-only and is loud-noted here
    // rather than faked. This test.step exists only to document the gap.
    //
    // Minimal positive control so this test is not vacuous: re-confirm the
    // regular user's granted chip is still absent (cheap, mirrors
    // assertion 1's load-bearing check).
    expect(setupCtx, 'beforeAll must have resolved ids').not.toBeNull()
    const { primaryPoolBucketId } = setupCtx!

    await page.goto(`/${TEST_REALM}/user/points`)
    await expect(page.locator(SELECTORS.pointsUser.page)).toBeVisible()
    await expect(
      page.locator(
        SELECTORS.pointsUser.balanceCardByBucket(primaryPoolBucketId),
      ),
    ).toBeVisible({ timeout: 15000 })
    await expect(
      page.locator(
        SELECTORS.pointsUser.balanceType(primaryPoolBucketId, GRANTED_TYPE_KEY),
      ),
    ).toHaveCount(0)
  })
})

function parseAmount(text: string | null): number {
  if (!text) return 0
  const cleaned = text.replace(/[^\d-]/g, '')
  const n = parseInt(cleaned, 10)
  return Number.isNaN(n) ? 0 : n
}
