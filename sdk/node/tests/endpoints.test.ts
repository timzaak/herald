/**
 * Endpoint coverage for the non-permission methods, mirroring the Rust
 * crate's tests. WHY: these tests pin the exact wire contract (paths,
 * camelCase body fields, list-response unwrapping) that third-party Node
 * servers depend on — a drift here breaks integrations at runtime, not at
 * compile time.
 */

import { describe, expect, it } from 'vitest'
import { http, HttpResponse } from 'msw'
import { HeraldClient, HeraldSdkError, type PointsBalanceResponse, type UserAttributes } from '../src'
import { server } from './mocks/server'
import { API_KEY, BASE_URL } from './helpers'

const client = () => new HeraldClient(BASE_URL, API_KEY)

describe('billing', () => {
  it('lists only the requested user and page', async () => {
    server.use(http.get(`${BASE_URL}/api/ext/bill/realm1/users/user1/subscriptions`, ({request}) => {
      expect(new URL(request.url).searchParams.get('page')).toBe('2')
      return HttpResponse.json({items: [], total: 1})
    }))
    expect((await client().listUserSubscriptions('realm1', 'user1', 2)).total).toBe(1)
  })

  it('getSubscription hits the ext billing path and parses the detail', async () => {
    server.use(
      http.get(`${BASE_URL}/api/ext/bill/realm1/subscriptions/sub-123`, () =>
        HttpResponse.json({
          id: 'sub-123',
          status: 'active',
          entitlementKey: 'basic-plan',
          paymentProvider: 'stripe',
          currentPeriodStart: null,
          currentPeriodEnd: null,
          cancelAt: null,
          cancelAtPeriodEnd: null,
          createdAt: '2025-01-01T00:00:00Z',
          updatedAt: '2025-01-01T00:00:00Z',
        }),
      ),
    )

    const sub = await client().getSubscription('realm1', 'sub-123')

    expect(sub.status).toBe('active')
    expect(sub.entitlementKey).toBe('basic-plan')
  })
})

