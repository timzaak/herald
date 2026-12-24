// Constructs PointsQuotaEntitlement directly via /api/internal/points/{realmId}/quota-entitlement/*, replicating
// the Stripe webhook path — seeded Stripe price ids are placeholders, so demos cannot drive real Stripe checkout.
// Auth: X-Internal-API-Key / INTERNAL_API_KEY env (same as payment-simulation.ts).

import { type APIRequestContext } from '@playwright/test'

import type { QuotaWindowFixture } from '../../fixtures/points-quota.fixtures'

const API_TIMEOUT = 10000
const BASE_URL = process.env.BASE_URL || 'http://localhost:3000'

function getInternalApiKey(): string {
  const apiKey = process.env.INTERNAL_API_KEY?.trim()
  if (!apiKey) {
    throw new Error('INTERNAL_API_KEY is required for quota entitlement helpers')
  }
  return apiKey
}

export interface QuotaEntitlementResult {
  success: boolean
  entitlementId?: string
  status?: string
  error?: string
}

export interface GrantQuotaEntitlementOptions {
  userId: string
  bucketId: string
  /** Stable anchor identifying this grant. Revoke targets the same value. */
  sourceId: string
  windows: QuotaWindowFixture[]
  creditType?: string
  sourceType?: string
  effectiveUntil?: string
}

// Idempotency derives from sourceId: a re-grant converges on the same row; revoke with the same sourceId for a clean baseline.
export async function grantQuotaEntitlement(
  request: APIRequestContext,
  realmId: string,
  options: GrantQuotaEntitlementOptions,
): Promise<QuotaEntitlementResult> {
  try {
    const response = await request.post(
      `${BASE_URL}/api/internal/points/${realmId}/quota-entitlement/grant`,
      {
        headers: {
          'Content-Type': 'application/json',
          'X-Internal-API-Key': getInternalApiKey(),
        },
        data: {
          userId: options.userId,
          bucketId: options.bucketId,
          sourceId: options.sourceId,
          creditType: options.creditType,
          sourceType: options.sourceType,
          effectiveUntil: options.effectiveUntil,
          windows: options.windows.map((w) => ({
            key: w.key,
            windowSeconds: w.windowSeconds,
            limit: w.limit,
          })),
        },
        timeout: API_TIMEOUT,
      },
    )

    if (response.ok()) {
      const data = await response.json()
      return {
        success: true,
        entitlementId: data.entitlementId,
        status: data.status,
      }
    }

    const error = await response.text()
    return {
      success: false,
      error: `grant failed: ${response.status()} - ${error}`,
    }
  } catch (error) {
    return {
      success: false,
      error: error instanceof Error ? error.message : 'Unknown error',
    }
  }
}

export interface RevokeQuotaEntitlementOptions {
  userId: string
  bucketId: string
  sourceId: string
  creditType?: string
}

// Idempotent: a no-match returns { success: true } (post-condition: no active entitlement).
export async function revokeQuotaEntitlement(
  request: APIRequestContext,
  realmId: string,
  options: RevokeQuotaEntitlementOptions,
): Promise<QuotaEntitlementResult> {
  try {
    const response = await request.post(
      `${BASE_URL}/api/internal/points/${realmId}/quota-entitlement/revoke`,
      {
        headers: {
          'Content-Type': 'application/json',
          'X-Internal-API-Key': getInternalApiKey(),
        },
        data: {
          userId: options.userId,
          bucketId: options.bucketId,
          sourceId: options.sourceId,
          creditType: options.creditType,
        },
        timeout: API_TIMEOUT,
      },
    )

    if (response.ok()) {
      return { success: true }
    }

    const error = await response.text()
    return {
      success: false,
      error: `revoke failed: ${response.status()} - ${error}`,
    }
  } catch (error) {
    return {
      success: false,
      error: error instanceof Error ? error.message : 'Unknown error',
    }
  }
}
