/**
 * Points-area entry rule (points balance page + purchase records): wallet OR
 * purchasable packs. A wallet-less user with purchasable packs still gets the
 * entry — the first purchase creates the wallet in the same fulfillment
 * transaction (cold start). Named predicate shared by the profile menu items
 * and the user-route guards so "menu visible" and "route lets you in" can
 * never drift apart.
 */
export function isPointsEntryVisible(
  user: { hasWallet?: boolean; purchaseVisible?: boolean } | undefined
): boolean {
  return user?.hasWallet === true || user?.purchaseVisible === true
}