describe('points', () => {
  // WHY: callers consume the balance pool by pool and use `expiresAt` for
  // expiry warnings. `PointsBalanceResponse` claims to mirror the wire shape,
  // so the payload here is the backend's full response — a field the backend
  // sends without a counterpart on the type fails the type-check below.
  const backendBalance = {
    userId: 'user-1',
    balance: 120,
    topupBalance: 100,
    subscriptionBalance: 10,
    grantedBalance: 5,
    registrationBalance: 5,
    freePeriodicBalance: 0,
    totalPaidGranted: 110,
    totalRecharged: 110,
    totalConsumed: 30,
    unit: 'points',
    currency: 'points',
    updatedAt: '2026-12-01T00:00:00Z',
    expiresAt: '2026-12-20T00:00:00Z',
  } satisfies PointsBalanceResponse

  it('getBalance passes userId as a query parameter', async () => {
    let capturedUrl = ''
    server.use(
      http.get(`${BASE_URL}/api/ext/points/realm1/balance`, ({ request }) => {
        capturedUrl = request.url
        return HttpResponse.json(backendBalance)
      }),
    )

    const balance = await client().getBalance('realm1', 'user-1')

    expect(new URL(capturedUrl).searchParams.get('userId')).toBe('user-1')
    expect(balance.balance).toBe(120)
  })

  it('getBalance returns every wire field, including the per-pool balances and expiry', async () => {
    server.use(
      http.get(`${BASE_URL}/api/ext/points/realm1/balance`, () =>
        HttpResponse.json(backendBalance),
      ),
    )

    const balance = await client().getBalance('realm1', 'user-1')

    expect(balance).toEqual(backendBalance)
  })

  it('consumePoints sends the camelCase body contract', async () => {
    let capturedBody: Record<string, unknown> | undefined
    server.use(
      http.post(`${BASE_URL}/api/ext/points/realm1/consume`, async ({ request }) => {
        capturedBody = (await request.json()) as Record<string, unknown>
        return HttpResponse.json({
          userId: 'user-1',
          amount: 100,
          correlationId: 'corr-1',
          transactions: [
            {
              transactionId: 'tx-1',
              bucketId: 'bucket-1',
              walletId: 'wallet-1',
              userId: 'user-1',
              amount: 100,
              balanceAfter: 400,
            },
          ],
          allocations: [
            {
              bucketId: 'bucket-1',
              walletId: 'wallet-1',
              ledgerId: 'ledger-1',
              creditType: 'topup',
              allocatedAmount: 100,
            },
          ],
        })
      }),
    )

    const result = await client().consumePoints(
      'realm1',
      'user-1',
      'app-1',
      100,
      'Purchase item X',
      'idem-123',
    )

    expect(capturedBody).toEqual({
      userId: 'user-1',
      clientAppId: 'app-1',
      amount: 100,
      description: 'Purchase item X',
      idempotencyKey: 'idem-123',
    })
    expect(result.transactions[0]?.balanceAfter).toBe(400)
  })

  it('grantPoints sends bucketId/reason and parses expiresAt', async () => {
    let capturedBody: Record<string, unknown> | undefined
    server.use(
      http.post(`${BASE_URL}/api/ext/points/realm1/grant`, async ({ request }) => {
        capturedBody = (await request.json()) as Record<string, unknown>
        return HttpResponse.json({
          transactionId: 'tx-9',
          userId: 'user-1',
          bucketId: 'bucket-1',
          amount: 200,
          grantedBalance: 200,
          balance: 200,
          expiresAt: '2026-07-01T00:00:00Z',
        })
      }),
    )

    const result = await client().grantPoints('realm1', 'user-1', 'bucket-1', 200, 'campaign', 30)

    expect(capturedBody).toEqual({
      userId: 'user-1',
      bucketId: 'bucket-1',
      amount: 200,
      reason: 'campaign',
      validityDays: 30,
    })
    expect(result.expiresAt).toBe('2026-07-01T00:00:00Z')
  })

  it('getTransaction hits the per-transaction path and parses null optionals', async () => {
    server.use(
      http.get(`${BASE_URL}/api/ext/points/realm1/transactions/tx-1`, () =>
        HttpResponse.json({
          transactionId: 'tx-1',
          walletId: 'wallet-1',
          userId: 'user-1',
          transactionType: 'consume',
          amount: 100,
          balanceAfter: 400,
          description: null,
          clientAppId: 'app-1',
          subscriptionId: null,
          externalRefId: null,
          createdAt: '2025-01-01T00:00:00Z',
        }),
      ),
    )

    const tx = await client().getTransaction('realm1', 'tx-1')

    expect(tx.transactionType).toBe('consume')
    expect(tx.clientAppId).toBe('app-1')
    expect(tx.description).toBeNull()
  })
})

describe('realms', () => {
  const realmDetail = {
    id: 'realm-001',
    name: 'test-realm',
    description: 'A test realm',
    adminUser: { id: 'user-001', email: 'admin@test.com', role: 'admin' },
    createdAt: '2025-01-01T00:00:00Z',
    updatedAt: '2025-01-01T00:00:00Z',
  }

  it('createRealm posts the request body', async () => {
    let capturedBody: Record<string, unknown> | undefined
    server.use(
      http.post(`${BASE_URL}/api/ext/realms`, async ({ request }) => {
        capturedBody = (await request.json()) as Record<string, unknown>
        return HttpResponse.json(realmDetail, { status: 201 })
      }),
    )

    const realm = await client().createRealm({
      name: 'test-realm',
      description: 'A test realm',
      adminUser: { email: 'admin@test.com', password: 'password123' },
    })

    expect(capturedBody).toMatchObject({ name: 'test-realm', adminUser: { email: 'admin@test.com' } })
    expect(realm.adminUser?.id).toBe('user-001')
  })

  it('listRealms unwraps the realms array', async () => {
    server.use(
      http.get(`${BASE_URL}/api/ext/realms`, () =>
        HttpResponse.json({
          realms: [
            { id: 'realm-001', name: 'realm-a', description: null, createdAt: '2025-01-01T00:00:00Z', updatedAt: '2025-01-01T00:00:00Z' },
            { id: 'realm-002', name: 'realm-b', description: 'Second realm', createdAt: '2025-02-01T00:00:00Z', updatedAt: '2025-02-01T00:00:00Z' },
          ],
        }),
      ),
    )

    const realms = await client().listRealms()

    expect(realms).toHaveLength(2)
    expect(realms[1]?.name).toBe('realm-b')
  })

  it('getRealm returns the detail', async () => {
    server.use(http.get(`${BASE_URL}/api/ext/realms/realm-001`, () => HttpResponse.json(realmDetail)))

    const realm = await client().getRealm('realm-001')

    expect(realm.id).toBe('realm-001')
  })
})

