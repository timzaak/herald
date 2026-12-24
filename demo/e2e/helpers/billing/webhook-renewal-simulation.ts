// Forges signed synthetic webhooks (renewal + cancel/refund role-revocation) against the local backend.
// Signature formats are pinned to the backend verifiers: Creem = pure-hex HMAC-SHA256 header, Stripe =
// `t={unix_seconds},v1={hex_hmac}` over "{timestamp}.{raw_body}" (±900s replay window). Secrets come from
// CREEM_WEBHOOK_SECRET / STRIPE_WEBHOOK_SECRET env and MUST match the seeded per-realm value.
// BYTE-CONSISTENCY (load-bearing): sign the RAW body Buffer and pass `data: rawBody` — Playwright must not
// re-serialize the body or the signature invalidates.

import { createHmac, timingSafeEqual, randomUUID } from 'crypto'
import { type APIRequestContext, type APIResponse } from '@playwright/test'

const BASE_URL = process.env.BASE_URL || 'http://localhost:3000'
const API_TIMEOUT = 10_000

/** Stripe replay-window enforced server-side (client.rs:616-628) is ±900s. */
const STRIPE_MAX_SKEW_SECONDS = 900

// Kept in sync with backend/api-billing/src/routes.rs — do NOT inline at call sites.
export const WEBHOOK_ROUTES = {
  creem: (realmId: string) => `/api/third/pay/${realmId}/creem/webhooks`,
  stripe: (realmId: string) => `/api/third/pay/${realmId}/stripe/webhooks`,
} as const

export const WEBHOOK_HEADERS = {
  creem: 'creem-signature',
  stripe: 'stripe-signature',
} as const


function getCreemWebhookSecret(): string {
  const secret = process.env.CREEM_WEBHOOK_SECRET?.trim()
  if (!secret) {
    throw new Error(
      'CREEM_WEBHOOK_SECRET is required to sign Creem renewal webhooks. ' +
        'Set it in demo/.env.demo (must match the value seeded into the realm ' +
        'via seedCreemConfig).',
    )
  }
  return secret
}

function getStripeWebhookSecret(): string {
  const secret = process.env.STRIPE_WEBHOOK_SECRET?.trim()
  if (!secret) {
    throw new Error(
      'STRIPE_WEBHOOK_SECRET is required to sign Stripe renewal webhooks. ' +
        'Set it in demo/.env.demo (must match the value seeded into the realm ' +
        'via seedStripeConfig).',
    )
  }
  return secret
}

// Returns the PURE HEX HMAC-SHA256 digest (NO `t=` prefix), matching webhooks.rs verify_webhook_signature.
export function signCreemWebhook(rawBody: Buffer | string, secret?: string): string {
  const key = secret ?? getCreemWebhookSecret()
  const buf = Buffer.isBuffer(rawBody) ? rawBody : Buffer.from(rawBody, 'utf8')
  return createHmac('sha256', key).update(buf).digest('hex')
}

// Returns `t={unixSeconds},v1={hexHmac}`; HMAC over `{timestamp}.{rawBody}` (±900s server replay window).
export function signStripeWebhook(
  rawBody: Buffer | string,
  secret?: string,
  timestamp: number = Math.floor(Date.now() / 1000),
): string {
  const key = secret ?? getStripeWebhookSecret()
  const bodyStr = Buffer.isBuffer(rawBody) ? rawBody.toString('utf8') : rawBody
  // Mirror backend: `format!("{}.{}", timestamp, String::from_utf8_lossy(payload))`.
  const signedPayload = `${timestamp}.${bodyStr}`
  const v1 = createHmac('sha256', key).update(signedPayload, 'utf8').digest('hex')
  return `t=${timestamp},v1=${v1}`
}

// Constant-time equality; exported so DE-D03 live smoke can self-verify a fresh signature.
export function safeEqualHex(a: string, b: string): boolean {
  const bufA = Buffer.from(a, 'hex')
  const bufB = Buffer.from(b, 'hex')
  if (bufA.length !== bufB.length) return false
  return timingSafeEqual(bufA, bufB)
}

