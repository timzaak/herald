import type { CreateApiKeyResponse, WebhookSubscriptionItemWithSecret } from '@/lib/api-generated'

/**
 * Module-memory one-time handoff for sensitive data that must never persist through
 * history.state (browser back/refresh/session-restore). The consumer
 * reads once and the value is gone.
 */
export function createOneTimeHandoff<T>() {
  let pending: T | null = null
  return {
    set(data: T): void {
      pending = data
    },
    consume(): T | null {
      const data = pending
      pending = null
      return data
    },
  }
}

/**
 * Shared handoff instances for the one-time reveal pages. They live here (not in the
 * reveal-page components) so producers import from lib instead of component→component.
 */
const apiKeyRevealHandoff = createOneTimeHandoff<PendingApiKeyReveal>()

const webhookSecretHandoff = createOneTimeHandoff<WebhookSubscriptionItemWithSecret>()

export interface PendingApiKeyReveal {
  keyData: CreateApiKeyResponse
  roleBindingError?: string
}

export function setPendingApiKeyReveal(data: PendingApiKeyReveal): void {
  apiKeyRevealHandoff.set(data)
}

export function consumePendingApiKeyReveal(): PendingApiKeyReveal | null {
  return apiKeyRevealHandoff.consume()
}

export function setPendingWebhookSecret(data: WebhookSubscriptionItemWithSecret): void {
  webhookSecretHandoff.set(data)
}

export function consumePendingWebhookSecret(): WebhookSubscriptionItemWithSecret | null {
  return webhookSecretHandoff.consume()
}
