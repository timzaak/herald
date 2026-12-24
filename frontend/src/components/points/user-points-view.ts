import type { WalletByBucketResponse } from '@/lib/api-generated'
import { formatDate } from '@/lib/date-utils'
import { m } from '@/paraglide/messages'

export interface DerivedBucketCard {
  bucketId: string
  name: string | null
  enabled: boolean | null
  bucketTotal: number
  balancesByType: WalletByBucketResponse['balancesByType']
  quotaWindows: WalletByBucketResponse['quotaWindows']
  spendableFromQuota: WalletByBucketResponse['spendableFromQuota']
  spendableFromPool: WalletByBucketResponse['spendableFromPool']
  expiresAt: WalletByBucketResponse['expiresAt']
}

export interface DerivedUserPointsView {
  showTotalBar: boolean
  cards: DerivedBucketCard[]
  // Client-side sum for the current user — not the realm-wide crossBucketTotal from listWallets.
  crossBucketTotal: number
}

// listWallets is realm-wide (points.view-gated, no userId filter): items contain rows for
// EVERY user; this derivation isolates the calling user's rows.
export function deriveUserPointsView(
  items: WalletByBucketResponse[],
  currentUserId: string
): DerivedUserPointsView {
  const cards = items
    .filter((item) => item.userId === currentUserId)
    .map((item) => ({
      bucketId: item.bucketId ?? '',
      name: item.name ?? null,
      enabled: item.enabled ?? null,
      bucketTotal: item.bucketTotal,
      balancesByType: item.balancesByType,
      quotaWindows: item.quotaWindows,
      spendableFromQuota: item.spendableFromQuota,
      spendableFromPool: item.spendableFromPool,
      expiresAt: item.expiresAt ?? null,
    }))

  const crossBucketTotal = cards.reduce((sum, card) => sum + card.bucketTotal, 0)

  return {
    showTotalBar: cards.length >= 2,
    cards,
    crossBucketTotal,
  }
}

export function formatPoolExpiry(expiresAt: WalletByBucketResponse['expiresAt']): string {
  return expiresAt
    ? m['points.expires_at_label']({ date: formatDate(expiresAt) })
    : m['points.expires_at_never']()
}
