/**
 * Points balance entry rule: wallet OR
 * purchasable packs. A wallet-less user with purchasable packs still gets the
 * entry — the first purchase creates the wallet in the same fulfillment
 * transaction (cold start). Named predicate shared by the profile menu items
 * and the user-route guards so "menu visible" and "route lets you in" can
 * never drift apart.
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
