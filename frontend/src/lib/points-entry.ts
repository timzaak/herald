/**
 * Points entry rule: wallet OR purchasable packs (first purchase creates the
 * wallet in the same fulfillment transaction — cold start). Shared predicate
 * so menu visibility and route guards never drift.
 */
type BillingFeatures =
  | { hasWallet?: boolean; purchaseVisible?: boolean; subscriptionVisible?: boolean }
  | undefined

// purchaseVisible covers one-time packs. subscriptionVisible covers all enabled mappings.
export function canBrowseProducts(user: BillingFeatures): boolean {
  return user?.purchaseVisible === true || user?.subscriptionVisible === true
}

export function canViewPurchases(user: BillingFeatures): boolean {
  return user?.hasWallet === true || canBrowseProducts(user)
}

export function isPointsEntryVisible(user: BillingFeatures): boolean {
  return user?.hasWallet === true || user?.purchaseVisible === true
}