// Payload builders (renewal-specific)

// Creem subscription.paid — RENEWAL branch payload; branch selected by the ABSENCE of attempt_id (design §5.2).
export interface CreemSubscriptionPaidRenewalPayload {
  id: string
  eventType: 'subscription.paid'
  type: 'subscription.paid'
  object: {
    id: string
    customer: string
    productId: string
    product: string
    status: string
    amount: number
    currency: string
    last_transaction_id: string
    current_period_start: string
    current_period_end?: string
    [key: string]: unknown
  }
}

export interface BuildCreemSubscriptionPaidRenewalInput {
  subscriptionId: string
  customerId: string
  productId: string
  amount: number
  currency: string
  lastTransactionId: string
  currentPeriodStart: string
  currentPeriodEnd?: string
  status?: string
  eventId?: string
}

export function buildCreemSubscriptionPaidRenewalPayload(
  input: BuildCreemSubscriptionPaidRenewalInput,
): CreemSubscriptionPaidRenewalPayload {
  if (input.amount <= 0) {
    throw new Error(
      `Creem renewal amount must be > 0 (got ${input.amount}). ` +
        'Zero-amount cycles must NOT generate renewal invoices/attempts ' +
        '(design §5.2; backend CHECK(amount > 0)).',
    )
  }
  return {
    id: input.eventId ?? `evt_${randomUUID()}`,
    eventType: 'subscription.paid',
    type: 'subscription.paid',
    object: {
      id: input.subscriptionId,
      customer: input.customerId,
      productId: input.productId,
      product: input.productId,
      status: input.status ?? 'active',
      amount: input.amount,
      currency: input.currency,
      last_transaction_id: input.lastTransactionId,
      current_period_start: input.currentPeriodStart,
      ...(input.currentPeriodEnd !== undefined
        ? { current_period_end: input.currentPeriodEnd }
        : {}),
    },
  }
}

// Stripe invoice.payment_succeeded — subscription renewal payload; branch REQUIRES data.object.subscription (design §5.3).
export interface StripeInvoicePaymentSucceededPayload {
  id: string
  type: 'invoice.payment_succeeded'
  data: {
    object: {
      id: string
      subscription: string
      customer: string
      payment_intent: string
      total: number
      currency: string
      status?: string
      [key: string]: unknown
    }
  }
}

export interface BuildStripePaymentSucceededInput {
  eventId: string
  invoiceId: string
  subscriptionId: string
  customerId: string
  paymentIntentId: string
  total: number
  currency: string
  status?: string
}

export function buildStripePaymentSucceededPayload(
  input: BuildStripePaymentSucceededInput,
): StripeInvoicePaymentSucceededPayload {
  if (input.total <= 0) {
    throw new Error(
      `Stripe invoice total must be > 0 (got ${input.total}). ` +
        'Zero-amount invoices must NOT generate renewal invoices/attempts ' +
        '(design §5.3; backend CHECK(amount > 0)).',
    )
  }
  return {
    id: input.eventId,
    type: 'invoice.payment_succeeded',
    data: {
      object: {
        id: input.invoiceId,
        subscription: input.subscriptionId,
        customer: input.customerId,
        payment_intent: input.paymentIntentId,
        total: input.total,
        currency: input.currency,
        status: input.status ?? 'paid',
      },
    },
  }
}

// Payload builders (cancel / refund — M4 role-revocation paths, DE-D02)

// US-PW-005 场景1 — Stripe customer.subscription.deleted cancel/expire role-revocation payload.
export interface StripeSubscriptionDeletedPayload {
  id: string
  type: 'customer.subscription.deleted'
  data: {
    object: {
      id: string
      metadata: {
        herald_user_id: string
        herald_entitlement_key?: string
        [key: string]: unknown
      }
      // false -> ImmediateCancel (revokes role); true -> DefaultCancel (no revoke). Default false per backend parser.
      cancel_at_period_end: boolean
      [key: string]: unknown
    }
  }
}