describe('users', () => {
  it('createUser posts under the realm and returns UserInfo', async () => {
    server.use(
      http.post(`${BASE_URL}/api/ext/realms/realm-001/users`, () =>
        HttpResponse.json(
          { id: 'user-001', email: 'test@example.com', nickname: 'testuser', status: 'normal', createdAt: '2025-01-01T00:00:00Z' },
          { status: 201 },
        ),
      ),
    )

    const user = await client().createUser('realm-001', {
      email: 'test@example.com',
      password: 'password123',
      nickname: 'testuser',
    })

    expect(user.id).toBe('user-001')
  })

  it('listUsers unwraps items from the paginated envelope', async () => {
    server.use(
      http.get(`${BASE_URL}/api/ext/realms/realm-001/users`, () =>
        HttpResponse.json({
          items: [
            { id: 'user-001', email: 'a@example.com', nickname: null, status: 'normal', createdAt: '2025-01-01T00:00:00Z' },
            { id: 'user-002', email: 'b@example.com', nickname: 'bob', status: 'normal', createdAt: '2025-02-01T00:00:00Z' },
          ],
          page: 1,
          pageSize: 20,
          total: 2,
        }),
      ),
    )

    const users = await client().listUsers('realm-001')

    expect(users).toHaveLength(2)
    expect(users[0]?.email).toBe('a@example.com')
  })

  it('getUser returns the detail', async () => {
    server.use(
      http.get(`${BASE_URL}/api/ext/realms/realm-001/users/user-001`, () =>
        HttpResponse.json({ id: 'user-001', email: 'test@example.com', nickname: null, status: 'normal', createdAt: '2025-01-01T00:00:00Z' }),
      ),
    )

    const user = await client().getUser('realm-001', 'user-001')

    expect(user.email).toBe('test@example.com')
  })
})

describe('client apps', () => {
  const appDetail = {
    id: 'app-001',
    clientId: 'client-abc',
    clientSecret: null,
    name: 'My App',
    description: 'A test app',
    redirectUris: ['https://example.com/callback'],
    enabled: true,
    createdAt: '2025-01-01T00:00:00Z',
  }

  it('createClientApp posts redirectUris and returns the detail', async () => {
    server.use(
      http.post(`${BASE_URL}/api/ext/realms/realm-001/client-apps`, () =>
        HttpResponse.json(appDetail, { status: 201 }),
      ),
    )

    const app = await client().createClientApp('realm-001', {
      name: 'My App',
      description: 'A test app',
      redirectUris: ['https://example.com/callback'],
    })

    expect(app.clientId).toBe('client-abc')
  })

  it('listClientApps unwraps the clientApps array', async () => {
    server.use(
      http.get(`${BASE_URL}/api/ext/realms/realm-001/client-apps`, () =>
        HttpResponse.json({
          clientApps: [
            { id: 'app-001', clientId: 'client-abc', name: 'App A', enabled: true, createdAt: '2025-01-01T00:00:00Z' },
            { id: 'app-002', clientId: 'client-def', name: 'App B', enabled: false, createdAt: '2025-02-01T00:00:00Z' },
          ],
        }),
      ),
    )

    const apps = await client().listClientApps('realm-001')

    expect(apps).toHaveLength(2)
    expect(apps[1]?.enabled).toBe(false)
  })

  it('getClientApp returns the detail', async () => {
    server.use(http.get(`${BASE_URL}/api/ext/realms/realm-001/client-apps/app-001`, () => HttpResponse.json(appDetail)))

    const app = await client().getClientApp('realm-001', 'app-001')

    expect(app.redirectUris).toEqual(['https://example.com/callback'])
  })
})


