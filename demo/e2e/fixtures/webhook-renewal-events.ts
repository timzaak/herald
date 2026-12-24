// Factories generate FRESH tran_/in_/sub_/evt_ ids per call so provider_reference idempotency keys never collide;
// they build payloads only (delivery is the helper's job) and are pure functions.

import {
  buildCreemSubscriptionPaidRenewalPayload,
  buildStripePaymentSucceededPayload,
  type CreemSubscriptionPaidRenewalPayload,
  type StripeInvoicePaymentSucceededPayload,
} from '../helpers/billing/webhook-renewal-simulation'

// process.pid + monotonic counters keep ids unique per worker run; the timestamp folded into RUN_TAG also makes
// ids differ across runs (payment_event.external_event_id idempotency).

const RUN_TAG = `${Date.now().toString(36)}-${process.pid.toString(36)}`
let tranSeq = 0
let invSeq = 0
let subSeq = 0
let evtSeq = 0
let cusSeq = 0
let piSeq = 0

function nextTranId(): string {
  tranSeq += 1
  return `tran_demo_${RUN_TAG}_${tranSeq}`
}

function nextInvoiceId(): string {
  invSeq += 1
  return `in_demo_${RUN_TAG}_${invSeq}`
}

function nextSubscriptionId(provider: 'creem' | 'stripe'): string {
  subSeq += 1
  const prefix = provider === 'creem' ? 'sub_creem_demo' : 'sub_stripe_demo'
  return `${prefix}_${RUN_TAG}_${subSeq}`
}

function nextEventId(): string {
  evtSeq += 1
  return `evt_demo_${RUN_TAG}_${evtSeq}`
}

function nextCustomerId(provider: 'creem' | 'stripe'): string {
  cusSeq += 1
  const prefix = provider === 'creem' ? 'cus_creem_demo' : 'cus_stripe_demo'
  return `${prefix}_${RUN_TAG}_${cusSeq}`
}

function nextPaymentIntentId(): string {
  piSeq += 1
  return `pi_demo_${RUN_TAG}_${piSeq}`
}

export interface CreemRenewalScenario {
  payload: CreemSubscriptionPaidRenewalPayload
  expectedExternalInvoiceId: string
  expectedSubscriptionId: string
  expectedProviderReference: string
  expectedAmount: number
  expectedCurrency: string
}

export interface StripeRenewalScenario {
  payload: StripeInvoicePaymentSucceededPayload
  expectedExternalInvoiceId: string
  expectedSubscriptionId: string
  expectedProviderReference: string
  expectedAmount: number
  expectedCurrency: string
}

export interface RenewalScenarioOptions {
  // Amount in minor units; MUST be > 0 (backend CHECK — zero-amount cycles produce no invoice/attempt).
  amount?: number
  currency?: string
  currentPeriodStart?: string
}

function defaultAmount(opts: RenewalScenarioOptions | undefined): number {
  const amount = opts?.amount ?? 1000
  if (!Number.isInteger(amount) || amount <= 0) {
    throw new Error(
      `Renewal amount must be a positive integer (minor units); got ${amount}.`,
    )
  }
  return amount
}

// Payload intentionally OMITS attempt_id so the backend routes it through the renewal branch.
export function makeCreemRenewalScenario(
  productId: string,
  options?: RenewalScenarioOptions,
): CreemRenewalScenario {
  const amount = defaultAmount(options)
  const currency = options?.currency ?? 'USD'
  const subscriptionId = nextSubscriptionId('creem')
  const transactionId = nextTranId()
  const customerId = nextCustomerId('creem')
  const currentPeriodStart = options?.currentPeriodStart ?? new Date().toISOString()

  const payload = buildCreemSubscriptionPaidRenewalPayload({
    subscriptionId,
    customerId,
    productId,
    amount,
    currency,
    lastTransactionId: transactionId,
    currentPeriodStart,
  })

  return {
    payload,
    expectedExternalInvoiceId: transactionId,
    expectedSubscriptionId: subscriptionId,
    expectedProviderReference: `creem_renewal:${subscriptionId}:${transactionId}`,
    expectedAmount: amount,
    expectedCurrency: currency,
  }
}

// Payload always carries `subscription` so the backend routes it through the subscription renewal branch.
export function makeStripeRenewalScenario(
  options?: RenewalScenarioOptions,
): StripeRenewalScenario {
  const amount = defaultAmount(options)
  const currency = options?.currency ?? 'usd'
  const invoiceId = nextInvoiceId()
  const subscriptionId = nextSubscriptionId('stripe')
  const customerId = nextCustomerId('stripe')
  const paymentIntentId = nextPaymentIntentId()
  const eventId = nextEventId()

  const payload = buildStripePaymentSucceededPayload({
    eventId,
    invoiceId,
    subscriptionId,
    customerId,
    paymentIntentId,
    total: amount,
    currency,
  })

  return {
    payload,
    expectedExternalInvoiceId: invoiceId,
    expectedSubscriptionId: subscriptionId,
    expectedProviderReference: `stripe_renewal:${subscriptionId}:${invoiceId}`,
    expectedAmount: amount,
    expectedCurrency: currency,
  }
}

// Not required for correctness (ids are run-scoped); exposed for deterministic sequences within a run.

export function __resetRenewalEventSequences(): void {
  tranSeq = 0
  invSeq = 0
  subSeq = 0
  evtSeq = 0
  cusSeq = 0
  piSeq = 0
}