export interface BuildStripeSubscriptionDeletedInput {
  eventId: string
  // MUST match the external_subscription_id stored at fulfillment (the demo-fulfilled subscription).
  subscriptionId: string
  userId: string
  entitlementKey?: string
  cancelAtPeriodEnd?: boolean
}

export function buildStripeSubscriptionDeletedPayload(
  input: BuildStripeSubscriptionDeletedInput,
): StripeSubscriptionDeletedPayload {
  return {
    id: input.eventId,
    type: 'customer.subscription.deleted',
    data: {
      object: {
        id: input.subscriptionId,
        metadata: {
          herald_user_id: input.userId,
          ...(input.entitlementKey !== undefined
            ? { herald_entitlement_key: input.entitlementKey }
            : {}),
        },
        cancel_at_period_end: input.cancelAtPeriodEnd ?? false,
      },
    },
  }
}

// US-PW-005 场景2 — Stripe charge.refunded refund role-revocation payload.
export interface StripeChargeRefundedPayload {
  id: string
  type: 'charge.refunded'
  data: {
    object: {
      id: string
      amount: number
      amount_refunded: number
      metadata: {
        herald_user_id: string
        // INTERNAL Herald subscription UUID (NOT the Stripe sub id); required for refundType='subscription'.
        herald_subscription_id: string
        refundType?: string
        [key: string]: unknown
      }
      [key: string]: unknown
    }
  }
}

export interface BuildStripeChargeRefundedInput {
  /** Stripe event id (evt_*). Unique per delivery for clean idempotency. */
  eventId: string
  chargeId: string
  amount: number
  amountRefunded: number
  userId: string
  // INTERNAL Herald subscription UUID, resolved via the subscriptions API after fulfillment.
  subscriptionId: string
  /**
   * "subscription" (default — revokes role via handle_subscription_cancel) or
   * "topup" (proportional topup revoke, no role revoke). For US-PW-005 场景2,
   * omit (defaults to subscription) or pass "subscription".
   */
  refundType?: string
}

export function buildStripeChargeRefundedPayload(
  input: BuildStripeChargeRefundedInput,
): StripeChargeRefundedPayload {
  if (input.amount <= 0) {
    throw new Error(
      `Stripe charge amount must be > 0 (got ${input.amount}). ` +
        'A zero/negative charge amount is not a valid refund source.',
    )
  }
  if (input.amountRefunded <= 0) {
    throw new Error(
      `Stripe amount_refunded must be > 0 (got ${input.amountRefunded}). ` +
        'A zero refund amount does not trigger the refund revoke path.',
    )
  }
  return {
    id: input.eventId,
    type: 'charge.refunded',
    data: {
      object: {
        id: input.chargeId,
        amount: input.amount,
        amount_refunded: input.amountRefunded,
        metadata: {
          herald_user_id: input.userId,
          herald_subscription_id: input.subscriptionId,
          ...(input.refundType !== undefined ? { refundType: input.refundType } : {}),
        },
      },
    },
  }
}

// US-PW-005 场景1 — Creem subscription.canceled cancel/expire role-revocation payload.
// eventType is read CAMELCASE by the dispatcher (missing -> 400); object resolution prefers data.object.
// cancelAtPeriodEnd=false -> ImmediateCancel -> revoke; subscriptionId (fallback object.id) and productId
// (dual-written camelCase + product string) are required; herald_user_id in metadata avoids the DB-lookup fallback.
export interface CreemSubscriptionCanceledPayload {
  id: string
  eventType: 'subscription.canceled'
  type: 'subscription.canceled'
  data: {
    object: {
      id: string
      subscriptionId: string
      productId: string
      product: string
      cancelAtPeriodEnd: boolean
      metadata: {
        herald_user_id: string
        [key: string]: unknown
      }
      [key: string]: unknown
    }
  }
}

export interface BuildCreemSubscriptionCanceledInput {
  eventId: string
  // MUST match the external_subscription_id stored at fulfillment.
  subscriptionId: string
  productId: string
  userId: string
  entitlementKey?: string
  cancelAtPeriodEnd?: boolean
}