describe('user attributes', () => {
  // WHY: the Rust crate is the SDK source of truth (client.ts header) —
  // these tests pin the identical wire shapes so the two SDKs cannot drift:
  // path, camelCase fields, null validator columns, the unset = []
  // convention, and the 400 raw-body passthrough.

  const attributesPath = BASE_URL + '/api/ext/realms/realm-001/users/user-001/attributes'

  const fullEntry = {
    name: 'plan',
    displayName: 'Plan',
    valueType: 'string',
    required: false,
    maxLength: 32,
    enumOptions: ['free', 'pro'],
    regex: null,
    multiValue: false,
    selfEditable: false,
    thirdPartyVisible: false,
    values: ['pro'],
  }

  it('getUserAttributes hits the ext attributes path and parses declared entries', async () => {
    server.use(
      http.get(attributesPath, () =>
        HttpResponse.json({
          attributes: [
            fullEntry,
            {
              name: 'tags',
              displayName: 'Tags',
              valueType: 'string',
              required: false,
              maxLength: null,
              enumOptions: null,
              regex: null,
              multiValue: true,
              selfEditable: false,
              thirdPartyVisible: false,
              values: ['vip', 'beta'],
            },
            {
              name: 'unset_note',
              displayName: 'Note',
              valueType: 'string',
              required: false,
              maxLength: null,
              enumOptions: null,
              regex: null,
              multiValue: false,
              selfEditable: true,
              thirdPartyVisible: true,
              values: [],
            },
          ],
        }),
      ),
    )

    const attrs = await client().getUserAttributes('realm-001', 'user-001')

    const payload = { attributes: attrs.attributes } satisfies UserAttributes
    expect(payload.attributes).toHaveLength(3)
    expect(attrs.attributes[0]).toEqual(fullEntry)
    expect(attrs.attributes[1]?.multiValue).toBe(true)
    // Unset = empty array (never null on the wire).
    expect(attrs.attributes[2]?.values).toEqual([])
  })

  it('setUserAttributes sends the merge body (string, array, null)', async () => {
    let capturedBody: Record<string, unknown> | undefined
    server.use(
      http.put(attributesPath, async ({ request }) => {
        capturedBody = (await request.json()) as Record<string, unknown>
        return HttpResponse.json({ attributes: [fullEntry] })
      }),
    )

    const written = await client().setUserAttributes('realm-001', 'user-001', {
      attributes: { plan: 'pro', tags: ['vip', 'beta'], note: null },
    })

    expect(written.attributes[0]?.values).toEqual(['pro'])
    expect(capturedBody).toEqual({
      attributes: { plan: 'pro', tags: ['vip', 'beta'], note: null },
    })
  })

  it('setUserAttributes surfaces the undeclared-attribute rejection body', async () => {
    server.use(
      http.put(attributesPath, () =>
        HttpResponse.json(
          {
            status: 400,
            code: 'attribute_undeclared',
            message: "attribute 'internal_score' is not declared in this realm",
            error: "attribute 'internal_score' is not declared in this realm",
            details: { attribute: 'internal_score' },
            requestId: null,
          },
          { status: 400 },
        ),
      ),
    )

    const rejection = client().setUserAttributes('realm-001', 'user-001', {
      attributes: { internal_score: '99' },
    })

    await expect(rejection).rejects.toSatisfy((error: unknown) => {
      if (!(error instanceof HeraldSdkError)) return false
      expect(error.code).toBe('api-error')
      expect(error.status).toBe(400)
      expect(error.body).toContain('internal_score')
      expect(error.body).toContain('attribute_undeclared')
      return true
    })
  })

  it('setUserAttributes surfaces validation failures', async () => {
    server.use(
      http.put(attributesPath, () =>
        HttpResponse.json(
          {
            status: 400,
            code: 'attribute_validation_failed',
            message: 'one or more attribute values failed validation',
            error: 'one or more attribute values failed validation',
            details: {
              errors: [{ attribute: 'level', reason: 'not_integer', message: 'value must be an integer' }],
            },
            requestId: null,
          },
          { status: 400 },
        ),
      ),
    )

    const rejection = client().setUserAttributes('realm-001', 'user-001', {
      attributes: { level: '2.5' },
    })

    await expect(rejection).rejects.toSatisfy((error: unknown) => {
      if (!(error instanceof HeraldSdkError)) return false
      expect(error.code).toBe('api-error')
      expect(error.status).toBe(400)
      expect(error.body).toContain('attribute_validation_failed')
      expect(error.body).toContain('level')
      return true
    })
  })
})
