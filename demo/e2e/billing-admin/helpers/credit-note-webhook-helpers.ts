// postRaw in webhook-renewal-simulation.ts is internal and must not be imported, so the signed raw
// POST is reimplemented here using signStripeWebhook.

import type { APIRequestContext, APIResponse } from '@playwright/test'
import { signStripeWebhook } from '../../helpers/billing/webhook-renewal-simulation'

const BASE_URL = process.env.BASE_URL || 'http://localhost:3000'
const API_TIMEOUT = 10_000

export interface StripeCreditNoteCreatedInput {
  eventId: string
  creditNoteId: string
  invoiceId: string
  total: number
  currency: string
}

export interface StripeCreditNoteVoidedInput {
  eventId: string
  creditNoteId: string
  invoiceId: string
  total: number
}

export interface StripeCreditNoteCreatedPayload {
  id: string
  type: 'credit_note.created'
  data: {
    object: {
      id: string
      invoice: string
      total: number
      currency: string
      [key: string]: unknown
    }
  }
}

export interface StripeCreditNoteVoidedPayload {
  id: string
  type: 'credit_note.voided'
  data: {
    object: {
      id: string
      invoice: string
      total: number
      [key: string]: unknown
    }
  }
}

export interface WebhookDeliveryResult {
  ok: boolean
  status: number
  body: string
  response: APIResponse
}

export function buildStripeCreditNoteCreatedPayload(
  input: StripeCreditNoteCreatedInput,
): StripeCreditNoteCreatedPayload {
  return {
    id: input.eventId,
    type: 'credit_note.created',
    data: {
      object: {
        id: input.creditNoteId,
        invoice: input.invoiceId,
        total: input.total,
        currency: input.currency,
      },
    },
  }
}

export function buildStripeCreditNoteVoidedPayload(
  input: StripeCreditNoteVoidedInput,
): StripeCreditNoteVoidedPayload {
  return {
    id: input.eventId,
    type: 'credit_note.voided',
    data: {
      object: {
        id: input.creditNoteId,
        invoice: input.invoiceId,
        total: input.total,
      },
    },
  }
}

export async function deliverStripeCreditNoteWebhook(
  request: APIRequestContext,
  realmId: string,
  payload: StripeCreditNoteCreatedPayload | StripeCreditNoteVoidedPayload,
  webhookSecret?: string,
): Promise<WebhookDeliveryResult> {
  const rawBody = Buffer.from(JSON.stringify(payload), 'utf8')
  const signature = signStripeWebhook(rawBody, webhookSecret)

  const response = await request.post(`${BASE_URL}/api/third/pay/${realmId}/stripe/webhooks`, {
    headers: {
      'content-type': 'application/json',
      'stripe-signature': signature,
    },
    data: rawBody,
    timeout: API_TIMEOUT,
  })

  const body = await response.text().catch(() => '')
  return { ok: response.ok(), status: response.status(), body, response }
}