export function buildCreemSubscriptionCanceledPayload(
  input: BuildCreemSubscriptionCanceledInput,
): CreemSubscriptionCanceledPayload {
  return {
    id: input.eventId,
    eventType: 'subscription.canceled',
    type: 'subscription.canceled',
    data: {
      object: {
        id: input.subscriptionId,
        subscriptionId: input.subscriptionId,
        productId: input.productId,
        product: input.productId,
        cancelAtPeriodEnd: input.cancelAtPeriodEnd ?? false,
        metadata: {
          herald_user_id: input.userId,
          ...(input.entitlementKey !== undefined
            ? { herald_entitlement_key: input.entitlementKey }
            : {}),
        },
      },
    },
  }
}

export interface WebhookDeliveryResult {
  ok: boolean
  status: number
  body: string
  response: APIResponse
}

async function postRaw(
  request: APIRequestContext,
  path: string,
  signatureHeaderName: string,
  signatureHeaderValue: string,
  rawBody: Buffer,
): Promise<WebhookDeliveryResult> {
  const response = await request.post(`${BASE_URL}${path}`, {
    headers: {
      'content-type': 'application/json',
      [signatureHeaderName]: signatureHeaderValue,
    },
    data: rawBody,
    timeout: API_TIMEOUT,
  })
  const body = await response.text().catch(() => '')
  return { ok: response.ok(), status: response.status(), body, response }
}

export async function deliverCreemRenewalWebhook(
  request: APIRequestContext,
  realmId: string,
  payload: CreemSubscriptionPaidRenewalPayload,
): Promise<WebhookDeliveryResult> {
  const rawBody = Buffer.from(JSON.stringify(payload), 'utf8')
  const signature = signCreemWebhook(rawBody)
  return postRaw(
    request,
    WEBHOOK_ROUTES.creem(realmId),
    WEBHOOK_HEADERS.creem,
    signature,
    rawBody,
  )
}

export async function deliverStripeRenewalWebhook(
  request: APIRequestContext,
  realmId: string,
  payload: StripeInvoicePaymentSucceededPayload,
): Promise<WebhookDeliveryResult> {
  const rawBody = Buffer.from(JSON.stringify(payload), 'utf8')
  const signature = signStripeWebhook(rawBody)
  return postRaw(
    request,
    WEBHOOK_ROUTES.stripe(realmId),
    WEBHOOK_HEADERS.stripe,
    signature,
    rawBody,
  )
}

// Delivery (cancel / refund — DE-D02)

export async function deliverStripeSubscriptionDeletedWebhook(
  request: APIRequestContext,
  realmId: string,
  payload: StripeSubscriptionDeletedPayload,
): Promise<WebhookDeliveryResult> {
  const rawBody = Buffer.from(JSON.stringify(payload), 'utf8')
  const signature = signStripeWebhook(rawBody)
  return postRaw(
    request,
    WEBHOOK_ROUTES.stripe(realmId),
    WEBHOOK_HEADERS.stripe,
    signature,
    rawBody,
  )
}

export async function deliverStripeChargeRefundedWebhook(
  request: APIRequestContext,
  realmId: string,
  payload: StripeChargeRefundedPayload,
): Promise<WebhookDeliveryResult> {
  const rawBody = Buffer.from(JSON.stringify(payload), 'utf8')
  const signature = signStripeWebhook(rawBody)
  return postRaw(
    request,
    WEBHOOK_ROUTES.stripe(realmId),
    WEBHOOK_HEADERS.stripe,
    signature,
    rawBody,
  )
}

export async function deliverCreemSubscriptionCanceledWebhook(
  request: APIRequestContext,
  realmId: string,
  payload: CreemSubscriptionCanceledPayload,
): Promise<WebhookDeliveryResult> {
  const rawBody = Buffer.from(JSON.stringify(payload), 'utf8')
  const signature = signCreemWebhook(rawBody)
  return postRaw(
    request,
    WEBHOOK_ROUTES.creem(realmId),
    WEBHOOK_HEADERS.creem,
    signature,
    rawBody,
  )
}

export { STRIPE_MAX_SKEW_SECONDS }
