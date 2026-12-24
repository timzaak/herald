
import { type APIRequestContext } from '@playwright/test'

const API_TIMEOUT = 10000
const POLL_TIMEOUT = 5000
const BASE_URL = process.env.BASE_URL || 'http://localhost:3000'

export interface SimulatedPointGrant {
  ruleId: string
  bucketId: string
  resultId: string
  pointsType: string
  points?: number | null
  description: string
}

function getInternalApiKey(): string {
  const apiKey = process.env.INTERNAL_API_KEY?.trim()
  if (!apiKey) {
    throw new Error('INTERNAL_API_KEY is required for payment simulation')
  }
  return apiKey
}

async function updatePaymentStatus(
  request: APIRequestContext,
  realmId: string,
  attemptId: string,
  action: 'fulfill' | 'fail'
): Promise<{
  success: boolean
  status?: string
  transactionId?: string
  points?: number
  pointGrants?: SimulatedPointGrant[]
  error?: string
}> {
  try {
    const endpoint = action === 'fulfill' ? '/fulfill' : '/fail'

    const response = await request.post(
      `${BASE_URL}/api/internal/bill/purchase/payment-attempts/${attemptId}${endpoint}`,
      {
        headers: {
          'Content-Type': 'application/json',
          'X-Internal-API-Key': getInternalApiKey(),
        },
        data: {
          realmId,
          providerStatus: action === 'fulfill' ? 'succeeded' : 'failed',
          providerTransactionId: `demo-${action}-${attemptId}`,
          completedAt: new Date().toISOString(),
        },
        timeout: API_TIMEOUT,
      }
    )

    if (response.ok()) {
      const data = await response.json()
      return {
        success: true,
        status: data.status,
        ...data,
      }
    } else {
      const error = await response.text()
      return {
        success: false,
        error: `${action} failed: ${response.status()} - ${error}`,
      }
    }
  } catch (error) {
    return {
      success: false,
      error: error instanceof Error ? error.message : 'Unknown error',
    }
  }
}

export async function fulfillPayment(
  request: APIRequestContext,
  realmId: string,
  attemptId: string
): Promise<{
  success: boolean
  status?: string
  transactionId?: string
  points?: number
  pointGrants?: SimulatedPointGrant[]
  error?: string
}> {
  const result = await updatePaymentStatus(request, realmId, attemptId, 'fulfill')

  if (!result.success) {
    return { success: false, error: result.error }
  }

  if (result.transactionId || result.points || result.pointGrants) {
    return {
      success: true,
      status: result.status,
      transactionId: result.transactionId,
      points: result.points,
      pointGrants: result.pointGrants,
    }
  }

  try {
    const response = await request.get(
      `${BASE_URL}/api/bill/purchase/payment-attempts/${attemptId}`,
      {
        headers: {
          'Content-Type': 'application/json',
        },
        timeout: POLL_TIMEOUT,
      }
    )

    if (response.ok()) {
      const data = await response.json()
      return {
        success: true,
        status: data.status,
        transactionId: data.fulfillment?.transactionId,
        points: data.fulfillment?.points,
        pointGrants: data.fulfillment?.pointGrants,
      }
    }

    return { success: true, status: result.status }
  } catch {
    return { success: true, status: result.status }
  }
}

export async function failPayment(
  request: APIRequestContext,
  realmId: string,
  attemptId: string
): Promise<{
  success: boolean
  error?: string
}> {
  const result = await updatePaymentStatus(request, realmId, attemptId, 'fail')
  return {
    success: result.success,
    error: result.error,
  }
}

export async function waitForPaymentStatus(
  request: APIRequestContext,
  realmId: string,
  attemptId: string,
  targetStatus: string,
  timeout = 30000
): Promise<string> {
  const startTime = Date.now()
  let delay = 100 // Start at 100ms
  const maxDelay = 2000 // Max 2s between polls

  while (Date.now() - startTime < timeout) {
    try {
      const response = await request.get(
        `${BASE_URL}/api/bill/purchase/payment-attempts/${attemptId}`,
        {
          headers: {
            'Content-Type': 'application/json',
          },
          timeout: POLL_TIMEOUT,
        }
      )

      if (response.ok()) {
        const data = await response.json()
        if (data.status === targetStatus) {
          return data.status
        }
      }
    } catch {
      // Ignore errors and retry
    }

    await new Promise((resolve) => setTimeout(resolve, delay))
    delay = Math.min(delay * 1.5, maxDelay)
  }

  throw new Error(`Payment did not reach status ${targetStatus} within ${timeout}ms`)
}

export async function getPaymentStatus(
  request: APIRequestContext,
  realmId: string,
  attemptId: string
): Promise<{
  status: string
  createdAt: string
  expiresAt: string
  fulfillment?: {
    transactionId: string
    points: number
  }
} | null> {
  try {
    const response = await request.get(
      `${BASE_URL}/api/bill/purchase/payment-attempts/${attemptId}`,
      {
        headers: {
          'Content-Type': 'application/json',
        },
        timeout: POLL_TIMEOUT,
      }
    )

    if (response.ok()) {
      return await response.json()
    }

    return null
  } catch {
    return null
  }
}

// The payment-attempt status endpoint never serializes fulfillment, so the subscription is derived from the
// buyer's own list matched on the purchased entitlement key.
export async function purchasedSubscriptionId(
  request: APIRequestContext,
  attemptId: string,
  entitlementKey: string,
): Promise<string> {
  const response = await request.get(`${BASE_URL}/api/bill/my/subscriptions?pageSize=100`)
  if (!response.ok()) throw new Error(`Cannot list subscriptions for payment attempt ${attemptId}`)
  const items: Array<{id: string; entitlementKey?: string; createdAt?: string}> =
    (await response.json()).items ?? []
  const match = items
    .filter((item) => item.entitlementKey === entitlementKey)
    .sort((a, b) => (b.createdAt ?? '').localeCompare(a.createdAt ?? ''))[0]
  if (!match) throw new Error(`No subscription for ${entitlementKey} (attempt ${attemptId})`)
  return match.id
}
